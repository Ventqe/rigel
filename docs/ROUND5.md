# Aegis Round 5: Device Layer, PCI and PS/2 Mouse

This document describes milestone 5 of Aegis OS, version **0.5 "Fifth Light"**.
It builds on milestone 4 "Fourth Light" (Aegis 0.4). Milestone 5 adds a small
driver registry, PCI bus enumeration and a PS/2 mouse driver, as preparation
for a future graphical desktop.

## What changed

- Added a small driver registry in the kernel with a name, what each driver
  handles, an init function and a status (`ready`, `failed` or `not present`).
- Added the `devices` shell command to list every driver and its status.
- Added PCI bus enumeration through configuration ports `0xCF8`/`0xCFC`.
- Added the `pci` shell command with readable class names and subsystem IDs.
- Added a PS/2 mouse driver on the 8042 auxiliary port. It decodes 3-byte
  packets, handles IRQ12, keeps a small ring buffer of events and tracks a
  cursor position clamped to the screen.
- Added the `mouse` shell command to show buttons, last X/Y delta, packet
  counts, overflow flags and cursor position.
- Added the boot line:
  `[ OK ] PS/2 mouse: controller ready, waiting for data (IRQ12)`.
  It says the controller is ready; it does not claim a physical mouse was
  found.
- The boot screen now has 16 status lines with 20 px spacing, so all 16 fit at
  1280x720 and smaller screens.
- Updated the version to `Aegis 0.5 - Fifth Light`.
- Extended the host unit tests and the headless QEMU serial test.
- Updated `README.md`, `docs/ROADMAP.md` and added this document.

All earlier commands still work: `help`, `clear`, `about`, `mem`, `memtest`,
`heap`, `vmm`, `tasks`, `ls`, `cat`, `write`, `echo ... >> ...`, `mkdir`,
`rmdir`, `rm`, `tree`, `df`, `run`, `ticks`, `privacy`, `echo` and `version`.

## Driver registry

`kernel/src/drivers.rs` holds a fixed table of up to eight drivers. Each entry
has:

- a name, for example `ps2-mouse`;
- a short description of what it handles;
- an init function;
- a status: `ready`, `failed` or `not present`.

The built-in drivers are registered in a stable order and their init functions
run at boot, after the keyboard is ready and before memory setup:

| Name | Handles | Init result on QEMU pc |
| --- | --- | --- |
| `serial` | COM1 115200 serial output | `ready` |
| `timer` | PIT 100 Hz timer (IRQ0) | `ready` |
| `keyboard` | PS/2 keyboard (IRQ1) | `ready` |
| `pci` | PCI config space 0xCF8/0xCFC | `ready` |
| `ps2-mouse` | PS/2 mouse (IRQ12, 3-byte packets) | `ready` |

The `pci` init function only probes one function without allocating memory,
because the driver registry runs before the kernel heap exists. The full PCI
bus scan runs later from the `pci` shell command, when the heap is ready.

The `ps2-mouse` init function configures the 8042 controller. If the
controller does not answer, the status is `not present`; if the controller
answers but a later step fails, the status is `failed`. A missing mouse does
not stop the boot and does not break the keyboard.

### `devices` command

```text
aegis> devices
Device drivers:
  name       status      handles
  serial     ready       COM1 115200 serial output
  timer      ready       PIT 100 Hz timer (IRQ0)
  keyboard   ready       PS/2 keyboard (IRQ1)
  pci        ready       PCI config space 0xCF8/0xCFC
  ps2-mouse  ready       PS/2 mouse (IRQ12, 3-byte packets)
```

## PCI bus enumeration

`kernel/src/pci_scan.rs` reads PCI configuration space through ports `0xCF8`
(address) and `0xCFC` (data). For bus, slot and function it builds this 32-bit
address:

```text
0x8000_0000 | (bus << 16) | (slot << 11) | (function << 8) | (offset & 0xFC)
```

The scanner checks every bus from 0 to 255, every slot from 0 to 31 and every
function from 0 to 7. It skips a function when the vendor ID is `0xFFFF`
(an empty slot). For each non-empty function it reads:

- vendor ID and device ID at offset `0x00`;
- revision, programming interface, subclass and class code at offset `0x08`;
- subsystem vendor ID and subsystem device ID at offset `0x2C`.

`kernel/src/pci.rs` holds the `PciDevice` record and the readable class-name
table. Examples of class names:

- `0x01/0x01` -> `IDE storage`, `0x01/0x06` -> `SATA storage`,
  `0x01` fallback -> `Storage`;
- `0x02/0x00` -> `Ethernet network`, fallback -> `Network`;
- `0x03/0x00` -> `VGA display`, fallback -> `Display`;
- `0x06/0x00` -> `Host bridge`, `0x06/0x01` -> `ISA bridge`,
  `0x06/0x04` -> `PCI-to-PCI bridge`, fallback -> `Bridge`;
- `0x09/0x00` -> `Keyboard input`, `0x09/0x02` -> `Mouse input`,
  fallback -> `Input`;
- `0x0C/0x03` -> `USB serial bus`, fallback -> `Serial bus`;
- unknown classes -> `Unknown class`, `0xFF` -> `Unassigned`.

### `pci` command

```text
aegis> pci
PCI devices:
  0000:00.0  8086:1237  Host bridge (06:00)  subsystem 1af4:1100
  0000:01.0  8086:7000  ISA bridge (06:01)  subsystem 1af4:1100
  0000:01.1  8086:7010  IDE storage (01:01)  subsystem 1af4:1100
  0000:01.3  8086:7113  Other bridge (06:80)  subsystem 1af4:1100
  0000:02.0  1234:1111  VGA display (03:00)  subsystem 1af4:1100
```

This is the output on the QEMU `pc` machine used by the tests. It includes the
QEMU host bridge (`8086:1237`, class `06:00`). The scan is read-only: Aegis
does not write PCI configuration space and does not bind device-specific
drivers yet.

## PS/2 mouse driver

`kernel/src/mouse.rs` is the pure, host-testable part: button flags, packet
decoder and the 16-event ring buffer. `kernel/src/mouse_driver.rs` is the
kernel driver: 8042 commands, IRQ12 handling, cursor state and the `mouse`
snapshot.

### 8042 initialization

The keyboard and mouse share the 8042 controller. The mouse uses the
auxiliary port. During initialization the driver disables interrupts while it
polls, so a keyboard or mouse IRQ cannot consume a command response byte.

1. Flush any stale output bytes.
2. Send `0xA8` to enable the auxiliary port.
3. Send `0x20` to read the controller configuration byte.
4. Set bit 1 (enable IRQ12) and clear bit 5 (enable the auxiliary clock).
   Bit 0 (keyboard IRQ1) and bit 6 (translation) stay as they were.
5. Send `0x60` and the new configuration byte.
6. Send `0xD4` then `0xF6` to set the mouse defaults (3-byte packets, reporting
   off) and wait for ACK `0xFA`.
7. Send `0xD4` then `0xF4` to enable data reporting and wait for ACK `0xFA`.

Every wait is bounded. If the controller or mouse does not answer, init returns
`not present` instead of hanging. Interrupts are enabled again before init
returns.

The PIC masks are changed so the mouse can interrupt while the keyboard keeps
working:

- master PIC `0xF8`: IRQ0 (timer), IRQ1 (keyboard) and IRQ2 (cascade) unmasked;
- slave PIC `0xEF`: IRQ12 only unmasked.

IRQ12 is IDT vector 44. The handler reads the 8042 status first. It reads a
byte from port `0x60` only when the output-buffer-full bit (bit 0) and the
auxiliary-data bit (bit 5) are both set. Keyboard bytes stay for IRQ1. Then it
sends EOI to the slave PIC and the master PIC.

### Packet format and decoding

A standard PS/2 mouse packet is three bytes:

- byte 0: bit 0 left button, bit 1 right button, bit 2 middle button,
  bit 3 always 1 (sync), bit 4 X sign, bit 5 Y sign, bit 6 X overflow,
  bit 7 Y overflow;
- byte 1: X movement, 8-bit two's complement; the sign bit extends it to 16
  bits;
- byte 2: Y movement, 8-bit two's complement; the sign bit extends it to 16
  bits.

The decoder drops a first byte that lacks the sync bit (bit 3). It counts
dropped bytes and decoded packets. `MouseRing` stores up to 16 decoded events
in a FIFO. If the ring is full, it drops the oldest event. Other kernel code
can read events with `pop_event()`.

### Cursor state and `mouse` command

The cursor starts at the center of the screen: `(640, 360)` at 1280x720. X
positive moves right. PS/2 Y positive means up, so screen Y decreases. The
cursor is clamped to `0..width-1` and `0..height-1`.

```text
aegis> mouse
PS/2 mouse:
  Controller: ready, waiting for data (IRQ12, 3-byte packets)
  Packets decoded: 0, dropped bytes: 0, events waiting: 0
  Cursor: x=640, y=360 (screen 1280x720)
  Buttons: left=up right=up middle=up
  Last delta: dx=0, dy=0 (overflow x=no, y=no)
```

The command shows the controller state, decoded packet count, dropped bytes,
waiting events, cursor position, screen size, button state, last delta and
overflow flags. It does not draw a cursor on the framebuffer yet.

### QEMU monitor injection

QEMU's HMP monitor can inject relative mouse movement and button changes. The
headless QEMU test uses these monitor commands:

```text
mouse_move 40 30
mouse_move 10 -20
mouse_button 1
mouse_button 0
```

Observed state in QEMU `pc` after the two moves:

```text
Packets decoded: 2, dropped bytes: 0, events waiting: 2
Cursor: x=690, y=370 (screen 1280x720)
Buttons: left=up right=up middle=up
Last delta: dx=10, dy=20 (overflow x=no, y=no)
```

Then `mouse_button 1` gives `Packets decoded: 3` and `Buttons: left=down
right=up middle=up`. Then `mouse_button 0` gives `Packets decoded: 4` and
`Buttons: left=up right=up middle=up`.

## Shell commands added

| Command | What it does |
| --- | --- |
| `devices` | Lists every registered driver, its status and what it handles. |
| `pci` | Scans the PCI bus and prints bus:slot.function, vendor:device, readable class and subsystem IDs. |
| `mouse` | Shows the PS/2 mouse state, buttons, last delta, overflow flags and cursor position. |

## Expected boot line and layout

The new boot line is:

```text
[ OK ] PS/2 mouse: controller ready, waiting for data (IRQ12)
```

It appears after the PS/2 keyboard line and before the physical memory line.
The boot screen now has 16 status lines: GDT, IDT/PIC, PIT, keyboard, mouse,
physical memory, frame allocator, frame self-test, page tables, guard page,
kernel heap, filesystem, scheduler, user mode, COM1, and shell start. With
20 px line spacing all 16 fit at 1280x720.

## How to test

From the repository root:

```sh
cargo build --release
cargo test -p kernel --lib
cargo test -p aegis --test heap_alloc
./scripts/qemu_test.sh --keep-serial build/serial.log
make test
```

- `cargo test -p kernel --lib` runs the host unit tests. These include the
  existing syscall, filesystem, heap, allocator, shell and keyboard tests,
  plus three PCI class-name mapping tests and six mouse decoder and ring-buffer
  tests. Cargo prints the exact total.
- `cargo test -p aegis --test heap_alloc` runs the heap integration test.
- `./scripts/qemu_test.sh` boots the BIOS image headless and types through the
  QEMU monitor. It checks the mouse boot line, the `devices`, `pci` and `mouse`
  help entries, the `devices` output (including `ps2-mouse`), the `pci` output
  (including the QEMU host bridge), mouse movement and button clicks injected
  through the QEMU monitor, and all earlier checks. It prints `PASS: ...` and
  exits 0 on success.
- `make test` runs the host unit tests, the heap integration test and the QEMU
  test.

On the development machine (QEMU 11.0.0, headless), `make test` exited 0 with
53 host unit tests and 42 QEMU checks passing. `./run.sh uefi -display none`
reached `Aegis shell ready.` with all 16 `[ OK ]` lines, and a 1280x720
screenshot showed all 16 boot lines fit. The full milestone 5 results are in
`README.md`.

## What is unverified

The automated checks do not cover these items:

- Real hardware, a physical PS/2 mouse or a physical USB/laptop keyboard. The
  tests use QEMU's emulated PS/2 mouse and keyboard.
- A physical machine with no PS/2 mouse. The code has bounded waits and
  returns `not present`, but the no-mouse hardware path is not tested on real
  hardware.
- USB mice or HID devices. Aegis has no USB stack.
- Mouse wheel, horizontal scroll, 4-byte IntelliMouse packets or extra
  buttons beyond left, right and middle. The driver uses standard 3-byte
  packets only.
- Hardware overflow injection. The decoder's overflow flags are host-tested,
  but QEMU does not inject overflow packets in the test.
- Other QEMU machine types and other mouse devices. The test uses QEMU `pc`
  with the default PS/2 mouse.
- A visible QEMU window on a desktop and KVM acceleration. The automated
  checks use `-display none` and QEMU software emulation.
- UEFI keyboard input. The automated keyboard and mouse test uses the BIOS
  image.
- Framebuffer appearance at resolutions other than 1280x720.
- PCI devices beyond the QEMU `pc` set, PCI bridges below bus 0 or multiple
  buses with real devices. The scanner reads all buses and functions, but the
  test machine has devices only on bus 0.
- PCI config writes, BAR/MMIO mapping, PCI interrupt routing, PCI hotplug and
  device-specific PCI drivers. Milestone 5 only enumerates functions.
- A cursor drawn on the screen. The mouse command reports cursor state, but no
  desktop or pointer rendering exists yet.
- Long-running mouse and keyboard input stress, event ring overflow under
  real workloads, and concurrent access from several tasks or CPUs.
- Disk and persistence, a block driver, network drivers, sound, USB, SMP,
  general kernel page-fault recovery and kernel mapping hardening.

## Files changed or added in round 5

New files:

- `kernel/src/drivers.rs`
- `kernel/src/pci.rs`
- `kernel/src/pci_scan.rs`
- `kernel/src/mouse.rs`
- `kernel/src/mouse_driver.rs`
- `docs/ROUND5.md`

Changed files:

- `kernel/src/interrupts.rs`
- `kernel/src/main.rs`
- `kernel/src/shell.rs`
- `kernel/src/console.rs`
- `kernel/src/lib.rs`
- `kernel/Cargo.toml`
- `Cargo.lock`
- `tests/qemu_serial_test.py`
- `README.md`
- `docs/ROADMAP.md`

`kernel/tests/heap_alloc.rs` remains the heap integration test. `LICENSE` is
unchanged and keeps the line `Copyright (c) 2026 Mark Sikorski (Ventqe)`.

## Next steps

The next roadmap item is M3: scheduling upgrades and process objects. After
that come the rest of the driver layer (a block driver and the disk/persistence
stage of the filesystem, more device classes and drivers), networking with
privacy defaults, the graphical desktop with a window manager and a drawn
mouse pointer, the code editor and terminal, and the privacy tools.
