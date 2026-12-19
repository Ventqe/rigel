//! Kernel filesystem instance, boot self-test and encrypted data-disk helpers.
//!
//! The pure tree logic lives in `kernel::fs`, the legacy image format in
//! `kernel::fsdisk`, the encrypted format v2 in `kernel::vault`, and the block
//! device in `ata_driver`. This module owns the live filesystem behind an
//! interrupt-safe lock, the data-disk encryption state and the derived key for
//! an unlocked disk. Results are copied out before the shell prints them, so
//! the lock is never held during disk I/O or console output.

use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use kernel::ata::SECTOR_SIZE as ATA_SECTOR_SIZE;
use kernel::block::{BlockDevice, bytes_for_sectors, sectors_for_bytes};
use kernel::crypto::constant_time_eq;
use kernel::fs::{DirEntry, FileSystem, FsError, FsStats, NodeMeta, TreeEntry};
use kernel::perms::{self, Actor};
use kernel::fsdisk;
use kernel::vault::{self, KEY_LEN, NONCE_LEN, SALT_LEN, VaultError};

use crate::ata_driver;
use crate::kheap;
use crate::rng;
use crate::sync::SpinLock;

/// Largest image the kernel will read back into memory.
const MAX_IMAGE_BYTES: usize = 2 * 1024 * 1024;
/// Header (512 bytes) plus the tag and tail padding sector (512 bytes).
const VAULT_OVERHEAD: usize = vault::HEADER_LEN + vault::SECTOR_SIZE;

static FILESYSTEM: SpinLock<Option<FileSystem>> = SpinLock::new(None);
static SYNC_NOTE: SpinLock<Option<String>> = SpinLock::new(None);

/// Records the last sync message for the Status window and `status`.
pub fn record_sync_note(note: &str) {
    *SYNC_NOTE.lock() = Some(String::from(note));
}

/// Last sync message in this session, if any.
pub fn sync_note() -> Option<String> {
    SYNC_NOTE.lock().clone()
}
static DISK_MODE: SpinLock<DiskMode> = SpinLock::new(DiskMode::Unknown);
static VAULT_KEY: SpinLock<Option<VaultKey>> = SpinLock::new(None);

/// Encryption state of the data disk for the current boot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiskMode {
    /// The data disk has not been inspected yet.
    Unknown,
    NoDataDisk,
    /// Blank or unformatted disk: the next sync sets a passphrase.
    Blank,
    /// Old unencrypted v1 image loaded: the next sync encrypts it.
    LegacyV1,
    /// Encrypted v2 disk with the key in memory.
    Encrypted,
    /// Encrypted v2 disk locked after wrong passphrases at boot.
    Locked,
}

/// Derived key material kept in memory for an unlocked v2 disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct VaultKey {
    key: [u8; KEY_LEN],
    salt: [u8; SALT_LEN],
    iterations: u32,
}

/// What the data disk contains, from the boot inspection of its header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BootDisk {
    NoDataDisk,
    ReadError(&'static str),
    Invalid(&'static str),
    LegacyV1,
    EncryptedV2,
}

/// Result of a successful restore (legacy or encrypted).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RestoreInfo {
    pub files: usize,
    pub bytes: usize,
    /// True when the image used the legacy filesystem format v1 and was
    /// migrated to owner-owned nodes with safe default modes.
    pub legacy_image: bool,
}

/// Result of a successful encrypted `sync`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyncReport {
    pub disk_bytes: usize,
    pub sectors: usize,
    pub image_bytes: usize,
    pub encrypted: bool,
}

/// Result of a successful `format confirm`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FormatReport {
    pub wiped_bytes: u64,
}

/// State summary for the `crypt` command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CryptoInfo {
    pub mode: DiskMode,
    pub iterations: Option<u32>,
}

fn set_mode(mode: DiskMode) {
    *DISK_MODE.lock() = mode;
}

pub fn disk_mode() -> DiskMode {
    *DISK_MODE.lock()
}

/// True when the next `sync` must ask for a new passphrase (blank or v1 disk).
pub fn needs_passphrase_for_sync() -> bool {
    matches!(disk_mode(), DiskMode::Blank | DiskMode::LegacyV1)
}

fn locked_error() -> &'static str {
    "data disk is locked; reboot to retry the passphrase or run 'format confirm'"
}

fn no_disk_error() -> &'static str {
    "no data disk (secondary master not present)"
}

/// Creates the live filesystem. Call after the kernel heap is ready.
pub fn init() -> Result<(), &'static str> {
    let mut slot = FILESYSTEM.lock();
    if slot.is_some() {
        return Err("filesystem is already initialized");
    }
    *slot = Some(FileSystem::new());
    Ok(())
}

/// Runs the boot self-test on a temporary filesystem and checks that the
/// kernel heap returns to its starting used-byte count.
pub fn self_test() -> Result<(), &'static str> {
    let baseline = kheap::stats().used_bytes;
    {
        let mut fs = FileSystem::new();
        fs.mkdir("/selftest")
            .map_err(|_| "filesystem self-test could not create a folder")?;
        fs.write_file("/selftest/hello.txt", b"Aegis filesystem self-test")
            .map_err(|_| "filesystem self-test could not write a file")?;
        let data = fs
            .read_file("/selftest/hello.txt")
            .map_err(|_| "filesystem self-test could not read the file back")?;
        if data != b"Aegis filesystem self-test" {
            return Err("filesystem self-test read back the wrong bytes");
        }
        fs.remove_file("/selftest/hello.txt")
            .map_err(|_| "filesystem self-test could not remove the file")?;
        fs.rmdir("/selftest")
            .map_err(|_| "filesystem self-test could not remove the folder")?;
    }
    let after = kheap::stats().used_bytes;
    if after != baseline {
        return Err("filesystem self-test did not return heap usage to baseline");
    }
    Ok(())
}

fn disk_geometry<D: BlockDevice>(disk: &mut D) -> Result<(usize, usize), String> {
    let sector_size = disk.sector_size() as usize;
    if sector_size != fsdisk::SECTOR_SIZE || sector_size != ATA_SECTOR_SIZE {
        return Err(format!("unexpected sector size {}", sector_size));
    }
    let capacity = bytes_for_sectors(disk.sector_count(), sector_size)
        .and_then(|bytes| usize::try_from(bytes).ok())
        .ok_or_else(|| String::from("data disk size is out of range"))?;
    Ok((sector_size, capacity))
}

/// Reads the first data-disk sector and reports which image kind it holds.
/// Sets the disk mode for the unencrypted/blank cases; the caller restores the
/// filesystem for legacy v1 and encrypted v2 images.
pub fn inspect_boot_disk() -> BootDisk {
    let Some(mut disk) = ata_driver::data_drive() else {
        set_mode(DiskMode::NoDataDisk);
        return BootDisk::NoDataDisk;
    };
    let sector_size = disk.sector_size() as usize;
    if sector_size != fsdisk::SECTOR_SIZE || sector_size != ATA_SECTOR_SIZE {
        set_mode(DiskMode::Unknown);
        return BootDisk::ReadError("unexpected sector size");
    }
    let mut header = [0u8; fsdisk::SECTOR_SIZE];
    if let Err(error) = disk.read_sectors(0, &mut header) {
        set_mode(DiskMode::Unknown);
        return BootDisk::ReadError(error.as_str());
    }
    if vault::has_magic(&header) {
        set_mode(DiskMode::Encrypted);
        return match vault::parse_header(&header) {
            Ok(_) => BootDisk::EncryptedV2,
            Err(error) => {
                set_mode(DiskMode::Blank);
                BootDisk::Invalid(error.as_str())
            }
        };
    }
    if header.starts_with(&fsdisk::MAGIC) {
        return match fsdisk::image_len_from_header(&header) {
            Ok(_) => BootDisk::LegacyV1,
            Err(error) => {
                set_mode(DiskMode::Blank);
                BootDisk::Invalid(error.as_str())
            }
        };
    }
    set_mode(DiskMode::Blank);
    BootDisk::Invalid("Bad magic")
}

/// Loads a legacy unencrypted v1 image into memory and marks the disk as
/// legacy, so the next `sync` asks for a passphrase and encrypts it.
pub fn restore_legacy_v1() -> Result<RestoreInfo, String> {
    let Some(mut disk) = ata_driver::data_drive() else {
        return Err(String::from(no_disk_error()));
    };
    let (sector_size, _capacity) = disk_geometry(&mut disk)?;
    let disk_sectors = disk.sector_count();
    let mut header = [0u8; fsdisk::SECTOR_SIZE];
    disk.read_sectors(0, &mut header)
        .map_err(|error| format!("read failed ({})", error.as_str()))?;
    let total = fsdisk::image_len_from_header(&header).map_err(|error| String::from(error.as_str()))?;
    if total > MAX_IMAGE_BYTES {
        return Err(String::from("Image too large for disk"));
    }
    let sectors = sectors_for_bytes(total, sector_size)
        .ok_or_else(|| String::from("Image too large for disk"))?;
    if sectors > disk_sectors {
        return Err(String::from("Truncated image"));
    }
    let image_len = sectors
        .checked_mul(sector_size as u64)
        .filter(|len| *len <= MAX_IMAGE_BYTES as u64)
        .ok_or_else(|| String::from("Image too large for disk"))?;
    let mut image = vec![0u8; image_len as usize];
    disk.read_sectors(0, &mut image)
        .map_err(|error| format!("read failed ({})", error.as_str()))?;
    let decoded = fsdisk::decode_with_info(&image).map_err(|error| String::from(error.as_str()))?;
    let legacy_image = decoded.legacy_v1;
    let restored = decoded.fs;
    let stats = restored.stats();
    *FILESYSTEM.lock() = Some(restored);
    *VAULT_KEY.lock() = None;
    set_mode(DiskMode::LegacyV1);
    Ok(RestoreInfo {
        files: stats.files,
        bytes: stats.bytes,
        legacy_image,
    })
}

/// Reads the encrypted v2 image, derives the key from `passphrase`, checks the
/// authentication tag, decrypts and decodes the filesystem. Nothing is loaded
/// unless the tag verifies; on failure the filesystem stays empty.
pub fn unlock_encrypted(passphrase: &str) -> Result<RestoreInfo, String> {
    let Some(mut disk) = ata_driver::data_drive() else {
        return Err(String::from(no_disk_error()));
    };
    let (sector_size, _capacity) = disk_geometry(&mut disk)?;
    let disk_sectors = disk.sector_count();
    let mut header = [0u8; fsdisk::SECTOR_SIZE];
    disk.read_sectors(0, &mut header)
        .map_err(|error| format!("read failed ({})", error.as_str()))?;
    let total =
        vault::image_len_from_header(&header).map_err(|error| String::from(error.as_str()))?;
    if total > MAX_IMAGE_BYTES {
        return Err(String::from(VaultError::TooLarge.as_str()));
    }
    let sectors = sectors_for_bytes(total, sector_size)
        .ok_or_else(|| String::from(VaultError::TooLarge.as_str()))?;
    if sectors > disk_sectors {
        return Err(String::from(VaultError::Truncated.as_str()));
    }
    let image_len = sectors
        .checked_mul(sector_size as u64)
        .filter(|len| *len <= MAX_IMAGE_BYTES as u64)
        .ok_or_else(|| String::from(VaultError::TooLarge.as_str()))?;
    let mut image = vec![0u8; image_len as usize];
    disk.read_sectors(0, &mut image)
        .map_err(|error| format!("read failed ({})", error.as_str()))?;
    let opened =
        vault::open_image(&image, passphrase).map_err(|error| String::from(error.as_str()))?;
    // The tag verified, so a decode failure means the authenticated plaintext
    // is not a valid v1 image. Treat it like a damaged image and load nothing.
    let decoded = fsdisk::decode_with_info(&opened.plaintext)
        .map_err(|_| String::from(VaultError::AuthFailed.as_str()))?;
    let legacy_image = decoded.legacy_v1;
    let restored = decoded.fs;
    let stats = restored.stats();
    *FILESYSTEM.lock() = Some(restored);
    *VAULT_KEY.lock() = Some(VaultKey {
        key: opened.key,
        salt: opened.salt,
        iterations: opened.iterations,
    });
    set_mode(DiskMode::Encrypted);
    Ok(RestoreInfo {
        files: stats.files,
        bytes: stats.bytes,
        legacy_image,
    })
}

/// Locks the data disk for this boot after too many wrong passphrases. The
/// in-memory filesystem is reset to empty, the key is dropped and sync/passwd
/// refuse to write until `format confirm` or a reboot.
pub fn lock_disk() {
    *VAULT_KEY.lock() = None;
    *FILESYSTEM.lock() = Some(FileSystem::new());
    set_mode(DiskMode::Locked);
}

/// Encodes the live filesystem into a sector-padded v1 image that leaves room
/// for the v2 header and trailer on a disk of `capacity` bytes.
fn encode_for_encrypted_disk(fs: &FileSystem, capacity: usize) -> Result<Vec<u8>, String> {
    if capacity <= VAULT_OVERHEAD {
        return Err(String::from("data disk is too small for an encrypted image"));
    }
    fsdisk::encode(fs, capacity - VAULT_OVERHEAD)
        .map_err(|error| format!("could not encode filesystem ({})", error.as_str()))
}

fn encode_live(capacity: usize) -> Result<Vec<u8>, String> {
    let mut slot = FILESYSTEM.lock();
    let fs = slot
        .as_mut()
        .ok_or_else(|| String::from("filesystem is not initialized"))?;
    encode_for_encrypted_disk(fs, capacity)
}

fn write_encrypted_image<D: BlockDevice>(
    disk: &mut D,
    sector_size: usize,
    plain: &[u8],
    encrypted: &[u8],
) -> Result<SyncReport, String> {
    let image_bytes = fsdisk::image_len_from_header(plain).unwrap_or(plain.len());
    let sectors = encrypted.len() / sector_size;
    disk.write_sectors(0, encrypted)
        .map_err(|error| format!("write failed ({})", error.as_str()))?;
    disk.flush()
        .map_err(|error| format!("flush failed ({})", error.as_str()))?;
    Ok(SyncReport {
        disk_bytes: encrypted.len(),
        sectors,
        image_bytes,
        encrypted: true,
    })
}

/// First `sync` on a blank or legacy v1 disk: validates the passphrase, makes
/// a fresh random salt, nonce and key, encrypts the filesystem into format v2,
/// writes and flushes it, and keeps the key in memory.
pub fn sync_with_new_passphrase(passphrase: &str) -> Result<SyncReport, String> {
    if let Err(error) = vault::validate_passphrase(passphrase) {
        return Err(String::from(error.as_str()));
    }
    match disk_mode() {
        DiskMode::Blank | DiskMode::LegacyV1 => {}
        DiskMode::Locked => return Err(String::from(locked_error())),
        DiskMode::NoDataDisk => return Err(String::from(no_disk_error())),
        DiskMode::Encrypted => {
            return Err(String::from(
                "data disk is already encrypted; use sync or passwd",
            ));
        }
        DiskMode::Unknown => return Err(String::from("data disk state is unknown")),
    }
    let Some(mut disk) = ata_driver::data_drive() else {
        return Err(String::from(no_disk_error()));
    };
    let (sector_size, capacity) = disk_geometry(&mut disk)?;
    let plain = encode_live(capacity)?;
    let salt: [u8; SALT_LEN] = rng::random_bytes();
    let nonce: [u8; NONCE_LEN] = rng::random_bytes();
    let iterations = vault::DEFAULT_ITERATIONS;
    let key = vault::derive_key(passphrase, &salt, iterations);
    let encrypted = vault::encrypt_with_key(&plain, &key, salt, nonce, iterations, capacity)
        .map_err(|error| format!("could not encrypt filesystem ({})", error.as_str()))?;
    let report = write_encrypted_image(&mut disk, sector_size, &plain, &encrypted)?;
    *VAULT_KEY.lock() = Some(VaultKey {
        key,
        salt,
        iterations,
    });
    set_mode(DiskMode::Encrypted);
    Ok(report)
}

/// Encodes the live filesystem and writes it to the data disk with the stored
/// key and salt and a fresh random nonce per write, then flushes the ATA
/// cache. The filesystem lock is released before any disk I/O.
pub fn sync_to_disk() -> Result<SyncReport, String> {
    match disk_mode() {
        DiskMode::Encrypted => {}
        DiskMode::Locked => return Err(String::from(locked_error())),
        DiskMode::NoDataDisk => return Err(String::from(no_disk_error())),
        DiskMode::Blank | DiskMode::LegacyV1 => {
            return Err(String::from("a passphrase is needed to encrypt the data disk"));
        }
        DiskMode::Unknown => return Err(String::from("data disk state is unknown")),
    }
    let vault_key = match *VAULT_KEY.lock() {
        Some(key) => key,
        None => return Err(String::from(locked_error())),
    };
    let Some(mut disk) = ata_driver::data_drive() else {
        return Err(String::from(no_disk_error()));
    };
    let (sector_size, capacity) = disk_geometry(&mut disk)?;
    let plain = encode_live(capacity)?;
    let nonce: [u8; NONCE_LEN] = rng::random_bytes();
    let encrypted = vault::encrypt_with_key(
        &plain,
        &vault_key.key,
        vault_key.salt,
        nonce,
        vault_key.iterations,
        capacity,
    )
    .map_err(|error| format!("could not encrypt filesystem ({})", error.as_str()))?;
    write_encrypted_image(&mut disk, sector_size, &plain, &encrypted)
}

/// Checks `current` against the in-memory derived key of an unlocked v2 disk.
pub fn check_passphrase(current: &str) -> Result<(), String> {
    match disk_mode() {
        DiskMode::Encrypted => {
            let Some(vault_key) = *VAULT_KEY.lock() else {
                return Err(String::from(locked_error()));
            };
            let derived = vault::derive_key(current, &vault_key.salt, vault_key.iterations);
            if constant_time_eq(&derived, &vault_key.key) {
                Ok(())
            } else {
                Err(String::from("Wrong passphrase"))
            }
        }
        DiskMode::Locked => Err(String::from(locked_error())),
        DiskMode::Blank | DiskMode::LegacyV1 => Err(String::from(
            "data disk is not encrypted yet; run sync to set a passphrase",
        )),
        DiskMode::NoDataDisk => Err(String::from(no_disk_error())),
        DiskMode::Unknown => Err(String::from("data disk state is unknown")),
    }
}

/// Re-encrypts the unlocked disk with a new random salt, nonce and a key for
/// `new_passphrase`, then replaces the in-memory key material.
pub fn reencrypt_with_new_passphrase(new_passphrase: &str) -> Result<SyncReport, String> {
    if let Err(error) = vault::validate_passphrase(new_passphrase) {
        return Err(String::from(error.as_str()));
    }
    match disk_mode() {
        DiskMode::Encrypted => {}
        DiskMode::Locked => return Err(String::from(locked_error())),
        DiskMode::NoDataDisk => return Err(String::from(no_disk_error())),
        DiskMode::Blank | DiskMode::LegacyV1 => {
            return Err(String::from(
                "data disk is not encrypted yet; run sync to set a passphrase",
            ));
        }
        DiskMode::Unknown => return Err(String::from("data disk state is unknown")),
    }
    let Some(mut disk) = ata_driver::data_drive() else {
        return Err(String::from(no_disk_error()));
    };
    let (sector_size, capacity) = disk_geometry(&mut disk)?;
    let plain = encode_live(capacity)?;
    let salt: [u8; SALT_LEN] = rng::random_bytes();
    let nonce: [u8; NONCE_LEN] = rng::random_bytes();
    let iterations = vault::DEFAULT_ITERATIONS;
    let key = vault::derive_key(new_passphrase, &salt, iterations);
    let encrypted = vault::encrypt_with_key(&plain, &key, salt, nonce, iterations, capacity)
        .map_err(|error| format!("could not encrypt filesystem ({})", error.as_str()))?;
    let report = write_encrypted_image(&mut disk, sector_size, &plain, &encrypted)?;
    *VAULT_KEY.lock() = Some(VaultKey {
        key,
        salt,
        iterations,
    });
    set_mode(DiskMode::Encrypted);
    Ok(report)
}

/// Wipes the old image sectors with zeros, flushes the disk, clears the
/// in-memory filesystem, forgets the key and returns the disk to the blank
/// state. No image is written; the next sync asks for a new passphrase.
pub fn format_disk() -> Result<FormatReport, String> {
    let Some(mut disk) = ata_driver::data_drive() else {
        return Err(String::from(no_disk_error()));
    };
    let (sector_size, _capacity) = disk_geometry(&mut disk)?;
    let total_sectors = disk.sector_count();

    let mut header = [0u8; fsdisk::SECTOR_SIZE];
    let old_sectors = match disk.read_sectors(0, &mut header) {
        Ok(()) => {
            let known_len = if vault::has_magic(&header) {
                vault::image_len_from_header(&header).ok()
            } else if header.starts_with(&fsdisk::MAGIC) {
                fsdisk::image_len_from_header(&header).ok()
            } else {
                None
            };
            known_len
                .and_then(|total| sectors_for_bytes(total, sector_size))
                .filter(|sectors| *sectors > 0 && *sectors <= total_sectors)
                .unwrap_or(total_sectors)
        }
        Err(_) => total_sectors,
    };

    let zero = [0u8; fsdisk::SECTOR_SIZE];
    for lba in 0..old_sectors {
        disk.write_sectors(lba, &zero)
            .map_err(|error| format!("wipe failed at sector {} ({})", lba, error.as_str()))?;
    }
    disk.flush()
        .map_err(|error| format!("flush failed ({})", error.as_str()))?;

    *FILESYSTEM.lock() = Some(FileSystem::new());
    *VAULT_KEY.lock() = None;
    set_mode(DiskMode::Blank);

    Ok(FormatReport {
        wiped_bytes: old_sectors.saturating_mul(sector_size as u64),
    })
}

/// One-line encryption summary for the `disk` command.
pub fn encryption_summary() -> String {
    match disk_mode() {
        DiskMode::NoDataDisk => String::from("no data disk"),
        DiskMode::Unknown => String::from("not inspected"),
        DiskMode::Blank => String::from(
            "not encrypted (blank or unformatted data disk; the next sync sets a passphrase)",
        ),
        DiskMode::LegacyV1 => String::from(
            "not encrypted (legacy format v1; the next sync sets a passphrase)",
        ),
        DiskMode::Encrypted => match VAULT_KEY.lock().as_ref() {
            Some(key) => format!(
                "encrypted format v2 (ChaCha20-Poly1305, PBKDF2-HMAC-SHA256, {} iterations), unlocked",
                key.iterations
            ),
            None => String::from("encrypted format v2 (locked)"),
        },
        DiskMode::Locked => String::from("encrypted format v2 (locked)"),
    }
}

pub fn crypto_info() -> CryptoInfo {
    let mode = disk_mode();
    let iterations = match mode {
        DiskMode::Encrypted => VAULT_KEY.lock().as_ref().map(|key| key.iterations),
        _ => None,
    };
    CryptoInfo { mode, iterations }
}

fn with_fs<R>(f: impl FnOnce(&mut FileSystem) -> R) -> Result<R, &'static str> {
    let mut slot = FILESYSTEM.lock();
    let fs = slot.as_mut().ok_or("filesystem is not initialized")?;
    Ok(f(fs))
}

// --------------------------------------------------------------------------
// Permission-checked operations for the logged-in user (shell and GUI)
// --------------------------------------------------------------------------

pub fn current_actor() -> Actor {
    crate::auth::actor()
}

pub fn mkdir(path: &str) -> Result<(), FsError> {
    let actor = current_actor();
    let result = with_fs(|fs| fs.mkdir_as(actor, path)).unwrap_or(Err(FsError::NotFound));
    if result.is_ok() {
        bump_revision();
    }
    result
}

pub fn rmdir(path: &str) -> Result<(), FsError> {
    let actor = current_actor();
    let result = with_fs(|fs| fs.rmdir_as(actor, path)).unwrap_or(Err(FsError::NotFound));
    if result.is_ok() {
        bump_revision();
    }
    result
}

pub fn write(path: &str, text: &str) -> Result<(), FsError> {
    let actor = current_actor();
    let result = with_fs(|fs| fs.write_file_as(actor, path, text.as_bytes()))
        .unwrap_or(Err(FsError::NotFound));
    if result.is_ok() {
        bump_revision();
    }
    result
}

/// Creates or overwrites an uploaded program. New files get mode 0755 so the
/// uploader can run them; an existing file keeps its mode and needs write
/// permission. Still in memory until `sync`.
pub fn write_put(path: &str, bytes: &[u8]) -> Result<(), FsError> {
    let actor = current_actor();
    with_fs(|fs| fs.write_file_as_with_mode(actor, path, bytes, Some(0o755)))
        .unwrap_or(Err(FsError::NotFound))
}

pub fn append(path: &str, text: &str) -> Result<(), FsError> {
    let actor = current_actor();
    with_fs(|fs| fs.append_file_as(actor, path, text.as_bytes()))
        .unwrap_or(Err(FsError::NotFound))
}

pub fn remove(path: &str) -> Result<(), FsError> {
    let actor = current_actor();
    let result = with_fs(|fs| fs.remove_file_as(actor, path)).unwrap_or(Err(FsError::NotFound));
    if result.is_ok() {
        bump_revision();
    }
    result
}

/// Changes whenever the in-memory filesystem is changed (create, write,
/// rename, delete). The GUI uses this to auto-refresh the Files list.
pub fn revision() -> u64 {
    REVISION.load(core::sync::atomic::Ordering::Acquire)
}

pub fn bump_revision() {
    REVISION.fetch_add(1, core::sync::atomic::Ordering::AcqRel);
}

static REVISION: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(1);

/// Renames a file or folder with the current user's permissions.
pub fn rename(old_path: &str, new_path: &str) -> Result<(), FsError> {
    let actor = current_actor();
    let result = with_fs(|fs| fs.rename_as(actor, old_path, new_path)).unwrap_or(Err(FsError::NotFound));
    if result.is_ok() {
        bump_revision();
    }
    result
}

/// Lists the entries the current user may read. Returns the visible entries
/// and the count of hidden entries (permission denied).
pub fn list_visible(path: &str) -> Result<(Vec<DirEntry>, usize), FsError> {
    let actor = current_actor();
    let entries = list(path)?;
    let mut visible = Vec::new();
    let mut hidden = 0usize;
    for entry in entries {
        // Folders stay visible so the user gets a clear permission denial when
        // they try to open one; unreadable files are hidden.
        let allowed = if entry.is_folder {
            true
        } else {
            crate::perms::allowed(entry.mode, entry.uid, entry.gid, actor, crate::perms::READ)
        };
        if allowed {
            visible.push(entry);
        } else {
            hidden += 1;
        }
    }
    Ok((visible, hidden))
}

/// Total bytes of the data disk, or 0 when no disk is present.
pub fn disk_capacity_bytes() -> u64 {
    match crate::ata_driver::data_info() {
        Some(info) => info.total_sectors as u64 * 512,
        None => 0,
    }
}

/// Returns true when the logged-in user may write `path` (existing file) or
/// create it in its parent folder.
pub fn can_write(path: &str) -> bool {
    let actor = current_actor();
    let existing = with_fs(|fs| fs.stat_as(actor, path))
        .ok()
        .and_then(|result| result.ok());
    if let Some(meta) = existing {
        if !meta.is_folder {
            return crate::perms::allowed(
                meta.mode,
                meta.uid,
                meta.gid,
                actor,
                crate::perms::WRITE,
            );
        }
    }
    // New file: check write on the parent folder.
    match path.rfind('/') {
        Some(0) => true,
        Some(index) => {
            let parent = with_fs(|fs| fs.stat_as(actor, &path[..index]))
                .ok()
                .and_then(|result| result.ok());
            match parent {
                Some(meta) if meta.is_folder => crate::perms::allowed(
                    meta.mode,
                    meta.uid,
                    meta.gid,
                    actor,
                    crate::perms::WRITE,
                ),
                _ => false,
            }
        }
        None => false,
    }
}

pub fn read(path: &str) -> Result<Vec<u8>, FsError> {
    let actor = current_actor();
    with_fs(|fs| fs.read_file_as(actor, path).map(|bytes| bytes.to_vec()))
        .unwrap_or(Err(FsError::NotFound))
}

pub fn list(path: &str) -> Result<Vec<DirEntry>, FsError> {
    let actor = current_actor();
    with_fs(|fs| fs.list_dir_as(actor, path)).unwrap_or(Err(FsError::NotFound))
}

pub fn tree() -> Result<Vec<TreeEntry>, FsError> {
    let actor = current_actor();
    with_fs(|fs| fs.tree_as(actor)).unwrap_or(Err(FsError::NotFound))
}

pub fn stats() -> Result<FsStats, FsError> {
    with_fs(|fs| fs.stats()).map_err(|_| FsError::NotFound)
}

pub fn stat(path: &str) -> Result<NodeMeta, FsError> {
    let actor = current_actor();
    with_fs(|fs| fs.stat_as(actor, path)).unwrap_or(Err(FsError::NotFound))
}

pub fn chmod(path: &str, mode: u16) -> Result<(), FsError> {
    let actor = current_actor();
    with_fs(|fs| fs.chmod_as(actor, path, mode)).unwrap_or(Err(FsError::NotFound))
}

pub fn chown(path: &str, uid: u32, gid: u32) -> Result<(), FsError> {
    let actor = current_actor();
    with_fs(|fs| fs.chown_as(actor, path, uid, gid)).unwrap_or(Err(FsError::NotFound))
}

// --------------------------------------------------------------------------
// Actor-explicit operations (user-program syscalls run with the uid of the
// user who started the program)
// --------------------------------------------------------------------------

pub fn read_as(actor: Actor, path: &str) -> Result<Vec<u8>, FsError> {
    with_fs(|fs| fs.read_file_as(actor, path).map(|bytes| bytes.to_vec()))
        .unwrap_or(Err(FsError::NotFound))
}

pub fn write_bytes_as(actor: Actor, path: &str, bytes: &[u8]) -> Result<(), FsError> {
    let result = with_fs(|fs| fs.write_file_as(actor, path, bytes)).unwrap_or(Err(FsError::NotFound));
    if result.is_ok() {
        bump_revision();
    }
    result
}

/// Reads a program for `run`: needs read and execute permission on the file
/// plus traverse permission on every parent folder.
pub fn read_executable_as(actor: Actor, path: &str) -> Result<Vec<u8>, FsError> {
    with_fs(|fs| {
        let meta = fs.stat_as(actor, path)?;
        if meta.is_folder {
            return Err(FsError::NotAFile);
        }
        if !perms::allowed(meta.mode, meta.uid, meta.gid, actor, perms::EXECUTE) {
            return Err(FsError::PermissionDenied);
        }
        fs.read_file_as(actor, path).map(|bytes| bytes.to_vec())
    })
    .unwrap_or(Err(FsError::NotFound))
}

// --------------------------------------------------------------------------
// System / internal operations (accounts store, home folders, decoding)
// --------------------------------------------------------------------------

pub fn read_raw(path: &str) -> Result<Vec<u8>, FsError> {
    with_fs(|fs| fs.read_file(path).map(|bytes| bytes.to_vec())).unwrap_or(Err(FsError::NotFound))
}

pub fn meta_raw(path: &str) -> Result<NodeMeta, FsError> {
    with_fs(|fs| fs.meta(path)).unwrap_or(Err(FsError::NotFound))
}

pub fn mkdir_system(path: &str, uid: u32, gid: u32, mode: u16) -> Result<(), FsError> {
    with_fs(|fs| fs.mkdir_system(path, uid, gid, mode)).unwrap_or(Err(FsError::NotFound))
}

pub fn write_file_system(
    path: &str,
    bytes: &[u8],
    uid: u32,
    gid: u32,
    mode: u16,
) -> Result<(), FsError> {
    with_fs(|fs| fs.write_file_system(path, bytes, uid, gid, mode))
        .unwrap_or(Err(FsError::NotFound))
}

pub fn set_meta_system(path: &str, uid: u32, gid: u32, mode: u16) -> Result<(), FsError> {
    with_fs(|fs| fs.set_meta(path, uid, gid, mode)).unwrap_or(Err(FsError::NotFound))
}

/// Converts file bytes to text for `cat`. Invalid UTF-8 is shown as a marker.
pub fn text_from_bytes(bytes: &[u8]) -> String {
    match core::str::from_utf8(bytes) {
        Ok(text) => String::from(text),
        Err(_) => String::from("<binary data>"),
    }
}
