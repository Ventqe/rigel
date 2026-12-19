//! A small driver registry. Each driver has a name, what it handles, an init
//! function and a status (ready, failed or not present).

use crate::sync::SpinLock;

pub const MAX_DRIVERS: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriverStatus {
    Ready,
    Failed,
    NotPresent,
}

impl DriverStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            DriverStatus::Ready => "ready",
            DriverStatus::Failed => "failed",
            DriverStatus::NotPresent => "not present",
        }
    }
}

#[derive(Clone, Copy)]
pub struct DriverSnapshot {
    pub name: &'static str,
    pub handles: &'static str,
    pub status: DriverStatus,
}

impl DriverSnapshot {
    const fn empty() -> Self {
        Self {
            name: "",
            handles: "",
            status: DriverStatus::NotPresent,
        }
    }
}

#[derive(Clone, Copy)]
struct DriverEntry {
    name: &'static str,
    handles: &'static str,
    init: fn() -> DriverStatus,
    status: DriverStatus,
}

impl DriverEntry {
    const fn empty() -> Self {
        Self {
            name: "",
            handles: "",
            init: noop_init,
            status: DriverStatus::NotPresent,
        }
    }
}

fn noop_init() -> DriverStatus {
    DriverStatus::NotPresent
}

fn ready_init() -> DriverStatus {
    DriverStatus::Ready
}

struct Registry {
    entries: [DriverEntry; MAX_DRIVERS],
    count: usize,
}

impl Registry {
    const fn new() -> Self {
        Self {
            entries: [DriverEntry::empty(); MAX_DRIVERS],
            count: 0,
        }
    }
}

static REGISTRY: SpinLock<Registry> = SpinLock::new(Registry::new());

/// Registers one driver. The status is filled in when [`init_all`] runs.
pub fn register(name: &'static str, handles: &'static str, init: fn() -> DriverStatus) {
    let mut registry = REGISTRY.lock();
    if registry.count >= MAX_DRIVERS {
        return;
    }
    let index = registry.count;
    registry.entries[index] = DriverEntry {
        name,
        handles,
        init,
        status: DriverStatus::NotPresent,
    };
    registry.count = index + 1;
}

/// Registers the built-in drivers in a stable display order.
pub fn register_builtin() {
    register("serial", "COM1 115200 serial output", ready_init);
    register("timer", "PIT 100 Hz timer (IRQ0)", ready_init);
    register("keyboard", "PS/2 keyboard (IRQ1)", ready_init);
    register("pci", "PCI config space 0xCF8/0xCFC", crate::pci_scan::init);
    register(
        "disk",
        "ATA PIO disks (LBA28, data on secondary master)",
        crate::ata_driver::init,
    );
    register(
        "ps2-mouse",
        "PS/2 mouse (IRQ12, 3-byte packets)",
        crate::mouse_driver::init,
    );
    // The e1000 NIC is initialized later, after the kernel page tables exist
    // (it maps the MMIO BAR). Its status is set by `set_status` after probe.
    register(
        "net",
        "Intel e1000 (82540EM) NIC (PCI, polling, off by default)",
        noop_init,
    );
}

/// Updates one driver's status after a late probe (used by the e1000 NIC).
pub fn set_status(name: &str, status: DriverStatus) {
    let mut registry = REGISTRY.lock();
    let count = registry.count;
    for entry in &mut registry.entries[..count] {
        if entry.name == name {
            entry.status = status;
            return;
        }
    }
}

/// Runs every registered driver's init function and stores its status.
pub fn init_all() {
    let count = REGISTRY.lock().count;
    for index in 0..count {
        let (name, init) = {
            let registry = REGISTRY.lock();
            if index >= registry.count {
                break;
            }
            let entry = registry.entries[index];
            (entry.name, entry.init)
        };
        // Run the init function without holding the registry lock so a slow
        // probe (for example the PS/2 mouse ACK timeout) does not block other
        // users of the registry.
        let status = init();
        let mut registry = REGISTRY.lock();
        let count = registry.count;
        for entry in &mut registry.entries[..count] {
            if entry.name == name {
                entry.status = status;
                break;
            }
        }
    }
}

/// Returns a copy of the registry for the `devices` command.
pub fn snapshot() -> ([DriverSnapshot; MAX_DRIVERS], usize) {
    let registry = REGISTRY.lock();
    let mut out = [DriverSnapshot::empty(); MAX_DRIVERS];
    for index in 0..registry.count.min(MAX_DRIVERS) {
        let entry = registry.entries[index];
        out[index] = DriverSnapshot {
            name: entry.name,
            handles: entry.handles,
            status: entry.status,
        };
    }
    (out, registry.count.min(MAX_DRIVERS))
}

pub fn status_of(name: &str) -> Option<DriverStatus> {
    let registry = REGISTRY.lock();
    for entry in &registry.entries[..registry.count] {
        if entry.name == name {
            return Some(entry.status);
        }
    }
    None
}
