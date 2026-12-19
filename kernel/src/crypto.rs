//! Pure cryptography for AegisFS encryption at rest.
//!
//! This module is a from-scratch `no_std` implementation of the standard
//! algorithms needed by the encrypted disk format:
//!
//! - SHA-256 (FIPS 180-4)
//! - HMAC-SHA256 (RFC 2104) and PBKDF2-HMAC-SHA256 (RFC 8018)
//! - ChaCha20 and Poly1305 (RFC 8439)
//! - AEAD ChaCha20-Poly1305 (RFC 8439, section 2.8)
//!
//! It is checked against published test vectors in the tests below. It has
//! not had an external audit. No hardware instructions are required.

use alloc::vec::Vec;

/// Key size in bytes for ChaCha20 and Poly1305.
pub const KEY_LEN: usize = 32;
/// Nonce size in bytes for the RFC 8439 ChaCha20 construction.
pub const NONCE_LEN: usize = 12;
/// Authentication tag size in bytes.
pub const TAG_LEN: usize = 16;
/// SHA-256 digest size in bytes.
pub const SHA256_LEN: usize = 32;

// ---------------------------------------------------------------------------
// SHA-256
// ---------------------------------------------------------------------------

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
    0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
    0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
    0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
    0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
    0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
    0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
    0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
    0xc67178f2,
];

const SHA256_H0: [u32; 8] = [
    0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
    0x5be0cd19,
];

fn sha256_compress(state: &mut [u32; 8], block: &[u8; 64]) {
    let mut w = [0u32; 64];
    for (index, word) in w.iter_mut().take(16).enumerate() {
        let start = index * 4;
        *word = u32::from_be_bytes([
            block[start],
            block[start + 1],
            block[start + 2],
            block[start + 3],
        ]);
    }
    for index in 16..64 {
        let s0 = w[index - 15].rotate_right(7) ^ w[index - 15].rotate_right(18) ^ (w[index - 15] >> 3);
        let s1 = w[index - 2].rotate_right(17) ^ w[index - 2].rotate_right(19) ^ (w[index - 2] >> 10);
        w[index] = w[index - 16]
            .wrapping_add(s0)
            .wrapping_add(w[index - 7])
            .wrapping_add(s1);
    }

    let mut a = state[0];
    let mut b = state[1];
    let mut c = state[2];
    let mut d = state[3];
    let mut e = state[4];
    let mut f = state[5];
    let mut g = state[6];
    let mut h = state[7];

    for index in 0..64 {
        let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
        let ch = (e & f) ^ ((!e) & g);
        let temp1 = h
            .wrapping_add(s1)
            .wrapping_add(ch)
            .wrapping_add(SHA256_K[index])
            .wrapping_add(w[index]);
        let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
        let maj = (a & b) ^ (a & c) ^ (b & c);
        let temp2 = s0.wrapping_add(maj);

        h = g;
        g = f;
        f = e;
        e = d.wrapping_add(temp1);
        d = c;
        c = b;
        b = a;
        a = temp1.wrapping_add(temp2);
    }

    state[0] = state[0].wrapping_add(a);
    state[1] = state[1].wrapping_add(b);
    state[2] = state[2].wrapping_add(c);
    state[3] = state[3].wrapping_add(d);
    state[4] = state[4].wrapping_add(e);
    state[5] = state[5].wrapping_add(f);
    state[6] = state[6].wrapping_add(g);
    state[7] = state[7].wrapping_add(h);
}

/// Streaming SHA-256 hasher.
#[derive(Clone)]
pub struct Sha256 {
    state: [u32; 8],
    buffer: [u8; 64],
    buffer_len: usize,
    total_len: u64,
}

impl Default for Sha256 {
    fn default() -> Self {
        Self::new()
    }
}

impl Sha256 {
    pub fn new() -> Self {
        Self {
            state: SHA256_H0,
            buffer: [0u8; 64],
            buffer_len: 0,
            total_len: 0,
        }
    }

    pub fn update(&mut self, data: &[u8]) {
        self.total_len = self.total_len.wrapping_add(data.len() as u64);
        let mut offset = 0usize;
        if self.buffer_len > 0 {
            let take = (64 - self.buffer_len).min(data.len());
            self.buffer[self.buffer_len..self.buffer_len + take].copy_from_slice(&data[..take]);
            self.buffer_len += take;
            offset += take;
            if self.buffer_len == 64 {
                let block = self.buffer;
                sha256_compress(&mut self.state, &block);
                self.buffer_len = 0;
            }
        }
        while offset + 64 <= data.len() {
            let mut block = [0u8; 64];
            block.copy_from_slice(&data[offset..offset + 64]);
            sha256_compress(&mut self.state, &block);
            offset += 64;
        }
        if offset < data.len() {
            let remaining = data.len() - offset;
            self.buffer[..remaining].copy_from_slice(&data[offset..]);
            self.buffer_len = remaining;
        }
    }

    pub fn finalize(mut self) -> [u8; SHA256_LEN] {
        let bit_len = self.total_len.wrapping_mul(8);
        self.buffer[self.buffer_len] = 0x80;
        self.buffer_len += 1;
        if self.buffer_len > 56 {
            for byte in self.buffer[self.buffer_len..].iter_mut() {
                *byte = 0;
            }
            let block = self.buffer;
            sha256_compress(&mut self.state, &block);
            self.buffer_len = 0;
        }
        for byte in self.buffer[self.buffer_len..56].iter_mut() {
            *byte = 0;
        }
        self.buffer[56..64].copy_from_slice(&bit_len.to_be_bytes());
        let block = self.buffer;
        sha256_compress(&mut self.state, &block);

        let mut out = [0u8; SHA256_LEN];
        for (index, word) in self.state.iter().enumerate() {
            out[index * 4..index * 4 + 4].copy_from_slice(&word.to_be_bytes());
        }
        out
    }
}

/// One-shot SHA-256.
pub fn sha256(data: &[u8]) -> [u8; SHA256_LEN] {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hasher.finalize()
}

// ---------------------------------------------------------------------------
// HMAC-SHA256 and PBKDF2-HMAC-SHA256
// ---------------------------------------------------------------------------

/// HMAC-SHA256 with the standard 64-byte block size.
pub fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; SHA256_LEN] {
    let mut block = [0u8; 64];
    if key.len() > 64 {
        let digest = sha256(key);
        block[..SHA256_LEN].copy_from_slice(&digest);
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for index in 0..64 {
        ipad[index] ^= block[index];
        opad[index] ^= block[index];
    }
    let mut inner = Sha256::new();
    inner.update(&ipad);
    inner.update(data);
    let inner_digest = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(&opad);
    outer.update(&inner_digest);
    outer.finalize()
}

/// PBKDF2 with HMAC-SHA256 as the pseudo-random function.
///
/// `iterations` of 0 is treated as 1.
pub fn pbkdf2_hmac_sha256(password: &[u8], salt: &[u8], iterations: u32, out: &mut [u8]) {
    let iterations = iterations.max(1);
    let blocks = out.len().div_ceil(SHA256_LEN);
    let mut block_index: u32 = 1;
    for block in 1..=blocks {
        let mut message = Vec::with_capacity(salt.len() + 4);
        message.extend_from_slice(salt);
        message.extend_from_slice(&block_index.to_be_bytes());
        let mut u = hmac_sha256(password, &message);
        let mut t = u;
        for _ in 1..iterations {
            u = hmac_sha256(password, &u);
            for (t_byte, u_byte) in t.iter_mut().zip(u.iter()) {
                *t_byte ^= *u_byte;
            }
        }
        let start = (block - 1) * SHA256_LEN;
        let end = (start + SHA256_LEN).min(out.len());
        out[start..end].copy_from_slice(&t[..end - start]);
        block_index = block_index.wrapping_add(1);
    }
}

// ---------------------------------------------------------------------------
// ChaCha20
// ---------------------------------------------------------------------------

fn quarter_round(state: &mut [u32; 16], a: usize, b: usize, c: usize, d: usize) {
    state[a] = state[a].wrapping_add(state[b]);
    state[d] = (state[d] ^ state[a]).rotate_left(16);
    state[c] = state[c].wrapping_add(state[d]);
    state[b] = (state[b] ^ state[c]).rotate_left(12);
    state[a] = state[a].wrapping_add(state[b]);
    state[d] = (state[d] ^ state[a]).rotate_left(8);
    state[c] = state[c].wrapping_add(state[d]);
    state[b] = (state[b] ^ state[c]).rotate_left(7);
}

/// One 64-byte ChaCha20 keystream block (RFC 8439, section 2.3).
pub fn chacha20_block(key: &[u8; KEY_LEN], counter: u32, nonce: &[u8; NONCE_LEN]) -> [u8; 64] {
    let mut state = [0u32; 16];
    state[0] = 0x6170_7865;
    state[1] = 0x3320_646e;
    state[2] = 0x7962_2d32;
    state[3] = 0x6b20_6574;
    for (index, chunk) in key.chunks_exact(4).enumerate() {
        state[4 + index] = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
    }
    state[12] = counter;
    for (index, chunk) in nonce.chunks_exact(4).enumerate() {
        state[13 + index] = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
    }
    let initial = state;
    for _ in 0..10 {
        quarter_round(&mut state, 0, 4, 8, 12);
        quarter_round(&mut state, 1, 5, 9, 13);
        quarter_round(&mut state, 2, 6, 10, 14);
        quarter_round(&mut state, 3, 7, 11, 15);
        quarter_round(&mut state, 0, 5, 10, 15);
        quarter_round(&mut state, 1, 6, 11, 12);
        quarter_round(&mut state, 2, 7, 8, 13);
        quarter_round(&mut state, 3, 4, 9, 14);
    }
    let mut out = [0u8; 64];
    for index in 0..16 {
        let word = state[index].wrapping_add(initial[index]);
        out[index * 4..index * 4 + 4].copy_from_slice(&word.to_le_bytes());
    }
    out
}

/// XORs `data` in place with the ChaCha20 keystream starting at `counter`.
pub fn chacha20_xor(key: &[u8; KEY_LEN], counter: u32, nonce: &[u8; NONCE_LEN], data: &mut [u8]) {
    let mut block_counter = counter;
    for chunk in data.chunks_mut(64) {
        let keystream = chacha20_block(key, block_counter, nonce);
        for (byte, key_byte) in chunk.iter_mut().zip(keystream.iter()) {
            *byte ^= *key_byte;
        }
        block_counter = block_counter.wrapping_add(1);
    }
}

// ---------------------------------------------------------------------------
// Poly1305
// ---------------------------------------------------------------------------

fn le_u32(data: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        data[offset],
        data[offset + 1],
        data[offset + 2],
        data[offset + 3],
    ])
}

/// Poly1305 one-time authenticator (RFC 8439, section 2.5).
pub fn poly1305(key: &[u8; 32], msg: &[u8]) -> [u8; TAG_LEN] {
    const MASK: u32 = 0x3ff_ffff;
    let r0 = le_u32(key, 0) & MASK;
    let r1 = (le_u32(key, 3) >> 2) & 0x3ff_ff03;
    let r2 = (le_u32(key, 6) >> 4) & 0x3ff_c0ff;
    let r3 = (le_u32(key, 9) >> 6) & 0x3f0_3fff;
    let r4 = (le_u32(key, 12) >> 8) & 0x00f_ffff;
    let s1 = r1 * 5;
    let s2 = r2 * 5;
    let s3 = r3 * 5;
    let s4 = r4 * 5;

    let mut h0: u32 = 0;
    let mut h1: u32 = 0;
    let mut h2: u32 = 0;
    let mut h3: u32 = 0;
    let mut h4: u32 = 0;

    let mut offset = 0usize;
    while offset < msg.len() {
        let block_len = (msg.len() - offset).min(16);
        let mut block = [0u8; 16];
        block[..block_len].copy_from_slice(&msg[offset..offset + block_len]);
        // Full blocks have the implicit high bit 2^128 (limb 4 bit 24); a
        // shorter final block gets a 0x01 byte right after its last byte.
        let hibit: u32 = if block_len == 16 {
            1 << 24
        } else {
            block[block_len] = 1;
            0
        };

        h0 = h0.wrapping_add(le_u32(&block, 0) & MASK);
        h1 = h1.wrapping_add((le_u32(&block, 3) >> 2) & MASK);
        h2 = h2.wrapping_add((le_u32(&block, 6) >> 4) & MASK);
        h3 = h3.wrapping_add((le_u32(&block, 9) >> 6) & MASK);
        h4 = h4.wrapping_add((le_u32(&block, 12) >> 8) | hibit);

        let d0 = (h0 as u64) * (r0 as u64)
            + (h1 as u64) * (s4 as u64)
            + (h2 as u64) * (s3 as u64)
            + (h3 as u64) * (s2 as u64)
            + (h4 as u64) * (s1 as u64);
        let d1 = (h0 as u64) * (r1 as u64)
            + (h1 as u64) * (r0 as u64)
            + (h2 as u64) * (s4 as u64)
            + (h3 as u64) * (s3 as u64)
            + (h4 as u64) * (s2 as u64);
        let d2 = (h0 as u64) * (r2 as u64)
            + (h1 as u64) * (r1 as u64)
            + (h2 as u64) * (r0 as u64)
            + (h3 as u64) * (s4 as u64)
            + (h4 as u64) * (s3 as u64);
        let d3 = (h0 as u64) * (r3 as u64)
            + (h1 as u64) * (r2 as u64)
            + (h2 as u64) * (r1 as u64)
            + (h3 as u64) * (r0 as u64)
            + (h4 as u64) * (s4 as u64);
        let d4 = (h0 as u64) * (r4 as u64)
            + (h1 as u64) * (r3 as u64)
            + (h2 as u64) * (r2 as u64)
            + (h3 as u64) * (r1 as u64)
            + (h4 as u64) * (r0 as u64);

        let mask64 = u64::from(MASK);
        let mut carry: u64 = d0 >> 26;
        h0 = (d0 & mask64) as u32;
        let d1 = d1 + carry;
        carry = d1 >> 26;
        h1 = (d1 & mask64) as u32;
        let d2 = d2 + carry;
        carry = d2 >> 26;
        h2 = (d2 & mask64) as u32;
        let d3 = d3 + carry;
        carry = d3 >> 26;
        h3 = (d3 & mask64) as u32;
        let d4 = d4 + carry;
        carry = d4 >> 26;
        h4 = (d4 & mask64) as u32;

        // Fold the carry out of limb 4 back into limb 0 in 64-bit arithmetic
        // before splitting it again, so nothing is truncated.
        let folded = u64::from(h0) + carry * 5;
        h0 = (folded & mask64) as u32;
        h1 = h1.wrapping_add((folded >> 26) as u32);
        offset += 16;
    }

    // Full carry chain before the final reduction.
    let mut carry = h1 >> 26;
    h1 &= MASK;
    h2 = h2.wrapping_add(carry);
    carry = h2 >> 26;
    h2 &= MASK;
    h3 = h3.wrapping_add(carry);
    carry = h3 >> 26;
    h3 &= MASK;
    h4 = h4.wrapping_add(carry);
    carry = h4 >> 26;
    h4 &= MASK;
    h0 = h0.wrapping_add(carry * 5);
    carry = h0 >> 26;
    h0 &= MASK;
    h1 = h1.wrapping_add(carry);

    // Compute h + (2^130 - 5) and pick it only when h >= p.
    let mut g0 = h0.wrapping_add(5);
    carry = g0 >> 26;
    g0 &= MASK;
    let mut g1 = h1.wrapping_add(carry);
    carry = g1 >> 26;
    g1 &= MASK;
    let mut g2 = h2.wrapping_add(carry);
    carry = g2 >> 26;
    g2 &= MASK;
    let mut g3 = h3.wrapping_add(carry);
    carry = g3 >> 26;
    g3 &= MASK;
    let mut g4 = h4.wrapping_add(carry).wrapping_sub(1 << 26);

    let mask = (g4 >> 31).wrapping_sub(1);
    g0 &= mask;
    g1 &= mask;
    g2 &= mask;
    g3 &= mask;
    g4 &= mask;
    let keep = !mask;
    h0 = (h0 & keep) | g0;
    h1 = (h1 & keep) | g1;
    h2 = (h2 & keep) | g2;
    h3 = (h3 & keep) | g3;
    h4 = (h4 & keep) | g4;

    // Pack the 130-bit value into four 32-bit words and add the key's `s`.
    let w0 = h0 | (h1 << 26);
    let w1 = (h1 >> 6) | (h2 << 20);
    let w2 = (h2 >> 12) | (h3 << 14);
    let w3 = (h3 >> 18) | (h4 << 8);

    let f = u64::from(w0) + u64::from(le_u32(key, 16));
    let o0 = f as u32;
    let f = u64::from(w1) + u64::from(le_u32(key, 20)) + (f >> 32);
    let o1 = f as u32;
    let f = u64::from(w2) + u64::from(le_u32(key, 24)) + (f >> 32);
    let o2 = f as u32;
    let f = u64::from(w3) + u64::from(le_u32(key, 28)) + (f >> 32);
    let o3 = f as u32;

    let mut tag = [0u8; TAG_LEN];
    tag[0..4].copy_from_slice(&o0.to_le_bytes());
    tag[4..8].copy_from_slice(&o1.to_le_bytes());
    tag[8..12].copy_from_slice(&o2.to_le_bytes());
    tag[12..16].copy_from_slice(&o3.to_le_bytes());
    tag
}

// ---------------------------------------------------------------------------
// AEAD ChaCha20-Poly1305
// ---------------------------------------------------------------------------

/// Error returned when authentication fails while opening an AEAD message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AeadError {
    AuthFailed,
}

/// Compares two byte slices without an early exit on the first mismatch.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (left, right) in a.iter().zip(b.iter()) {
        diff |= left ^ right;
    }
    diff == 0
}

fn poly1305_input(aad: &[u8], ciphertext: &[u8]) -> Vec<u8> {
    let aad_pad = (16 - (aad.len() % 16)) % 16;
    let ct_pad = (16 - (ciphertext.len() % 16)) % 16;
    let mut input = Vec::with_capacity(aad.len() + aad_pad + ciphertext.len() + ct_pad + 16);
    input.extend_from_slice(aad);
    input.resize(input.len() + aad_pad, 0);
    input.extend_from_slice(ciphertext);
    input.resize(input.len() + ct_pad, 0);
    input.extend_from_slice(&(aad.len() as u64).to_le_bytes());
    input.extend_from_slice(&(ciphertext.len() as u64).to_le_bytes());
    input
}

fn aead_tag(
    key: &[u8; KEY_LEN],
    nonce: &[u8; NONCE_LEN],
    aad: &[u8],
    ciphertext: &[u8],
) -> [u8; TAG_LEN] {
    let block0 = chacha20_block(key, 0, nonce);
    let mut one_time_key = [0u8; KEY_LEN];
    one_time_key.copy_from_slice(&block0[..KEY_LEN]);
    let input = poly1305_input(aad, ciphertext);
    poly1305(&one_time_key, &input)
}

/// Encrypts `plaintext` and authenticates `aad` with ChaCha20-Poly1305.
/// Returns the ciphertext and the 16-byte tag.
pub fn aead_seal(
    key: &[u8; KEY_LEN],
    nonce: &[u8; NONCE_LEN],
    aad: &[u8],
    plaintext: &[u8],
) -> (Vec<u8>, [u8; TAG_LEN]) {
    let mut ciphertext = plaintext.to_vec();
    chacha20_xor(key, 1, nonce, &mut ciphertext);
    let tag = aead_tag(key, nonce, aad, &ciphertext);
    (ciphertext, tag)
}

/// Verifies the tag and decrypts a ChaCha20-Poly1305 message. The tag is
/// checked in constant time before any plaintext is returned.
pub fn aead_open(
    key: &[u8; KEY_LEN],
    nonce: &[u8; NONCE_LEN],
    aad: &[u8],
    ciphertext: &[u8],
    tag: &[u8; TAG_LEN],
) -> Result<Vec<u8>, AeadError> {
    let expected = aead_tag(key, nonce, aad, ciphertext);
    if !constant_time_eq(&expected, tag) {
        return Err(AeadError::AuthFailed);
    }
    let mut plaintext = ciphertext.to_vec();
    chacha20_xor(key, 1, nonce, &mut plaintext);
    Ok(plaintext)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(bytes: &[u8]) -> alloc::string::String {
        use core::fmt::Write;
        let mut out = alloc::string::String::new();
        for byte in bytes {
            let _ = write!(&mut out, "{:02x}", byte);
        }
        out
    }

    fn from_hex(text: &str) -> Vec<u8> {
        let bytes = text.as_bytes();
        let mut out = Vec::with_capacity(bytes.len() / 2);
        let mut index = 0;
        while index + 1 < bytes.len() {
            let high = (bytes[index] as char).to_digit(16).unwrap() as u8;
            let low = (bytes[index + 1] as char).to_digit(16).unwrap() as u8;
            out.push((high << 4) | low);
            index += 2;
        }
        out
    }

    #[test]
    fn sha256_matches_fips_vectors() {
        assert_eq!(hex(&sha256(b"")), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        assert_eq!(hex(&sha256(b"abc")), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(
            hex(&sha256(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq")),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
        // One million 'a' characters.
        let mut hasher = Sha256::new();
        for _ in 0..1000 {
            hasher.update(&[b'a'; 1000]);
        }
        assert_eq!(
            hex(&hasher.finalize()),
            "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
        );
    }

    #[test]
    fn sha256_streaming_matches_one_shot() {
        let data: Vec<u8> = (0..=255u8).cycle().take(1000).collect();
        let one_shot = sha256(&data);
        for split in [1usize, 7, 55, 56, 63, 64, 65, 127, 128, 500] {
            let mut hasher = Sha256::new();
            let mut offset = 0;
            while offset < data.len() {
                let end = (offset + split).min(data.len());
                hasher.update(&data[offset..end]);
                offset = end;
            }
            assert_eq!(hasher.finalize(), one_shot, "split size {}", split);
        }
    }

    #[test]
    fn hmac_sha256_matches_rfc4231() {
        let key = [0x0bu8; 20];
        assert_eq!(
            hex(&hmac_sha256(&key, b"Hi There")),
            "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"
        );
        assert_eq!(
            hex(&hmac_sha256(b"Jefe", b"what do ya want for nothing?")),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
        // RFC 4231 case 6: key longer than the 64-byte block size.
        let long_key = [0xaau8; 131];
        assert_eq!(
            hex(&hmac_sha256(
                &long_key,
                b"Test Using Larger Than Block-Size Key - Hash Key First"
            )),
            "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54"
        );
    }

    #[test]
    fn pbkdf2_hmac_sha256_matches_known_vectors() {
        let mut out = [0u8; 32];
        pbkdf2_hmac_sha256(b"password", b"salt", 1, &mut out);
        assert_eq!(hex(&out), "120fb6cffcf8b32c43e7225256c4f837a86548c92ccc35480805987cb70be17b");
        pbkdf2_hmac_sha256(b"password", b"salt", 2, &mut out);
        assert_eq!(hex(&out), "ae4d0c95af6b46d32d0adff928f06dd02a303f8ef3c251dfd6e2d85a95474c43");
        pbkdf2_hmac_sha256(b"password", b"salt", 4096, &mut out);
        assert_eq!(hex(&out), "c5e478d59288c841aa530db6845c4c8d962893a001ce4e11a4963873aa98134a");

        let mut long = [0u8; 64];
        pbkdf2_hmac_sha256(b"passwd", b"salt", 1, &mut long);
        assert_eq!(
            hex(&long),
            "55ac046e56e3089fec1691c22544b605f94185216dde0465e68b9d57c20dacbc49ca9cccf179b645991664b39d77ef317c71b845b1e30bd509112041d3a19783"
        );
        // Zero iterations behaves like one.
        let mut zero = [0u8; 32];
        pbkdf2_hmac_sha256(b"password", b"salt", 0, &mut zero);
        pbkdf2_hmac_sha256(b"password", b"salt", 1, &mut out);
        assert_eq!(zero, out);
    }

    #[test]
    fn chacha20_block_matches_rfc8439() {
        let mut key = [0u8; 32];
        for (index, byte) in key.iter_mut().enumerate() {
            *byte = index as u8;
        }
        let nonce = [0, 0, 0, 9, 0, 0, 0, 0x4a, 0, 0, 0, 0];
        let block = chacha20_block(&key, 1, &nonce);
        assert_eq!(
            hex(&block),
            "10f1e7e4d13b5915500fdd1fa32071c4c7d1f4c733c068030422aa9ac3d46c4ed2826446079faa0914c2d705d98b02a2b5129cd1de164eb9cbd083e8a2503c4e"
        );
    }

    #[test]
    fn chacha20_encryption_matches_rfc8439() {
        let mut key = [0u8; 32];
        for (index, byte) in key.iter_mut().enumerate() {
            *byte = index as u8;
        }
        let nonce = [0, 0, 0, 0, 0, 0, 0, 0x4a, 0, 0, 0, 0];
        let mut data = b"Ladies and Gentlemen of the class of '99: If I could offer you only one tip for the future, sunscreen would be it.".to_vec();
        chacha20_xor(&key, 1, &nonce, &mut data);
        assert_eq!(
            hex(&data),
            "6e2e359a2568f98041ba0728dd0d6981e97e7aec1d4360c20a27afccfd9fae0bf91b65c5524733ab8f593dabcd62b3571639d624e65152ab8f530c359f0861d807ca0dbf500d6a6156a38e088a22b65e52bc514d16ccf806818ce91ab77937365af90bbf74a35be6b40b8eedf2785e42874d"
        );
        // XOR is its own inverse.
        chacha20_xor(&key, 1, &nonce, &mut data);
        assert_eq!(
            &data[..],
            b"Ladies and Gentlemen of the class of '99: If I could offer you only one tip for the future, sunscreen would be it."
        );
    }

    #[test]
    fn poly1305_matches_rfc8439() {
        let key_bytes = from_hex("85d6be7857556d337f4452fe42d506a80103808afb0db2fd4abff6af4149f51b");
        let mut key = [0u8; 32];
        key.copy_from_slice(&key_bytes);
        let tag = poly1305(&key, b"Cryptographic Forum Research Group");
        assert_eq!(hex(&tag), "a8061dc1305136c6c22b8baf0c0127a9");
    }

    #[test]
    fn aead_matches_rfc8439_and_detects_tampering() {
        let key_bytes = from_hex("808182838485868788898a8b8c8d8e8f909192939495969798999a9b9c9d9e9f");
        let nonce_bytes = from_hex("070000004041424344454647");
        let aad = from_hex("50515253c0c1c2c3c4c5c6c7");
        let plaintext = b"Ladies and Gentlemen of the class of '99: If I could offer you only one tip for the future, sunscreen would be it.";
        let mut key = [0u8; 32];
        key.copy_from_slice(&key_bytes);
        let mut nonce = [0u8; 12];
        nonce.copy_from_slice(&nonce_bytes);

        let (ciphertext, tag) = aead_seal(&key, &nonce, &aad, plaintext);
        assert_eq!(
            hex(&ciphertext),
            "d31a8d34648e60db7b86afbc53ef7ec2a4aded51296e08fea9e2b5a736ee62d63dbea45e8ca9671282fafb69da92728b1a71de0a9e060b2905d6a5b67ecd3b3692ddbd7f2d778b8c9803aee328091b58fab324e4fad675945585808b4831d7bc3ff4def08e4b7a9de576d26586cec64b6116"
        );
        assert_eq!(hex(&tag), "1ae10b594f09e26a7e902ecbd0600691");
        assert_eq!(
            aead_open(&key, &nonce, &aad, &ciphertext, &tag).unwrap(),
            plaintext
        );

        // Flip one ciphertext byte, one tag byte and one AAD byte.
        let mut bad_ciphertext = ciphertext.clone();
        bad_ciphertext[10] ^= 0x01;
        assert_eq!(
            aead_open(&key, &nonce, &aad, &bad_ciphertext, &tag),
            Err(AeadError::AuthFailed)
        );
        let mut bad_tag = tag;
        bad_tag[15] ^= 0x80;
        assert_eq!(
            aead_open(&key, &nonce, &aad, &ciphertext, &bad_tag),
            Err(AeadError::AuthFailed)
        );
        let mut bad_aad = aad.clone();
        bad_aad[0] ^= 0x01;
        assert_eq!(
            aead_open(&key, &nonce, &bad_aad, &ciphertext, &tag),
            Err(AeadError::AuthFailed)
        );
        // Wrong nonce fails too.
        let mut wrong_nonce = nonce;
        wrong_nonce[0] ^= 0x01;
        assert_eq!(
            aead_open(&key, &wrong_nonce, &aad, &ciphertext, &tag),
            Err(AeadError::AuthFailed)
        );
    }

    #[test]
    fn aead_handles_empty_and_padded_lengths() {
        let key = [7u8; 32];
        let nonce = [9u8; 12];
        for aad_len in [0usize, 1, 15, 16, 17, 31] {
            for text_len in [0usize, 1, 15, 16, 17, 63, 64, 65, 200] {
                let aad = vec![0xa5u8; aad_len];
                let plaintext = vec![0x3cu8; text_len];
                let (ciphertext, tag) = aead_seal(&key, &nonce, &aad, &plaintext);
                assert_eq!(ciphertext.len(), plaintext.len());
                let opened = aead_open(&key, &nonce, &aad, &ciphertext, &tag).unwrap();
                assert_eq!(opened, plaintext);
            }
        }
    }

    #[test]
    fn constant_time_eq_compares_bytes() {
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"ab"));
        assert!(constant_time_eq(b"", b""));
    }
}
