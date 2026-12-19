//! AegisFS on-disk format v2: passphrase-encrypted, authenticated disk image.
//!
//! Format: a 512-byte header (magic, version, KDF parameters, salt, nonce and
//! lengths), then the encrypted v1 filesystem image, then a 16-byte
//! ChaCha20-Poly1305 tag, then zero tail padding to a whole sector. The whole
//! 512-byte header and the on-disk tail bytes are authenticated as associated
//! data, so any changed byte in the image makes opening fail.
//!
//! This module is pure and host-testable. It never touches hardware, and it
//! never returns plaintext unless the authentication tag verifies.

use alloc::vec::Vec;

use crate::crypto;

/// Block size of the encrypted image and the data disk.
pub const SECTOR_SIZE: usize = 512;
/// Size of the v2 header in bytes.
pub const HEADER_LEN: usize = 512;
/// Magic value at the start of every v2 image.
pub const MAGIC: [u8; 8] = *b"AEGISFS2";
/// On-disk format version.
pub const VERSION: u32 = 2;
/// KDF identifier for PBKDF2-HMAC-SHA256.
pub const KDF_PBKDF2_SHA256: u8 = 1;
/// Salt length in bytes.
pub const SALT_LEN: usize = 16;
/// Nonce length in bytes.
pub const NONCE_LEN: usize = 12;
/// Authentication tag length in bytes.
pub const TAG_LEN: usize = 16;
/// Derived key length in bytes.
pub const KEY_LEN: usize = 32;
/// Default PBKDF2 iteration count stored in new headers.
pub const DEFAULT_ITERATIONS: u32 = 2_000;
/// Shortest accepted passphrase, in bytes.
pub const MIN_PASSPHRASE_LEN: usize = 8;
/// Longest accepted passphrase, in bytes.
pub const MAX_PASSPHRASE_LEN: usize = 128;
/// Largest iteration count accepted from a header (sanity bound so a damaged
/// header cannot make key derivation run for an unbounded time).
pub const MAX_HEADER_ITERATIONS: u32 = 2_000_000;

// Header field offsets.
const OFF_MAGIC: usize = 0;
const OFF_VERSION: usize = 8;
const OFF_HEADER_LEN: usize = 12;
const OFF_KDF: usize = 16;
const OFF_ITERATIONS: usize = 20;
const OFF_SALT: usize = 24;
const OFF_NONCE: usize = 40;
const OFF_CIPHER_LEN: usize = 52;
const OFF_PLAIN_LEN: usize = 56;

/// Errors returned while validating, encrypting or opening a v2 image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VaultError {
    BadMagic,
    BadVersion,
    BadHeader,
    UnsupportedKdf,
    BadIterations,
    BadPlaintext,
    TooLarge,
    Truncated,
    AuthFailed,
    PassphraseEmpty,
    PassphraseTooShort,
    PassphraseTooLong,
}

impl VaultError {
    pub fn as_str(self) -> &'static str {
        match self {
            VaultError::BadMagic => "Bad magic",
            VaultError::BadVersion => "Bad version",
            VaultError::BadHeader => "Bad header",
            VaultError::UnsupportedKdf => "Unsupported KDF",
            VaultError::BadIterations => "Bad iteration count",
            VaultError::BadPlaintext => "Invalid plaintext image",
            VaultError::TooLarge => "Image too large for disk",
            VaultError::Truncated => "Truncated image",
            VaultError::AuthFailed => "Wrong passphrase or damaged image",
            VaultError::PassphraseEmpty => "Passphrase must not be empty",
            VaultError::PassphraseTooShort => "Passphrase must be at least 8 characters",
            VaultError::PassphraseTooLong => "Passphrase is too long (max 128 characters)",
        }
    }
}

impl core::fmt::Display for VaultError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.as_str())
    }
}

fn le_u32(data: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        data[offset],
        data[offset + 1],
        data[offset + 2],
        data[offset + 3],
    ])
}

fn put_u32(data: &mut [u8], offset: usize, value: u32) {
    data[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

/// Checks the passphrase policy: not empty, at least 8 bytes, at most 128.
pub fn validate_passphrase(passphrase: &str) -> Result<(), VaultError> {
    let len = passphrase.len();
    if len == 0 {
        return Err(VaultError::PassphraseEmpty);
    }
    if len < MIN_PASSPHRASE_LEN {
        return Err(VaultError::PassphraseTooShort);
    }
    if len > MAX_PASSPHRASE_LEN {
        return Err(VaultError::PassphraseTooLong);
    }
    Ok(())
}

/// Derives the 32-byte encryption key with PBKDF2-HMAC-SHA256.
pub fn derive_key(passphrase: &str, salt: &[u8; SALT_LEN], iterations: u32) -> [u8; KEY_LEN] {
    let mut key = [0u8; KEY_LEN];
    crypto::pbkdf2_hmac_sha256(
        passphrase.as_bytes(),
        salt,
        iterations.max(1),
        &mut key,
    );
    key
}

/// Parsed v2 header fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    pub iterations: u32,
    pub salt: [u8; SALT_LEN],
    pub nonce: [u8; NONCE_LEN],
    pub cipher_len: usize,
    pub padded_len: usize,
}

/// True when `header` starts with the v2 magic.
pub fn has_magic(header: &[u8]) -> bool {
    header.len() >= MAGIC.len() && header[..MAGIC.len()] == MAGIC
}

fn round_up_sector(len: usize) -> Option<usize> {
    let remainder = len % SECTOR_SIZE;
    if remainder == 0 {
        Some(len)
    } else {
        len.checked_add(SECTOR_SIZE - remainder)
    }
}

/// Validates a v2 header and returns its fields and padded image length.
pub fn parse_header(header: &[u8]) -> Result<Header, VaultError> {
    if header.len() < HEADER_LEN {
        return Err(VaultError::Truncated);
    }
    if header[OFF_MAGIC..OFF_MAGIC + 8] != MAGIC {
        return Err(VaultError::BadMagic);
    }
    if le_u32(header, OFF_VERSION) != VERSION {
        return Err(VaultError::BadVersion);
    }
    if le_u32(header, OFF_HEADER_LEN) != HEADER_LEN as u32 {
        return Err(VaultError::BadHeader);
    }
    if header[OFF_KDF] != KDF_PBKDF2_SHA256 {
        return Err(VaultError::UnsupportedKdf);
    }
    let iterations = le_u32(header, OFF_ITERATIONS);
    if iterations == 0 || iterations > MAX_HEADER_ITERATIONS {
        return Err(VaultError::BadIterations);
    }
    let cipher_len = le_u32(header, OFF_CIPHER_LEN) as usize;
    let plain_len = le_u32(header, OFF_PLAIN_LEN) as usize;
    if cipher_len == 0 || cipher_len % SECTOR_SIZE != 0 || plain_len != cipher_len {
        return Err(VaultError::BadHeader);
    }
    let unpadded = HEADER_LEN
        .checked_add(cipher_len)
        .and_then(|value| value.checked_add(TAG_LEN))
        .ok_or(VaultError::TooLarge)?;
    let padded_len = round_up_sector(unpadded).ok_or(VaultError::TooLarge)?;

    let mut salt = [0u8; SALT_LEN];
    salt.copy_from_slice(&header[OFF_SALT..OFF_SALT + SALT_LEN]);
    let mut nonce = [0u8; NONCE_LEN];
    nonce.copy_from_slice(&header[OFF_NONCE..OFF_NONCE + NONCE_LEN]);

    Ok(Header {
        iterations,
        salt,
        nonce,
        cipher_len,
        padded_len,
    })
}

/// Returns the total sector-padded length of a v2 image from its header.
pub fn image_len_from_header(header: &[u8]) -> Result<usize, VaultError> {
    parse_header(header).map(|header| header.padded_len)
}

/// Smallest number of `SECTOR_SIZE` blocks needed for a v2 image with
/// `cipher_len` encrypted bytes (cipher_len must be sector aligned).
pub fn trailing_padding_len(cipher_len: usize) -> Option<usize> {
    if cipher_len == 0 || cipher_len % SECTOR_SIZE != 0 {
        return None;
    }
    let unpadded = HEADER_LEN.checked_add(cipher_len)?.checked_add(TAG_LEN)?;
    let padded = round_up_sector(unpadded)?;
    padded.checked_sub(unpadded)
}

fn build_header(
    iterations: u32,
    salt: &[u8; SALT_LEN],
    nonce: &[u8; NONCE_LEN],
    cipher_len: usize,
) -> Result<[u8; HEADER_LEN], VaultError> {
    if iterations == 0 || iterations > MAX_HEADER_ITERATIONS {
        return Err(VaultError::BadIterations);
    }
    let cipher_len_u32 = u32::try_from(cipher_len).map_err(|_| VaultError::TooLarge)?;
    let mut header = [0u8; HEADER_LEN];
    header[OFF_MAGIC..OFF_MAGIC + 8].copy_from_slice(&MAGIC);
    put_u32(&mut header, OFF_VERSION, VERSION);
    put_u32(&mut header, OFF_HEADER_LEN, HEADER_LEN as u32);
    header[OFF_KDF] = KDF_PBKDF2_SHA256;
    put_u32(&mut header, OFF_ITERATIONS, iterations);
    header[OFF_SALT..OFF_SALT + SALT_LEN].copy_from_slice(salt);
    header[OFF_NONCE..OFF_NONCE + NONCE_LEN].copy_from_slice(nonce);
    put_u32(&mut header, OFF_CIPHER_LEN, cipher_len_u32);
    put_u32(&mut header, OFF_PLAIN_LEN, cipher_len_u32);
    Ok(header)
}

/// Encrypts a sector-padded v1 image with an existing derived key.
pub fn encrypt_with_key(
    plain_image: &[u8],
    key: &[u8; KEY_LEN],
    salt: [u8; SALT_LEN],
    nonce: [u8; NONCE_LEN],
    iterations: u32,
    max_bytes: usize,
) -> Result<Vec<u8>, VaultError> {
    if plain_image.is_empty() || plain_image.len() % SECTOR_SIZE != 0 {
        return Err(VaultError::BadPlaintext);
    }
    let header = build_header(iterations, &salt, &nonce, plain_image.len())?;
    let tail_len = trailing_padding_len(plain_image.len()).ok_or(VaultError::TooLarge)?;
    let padded_len = HEADER_LEN
        .checked_add(plain_image.len())
        .and_then(|value| value.checked_add(TAG_LEN))
        .and_then(|value| value.checked_add(tail_len))
        .ok_or(VaultError::TooLarge)?;
    if padded_len > max_bytes {
        return Err(VaultError::TooLarge);
    }

    // Associated data: the whole 512-byte header followed by the on-disk tail
    // padding (zeros here). At open time the tail bytes are taken from disk,
    // so changing a tail byte also fails authentication.
    let mut aad = Vec::with_capacity(HEADER_LEN + tail_len);
    aad.extend_from_slice(&header);
    aad.resize(HEADER_LEN + tail_len, 0);

    let (ciphertext, tag) = crypto::aead_seal(key, &nonce, &aad, plain_image);
    let mut image = Vec::with_capacity(padded_len);
    image.extend_from_slice(&header);
    image.extend_from_slice(&ciphertext);
    image.extend_from_slice(&tag);
    image.resize(padded_len, 0);
    Ok(image)
}

/// Validates the passphrase, derives the key with PBKDF2, then encrypts.
pub fn encrypt_image(
    plain_image: &[u8],
    passphrase: &str,
    salt: [u8; SALT_LEN],
    nonce: [u8; NONCE_LEN],
    iterations: u32,
    max_bytes: usize,
) -> Result<Vec<u8>, VaultError> {
    validate_passphrase(passphrase)?;
    let key = derive_key(passphrase, &salt, iterations);
    encrypt_with_key(plain_image, &key, salt, nonce, iterations, max_bytes)
}

/// Result of a successful open.
pub struct OpenedImage {
    pub plaintext: Vec<u8>,
    pub key: [u8; KEY_LEN],
    pub salt: [u8; SALT_LEN],
    pub iterations: u32,
}

/// Validates the header, derives the key and opens the image. Never returns
/// plaintext unless the authentication tag verifies.
pub fn open_image(image: &[u8], passphrase: &str) -> Result<OpenedImage, VaultError> {
    let header = parse_header(image)?;
    if image.len() < header.padded_len {
        return Err(VaultError::Truncated);
    }
    let cipher_end = HEADER_LEN
        .checked_add(header.cipher_len)
        .ok_or(VaultError::TooLarge)?;
    let tag_end = cipher_end.checked_add(TAG_LEN).ok_or(VaultError::TooLarge)?;
    if tag_end > header.padded_len {
        return Err(VaultError::Truncated);
    }
    let key = derive_key(passphrase, &header.salt, header.iterations);

    let mut aad = Vec::with_capacity(HEADER_LEN + (header.padded_len - tag_end));
    aad.extend_from_slice(&image[..HEADER_LEN]);
    aad.extend_from_slice(&image[tag_end..header.padded_len]);

    let mut tag = [0u8; TAG_LEN];
    tag.copy_from_slice(&image[cipher_end..tag_end]);
    let ciphertext = &image[HEADER_LEN..cipher_end];

    let plaintext = crypto::aead_open(&key, &header.nonce, &aad, ciphertext, &tag)
        .map_err(|_| VaultError::AuthFailed)?;
    Ok(OpenedImage {
        plaintext,
        key,
        salt: header.salt,
        iterations: header.iterations,
    })
}

/// Opens the image and returns only the plaintext (used by tests).
pub fn decrypt_image(image: &[u8], passphrase: &str) -> Result<Vec<u8>, VaultError> {
    open_image(image, passphrase).map(|opened| opened.plaintext)
}

/// Re-encrypts with a fresh nonce using the same key, salt and iterations.
pub fn reencrypt_with_key(
    plain_image: &[u8],
    key: &[u8; KEY_LEN],
    salt: [u8; SALT_LEN],
    nonce: [u8; NONCE_LEN],
    iterations: u32,
    max_bytes: usize,
) -> Result<Vec<u8>, VaultError> {
    encrypt_with_key(plain_image, key, salt, nonce, iterations, max_bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::FileSystem;
    use crate::fsdisk;

    const SALT_A: [u8; SALT_LEN] = [0x11; SALT_LEN];
    const SALT_B: [u8; SALT_LEN] = [0x22; SALT_LEN];
    const NONCE_A: [u8; NONCE_LEN] = [0x33; NONCE_LEN];
    const NONCE_B: [u8; NONCE_LEN] = [0x44; NONCE_LEN];
    const PASS: &str = "correct horse battery";
    const ITER: u32 = 4;
    const MAX: usize = 2 * 1024 * 1024;

    fn sample_v1() -> Vec<u8> {
        let mut fs = FileSystem::new();
        fs.mkdir("/docs").unwrap();
        fs.write_file("/docs/a.txt", b"hello encrypted world").unwrap();
        fsdisk::encode(&fs, 1024 * 1024).unwrap()
    }

    fn sealed() -> Vec<u8> {
        encrypt_image(&sample_v1(), PASS, SALT_A, NONCE_A, ITER, MAX).unwrap()
    }

    #[test]
    fn passphrase_policy_rejects_empty_short_and_too_long() {
        assert_eq!(
            validate_passphrase(""),
            Err(VaultError::PassphraseEmpty)
        );
        assert_eq!(
            validate_passphrase("short"),
            Err(VaultError::PassphraseTooShort)
        );
        assert_eq!(
            validate_passphrase("1234567"),
            Err(VaultError::PassphraseTooShort)
        );
        assert_eq!(validate_passphrase("12345678"), Ok(()));
        let max = "a".repeat(MAX_PASSPHRASE_LEN);
        assert_eq!(validate_passphrase(&max), Ok(()));
        let too_long = "a".repeat(MAX_PASSPHRASE_LEN + 1);
        assert_eq!(
            validate_passphrase(&too_long),
            Err(VaultError::PassphraseTooLong)
        );
        assert_eq!(
            encrypt_image(&sample_v1(), "", SALT_A, NONCE_A, ITER, MAX),
            Err(VaultError::PassphraseEmpty)
        );
        assert_eq!(
            encrypt_image(&sample_v1(), "short", SALT_A, NONCE_A, ITER, MAX),
            Err(VaultError::PassphraseTooShort)
        );
    }

    #[test]
    fn derive_key_matches_pbkdf2_directly() {
        let mut expected = [0u8; KEY_LEN];
        crypto::pbkdf2_hmac_sha256(PASS.as_bytes(), &SALT_A, ITER, &mut expected);
        assert_eq!(derive_key(PASS, &SALT_A, ITER), expected);
        assert_ne!(derive_key(PASS, &SALT_A, ITER), derive_key(PASS, &SALT_B, ITER));
    }

    #[test]
    fn round_trip_restores_the_exact_v1_image_and_tree() {
        let v1 = sample_v1();
        let image = encrypt_image(&v1, PASS, SALT_A, NONCE_A, ITER, MAX).unwrap();
        assert_eq!(&image[..8], &MAGIC);
        assert!(has_magic(&image));
        assert_eq!(image.len() % SECTOR_SIZE, 0);
        assert_eq!(le_u32(&image, OFF_VERSION), VERSION);
        assert_eq!(le_u32(&image, OFF_HEADER_LEN), HEADER_LEN as u32);
        assert_eq!(image[OFF_KDF], KDF_PBKDF2_SHA256);
        assert_eq!(le_u32(&image, OFF_ITERATIONS), ITER);
        assert_eq!(image_len_from_header(&image).unwrap(), image.len());
        assert_eq!(parse_header(&image).unwrap().salt, SALT_A);
        assert_eq!(parse_header(&image).unwrap().nonce, NONCE_A);

        assert_ne!(&image[HEADER_LEN..HEADER_LEN + 16], &v1[..16]);
        // The plaintext must not appear in the image.
        let needle = b"hello encrypted world";
        assert!(!image
            .windows(needle.len())
            .any(|window| window == needle));

        let opened = open_image(&image, PASS).unwrap();
        assert_eq!(opened.plaintext, v1);
        assert_eq!(opened.key, derive_key(PASS, &SALT_A, ITER));
        assert_eq!(opened.salt, SALT_A);
        assert_eq!(opened.iterations, ITER);

        let restored = fsdisk::decode(&opened.plaintext).unwrap();
        assert_eq!(
            restored.read_file("/docs/a.txt").unwrap(),
            b"hello encrypted world"
        );
        assert_eq!(decrypt_image(&image, PASS).unwrap(), v1);
    }

    #[test]
    fn salt_and_nonce_change_the_ciphertext_and_tag() {
        let v1 = sample_v1();
        let a = encrypt_image(&v1, PASS, SALT_A, NONCE_A, ITER, MAX).unwrap();
        let same_again = encrypt_with_key(&v1, &derive_key(PASS, &SALT_A, ITER), SALT_A, NONCE_A, ITER, MAX)
            .unwrap();
        let other_salt = encrypt_image(&v1, PASS, SALT_B, NONCE_A, ITER, MAX).unwrap();
        let other_nonce = encrypt_image(&v1, PASS, SALT_A, NONCE_B, ITER, MAX).unwrap();
        // Deterministic for the same inputs (standard cipher, no hidden state).
        assert_eq!(a, same_again);
        assert_ne!(a, other_salt);
        assert_ne!(a, other_nonce);
        assert_ne!(other_salt, other_nonce);
        assert_eq!(decrypt_image(&other_salt, PASS).unwrap(), v1);
        assert_eq!(decrypt_image(&other_nonce, PASS).unwrap(), v1);
    }

    #[test]
    fn wrong_passphrase_is_rejected_and_returns_no_garbage() {
        let image = sealed();
        assert_eq!(
            decrypt_image(&image, "wrong horse battery"),
            Err(VaultError::AuthFailed)
        );
        assert_eq!(decrypt_image(&image, ""), Err(VaultError::AuthFailed));
        assert!(open_image(&image, "correct horse").is_err());
    }

    #[test]
    fn changing_header_fields_is_detected() {
        let image = sealed();
        let mut bad = image.clone();
        bad[1] ^= 0x01;
        assert_eq!(parse_header(&bad), Err(VaultError::BadMagic));

        let mut bad = image.clone();
        put_u32(&mut bad, OFF_VERSION, 3);
        assert_eq!(parse_header(&bad), Err(VaultError::BadVersion));

        let mut bad = image.clone();
        put_u32(&mut bad, OFF_HEADER_LEN, 64);
        assert_eq!(parse_header(&bad), Err(VaultError::BadHeader));

        let mut bad = image.clone();
        bad[OFF_KDF] = 9;
        assert_eq!(parse_header(&bad), Err(VaultError::UnsupportedKdf));

        let mut bad = image.clone();
        put_u32(&mut bad, OFF_ITERATIONS, 0);
        assert_eq!(parse_header(&bad), Err(VaultError::BadIterations));

        let mut bad = image.clone();
        put_u32(&mut bad, OFF_ITERATIONS, MAX_HEADER_ITERATIONS + 1);
        assert_eq!(parse_header(&bad), Err(VaultError::BadIterations));

        // A different but valid iteration count changes the key -> auth fails.
        let mut bad = image.clone();
        put_u32(&mut bad, OFF_ITERATIONS, ITER + 1);
        assert_eq!(decrypt_image(&bad, PASS), Err(VaultError::AuthFailed));

        // Salt, nonce, reserved header bytes and lengths are all authenticated.
        for offset in [OFF_SALT, OFF_SALT + 7, OFF_NONCE, OFF_NONCE + 11] {
            let mut bad = image.clone();
            bad[offset] ^= 0x80;
            assert_eq!(decrypt_image(&bad, PASS), Err(VaultError::AuthFailed));
        }
        for offset in [64usize, 80, 300, HEADER_LEN - 1] {
            let mut bad = image.clone();
            bad[offset] ^= 0x01;
            assert_eq!(decrypt_image(&bad, PASS), Err(VaultError::AuthFailed));
        }
        let mut bad = image.clone();
        put_u32(&mut bad, OFF_CIPHER_LEN, 0);
        assert!(decrypt_image(&bad, PASS).is_err());
        let mut bad = image.clone();
        put_u32(&mut bad, OFF_PLAIN_LEN, ITER);
        assert!(decrypt_image(&bad, PASS).is_err());
    }

    #[test]
    fn changing_ciphertext_tag_or_tail_bytes_is_detected() {
        let image = sealed();
        let cipher_len = parse_header(&image).unwrap().cipher_len;
        let tag_start = HEADER_LEN + cipher_len;
        let tail_start = tag_start + TAG_LEN;
        assert!(tail_start < image.len());

        // Ciphertext: first, middle and last byte.
        for offset in [
            HEADER_LEN,
            HEADER_LEN + cipher_len / 2,
            HEADER_LEN + cipher_len - 1,
        ] {
            let mut bad = image.clone();
            bad[offset] ^= 0x01;
            assert_eq!(decrypt_image(&bad, PASS), Err(VaultError::AuthFailed));
        }

        // Every tag byte.
        for index in 0..TAG_LEN {
            let mut bad = image.clone();
            bad[tag_start + index] ^= 0x40;
            assert_eq!(decrypt_image(&bad, PASS), Err(VaultError::AuthFailed));
        }

        // Tail padding bytes are authenticated as associated data.
        for offset in [tail_start, tail_start + 100, image.len() - 1] {
            let mut bad = image.clone();
            bad[offset] ^= 0x01;
            assert_eq!(decrypt_image(&bad, PASS), Err(VaultError::AuthFailed));
        }
    }

    #[test]
    fn bad_lengths_and_oversized_images_are_rejected() {
        let v1 = sample_v1();
        let image = sealed();

        assert_eq!(decrypt_image(&image[..image.len() - 1], PASS), Err(VaultError::Truncated));
        assert_eq!(
            decrypt_image(&image[..HEADER_LEN - 1], PASS),
            Err(VaultError::Truncated)
        );
        assert_eq!(
            decrypt_image(&image[..HEADER_LEN], PASS),
            Err(VaultError::Truncated)
        );
        assert_eq!(parse_header(&image[..100]), Err(VaultError::Truncated));
        assert_eq!(
            encrypt_image(&v1, PASS, SALT_A, NONCE_A, ITER, SECTOR_SIZE),
            Err(VaultError::TooLarge)
        );
        // Plaintext must be non-empty and sector aligned.
        assert_eq!(
            encrypt_image(&[], PASS, SALT_A, NONCE_A, ITER, MAX),
            Err(VaultError::BadPlaintext)
        );
        assert_eq!(
            encrypt_image(&v1[..v1.len() - 1], PASS, SALT_A, NONCE_A, ITER, MAX),
            Err(VaultError::BadPlaintext)
        );
        assert_eq!(
            encrypt_image(&v1, PASS, SALT_A, NONCE_A, 0, MAX),
            Err(VaultError::BadIterations)
        );
    }

    #[test]
    fn reencrypt_with_new_nonce_keeps_key_and_plaintext() {
        let v1 = sample_v1();
        let first = sealed();
        let opened = open_image(&first, PASS).unwrap();
        let second = reencrypt_with_key(
            &v1,
            &opened.key,
            opened.salt,
            NONCE_B,
            opened.iterations,
            MAX,
        )
        .unwrap();
        assert_ne!(first, second);
        let reopened = open_image(&second, PASS).unwrap();
        assert_eq!(reopened.plaintext, v1);
        assert_eq!(reopened.key, opened.key);
        assert_eq!(reopened.salt, opened.salt);
        assert_eq!(parse_header(&second).unwrap().nonce, NONCE_B);
    }

    #[test]
    fn default_iterations_work_for_encrypt_and_open() {
        assert!(DEFAULT_ITERATIONS >= 1000);
        let v1 = sample_v1();
        let image = encrypt_image(&v1, PASS, SALT_A, NONCE_A, DEFAULT_ITERATIONS, MAX).unwrap();
        assert_eq!(
            parse_header(&image).unwrap().iterations,
            DEFAULT_ITERATIONS
        );
        assert_eq!(decrypt_image(&image, PASS).unwrap(), v1);
        assert_eq!(
            decrypt_image(&image, "incorrect horse battery"),
            Err(VaultError::AuthFailed)
        );
    }

    #[test]
    fn error_messages_are_plain_strings() {
        assert_eq!(VaultError::AuthFailed.as_str(), "Wrong passphrase or damaged image");
        assert_eq!(
            format!("{}", VaultError::PassphraseTooShort),
            "Passphrase must be at least 8 characters"
        );
        assert_eq!(trailing_padding_len(SECTOR_SIZE), Some(496));
        assert_eq!(trailing_padding_len(1), None);
    }
}
