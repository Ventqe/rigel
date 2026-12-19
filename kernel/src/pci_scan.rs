//! PCI bus enumeration through configuration ports 0xCF8 and 0xCFC.

use alloc::vec::Vec;
use kernel::pci::PciDevice;
use x86_64::instructions::port::Port;

use crate::drivers::DriverStatus;

const CONFIG_ADDRESS: u16 = 0xCF8;
const CONFIG_DATA: u16 = 0xCFC;

/// Reads one 32-bit PCI configuration register.
pub fn read32(bus: u8, slot: u8, function: u8, offset: u8) -> u32 {
    let address = 0x8000_0000u32
        | ((bus as u32) << 16)
        | ((slot as u32) << 11)
        | ((function as u32) << 8)
        | ((offset as u32) & 0xFC);
    let mut address_port = Port::<u32>::new(CONFIG_ADDRESS);
    let mut data_port = Port::<u32>::new(CONFIG_DATA);
    unsafe {
        address_port.write(address);
        data_port.read()
    }
}

/// Writes one 32-bit PCI configuration register.
pub fn write32(bus: u8, slot: u8, function: u8, offset: u8, value: u32) {
    let address = 0x8000_0000u32
        | ((bus as u32) << 16)
        | ((slot as u32) << 11)
        | ((function as u32) << 8)
        | ((offset as u32) & 0xFC);
    let mut address_port = Port::<u32>::new(CONFIG_ADDRESS);
    let mut data_port = Port::<u32>::new(CONFIG_DATA);
    unsafe {
        address_port.write(address);
        data_port.write(value);
    }
}

/// Finds the first PCI function with the given vendor and device IDs.
pub fn find_device(vendor: u16, device: u16) -> Option<PciDevice> {
    scan()
        .into_iter()
        .find(|pci| pci.vendor == vendor && pci.device == device)
}

/// Scans every bus, slot and function and returns the non-empty functions.
pub fn scan() -> Vec<PciDevice> {
    let mut devices = Vec::new();
    for bus in 0..=255u8 {
        for slot in 0..32u8 {
            for function in 0..8u8 {
                let id = read32(bus, slot, function, 0x00);
                let vendor = (id & 0xFFFF) as u16;
                if vendor == 0xFFFF {
                    continue;
                }
                let device = (id >> 16) as u16;

                let class_reg = read32(bus, slot, function, 0x08);
                let revision = (class_reg & 0xFF) as u8;
                let prog_if = ((class_reg >> 8) & 0xFF) as u8;
                let subclass = ((class_reg >> 16) & 0xFF) as u8;
                let class_code = ((class_reg >> 24) & 0xFF) as u8;

                let subsystem_reg = read32(bus, slot, function, 0x2C);
                let subsystem_vendor = (subsystem_reg & 0xFFFF) as u16;
                let subsystem_id = (subsystem_reg >> 16) as u16;

                devices.push(PciDevice {
                    bus,
                    slot,
                    function,
                    vendor,
                    device,
                    class_code,
                    subclass,
                    prog_if,
                    revision,
                    subsystem_vendor,
                    subsystem_id,
                });
            }
        }
    }
    devices
}

/// Driver init function. It probes one function without allocating, because
/// the driver registry runs before the kernel heap exists. The full bus scan
/// runs later from the `pci` shell command, when the heap is ready.
pub fn init() -> DriverStatus {
    let id = read32(0, 0, 0, 0);
    if id == 0xFFFF_FFFF {
        DriverStatus::NotPresent
    } else {
        DriverStatus::Ready
    }
}
