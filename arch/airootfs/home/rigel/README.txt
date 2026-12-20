Rigel 0.23 - "Real Display Session"
a private OS for people who code.

This is a live Arch Linux system with the Rigel desktop.
- pacman is installed; core and extra are enabled (network needed to download).
- Day-one tools: bash, git, curl, nano, less, vim, htop, fzf, tmux, nodejs, npm, python, openssh, sudo.
- The desktop Terminal is a VT/xterm-compatible emulator with 256-colour and truecolor, scrollback, copy/paste and mouse reporting.
- The Rigel Setup wizard opens on first boot to install coding profiles and agents.
- Reopen it any time with: rigel-setup
- Network is OFF at boot. Use the NET OFF badge or /usr/sbin/rigel-net on|off|status.
- Rigel Store: open the Store window with rigel-store (or Alt+5), or use the rigel-store CLI to search and install Arch packages.
- Rigel Browser: run rigel-browser (WebKitGTK engine; needs an X11/Wayland display).
  Firefox is installed as the fallback browser for sites that fail in Rigel Browser.
- Your live user is rigel and can use sudo. The root shell is on the serial tty.
- Run rigel-install in the Terminal (or use Install Rigel on the Setup Finish screen) to install Rigel to a chosen disk with an encrypted home and a normal login.
- On the live ISO, changes live in RAM and disappear at shutdown.
