//! Boot-seeded random generator for salts and nonces.
//!
//! The generator is a ChaCha20 keystream with a random key and nonce seeded
//! once at boot. When the CPU (or QEMU) provides RDRAND, the seed is built from
//! RDRAND outputs mixed with the time-stamp counter and PIT ticks through
//! SHA-256. When RDRAND is missing or fails, the fallback seed is built from
//! boot timing jitter (repeated `rdtsc` reads and PIT ticks, mixed through
//! SHA-256). No fixed seed, salt or nonce is ever used. The generator and the
//! timing fallback have not been statistically tested or audited.

use alloc::vec::Vec;

use kernel::crypto::{chacha20_block, sha256};

use crate::interrupts;
use crate::sync::SpinLock;

struct Generator {
    key: [u8; 32],
    nonce: [u8; 12],
    counter: u32,
    seeded: bool,
}

static GENERATOR: SpinLock<Generator> = SpinLock::new(Generator {
    key: [0; 32],
    nonce: [0; 12],
    counter: 0,
    seeded: false,
});

fn read_tsc() -> u64 {
    // SAFETY: RDTSC is available on all x86_64 CPUs.
    unsafe { core::arch::x86_64::_rdtsc() }
}

fn try_rdrand() -> Option<u64> {
    use x86_64::instructions::random::RdRand;
    let rand = RdRand::new()?;
    for _ in 0..8 {
        if let Some(value) = rand.get_u64() {
            return Some(value);
        }
    }
    None
}

fn seed(generator: &mut Generator) {
    let mut material: Vec<u8> = Vec::new();
    material.extend_from_slice(&read_tsc().to_le_bytes());
    material.extend_from_slice(&interrupts::ticks().to_le_bytes());

    // Timing jitter: repeated time-stamp counter reads and PIT ticks folded
    // together. This is the fallback entropy source when RDRAND is absent.
    let mut accum: u64 = 0x9e37_79b9_7f4a_7c15;
    for index in 0..64u64 {
        let stamp = read_tsc();
        let tick = interrupts::ticks();
        accum = accum
            .rotate_left(7)
            ^ stamp.wrapping_mul(0x9e37_79b9_7f4a_7c15)
            ^ tick.wrapping_add(index);
    }
    material.extend_from_slice(&accum.to_le_bytes());

    // Hardware randomness when RDRAND exists. If any read fails the hardware
    // values are discarded and only the timing jitter seed is used.
    let mut hardware = [0u64; 4];
    let mut have_hardware = true;
    for slot in &mut hardware {
        match try_rdrand() {
            Some(value) => *slot = value,
            None => {
                have_hardware = false;
                break;
            }
        }
    }
    if have_hardware {
        for value in hardware {
            material.extend_from_slice(&value.to_le_bytes());
        }
    }

    let key = sha256(&material);
    let mut nonce_material = material.clone();
    nonce_material.extend_from_slice(b"aegis-rng-nonce");
    let nonce_hash = sha256(&nonce_material);
    generator.key = key;
    generator.nonce.copy_from_slice(&nonce_hash[..12]);
    generator.counter = 0;
    generator.seeded = true;
}

/// Fills `out` with random bytes from the ChaCha20 generator.
pub fn fill_random(out: &mut [u8]) {
    let mut generator = GENERATOR.lock();
    if !generator.seeded {
        seed(&mut generator);
    }
    let mut offset = 0usize;
    while offset < out.len() {
        let block = chacha20_block(&generator.key, generator.counter, &generator.nonce);
        generator.counter = generator.counter.wrapping_add(1);
        if generator.counter == 0 {
            // A wrapped counter must never reuse the keystream: reseed.
            generator.seeded = false;
        }
        let take = (out.len() - offset).min(block.len());
        out[offset..offset + take].copy_from_slice(&block[..take]);
        offset += take;
    }
}

/// Returns `N` random bytes.
pub fn random_bytes<const N: usize>() -> [u8; N] {
    let mut bytes = [0u8; N];
    fill_random(&mut bytes);
    bytes
}
