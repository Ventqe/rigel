//! A small block-device interface shared by the kernel and host tests.
//!
//! A block device has a fixed sector size, a sector count, and operations to
//! read sectors, write sectors and flush its cache. The ATA PIO driver
//! implements this trait; the persistent filesystem uses it through the data
//! disk.

/// Size of one block-device sector in bytes.
pub const SECTOR_SIZE: usize = 512;

/// Errors returned by block-device operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockError {
    NoDevice,
    Timeout,
    Busy,
    OutOfRange,
    BadBuffer,
    IoError,
}

impl BlockError {
    pub fn as_str(self) -> &'static str {
        match self {
            BlockError::NoDevice => "No block device",
            BlockError::Timeout => "Device timeout",
            BlockError::Busy => "Device is busy",
            BlockError::OutOfRange => "Sector range is outside the disk",
            BlockError::BadBuffer => "Buffer is not a whole number of sectors",
            BlockError::IoError => "Device I/O error",
        }
    }
}

/// A sector-addressed block device.
pub trait BlockDevice {
    /// Returns the sector size in bytes.
    fn sector_size(&self) -> u32;

    /// Returns the total number of addressable sectors.
    fn sector_count(&self) -> u64;

    /// Reads `buffer.len() / sector_size` sectors starting at `lba`.
    fn read_sectors(&mut self, lba: u64, buffer: &mut [u8]) -> Result<(), BlockError>;

    /// Writes `data.len() / sector_size` sectors starting at `lba`.
    fn write_sectors(&mut self, lba: u64, data: &[u8]) -> Result<(), BlockError>;

    /// Flushes the device's volatile write cache.
    fn flush(&mut self) -> Result<(), BlockError>;
}

/// Number of sectors needed to hold `bytes` bytes. Returns `None` on overflow
/// or when `sector_size` is zero.
pub fn sectors_for_bytes(bytes: usize, sector_size: usize) -> Option<u64> {
    if sector_size == 0 {
        return None;
    }
    let count = bytes.checked_add(sector_size - 1)? / sector_size;
    Some(count as u64)
}

/// Total byte capacity of `sectors` sectors. Returns `None` on overflow.
pub fn bytes_for_sectors(sectors: u64, sector_size: usize) -> Option<u64> {
    sectors.checked_mul(sector_size as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounds_bytes_up_to_whole_sectors() {
        assert_eq!(sectors_for_bytes(0, 512), Some(0));
        assert_eq!(sectors_for_bytes(1, 512), Some(1));
        assert_eq!(sectors_for_bytes(512, 512), Some(1));
        assert_eq!(sectors_for_bytes(513, 512), Some(2));
        assert_eq!(sectors_for_bytes(1024, 512), Some(2));
        assert_eq!(sectors_for_bytes(10, 0), None);
        assert_eq!(sectors_for_bytes(usize::MAX, 512), None);
    }

    #[test]
    fn converts_sectors_to_bytes_with_overflow_check() {
        assert_eq!(bytes_for_sectors(0, 512), Some(0));
        assert_eq!(bytes_for_sectors(4096, 512), Some(2 * 1024 * 1024));
        assert_eq!(bytes_for_sectors(u64::MAX, 512), None);
    }

    #[test]
    fn block_errors_have_readable_text() {
        for error in [
            BlockError::NoDevice,
            BlockError::Timeout,
            BlockError::Busy,
            BlockError::OutOfRange,
            BlockError::BadBuffer,
            BlockError::IoError,
        ] {
            assert!(!error.as_str().is_empty());
        }
    }
}
