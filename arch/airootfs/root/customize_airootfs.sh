#!/usr/bin/env bash
# Runs inside the new live rootfs during the Arch ISO build.
# Creates the live user rigel. File ownership of /home/rigel is applied at
# boot by systemd-tmpfiles (etc/tmpfiles.d/rigel.conf), because the cloud
# build runs in a user namespace and cannot chown to uid 1000.
set -euo pipefail

for grp in wheel input video audio render tty; do
    groupadd -f "$grp"
done

if ! id rigel >/dev/null 2>&1; then
    useradd -M -u 1000 -d /home/rigel -s /bin/bash \
        -G wheel,input,video,audio,render,tty rigel
fi

# Keep the live account passwordless for autologin and NOPASSWD sudo.
passwd -d rigel >/dev/null 2>&1 || true
usermod -aG wheel,input,video,audio,render,tty rigel

# Overwrite package-owned files with the Rigel versions now that the packages
# are installed (putting them in airootfs would conflict with pacstrap).
rm -f /etc/os-release /etc/issue /etc/hosts
install -m 644 /usr/share/rigel/os-release /etc/os-release
install -m 644 /usr/share/rigel/issue /etc/issue
install -m 644 /usr/share/rigel/hosts /etc/hosts
install -m 644 /usr/share/rigel/pacman.conf /etc/pacman.conf
install -m 644 /usr/share/rigel/mirrorlist /etc/pacman.d/mirrorlist
# Monochrome window icon for labwc title bars (overwrites the packaged
# colourful labwc.svg; the icon theme cache is refreshed below).
if [ -f /usr/share/rigel/rigel-mono.svg ]; then
    install -m 644 /usr/share/rigel/rigel-mono.svg /usr/share/icons/hicolor/scalable/apps/labwc.svg
    gtk-update-icon-cache -f -t /usr/share/icons/hicolor >/dev/null 2>&1 || true
fi
printf 'uninitialized\n' > /etc/machine-id
chmod 444 /etc/machine-id

chmod 755 /usr/bin/rigel-net /usr/bin/rigel-wifi /usr/bin/rigel-hw /usr/bin/rigel-desktop /usr/bin/rigel-shell /usr/bin/rigel-session /usr/bin/rigel-lock /usr/bin/rigel-notify /usr/bin/rigel-volume /usr/bin/rigel-brightness /usr/bin/rigel-input-apply /usr/bin/rigel-browser /usr/bin/rigel-setup /usr/bin/rigel-setup-apply /usr/bin/rigel-install /usr/bin/rigel-install-apply /usr/bin/rigel-store /home/rigel/hello.sh /etc/rigel/labwc/autostart /usr/lib/systemd/system-sleep/rigel-lock 2>/dev/null || true
# Saved Wi-Fi credentials live here (iwd writes them mode 0600); iwd is NOT
# enabled at boot and the network stays OFF until the Wi-Fi picker starts it.
mkdir -p /var/lib/iwd
chmod 700 /var/lib/iwd
chmod 440 /etc/sudoers.d/10-rigel-live
chmod 600 /etc/shadow /etc/gshadow
chmod 644 /etc/passwd /etc/group
chmod 644 /etc/iwd/main.conf /etc/udev/rules.d/70-rigel-wakeup.rules 2>/dev/null || true
chmod 440 /etc/sudoers.d/10-rigel-helpers 2>/dev/null || true
chmod 755 /root 2>/dev/null || true

# Make sure the live desktop and serial rescue gettys are enabled.
systemctl enable getty@tty1.service serial-getty@ttyS0.service >/dev/null 2>&1 || true

# Populate the pacman keyring now (the live ISO has no network at boot;
# this lets pacman -Sy / -S work later once the user runs `rigel-net on`).
if [ ! -s /etc/pacman.d/gnupg/trustdb.gpg ]; then
    pacman-key --init
    pacman-key --populate archlinux
fi
