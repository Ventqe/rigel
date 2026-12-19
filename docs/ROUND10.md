# Aegis Round 10: Encryption at Rest for the Data Disk

This document describes milestone 10 of Aegis OS, version **0.10 "Tenth
Light"**. It builds on milestone 9 "Ninth Light" (Aegis 0.9). Milestone 10
encrypts and authenticates the AegisFS data disk so the disk image is
unreadable without the passphrase. It adds the format v2 disk image, an
in-tree cryptography module, a boot passphrase prompt, the `passwd` and `crypt`
shell commands, encrypted `sync`, legacy v1 loads, and updates to the headless
QEMU test.

## Important security statement

**The cryptography in Aegis is our own implementation, not a vetted external
crate, and it has not had an external security audit.** The offline Cargo cache
used for this build had no `chacha20poly1305`, `sha2`, `hmac` or `pbkdf2`
crates (only unrelated crates such as `rand` helpers), so `kernel/src/crypto.rs`
implements SHA-256, HMAC-SHA256, PBKDF2-HMAC-SHA256, ChaCha20, Poly1305 and AEAD
ChaCha20-Poly1305 from scratch in `no_std` Rust. Every algorithm is checked
against published test vectors in host tests (FIPS 180-4, RFC 4231, RFC 8439
and known PBKDF2-HMAC-SHA256 vectors). Passing test vectors is not a substitute
for a security audit. Treat this milestone as a learning implementation, not
as production-grade disk encryption.

Aegis 0.10 is still a learning kernel. Do not store real secrets on it.

## What changed

- Added `kernel/src/crypto.rs` (pure, host-testable):
  - SHA-256 (streaming `Sha256`, `sha256`);
  - HMAC-SHA256 (`hmac_sha256`);
  - PBKDF2-HMAC-SHA256 (`pbkdf2_hmac_sha256`);
  - ChaCha20 (`chacha20_block`, `chacha20_xor`);
  - Poly1305 (`poly1305`);
  - AEAD ChaCha20-Poly1305 (`aead_seal`, `aead_open`, constant-time tag
    compare before decryption);
  - constant-time comparison helper.
- Added `kernel/src/vault.rs` (pure, host-testable): the on-disk format v2
  header, passphrase policy, key derivation wrapper, and encrypt/decrypt/open/
  re-encrypt functions.
- Added `kernel/src/rng.rs`: a boot-seeded ChaCha20 random generator for salts
  and nonces, seeded from RDRAND when the CPU/QEMU provides it, with a
  documented timing-jitter fallback.
- Added `kernel/src/fwcfg.rs`: a read-only QEMU fw_cfg reader used only by the
  headless test passphrase hook (`opt/aegis/passphrase`).
- Rewrote the persistent disk handling in `kernel/src/kfs.rs`:
  - boot inspection of the data disk header (`AEGISFS2`, legacy `AEGISFS1`,
    blank or invalid);
  - `unlock_encrypted` (decrypt, authenticate, decode, keep the derived key in
    memory), `lock_disk`, legacy v1 restore, `restore` outcomes;
  - `sync_with_new_passphrase` (blank or v1 disk: set passphrase, encrypt,
    write), `sync_to_disk` (v2 disk: fresh random nonce per write, same key and
    salt, write and flush);
  - `check_passphrase`, `reencrypt_with_new_passphrase` for `passwd`;
  - `format_disk` now wipes the old image sectors to zero, clears the key and
    returns the disk to the blank state;
  - disk mode, encryption summary and crypto info for the `disk` and `crypt`
    commands.
- Updated `kernel/src/main.rs`:
  - boot flow: inspect the data disk, prompt for the passphrase up to three
    times for v2 images, load legacy v1 images with a notice, or start empty;
  - masked passphrase prompt (keyboard input is never echoed on screen or
    serial and never written to the logs), printed on the text screen and
    serial;
  - `passwd` and `crypt` commands; updated `sync`, `format`, `disk`, `help`,
    `privacy`, `version` and `about` texts;
  - version updated to `Aegis 0.10 - Tenth Light`.
- Updated `kernel/src/console.rs`: boot-screen text helper (draws a plain line
  on the boot screen and mirrors it to COM1) and a query for whether the shell
  screen is active; version splash string 0.10.
- Updated `kernel/src/shell.rs`: `passwd` and `crypt` commands (plus parser
  tests).
- Updated `kernel/src/gui.rs`: version text and desktop entry marker
  `Desktop mode: Aegis 0.10 - Tenth Light (Esc returns to shell)`.
- Updated `kernel/Cargo.toml`, `Cargo.lock` (kernel 0.10.0), `README.md`,
  `docs/ROADMAP.md` (milestone 10 data-disk encryption ticked) and this
  document.
- Extended `tests/qemu_serial_test.py`: sessions 1-2 use the headless
  passphrase hook and expect v2 sync/unlock; sessions 3-6 keep working with
  fresh zero disks and the 0.10 desktop marker; five new sessions cover
  setting a passphrase, masked input, encrypted sync, raw-disk inspection,
  wrong passphrase, unlock, `passwd`, passphrase change with a new salt/nonce,
  lockout, `format confirm` recovery, a fresh passphrase after format, and a
  legacy v1 image encrypted on the next sync.

All milestones 1 to 9 features remain. The desktop (Terminal, Files, Edit,
About, System), the shell commands, and the scripts stay the same except for
the changes listed here.

## On-disk format v2 (`kernel/src/vault.rs`)

The data disk holds one self-contained image padded to 512-byte sectors:

| Offset | Size | Field |
| --- | --- | --- |
| `0` | 8 | Magic `AEGISFS2` |
| `8` | 4 | Version (u32 LE) = `2` |
| `12` | 4 | Header length (u32 LE) = `512` |
| `16` | 1 | KDF id = `1` (PBKDF2-HMAC-SHA256) |
| `17` | 3 | Reserved zeros |
| `20` | 4 | Iteration count (u32 LE), default `2_000` |
| `24` | 16 | Random salt (new per disk and per `passwd`) |
| `40` | 12 | Random nonce (new for every write) |
| `52` | 4 | `cipher_len` (u32 LE): v1 image length, a multiple of 512 |
| `56` | 4 | `plain_len` (u32 LE): must equal `cipher_len` |
| `60` | 4 | Reserved zeros |
| `64` | 448 | Zero header padding |
| `512` | `cipher_len` | ChaCha20-Poly1305 ciphertext of the v1 AegisFS image |
| `512 + cipher_len` | 16 | Poly1305 authentication tag |
| `528 + cipher_len` | 496 | Zero tail padding (to the next 512-byte sector) |

- The plaintext is the existing format v1 AegisFS image (`fsdisk::encode`):
  a 64-byte internal header, node records and CRC-32, already padded to
  sectors. It is encrypted as a whole.
- The AEAD additional authenticated data (AAD) is the **actual 512-byte header
  bytes concatenated with the actual on-disk tail bytes after the tag**.
  Therefore a changed byte in the magic, version, KDF id, iteration count,
  salt, nonce, lengths, reserved header bytes, ciphertext, tag or tail padding
  is detected at load.
- A wrong passphrase derives the wrong key, so tag verification fails. No
  plaintext is returned unless the tag verifies; the tag comparison is
  constant-time.
- `image_len_from_header` returns `512 + cipher_len + 16 + tail` rounded to a
  sector. Bounds are checked (`iterations` must be `1..=2_000_000`,
  `cipher_len` must be non-zero and a multiple of 512, and arithmetic is
  checked), so a damaged header cannot cause huge allocations or panics.
- Each `sync` re-encrypts the current filesystem with the stored key and salt
  and a fresh random 12-byte nonce. `passwd` derives a new key with a new
  random salt, a new nonce and the default iteration count, then writes the
  re-encrypted image.
- Passphrase policy: 8 to 128 characters (bytes). Empty passphrases are
  refused, as are passphrases shorter than 8 or longer than 128 characters.

### Key derivation and iteration count

The key is 32 bytes from PBKDF2-HMAC-SHA256 over the passphrase (UTF-8 bytes)
with the 16-byte random salt and the iteration count stored in the header.
The default is `DEFAULT_ITERATIONS = 2_000`. This is a strong compromise so
that boot and `passwd` finish in reasonable time under QEMU's software CPU
emulator (TCG) and the headless test stays quick: during development, 50,000
iterations did not finish within the 20 s test timeout per derivation under
TCG. 2,000 iterations is very low by desktop disk-encryption standards; raise
`DEFAULT_ITERATIONS` in `kernel/src/vault.rs` (any value from 1 to
`MAX_HEADER_ITERATIONS = 2_000_000` is accepted from the header) for stronger
resistance to offline guessing on real hardware. A weak passphrase can still
be guessed offline by anyone who copies the disk image, using the stored salt
and iteration count.

## Passphrase flow

### Boot

1. The kernel reads the first sector of the data disk and inspects the magic.
2. No data disk: the previous boot line
   `[ OK ] Filesystem: no data disk, starting empty` is printed and the
   filesystem starts empty.
3. Blank or invalid header (including a fresh zeroed disk): the previous boot
   line `[ OK ] Filesystem: data disk has no valid image (Bad magic), starting
   empty` (or the specific reason) is printed and the filesystem starts empty.
   The disk is in the blank state; the next `sync` will ask for a passphrase.
4. Legacy v1 image (`AEGISFS1`): the image is decoded and loaded. The boot line
   is
   `[ OK ] Filesystem: legacy unencrypted v1 image loaded, N files (M bytes); the next sync will encrypt it`.
   Files work normally; the next `sync` asks for a new passphrase and writes a
   v2 image, replacing the v1 image.
5. Valid v2 image: Aegis prints
   `Filesystem: encrypted v2 image on data disk, passphrase required` and
   prompts `Data disk passphrase: ` on the text screen and on serial.
   - Typed input is not echoed on screen or serial and never appears in any
     log. There are no character marks and no length indication.
   - Enter submits; Backspace edits the hidden input; Esc cancels the entry
     (which counts as a failed attempt).
   - On success: `Passphrase accepted.` followed by
     `[ OK ] Filesystem restored, N files from data disk (M bytes)`, then boot
     continues to the shell.
   - On a wrong passphrase or damaged image:
     `Wrong passphrase or damaged image (attempt X of 3).` and the prompt
     appears again. Up to 3 attempts in total are allowed.
   - After 3 failures: `Too many wrong passphrases. Data disk locked; starting
     with an empty filesystem in memory only. Run 'format confirm' to wipe the
     disk, or reboot to try again.` Boot continues to the shell with an empty
     in-memory filesystem. The disk is locked for the rest of that boot: `sync`
     and `passwd` refuse with
     `data disk is locked; reboot to retry the passphrase or run 'format confirm'`.
     Nothing is written to the disk until `format confirm` or a reboot.
   - A passphrase prompt at boot is drawn on the boot screen (each message on
     its own line) and mirrored to COM1.

The derived key, salt and iteration count for an unlocked v2 disk are kept in
kernel memory. The passphrase string itself is used only to derive the key or
check the current one and is then dropped.

### First `sync` on a blank or legacy v1 disk

- `sync` prompts `New data disk passphrase: `, then `Confirm passphrase: `.
- Mismatch: `Passphrases do not match. Data disk not written.`
- Policy failure: `<reason> Data disk not written.` where `<reason>` is
  `Passphrase must not be empty`, `Passphrase must be at least 8 characters`
  or `Passphrase is too long (max 128 characters)`.
- Esc: `Cancelled. Data disk not written.`
- Success: the filesystem is encoded, encrypted with a random salt and nonce
  and a fresh key, written to the data disk and flushed. The reply is
  `Synced filesystem to data disk: N bytes written (S sectors, image M bytes), encrypted format v2`
  where `N` is the encrypted image bytes written (sectors × 512), `S` is the
  sectors written, and `M` is the unpadded v1 image length.

### `sync` on an unlocked v2 disk

`sync` encodes the current filesystem, encrypts it with the stored key and salt
and a fresh random nonce, writes it and flushes the disk. Reply as above with
`, encrypted format v2`. The disk must be large enough for the header and tail
(512 + 512 bytes); the encoder is given the remaining capacity, and an
oversized filesystem fails with a clear error.

### `passwd` (change the passphrase)

1. `Current passphrase: ` is checked against the in-memory derived key.
   - Wrong: `Wrong passphrase. Passphrase not changed.`
2. `New passphrase: ` then `Confirm new passphrase: `.
   - Mismatch: `Passphrases do not match. Passphrase not changed.`
   - Policy failure: `<reason> Passphrase not changed.`
   - Esc: `Cancelled. Passphrase not changed.`
3. On success: a new random salt and nonce and a new key are derived, the
   whole filesystem is re-encrypted and written, and the reply is
   `Passphrase changed; disk re-encrypted: N bytes written (S sectors, image M bytes), encrypted format v2`.
   The in-memory key and salt are replaced.

On a blank or legacy v1 disk: `passwd: data disk is not encrypted yet; run sync
to set a passphrase.` On a locked disk: `passwd: data disk is locked; reboot to
retry the passphrase or run 'format confirm'.` With no data disk:
`passwd: no data disk (secondary master not present)`.

### `format` and `format confirm`

`format` still prints the warning and changes nothing. `format confirm` reads
the old image header (v1 or v2) to find the old image length (or uses the whole
disk when the header is unusable), overwrites those sectors with zeros, flushes,
clears the in-memory filesystem, forgets the key and sets the disk to the blank
state. No image is written. Reply:
`Formatted data disk: wiped N bytes; in-memory filesystem is empty. The next sync will ask for a new passphrase.`
The next `sync` then prompts for a new passphrase. This is the recovery path
for a forgotten passphrase or a locked disk; it erases the old data.

### `crypt` and `disk`

`crypt` prints the encryption state:

```text
AegisFS encryption:
  Format version: 2
  Encryption: ChaCha20-Poly1305 (authenticated encryption, encrypted at rest)
  Key derivation: PBKDF2-HMAC-SHA256 (2000 iterations, random 16-byte salt)
  Nonce: random 12 bytes per write
  Passphrase: set and unlocked
```

- Blank disk: `Format version: none (blank or unformatted data disk)`,
  `Encryption: none`, `Key derivation: none yet (set on first sync)`,
  `Passphrase: not set`.
- Legacy v1 disk: `Format version: 1 (legacy, unencrypted)`,
  `Encryption: none (legacy v1 image)`, `Key derivation: none yet (set on next
  sync)`, `Passphrase: not set`.
- Locked v2 disk: format version 2, encryption ChaCha20-Poly1305, KDF
  PBKDF2-HMAC-SHA256, `Passphrase: locked (wrong passphrase at boot)`.
- No data disk: `Data disk: not present`, `Passphrase: not available`.

`disk` keeps its existing output and adds an `AegisFS encryption:` line with a
short summary: `encrypted format v2 (ChaCha20-Poly1305, PBKDF2-HMAC-SHA256, N
iterations), unlocked`, `not encrypted (blank or unformatted data disk; the
next sync sets a passphrase)`, `not encrypted (legacy format v1; the next sync
sets a passphrase)`, `encrypted format v2 (locked)` or `no data disk`.

## Randomness (`kernel/src/rng.rs`)

Salts (16 bytes) and nonces (12 bytes) come from a ChaCha20-based random
generator seeded at boot:

- When the CPU provides RDRAND, the seed is built from RDRAND outputs mixed with
  the time-stamp counter and PIT ticks through SHA-256.
- When RDRAND is missing or fails, the fallback seed is built from boot timing
  jitter (repeated `rdtsc` reads and the PIT tick count, mixed through
  SHA-256). No fixed seed or fixed salt/nonce is ever used.
- The generator produces ChaCha20 keystream blocks with an incrementing block
  counter.

The generator and the fallback have not been statistically tested or audited,
and the fallback is weaker than a hardware random source. On QEMU TCG the
RDRAND path is normally available.

## Headless test hook (`AEGIS_PASSPHRASE` and QEMU fw_cfg)

`AEGIS_PASSPHRASE` is a **test-only** hook for the headless QEMU tests:

- `tests/qemu_serial_test.py` reads `AEGIS_PASSPHRASE` (default value
  `aegis-test-passphrase` when the variable is unset) and starts the QEMU
  sessions that opt in with
  `-fw_cfg name=opt/aegis/passphrase,string=<value>`.
- `kernel/src/fwcfg.rs` reads that QEMU fw_cfg item. When it is present, every
  passphrase prompt prints the prompt, prints `(passphrase from test hook)`
  and uses the hook value instead of keyboard input. The value is never logged.
- Manual runs through `./run.sh`, `make run` or the UEFI path never add fw_cfg,
  so the manual path always prompts for keyboard passphrase entry (masked) on
  the text screen and serial.
- The new encryption QEMU sessions (raw-disk checks, wrong passphrase,
  `passwd`, lockout and the legacy v1 session) launch QEMU **without** the hook
  and type passphrases through the keyboard, so the manual masked-input path is
  what those checks exercise. The earlier persistence sessions use the hook to
  keep `make test` fast and simple.
- In a real machine fw_cfg is normally absent, so the hook is inactive. It must
  not be used in real runs: passing a passphrase via QEMU's command line exposes
  it to the host process list.

## QEMU sessions (`tests/qemu_serial_test.py`)

- **Sessions 1 and 2 (persistence and reboot)** use the hook. Session 1's
  `sync` sets the passphrase (hook supplies new + confirm), writes a v2 image
  and reports `Synced filesystem to data disk: N bytes written (S sectors,
  image M bytes), encrypted format v2`; `crypt` shows format version 2,
  ChaCha20-Poly1305, PBKDF2-HMAC-SHA256 and `Passphrase: set and unlocked`.
  Session 2 boots with the same disk, unlocks through the hook prompt
  (`Passphrase accepted.`, then the restored-file line), reads
  `/persist/note.txt`, checks the `format` warning, runs `format confirm`
  (wipes to blank), checks the filesystem is empty, writes `/after.txt`, and
  `sync` sets a fresh passphrase through the hook and succeeds.
- **Sessions 3 to 6** (no disk, desktop GUI, apps, editor) still use fresh
  zeroed disks and the 0.10 desktop entry marker. They do not need the hook.
- **Session 7 (fresh disk, no hook)**: writes `/secret.txt` with
  `top secret aegis plaintext marker` (33 bytes). `crypt` before sync shows
  format none, encryption none, passphrase not set. `sync` prompts
  `New data disk passphrase: ` and `Confirm passphrase: `; the test types
  `correct horse battery` both times and checks that neither the passphrase
  appears in serial (masked input, no echo) nor the plaintext or the file name
  appears in the raw data disk image afterwards. The raw image starts with
  `AEGISFS2` and has version 2 in the header; `crypt` and `disk` show encrypted
  format v2 unlocked.
- **Session 8 (restart, no hook)**: boots to the encrypted-disk notice and
  `Data disk passphrase: `. A wrong passphrase prints
  `Wrong passphrase or damaged image (attempt 1 of 3).` and does not reach the
  shell. The correct passphrase prints `Passphrase accepted.`, restores one
  file and reaches the shell; neither typed passphrase appears in serial.
  `cat /secret.txt` shows the plaintext. `passwd` is run with the old
  passphrase and new passphrase `new strong secret` (typed twice); it reports
  `Passphrase changed; disk re-encrypted: ... encrypted format v2`. The raw disk
  image still hides the plaintext and now has a different salt and nonce than
  after session 7.
- **Session 9 (restart, no hook)**: the old passphrase is rejected (attempt 1
  of 3), then the new passphrase restores the file and `cat /secret.txt` shows
  the plaintext.
- **Session 10 (restart, no hook)**: three wrong passphrases produce attempts
  1, 2 and 3, then `Too many wrong passphrases. Data disk locked; ...`, and the
  shell starts with an empty filesystem (`cat /secret.txt` says Not found).
  `sync` reports `sync: data disk is locked; reboot to retry the passphrase or
  run 'format confirm'`. `format confirm` wipes the disk, the next `sync` asks
  for a new passphrase (`fresh start pass` typed twice), succeeds with
  `encrypted format v2`, and `crypt` shows format version 2 and
  `Passphrase: set and unlocked`.
- **Session 11 (legacy v1, fresh disk, no hook)**: the test writes a valid
  unencrypted format v1 image with `/legacy.txt` (`old v1 secret`, 13 bytes)
  directly into a fresh data disk. Boot prints
  `[ OK ] Filesystem: legacy unencrypted v1 image loaded, 1 files (13 bytes); the next sync will encrypt it`;
  `cat /legacy.txt` works; `crypt` shows format version 1 (legacy, unencrypted);
  `sync` with the typed passphrase `legacy pass phrase` (typed twice) encrypts
  the disk; the raw image then starts with `AEGISFS2` and no longer contains
  the plaintext; `crypt` shows format version 2.

No desktop screenshot changed in this milestone. `build/desktop9.png` remains
the latest desktop screenshot and `build/desktop.png` / `build/desktop8.png`
are still saved by their sessions.

## Host tests

- `crypto.rs` tests: SHA-256 FIPS 180-4 vectors and streaming; HMAC-SHA256 RFC
  4231 cases including a long key; PBKDF2-HMAC-SHA256 known vectors; RFC 8439
  ChaCha20 block and encryption vectors; Poly1305 vector; AEAD ChaCha20-Poly1305
  RFC 8439 §2.8.2 vector with round trip, tampered ciphertext, tampered tag,
  tampered AAD and empty inputs; constant-time compare.
- `vault.rs` tests: passphrase policy (empty, short, long, boundary lengths);
  PBKDF2 key match; round trip through `fsdisk::encode`/`fsdisk::decode`;
  salt/nonce variation; wrong passphrase returns `AuthFailed` without
  plaintext; tampered bytes at header fields (magic, version, KDF, iterations,
  salt, nonce, lengths, reserved byte), ciphertext start/middle/end, tag bytes
  and tail padding; truncated and oversized images; non-sector-aligned
  plaintext; re-encryption with a new nonce; default iteration count.
- `shell.rs` tests for the new `passwd` and `crypt` commands.
- The earlier filesystem, image format, editor, desktop, keyboard, Terminal,
  Files, block, ATA, syscall, heap, allocator, PCI, mouse, driver and graphics
  tests are unchanged and still pass.

## How to run by hand

From the repository root:

```sh
./run.sh
```

- At the `aegis>` prompt, create a file and type `sync`. The first `sync` asks
  `New data disk passphrase: ` and `Confirm passphrase: `. Type a passphrase
  of 8 to 128 characters (it is not shown), press Enter and confirm it. Aegis
  writes an encrypted format v2 image.
- Type `crypt` or `disk` to see the format version and encryption state.
- Close QEMU and run `./run.sh` again. The boot screen and serial show
  `Filesystem: encrypted v2 image on data disk, passphrase required` and
  `Data disk passphrase: `. Type the passphrase (hidden). On success the
  filesystem is restored. A wrong passphrase shows `Wrong passphrase or damaged
  image (attempt X of 3).` and lets you try again.
- Type `passwd` to change the passphrase: enter the current one, then the new
  one twice. The disk is re-encrypted with a new salt and nonce.
- Type `format confirm` to wipe the data disk and return to a blank disk; the
  next `sync` asks for a new passphrase.
- Deleting `build/aegis-data.img` also resets the data disk to a fresh blank
  disk.
- The headless test can be run with `CARGO_NET_OFFLINE=true AEGIS_OFFLINE=1
  make test`. Set `AEGIS_PASSPHRASE` to override the passphrase used by the
  test hook for the sessions that opt in. The manual path never uses the hook.

## What is still unverified / security limits

- **No external audit.** The cryptography and format v2 are our own code, not
  a vetted library, and have not been reviewed by an external security expert.
- **No side-channel or timing-hardening review.** The pure-Rust SHA-256,
  PBKDF2, ChaCha20 and Poly1305 code is not written to be constant-time in
  every operation (only the tag comparison is constant-time). Its behaviour on
  real CPUs under cache, timing or power analysis is not tested.
- **Passphrases and keys in memory.** The passphrase strings, the PBKDF2 key
  and derived intermediates live in kernel heap/stack memory. They are not
  explicitly zeroised (no `zeroize`), so copies may remain in RAM until
  overwritten or the machine is reset. Cold-boot and memory-disclosure attacks
  are not addressed.
- **Iteration count.** 2,000 PBKDF2-HMAC-SHA256 iterations is very low
  compared with current desktop disk-encryption recommendations and was chosen
  so boot and test time stay reasonable under QEMU TCG (50,000 iterations did
  not complete within the 20 s test timeout under TCG). It can be raised, but the
  header value is not authenticated before key derivation (the header is
  authenticated as AEAD AAD after derivation), so an attacker who can modify
  the disk can lower the iteration count and try offline guessing; tampering
  is still detected when Aegis loads the disk.
- **Offline guessing.** A weak passphrase can be guessed offline from a copy of
  the disk image. There is no passphrase strength meter, rate limiting across
  reboots, or hardware-backed key storage.
- **No anti-rollback.** An attacker who keeps an older valid copy of the disk
  image can put it back; Aegis will accept it with a passphrase that matched
  the older image (or an older passphrase before `passwd`). There is no
  monotonic counter or replay protection.
- **Metadata leakage.** The disk image length reveals the approximate size of
  the filesystem; file count, names and data are encrypted, but the v1 image
  header inside the ciphertext is not separately hidden after decryption.
  The header itself (magic, version, KDF id, iteration count, salt, nonce and
  lengths) is visible in plaintext on disk by design.
- **Whole-image scope.** Only the data disk image is encrypted; the boot disk
  (kernel and bootloader) is not. Swap, hibernate, memory dumps, DMA, evil-maid
  attacks, secure boot, cold-boot and hardware keyloggers are not addressed.
  There is no per-file encryption or per-user key.
- **Lockout is per boot.** Three wrong passphrases lock the disk only until the
  next reboot, and `format confirm` can always wipe the disk without the
  passphrase. A locked disk still allows the shell to run with an empty
  in-memory filesystem.
- **Randomness.** The ChaCha20 generator, RDRAND path and especially the
  timing-jitter fallback have not been statistically tested or audited.
  Failure behaviour if the fallback produces poor entropy is not tested.
- **Legacy v1 and format.** A v1 image stays unencrypted until the next
  `sync`; if the user never runs `sync`, the old plaintext remains on disk.
  There is no migration command that encrypts immediately, and no separate
  rekey on every write beyond the fresh nonce with the same key and salt.
  `sync` writes the whole image in place; a power loss during `sync` can leave
  a truncated or partly written image. The AEAD tag will detect a damaged
  image, and Aegis then treats it like a wrong passphrase (three attempts and
  lock), not as a repairable error.
- **Test coverage.** The QEMU sessions do not cover every possible tampered
  byte, a power loss during `sync`, large files near the disk capacity,
  non-ASCII passphrases in the GUI, or passphrase input through the desktop
  Terminal (the Terminal runs `sync`/`passwd` capture; the passphrase prompts
  read the keyboard, and the GUI capture path is not tested with the new
  prompts). Host tests cover crypto vectors, format tampering and policy; real
  hardware, KVM, physical keyboards (US layout only for the tested input) and
  UEFI unlock were not tested with this milestone.
- The `AEGIS_PASSPHRASE` fw_cfg hook is for headless tests only. It bypasses
  keyboard input and must not be enabled on real runs.
