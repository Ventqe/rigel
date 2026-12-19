//! ATA PIO disk driver for the primary and secondary IDE master drives.
//!
//! The boot disk (bootloader plus kernel) is the primary master. The separate
//! AegisFS data disk is the secondary master. The driver reads IDENTIFY data
//! for both, and exposes only the secondary master (the data disk) as a block
//! device for the filesystem. All waits are bounded so a missing disk or a
//! stuck controller returns an error instead of hanging.
//!
//! Init runs during early boot before the kernel heap exists, so this module
//! does not allocate memory.

use kernel::ata::{
    IDENTIFY_WORDS, IdentifyInfo, Lba28Regs, SECTOR_SIZE, lba28_regs, parse_identify,
    status_busy, status_drq, status_err, status_fault, status_offline_or_floating,
};
use kernel::block::{BlockDevice, BlockError};

use crate::drivers::DriverStatus;
use crate::sync::SpinLock;

const PRIMARY_IO: u16 = 0x1f0;
const PRIMARY_CTRL: u16 = 0x3f6;
const SECONDARY_IO: u16 = 0x170;
const SECONDARY_CTRL: u16 = 0x376;

const REG_DATA: u16 = 0;
const REG_SECTOR_COUNT: u16 = 2;
const REG_LBA_LOW: u16 = 3;
const REG_LBA_MID: u16 = 4;
const REG_LBA_HIGH: u16 = 5;
const REG_DEVICE: u16 = 6;
const REG_STATUS: u16 = 7;
const REG_COMMAND: u16 = 7;

const CMD_READ_SECTORS: u8 = 0x20;
const CMD_WRITE_SECTORS: u8 = 0x30;
const CMD_CACHE_FLUSH: u8 = 0xe7;
const CMD_IDENTIFY: u8 = 0xec;

/// Maximum number of status polls before a wait gives up.
const WAIT_LIMIT: u32 = 2_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AtaBus {
    Primary,
    Secondary,
}

impl AtaBus {
    fn io_base(self) -> u16 {
        match self {
            AtaBus::Primary => PRIMARY_IO,
            AtaBus::Secondary => SECONDARY_IO,
        }
    }

    fn ctrl_base(self) -> u16 {
        match self {
            AtaBus::Primary => PRIMARY_CTRL,
            AtaBus::Secondary => SECONDARY_CTRL,
        }
    }
}

/// One identified ATA master drive. This is `Copy` and fixed-size.
#[derive(Debug, Clone, Copy)]
pub struct AtaDrive {
    bus: AtaBus,
    info: IdentifyInfo,
}

impl BlockDevice for AtaDrive {
    fn sector_size(&self) -> u32 {
        SECTOR_SIZE as u32
    }

    fn sector_count(&self) -> u64 {
        self.info.total_sectors as u64
    }

    fn read_sectors(&mut self, lba: u64, buffer: &mut [u8]) -> Result<(), BlockError> {
        self.check_request(lba, buffer.len(), buffer.len())?;
        let count = buffer.len() / SECTOR_SIZE;
        for index in 0..count {
            let sector_lba = lba + index as u64;
            self.read_one(sector_lba as u32, &mut buffer[index * SECTOR_SIZE..(index + 1) * SECTOR_SIZE])?;
        }
        Ok(())
    }

    fn write_sectors(&mut self, lba: u64, data: &[u8]) -> Result<(), BlockError> {
        self.check_request(lba, data.len(), data.len())?;
        let count = data.len() / SECTOR_SIZE;
        for index in 0..count {
            let sector_lba = lba + index as u64;
            self.write_one(sector_lba as u32, &data[index * SECTOR_SIZE..(index + 1) * SECTOR_SIZE])?;
        }
        Ok(())
    }

    fn flush(&mut self) -> Result<(), BlockError> {
        let base = self.bus.io_base();
        let ctrl = self.bus.ctrl_base();
        wait_not_busy(base, ctrl)?;
        unsafe { outb(base + REG_COMMAND, CMD_CACHE_FLUSH) };
        let status = wait_not_busy(base, ctrl)?;
        if status_err(status) || status_fault(status) {
            return Err(BlockError::IoError);
        }
        Ok(())
    }
}

impl AtaDrive {
    fn check_request(&self, lba: u64, buffer_len: usize, data_len: usize) -> Result<(), BlockError> {
        if buffer_len != data_len || buffer_len % SECTOR_SIZE != 0 {
            return Err(BlockError::BadBuffer);
        }
        if buffer_len == 0 {
            return Ok(());
        }
        let sectors = (buffer_len / SECTOR_SIZE) as u64;
        let count = self.info.total_sectors as u64;
        match lba.checked_add(sectors) {
            Some(end) if end <= count && lba <= u32::MAX as u64 => {}
            _ => return Err(BlockError::OutOfRange),
        }
        Ok(())
    }

    fn set_lba28(&self, regs: Lba28Regs) {
        let base = self.bus.io_base();
        let ctrl = self.bus.ctrl_base();
        unsafe {
            outb(base + REG_DEVICE, regs.drive_select);
            io_delay(ctrl);
            outb(base + REG_SECTOR_COUNT, regs.sector_count);
            outb(base + REG_LBA_LOW, regs.lba_low);
            outb(base + REG_LBA_MID, regs.lba_mid);
            outb(base + REG_LBA_HIGH, regs.lba_high);
        }
    }

    fn read_one(&mut self, lba: u32, buffer: &mut [u8]) -> Result<(), BlockError> {
        let base = self.bus.io_base();
        let ctrl = self.bus.ctrl_base();
        let regs = lba28_regs(lba, 1).map_err(map_ata_error)?;
        wait_not_busy(base, ctrl)?;
        self.set_lba28(regs);
        unsafe { outb(base + REG_COMMAND, CMD_READ_SECTORS) };
        wait_data_ready(base, ctrl)?;
        for index in 0..(SECTOR_SIZE / 2) {
            let word = unsafe { inw(base + REG_DATA) };
            buffer[index * 2] = word as u8;
            buffer[index * 2 + 1] = (word >> 8) as u8;
        }
        let status = wait_not_busy(base, ctrl)?;
        if status_err(status) || status_fault(status) {
            return Err(BlockError::IoError);
        }
        Ok(())
    }

    fn write_one(&mut self, lba: u32, data: &[u8]) -> Result<(), BlockError> {
        let base = self.bus.io_base();
        let ctrl = self.bus.ctrl_base();
        let regs = lba28_regs(lba, 1).map_err(map_ata_error)?;
        wait_not_busy(base, ctrl)?;
        self.set_lba28(regs);
        unsafe { outb(base + REG_COMMAND, CMD_WRITE_SECTORS) };
        wait_data_ready(base, ctrl)?;
        for index in 0..(SECTOR_SIZE / 2) {
            let word = u16::from_le_bytes([data[index * 2], data[index * 2 + 1]]);
            unsafe { outw(base + REG_DATA, word) };
        }
        let status = wait_not_busy(base, ctrl)?;
        if status_err(status) || status_fault(status) {
            return Err(BlockError::IoError);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy)]
struct DiskState {
    primary: Option<AtaDrive>,
    data: Option<AtaDrive>,
}

impl DiskState {
    const fn new() -> Self {
        Self {
            primary: None,
            data: None,
        }
    }
}

static DISKS: SpinLock<DiskState> = SpinLock::new(DiskState::new());

/// Registers and probes the ATA master drives. Called from the driver registry
/// during early boot before the kernel heap exists.
pub fn init() -> DriverStatus {
    let primary = probe(AtaBus::Primary);
    let secondary = probe(AtaBus::Secondary);

    let primary_drive = primary.ok();
    let secondary_drive = secondary.ok();
    {
        let mut disks = DISKS.lock();
        disks.primary = primary_drive;
        disks.data = secondary_drive;
    }

    if primary_drive.is_some() || secondary_drive.is_some() {
        DriverStatus::Ready
    } else if matches!(primary, Err(AtaError::Timeout)) || matches!(secondary, Err(AtaError::Timeout)) {
        DriverStatus::Failed
    } else {
        DriverStatus::NotPresent
    }
}

/// Info for the primary master (the boot disk). The kernel never writes it.
pub fn primary_info() -> Option<IdentifyInfo> {
    DISKS.lock().primary.map(|drive| drive.info)
}

/// Info for the secondary master (the AegisFS data disk).
pub fn data_info() -> Option<IdentifyInfo> {
    DISKS.lock().data.map(|drive| drive.info)
}

/// Returns a handle for the data disk block device, if one was found.
pub fn data_drive() -> Option<AtaDrive> {
    DISKS.lock().data
}

use kernel::ata::AtaError;

fn probe(bus: AtaBus) -> Result<AtaDrive, AtaError> {
    let base = bus.io_base();
    let ctrl = bus.ctrl_base();

    // Select the master drive and wait for the controller to settle.
    unsafe { outb(base + REG_DEVICE, 0xa0) };
    io_delay(ctrl);

    let status = wait_not_busy(base, ctrl).map_err(block_to_ata)?;
    if status == 0 || status_offline_or_floating(status) {
        return Err(AtaError::NoDevice);
    }

    unsafe {
        outb(base + REG_SECTOR_COUNT, 0);
        outb(base + REG_LBA_LOW, 0);
        outb(base + REG_LBA_MID, 0);
        outb(base + REG_LBA_HIGH, 0);
        outb(base + REG_COMMAND, CMD_IDENTIFY);
    }
    io_delay(ctrl);

    let status = unsafe { inb(base + REG_STATUS) };
    if status == 0 || status_offline_or_floating(status) {
        return Err(AtaError::NoDevice);
    }

    let status = wait_not_busy(base, ctrl).map_err(block_to_ata)?;
    // ATAPI and SATA devices leave a signature in the LBA mid/high registers.
    let mid = unsafe { inb(base + REG_LBA_MID) };
    let high = unsafe { inb(base + REG_LBA_HIGH) };
    if mid != 0 || high != 0 {
        return Err(AtaError::Unsupported);
    }
    if status_err(status) || status_fault(status) {
        return Err(AtaError::InvalidIdentify);
    }

    let mut polls = 0u32;
    loop {
        let status = unsafe { inb(base + REG_STATUS) };
        if status_err(status) || status_fault(status) {
            return Err(AtaError::InvalidIdentify);
        }
        if status_drq(status) {
            break;
        }
        if status == 0 || status_offline_or_floating(status) {
            return Err(AtaError::NoDevice);
        }
        polls += 1;
        if polls >= WAIT_LIMIT {
            return Err(AtaError::Timeout);
        }
        io_delay(ctrl);
    }

    let mut words = [0u16; IDENTIFY_WORDS];
    for word in &mut words {
        *word = unsafe { inw(base + REG_DATA) };
    }

    let info = parse_identify(&words)?;
    if !info.lba28_supported {
        return Err(AtaError::Unsupported);
    }
    Ok(AtaDrive { bus, info })
}

fn map_ata_error(error: AtaError) -> BlockError {
    match error {
        AtaError::NoDevice => BlockError::NoDevice,
        AtaError::Timeout => BlockError::Timeout,
        AtaError::Unsupported => BlockError::OutOfRange,
        AtaError::InvalidIdentify => BlockError::IoError,
    }
}

fn block_to_ata(error: BlockError) -> AtaError {
    match error {
        BlockError::NoDevice => AtaError::NoDevice,
        BlockError::Timeout | BlockError::Busy => AtaError::Timeout,
        BlockError::OutOfRange | BlockError::BadBuffer | BlockError::IoError => {
            AtaError::InvalidIdentify
        }
    }
}

fn wait_not_busy(base: u16, ctrl: u16) -> Result<u8, BlockError> {
    for _ in 0..WAIT_LIMIT {
        let status = unsafe { inb(base + REG_STATUS) };
        if status == 0xff {
            return Err(BlockError::NoDevice);
        }
        if !status_busy(status) {
            io_delay(ctrl);
            return Ok(status);
        }
        io_delay(ctrl);
    }
    Err(BlockError::Timeout)
}

fn wait_data_ready(base: u16, ctrl: u16) -> Result<(), BlockError> {
    for _ in 0..WAIT_LIMIT {
        let status = unsafe { inb(base + REG_STATUS) };
        if status == 0xff {
            return Err(BlockError::NoDevice);
        }
        if status_err(status) || status_fault(status) {
            return Err(BlockError::IoError);
        }
        if status_drq(status) && !status_busy(status) {
            return Ok(());
        }
        io_delay(ctrl);
    }
    Err(BlockError::Timeout)
}

fn io_delay(ctrl: u16) {
    // Reading the alternate status register four times gives the drive time
    // to update its status after a command or a register write.
    for _ in 0..4 {
        let _ = unsafe { inb(ctrl) };
    }
}

#[inline]
unsafe fn outb(port: u16, value: u8) {
    unsafe {
        core::arch::asm!(
            "out dx, al",
            in("dx") port,
            in("al") value,
            options(nomem, nostack, preserves_flags)
        );
    }
}

#[inline]
unsafe fn inb(port: u16) -> u8 {
    let value: u8;
    unsafe {
        core::arch::asm!(
            "in al, dx",
            out("al") value,
            in("dx") port,
            options(nomem, nostack, preserves_flags)
        );
    }
    value
}

#[inline]
unsafe fn inw(port: u16) -> u16 {
    let value: u16;
    unsafe {
        core::arch::asm!(
            "in ax, dx",
            out("ax") value,
            in("dx") port,
            options(nomem, nostack, preserves_flags)
        );
    }
    value
}

#[inline]
unsafe fn outw(port: u16, value: u16) {
    unsafe {
        core::arch::asm!(
            "out dx, ax",
            in("dx") port,
            in("ax") value,
            options(nomem, nostack, preserves_flags)
        );
    }
}
