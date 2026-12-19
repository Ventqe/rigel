Rigel 0.18 - "Ready to Code"
a private OS for people who code.

This is a live Arch Linux system with the Rigel desktop.
- pacman is installed; core and extra are enabled (network needed to download).
- Day-one tools: bash, git, curl, nano, less, nodejs, npm, python, openssh, sudo.
- The Rigel Setup wizard opens on first boot to install coding profiles and agents.
- Reopen it any time with: rigel-setup
- Network is OFF at boot. Use the NET OFF badge or /usr/sbin/rigel-net on|off|status.
- Rigel Browser: run rigel-browser (WebKitGTK engine; needs an X11/Wayland display).
  Firefox is installed as the fallback browser for sites that fail in Rigel Browser.
- Your live user is rigel and can use sudo. The root shell is on the serial tty.
- Changes live in RAM and disappear at shutdown. There is no disk installer yet.
