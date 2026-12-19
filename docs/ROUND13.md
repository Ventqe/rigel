# Milestone 13 - Thirteenth Light: users and file permissions

Aegis 0.13 adds **user accounts, a login prompt and per-file permissions**
inside the encrypted AegisFS. Accounts and permissions are saved only by
`sync`, encrypted at rest, and survive reboot. The privacy rules from earlier
milestones stay in force: networking is off after every boot, no telemetry
runs, passwords are never stored, echoed or logged in plaintext, and nothing
is written to the data disk until `sync`.

## What changed

### Password hashing and accounts (`kernel/src/users.rs`)

- Pure, host-testable `Users` store with PBKDF2-HMAC-SHA256 password hashing
  (existing in-tree `crypto.rs`, 2,000 iterations, fresh random 16-byte salt
  per password, 32-byte hash). Verification uses a constant-time compare.
  Passwords are never stored in plaintext.
- Each account has a name (1-24 chars, lower-case letters, digits, `_`, `-`,
  must start with a letter or `_`), uid, gid, role (`admin` or normal `user`)
  and password hash/salt/iterations. The built-in **owner** (uid 0, gid 0,
  admin) always exists; `has_users()` is false while only owner exists.
- `useradd` assigns uid 1000, then 1001 and so on; normal and admin users get
  the shared group `users` (gid 100). Rules: duplicate names rejected, empty
  or over-long passwords rejected, last admin cannot be removed, owner cannot
  be removed, owner with no password can only verify an empty password when no
  other account exists.
- Store format for `/etc/users` (one line per account, `#` comments allowed):
  `name:uid:role:gid:salt_hex:hash_hex:iterations` (`hash_hex` is `-` when no
  password is set). Twelve host unit tests cover hash/verify, fresh salts,
  wrong passwords, name rules, duplicate names, uids, admin count, last-admin
  and owner protection, password changes and encode/load.

### Session, login prompt and account commands (`kernel/src/auth.rs`, `kernel/src/main.rs`)

- `auth.rs` owns the in-memory `Users` store and the logged-in session
  (`name`, `uid`, `gid`, `is_admin`). `/etc/users` is created owner-only
  (mode 0600) on the first account change; `/etc` and `/home` are 0755;
  `useradd` creates `/home/<name>` as 0700 owned by that user.
- After the boot disk passphrase unlocks the filesystem, if any account other
  than owner exists the boot flow shows `Aegis login required.` with `login: `
  and masked `Password: ` prompts on screen and serial. Wrong credentials print
  `Login failed: wrong user name or password.` and retry. A fresh disk with no
  accounts starts as the admin `owner` and prints a clear notice to run
  `useradd`; the welcome banner also shows who is logged in.
- New shell commands: `useradd <name> [admin]` (password entered twice, masked),
  `users` (name, uid, role and whether a password is set; never salts/hashes),
  `whoami`, `passwd` (own password: current, new twice) / `passwd <name>`
  (admin reset), `userdel <name>` (admin only, never the logged-in user, owner
  or last admin; home folder kept), `su <name>` (admin switches without a
  password; normal users type the target password), `logout` and `exit`.
  `passwd disk` always changes the data-disk passphrase; on a fresh disk with
  no accounts bare `passwd` keeps the old data-disk meaning so earlier
  milestone 10/11 workflows and tests still work.
- Admin-only actions: `useradd`, `userdel`, `chown`, `disk`, `crypt`, `sync`,
  `format`, `passwd disk`. Normal users get clear `... only an admin ...` or
  `... Permission denied (admin only)` messages.
- Owner has no password by default; once other accounts exist, owner must set
  one with `passwd owner` before logging out, or login as owner is refused.
  `useradd` prints a reminder while owner has no password.
- Opt-in headless hooks (`kernel/src/fwcfg.rs`): QEMU fw_cfg items
  `opt/aegis/user` and `opt/aegis/password` are used only for the first login
  at boot when the test script sets them; manual runs never set them and always
  prompt. Hook values are never logged.

### Permissions (`kernel/src/perms.rs`, `kernel/src/fs.rs`, `kernel/src/kfs.rs`)

- Every node stores `uid`, `gid` and nine mode bits. Constants:
  `OWNER_UID=0`, `OWNERS_GID=0`, `USERS_GID=100`, umask `0o077`; new files
  default to 0600, new folders to 0700; `write_put` creates uploaded programs
  with 0755 so the uploader can run them, and preserves the mode of an existing
  file. `parse_mode` accepts three or four octal digits; `format_mode` prints
  `rwxr-x---`; `format_octal` prints `0640`.
- Access rules: admins bypass checks. Path traversal needs EXECUTE on every
  ancestor folder; listing a folder needs READ+EXECUTE; creating or removing an
  entry needs WRITE+EXECUTE on the parent; reading a file needs READ; writing or
  appending needs WRITE; `run` needs READ+EXECUTE on the file. `chmod` is
  allowed for the file owner or an admin; `chown` is admin only. `tree` hides
  folders the actor cannot list.
- Enforced through the session actor in `kfs.rs` for `ls`, `cat`, `write`,
  `append`, `rm`, `rmdir`, `mkdir`, `tree`, `put`, `run`, the GUI Files and Edit
  apps, and by explicit actor functions for user programs. Raw system helpers
  are used only for `/etc`, `/home` and `/etc/users` management.
- New `ls -l [path]` shows type, mode, owner, group, size and name; `stat
  <path>` shows type, owner (uid), group (gid), mode and size. Plain `ls` keeps
  its earlier output.
- New syscall error `ERR_PERMISSION_DENIED = -10`. Each user process records
  the `Actor` (uid, gid, admin) of the user who spawned it, so `su` in the
  shell does not change a running program's rights. `open`, `read` and `write`
  check that actor; `run`/ELF loading checks READ+EXECUTE for the current
  session user. `cat` and `wc` print `Permission denied: <path>` and exit 1 on
  error `-10`.

### On-disk format v2 (`kernel/src/fsdisk.rs`, `kernel/src/kfs.rs`)

- The AegisFS plaintext image is now **format version 2** (inside the same
  encrypted format v2 data-disk wrapper; the wrapper header and magic are
  unchanged). Each record has a 20-byte header adding `uid`, `gid` and `mode`;
  the root's metadata is stored in header bytes 32..42, and the CRC covers the
  whole body. `image_len_from_header` accepts v1 and v2.
- Version 1 images still load. `decode_with_info` reports `legacy_v1`, nodes
  migrate to owner uid 0 / gid 0 with safe defaults (folders 0755, files 0644),
  and the boot log prints a clear migration notice. The next `sync` writes the
  new fields as v2. Legacy files belong to the admin owner.
- Accounts and permissions persist across `sync` and reboot inside the
  ChaCha20-Poly1305 image. A raw scan of the data disk after `sync` contains no
  plaintext passwords, user names or file text.
- `format confirm` and disk lockout reset accounts to the built-in owner.

### Desktop and versioning (`kernel/src/gui.rs`, `console.rs`, `main.rs`, `kernel/Cargo.toml`)

- The System window has a seventh line showing the logged-in user, for example
  `User: alice (uid 1000, user)`.
- Version 0.13.0; banner `Aegis 0.13 - Thirteenth Light`; desktop marker
  `Desktop mode: Aegis 0.13 - Thirteenth Light (Esc returns to shell)`; boot
  log, welcome, About, version and privacy text updated. The top bar now shows
  the short version `0.13` so it no longer collides with the Terminal button
  (the full banner stays in About, the boot log and the desktop marker).
- MIT licence line unchanged: `Copyright (c) 2026 Mark Sikorski (Ventqe)`.

## Privacy behaviour

- Networking is still off after every boot; the new code sends nothing.
- No telemetry, no logging of passwords or hashes to serial or disk; masked
  password prompts do not echo; `users` never prints salts or hashes.
- Nothing is written to the data disk until `sync`; account changes live in the
  in-memory AegisFS until then.
- The login and password code is Aegis's own unaudited code; PBKDF2 uses 2,000
  iterations, which is very low by desktop standards (chosen so QEMU TCG tests
  stay fast). There is no login rate limit or lockout, no password policy
  beyond non-empty and at most 128 characters, and no timing side-channel
  review. The fw_cfg login hooks are for headless tests only.

## Tests

- Host: `cargo test -p kernel --lib --offline` passed **213 tests** (192 from
  milestone 12 plus 21 new: 3 `perms`, 12 `users`, 5 `fs` permission/owner
  checks and `fsdisk`/`fs` metadata migration tests, plus expanded shell parser
  tests for `stat`, `chmod`, `chown`, `whoami`, `users`, `useradd`, `userdel`,
  `su`, `logout`, `exit` and the `passwd` forms).
- Heap: `cargo test -p aegis --test heap_alloc --offline` passed (peak 18368
  bytes, freed memory returned to baseline).
- Headless QEMU: `CARGO_NET_OFFLINE=true AEGIS_OFFLINE=1 make test` exited 0
  and passed **202 serial checks** (185 from milestone 12 plus 17 new in
  sessions 15-17); see README milestone 13 verification for details. New
  sessions:
  - Session 15 (fresh disk, `-nic none`, passphrase hook only): fresh owner
    start and notice; `whoami`; `users`; `put` ELF programs and `chmod 755
    /bin`; `useradd alice` (uid 1000) and `useradd bob` (uid 1001) with masked
    passwords never echoed; `users` rows and no hash-like hex; `passwd owner`;
    `ls -l` and `stat` on `/etc`, `/etc/users` and `/home`; `/shared.txt`
    created 0600, `chmod 640`, `chown bob`, `stat` and `ls -l /` row; bob reads
    own private file and shared file, normal-user `useradd`/`userdel` refused,
    wrong `su owner` password rejected, right password and admin `su bob` /
    `su alice` work; alice is denied `/home/bob`, bob's private file, writing
    it, `/etc/users`, `chmod`/`chown`/`sync`/`disk`, while ELF `run /bin/cat`
    denies bob's file with `cat: Permission denied: ...` (exit 1) and reads
    alice's own note (exit 0); alice changes her password; `logout` returns to
    login, wrong password fails, retry with the new password works; disk is
    byte-for-byte untouched before `sync`; admin `sync` writes the encrypted
    image.
  - Raw disk scan after sync: `AEGISFS2` format version 2 and no plaintext
    passwords, user names, file names or file text; serial log contains none of
    the typed passwords.
  - Session 16 (same encrypted disk, manual keyboard login, no user hooks):
    data disk passphrase hook unlocks; boot login rejects nothing this time but
    alice logs in with her new password; her home, note, home mode, bob's
    denied private file, shared file, owner and mode all survive reboot; bob
    logs in and reads his private file; owner logs in with the password set in
    session 15 and reads bob's private file; `userdel owner` is refused; data
    disk unchanged (no sync).
  - Session 17 (same disk, opt-in fw_cfg `opt/aegis/user=alice` and
    `opt/aegis/password=alicepw2`): auto login as alice, desktop, Terminal
    shows `whoami` (`alice`), `ls -l /home/alice` (`-rw------- alice users 14
    note.txt`) and `cat /home/bob/private.txt` (`cat: Permission denied`);
    screenshot saved as `build/desktop13.png` and viewed; Esc returns to shell.
- Existing milestone 1-12 QEMU sessions still pass, including encryption,
  `passwd` on a disk with no accounts, legacy v1 migration (now also showing
  the node-migration notice), networking privacy and the GUI checks.
- UEFI probe: fresh zeroed data disk, `./run.sh uefi -display none` stopped
  by a 25 s timeout after reaching the shell: 18 `[ OK ]` lines, 0 `[FAIL]`,
  the 0.13 banner, the fresh-disk owner notice and `Aegis shell ready.`.
- `cargo build --release --offline` succeeded with no warnings.

## What is unverified

- Everything runs on QEMU TCG with one CPU; real hardware and KVM are untested.
- No external security audit or side-channel review of the password hashing,
  session, permission enforcement or fw_cfg hooks.
- PBKDF2 at 2,000 iterations is weak against offline guessing; login has no
  rate limit or lockout. `owner` recovery after forgetting all admin passwords
  requires `format confirm`, which wipes the disk.
- Only octal `chmod` modes (3 or 4 digits) are supported, not symbolic modes
  like `u+x`. There are no setuid/setgid/sticky bits, ACLs, groups beyond
  `owner` and `users`, quotas, timestamps or `userdel` home cleanup.
- GUI Terminal commands that need interactive password prompts (`useradd`,
  `passwd`, `su`) and `logout` are refused with a message telling you to use
  the text shell; these prompts were not tested through the GUI.
- Account changes and permissions were tested through the serial shell, the
  GUI Files/Edit path only indirectly through the existing milestone 8/9 GUI
  sessions as owner, not with a restricted user clicking through Files/Edit.
- `ls -l` column widths are fixed for names up to 24 characters; very long
  owner/group names could make the columns look uneven.
- Legacy format v1 migration is tested on host for node fields and in QEMU for
  a plain v1 image; an encrypted data-disk wrapper containing a v1 plaintext
  image was not built in QEMU (the host test covers `decode_with_info`).
- Lockout after three wrong disk passphrases was not combined with accounts in
  a QEMU session; `auth::reset_to_owner()` is covered by the fresh-disk path.
- The `useradd` warning when owner has no password is only a reminder; owner
  with no password is intentionally refused at login once other accounts
  exist, which can lock out admin after logout if no other admin exists.
