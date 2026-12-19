//! Aegis OS - milestone 8 kernel.
//!
//! A freestanding x86_64 kernel written from scratch in Rust. It boots through
//! the `bootloader` crate, sets up CPU tables and interrupts, starts a timer
//! and input drivers, reads the physical memory map, builds its own page
//! tables, maps a kernel heap, creates an in-memory filesystem, starts
//! preemptive kernel tasks, runs a ring 3 user program through `int 0x80`
//! syscalls, scans the PCI bus, and then starts a small text shell.

#![no_std]
#![no_main]
#![feature(abi_x86_interrupt, alloc_error_handler)]

extern crate alloc;

use bootloader_api::config::Mapping;
use bootloader_api::{BootInfo, BootloaderConfig, entry_point};
use core::panic::PanicInfo;
use core::sync::atomic::{AtomicBool, Ordering};

/// Writes formatted text to the framebuffer console (and mirrors it to COM1).
macro_rules! print {
    ($($arg:tt)*) => {{
        crate::console::write_fmt(format_args!($($arg)*));
    }};
}

/// Like `print!`, with a newline at the end.
macro_rules! println {
    () => {{
        crate::console::write_fmt(format_args!("\n"));
    }};
    ($($arg:tt)*) => {{
        crate::console::write_fmt(format_args!("{}\n", format_args!($($arg)*)));
    }};
}

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use kernel::allocator::FRAME_SIZE;
use kernel::keyboard::{KEY_BACKSPACE, KEY_ENTER, KEY_ESCAPE, KEY_TAB};
use kernel::shell::{Command, LineEditor, parse};
use kernel::perms;
use kernel::vault;

mod ata_driver;
mod auth;
mod console;
mod drivers;
mod e1000;
mod fwcfg;
mod gdt;
mod gui;
mod interrupts;
mod kfs;
mod kheap;
mod memory;
mod mouse_driver;
mod netstack;
mod pci_scan;
mod rng;
mod serial;
mod sync;
mod tasks;
mod user;
mod vmm;

/// Ask the bootloader to map all physical memory at a dynamic virtual address.
/// The allocator self-test, page-table builder and heap use that mapping.
pub static BOOTLOADER_CONFIG: BootloaderConfig = {
    let mut config = BootloaderConfig::new_default();
    config.mappings.physical_memory = Some(Mapping::Dynamic);
    config.kernel_stack_size = 128 * 1024;
    config
};

entry_point!(kernel_main, config = &BOOTLOADER_CONFIG);

fn kernel_main(boot_info: &'static mut BootInfo) -> ! {
    // 1. Serial first, so even an early panic is visible on the host.
    serial::init();
    serial::write_str("\nAegis 0.15 - Fifteenth Light | boot log\n");
    serial::write_str("Copyright (c) 2026 Mark Sikorski (Ventqe)\n\n");

    // 2. Framebuffer boot splash. Remember the framebuffer mapping before the
    // console takes ownership of the buffer; the page-table builder needs it.
    let framebuffer = boot_info
        .framebuffer
        .take()
        .expect("Aegis needs a framebuffer from the bootloader");
    let fb_info = framebuffer.info();
    let fb_virt = framebuffer.buffer().as_ptr() as u64;
    let fb_len = fb_info.byte_len;
    console::init(framebuffer);
    console::boot_splash();

    // 3. CPU descriptor tables.
    gdt::init();
    console::boot_line(true, "GDT + TSS loaded (own selectors, double-fault stack)");

    // 4. Interrupts, PIC, timer, keyboard queue.
    interrupts::init();
    interrupts::enable();
    console::boot_line(true, "IDT + PIC loaded (32 exception gates, 16 IRQ gates)");
    console::boot_line(true, "PIT timer running at 100 Hz (IRQ0 tick counter)");
    interrupts::wait_ticks(8);

    console::boot_line(true, "PS/2 keyboard ready (IRQ1, scancode set 1)");
    interrupts::wait_ticks(8);

    // 4b. Register the built-in drivers and run their init functions.
    drivers::register_builtin();
    drivers::init_all();
    match drivers::status_of("ps2-mouse") {
        Some(drivers::DriverStatus::Ready) => {
            console::boot_line(
                true,
                "PS/2 mouse: controller ready, waiting for data (IRQ12)",
            );
        }
        Some(drivers::DriverStatus::NotPresent) => {
            console::boot_line(
                true,
                "PS/2 mouse: not present (8042 auxiliary port unavailable)",
            );
        }
        Some(drivers::DriverStatus::Failed) => {
            console::boot_line(false, "PS/2 mouse: controller initialization failed");
        }
        None => {
            console::boot_line(false, "PS/2 mouse driver was not registered");
        }
    }
    interrupts::wait_ticks(8);

    // 5. Physical memory map and frame allocator.
    let summary = memory::init(boot_info);
    console::boot_line_fmt(
        true,
        format_args!(
            "Physical memory map: {} usable regions ({} total), {} MiB usable",
            summary.usable_regions,
            summary.total_regions,
            summary.usable_bytes / (1024 * 1024)
        ),
    );
    interrupts::wait_ticks(8);

    console::boot_line_fmt(
        true,
        format_args!(
            "Frame allocator ready: {} free frames of {} tracked (4 KiB frames)",
            summary.free_frames, summary.total_frames
        ),
    );
    interrupts::wait_ticks(8);

    // 6. Prove that real pages can be allocated, written, read and freed.
    match memory::self_test() {
        Ok(report) => {
            if report.wrote_memory {
                console::boot_line_fmt(
                    true,
                    format_args!(
                        "Frame allocator self-test: pages {:#x} and {:#x} written, read, freed",
                        report.frame_a, report.frame_b
                    ),
                );
            } else {
                console::boot_line(
                    true,
                    "Frame allocator self-test: 2 pages allocated and freed (no physical map)",
                );
            }
        }
        Err(error) => {
            console::boot_line_fmt(
                false,
                format_args!("Frame allocator self-test FAILED: {}", error),
            );
        }
    }
    interrupts::wait_ticks(8);

    // 7. Build and switch to the kernel's own page tables.
    match vmm::init(boot_info, fb_virt, fb_len) {
        Ok(()) => {
            console::boot_line(
                true,
                "Page tables: own PML4 active (kernel, framebuffer, physical map)",
            );
        }
        Err(error) => {
            console::boot_line_fmt(false, format_args!("Page tables FAILED: {}", error));
            panic!("page-table setup failed: {}", error);
        }
    }
    interrupts::wait_ticks(8);

    // 8. Controlled guard-page fault: the handler must recover and resume.
    match vmm::guard_test() {
        Ok(_report) => {
            console::boot_line(
                true,
                "Guard page test: unmapped page fault caught and recovered",
            );
        }
        Err(error) => {
            console::boot_line_fmt(false, format_args!("Guard page test FAILED: {}", error));
        }
    }
    interrupts::wait_ticks(8);

    // 9. Map the kernel heap and prove Vec/String/Box work through it.
    match kheap::init() {
        Ok(_report) => {
            console::boot_line(
                true,
                "Kernel heap ready: 8 MiB mapped; Vec/String/Box self-test passed",
            );
        }
        Err(error) => {
            console::boot_line_fmt(false, format_args!("Kernel heap FAILED: {}", error));
            panic!("kernel heap setup failed: {}", error);
        }
    }
    interrupts::wait_ticks(8);

    // 10. Create the in-memory filesystem and prove it works on the heap.
    match kfs::init() {
        Ok(()) => match kfs::self_test() {
            Ok(()) => {
                console::boot_line(
                    true,
                    "Filesystem ready: in-memory tree, self-test passed (heap back to baseline)",
                );
            }
            Err(error) => {
                console::boot_line_fmt(false, format_args!("Filesystem self-test FAILED: {}", error));
                panic!("filesystem self-test failed: {}", error);
            }
        },
        Err(error) => {
            console::boot_line_fmt(false, format_args!("Filesystem FAILED: {}", error));
            panic!("filesystem setup failed: {}", error);
        }
    }
    interrupts::wait_ticks(8);

    // 10b. Inspect the separate data disk. Legacy v1 images load with a notice;
    // encrypted v2 images ask for the passphrase up to three times; a missing,
    // blank or corrupt image leaves the filesystem empty and never panics.
    let mut legacy_image_loaded = false;
    match kfs::inspect_boot_disk() {
        kfs::BootDisk::NoDataDisk => {
            console::boot_line(true, "Filesystem: no data disk, starting empty");
        }
        kfs::BootDisk::ReadError(error) => {
            console::boot_line_fmt(
                false,
                format_args!(
                    "Filesystem: data disk read failed ({}), starting empty",
                    error
                ),
            );
        }
        kfs::BootDisk::Invalid(reason) => {
            console::boot_line_fmt(
                true,
                format_args!(
                    "Filesystem: data disk has no valid image ({}), starting empty",
                    reason
                ),
            );
        }
        kfs::BootDisk::LegacyV1 => match kfs::restore_legacy_v1() {
            Ok(info) => {
                legacy_image_loaded = info.legacy_image;
                console::boot_line_fmt(
                    true,
                    format_args!(
                        "Filesystem: legacy unencrypted v1 image loaded, {} files ({} bytes); the next sync will encrypt it",
                        info.files, info.bytes
                    ),
                );
            }
            Err(error) => console::boot_line_fmt(
                true,
                format_args!(
                    "Filesystem: data disk has no valid image ({}), starting empty",
                    error
                ),
            ),
        },
        kfs::BootDisk::EncryptedV2 => {
            console::boot_output(
                "Filesystem: encrypted v2 image on data disk, passphrase required",
            );
            let mut attempts = 0u32;
            loop {
                let passphrase = prompt_passphrase("Data disk passphrase: ");
                let result = match passphrase {
                    Some(passphrase) => kfs::unlock_encrypted(&passphrase),
                    None => Err(String::from(vault::VaultError::AuthFailed.as_str())),
                };
                match result {
                    Ok(info) => {
                        legacy_image_loaded = info.legacy_image;
                        console::boot_output("Passphrase accepted.");
                        console::boot_line_fmt(
                            true,
                            format_args!(
                                "Filesystem restored, {} files from data disk ({} bytes)",
                                info.files, info.bytes
                            ),
                        );
                        break;
                    }
                    Err(_) => {
                        attempts += 1;
                        console::boot_output(&format!(
                            "Wrong passphrase or damaged image (attempt {} of 3).",
                            attempts
                        ));
                        if attempts >= 3 {
                            console::boot_output(
                                "Too many wrong passphrases. Data disk locked; starting with an empty filesystem in memory only. Run 'format confirm' to wipe the disk, or reboot to try again.",
                            );
                            kfs::lock_disk();
                            break;
                        }
                    }
                }
            }
        }
    }
    if legacy_image_loaded {
        console::boot_output(
            "Notice: the image used legacy filesystem format v1. Its nodes are owned by owner (uid 0) with safe default modes (folders 0755, files 0644); the next sync writes the new format.",
        );
    }
    interrupts::wait_ticks(8);

    // 10b2. Load accounts from the restored filesystem. If accounts exist,
    // show the login prompt (user name, then masked password) on screen and
    // serial. A fresh disk starts as the built-in admin owner with a notice.
    auth::init_from_filesystem();
    if auth::has_users() {
        run_login_flow(true);
    } else {
        console::boot_output(
            "No accounts yet. Logged in as owner (admin). Run 'useradd <name>' to create accounts.",
        );
    }
    interrupts::wait_ticks(8);

    // 10c. Probe the e1000 NIC. This maps the MMIO BAR and sets up the rings,
    // but transmits nothing. Networking stays off until `net on`.
    let network_present = netstack::init();
    drivers::set_status(
        "net",
        if network_present {
            drivers::DriverStatus::Ready
        } else {
            drivers::DriverStatus::NotPresent
        },
    );
    let network_line = netstack::boot_line();
    console::boot_line(true, &network_line);
    interrupts::wait_ticks(8);

    // 11. Start the preemptive round-robin scheduler with built-in tasks.
    tasks::init();
    console::boot_line(
        true,
        "Scheduler ready: 3 tasks (shell, ticker, counter), round-robin 100 Hz",
    );
    interrupts::wait_ticks(8);

    // 12. Prove ring 3, user page tables and the int 0x80 syscall path.
    match user::run_program("hello", true) {
        Ok(result) => {
            if result.killed || result.exit_code != 0 {
                console::boot_line_fmt(
                    false,
                    format_args!(
                        "User mode self-test FAILED: exit code {}, killed {}",
                        result.exit_code, result.killed
                    ),
                );
                panic!("user-mode self-test failed");
            }
            if !user::captured_contains(b"Hello from Aegis user mode!") {
                console::boot_line(false, "User mode self-test FAILED: message was not captured");
                panic!("user-mode self-test did not capture the hello message");
            }
            console::boot_line(
                true,
                "User mode ready: ring 3 hello ran, wrote its message and exited 0",
            );
        }
        Err(error) => {
            console::boot_line_fmt(false, format_args!("User mode self-test FAILED: {}", error));
            panic!("user-mode self-test failed: {}", error);
        }
    }
    interrupts::wait_ticks(8);

    console::boot_line(true, "COM1 serial debug output active");
    interrupts::wait_ticks(8);
    console::boot_line(true, "Boot complete. Starting shell...");

    // Let the finished boot screen stay visible for a moment. The timer keeps
    // switching between the shell, ticker and counter tasks during this wait.
    interrupts::wait_ticks(40);

    // 12. Shell.
    console::enter_shell();
    serial::write_str("Aegis shell ready.\n");
    print_welcome();

    let mut editor = LineEditor::new();
    print_prompt();

    loop {
        while let Some(byte) = interrupts::pop_key() {
            match byte {
                KEY_ENTER => {
                    println!();
                    execute_line(editor.line());
                    editor.clear();
                    print_prompt();
                }
                KEY_BACKSPACE => {
                    if editor.backspace() {
                        console::put_byte(KEY_BACKSPACE);
                    }
                }
                KEY_TAB => {
                    if editor.push(b' ') {
                        console::put_byte(b' ');
                    }
                }
                0x20..=0x7e => {
                    if editor.push(byte) {
                        console::put_byte(byte);
                    }
                }
                _ => {}
            }
        }
        // Poll the NIC only while networking is on (the poll is a no-op when
        // off). This answers incoming ARP/ICMP echo requests while idle.
        user::reap_finished();
        netstack::poll_once();
        // Sleep until the next interrupt. The 100 Hz timer wakes us at least
        // every 10 ms, so keyboard input feels immediate.
        interrupts::wait_ticks(1);
    }
}

fn print_welcome() {
    println!("Aegis 0.15 - Fifteenth Light | privacy-first OS written from scratch in Rust");
    println!("No Linux code. No telemetry. Networking is off by default. Everything stays local.");
    if !auth::has_users() {
        println!("No accounts yet. You are logged in as owner (admin). Run 'useradd <name>' to create an account.");
    }
    println!("Logged in as {}.", auth::current_description());
    println!("Type 'help' and press Enter to see the commands.");
    println!();
}

fn print_prompt() {
    console::set_colors(console::ACCENT, console::BG);
    print!("aegis>");
    console::set_colors(console::TEXT, console::BG);
    print!(" ");
}

pub(crate) fn execute_command(command: Command<'_>) {
    match command {
        Command::Empty => {}
        Command::Help => print_help(),
        Command::Clear => console::clear(),
        Command::About => print_about(),
        Command::Mem => print_memory(),
        Command::Memtest => run_memtest_command(),
        Command::Heap => print_heap(),
        Command::Vmm => print_vmm(),
        Command::Tasks => print_tasks(),
        Command::Ls(path) => print_ls(path),
        Command::Cat(path) => print_cat(path),
        Command::Write { path, text } => run_write(path, text),
        Command::Append { path, text } => run_append(path, text),
        Command::Mkdir(path) => run_mkdir(path),
        Command::Rmdir(path) => run_rmdir(path),
        Command::Rm(path) => run_rm(path),
        Command::Tree => print_tree(),
        Command::Df => print_df(),
        Command::Devices => print_devices(),
        Command::Pci => print_pci(),
        Command::Mouse => print_mouse(),
        Command::Disk => print_disk(),
        Command::Crypt => print_crypt(),
        Command::Passwd => run_passwd_dispatch(),
        Command::PasswdDisk => run_disk_passwd(),
        Command::PasswdUser(target) => run_user_passwd(target),
        Command::Whoami => println!("{}", auth::current_name()),
        Command::Users => print_users(),
        Command::Useradd { name, admin } => run_useradd(name, admin),
        Command::Userdel(name) => run_userdel(name),
        Command::Su(name) => run_su(name),
        Command::Logout => run_logout(),
        Command::Stat(path) => print_stat(path),
        Command::Chmod { mode, path } => run_chmod(mode, path),
        Command::Chown { user, path } => run_chown(user, path),
        Command::NetStatus => print_net_status(),
        Command::NetOn => run_net_on(),
        Command::NetOff => run_net_off(),
        Command::NetConfig { ip, prefix, gateway, dns } => {
            run_net_config(ip, prefix, gateway, dns)
        }
        Command::NetInvalid => println!(
            "Usage: net [status|on|off|config <ip> <prefix> <gateway> <dns>]"
        ),
        Command::Ping(ip) => println!("{}", netstack::ping(ip)),
        Command::Dns(name) => println!("{}", netstack::dns_command(name)),
        Command::Arp => println!("{}", netstack::arp_table()),
        Command::Udp { ip, port, text } => println!("{}", netstack::udp_command(ip, port, text)),
        Command::Http { host, port, path, save } => {
            println!("{}", netstack::http_command(host, port, path, save))
        }
        Command::Gui => gui::run(),
        Command::Sync => run_sync(),
        Command::Status => print_status(),
        Command::Format(confirm) => run_format(confirm),
        Command::Run(rest) => run_user(rest),
        Command::Put(path) => run_put(path),
        Command::Ps => print_ps(),
        Command::Kill(rest) => run_kill(rest),
        Command::Jobs => print_jobs(),
        Command::Wait(rest) => run_wait(rest),
        Command::Wc(rest) => run_wc(rest),
        Command::Ticks => print_ticks(),
        Command::Privacy => print_privacy(),
        Command::Version => print_version(),
        Command::Echo(text) => println!("{}", text),
        Command::Unknown(name) => {
            console::set_colors(console::ERROR, console::BG);
            println!("Unknown command: '{}'. Type 'help'.", name);
            console::set_colors(console::TEXT, console::BG);
        }
    }
}

/// Runs one shell input line: pipeline/redirection lines go to the pipeline
/// engine, everything else uses the single-command parser.
pub(crate) fn execute_line(line: &str) {
    if kernel::pipeline::needs_pipeline(line) {
        run_pipeline_line(line);
    } else {
        execute_command(parse(line));
    }
}

fn report_program(done: &user::FinishedProgram) {
    if done.killed {
        console::set_colors(console::ERROR, console::BG);
        println!(
            "User program '{}' killed (exit code {})",
            done.name, done.exit_code
        );
        if done.signal != 0 {
            println!(
                "User program '{}' killed by signal {} ({})",
                done.name,
                done.signal,
                kernel::signals::signal_name(done.signal)
            );
        }
        console::set_colors(console::TEXT, console::BG);
    } else {
        console::set_colors(console::ACCENT, console::BG);
        println!(
            "User program '{}' exited with code {}",
            done.name, done.exit_code
        );
        console::set_colors(console::TEXT, console::BG);
    }
}

fn stage_program(words: &[String]) -> Option<(String, Vec<String>)> {
    if words.is_empty() {
        return None;
    }
    if words[0] == "run" && words.len() >= 2 {
        let path = words[1].clone();
        let args = words[2..].to_vec();
        return Some((path, args));
    }
    if words[0].starts_with('/') {
        return Some((words[0].clone(), words[1..].to_vec()));
    }
    None
}

fn count_wc(data: &[u8]) -> (usize, usize, usize) {
    let mut lines = 0usize;
    let mut words = 0usize;
    let mut in_word = false;
    for &byte in data {
        if byte == b'\n' {
            lines += 1;
        }
        let space = byte == b' ' || byte == b'\t' || byte == b'\n' || byte == b'\r';
        if space {
            in_word = false;
        } else if !in_word {
            in_word = true;
            words += 1;
        }
    }
    (lines, words, data.len())
}

fn run_builtin_stage(words: &[String], input: Option<&[u8]>) -> Result<Vec<u8>, String> {
    let name = words[0].to_ascii_lowercase();
    if name == "echo" {
        let mut text = String::new();
        for (index, part) in words[1..].iter().enumerate() {
            if index > 0 {
                text.push(' ');
            }
            text.push_str(part);
        }
        text.push('\n');
        return Ok(text.into_bytes());
    }
    if name == "cat" {
        if words.len() > 1 {
            return user::read_input_file(&words[1]);
        }
        return Ok(input.unwrap_or(&[]).to_vec());
    }
    if name == "wc" {
        let (data, label) = if words.len() > 1 {
            (user::read_input_file(&words[1])?, words[1].clone())
        } else {
            (input.unwrap_or(&[]).to_vec(), String::from("-"))
        };
        let (lines, count, bytes) = count_wc(&data);
        return Ok(format!("{} {} {} {}\n", lines, count, bytes, label).into_bytes());
    }
    let line = words.join(" ");
    let previous = console::begin_nested_capture();
    execute_command(parse(&line));
    Ok(console::end_nested_capture(previous).into_bytes())
}

fn pipeline_error(message: &str) {
    console::set_colors(console::ERROR, console::BG);
    println!("pipeline: {}", message);
    console::set_colors(console::TEXT, console::BG);
}

fn run_pipeline_line(line: &str) {
    let pipeline = match kernel::pipeline::parse_pipeline(line) {
        Ok(pipeline) => pipeline,
        Err(error) => {
            pipeline_error(error);
            return;
        }
    };
    if pipeline.background {
        run_background_pipeline(&pipeline);
        return;
    }
    let count = pipeline.stages.len();
    let mut links: Vec<usize> = Vec::new();
    for _ in 0..count.saturating_sub(1) {
        match user::pipe_create() {
            Ok(id) => links.push(id),
            Err(error) => {
                for id in links {
                    user::pipe_cleanup(id);
                }
                pipeline_error(&error);
                return;
            }
        }
    }
    let mut spawned: Vec<user::SpawnedProgram> = Vec::new();
    let mut failed = false;
    for (index, stage) in pipeline.stages.iter().enumerate() {
        let input = if let Some(path) = kernel::pipeline::stage_input_path(stage) {
            match user::read_input_file(path) {
                Ok(bytes) => Some(bytes),
                Err(error) => {
                    pipeline_error(&error);
                    failed = true;
                    break;
                }
            }
        } else if index > 0 {
            let id = links[index - 1];
            // Drain from the previous stage's pipe; for builtin producers the
            // writer is already closed, for user producers this blocks until
            // it finishes or fills the request.
            let data = user::pipe_read_blocking(id);
            user::pipe_take_all(id);
            Some(data)
        } else {
            None
        };
        let output_redirect = kernel::pipeline::stage_output(stage).map(|(p, a)| (p.to_string(), a));
        if let Some((path, args)) = stage_program(&stage.words) {
            let stdin = match input {
                Some(bytes) => {
                    let temp = match user::pipe_create() {
                        Ok(id) => id,
                        Err(error) => {
                            pipeline_error(&error);
                            failed = true;
                            break;
                        }
                    };
                    if let Err(error) = user::pipe_write_all(temp, &bytes) {
                        user::pipe_cleanup(temp);
                        pipeline_error(&error);
                        failed = true;
                        break;
                    }
                    user::pipe_close_write(temp);
                    user::StdinTarget::Pipe(temp)
                }
                None => user::StdinTarget::Terminal,
            };
            let stdout = if let Some((path, append)) = &output_redirect {
                match user::open_output_file(path, *append) {
                    Ok(target) => target,
                    Err(error) => {
                        pipeline_error(&error);
                        failed = true;
                        break;
                    }
                }
            } else if index + 1 < count {
                user::StdoutTarget::Pipe(links[index])
            } else {
                user::StdoutTarget::Terminal
            };
            let stdio = user::Stdio {
                stdin,
                stdout,
                stderr: user::StdoutTarget::Terminal,
            };
            let arg_refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
            match user::spawn_elf_with_stdio(&path, &arg_refs, stdio) {
                Ok(program) => spawned.push(program),
                Err(error) => {
                    pipeline_error(&error);
                    failed = true;
                    break;
                }
            }
        } else {
            let produced = match run_builtin_stage(&stage.words, input.as_deref()) {
                Ok(bytes) => bytes,
                Err(error) => {
                    pipeline_error(&error);
                    failed = true;
                    break;
                }
            };
            if let Some((path, append)) = &output_redirect {
                if let Err(error) = user::write_file_redirect(path, *append, &produced) {
                    pipeline_error(&error);
                    failed = true;
                    break;
                }
            } else if index + 1 < count {
                let out = links[index];
                if let Err(error) = user::pipe_write_all(out, &produced) {
                    pipeline_error(&error);
                    failed = true;
                    break;
                }
                user::pipe_close_write(out);
            } else {
                console::write_bytes(&produced);
            }
        }
    }
    for program in &spawned {
        let done = user::wait_program(program);
        report_program(&done);
    }
    for id in links {
        user::pipe_cleanup(id);
    }
    if failed {
        // Nothing else to do: the error was already printed.
    }
}

fn run_background_pipeline(pipeline: &kernel::pipeline::Pipeline) {
    if pipeline.stages.len() != 1 {
        pipeline_error("background pipelines must have one stage");
        return;
    }
    let stage = &pipeline.stages[0];
    let Some((path, args)) = stage_program(&stage.words) else {
        // Builtins in the background run immediately; there is no pid.
        run_pipeline_line(pipeline.stages[0]
            .words
            .join(" ")
            .as_str());
        return;
    };
    let stdin = if let Some(input_path) = kernel::pipeline::stage_input_path(stage) {
        match user::open_input_file(input_path) {
            Ok(target) => target,
            Err(error) => {
                pipeline_error(&error);
                return;
            }
        }
    } else {
        user::StdinTarget::Terminal
    };
    let stdout = if let Some((out_path, append)) = kernel::pipeline::stage_output(stage) {
        match user::open_output_file(out_path, append) {
            Ok(target) => target,
            Err(error) => {
                pipeline_error(&error);
                return;
            }
        }
    } else {
        user::StdoutTarget::Terminal
    };
    let stdio = user::Stdio {
        stdin,
        stdout,
        stderr: user::StdoutTarget::Terminal,
    };
    let arg_refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    match user::spawn_elf_with_stdio(&path, &arg_refs, stdio) {
        Ok(spawned) => {
            console::set_colors(console::ACCENT, console::BG);
            println!(
                "Started '{}' in the background (pid {}).",
                spawned.name, spawned.pid
            );
            console::set_colors(console::TEXT, console::BG);
        }
        Err(error) => pipeline_error(&error),
    }
}

fn print_help() {
    console::set_colors(console::ACCENT_ALT, console::BG);
    println!("Commands:");
    console::set_colors(console::TEXT, console::BG);
    println!("  help      Show this help");
    println!("  clear     Clear the screen");
    println!("  about     About Aegis");
    println!("  mem       Show memory map and allocator statistics");
    println!("  memtest   Run the frame allocator self-test");
    println!("  heap      Show kernel heap statistics and run the heap self-test");
    println!("  vmm       Show page tables and run the guard-page test");
    println!("  tasks     Show tasks, run counts and scheduler statistics");
    println!("  ls [-l] [path]  List folder contents (default /); -l shows owner, group and mode");
    println!("  stat path Show owner, group, mode, type and size of one path");
    println!("  chmod mode path  Change mode bits (owner or admin), for example chmod 640 /file");
    println!("  chown user path  Change owner (admin only)");
    println!("  whoami    Show the logged-in user");
    println!("  users     List accounts (name, uid, role; never hashes)");
    println!("  useradd name [admin]  Create an account and /home/name (admin only; asks for a password twice)");
    println!("  userdel name  Delete an account (admin only; never the owner or last admin)");
    println!("  su name   Switch user (asks for that password unless you are an admin)");
    println!("  passwd [name]  Change your password, or another user's as admin; 'passwd disk' changes the data disk passphrase");
    println!("  logout    Log out and return to the login prompt (exit also works)");
    println!("  cat path  Print a file");
    println!("  write path text  Create or overwrite a file");
    println!("  mkdir path  Create a folder");
    println!("  rmdir path  Remove an empty folder");
    println!("  rm path   Remove a file");
    println!("  tree      Show the folder tree");
    println!("  df        Show file count and bytes used");
    println!("  devices   List drivers and their status");
    println!("  pci       List PCI devices and readable class names");
    println!("  mouse     Show PS/2 mouse state and cursor position");
    println!("  disk      Show ATA disks, model, sectors, data disk and encryption status");
    println!("  crypt     Show data disk encryption format, KDF and passphrase state");
    println!("  status    Show privacy/status dashboard facts (user, network, disk, vault, RAM, uptime, programs)");
    println!("  net       Show network state (device, MAC, IP, gateway, DNS, link, packets)");
    println!("  net on    Turn networking on (off after every boot; sends nothing by itself)");
    println!("  net off   Turn networking off and clear pending state");
    println!("  net config <ip> <prefix> <gateway> <dns>  Set static network config (dns may be ip or ip:port)");
    println!("  ping ip   Send 4 ICMP echo requests and show replies and round trip time");
    println!("  dns name  Look up an A record with the configured DNS server");
    println!("  arp       Show the ARP cache");
    println!("  udp ip port text  Send one UDP datagram and show the reply");
    println!("  http host port path [save file]  Fetch HTTP over TCP (prints or saves, 4096-byte cap)");
    println!("  gui       Open the graphical desktop with Terminal, Files and Edit (Esc returns to shell)");
    println!("  sync      Encrypt and save the filesystem to the ATA data disk (admin only)");
    println!("  format    Wipe the encrypted AegisFS image (use 'format confirm')");
    println!("  run path [args...] [&]  Run an ELF64 program from AegisFS (add & for background)");
    println!("  run name  Run a built-in test program (hello, badptr, badcall)");
    println!("  ps        List tasks and user programs with pid, parent pid, user, state and program path");
    println!("  kill [-2|-9|-15] pid  Stop a user program (default SIGKILL; -15 SIGTERM, -2 SIGINT) and show its signal status");
    println!("  jobs      List running user programs and their program paths");
    println!("  wait pid  Wait for a shell-started background program and print its exit or signal status");
    println!("  wc [path] Count lines, words and bytes of a file (or stdin when piped)");
    println!("  pipes     Use cmd1 | cmd2, > file, >> file and < file for built-ins and user programs");
    println!("  put path  Upload a built ELF from fw_cfg or hex lines into AegisFS (memory until sync)");
    println!("  ticks     Show timer ticks and uptime");
    println!("  privacy   Show the privacy rules");
    println!("  echo ...  Print text or write to a pipe/file: echo hi > /f, echo more >> /f, cat < /f, ls | wc");
    println!("  version   Show build details");
}

fn print_about() {
    console::set_colors(console::ACCENT, console::BG);
    println!("Aegis 0.15 - Fifteenth Light");
    console::set_colors(console::TEXT, console::BG);
    println!("A small, privacy-first operating system written from scratch in Rust.");
    println!("Created by Mark Sikorski (Ventqe), 2026.");
    println!("No Linux code. No telemetry. Networking is off until you turn it on.");
    println!("Own page tables, a reusable kernel heap, preemptive kernel tasks, an in-memory filesystem with a persistent encrypted AegisFS data disk (format v2, ChaCha20-Poly1305, PBKDF2-HMAC-SHA256), ring 3 ELF64 user programs with their own address spaces, file handles and syscalls, a driver registry, ATA PIO disk access, PCI scanning, a PS/2 mouse driver and a framebuffer desktop with Terminal, Files and Edit apps.");
    println!("Use 'put /bin/hello' to upload a built program, then 'run /bin/hello' or 'run /bin/args one two'. 'ps' lists tasks and programs; 'kill <pid>' stops a user program.");
    println!("The 'gui' command opens the desktop; press Esc there to return to this shell.");
    println!("Use 'sync' to write the encrypted disk, 'passwd' to change the passphrase, 'crypt' for encryption status and 'format confirm' to wipe the disk.");
    println!("Networking is off by default. 'net on' enables the e1000 NIC, 'net off' stops it, and 'ping', 'dns', 'arp', 'udp' and 'http' send packets only when you ask.");
}

fn print_memory() {
    let snapshot = memory::snapshot();
    console::set_colors(console::ACCENT_ALT, console::BG);
    println!("Physical memory map (from bootloader):");
    console::set_colors(console::TEXT, console::BG);
    for index in 0..snapshot.region_count {
        let region = snapshot.regions[index];
        let kind = if region.usable { "usable  " } else { "reserved" };
        let size_kib = region.end.saturating_sub(region.start) / 1024;
        println!(
            "  {} {:#014x} - {:#014x}  ({} KiB)",
            kind, region.start, region.end, size_kib
        );
    }
    println!();

    console::set_colors(console::ACCENT, console::BG);
    println!("Frame allocator:");
    console::set_colors(console::TEXT, console::BG);
    let stats = snapshot.stats;
    println!(
        "  {} free frames of {} tracked; bitmap covers up to 4 GiB",
        stats.free_frames, stats.total_frames
    );
    println!(
        "  {} usable frames ({} KiB), {} frames in use, frame size {} bytes",
        stats.usable_frames,
        stats.usable_frames * (FRAME_SIZE / 1024),
        stats.used_frames,
        FRAME_SIZE
    );
    match snapshot.physical_offset {
        Some(offset) => println!("  Physical memory mapping offset: {:#x}", offset),
        None => println!("  Physical memory mapping: unavailable (self-test cannot write pages)"),
    }
    println!("  Policy: only usable RAM at or above 1 MiB is released to the allocator.");
    println!();

    match memory::self_test() {
        Ok(report) => {
            console::set_colors(console::ACCENT, console::BG);
            if report.wrote_memory {
                println!(
                    "Self-test: passed (allocated {:#x} and {:#x}, wrote and read both, freed them)",
                    report.frame_a, report.frame_b
                );
            } else {
                println!("Self-test: passed (allocated and freed 2 frames; no physical map)");
            }
            console::set_colors(console::TEXT, console::BG);
        }
        Err(error) => {
            console::set_colors(console::ERROR, console::BG);
            println!("Self-test: FAILED ({})", error);
            console::set_colors(console::TEXT, console::BG);
        }
    }
}

fn run_memtest_command() {
    match memory::self_test() {
        Ok(report) => {
            console::set_colors(console::ACCENT, console::BG);
            if report.wrote_memory {
                println!(
                    "Frame allocator self-test: passed (allocated {:#x} and {:#x}, wrote and read both, freed them)",
                    report.frame_a, report.frame_b
                );
            } else {
                println!("Frame allocator self-test: passed (allocated and freed 2 frames)");
            }
            console::set_colors(console::TEXT, console::BG);
        }
        Err(error) => {
            console::set_colors(console::ERROR, console::BG);
            println!("Frame allocator self-test: FAILED ({})", error);
            console::set_colors(console::TEXT, console::BG);
        }
    }
}

fn print_heap() {
    let stats = kheap::stats();
    let pages = kheap::mapped_pages();
    console::set_colors(console::ACCENT_ALT, console::BG);
    println!("Kernel heap:");
    console::set_colors(console::TEXT, console::BG);
    println!(
        "  Region: {:#x} - {:#x} ({} KiB, {} mapped pages)",
        kheap::HEAP_START,
        kheap::HEAP_START + kheap::HEAP_SIZE as u64,
        kheap::HEAP_SIZE / 1024,
        pages
    );
    println!(
        "  Used: {} bytes, free: {} bytes, total: {} bytes",
        stats.used_bytes, stats.free_bytes, stats.total_bytes
    );
    println!(
        "  Allocations: {}, frees: {}, free blocks: {}, largest free block: {} bytes",
        stats.allocations, stats.frees, stats.free_blocks, stats.largest_free
    );
    println!();

    match kheap::self_test() {
        Ok(_report) => {
            console::set_colors(console::ACCENT, console::BG);
            println!("Heap self-test: passed (Vec, String and Box allocated, checked and freed)");
            console::set_colors(console::TEXT, console::BG);
        }
        Err(error) => {
            console::set_colors(console::ERROR, console::BG);
            println!("Heap self-test: FAILED ({})", error);
            console::set_colors(console::TEXT, console::BG);
        }
    }
}

fn print_vmm() {
    let snapshot = vmm::snapshot();
    console::set_colors(console::ACCENT_ALT, console::BG);
    println!("Virtual memory:");
    console::set_colors(console::TEXT, console::BG);
    println!(
        "  Page tables: own PML4 at physical {:#x}; CR3 {:#x}",
        snapshot.pml4_phys, snapshot.cr3_phys
    );
    println!(
        "  Kernel image: virtual base {:#x}, ELF physical base {:#x}, {} KiB",
        snapshot.kernel_virt,
        snapshot.kernel_phys,
        snapshot.kernel_len / 1024
    );
    println!(
        "  Kernel stack: virtual {:#x}, {} KiB",
        snapshot.stack_virt,
        snapshot.stack_len / 1024
    );
    println!("  Boot info page: virtual {:#x}", snapshot.boot_info_virt);
    println!(
        "  Framebuffer: virtual {:#x}, {} KiB (write-through, no-cache)",
        snapshot.framebuffer_virt,
        snapshot.framebuffer_len / 1024
    );
    println!(
        "  Physical map: {:#x} -> 4 GiB window ({} 2 MiB pages)",
        snapshot.physical_offset, snapshot.mapped_2m
    );
    println!(
        "  Mapped: {} 4 KiB pages, {} 2 MiB pages",
        snapshot.mapped_4k, snapshot.mapped_2m
    );
    println!(
        "  Guard page: {:#x} (not mapped)",
        snapshot.guard_page
    );
    println!();

    match vmm::guard_test() {
        Ok(report) => {
            console::set_colors(console::ACCENT, console::BG);
            println!(
                "Guard page test: passed (read from unmapped {:#x} faulted and was recovered)",
                report.address
            );
            console::set_colors(console::TEXT, console::BG);
        }
        Err(error) => {
            console::set_colors(console::ERROR, console::BG);
            println!("Guard page test: FAILED ({})", error);
            console::set_colors(console::TEXT, console::BG);
        }
    }
}

fn print_tasks() {
    let snapshot = tasks::snapshot();
    console::set_colors(console::ACCENT_ALT, console::BG);
    println!("Scheduler: round-robin, preemptive at 100 Hz");
    console::set_colors(console::TEXT, console::BG);
    println!("Tasks:");
    println!("  id  name      state     runs  switches  ticks  stack");
    for index in 0..snapshot.count {
        let task = snapshot.tasks[index];
        if task.uses_boot_stack {
            println!(
                "  {:<3} {:<9} {:<9} {:<5} {:<9} {:<6} boot stack",
                task.id,
                task.name.as_str(),
                task.state.as_str(),
                task.runs,
                task.switches,
                task.ticks
            );
        } else {
            println!(
                "  {:<3} {:<9} {:<9} {:<5} {:<9} {:<6} {:#x} ({} KiB)",
                task.id,
                task.name.as_str(),
                task.state.as_str(),
                task.runs,
                task.switches,
                task.ticks,
                task.stack_bottom,
                task.stack_size / 1024
            );
        }
    }
    println!("Context switches: {}", snapshot.context_switches);
    println!(
        "ticker: beats={}, last tick={}",
        snapshot.ticker_beats, snapshot.ticker_last_tick
    );
    println!("counter: value={}", snapshot.counter_value);
}

fn fs_error(command: &str, error: kernel::fs::FsError) {
    console::set_colors(console::ERROR, console::BG);
    println!("{}: {}", command, error);
    console::set_colors(console::TEXT, console::BG);
}

fn print_ls(arg: &str) {
    let mut long = false;
    let mut path = "/";
    for word in arg.split_whitespace() {
        if word == "-l" || word == "-la" || word == "-al" {
            long = true;
        } else {
            path = word;
        }
    }
    match kfs::list(path) {
        Ok(entries) => {
            console::set_colors(console::ACCENT_ALT, console::BG);
            println!("Directory: {}", path);
            console::set_colors(console::TEXT, console::BG);
            if entries.is_empty() {
                println!("  (empty folder)");
            }
            for entry in entries {
                if long {
                    let kind_char = if entry.is_folder { 'd' } else { '-' };
                    let mode = perms::format_mode(entry.mode);
                    let owner = auth::display_name_for_uid(entry.uid);
                    let group = auth::group_name(entry.gid);
                    let slash = if entry.is_folder { "/" } else { "" };
                    println!(
                        "  {}{} {:<8} {:<8} {:>6}  {}{}",
                        kind_char, mode, owner, group, entry.size, entry.name, slash
                    );
                } else if entry.is_folder {
                    println!("  {}/  folder", entry.name);
                } else {
                    println!("  {}  {} bytes", entry.name, entry.size);
                }
            }
        }
        Err(error) => fs_error("ls", error),
    }
}

fn print_stat(path: &str) {
    let path = path.trim();
    if path.is_empty() {
        console::set_colors(console::ERROR, console::BG);
        println!("stat: usage: stat <path>");
        console::set_colors(console::TEXT, console::BG);
        return;
    }
    match kfs::stat(path) {
        Ok(meta) => {
            let kind = if meta.is_folder { "folder" } else { "file" };
            let owner = auth::display_name_for_uid(meta.uid);
            let group = auth::group_name(meta.gid);
            println!("Path: {}", path);
            println!("Type: {}", kind);
            println!("Owner: {} (uid {})", owner, meta.uid);
            println!("Group: {} (gid {})", group, meta.gid);
            println!(
                "Mode: {}{} ({})",
                if meta.is_folder { 'd' } else { '-' },
                perms::format_mode(meta.mode),
                perms::format_octal(meta.mode)
            );
            println!("Size: {} bytes", meta.size);
        }
        Err(error) => fs_error("stat", error),
    }
}

fn run_chmod(mode_text: &str, path: &str) {
    let path = path.trim();
    if mode_text.is_empty() || path.is_empty() {
        console::set_colors(console::ERROR, console::BG);
        println!("chmod: usage: chmod <mode> <path>");
        console::set_colors(console::TEXT, console::BG);
        return;
    }
    let mode = match perms::parse_mode(mode_text) {
        Ok(mode) => mode,
        Err(error) => {
            console::set_colors(console::ERROR, console::BG);
            println!("chmod: {}", error);
            console::set_colors(console::TEXT, console::BG);
            return;
        }
    };
    match kfs::chmod(path, mode & 0o777) {
        Ok(()) => println!(
            "Changed mode of {} to {} ({})",
            path,
            perms::format_mode(mode),
            perms::format_octal(mode)
        ),
        Err(error) => fs_error("chmod", error),
    }
}

fn run_chown(user: &str, path: &str) {
    let path = path.trim();
    if user.is_empty() || path.is_empty() {
        console::set_colors(console::ERROR, console::BG);
        println!("chown: usage: chown <user> <path>");
        console::set_colors(console::TEXT, console::BG);
        return;
    }
    if !auth::is_admin() {
        console::set_colors(console::ERROR, console::BG);
        println!("chown: Permission denied (admin only)");
        console::set_colors(console::TEXT, console::BG);
        return;
    }
    let Some((uid, gid, _)) = auth::lookup(user) else {
        console::set_colors(console::ERROR, console::BG);
        println!("chown: no such user '{}'", user);
        console::set_colors(console::TEXT, console::BG);
        return;
    };
    match kfs::chown(path, uid, gid) {
        Ok(()) => println!(
            "Changed owner of {} to {} (uid {}, gid {}).",
            path, user, uid, gid
        ),
        Err(error) => fs_error("chown", error),
    }
}

fn print_cat(path: &str) {
    match kfs::read(path) {
        Ok(bytes) => {
            let text = kfs::text_from_bytes(&bytes);
            println!("{}", text);
        }
        Err(error) => fs_error("cat", error),
    }
}

fn run_write(path: &str, text: &str) {
    match kfs::write(path, text) {
        Ok(()) => println!("Wrote {} bytes to {}", text.len(), path),
        Err(error) => fs_error("write", error),
    }
}

fn run_append(path: &str, text: &str) {
    match kfs::append(path, text) {
        Ok(()) => println!("Appended {} bytes to {}", text.len(), path),
        Err(error) => fs_error("echo", error),
    }
}

fn run_mkdir(path: &str) {
    match kfs::mkdir(path) {
        Ok(()) => println!("Created folder {}", path),
        Err(error) => fs_error("mkdir", error),
    }
}

fn run_rmdir(path: &str) {
    match kfs::rmdir(path) {
        Ok(()) => println!("Removed folder {}", path),
        Err(error) => fs_error("rmdir", error),
    }
}

fn run_rm(path: &str) {
    match kfs::remove(path) {
        Ok(()) => println!("Removed file {}", path),
        Err(error) => fs_error("rm", error),
    }
}

fn print_tree() {
    match kfs::tree() {
        Ok(entries) => {
            console::set_colors(console::ACCENT_ALT, console::BG);
            println!("Filesystem tree:");
            console::set_colors(console::TEXT, console::BG);
            for entry in entries {
                if entry.depth == 0 {
                    println!("/");
                    continue;
                }
                for _ in 0..entry.depth * 2 {
                    print!(" ");
                }
                if entry.is_folder {
                    println!("{}/", entry.name);
                } else {
                    println!("{} ({} bytes)", entry.name, entry.size);
                }
            }
        }
        Err(error) => fs_error("tree", error),
    }
}

fn print_df() {
    match kfs::stats() {
        Ok(stats) => {
            console::set_colors(console::ACCENT_ALT, console::BG);
            println!("Filesystem usage:");
            console::set_colors(console::TEXT, console::BG);
            println!("  Files: {}", stats.files);
            println!("  Folders: {}", stats.folders);
            println!("  Bytes used: {}", stats.bytes);
            println!("  Nodes: {} / {}", stats.nodes, kernel::fs::MAX_NODES);
        }
        Err(error) => fs_error("df", error),
    }
}

fn button_state(down: bool) -> &'static str {
    if down {
        "down"
    } else {
        "up"
    }
}

fn yes_no(value: bool) -> &'static str {
    if value {
        "yes"
    } else {
        "no"
    }
}

fn print_devices() {
    let (drivers, count) = drivers::snapshot();
    console::set_colors(console::ACCENT_ALT, console::BG);
    println!("Device drivers:");
    console::set_colors(console::TEXT, console::BG);
    println!("  {:<10} {:<11} {}", "name", "status", "handles");
    for index in 0..count {
        let driver = drivers[index];
        println!(
            "  {:<10} {:<11} {}",
            driver.name,
            driver.status.as_str(),
            driver.handles
        );
    }
}

fn print_pci() {
    let devices = pci_scan::scan();
    console::set_colors(console::ACCENT_ALT, console::BG);
    println!("PCI devices:");
    console::set_colors(console::TEXT, console::BG);
    if devices.is_empty() {
        println!("  (none found)");
        return;
    }
    for device in devices {
        println!(
            "  {:04x}:{:02x}.{}  {:04x}:{:04x}  {} ({:02x}:{:02x})  subsystem {:04x}:{:04x}",
            device.bus,
            device.slot,
            device.function,
            device.vendor,
            device.device,
            kernel::pci::class_name(device.class_code, device.subclass),
            device.class_code,
            device.subclass,
            device.subsystem_vendor,
            device.subsystem_id
        );
    }
}

fn print_mouse() {
    match mouse_driver::snapshot() {
        Some(state) => {
            console::set_colors(console::ACCENT_ALT, console::BG);
            println!("PS/2 mouse:");
            console::set_colors(console::TEXT, console::BG);
            println!("  Controller: ready, waiting for data (IRQ12, 3-byte packets)");
            println!(
                "  Packets decoded: {}, dropped bytes: {}, events waiting: {}",
                state.packets, state.dropped, state.pending_events
            );
            println!(
                "  Cursor: x={}, y={} (screen {}x{})",
                state.cursor_x, state.cursor_y, state.screen_width, state.screen_height
            );
            println!(
                "  Buttons: left={} right={} middle={}",
                button_state(state.buttons.left),
                button_state(state.buttons.right),
                button_state(state.buttons.middle)
            );
            println!(
                "  Last delta: dx={}, dy={} (overflow x={}, y={})",
                state.last_dx,
                state.last_dy,
                yes_no(state.overflow_x),
                yes_no(state.overflow_y)
            );
        }
        None => {
            console::set_colors(console::ERROR, console::BG);
            println!("mouse: controller not initialized or no mouse present");
            console::set_colors(console::TEXT, console::BG);
        }
    }
}

fn print_disk() {
    if !auth::is_admin() {
        console::set_colors(console::ERROR, console::BG);
        println!("disk: Permission denied (admin only)");
        console::set_colors(console::TEXT, console::BG);
        return;
    }
    console::set_colors(console::ACCENT_ALT, console::BG);
    println!("ATA PIO disks:");
    console::set_colors(console::TEXT, console::BG);
    let status = drivers::status_of("disk")
        .map(|status| status.as_str())
        .unwrap_or("not registered");
    println!("  Driver: {}", status);
    match ata_driver::primary_info() {
        Some(info) => println!(
            "  Primary master: {}, {} sectors, {} bytes/sector",
            info.model_str(),
            info.total_sectors,
            kernel::ata::SECTOR_SIZE
        ),
        None => println!("  Primary master: not present"),
    }
    match ata_driver::data_info() {
        Some(info) => {
            println!(
                "  Data disk (secondary master): {}, {} sectors, {} bytes/sector",
                info.model_str(),
                info.total_sectors,
                kernel::ata::SECTOR_SIZE
            );
            println!("  AegisFS: persistent image on the data disk");
            println!("  AegisFS encryption: {}", kfs::encryption_summary());
        }
        None => {
            println!("  Data disk (secondary master): not present");
            println!("  AegisFS: no data disk; the filesystem starts empty and sync is unavailable");
            println!("  AegisFS encryption: {}", kfs::encryption_summary());
        }
    }
}

/// Prompts for a passphrase on the text screen and serial. Typed characters are
/// never echoed and are never written to any log. Returns `None` when Esc is
/// pressed. In a headless test build with QEMU fw_cfg `opt/aegis/passphrase`,
/// that value is used instead of keyboard input.
fn prompt_passphrase(label: &str) -> Option<String> {
    let shell = console::shell_active();
    if shell {
        print!("{}", label);
    } else {
        console::boot_output(label);
    }
    if let Some(value) = fwcfg::passphrase_hook() {
        if shell {
            println!();
            println!("(passphrase from test hook)");
        } else {
            console::boot_output("(passphrase from test hook)");
        }
        return Some(value);
    }
    let mut buffer: Vec<u8> = Vec::new();
    loop {
        while let Some(key) = interrupts::pop_key() {
            match key {
                KEY_ENTER => {
                    if shell {
                        println!();
                    }
                    return Some(String::from_utf8_lossy(&buffer).into_owned());
                }
                KEY_ESCAPE => {
                    if shell {
                        println!();
                    }
                    return None;
                }
                KEY_BACKSPACE => {
                    buffer.pop();
                }
                0x20..=0x7e => {
                    if buffer.len() < vault::MAX_PASSPHRASE_LEN {
                        buffer.push(key);
                    }
                }
                _ => {}
            }
        }
        interrupts::wait_ticks(1);
    }
}

fn print_sync_report(report: &kfs::SyncReport) {
    console::set_colors(console::ACCENT, console::BG);
    let note = if report.encrypted {
        format!(
            "Synced filesystem to data disk: {} bytes written ({} sectors, image {} bytes), encrypted format v2",
            report.disk_bytes, report.sectors, report.image_bytes
        )
    } else {
        format!(
            "Synced filesystem to data disk: {} bytes written ({} sectors, image {} bytes)",
            report.disk_bytes, report.sectors, report.image_bytes
        )
    };
    crate::kfs::record_sync_note(&note);
    println!("{}", note);
    console::set_colors(console::TEXT, console::BG);
}

fn run_sync() {
    if !auth::is_admin() {
        console::set_colors(console::ERROR, console::BG);
        println!("sync: Permission denied (admin only)");
        console::set_colors(console::TEXT, console::BG);
        return;
    }
    if kfs::needs_passphrase_for_sync() {
        let Some(first) = prompt_passphrase("New data disk passphrase: ") else {
            println!("Cancelled. Data disk not written.");
            return;
        };
        if let Err(error) = vault::validate_passphrase(&first) {
            println!("{}. Data disk not written.", error.as_str());
            return;
        }
        let Some(second) = prompt_passphrase("Confirm passphrase: ") else {
            println!("Cancelled. Data disk not written.");
            return;
        };
        if first != second {
            println!("Passphrases do not match. Data disk not written.");
            return;
        }
        match kfs::sync_with_new_passphrase(&first) {
            Ok(report) => print_sync_report(&report),
            Err(error) => {
                console::set_colors(console::ERROR, console::BG);
                println!("sync: {}", error);
                console::set_colors(console::TEXT, console::BG);
            }
        }
        return;
    }
    match kfs::sync_to_disk() {
        Ok(report) => print_sync_report(&report),
        Err(error) => {
            console::set_colors(console::ERROR, console::BG);
            println!("sync: {}", error);
            console::set_colors(console::TEXT, console::BG);
        }
    }
}

fn run_passwd_dispatch() {
    if auth::has_users() {
        run_user_passwd(&auth::current_name());
    } else {
        run_disk_passwd();
    }
}

fn run_disk_passwd() {
    if !auth::is_admin() {
        console::set_colors(console::ERROR, console::BG);
        println!("passwd: Permission denied (admin only for the data disk passphrase)");
        console::set_colors(console::TEXT, console::BG);
        return;
    }
    match kfs::disk_mode() {
        kfs::DiskMode::NoDataDisk => {
            println!("passwd: no data disk (secondary master not present)");
            return;
        }
        kfs::DiskMode::Blank | kfs::DiskMode::LegacyV1 => {
            println!("passwd: data disk is not encrypted yet; run sync to set a passphrase.");
            return;
        }
        kfs::DiskMode::Locked => {
            println!("passwd: data disk is locked; reboot to retry the passphrase or run 'format confirm'.");
            return;
        }
        _ => {}
    }
    let Some(current) = prompt_passphrase("Current passphrase: ") else {
        println!("Cancelled. Passphrase not changed.");
        return;
    };
    if let Err(error) = kfs::check_passphrase(&current) {
        if error == "Wrong passphrase" {
            println!("Wrong passphrase. Passphrase not changed.");
        } else {
            println!("passwd: {}.", error);
        }
        return;
    }
    let Some(first) = prompt_passphrase("New passphrase: ") else {
        println!("Cancelled. Passphrase not changed.");
        return;
    };
    if let Err(error) = vault::validate_passphrase(&first) {
        println!("{}. Passphrase not changed.", error.as_str());
        return;
    }
    let Some(second) = prompt_passphrase("Confirm new passphrase: ") else {
        println!("Cancelled. Passphrase not changed.");
        return;
    };
    if first != second {
        println!("Passphrases do not match. Passphrase not changed.");
        return;
    }
    match kfs::reencrypt_with_new_passphrase(&first) {
        Ok(report) => {
            console::set_colors(console::ACCENT, console::BG);
            println!(
                "Passphrase changed; disk re-encrypted: {} bytes written ({} sectors, image {} bytes), encrypted format v2",
                report.disk_bytes, report.sectors, report.image_bytes
            );
            console::set_colors(console::TEXT, console::BG);
        }
        Err(error) => {
            console::set_colors(console::ERROR, console::BG);
            println!("passwd: {}. Passphrase not changed.", error);
            console::set_colors(console::TEXT, console::BG);
        }
    }
}

fn print_crypt() {
    if !auth::is_admin() {
        console::set_colors(console::ERROR, console::BG);
        println!("crypt: Permission denied (admin only)");
        console::set_colors(console::TEXT, console::BG);
        return;
    }
    let info = kfs::crypto_info();
    console::set_colors(console::ACCENT, console::BG);
    println!("AegisFS encryption:");
    console::set_colors(console::TEXT, console::BG);
    match info.mode {
        kfs::DiskMode::NoDataDisk => {
            println!("  Data disk: not present");
            println!("  Passphrase: not available");
        }
        kfs::DiskMode::Unknown => {
            println!("  Data disk: not inspected");
        }
        kfs::DiskMode::Blank => {
            println!("  Format version: none (blank or unformatted data disk)");
            println!("  Encryption: none");
            println!("  Key derivation: none yet (set on first sync)");
            println!("  Passphrase: not set");
        }
        kfs::DiskMode::LegacyV1 => {
            println!("  Format version: 1 (legacy, unencrypted)");
            println!("  Encryption: none (legacy v1 image)");
            println!("  Key derivation: none yet (set on next sync)");
            println!("  Passphrase: not set");
        }
        kfs::DiskMode::Encrypted => {
            let iterations = info.iterations.unwrap_or(vault::DEFAULT_ITERATIONS);
            println!("  Format version: 2");
            println!("  Encryption: ChaCha20-Poly1305 (authenticated encryption, encrypted at rest)");
            println!(
                "  Key derivation: PBKDF2-HMAC-SHA256 ({} iterations, random 16-byte salt)",
                iterations
            );
            println!("  Nonce: random 12 bytes per write");
            println!("  Passphrase: set and unlocked");
        }
        kfs::DiskMode::Locked => {
            println!("  Format version: 2");
            println!("  Encryption: ChaCha20-Poly1305 (authenticated encryption, encrypted at rest)");
            println!("  Key derivation: PBKDF2-HMAC-SHA256");
            println!("  Nonce: random 12 bytes per write");
            println!("  Passphrase: locked (wrong passphrase at boot)");
        }
    }
}

fn run_format(confirm: bool) {
    if !auth::is_admin() {
        console::set_colors(console::ERROR, console::BG);
        println!("format: Permission denied (admin only)");
        console::set_colors(console::TEXT, console::BG);
        return;
    }
    if !confirm {
        console::set_colors(console::ACCENT_ALT, console::BG);
        println!("WARNING: format erases all files on the Aegis data disk.");
        println!("Type 'format confirm' to continue.");
        console::set_colors(console::TEXT, console::BG);
        return;
    }
    match kfs::format_disk() {
        Ok(report) => {
            console::set_colors(console::ACCENT, console::BG);
            println!(
                "Formatted data disk: wiped {} bytes; in-memory filesystem is empty. The next sync will ask for a new passphrase.",
                report.wiped_bytes
            );
            println!("Accounts were reset to the built-in owner.");
            auth::reset_to_owner();
            console::set_colors(console::TEXT, console::BG);
        }
        Err(error) => {
            console::set_colors(console::ERROR, console::BG);
            println!("format: {}", error);
            console::set_colors(console::TEXT, console::BG);
        }
    }
}

/// Collects the live dashboard facts shared by `status` and the Status window.
pub(crate) fn collect_status() -> kernel::status::StatusFacts {
    let (enabled, present, ip, prefix, gateway, dns) = netstack::info();
    let fs = crate::kfs::stats().unwrap_or(kernel::fs::FsStats {
        files: 0,
        folders: 0,
        bytes: 0,
        nodes: 0,
    });
    let disk_used = fs.bytes as u64;
    let disk_total = crate::kfs::disk_capacity_bytes();
    let mem = crate::memory::snapshot().stats;
    let ram_total = mem.usable_frames as u64 * 4096;
    let ram_used = mem.used_frames as u64 * 4096;
    let snapshot = tasks::snapshot();
    let mut programs = 0usize;
    for index in 0..snapshot.count {
        if snapshot.tasks[index].is_user {
            programs += 1;
        }
    }
    let vault = match crate::kfs::disk_mode() {
        crate::kfs::DiskMode::NoDataDisk => kernel::status::VaultState::NoDisk,
        crate::kfs::DiskMode::Encrypted => kernel::status::VaultState::EncryptedUnlocked,
        crate::kfs::DiskMode::Locked => kernel::status::VaultState::EncryptedLocked,
        _ => kernel::status::VaultState::NotEncrypted,
    };
    kernel::status::StatusFacts {
        user: String::from(auth::current_name()),
        admin: auth::is_admin(),
        net_enabled: enabled,
        net_present: present,
        ip,
        prefix,
        gateway,
        dns,
        disk_used,
        disk_total,
        fs_bytes: fs.bytes as u64,
        fs_nodes: fs.nodes,
        fs_max_nodes: kernel::fs::MAX_NODES,
        vault,
        ram_total,
        ram_used,
        uptime_secs: interrupts::ticks() / interrupts::TIMER_HZ as u64,
        programs,
        last_sync: crate::kfs::sync_note(),
    }
}

fn print_status() {
    for line in collect_status().lines() {
        println!("{}", line);
    }
}

fn print_net_status() {
    println!("{}", netstack::status_text());
}

fn run_net_on() {
    match netstack::enable() {
        Ok(message) => println!("{}", message),
        Err(error) => println!("net: {}", error),
    }
}

fn run_net_off() {
    println!("{}", netstack::disable());
}

fn run_net_config(ip: &str, prefix: &str, gateway: &str, dns: &str) {
    match netstack::configure(ip, prefix, gateway, dns) {
        Ok(message) => println!("{}", message),
        Err(error) => println!("net config: {}", error),
    }
}

fn split_command_words(text: &str) -> (&str, &str) {
    let text = text.trim();
    match text.find(char::is_whitespace) {
        Some(index) => (&text[..index], text[index..].trim()),
        None => (text, ""),
    }
}

fn run_user(rest: &str) {
    let rest = rest.trim();
    if rest.is_empty() {
        console::set_colors(console::ERROR, console::BG);
        println!("Usage: run <path> [args...] [&] or run <hello|badptr|badcall>");
        console::set_colors(console::TEXT, console::BG);
        return;
    }
    let (first, trailing) = split_command_words(rest);
    if first.starts_with('/') {
        let mut background = false;
        let mut arg_text = trailing.trim();
        if arg_text == "&" {
            background = true;
            arg_text = "";
        } else if let Some(stripped) = arg_text.strip_suffix('&') {
            background = true;
            arg_text = stripped.trim();
        }
        let args: Vec<&str> = if arg_text.is_empty() {
            Vec::new()
        } else {
            arg_text.split_whitespace().collect()
        };
        if background {
            match user::spawn_elf(first, &args) {
                Ok(spawned) => {
                    console::set_colors(console::ACCENT, console::BG);
                    println!(
                        "Started '{}' in the background (pid {}).",
                        spawned.name, spawned.pid
                    );
                    console::set_colors(console::TEXT, console::BG);
                }
                Err(error) => {
                    console::set_colors(console::ERROR, console::BG);
                    println!("run: {}", error);
                    console::set_colors(console::TEXT, console::BG);
                }
            }
            return;
        }
        match user::run_elf(first, &args) {
            Ok(done) => report_program(&done),
            Err(error) => {
                console::set_colors(console::ERROR, console::BG);
                println!("run: {}", error);
                console::set_colors(console::TEXT, console::BG);
            }
        }
        return;
    }

    match user::run_program(first, false) {
        Ok(result) => {
            if result.killed {
                console::set_colors(console::ERROR, console::BG);
                println!("User program '{}' killed (exit code {})", first, result.exit_code);
                console::set_colors(console::TEXT, console::BG);
            } else {
                console::set_colors(console::ACCENT, console::BG);
                println!("User program '{}' exited with code {}", first, result.exit_code);
                console::set_colors(console::TEXT, console::BG);
            }
        }
        Err(error) => {
            console::set_colors(console::ERROR, console::BG);
            println!("run: {}", error);
            console::set_colors(console::TEXT, console::BG);
        }
    }
}

fn print_ps() {
    user::reap_finished();
    let snapshot = tasks::snapshot();
    console::set_colors(console::ACCENT_ALT, console::BG);
    println!("PID  PPID USER      STATE    PATH");
    console::set_colors(console::TEXT, console::BG);
    for index in 0..snapshot.count {
        let task = snapshot.tasks[index];
        let (ppid, path, uid) = if task.is_user {
            user::process_extra(task.pid)
        } else {
            (0, String::from("kernel"), None)
        };
        let user = match uid {
            Some(uid) => auth::display_name_for_uid(uid),
            None => String::from("kernel"),
        };
        let name = if path.is_empty() {
            task.name.as_str().to_string()
        } else {
            path
        };
        println!(
            "{:<4} {:<4} {:<9} {:<8} {}",
            task.pid,
            ppid,
            user,
            task.state.as_str(),
            name
        );
    }
}

fn print_jobs() {
    user::reap_finished();
    let snapshot = tasks::snapshot();
    console::set_colors(console::ACCENT_ALT, console::BG);
    println!("PID  PPID STATE    PATH");
    console::set_colors(console::TEXT, console::BG);
    for index in 0..snapshot.count {
        let task = snapshot.tasks[index];
        if !task.is_user || task.state == tasks::TaskState::Finished {
            continue;
        }
        let (ppid, path, _) = user::process_extra(task.pid);
        let name = if path.is_empty() {
            task.name.as_str().to_string()
        } else {
            path
        };
        println!(
            "{:<4} {:<4} {:<8} {}",
            task.pid,
            ppid,
            task.state.as_str(),
            name
        );
    }
}

fn run_wait(arg: &str) {
    let arg = arg.trim();
    if arg.is_empty() {
        console::set_colors(console::ERROR, console::BG);
        println!("wait: usage: wait <pid>");
        console::set_colors(console::TEXT, console::BG);
        return;
    }
    let Ok(pid) = arg.parse::<u64>() else {
        console::set_colors(console::ERROR, console::BG);
        println!("wait: invalid pid '{}'", arg);
        console::set_colors(console::TEXT, console::BG);
        return;
    };
    match user::wait_shell_pid(pid) {
        Ok((exit_code, killed, signal)) => {
            if killed {
                console::set_colors(console::ERROR, console::BG);
                println!(
                    "Process {} killed by signal {} ({})",
                    pid,
                    signal,
                    kernel::signals::signal_name(signal)
                );
            } else {
                console::set_colors(console::ACCENT, console::BG);
                println!("Process {} exited with code {}", pid, exit_code);
            }
            console::set_colors(console::TEXT, console::BG);
        }
        Err(error) => {
            console::set_colors(console::ERROR, console::BG);
            println!("wait: {}", error);
            console::set_colors(console::TEXT, console::BG);
        }
    }
}

fn run_wc(arg: &str) {
    let arg = arg.trim();
    let (data, label) = if arg.is_empty() {
        (Vec::new(), String::from("-"))
    } else {
        match user::read_input_file(arg) {
            Ok(data) => (data, arg.to_string()),
            Err(error) => {
                console::set_colors(console::ERROR, console::BG);
                println!("wc: {}", error);
                console::set_colors(console::TEXT, console::BG);
                return;
            }
        }
    };
    let (lines, words, bytes) = count_wc(&data);
    println!("{} {} {} {}", lines, words, bytes, label);
}

fn run_kill(arg: &str) {
    let arg = arg.trim();
    if arg.is_empty() {
        console::set_colors(console::ERROR, console::BG);
        println!("kill: usage: kill [-2|-9|-15] <pid>");
        console::set_colors(console::TEXT, console::BG);
        return;
    }
    let parts: Vec<&str> = arg.split_whitespace().collect();
    let mut signal = kernel::signals::SIGKILL;
    let pid_text;
    if parts.len() >= 2 {
        let flag = parts[0].trim_start_matches('-');
        match flag {
            "9" => signal = kernel::signals::SIGKILL,
            "15" | "TERM" => signal = kernel::signals::SIGTERM,
            "2" | "INT" => signal = kernel::signals::SIGINT,
            _ => {
                console::set_colors(console::ERROR, console::BG);
                println!("kill: unknown signal '-{}' (use -2, -9 or -15)", flag);
                console::set_colors(console::TEXT, console::BG);
                return;
            }
        }
        pid_text = parts[1];
    } else {
        pid_text = parts[0];
    }
    let Ok(pid) = pid_text.parse::<u64>() else {
        console::set_colors(console::ERROR, console::BG);
        println!("kill: invalid pid '{}'", pid_text);
        console::set_colors(console::TEXT, console::BG);
        return;
    };
    match user::kill_pid_signal(pid, signal) {
        Ok(killed) => {
            console::set_colors(console::ACCENT, console::BG);
            println!(
                "Killed user program '{}' (pid {}).",
                killed.name, killed.pid
            );
            println!(
                "Program '{}' terminated by signal {} ({}).",
                killed.name,
                killed.signal,
                kernel::signals::signal_name(killed.signal)
            );
            console::set_colors(console::TEXT, console::BG);
        }
        Err(error) => {
            console::set_colors(console::ERROR, console::BG);
            println!("kill: {}", error);
            console::set_colors(console::TEXT, console::BG);
        }
    }
}

fn decode_hex(text: &str) -> Option<Vec<u8>> {
    if text.len() % 2 != 0 {
        return None;
    }
    let mut out = Vec::with_capacity(text.len() / 2);
    let bytes = text.as_bytes();
    let mut index = 0usize;
    while index < bytes.len() {
        let high = hex_digit(bytes[index])?;
        let low = hex_digit(bytes[index + 1])?;
        out.push((high << 4) | low);
        index += 2;
    }
    Some(out)
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

const PUT_MAX_BYTES: usize = kernel::fs::MAX_FILE_SIZE;

fn run_put(path: &str) {
    let path = path.trim();
    if path.is_empty() {
        console::set_colors(console::ERROR, console::BG);
        println!("put: usage: put <path>");
        console::set_colors(console::TEXT, console::BG);
        return;
    }
    if !path.starts_with('/') {
        console::set_colors(console::ERROR, console::BG);
        println!("put: path must start with /");
        console::set_colors(console::TEXT, console::BG);
        return;
    }
    let base = match path.rfind('/') {
        Some(index) if index + 1 < path.len() => &path[index + 1..],
        _ => path,
    };
    if let Some(data) = fwcfg::program_hook(base) {
        if data.len() > PUT_MAX_BYTES {
            console::set_colors(console::ERROR, console::BG);
            println!("put: file too large (max {} bytes)", PUT_MAX_BYTES);
            console::set_colors(console::TEXT, console::BG);
            return;
        }
        match kfs::write_put(path, &data) {
            Ok(()) => {
                console::set_colors(console::ACCENT, console::BG);
                println!(
                    "Put {}: {} bytes (from fw_cfg, mode 0755 for new files), in memory until sync.",
                    path,
                    data.len()
                );
                console::set_colors(console::TEXT, console::BG);
            }
            Err(error) => fs_error("put", error),
        }
        return;
    }

    // Manual upload: hex lines from the keyboard, ended by a line with '.'.
    println!(
        "Upload {} as hex lines, then a line with '.' (in memory until sync):",
        path
    );
    let mut data: Vec<u8> = Vec::new();
    let mut line = String::new();
    let mut line_no = 0usize;
    loop {
        let Some(byte) = interrupts::pop_key() else {
            interrupts::wait_ticks(1);
            continue;
        };
        match byte {
            KEY_ENTER => {
                println!();
                line_no += 1;
                let text = line.trim().to_string();
                line.clear();
                if text == "." {
                    break;
                }
                let clean: String = text.chars().filter(|c| !c.is_whitespace()).collect();
                let Some(chunk) = decode_hex(&clean) else {
                    console::set_colors(console::ERROR, console::BG);
                    println!("put: invalid hex on line {}", line_no);
                    console::set_colors(console::TEXT, console::BG);
                    return;
                };
                if data.len() + chunk.len() > PUT_MAX_BYTES {
                    console::set_colors(console::ERROR, console::BG);
                    println!("put: file too large (max {} bytes)", PUT_MAX_BYTES);
                    console::set_colors(console::TEXT, console::BG);
                    return;
                }
                data.extend_from_slice(&chunk);
            }
            KEY_BACKSPACE => {
                if line.pop().is_some() {
                    console::put_byte(KEY_BACKSPACE);
                }
            }
            0x20..=0x7e => {
                if line.len() < 4096 {
                    line.push(byte as char);
                    console::put_byte(byte);
                }
            }
            _ => {}
        }
    }
    match kfs::write_put(path, &data) {
        Ok(()) => {
            console::set_colors(console::ACCENT, console::BG);
            println!(
                "Put {}: {} bytes (from shell hex, mode 0755 for new files), in memory until sync.",
                path,
                data.len()
            );
            console::set_colors(console::TEXT, console::BG);
        }
        Err(error) => fs_error("put", error),
    }
}

static LOGIN_HOOK_USED: AtomicBool = AtomicBool::new(false);

fn print_users() {
    let rows = auth::list_users();
    console::set_colors(console::ACCENT_ALT, console::BG);
    println!("NAME      UID   ROLE    PASSWORD");
    console::set_colors(console::TEXT, console::BG);
    for row in rows {
        let role = if row.admin { "admin" } else { "user" };
        let password = if row.password_set { "set" } else { "not set" };
        println!("{:<9} {:<5} {:<7} {}", row.name, row.uid, role, password);
    }
}

fn print_error_line(text: &str) {
    console::set_colors(console::ERROR, console::BG);
    println!("{}", text);
    console::set_colors(console::TEXT, console::BG);
}

fn read_input_line(masked: bool, echo: bool) -> Option<String> {
    let mut buffer: Vec<u8> = Vec::new();
    loop {
        while let Some(key) = interrupts::pop_key() {
            match key {
                KEY_ENTER => {
                    if console::shell_active() {
                        println!();
                    }
                    return Some(String::from_utf8_lossy(&buffer).into_owned());
                }
                KEY_ESCAPE => return None,
                KEY_BACKSPACE => {
                    if buffer.pop().is_some() && echo && !masked {
                        console::put_byte(KEY_BACKSPACE);
                    }
                }
                0x20..=0x7e => {
                    if buffer.len() < 128 {
                        buffer.push(key);
                        if echo && !masked {
                            console::put_byte(key);
                        }
                    }
                }
                _ => {}
            }
        }
        interrupts::wait_ticks(1);
    }
}

/// Asks for a secret in the text shell (masked, never echoed or logged).
fn ask_secret(label: &str) -> Option<String> {
    print!("{}", label);
    let result = read_input_line(true, false);
    if result.is_none() {
        println!();
    }
    result
}

/// Login prompt for boot (screen and serial) or the shell after logout.
fn run_login_flow(boot: bool) {
    if boot {
        console::boot_output("Aegis login required. Enter user name, then password.");
    }
    let mut allow_hook = true;
    loop {
        let user_hook = if allow_hook && !LOGIN_HOOK_USED.load(Ordering::Relaxed) {
            fwcfg::user_hook()
        } else {
            None
        };
        let name = match user_hook {
            Some(user) => {
                if boot {
                    console::boot_output(&format!("login: {}", user));
                } else {
                    println!("login: {}", user);
                }
                user
            }
            None => {
                if boot {
                    console::boot_output("login: ");
                    match read_input_line(false, false) {
                        Some(name) => {
                            console::boot_output(&format!("User: {}", name));
                            name
                        }
                        None => continue,
                    }
                } else {
                    print!("login: ");
                    match read_input_line(false, true) {
                        Some(name) => name,
                        None => continue,
                    }
                }
            }
        };
        let password_hook = if allow_hook && !LOGIN_HOOK_USED.load(Ordering::Relaxed) {
            fwcfg::password_hook()
        } else {
            None
        };
        let password = match password_hook {
            Some(password) => {
                if boot {
                    console::boot_output("Password: (from test hook, not shown)");
                } else {
                    println!("Password: (from test hook, not shown)");
                }
                password
            }
            None => {
                if boot {
                    console::boot_output("Password: ");
                    match read_input_line(true, false) {
                        Some(password) => password,
                        None => continue,
                    }
                } else {
                    match ask_secret("Password: ") {
                        Some(password) => password,
                        None => continue,
                    }
                }
            }
        };
        allow_hook = false;
        LOGIN_HOOK_USED.store(true, Ordering::Relaxed);
        match auth::login(&name, &password) {
            Ok(()) => {
                let message = format!("Logged in as {}.", auth::current_description());
                if boot {
                    console::boot_output(&message);
                } else {
                    println!("{}", message);
                }
                return;
            }
            Err(_) => {
                let message = "Login failed: wrong user name or password.";
                if boot {
                    console::boot_output(message);
                } else {
                    println!("{}", message);
                }
            }
        }
    }
}

fn run_useradd(name: &str, admin: bool) {
    let name = name.trim();
    if name.is_empty() {
        print_error_line("useradd: usage: useradd <name> [admin]");
        return;
    }
    if !auth::is_admin() {
        print_error_line("useradd: only an admin can add users");
        return;
    }
    if !console::shell_active() {
        print_error_line("useradd: run this in the text shell (interactive password prompt)");
        return;
    }
    let Some(first) = ask_secret(&format!("New password for {}: ", name)) else {
        println!("useradd: cancelled.");
        return;
    };
    let Some(second) = ask_secret("Confirm password: ") else {
        println!("useradd: cancelled.");
        return;
    };
    if first != second {
        print_error_line("useradd: passwords do not match.");
        return;
    }
    match auth::useradd(name, admin, &first) {
        Ok(message) => {
            println!("{}", message);
            if !auth::owner_password_set() {
                println!("Note: admin 'owner' has no password yet. Run 'passwd owner' before logging out.");
            }
        }
        Err(error) => print_error_line(&format!("useradd: {}", error)),
    }
}

fn run_userdel(name: &str) {
    let name = name.trim();
    if name.is_empty() {
        print_error_line("userdel: usage: userdel <name>");
        return;
    }
    match auth::userdel(name) {
        Ok(message) => println!("{}", message),
        Err(error) => print_error_line(&format!("userdel: {}", error)),
    }
}

fn run_su(name: &str) {
    let name = name.trim();
    if name.is_empty() {
        print_error_line("su: usage: su <name>");
        return;
    }
    if !console::shell_active() {
        print_error_line("su: run this in the text shell (interactive password prompt)");
        return;
    }
    if !auth::exists(name) {
        print_error_line(&format!("su: no such user '{}'", name));
        return;
    }
    if auth::is_admin() {
        match auth::su(name, None) {
            Ok(()) => println!("Switched to {}.", auth::current_description()),
            Err(error) => print_error_line(&format!("su: {}", error)),
        }
        return;
    }
    let Some(password) = ask_secret(&format!("Password for {}: ", name)) else {
        println!("su: cancelled.");
        return;
    };
    match auth::su(name, Some(&password)) {
        Ok(()) => println!("Switched to {}.", auth::current_description()),
        Err(_) => print_error_line("su: authentication failed."),
    }
}

fn run_user_passwd(target: &str) {
    let target = target.trim();
    if target.is_empty() {
        print_error_line("passwd: usage: passwd [name] | passwd disk");
        return;
    }
    if !console::shell_active() {
        print_error_line("passwd: run this in the text shell (interactive password prompt)");
        return;
    }
    if !auth::exists(target) {
        print_error_line(&format!("passwd: no such user '{}'", target));
        return;
    }
    let current = auth::current_name();
    if target == current {
        let Some(now) = ask_secret("Current password: ") else {
            println!("passwd: cancelled.");
            return;
        };
        if !auth::verify_current_password(target, &now) {
            print_error_line("passwd: wrong current password. Password not changed.");
            return;
        }
    } else if !auth::is_admin() {
        print_error_line("passwd: only an admin can change another user's password");
        return;
    }
    let Some(first) = ask_secret(&format!("New password for {}: ", target)) else {
        println!("passwd: cancelled.");
        return;
    };
    if first.is_empty() {
        print_error_line("passwd: password cannot be empty.");
        return;
    }
    let Some(second) = ask_secret("Confirm new password: ") else {
        println!("passwd: cancelled.");
        return;
    };
    if first != second {
        print_error_line("passwd: passwords do not match. Password not changed.");
        return;
    }
    match auth::set_password(target, &first) {
        Ok(message) => println!("{}", message),
        Err(error) => print_error_line(&format!("passwd: {}", error)),
    }
}

fn run_logout() {
    if !console::shell_active() {
        print_error_line("logout: close the desktop (Esc) first, then run logout in the shell.");
        return;
    }
    println!("Logged out.");
    auth::logout();
    run_login_flow(false);
}

fn print_ticks() {
    let ticks = interrupts::ticks();
    let hz = interrupts::TIMER_HZ as u64;
    let seconds = ticks / hz;
    let hundredths = (ticks % hz) * 100 / hz;
    println!("Timer ticks: {} (PIT at {} Hz)", ticks, hz);
    println!("Uptime: {}.{:02} s since the timer started", seconds, hundredths);
}

fn print_privacy() {
    console::set_colors(console::ACCENT, console::BG);
    println!("Aegis privacy rules for milestone 12:");
    console::set_colors(console::TEXT, console::BG);
    println!("  - Networking is off after every boot. The NIC sends nothing until you run 'net on'.");
    println!("  - No telemetry, no accounts, no automatic connections, no background traffic.");
    println!("  - No automatic DHCP or DNS. Addresses are static; DNS is queried only by 'dns' or 'http'.");
    println!("  - Packet payloads, queries and browsing history are not logged to the disk or serial log; only command output is shown.");
    println!("  - Received data is never written to the persistent disk unless you save it with 'http ... save' and then run 'sync'.");
    println!("  - The e1000 NIC uses a random locally administered MAC address each boot.");
    println!("  - The data disk is encrypted at rest (format v2: ChaCha20-Poly1305 with PBKDF2-HMAC-SHA256 keys); the crypto code is our own implementation and has not had an external audit.");
    println!("  - User programs run in ring 3 with their own page tables, pid and file handles; every syscall pointer, length and path is checked.");
    println!("  - ELF64 programs never get a page that is both writable and executable; the stack and data pages are no-execute.");
    println!("  - Nothing is started automatically: 'put' only stores bytes in memory and 'run' only runs what you type; 'sync' is still the only way to write the disk.");
    println!("  - 'ps' and 'kill' show and stop user programs; a fault kills only the program that caused it.");
    println!("  - The desktop, Terminal, Files and Edit apps run locally on the framebuffer and send nothing out.");
    println!("  - 'net off' stops all traffic and clears the ARP cache and pending requests.");
    println!("  - See docs/ROUND11.md and docs/ROADMAP.md for the network rules and later privacy tools.");
}

fn print_version() {
    println!("Aegis 0.15 - Fifteenth Light");
    println!("Kernel: Rust nightly, no_std, target x86_64-unknown-none");
    println!("Boot: bootloader 0.11.17 (BIOS and UEFI disk images)");
    println!("Display: linear framebuffer text console with scrolling; desktop via 'gui'");
    println!("Desktop: 32-bit graphics layer, back buffer, arrow cursor, focus model, top-bar app buttons");
    println!("Apps: Terminal (shell commands, scrollback), Files (read-only AegisFS browser and viewer) and Edit (text editor)");
    println!("Timer: PIT channel 0 at {} Hz; keyboard: PS/2 IRQ1", interrupts::TIMER_HZ);
    println!("Memory: own page tables, 4 KiB frames, 8 MiB kernel heap");
    println!("Tasks: 3 kernel tasks plus up to 5 user programs, round-robin preemptive scheduler");
    println!("Filesystem: in-memory tree with a persistent encrypted AegisFS v2 image on the data disk");
    println!("Crypto: ChaCha20-Poly1305, SHA-256, HMAC-SHA256, PBKDF2-HMAC-SHA256 (own implementation, not externally audited)");
    println!("Storage: ATA PIO (LBA28) data disk on the secondary IDE master; sync, passwd, crypt and format commands");
    println!("Network: Intel e1000 (82540EM) polling driver; Ethernet, ARP, IPv4, ICMP, UDP, DNS and minimal TCP; off by default");
    println!("Net commands: net [status|on|off|config], ping, dns, arp, udp, http (static IP 10.0.2.15/24, gateway 10.0.2.2, DNS 10.0.2.3)");
    println!("Privacy: networking off at boot, random local MAC, no DHCP/DNS by default, no packet logs; see 'privacy'");
    println!("User mode: ring 3 ELF64 programs from AegisFS with own page tables, NX data/stack, argv stack, int 0x80 syscalls 1-8 and per-program file handles");
    println!("Programs: run /path [args...] [&], put /path, ps, kill <pid>; pids start at 100, max 5 at once, ELF file limit 65536 bytes");
    println!("Drivers: serial, timer, keyboard, PCI scan, ATA PIO disk, PS/2 mouse (IRQ12) and e1000 NIC");
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    // No locks here: a panic can happen while any lock is held.
    interrupts::disable();
    serial::raw_fmt(format_args!("\nKERNEL PANIC: {}\n", info));
    console::show_panic_banner();
    interrupts::halt_forever();
}

#[alloc_error_handler]
fn alloc_error(layout: core::alloc::Layout) -> ! {
    interrupts::disable();
    serial::raw_fmt(format_args!(
        "\nKERNEL PANIC: allocation failed (size {}, align {})\n",
        layout.size(),
        layout.align()
    ));
    console::show_panic_banner();
    interrupts::halt_forever();
}
