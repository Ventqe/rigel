# Aegis Round 6: Data Disk, ATA PIO and Persistent AegisFS

This document describes milestone 6 of Aegis OS, version **0.6 "Sixth Light"**.
It builds on milestone 5 "Fifth Light" (Aegis 0.5). Milestone 6 adds a block
layer, an ATA PIO disk driver and a small persistent filesystem image on a
separate data disk. Files now survive a reboot after `sync`.

## What changed

- Added a block-device interface with sector size, sector count, read sectors,
  write sectors and flush, plus clear block errors (`kernel/src/block.rs`).
- Added an ATA PIO driver for the primary master (boot disk) and secondary
  master (Aegis data disk). It reads IDENTIFY data, supports 28-bit LBA reads,
  writes and cache flush, and uses bounded timeouts (`kernel/src/ata_driver.rs`,
  with pure helpers in `kernel/src/ata.rs`).
- Registered the ATA driver in the driver registry as `disk`, so `devices`
  lists it.
- Added a separate 2 MiB data disk image, `build/aegis-data.img`, attached as
  the IDE secondary master. The boot disk is the primary master and is never
  written. `run.sh` and the host runner create the data disk when it is
  missing, and `aegis path data` prints its path.
- Added the AegisFS on-disk image format with a magic value, version, node
  records, file contents and a CRC-32 checksum (`kernel/src/fsdisk.rs`).
- Boot now reads the first sector of the data disk. A valid image is loaded
  into the in-memory filesystem and reported on the boot screen. A missing or
  corrupt image gives an empty filesystem and a clear boot line, never a panic.
- Added the `disk` shell command (driver status, model, sector count and sector
  size), the `sync` command (save the filesystem to the data disk and report
  bytes written) and the `format` command (warning, then `format confirm` to
  wipe the Aegis image and clear the filesystem).
- The boot screen now has 17 status lines with 20 px spacing, so all 17 fit at
  1280x720.
- Updated the version to `Aegis 0.6 - Sixth Light`.
- Extended the host unit tests and the headless QEMU serial test.
- Updated `README.md`, `docs/ROADMAP.md` and added this document.

All earlier commands still work: `help`, `clear`, `about`, `mem`, `memtest`,
`heap`, `vmm`, `tasks`, `ls`, `cat`, `write`, `echo ... >> ...`, `mkdir`,
`rmdir`, `rm`, `tree`, `df`, `devices`, `pci`, `mouse`, `run`, `ticks`,
`privacy`, `echo` and `version`.

## Block layer

`kernel/src/block.rs` is the small, host-testable block interface:

- `SECTOR_SIZE = 512`;
- `BlockError`: `NoDevice`, `Timeout`, `Busy`, `OutOfRange`, `BadBuffer` and
  `IoError`, each with readable text;
- trait `BlockDevice` with `sector_size() -> u32`, `sector_count() -> u64`,
  `read_sectors(lba, buffer)`, `write_sectors(lba, data)` and `flush()`;
- helpers to count or round sectors for a byte length.

The ATA driver implements `BlockDevice`. The filesystem uses the block device
for the **data disk only** (secondary master). The boot disk is read for
IDENTIFY data and for `disk` information, but no write path uses it. The driver
is registered in the existing driver registry as:

| Name | Handles | Status on QEMU pc with a data disk |
| --- | --- | --- |
| `disk` | ATA PIO disks (LBA28, data on secondary master) | `ready` |

## ATA PIO driver

Legacy IDE ports:

| Bus | Command block | Control port | Drive |
| --- | --- | --- | --- |
| Primary | `0x1F0`..`0x1F7` | `0x3F6` | master: bootloader and kernel boot disk |
| Secondary | `0x170`..`0x177` | `0x376` | master: Aegis data disk |

Driver init probes the primary master and the secondary master:

1. Select the master drive and send IDENTIFY (`0xEC`).
2. Wait, with bounded polling, for the controller to become ready and for data
   to be ready. A missing drive returns `not present`; a stuck controller
   returns `Timeout` or `Busy` instead of hanging.
3. Read the 256 IDENTIFY words. The pure parser in `ata.rs` extracts the model
   string, the 28-bit LBA sector count from words 60 and 61 (falling back to
   words 57 and 58) and the LBA-supported bit.
4. If the identified drive supports 28-bit LBA, store its model and sector
   count in static state. Init runs before the kernel heap and does not
   allocate.

Data transfers use 16-bit PIO, one sector per command:

- read sectors: command `0x20`;
- write sectors: command `0x30`;
- cache flush: command `0xE7`.

Every wait is bounded by a poll limit. The block API returns `NoDevice` when
the secondary master is missing, `Timeout` or `Busy` for a stuck controller,
`OutOfRange` for an LBA or length outside the disk, and `BadBuffer` when the
buffer is not a whole number of sectors. The driver does not use DMA, disk
interrupts or multi-sector commands.

### `disk` command

With a data disk present:

```text
aegis> disk
ATA PIO disks:
  Driver: ready
  Primary master: QEMU HARDDISK, 7106 sectors, 512 bytes/sector
  Data disk (secondary master): QEMU HARDDISK, 4096 sectors, 512 bytes/sector
  AegisFS: persistent image on the data disk
```

The primary master sector count depends on the size of the boot image. The
data disk is a 2 MiB image, so QEMU reports 4096 sectors of 512 bytes.

With no data disk (for example a QEMU launch without the second drive):

```text
aegis> disk
ATA PIO disks:
  Driver: ready
  Primary master: QEMU HARDDISK, 7106 sectors, 512 bytes/sector
  Data disk (secondary master): not present
  AegisFS: no data disk; the filesystem starts empty and sync is unavailable
```

`Driver:` comes from the driver registry status of `disk`. `devices` also lists
the `disk` driver.

## Data disk

- Default path: `build/aegis-data.img`.
- Size: 2 MiB (`4096` sectors of `512` bytes).
- Attachment: QEMU IDE secondary master, `if=ide,index=2`. The boot image uses
  `if=ide,index=0` (primary master).
- Creation: `run.sh` creates the file if it is missing, and the host runner
  also creates it if needed. An existing non-empty image is never overwritten.
- Override: set `AEGIS_DATA_DISK=/path/to/disk.img`.
- Path query: `target/release/aegis path data` prints the data disk path.
- Reset: delete `build/aegis-data.img`. The next boot sees a zeroed image with
  no magic value and starts empty.
- UEFI mode attaches the data disk too.

The boot disk holds the bootloader and kernel. It is primary master and is
never written. The AegisFS image lives only on the data disk (secondary
master), so formatting or syncing cannot overwrite the bootloader or kernel.

## AegisFS image format

`kernel/src/fsdisk.rs` is pure and host-testable. All integers are
little-endian. The image starts at LBA 0 of the data disk.

### Header (64 bytes)

| Offset | Size | Field | Value or meaning |
| --- | --- | --- | --- |
| 0 | 8 | magic | ASCII `AEGISFS1` |
| 8 | 4 | version | `1` |
| 12 | 4 | header_len | `64` |
| 16 | 4 | node_count | number of stored node records (root is not stored) |
| 20 | 4 | total_bytes | unpadded header plus records length |
| 24 | 4 | reserved | `0` |
| 28 | 4 | checksum | CRC-32 (IEEE) over `image[64..total_bytes]` |
| 32 | 60 | reserved | `0` |

The checksum covers the node records only (node table and file contents). The
magic, version, header length and total length are checked separately.

### Node records

Records follow the header in sorted depth-first preorder. The root folder `/`
is not stored. Folder records come before their children. Each record is:

| Offset | Size | Field |
| --- | --- | --- |
| 0 | 1 | kind: `1` folder, `2` file |
| 1 | 1 | reserved (zero) |
| 2 | 2 | path_len in bytes |
| 4 | 4 | data_len in bytes (`0` for a folder) |
| 8 | path_len | absolute UTF-8 path, for example `/docs/notes.txt` |
| 8 + path_len | data_len | file contents (no bytes for a folder) |

The image is padded with zeros to a whole number of 512-byte sectors when it
is written to disk. `total_bytes` is the unpadded length, so the checksum and
decode stop at the real end of the image.

### Limits and errors

The filesystem limits apply: 256 nodes including root, 64 KiB per file, 256
bytes per path, 64 bytes per name and 16 levels deep. The image must fit on the
data disk (2 MiB).

`encode(fs, max_bytes)` checks the node limit and the disk size. `decode(image)`
checks the magic, version, header length, total length and truncation, CRC-32
checksum, node count and every record. It builds a new `FileSystem` and only
returns it when all checks pass, so a corrupt image never leaves a partial
tree in the live filesystem.

Format error names:

- `Bad magic` (short text: `Bad magic`)
- `Bad version`
- `Bad length`
- `Truncated image`
- `Bad checksum`
- `Bad node record`
- `Image too large for disk`
- `Too many nodes`

### Boot restore

After `kfs::init()` and the in-memory filesystem self-test, boot reads the first
sector of the data disk.

- No data disk:

  ```text
  [ OK ] Filesystem: no data disk, starting empty
  ```

- Header or image invalid or corrupt, for example a fresh zeroed data disk:

  ```text
  [ OK ] Filesystem: data disk has no valid image (Bad magic), starting empty
  ```

  The reason in brackets can be `Bad magic`, `Bad version`, `Bad length`,
  `Truncated image`, `Bad checksum`, `Bad node record`, `Image too large for
  disk` or `Too many nodes`.

- Valid image:

  ```text
  [ OK ] Filesystem restored, 1 files from data disk (16 bytes)
  ```

  `N` is the number of files and `M` is the total file bytes. Folders are
  restored too.

A missing or corrupt image never panics. The in-memory filesystem stays empty
and the shell starts normally.

## Saving: `sync`

`sync` encodes the current in-memory filesystem, writes the image sectors to the
data disk through the block interface, flushes the ATA cache and reports the
on-disk bytes written:

```text
aegis> sync
Synced filesystem to data disk: 512 bytes written (1 sectors, image 124 bytes)
```

The first number is the padded disk bytes written (sectors times 512), the
sector count follows, and the last number is the unpadded image length. With no
data disk:

```text
aegis> sync
sync: no data disk (secondary master not present)
```

A tree whose image is too large for the data disk returns a clear error and
does not write a partial image. Changes are not saved automatically. Run
`sync` before closing QEMU or the files are lost.

## Formatting: `format`

Plain `format` only prints a warning and does not change anything:

```text
aegis> format
WARNING: format erases all files on the Aegis data disk.
Type 'format confirm' to continue.
```

`format confirm` wipes the old AegisFS image sectors (the whole data disk if the
old header is unusable), writes a valid empty AegisFS image, flushes, clears
the in-memory filesystem and reports:

```text
aegis> format confirm
Formatted data disk: wiped 512 bytes, wrote an empty AegisFS image (512 bytes); in-memory filesystem is empty.
```

After `format confirm`, the next boot sees a valid empty image and reports
`Filesystem restored, 0 files from data disk (0 bytes)`.

## QEMU test flow

The headless test `tests/qemu_serial_test.py` covers the new work in three
QEMU runs:

1. **First boot with a fresh 2 MiB zero data disk.**
   - Boot check includes `Filesystem: data disk has no valid image (Bad magic),
     starting empty`.
   - `help` includes `disk`, `sync` and `format`.
   - `devices` lists `disk` as `ready`.
   - `disk` shows the primary master, the data disk with 4096 sectors and 512
     bytes per sector, and the AegisFS line.
   - The existing milestone 2 to 5 checks still run.
   - Creates `/persist`, writes `/persist/note.txt`, runs `sync` and checks the
     bytes-written line. Then the test stops QEMU cleanly.
2. **Second boot with the same data disk.**
   - Boot check includes `Filesystem restored, 1 files from data disk`.
   - `cat /persist/note.txt` reads the saved text and `ls /persist` lists it.
   - Plain `format` prints the warning and the file still exists.
   - `format confirm` wipes the image and clears the filesystem; `cat` then
     reports `Not found`.
3. **Third boot with no data disk.**
   - Boot check includes `Filesystem: no data disk, starting empty`.
   - `disk` says the data disk is not present.
   - `sync` reports `no data disk (secondary master not present)`.
   - The shell still works.

Earlier milestone 2 to 5 checks remain. The test uses QEMU's emulated IDE disks,
keyboard and mouse, with all key input sent through the QEMU monitor.

## How to test

From the repository root:

```sh
cargo build --release --offline
cargo test -p kernel --lib --offline
cargo test -p aegis --test heap_alloc --offline
CARGO_NET_OFFLINE=true AEGIS_OFFLINE=1 make test
./run.sh uefi -display none
```

- `cargo test -p kernel --lib --offline` runs the host unit tests. New tests
  cover the AegisFS format (CRC-32 known vector, encode and decode round trip
  with nested folders and files, empty image, bad magic, bad version, bad
  checksum, truncated image, malformed node record, image too large), block
  sector helpers, ATA helpers (IDENTIFY model, sector count and LBA support,
  LBA28 register encoding and limits, status bits) and shell parsing for
  `disk`, `sync` and `format`.
- `cargo test -p aegis --test heap_alloc --offline` runs the heap integration
  test.
- `./scripts/qemu_test.sh` boots the BIOS image headless with a fresh data disk
  and runs the three QEMU runs above.
- `make test` runs the host unit tests, the heap integration test and the QEMU
  test.
- `./run.sh` creates or reuses `build/aegis-data.img`. To try persistence by
  hand: `mkdir /persist`, `write /persist/note.txt hello`, `sync`, close QEMU,
  run `./run.sh` again, then `cat /persist/note.txt`.

The final milestone 6 test results are recorded in `README.md`.

## What is unverified

The automated checks do not cover these items:

- Real hardware, real ATA controllers and physical disks. The tests use QEMU's
  emulated IDE controller and raw disk images only.
- Secondary slave devices, ATAPI/CD drives and optical media. Only the primary
  master and secondary master are probed.
- AHCI, NVMe, virtio-blk or USB storage. Aegis has only a legacy ATA PIO
  driver.
- DMA, disk interrupts, multi-sector commands and PIO transfer timing on slow
  hardware.
- Disks larger than 28-bit LBA (128 GiB) or images above the tested sizes.
- A real stuck controller or missing-disk hardware failure. The timeout paths
  are bounded in code, but the test only exercises QEMU's normal present and
  absent secondary master cases.
- Power loss or corruption in the middle of `sync`. The checksum detects a bad
  image and boot starts empty, but there is no journal, copy-on-write or
  recovery of the previous image.
- Bad-sector and hardware I/O errors during read or write.
- Large images close to the 2 MiB data disk limit, the 256-node limit and the
  64 KiB file limit in the QEMU test. The host format tests cover the encode
  limits and malformed records.
- Timing of `format confirm` on a corrupt header, where it wipes the whole
  4096-sector data disk.
- No journal, crash consistency, `fsck` repair, file cache or host tools to
  mount or inspect the image.
- No permissions, owners, timestamps, rename, copy, move, symlinks, quotas or
  encryption.
- No auto-save. Unsaved changes are lost unless the user runs `sync`.
- UEFI keyboard, shell and disk interaction beyond booting with the data disk
  attached. The scripted QEMU persistence test uses the BIOS image.
- QEMU monitor `system_reset` or a guest-initiated reset. The reboot test stops
  QEMU and starts a new process with the same data disk.
- Concurrent disk access from several tasks or CPUs, and SMP.
- Kernel mapping hardening, general kernel fault recovery and swap, as in
  earlier rounds.

## Files changed or added in round 6

New files:

- `kernel/src/block.rs`
- `kernel/src/ata.rs`
- `kernel/src/fsdisk.rs`
- `kernel/src/ata_driver.rs`
- `docs/ROUND6.md`

Changed files:

- `kernel/src/kfs.rs`
- `kernel/src/drivers.rs`
- `kernel/src/shell.rs`
- `kernel/src/main.rs`
- `kernel/src/console.rs`
- `kernel/src/lib.rs`
- `kernel/Cargo.toml`
- `Cargo.lock`
- `src/main.rs`
- `run.sh`
- `tests/qemu_serial_test.py`
- `README.md`
- `docs/ROADMAP.md`

`kernel/tests/heap_alloc.rs` remains the heap integration test. `LICENSE` is
unchanged and keeps the line `Copyright (c) 2026 Mark Sikorski (Ventqe)`.

## Next steps

The next roadmap item is M3: scheduling upgrades and process objects, followed
by the remaining driver work (input class, display class and drawn pointer,
more block drivers, PCI BAR/MMIO and IRQ routing), networking with privacy
defaults, the graphical desktop with a window manager, the code editor and
terminal, and the privacy tools including encryption. See `docs/ROADMAP.md`.
