use std::path::PathBuf;

fn main() {
    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR is set by Cargo"));
    let kernel = PathBuf::from(
        std::env::var_os("CARGO_BIN_FILE_KERNEL_kernel")
            .expect("the kernel binary artifact must be built by Cargo"),
    );

    // BIOS disk image: boots through the legacy BIOS entry of `bootloader`.
    let bios_path = out_dir.join("aegis-bios.img");
    bootloader::BiosBoot::new(&kernel)
        .create_disk_image(&bios_path)
        .expect("failed to create the BIOS disk image");

    // UEFI disk image: the same kernel ELF, booted by the UEFI entry.
    let uefi_path = out_dir.join("aegis-uefi.img");
    bootloader::UefiBoot::new(&kernel)
        .create_disk_image(&uefi_path)
        .expect("failed to create the UEFI disk image");

    println!("cargo:rustc-env=AEGIS_BIOS_PATH={}", bios_path.display());
    println!("cargo:rustc-env=AEGIS_UEFI_PATH={}", uefi_path.display());
}
