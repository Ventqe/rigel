//! Intel e1000 (82540EM, PCI 8086:100E) polling driver.
//!
//! The driver uses the legacy TX/RX descriptor rings with static DMA buffers.
//! It does not use interrupts: the network stack polls [`poll`] from the shell
//! and command wait loops. All interrupts are masked in the device.
//!
//! `init` only sets up the device, filters and rings. It never transmits a
//! frame. The MAC address is replaced with a random locally administered
//! unicast address at init; the original hardware MAC stays on the chip's
//! EEPROM/RAL but is not used for filtering.
//!
//! The device is found through the PCI configuration ports. BAR0 is used when
//! it is a memory BAR (MMIO, mapped uncached through `vmm::map_mmio_region`);
//! otherwise BAR1 is used through the e1000 I/O indirect registers
//! (`IOADDR`/`IODATA`).

use core::sync::atomic::{fence, Ordering};

use x86_64::instructions::port::Port;

use crate::interrupts;
use crate::pci_scan;
use crate::rng;
use crate::sync::SpinLock;
use crate::vmm;

const VENDOR_INTEL: u16 = 0x8086;
const DEVICE_82540EM: u16 = 0x100E;

const REG_CTRL: u32 = 0x0000;
const REG_STATUS: u32 = 0x0008;
const REG_ICR: u32 = 0x00C0;
const REG_IMC: u32 = 0x00D8;
const REG_RCTL: u32 = 0x0100;
const REG_TCTL: u32 = 0x0400;
const REG_TIPG: u32 = 0x0410;
const REG_RDBAL: u32 = 0x2800;
const REG_RDBAH: u32 = 0x2804;
const REG_RDLEN: u32 = 0x2808;
const REG_RDH: u32 = 0x2810;
const REG_RDT: u32 = 0x2818;
const REG_TDBAL: u32 = 0x3800;
const REG_TDBAH: u32 = 0x3804;
const REG_TDLEN: u32 = 0x3808;
const REG_TDH: u32 = 0x3810;
const REG_TDT: u32 = 0x3818;
const REG_RAL0: u32 = 0x5400;
const REG_RAH0: u32 = 0x5404;

const CTRL_RST: u32 = 1 << 26;
const CTRL_SLU: u32 = 1 << 6;
const STATUS_LU: u32 = 1 << 1;

const RCTL_EN: u32 = 1 << 1;
const RCTL_BAM: u32 = 1 << 15;
const RCTL_SECRC: u32 = 1 << 26;

const TCTL_EN: u32 = 1 << 1;
const TCTL_PSP: u32 = 1 << 3;
const TCTL_CT_SHIFT: u32 = 4;
const TCTL_COLD_SHIFT: u32 = 12;

const TX_COUNT: usize = 8;
const RX_COUNT: usize = 16;
const BUFFER_SIZE: usize = 2048;
const MIN_FRAME: usize = 60;
const MAX_FRAME: usize = 1518;

const TX_DESC_CMD_EOP: u8 = 0x01;
const TX_DESC_CMD_IFCS: u8 = 0x02;
const TX_DESC_CMD_RS: u8 = 0x08;
const DESC_STATUS_DD: u8 = 0x01;
const RX_DESC_STATUS_DD: u8 = 0x01;
const RX_DESC_STATUS_EOP: u8 = 0x02;

const MMIO_SIZE: u64 = 128 * 1024;

#[repr(C, align(16))]
#[derive(Clone, Copy)]
struct TxDesc {
    addr: u64,
    length: u16,
    cso: u8,
    cmd: u8,
    status: u8,
    css: u8,
    special: u16,
}

impl TxDesc {
    const ZERO: Self = Self {
        addr: 0,
        length: 0,
        cso: 0,
        cmd: 0,
        status: 0,
        css: 0,
        special: 0,
    };
}

#[repr(C, align(16))]
#[derive(Clone, Copy)]
struct RxDesc {
    addr: u64,
    length: u16,
    checksum: u16,
    status: u8,
    errors: u8,
    special: u16,
}

impl RxDesc {
    const ZERO: Self = Self {
        addr: 0,
        length: 0,
        checksum: 0,
        status: 0,
        errors: 0,
        special: 0,
    };
}

#[repr(C, align(16))]
struct AlignedRing<T, const N: usize>([T; N]);

static mut TX_RING: AlignedRing<TxDesc, TX_COUNT> = AlignedRing([TxDesc::ZERO; TX_COUNT]);
static mut RX_RING: AlignedRing<RxDesc, RX_COUNT> = AlignedRing([RxDesc::ZERO; RX_COUNT]);
static mut TX_BUFFERS: [[u8; BUFFER_SIZE]; TX_COUNT] = [[0u8; BUFFER_SIZE]; TX_COUNT];
static mut RX_BUFFERS: [[u8; BUFFER_SIZE]; RX_COUNT] = [[0u8; BUFFER_SIZE]; RX_COUNT];

fn tx_ring_ptr() -> *mut TxDesc {
    core::ptr::addr_of_mut!(TX_RING) as *mut TxDesc
}

fn rx_ring_ptr() -> *mut RxDesc {
    core::ptr::addr_of_mut!(RX_RING) as *mut RxDesc
}

fn tx_buffer_ptr(index: usize) -> *mut u8 {
    (core::ptr::addr_of_mut!(TX_BUFFERS) as *mut u8).wrapping_add(index * BUFFER_SIZE)
}

fn rx_buffer_ptr(index: usize) -> *mut u8 {
    (core::ptr::addr_of_mut!(RX_BUFFERS) as *mut u8).wrapping_add(index * BUFFER_SIZE)
}

struct State {
    initialized: bool,
    mmio: bool,
    mmio_base: u64,
    io_base: u16,
    bus: u8,
    slot: u8,
    function: u8,
    mac: [u8; 6],
    tx_next: usize,
    rx_next: usize,
}

impl State {
    const fn empty() -> Self {
        Self {
            initialized: false,
            mmio: false,
            mmio_base: 0,
            io_base: 0,
            bus: 0,
            slot: 0,
            function: 0,
            mac: [0; 6],
            tx_next: 0,
            rx_next: 0,
        }
    }
}

static STATE: SpinLock<State> = SpinLock::new(State::empty());

fn read_reg(state: &State, offset: u32) -> u32 {
    if state.mmio {
        // SAFETY: the MMIO region was mapped uncached for this device.
        unsafe { core::ptr::read_volatile((state.mmio_base + offset as u64) as *const u32) }
    } else {
        let mut address = Port::<u32>::new(state.io_base);
        let mut data = Port::<u32>::new(state.io_base.wrapping_add(4));
        // SAFETY: the I/O BAR was enabled in the PCI command register.
        unsafe {
            address.write(offset);
            data.read()
        }
    }
}

fn write_reg(state: &State, offset: u32, value: u32) {
    if state.mmio {
        // SAFETY: the MMIO region was mapped uncached for this device.
        unsafe {
            core::ptr::write_volatile((state.mmio_base + offset as u64) as *mut u32, value);
        }
    } else {
        let mut address = Port::<u32>::new(state.io_base);
        let mut data = Port::<u32>::new(state.io_base.wrapping_add(4));
        // SAFETY: the I/O BAR was enabled in the PCI command register.
        unsafe {
            address.write(offset);
            data.write(value);
        }
    }
}

fn wait_bounded(ticks: u64) -> bool {
    let start = interrupts::ticks();
    loop {
        // Keep the wait short and interrupt-friendly if we were called with
        // interrupts enabled. `interrupts::ticks` advances from the PIT IRQ.
        if interrupts::ticks().wrapping_sub(start) >= ticks {
            return true;
        }
        core::hint::spin_loop();
    }
}

fn translate(virt: *const u8) -> Result<u64, &'static str> {
    vmm::virt_to_phys(virt as u64).ok_or("could not translate DMA address")
}

/// Resets the device, installs the random MAC, and sets up the rings.
/// Returns the ready state. This function never transmits.
fn bring_up(bus: u8, slot: u8, function: u8) -> Result<State, &'static str> {
    let mut state = State::empty();
    state.bus = bus;
    state.slot = slot;
    state.function = function;

    // Read the BARs before touching the PCI command register.
    let bar0 = pci_scan::read32(bus, slot, function, 0x10);
    let mut command = pci_scan::read32(bus, slot, function, 0x04) & 0xFFFF;
    if bar0 & 1 == 0 {
        // Memory BAR: map BAR0 (128 KiB) uncached.
        let phys = (bar0 & !0xF) as u64;
        state.mmio = true;
        state.mmio_base = vmm::map_mmio_region(phys, MMIO_SIZE)?;
        command |= 0x2; // memory space
    } else {
        // I/O BAR: BAR1 uses the e1000 indirect I/O registers.
        let bar1 = pci_scan::read32(bus, slot, function, 0x14);
        if bar1 & 1 == 0 {
            return Err("unsupported e1000 BAR layout");
        }
        state.mmio = false;
        state.io_base = (bar1 & !0x3) as u16;
        command |= 0x1; // I/O space
        if state.io_base == 0 {
            return Err("e1000 I/O BAR is not assigned");
        }
    }
    command |= 0x4; // bus master (DMA)
    let status_high = pci_scan::read32(bus, slot, function, 0x04) & 0xFFFF_0000;
    pci_scan::write32(bus, slot, function, 0x04, status_high | command);

    // Mask all interrupts and clear any stale interrupt cause.
    write_reg(&state, REG_IMC, 0xFFFF_FFFF);
    write_reg(&state, REG_ICR, 0xFFFF_FFFF);

    // Reset the device and wait for the reset bit to clear.
    let ctrl = read_reg(&state, REG_CTRL);
    write_reg(&state, REG_CTRL, ctrl | CTRL_RST);
    let start = interrupts::ticks();
    loop {
        if read_reg(&state, REG_CTRL) & CTRL_RST == 0 {
            break;
        }
        if interrupts::ticks().wrapping_sub(start) > 100 {
            return Err("e1000 reset timed out");
        }
        core::hint::spin_loop();
    }
    let _ = interrupts::ticks();
    wait_bounded(1);
    write_reg(&state, REG_IMC, 0xFFFF_FFFF);
    write_reg(&state, REG_ICR, 0xFFFF_FFFF);

    // Choose a random locally administered unicast MAC address.
    let bytes = rng::random_bytes::<6>();
    let mut mac = [0u8; 6];
    mac.copy_from_slice(&bytes);
    mac[0] = (mac[0] & 0xFE) | 0x02;
    if mac == [0x02, 0, 0, 0, 0, 0] {
        mac[5] = 1;
    }
    state.mac = mac;
    let ral = u32::from_le_bytes([mac[0], mac[1], mac[2], mac[3]]);
    let rah = (mac[4] as u32) | ((mac[5] as u32) << 8) | (1 << 31);
    write_reg(&state, REG_RAL0, ral);
    write_reg(&state, REG_RAH0, rah);

    // Clear both rings and fill the RX descriptors with buffer addresses.
    let tx_phys = translate(core::ptr::addr_of!(TX_RING) as *const u8)?;
    let rx_phys = translate(core::ptr::addr_of!(RX_RING) as *const u8)?;
    // SAFETY: `init` is the only code that writes the ring memory before the
    // device is given ownership, and interrupts are masked.
    unsafe {
        for index in 0..TX_COUNT {
            *tx_ring_ptr().add(index) = TxDesc::ZERO;
        }
        for index in 0..RX_COUNT {
            let buffer = translate(rx_buffer_ptr(index))?;
            *rx_ring_ptr().add(index) = RxDesc {
                addr: buffer,
                ..RxDesc::ZERO
            };
        }
    }
    fence(Ordering::SeqCst);

    // Program the TX ring.
    write_reg(&state, REG_TDBAL, tx_phys as u32);
    write_reg(&state, REG_TDBAH, (tx_phys >> 32) as u32);
    write_reg(&state, REG_TDLEN, (TX_COUNT * core::mem::size_of::<TxDesc>()) as u32);
    write_reg(&state, REG_TDH, 0);
    write_reg(&state, REG_TDT, 0);

    // Program the RX ring. RDT points at the last free descriptor.
    write_reg(&state, REG_RDBAL, rx_phys as u32);
    write_reg(&state, REG_RDBAH, (rx_phys >> 32) as u32);
    write_reg(&state, REG_RDLEN, (RX_COUNT * core::mem::size_of::<RxDesc>()) as u32);
    write_reg(&state, REG_RDH, 0);
    write_reg(&state, REG_RDT, (RX_COUNT - 1) as u32);

    // Enable receive (broadcast + our MAC, strip CRC) and transmit.
    write_reg(&state, REG_RCTL, RCTL_EN | RCTL_BAM | RCTL_SECRC);
    write_reg(&state, REG_TIPG, 0x0060_200A);
    write_reg(
        &state,
        REG_TCTL,
        TCTL_EN | TCTL_PSP | (0x10 << TCTL_CT_SHIFT) | (0x40 << TCTL_COLD_SHIFT),
    );

    // Bring the link up and wait briefly for it. A down link is not fatal.
    let ctrl = read_reg(&state, REG_CTRL);
    write_reg(&state, REG_CTRL, ctrl | CTRL_SLU);
    let start = interrupts::ticks();
    while read_reg(&state, REG_STATUS) & STATUS_LU == 0 {
        if interrupts::ticks().wrapping_sub(start) > 50 {
            break;
        }
        core::hint::spin_loop();
    }

    // Reading ICR acknowledges any pending interrupt cause after setup.
    let _ = read_reg(&state, REG_ICR);

    state.initialized = true;
    state.tx_next = 0;
    state.rx_next = 0;
    Ok(state)
}

/// Finds the e1000 NIC and initializes it. Returns `Err("no network device")`
/// when no 8086:100E function exists. Never transmits a frame.
pub fn init() -> Result<(), &'static str> {
    let device = pci_scan::find_device(VENDOR_INTEL, DEVICE_82540EM)
        .ok_or("no network device")?;
    let state = bring_up(device.bus, device.slot, device.function)?;
    *STATE.lock() = state;
    Ok(())
}

/// The random locally administered MAC installed at init (zeros if absent).
pub fn mac() -> [u8; 6] {
    STATE.lock().mac
}

/// True when the link is reported up.
pub fn link_up() -> bool {
    let state = STATE.lock();
    if !state.initialized {
        return false;
    }
    read_reg(&state, REG_STATUS) & STATUS_LU != 0
}

/// PCI location (bus, slot, function) of the NIC (0,0,0 if absent).
pub fn pci_location() -> (u8, u8, u8) {
    let state = STATE.lock();
    (state.bus, state.slot, state.function)
}

/// True when the driver uses the MMIO BAR (false for the I/O BAR path).
pub fn using_mmio() -> bool {
    STATE.lock().mmio
}

/// Queues one Ethernet frame for transmission. The frame is copied into a
/// static TX buffer and padded to 60 bytes. Waits briefly for the descriptor
/// to be sent. Never called automatically by the driver.
pub fn send(frame: &[u8]) -> Result<(), &'static str> {
    if frame.is_empty() {
        return Err("frame is empty");
    }
    if frame.len() > MAX_FRAME {
        return Err("frame is too large");
    }
    let mut state = STATE.lock();
    if !state.initialized {
        return Err("network device is not ready");
    }

    let index = state.tx_next;
    let send_len = frame.len().max(MIN_FRAME);
    // SAFETY: index is in range and only this driver writes the TX buffers.
    unsafe {
        let buffer = tx_buffer_ptr(index);
        core::ptr::copy_nonoverlapping(frame.as_ptr(), buffer, frame.len());
        if send_len > frame.len() {
            core::ptr::write_bytes(buffer.add(frame.len()), 0, send_len - frame.len());
        }
    }
    let address = translate(tx_buffer_ptr(index))?;
    let desc = rx_safe_tx_desc(index);
    // SAFETY: descriptor slot belongs to the driver and has been sent before
    // reuse (we wait for DD below).
    unsafe {
        core::ptr::write_volatile(
            core::ptr::addr_of_mut!((*desc).addr),
            address,
        );
        core::ptr::write_volatile(core::ptr::addr_of_mut!((*desc).length), send_len as u16);
        core::ptr::write_volatile(core::ptr::addr_of_mut!((*desc).cso), 0);
        core::ptr::write_volatile(
            core::ptr::addr_of_mut!((*desc).cmd),
            TX_DESC_CMD_EOP | TX_DESC_CMD_IFCS | TX_DESC_CMD_RS,
        );
        core::ptr::write_volatile(core::ptr::addr_of_mut!((*desc).status), 0);
        core::ptr::write_volatile(core::ptr::addr_of_mut!((*desc).css), 0);
        core::ptr::write_volatile(core::ptr::addr_of_mut!((*desc).special), 0);
    }
    fence(Ordering::SeqCst);

    state.tx_next = (index + 1) % TX_COUNT;
    let next = state.tx_next;
    write_reg(&state, REG_TDT, next as u32);

    // Wait for the descriptor to be reported done so the next reuse of this
    // slot is safe. The driver lock keeps interrupts disabled here, so the
    // timeout is a bounded spin count rather than PIT ticks. A timeout leaves
    // the descriptor queued.
    let mut spins = 0u64;
    loop {
        let status = unsafe { core::ptr::read_volatile(core::ptr::addr_of!((*desc).status)) };
        if status & DESC_STATUS_DD != 0 {
            unsafe {
                core::ptr::write_volatile(core::ptr::addr_of_mut!((*desc).status), 0);
            }
            return Ok(());
        }
        spins += 1;
        if spins > 20_000_000 {
            return Err("network transmit timed out");
        }
        core::hint::spin_loop();
    }
}

fn rx_safe_tx_desc(index: usize) -> *mut TxDesc {
    // SAFETY: caller checks `index < TX_COUNT`.
    unsafe { tx_ring_ptr().add(index) }
}

/// Copies one received frame into `out`, if one is ready. Returns the number
/// of bytes copied. Discards descriptors with errors or non-final fragments.
pub fn poll(out: &mut [u8]) -> Option<usize> {
    let mut state = STATE.lock();
    if !state.initialized {
        return None;
    }
    for _ in 0..RX_COUNT {
        let index = state.rx_next;
        let desc = unsafe { rx_ring_ptr().add(index) };
        let status = unsafe { core::ptr::read_volatile(core::ptr::addr_of!((*desc).status)) };
        if status & RX_DESC_STATUS_DD == 0 {
            return None;
        }
        let length = unsafe { core::ptr::read_volatile(core::ptr::addr_of!((*desc).length)) } as usize;
        let errors = unsafe { core::ptr::read_volatile(core::ptr::addr_of!((*desc).errors)) };
        fence(Ordering::SeqCst);
        unsafe {
            core::ptr::write_volatile(core::ptr::addr_of_mut!((*desc).status), 0);
            core::ptr::write_volatile(core::ptr::addr_of_mut!((*desc).errors), 0);
            core::ptr::write_volatile(core::ptr::addr_of_mut!((*desc).length), 0);
        }
        state.rx_next = (index + 1) % RX_COUNT;
        write_reg(&state, REG_RDT, index as u32);
        fence(Ordering::SeqCst);

        if status & RX_DESC_STATUS_EOP == 0 || errors != 0 || length == 0 || length > BUFFER_SIZE {
            continue;
        }
        let copy = length.min(out.len());
        // SAFETY: the buffer belongs to this descriptor and has `length` bytes.
        unsafe {
            core::ptr::copy_nonoverlapping(rx_buffer_ptr(index), out.as_mut_ptr(), copy);
        }
        return Some(copy);
    }
    None
}

/// Discards every received frame that is currently waiting in the RX ring.
/// Never transmits.
pub fn drain_rx() {
    let mut scratch = [0u8; BUFFER_SIZE];
    for _ in 0..(RX_COUNT + 1) {
        if poll(&mut scratch).is_none() {
            break;
        }
    }
}
