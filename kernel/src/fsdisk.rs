//! AegisFS persistent filesystem image encode/decode.
//!
//! The image is a flat, self-contained snapshot of the in-memory filesystem.
//! A 64-byte header holds a magic value, version, node count, unpadded image
//! length, a CRC-32 checksum of the node records and (version 2) the root
//! folder's owner uid, gid and mode. The node records follow in depth-first
//! sorted preorder and store full absolute paths, owner uid, group gid, mode
//! bits and file data. Everything is padded to a whole 512-byte sector for
//! block-device I/O.
//!
//! Version 2 adds uid/gid/mode metadata. Version 1 images still decode: their
//! nodes are migrated to the admin (uid 0, gid 0) with safe defaults (0755 for
//! folders, 0644 for files). The next `sync` writes version 2.
//!
//! This module is pure and host-testable. It never touches hardware.

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::fs::{FileSystem, MAX_FILE_SIZE, MAX_NODES, MAX_PATH_LEN};

/// Block size of the AegisFS image and the data disk.
pub const SECTOR_SIZE: usize = 512;
/// Fixed size of the image header in bytes.
pub const HEADER_LEN: usize = 64;
/// Magic value at the start of every image.
pub const MAGIC: [u8; 8] = *b"AEGISFS1";
/// Current on-disk format version.
pub const VERSION: u32 = 2;
/// Old legacy format version (still accepted on decode).
pub const LEGACY_VERSION: u32 = 1;

/// Version 1 node record header: kind, reserved, path_len, data_len.
const RECORD_HEADER_V1: usize = 8;
/// Version 2 node record header: kind, reserved, path_len, data_len, uid, gid,
/// mode, reserved.
const RECORD_HEADER_V2: usize = 20;
const KIND_FOLDER: u8 = 1;
const KIND_FILE: u8 = 2;

/// Default mode for folders migrated from a version 1 image.
pub const LEGACY_FOLDER_MODE: u16 = 0o755;
/// Default mode for files migrated from a version 1 image.
pub const LEGACY_FILE_MODE: u16 = 0o644;

/// Errors returned while encoding, validating or decoding an image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormatError {
    BadMagic,
    BadVersion,
    BadLength,
    Truncated,
    BadChecksum,
    BadNode,
    TooLarge,
    TooManyNodes,
}

impl FormatError {
    pub fn as_str(self) -> &'static str {
        match self {
            FormatError::BadMagic => "Bad magic",
            FormatError::BadVersion => "Bad version",
            FormatError::BadLength => "Bad length",
            FormatError::Truncated => "Truncated image",
            FormatError::BadChecksum => "Bad checksum",
            FormatError::BadNode => "Bad node record",
            FormatError::TooLarge => "Image too large for disk",
            FormatError::TooManyNodes => "Too many nodes",
        }
    }
}

fn le_u16(data: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([data[offset], data[offset + 1]])
}

fn le_u32(data: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        data[offset],
        data[offset + 1],
        data[offset + 2],
        data[offset + 3],
    ])
}

fn put_u16(data: &mut [u8], offset: usize, value: u16) {
    data[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
}

fn put_u32(data: &mut [u8], offset: usize, value: u32) {
    data[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

/// Standard IEEE CRC-32 (reflected polynomial 0xEDB88320).
pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for byte in data {
        crc ^= *byte as u32;
        for _ in 0..8 {
            let mask = 0u32.wrapping_sub(crc & 1);
            crc = (crc >> 1) ^ (0xedb8_8320 & mask);
        }
    }
    !crc
}

/// Encodes the filesystem into a sector-padded AegisFS version 2 image.
///
/// `max_bytes` is the capacity of the target disk. If the padded image does
/// not fit, [`FormatError::TooLarge`] is returned.
pub fn encode(fs: &FileSystem, max_bytes: usize) -> Result<Vec<u8>, FormatError> {
    let entries = fs.tree();
    let mut body: Vec<u8> = Vec::new();
    let mut node_count = 0usize;
    let mut stack: Vec<&str> = Vec::new();

    for entry in entries.iter() {
        if entry.depth == 0 {
            continue;
        }
        while stack.len() >= entry.depth {
            stack.pop();
        }
        stack.push(entry.name.as_str());

        if node_count >= MAX_NODES - 1 {
            return Err(FormatError::TooManyNodes);
        }
        node_count += 1;

        let mut path = String::new();
        for component in &stack {
            path.push('/');
            path.push_str(component);
        }
        if path.is_empty() || path.len() > MAX_PATH_LEN || path.len() > u16::MAX as usize {
            return Err(FormatError::BadNode);
        }

        let (kind, data): (u8, &[u8]) = if entry.is_folder {
            (KIND_FOLDER, &[])
        } else {
            let bytes = fs.read_file(&path).map_err(|_| FormatError::BadNode)?;
            (KIND_FILE, bytes)
        };
        if data.len() > MAX_FILE_SIZE || data.len() > u32::MAX as usize {
            return Err(FormatError::BadNode);
        }
        let meta = fs.meta(&path).map_err(|_| FormatError::BadNode)?;

        body.push(kind);
        body.push(0);
        let path_len_at = body.len();
        body.extend_from_slice(&[0, 0]);
        body.extend_from_slice(&(data.len() as u32).to_le_bytes());
        body.extend_from_slice(&meta.uid.to_le_bytes());
        body.extend_from_slice(&meta.gid.to_le_bytes());
        body.extend_from_slice(&(meta.mode & 0o7777).to_le_bytes());
        body.extend_from_slice(&0u16.to_le_bytes());
        put_u16(&mut body, path_len_at, path.len() as u16);
        body.extend_from_slice(path.as_bytes());
        body.extend_from_slice(data);
    }

    let total_bytes = HEADER_LEN.checked_add(body.len()).ok_or(FormatError::TooLarge)?;
    let total_u32 = u32::try_from(total_bytes).map_err(|_| FormatError::TooLarge)?;
    let padded_len = match total_bytes % SECTOR_SIZE {
        0 => total_bytes,
        remainder => total_bytes
            .checked_add(SECTOR_SIZE - remainder)
            .ok_or(FormatError::TooLarge)?,
    };
    if padded_len > max_bytes {
        return Err(FormatError::TooLarge);
    }

    let root = fs.meta("/").map_err(|_| FormatError::BadNode)?;
    let mut image = vec![0u8; padded_len];
    image[0..8].copy_from_slice(&MAGIC);
    put_u32(&mut image, 8, VERSION);
    put_u32(&mut image, 12, HEADER_LEN as u32);
    put_u32(&mut image, 16, node_count as u32);
    put_u32(&mut image, 20, total_u32);
    put_u32(&mut image, 24, 0);
    let checksum = crc32(&body);
    put_u32(&mut image, 28, checksum);
    put_u32(&mut image, 32, root.uid);
    put_u32(&mut image, 36, root.gid);
    put_u16(&mut image, 40, root.mode & 0o7777);
    image[HEADER_LEN..total_bytes].copy_from_slice(&body);
    Ok(image)
}

fn version_from_header(header: &[u8]) -> Result<u32, FormatError> {
    if header.len() < HEADER_LEN {
        return Err(FormatError::Truncated);
    }
    if header[0..8] != MAGIC {
        return Err(FormatError::BadMagic);
    }
    let version = le_u32(header, 8);
    if version != VERSION && version != LEGACY_VERSION {
        return Err(FormatError::BadVersion);
    }
    let header_len = le_u32(header, 12);
    if header_len != HEADER_LEN as u32 {
        return Err(FormatError::BadLength);
    }
    let total = le_u32(header, 20) as usize;
    if total < HEADER_LEN {
        return Err(FormatError::BadLength);
    }
    Ok(version)
}

/// Validates the header and returns the unpadded image length.
///
/// The checksum is not checked here because the caller may need the length
/// first to read the rest of the image from disk.
pub fn image_len_from_header(header: &[u8]) -> Result<usize, FormatError> {
    version_from_header(header)?;
    Ok(le_u32(header, 20) as usize)
}

/// A decoded image plus whether it came from the legacy version 1 format.
pub struct DecodedImage {
    pub fs: FileSystem,
    pub legacy_v1: bool,
}

/// Decodes an AegisFS image (version 1 or 2) and reports legacy status.
///
/// All checks happen before or while building a fresh tree, so an invalid
/// image never returns a partially restored filesystem.
pub fn decode_with_info(image: &[u8]) -> Result<DecodedImage, FormatError> {
    let version = version_from_header(image)?;
    let total_bytes = le_u32(image, 20) as usize;
    if image.len() < total_bytes {
        return Err(FormatError::Truncated);
    }

    let expected_checksum = le_u32(image, 28);
    let actual_checksum = crc32(&image[HEADER_LEN..total_bytes]);
    if expected_checksum != actual_checksum {
        return Err(FormatError::BadChecksum);
    }

    let node_count = le_u32(image, 16) as usize;
    if node_count > MAX_NODES - 1 {
        return Err(FormatError::TooManyNodes);
    }

    let mut fs = FileSystem::new();
    if version == VERSION {
        let root_uid = le_u32(image, 32);
        let root_gid = le_u32(image, 36);
        let root_mode = le_u16(image, 40);
        if root_mode > 0o7777 {
            return Err(FormatError::BadNode);
        }
        fs.set_root_meta(root_uid, root_gid, root_mode);
    }

    let record_header = if version == VERSION {
        RECORD_HEADER_V2
    } else {
        RECORD_HEADER_V1
    };
    let mut offset = HEADER_LEN;
    let mut count = 0usize;
    while offset < total_bytes {
        if offset + record_header > total_bytes {
            return Err(FormatError::BadNode);
        }
        let kind = image[offset];
        let path_len = le_u16(image, offset + 2) as usize;
        let data_len = le_u32(image, offset + 4) as usize;

        if kind != KIND_FOLDER && kind != KIND_FILE {
            return Err(FormatError::BadNode);
        }
        if path_len == 0 || path_len > MAX_PATH_LEN {
            return Err(FormatError::BadNode);
        }
        if data_len > MAX_FILE_SIZE {
            return Err(FormatError::BadNode);
        }
        if kind == KIND_FOLDER && data_len != 0 {
            return Err(FormatError::BadNode);
        }

        let (uid, gid, mode) = if version == VERSION {
            let uid = le_u32(image, offset + 8);
            let gid = le_u32(image, offset + 12);
            let mode = le_u16(image, offset + 16);
            if mode > 0o7777 {
                return Err(FormatError::BadNode);
            }
            (uid, gid, mode)
        } else if kind == KIND_FOLDER {
            (0, 0, LEGACY_FOLDER_MODE)
        } else {
            (0, 0, LEGACY_FILE_MODE)
        };

        let path_start = offset + record_header;
        let path_end = path_start
            .checked_add(path_len)
            .filter(|end| *end <= total_bytes)
            .ok_or(FormatError::BadNode)?;
        let data_end = path_end
            .checked_add(data_len)
            .filter(|end| *end <= total_bytes)
            .ok_or(FormatError::BadNode)?;
        let path = core::str::from_utf8(&image[path_start..path_end])
            .map_err(|_| FormatError::BadNode)?;
        let data = &image[path_end..data_end];

        match kind {
            KIND_FOLDER => {
                fs.mkdir_system(path, uid, gid, mode)
                    .map_err(|_| FormatError::BadNode)?;
            }
            KIND_FILE => {
                fs.write_file_system(path, data, uid, gid, mode)
                    .map_err(|_| FormatError::BadNode)?;
            }
            _ => return Err(FormatError::BadNode),
        }

        count += 1;
        if count > node_count {
            return Err(FormatError::BadLength);
        }
        offset = data_end;
    }

    if offset != total_bytes || count != node_count {
        return Err(FormatError::BadLength);
    }
    Ok(DecodedImage {
        fs,
        legacy_v1: version == LEGACY_VERSION,
    })
}

/// Decodes an AegisFS image (version 1 or 2) into a fresh filesystem.
pub fn decode(image: &[u8]) -> Result<FileSystem, FormatError> {
    Ok(decode_with_info(image)?.fs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode_err(image: &[u8]) -> FormatError {
        match decode(image) {
            Ok(_) => panic!("decode unexpectedly succeeded"),
            Err(error) => error,
        }
    }

    fn sample_fs() -> FileSystem {
        let mut fs = FileSystem::new();
        fs.mkdir("/docs").unwrap();
        fs.mkdir("/docs/sub").unwrap();
        fs.write_file("/docs/notes.txt", b"hello aegis").unwrap();
        fs.write_file("/docs/sub/todo.txt", b"persist me").unwrap();
        fs.write_file("/root.txt", b"").unwrap();
        fs
    }

    /// Builds a raw version 1 image with the old 8-byte record header.
    fn build_v1(records: &[(u8, &str, &[u8])]) -> Vec<u8> {
        let mut body = Vec::new();
        for (kind, path, data) in records {
            body.push(*kind);
            body.push(0);
            body.extend_from_slice(&(path.len() as u16).to_le_bytes());
            body.extend_from_slice(&(data.len() as u32).to_le_bytes());
            body.extend_from_slice(path.as_bytes());
            body.extend_from_slice(data);
        }
        let mut raw = vec![0u8; HEADER_LEN];
        raw[0..8].copy_from_slice(&MAGIC);
        put_u32(&mut raw, 8, LEGACY_VERSION);
        put_u32(&mut raw, 12, HEADER_LEN as u32);
        put_u32(&mut raw, 16, records.len() as u32);
        put_u32(&mut raw, 20, (HEADER_LEN + body.len()) as u32);
        put_u32(&mut raw, 28, crc32(&body));
        raw.extend_from_slice(&body);
        raw
    }

    #[test]
    fn crc32_matches_known_vector() {
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
        assert_eq!(crc32(b""), 0);
    }

    #[test]
    fn round_trip_preserves_tree_contents_and_metadata() {
        let mut fs = sample_fs();
        fs.mkdir_system("/docs/private", 1000, 100, 0o700).unwrap();
        fs.write_file_system("/docs/private/key.txt", b"alice", 1000, 100, 0o600)
            .unwrap();
        fs.chown_as(crate::perms::Actor::owner(), "/docs/notes.txt", 1001, 100)
            .unwrap();
        fs.set_root_meta(0, 0, 0o750);

        let image = encode(&fs, 1024 * 1024).unwrap();
        assert_eq!(image.len() % SECTOR_SIZE, 0);
        assert_eq!(&image[0..8], &MAGIC);
        assert_eq!(le_u32(&image, 8), VERSION);
        let restored = decode(&image).unwrap();

        assert_eq!(
            restored.read_file("/docs/notes.txt").unwrap(),
            b"hello aegis"
        );
        assert_eq!(
            restored.read_file("/docs/sub/todo.txt").unwrap(),
            b"persist me"
        );
        assert_eq!(restored.read_file("/root.txt").unwrap(), b"");
        assert_eq!(restored.list_dir("/docs").unwrap().len(), 3);
        assert_eq!(restored.stats(), fs.stats());
        assert_eq!(restored.tree(), fs.tree());
        assert_eq!(restored.meta("/").unwrap().mode, 0o750);
        assert_eq!(restored.meta("/docs/private").unwrap().uid, 1000);
        assert_eq!(restored.meta("/docs/private").unwrap().gid, 100);
        assert_eq!(restored.meta("/docs/private").unwrap().mode, 0o700);
        assert_eq!(restored.meta("/docs/private/key.txt").unwrap().mode, 0o600);
        assert_eq!(restored.meta("/docs/notes.txt").unwrap().uid, 1001);
        assert!(!decode_with_info(&image).unwrap().legacy_v1);
    }

    #[test]
    fn empty_filesystem_is_one_sector_with_zero_nodes() {
        let fs = FileSystem::new();
        let image = encode(&fs, SECTOR_SIZE).unwrap();
        assert_eq!(image.len(), SECTOR_SIZE);
        assert_eq!(le_u32(&image, 12), HEADER_LEN as u32);
        assert_eq!(le_u32(&image, 16), 0);
        assert_eq!(le_u32(&image, 20), HEADER_LEN as u32);
        assert_eq!(le_u32(&image, 28), 0);
        assert_eq!(image_len_from_header(&image).unwrap(), HEADER_LEN);

        let restored = decode(&image).unwrap();
        assert_eq!(restored.stats(), fs.stats());
        assert!(restored.tree().len() == 1);
        assert_eq!(restored.meta("/").unwrap().mode, 0o755);
    }

    #[test]
    fn legacy_v1_images_load_and_migrate_to_admin_with_safe_defaults() {
        let raw = build_v1(&[
            (KIND_FOLDER, "/docs", b""),
            (KIND_FILE, "/docs/old.txt", b"legacy"),
            (KIND_FILE, "/top.txt", b"top"),
        ]);
        assert_eq!(image_len_from_header(&raw).unwrap(), raw.len());
        let decoded = decode_with_info(&raw).unwrap();
        assert!(decoded.legacy_v1);
        let fs = decoded.fs;
        assert_eq!(fs.read_file("/docs/old.txt").unwrap(), b"legacy");
        let docs = fs.meta("/docs").unwrap();
        assert_eq!((docs.uid, docs.gid, docs.mode), (0, 0, 0o755));
        let old = fs.meta("/docs/old.txt").unwrap();
        assert_eq!((old.uid, old.gid, old.mode), (0, 0, 0o644));
        let root = fs.meta("/").unwrap();
        assert_eq!((root.uid, root.gid, root.mode), (0, 0, 0o755));

        // The migrated tree encodes as version 2 with the same metadata.
        let upgraded = encode(&fs, SECTOR_SIZE * 64).unwrap();
        assert_eq!(le_u32(&upgraded, 8), VERSION);
        let again = decode(&upgraded).unwrap();
        assert_eq!(again.read_file("/docs/old.txt").unwrap(), b"legacy");
        assert_eq!(again.meta("/docs/old.txt").unwrap().mode, 0o644);
    }

    #[test]
    fn rejects_bad_magic() {
        let mut image = encode(&sample_fs(), SECTOR_SIZE * 64).unwrap();
        image[0] = b'X';
        assert_eq!(decode_err(&image), FormatError::BadMagic);
        assert_eq!(image_len_from_header(&image), Err(FormatError::BadMagic));
    }

    #[test]
    fn rejects_bad_version() {
        let mut image = encode(&sample_fs(), SECTOR_SIZE * 64).unwrap();
        put_u32(&mut image, 8, 3);
        assert_eq!(decode_err(&image), FormatError::BadVersion);
    }

    #[test]
    fn rejects_bad_checksum() {
        let mut image = encode(&sample_fs(), SECTOR_SIZE * 64).unwrap();
        // Flip a byte inside the node record region, after the header.
        let index = HEADER_LEN + 2;
        image[index] ^= 0x01;
        assert_eq!(decode_err(&image), FormatError::BadChecksum);
    }

    #[test]
    fn rejects_truncated_images() {
        let image = encode(&sample_fs(), SECTOR_SIZE * 64).unwrap();
        let total = image_len_from_header(&image).unwrap();
        assert!(total > HEADER_LEN);

        let short = &image[..total - 3];
        assert_eq!(decode_err(short), FormatError::Truncated);

        let header_only = &image[..HEADER_LEN];
        assert_eq!(decode_err(header_only), FormatError::Truncated);

        // A header that says the image is 0 bytes long is rejected as bad length.
        let tiny = &image[..HEADER_LEN - 1];
        assert_eq!(decode_err(tiny), FormatError::Truncated);
        assert_eq!(image_len_from_header(tiny), Err(FormatError::Truncated));

        let mut zero_len = image.clone();
        put_u32(&mut zero_len, 20, 10);
        assert_eq!(decode_err(&zero_len), FormatError::BadLength);
    }

    #[test]
    fn rejects_malformed_node_records() {
        // Build a single folder record, then make its kind invalid.
        let image = encode(&sample_fs(), SECTOR_SIZE * 64).unwrap();
        let total = image_len_from_header(&image).unwrap();

        let mut bad_kind = image.clone();
        bad_kind[HEADER_LEN] = 9;
        let checksum = crc32(&bad_kind[HEADER_LEN..total]);
        put_u32(&mut bad_kind, 28, checksum);
        assert_eq!(decode_err(&bad_kind), FormatError::BadNode);

        // Folder with non-zero data length.
        let mut body = Vec::new();
        let path = b"/bad";
        body.push(KIND_FOLDER);
        body.push(0);
        body.extend_from_slice(&(path.len() as u16).to_le_bytes());
        body.extend_from_slice(&1u32.to_le_bytes());
        body.extend_from_slice(&0u32.to_le_bytes());
        body.extend_from_slice(&0u32.to_le_bytes());
        body.extend_from_slice(&0o755u16.to_le_bytes());
        body.extend_from_slice(&0u16.to_le_bytes());
        body.extend_from_slice(path);
        body.push(b'x');
        let mut raw = vec![0u8; HEADER_LEN];
        raw[0..8].copy_from_slice(&MAGIC);
        put_u32(&mut raw, 8, VERSION);
        put_u32(&mut raw, 12, HEADER_LEN as u32);
        put_u32(&mut raw, 16, 1);
        put_u32(&mut raw, 20, (HEADER_LEN + body.len()) as u32);
        put_u32(&mut raw, 28, crc32(&body));
        raw.extend_from_slice(&body);
        assert_eq!(decode_err(&raw), FormatError::BadNode);

        // Path length that runs past the image.
        let mut body = Vec::new();
        body.push(KIND_FILE);
        body.push(0);
        body.extend_from_slice(&200u16.to_le_bytes());
        body.extend_from_slice(&0u32.to_le_bytes());
        body.extend_from_slice(&0u32.to_le_bytes());
        body.extend_from_slice(&0u32.to_le_bytes());
        body.extend_from_slice(&0o644u16.to_le_bytes());
        body.extend_from_slice(&0u16.to_le_bytes());
        body.extend_from_slice(b"/x");
        let mut raw = vec![0u8; HEADER_LEN];
        raw[0..8].copy_from_slice(&MAGIC);
        put_u32(&mut raw, 8, VERSION);
        put_u32(&mut raw, 12, HEADER_LEN as u32);
        put_u32(&mut raw, 16, 1);
        put_u32(&mut raw, 20, (HEADER_LEN + body.len()) as u32);
        put_u32(&mut raw, 28, crc32(&body));
        raw.extend_from_slice(&body);
        assert_eq!(decode_err(&raw), FormatError::BadNode);

        // Bad mode bits in a version 2 record.
        let mut bad_mode = image.clone();
        put_u16(&mut bad_mode, HEADER_LEN + 16, 0o7777 + 1);
        let checksum = crc32(&bad_mode[HEADER_LEN..total]);
        put_u32(&mut bad_mode, 28, checksum);
        assert_eq!(decode_err(&bad_mode), FormatError::BadNode);
    }

    #[test]
    fn rejects_image_larger_than_disk_capacity() {
        let mut fs = FileSystem::new();
        fs.write_file("/big.bin", &vec![0x5au8; 600]).unwrap();
        let full = encode(&fs, SECTOR_SIZE * 64).unwrap();
        assert!(full.len() > SECTOR_SIZE);
        assert_eq!(encode(&fs, SECTOR_SIZE), Err(FormatError::TooLarge));
    }
}
