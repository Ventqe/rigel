Rigel 0.17 - "Arch Base"
a private OS for people who code.

This is a live Arch Linux system with the Rigel desktop.
- pacman is installed; core and extra are enabled (network needed to download).
- Day-one tools: bash, git, curl, nano, less, nodejs, npm, python, openssh, sudo.
- Network is OFF at boot. Use the NET OFF badge or /usr/sbin/rigel-net on|off|status.
- Your live user is rigel and can use sudo. The root shell is on the serial tty.
- Changes live in RAM and disappear at shutdown. There is no disk installer yet.
