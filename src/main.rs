//! Host-side runner for Aegis. It does not run inside the OS.
//!
//! `cargo build --release` runs `build.rs`, which creates the BIOS and UEFI
//! disk images and stores their paths in this program at compile time.

use std::env;
use std::fs::OpenOptions;
use std::path::{Path, PathBuf};
use std::process::{Command, exit};

const BIOS_IMAGE: &str = env!("AEGIS_BIOS_PATH");
const UEFI_IMAGE: &str = env!("AEGIS_UEFI_PATH");
const QEMU_NAME: &str = "qemu-system-x86_64";
const DATA_DISK_SIZE: u64 = 2 * 1024 * 1024;

fn main() {
    let args: Vec<String> = env::args().collect();
    let program = args.first().map(String::as_str).unwrap_or("aegis");
    let extra = if args.len() > 2 { &args[2..] } else { &[][..] };

    match args.get(1).map(String::as_str) {
        None | Some("bios") => run_bios(extra),
        Some("uefi") => run_uefi(extra),
        Some("path") => print_path(args.get(2).map(String::as_str)),
        Some("-h") | Some("--help") => usage(program),
        Some(other) => {
            eprintln!("aegis: unknown mode '{other}'");
            usage(program);
            exit(2);
        }
    }
}

fn usage(program: &str) {
    println!("Aegis OS runner");
    println!();
    println!("Usage:");
    println!("  {program} [bios] [QEMU args...]   Boot the BIOS disk image (default)");
    println!("  {program} uefi [QEMU args...]    Boot the UEFI disk image with OVMF");
    println!("  {program} path [bios|uefi|data]  Print a disk image or data disk path");
    println!("  {program} --help                 Show this help");
    println!();
    println!("QEMU gets an Intel e1000 NIC on user-mode networking. Aegis networking is");
    println!("OFF at boot; run `net on` inside Aegis to enable it.");
    println!("The boot disk is the IDE primary master. The AegisFS data disk is a");
    println!("separate 2 MiB image on the IDE secondary master. Its default path is");
    println!("build/aegis-data.img. Delete that file to reset the saved filesystem.");
    println!();
    println!("Environment:");
    println!("  QEMU=/path/to/qemu-system-x86_64   Use a specific QEMU binary");
    println!("  AEGIS_DATA_DISK=/path/to/data.img  Use a custom AegisFS data disk");
    println!();
    println!("User programs: run `make user` to build ELF programs into build/user/.");
    println!("This runner attaches them read-only through QEMU fw_cfg, so at the");
    println!("Aegis shell `mkdir /bin`, `put /bin/hello`, then `run /bin/hello` uploads");
    println!("and runs the program. Uploaded files stay in memory until `sync`.");
    println!("  AEGIS_KVM=1                        Add -enable-kvm (Linux with KVM)");
    println!("  AEGIS_OVMF_CODE, AEGIS_OVMF_VARS   OVMF firmware files for UEFI mode");
    println!();
    println!("If there is no graphical display, use scripts/qemu_test.sh instead.");
}

fn data_disk_path() -> PathBuf {
    if let Some(custom) = env::var_os("AEGIS_DATA_DISK") {
        if !custom.is_empty() {
            return PathBuf::from(custom);
        }
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("build")
        .join("aegis-data.img")
}

/// Creates the data disk if it is missing or empty. An existing non-empty
/// image is never truncated, so saved files survive runs and rebuilds.
fn ensure_data_disk(path: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("could not create {}: {error}", parent.display()))?;
        }
    }
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .open(path)
        .map_err(|error| format!("could not open {}: {error}", path.display()))?;
    if file
        .metadata()
        .map_err(|error| format!("could not inspect {}: {error}", path.display()))?
        .len()
        == 0
    {
        file.set_len(DATA_DISK_SIZE)
            .map_err(|error| format!("could not size {}: {error}", path.display()))?;
    }
    Ok(())
}

fn prepare_data_disk() -> PathBuf {
    let path = data_disk_path();
    if let Err(error) = ensure_data_disk(&path) {
        eprintln!("aegis: {error}");
        exit(1);
    }
    path
}

fn print_path(image: Option<&str>) -> ! {
    match image {
        None | Some("bios") => println!("{BIOS_IMAGE}"),
        Some("uefi") => println!("{UEFI_IMAGE}"),
        Some("data") => {
            let path = prepare_data_disk();
            println!("{}", path.display());
        }
        Some(other) => {
            eprintln!("aegis: unknown image '{other}' (expected bios, uefi or data)");
            exit(2);
        }
    }
    exit(0);
}

fn find_in_path(name: &str) -> Option<PathBuf> {
    let path = env::var_os("PATH")?;
    env::split_paths(&path)
        .map(|directory| directory.join(name))
        .find(|candidate| candidate.is_file())
}

fn find_qemu() -> String {
    if let Some(qemu) = env::var_os("QEMU") {
        if !qemu.is_empty() {
            return PathBuf::from(qemu).to_string_lossy().into_owned();
        }
    }
    if let Some(found) = find_in_path(QEMU_NAME) {
        return found.to_string_lossy().into_owned();
    }
    // Convenience for local, no-root installs that did not edit PATH.
    if let Some(home) = env::var_os("HOME") {
        let local = PathBuf::from(home).join(".local/bin").join(QEMU_NAME);
        if local.is_file() {
            return local.to_string_lossy().into_owned();
        }
    }
    QEMU_NAME.to_string()
}

/// Finds QEMU's firmware/data directory (`bios.bin`, VGA ROMs, OVMF).
fn qemu_share_dir(qemu: &str) -> Option<PathBuf> {
    let binary = if qemu.contains(std::path::MAIN_SEPARATOR) {
        PathBuf::from(qemu)
    } else {
        find_in_path(qemu)?
    };
    // A QEMU installed through a symlink (for example in ~/.local/bin) keeps
    // its share/qemu folder next to the real binary, so follow the link.
    let binary = std::fs::canonicalize(&binary).unwrap_or(binary);
    let bin_dir = binary.parent()?;
    let mut candidates = Vec::new();
    if let Some(prefix) = bin_dir.parent() {
        candidates.push(prefix.join("share").join("qemu"));
    }
    candidates.push(bin_dir.join("share").join("qemu"));
    candidates.push(PathBuf::from("/usr/share/qemu"));
    candidates.push(PathBuf::from("/usr/local/share/qemu"));
    candidates.into_iter().find(|path| path.is_dir())
}

fn find_file(directory: &PathBuf, names: &[&str]) -> Option<PathBuf> {
    names
        .iter()
        .map(|name| directory.join(name))
        .find(|path| path.is_file())
}

fn find_ovmf_pair(directories: &[PathBuf]) -> Option<(PathBuf, PathBuf)> {
    for directory in directories {
        let code = find_file(
            directory,
            &["edk2-x86_64-code.fd", "OVMF_CODE_4M.fd", "OVMF_CODE.fd"],
        );
        let vars = find_file(
            directory,
            &[
                "edk2-i386-vars.fd",
                "edk2-x86_64-vars.fd",
                "OVMF_VARS_4M.fd",
                "OVMF_VARS.fd",
            ],
        );
        if let (Some(code), Some(vars)) = (code, vars) {
            return Some((code, vars));
        }
    }
    None
}

/// Finds OVMF code and variable-store files for UEFI boot.
///
/// Environment overrides win. Otherwise each candidate folder is checked for a
/// complete pair, so the code and vars files always come from the same set.
fn ovmf_files(qemu: &str) -> Option<(PathBuf, PathBuf)> {
    let code_override = env::var_os("AEGIS_OVMF_CODE").map(PathBuf::from);
    let vars_override = env::var_os("AEGIS_OVMF_VARS").map(PathBuf::from);
    if let (Some(code), Some(vars)) = (code_override.clone(), vars_override.clone()) {
        return Some((code, vars));
    }

    let mut directories = Vec::new();
    if let Some(share) = qemu_share_dir(qemu) {
        directories.push(share);
    }
    for directory in [
        "/usr/share/OVMF",
        "/usr/share/edk2/x64",
        "/usr/share/edk2-ovmf/x64",
        "/usr/share/ovmf/x64",
        "/usr/share/qemu",
    ] {
        let path = PathBuf::from(directory);
        if !directories.contains(&path) {
            directories.push(path);
        }
    }

    let pair = find_ovmf_pair(&directories);
    let code = code_override.or_else(|| pair.as_ref().map(|(code, _)| code.clone()))?;
    let vars = vars_override.or_else(|| pair.as_ref().map(|(_, vars)| vars.clone()))?;
    Some((code, vars))
}

/// Attaches the built user program ELFs in `build/user/` as QEMU fw_cfg files
/// named `opt/aegis/prog/<stem>`. The kernel only reads them when the person
/// runs `put <path>` in the shell; nothing is loaded or run automatically.
fn add_program_fw_cfg(command: &mut Command) {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("build")
        .join("user");
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return;
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("elf"))
        .collect();
    files.sort();
    for file in files {
        let Some(stem) = file.file_stem().and_then(|stem| stem.to_str()) else {
            continue;
        };
        let Ok(absolute) = file.canonicalize() else {
            continue;
        };
        command
            .arg("-fw_cfg")
            .arg(format!(
                "name=opt/aegis/prog/{stem},file={}",
                absolute.display()
            ));
    }
}

fn common_args(command: &mut Command, qemu: &str) {
    add_program_fw_cfg(command);
    command
        .arg("-m")
        .arg("256M")
        .arg("-smp")
        .arg("1")
        // QEMU user-mode networking with the Intel e1000 NIC that the Aegis
        // driver supports. Aegis keeps networking OFF at every boot and sends
        // nothing until the user runs `net on`, so the NIC alone is harmless.
        .arg("-nic")
        .arg("user,model=e1000")
        .arg("-no-reboot")
        .arg("-serial")
        .arg("stdio")
        .arg("-monitor")
        .arg("none");
    if let Some(share) = qemu_share_dir(qemu) {
        command.arg("-L").arg(share);
    }
    if env::var("AEGIS_KVM").ok().as_deref() == Some("1") {
        command.arg("-enable-kvm");
    }
}

fn finish(mut command: Command) -> ! {
    match command.status() {
        Ok(status) if status.success() => exit(0),
        Ok(status) => {
            eprintln!("aegis: QEMU exited with status {status}");
            exit(status.code().unwrap_or(1));
        }
        Err(error) => {
            eprintln!("aegis: could not start QEMU: {error}");
            eprintln!("Install QEMU or set QEMU=/path/to/qemu-system-x86_64.");
            eprintln!("For this VM's local install, use scripts/qemu_test.sh.");
            exit(127);
        }
    }
}

fn run_bios(extra: &[String]) -> ! {
    let qemu = find_qemu();
    let data_disk = prepare_data_disk();
    println!(
        "==> Data disk: {} (persists AegisFS files)",
        data_disk.display()
    );
    let mut command = Command::new(&qemu);
    common_args(&mut command, &qemu);
    command
        .arg("-drive")
        .arg(format!("if=ide,index=0,format=raw,file={BIOS_IMAGE}"))
        .arg("-drive")
        .arg(format!(
            "if=ide,index=2,format=raw,file={}",
            data_disk.display()
        ));
    command.args(extra);
    finish(command)
}

fn run_uefi(extra: &[String]) -> ! {
    let qemu = find_qemu();
    let Some((code, vars)) = ovmf_files(&qemu) else {
        eprintln!("aegis: OVMF firmware files were not found.");
        eprintln!("Set AEGIS_OVMF_CODE and AEGIS_OVMF_VARS to the code and vars files.");
        eprintln!("Typical Ubuntu paths: /usr/share/OVMF/OVMF_CODE_4M.fd and OVMF_VARS_4M.fd.");
        exit(1);
    };

    // QEMU needs a writable NVRAM file for UEFI variables. Work on a copy so
    // the firmware files stay untouched.
    let temp_vars = env::temp_dir().join(format!("aegis-ovmf-vars-{}.fd", std::process::id()));
    if let Err(error) = std::fs::copy(&vars, &temp_vars) {
        eprintln!("aegis: could not copy OVMF vars from {}: {error}", vars.display());
        exit(1);
    }

    let data_disk = prepare_data_disk();
    println!(
        "==> Data disk: {} (persists AegisFS files)",
        data_disk.display()
    );
    let mut command = Command::new(&qemu);
    common_args(&mut command, &qemu);
    command
        .arg("-drive")
        .arg(format!("if=ide,index=0,format=raw,file={UEFI_IMAGE}"))
        .arg("-drive")
        .arg(format!(
            "if=ide,index=2,format=raw,file={}",
            data_disk.display()
        ))
        .arg("-drive")
        .arg(format!(
            "if=pflash,format=raw,unit=0,file={},readonly=on",
            code.display()
        ))
        .arg("-drive")
        .arg(format!(
            "if=pflash,format=raw,unit=1,file={}",
            temp_vars.display()
        ));
    command.args(extra);

    let status = command.status();
    let _ = std::fs::remove_file(&temp_vars);
    match status {
        Ok(status) if status.success() => exit(0),
        Ok(status) => {
            eprintln!("aegis: QEMU exited with status {status}");
            exit(status.code().unwrap_or(1));
        }
        Err(error) => {
            eprintln!("aegis: could not start QEMU: {error}");
            exit(127);
        }
    }
}
