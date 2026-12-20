#!/usr/bin/env bash
# archiso profile for Rigel 0.23 "Real Display Session".
# Standard archiso boot modes: BIOS syslinux + UEFI systemd-boot.
# shellcheck disable=SC2034

iso_name="rigel-arch"
iso_label="RIGEL_023"
iso_publisher="Rigel <https://github.com/Ventqe/rigel>"
iso_application="Rigel 0.23 Real Display Session Live"
iso_version="0.23"
install_dir="rigel"
buildmodes=('iso')
bootmodes=('bios.syslinux'
           'uefi.systemd-boot')
pacman_conf="pacman.conf"
airootfs_image_type="squashfs"
airootfs_image_tool_options=('-comp' 'xz' '-Xbcj' 'x86' '-b' '1M' '-Xdict-size' '1M')
file_permissions=(
  ["/etc/shadow"]="0:0:600"
  ["/etc/gshadow"]="0:0:600"
  ["/root"]="0:0:750"
)
kernel_params_x86_64="console=tty0 console=ttyS0,115200 cow_spacesize=3G"
