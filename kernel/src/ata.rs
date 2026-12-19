//! Pure ATA PIO helpers shared by the kernel and the host tests.
//!
//! The helpers here do not touch I/O ports. They parse the 256-word IDENTIFY
//! response and build the task-file registers for a 28-bit LBA command. All
//! data is fixed-size so the kernel can call this code during driver init,
//! before the kernel heap exists.

/// ATA sector size in bytes.
pub const SECTOR_SIZE: usize = 512;
/// Number of 16-bit words in an IDENTIFY DEVICE response.
pub const IDENTIFY_WORDS: usize = 256;
/// Highest sector address that fits in 28-bit LBA.
pub const MAX_LBA28: u32 = 0x0fff_ffff;

/// Errors from the pure ATA helpers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AtaError {
    NoDevice,
    Timeout,
    Unsupported,
    InvalidIdentify,
}

impl AtaError {
    pub fn as_str(self) -> &'static str {
        match self {
            AtaError::NoDevice => "No ATA device",
            AtaError::Timeout => "ATA controller timeout",
            AtaError::Unsupported => "Unsupported ATA request",
            AtaError::InvalidIdentify => "Invalid ATA IDENTIFY data",
        }
    }
}

/// Parsed fields from an ATA IDENTIFY DEVICE response.
///
/// This type is fixed-size and `Copy` so it can be stored during early boot
/// without using the kernel heap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IdentifyInfo {
    pub model: [u8; 40],
    pub model_len: u8,
    pub total_sectors: u32,
    pub lba28_supported: bool,
}

impl IdentifyInfo {
    /// Model string as text. Non-ASCII bytes were already replaced with `?`.
    pub fn model_str(&self) -> &str {
        let len = (self.model_len as usize).min(self.model.len());
        core::str::from_utf8(&self.model[..len]).unwrap_or("")
    }

    /// Raw trimmed model bytes.
    pub fn model_bytes(&self) -> &[u8] {
        let len = (self.model_len as usize).min(self.model.len());
        &self.model[..len]
    }
}

/// Registers for one 28-bit LBA ATA command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lba28Regs {
    pub drive_select: u8,
    pub sector_count: u8,
    pub lba_low: u8,
    pub lba_mid: u8,
    pub lba_high: u8,
}

/// Parses an IDENTIFY DEVICE response into the fields Aegis needs.
pub fn parse_identify(words: &[u16; IDENTIFY_WORDS]) -> Result<IdentifyInfo, AtaError> {
    if words.iter().all(|word| *word == 0) {
        return Err(AtaError::InvalidIdentify);
    }

    let mut model = [0u8; 40];
    let mut len = 0usize;
    for index in 27..=46 {
        let word = words[index];
        for byte in [(word >> 8) as u8, (word & 0xff) as u8] {
            if len >= model.len() {
                break;
            }
            model[len] = if (0x20..=0x7e).contains(&byte) {
                byte
            } else {
                b'?'
            };
            len += 1;
        }
    }
    while len > 0 && (model[len - 1] == b' ' || model[len - 1] == 0) {
        len -= 1;
    }
    for byte in &mut model[len..] {
        *byte = 0;
    }

    let mut total_sectors =
        ((words[61] as u32) << 16) | (words[60] as u32);
    if total_sectors == 0 {
        total_sectors = ((words[58] as u32) << 16) | (words[57] as u32);
    }
    if total_sectors == 0 {
        return Err(AtaError::InvalidIdentify);
    }

    let lba28_supported = words[49] & (1 << 9) != 0;

    Ok(IdentifyInfo {
        model,
        model_len: len as u8,
        total_sectors,
        lba28_supported,
    })
}

/// Builds the task-file registers for a 28-bit LBA command. The caller adds
/// the slave-select bit (`0x10`) when the drive is not the master.
pub fn lba28_regs(lba: u32, count: u8) -> Result<Lba28Regs, AtaError> {
    if count == 0 || lba > MAX_LBA28 {
        return Err(AtaError::Unsupported);
    }
    Ok(Lba28Regs {
        drive_select: 0xe0 | (((lba >> 24) & 0x0f) as u8),
        sector_count: count,
        lba_low: (lba & 0xff) as u8,
        lba_mid: ((lba >> 8) & 0xff) as u8,
        lba_high: ((lba >> 16) & 0xff) as u8,
    })
}

/// True when the status register says the drive is busy.
pub fn status_busy(status: u8) -> bool {
    status & 0x80 != 0
}

/// True when the status register says the drive is ready to transfer data.
pub fn status_drq(status: u8) -> bool {
    status & 0x08 != 0
}

/// True when the status register reports an error.
pub fn status_err(status: u8) -> bool {
    status & 0x01 != 0
}

/// True when the status register reports a device fault.
pub fn status_fault(status: u8) -> bool {
    status & 0x20 != 0
}

/// True when the status register says the drive is ready.
pub fn status_ready(status: u8) -> bool {
    status & 0x40 != 0
}

/// True when the status register looks like a floating bus or absent device.
pub fn status_offline_or_floating(status: u8) -> bool {
    status == 0xff
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model_words(text: &[u8]) -> [u16; IDENTIFY_WORDS] {
        let mut words = [0u16; IDENTIFY_WORDS];
        let mut padded = [b' '; 40];
        let count = text.len().min(40);
        padded[..count].copy_from_slice(&text[..count]);
        for (index, pair) in padded.chunks_exact(2).enumerate() {
            words[27 + index] = ((pair[0] as u16) << 8) | pair[1] as u16;
        }
        words
    }

    #[test]
    fn parses_model_and_trims_trailing_spaces() {
        let mut words = model_words(b"QEMU HARDDISK");
        words[60] = 4096;
        let info = parse_identify(&words).unwrap();
        assert_eq!(info.model_str(), "QEMU HARDDISK");
        assert_eq!(info.model_bytes(), b"QEMU HARDDISK");
        assert_eq!(info.model_len as usize, 13);
        assert_eq!(info.total_sectors, 4096);
        assert!(info.model[13..].iter().all(|byte| *byte == 0));

        let words = model_words(b"  DRIVE NAME   ");
        let info = parse_identify(&words_with_sectors(words, 1)).unwrap();
        assert_eq!(info.model_str(), "  DRIVE NAME");
    }

    fn words_with_sectors(mut words: [u16; IDENTIFY_WORDS], sectors: u32) -> [u16; IDENTIFY_WORDS] {
        words[60] = sectors as u16;
        words[61] = (sectors >> 16) as u16;
        words
    }

    #[test]
    fn replaces_non_printable_model_bytes() {
        let mut words = model_words(b"");
        words[27] = 0x0001;
        words[28] = 0x4142;
        words[60] = 8;
        let info = parse_identify(&words).unwrap();
        assert_eq!(info.model_str(), "??AB");
    }

    #[test]
    fn reads_sector_count_from_words_60_and_61() {
        let mut words = model_words(b"DISK");
        words[60] = 0x1234;
        words[61] = 0x0001;
        let info = parse_identify(&words).unwrap();
        assert_eq!(info.total_sectors, 0x0001_1234);
    }

    #[test]
    fn falls_back_to_words_57_and_58() {
        let mut words = model_words(b"DISK");
        words[60] = 0;
        words[61] = 0;
        words[57] = 0x0002;
        words[58] = 0x0003;
        let info = parse_identify(&words).unwrap();
        assert_eq!(info.total_sectors, 0x0003_0002);
    }

    #[test]
    fn reads_lba28_supported_bit() {
        let mut words = words_with_sectors(model_words(b"DISK"), 10);
        assert!(!parse_identify(&words).unwrap().lba28_supported);
        words[49] = 1 << 9;
        assert!(parse_identify(&words).unwrap().lba28_supported);
        words[49] = 1 << 10;
        assert!(!parse_identify(&words).unwrap().lba28_supported);
    }

    #[test]
    fn rejects_zero_identify_and_zero_sector_count() {
        let zero = [0u16; IDENTIFY_WORDS];
        assert_eq!(parse_identify(&zero), Err(AtaError::InvalidIdentify));

        let words = model_words(b"DISK");
        assert_eq!(parse_identify(&words), Err(AtaError::InvalidIdentify));
    }

    #[test]
    fn builds_lba28_registers() {
        let regs = lba28_regs(0x0123_4567, 1).unwrap();
        assert_eq!(regs.drive_select, 0xe1);
        assert_eq!(regs.sector_count, 1);
        assert_eq!(regs.lba_low, 0x67);
        assert_eq!(regs.lba_mid, 0x45);
        assert_eq!(regs.lba_high, 0x23);

        let regs = lba28_regs(0x0abc_def0, 255).unwrap();
        assert_eq!(regs.drive_select, 0xea);
        assert_eq!(regs.sector_count, 255);
        assert_eq!(regs.lba_low, 0xf0);
        assert_eq!(regs.lba_mid, 0xde);
        assert_eq!(regs.lba_high, 0xbc);

        let regs = lba28_regs(MAX_LBA28, 1).unwrap();
        assert_eq!(regs.drive_select, 0xef);
        assert_eq!(regs.lba_low, 0xff);
        assert_eq!(regs.lba_mid, 0xff);
        assert_eq!(regs.lba_high, 0xff);
    }

    #[test]
    fn rejects_bad_lba28_requests() {
        assert_eq!(lba28_regs(0, 0), Err(AtaError::Unsupported));
        assert_eq!(lba28_regs(MAX_LBA28 + 1, 1), Err(AtaError::Unsupported));
        assert_eq!(lba28_regs(0x1000_0000, 1), Err(AtaError::Unsupported));
    }

    #[test]
    fn status_helpers_check_the_right_bits() {
        assert!(status_busy(0x80));
        assert!(!status_busy(0x40));
        assert!(status_drq(0x08));
        assert!(!status_drq(0x04));
        assert!(status_err(0x01));
        assert!(!status_err(0x02));
        assert!(status_fault(0x20));
        assert!(!status_fault(0x10));
        assert!(status_ready(0x40));
        assert!(!status_ready(0x00));
        assert!(status_offline_or_floating(0xff));
        assert!(!status_offline_or_floating(0xfe));
        assert!(!status_offline_or_floating(0x00));
    }
}
