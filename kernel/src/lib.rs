//! Pure, host-testable logic shared by the Aegis kernel binary.
//!
//! The host tests run with `cargo test -p kernel --lib`. The kernel image builds
//! this crate as `no_std`.

#![cfg_attr(not(test), no_std)]

extern crate alloc;

pub mod allocator;
pub mod ata;
pub mod block;
pub mod crypto;
pub mod desktop;
pub mod editor;
pub mod elf;
pub mod files_app;
pub mod status;
pub mod fs;
pub mod fsdisk;
pub mod gfx;
pub mod handles;
pub mod perms;
pub mod pipeline;
pub mod pipe;
pub mod signals;
pub mod users;
pub mod heap;
pub mod keyboard;
pub mod mouse;
pub mod net;
pub mod pci;
pub mod proc;
pub mod shell;
pub mod syscall;
pub mod terminal;
pub mod vault;
