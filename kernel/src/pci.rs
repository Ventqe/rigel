//! PCI device data and readable class names.
//!
//! The port I/O scanner lives in the kernel binary (`kernel/src/pci_scan.rs`).
//! This library file keeps the device record and the class-name table pure so
//! they can be tested on the host.

/// One PCI function found on the bus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PciDevice {
    pub bus: u8,
    pub slot: u8,
    pub function: u8,
    pub vendor: u16,
    pub device: u16,
    pub class_code: u8,
    pub subclass: u8,
    pub prog_if: u8,
    pub revision: u8,
    pub subsystem_vendor: u16,
    pub subsystem_id: u16,
}

/// Returns a short, readable name for a PCI class and subclass.
pub fn class_name(class_code: u8, subclass: u8) -> &'static str {
    match (class_code, subclass) {
        (0x00, _) => "Unclassified",
        (0x01, 0x00) => "SCSI storage",
        (0x01, 0x01) => "IDE storage",
        (0x01, 0x02) => "Floppy storage",
        (0x01, 0x03) => "IPI storage",
        (0x01, 0x04) => "RAID storage",
        (0x01, 0x05) => "ATA storage",
        (0x01, 0x06) => "SATA storage",
        (0x01, 0x07) => "SAS storage",
        (0x01, 0x08) => "NVMe storage",
        (0x01, _) => "Storage",
        (0x02, 0x00) => "Ethernet network",
        (0x02, 0x01) => "Token Ring network",
        (0x02, 0x02) => "FDDI network",
        (0x02, 0x03) => "ATM network",
        (0x02, 0x04) => "ISDN network",
        (0x02, 0x80) => "Other network",
        (0x02, _) => "Network",
        (0x03, 0x00) => "VGA display",
        (0x03, 0x01) => "XGA display",
        (0x03, 0x02) => "3D display",
        (0x03, 0x80) => "Other display",
        (0x03, _) => "Display",
        (0x04, 0x00) => "Video multimedia",
        (0x04, 0x01) => "Audio multimedia",
        (0x04, 0x03) => "Audio device multimedia",
        (0x04, _) => "Multimedia",
        (0x05, 0x00) => "RAM memory",
        (0x05, 0x01) => "Flash memory",
        (0x05, _) => "Memory",
        (0x06, 0x00) => "Host bridge",
        (0x06, 0x01) => "ISA bridge",
        (0x06, 0x02) => "EISA bridge",
        (0x06, 0x03) => "MCA bridge",
        (0x06, 0x04) => "PCI-to-PCI bridge",
        (0x06, 0x05) => "PCMCIA bridge",
        (0x06, 0x06) => "NuBus bridge",
        (0x06, 0x07) => "CardBus bridge",
        (0x06, 0x08) => "RACEway bridge",
        (0x06, 0x80) => "Other bridge",
        (0x06, _) => "Bridge",
        (0x07, 0x00) => "Serial communication",
        (0x07, 0x01) => "Parallel communication",
        (0x07, _) => "Communication controller",
        (0x08, 0x00) => "PIC system peripheral",
        (0x08, 0x01) => "DMA system peripheral",
        (0x08, 0x02) => "Timer system peripheral",
        (0x08, _) => "System peripheral",
        (0x09, 0x00) => "Keyboard input",
        (0x09, 0x01) => "Digitizer input",
        (0x09, 0x02) => "Mouse input",
        (0x09, 0x03) => "Scanner input",
        (0x09, 0x04) => "Game port input",
        (0x09, _) => "Input",
        (0x0a, _) => "Docking station",
        (0x0b, 0x00) => "386 processor",
        (0x0b, 0x01) => "486 processor",
        (0x0b, 0x02) => "Pentium processor",
        (0x0b, _) => "Processor",
        (0x0c, 0x00) => "FireWire serial bus",
        (0x0c, 0x01) => "ACCESS.bus serial bus",
        (0x0c, 0x02) => "SSA serial bus",
        (0x0c, 0x03) => "USB serial bus",
        (0x0c, 0x04) => "Fibre Channel serial bus",
        (0x0c, 0x05) => "SMBus serial bus",
        (0x0c, 0x06) => "InfiniBand serial bus",
        (0x0c, _) => "Serial bus",
        (0x0d, _) => "Wireless controller",
        (0x0e, _) => "Intelligent I/O",
        (0x0f, _) => "Satellite",
        (0x10, _) => "Encryption",
        (0x11, _) => "Signal processing",
        (0x12, _) => "Processing accelerator",
        (0x13, _) => "Instrumentation",
        (0x40, _) => "Co-processor",
        (0xff, _) => "Unassigned",
        _ => "Unknown class",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_common_base_classes_to_readable_names() {
        assert_eq!(class_name(0x01, 0x00), "SCSI storage");
        assert_eq!(class_name(0x01, 0xff), "Storage");
        assert_eq!(class_name(0x02, 0x00), "Ethernet network");
        assert_eq!(class_name(0x02, 0xff), "Network");
        assert_eq!(class_name(0x03, 0x00), "VGA display");
        assert_eq!(class_name(0x03, 0xff), "Display");
        assert_eq!(class_name(0x06, 0x00), "Host bridge");
        assert_eq!(class_name(0x06, 0xff), "Bridge");
        assert_eq!(class_name(0x09, 0x02), "Mouse input");
        assert_eq!(class_name(0x09, 0xff), "Input");
    }

    #[test]
    fn maps_specific_subclasses_used_by_qemu() {
        assert_eq!(class_name(0x01, 0x01), "IDE storage");
        assert_eq!(class_name(0x01, 0x06), "SATA storage");
        assert_eq!(class_name(0x06, 0x01), "ISA bridge");
        assert_eq!(class_name(0x06, 0x04), "PCI-to-PCI bridge");
        assert_eq!(class_name(0x0c, 0x03), "USB serial bus");
        assert_eq!(class_name(0x09, 0x00), "Keyboard input");
    }

    #[test]
    fn handles_unknown_and_unassigned_classes() {
        assert_eq!(class_name(0x00, 0x00), "Unclassified");
        assert_eq!(class_name(0xff, 0x00), "Unassigned");
        assert_eq!(class_name(0xfe, 0x00), "Unknown class");
        assert_eq!(class_name(0x77, 0x12), "Unknown class");
    }
}
