# Rigel live user login profile.
#
# On the physical/console tty1, start the Rigel desktop session automatically.
# The guard stops the terminal shell inside the desktop (or any nested shell)
# from starting a second desktop. Other ttys and ptys get a normal bash shell.
if [ -z "${RIGEL_DESKTOP_STARTED:-}" ] && [ "$(tty 2>/dev/null)" = "/dev/tty1" ]; then
    export RIGEL_DESKTOP_STARTED=1
    if [ -x /usr/bin/rigel-session ]; then
        # Keep a plain, secret-free session log for support and tests.
        exec >>/tmp/rigel-desktop.log 2>&1
        exec /usr/bin/rigel-session
    elif [ -x /usr/bin/rigel-desktop ]; then
        exec >>/tmp/rigel-desktop.log 2>&1
        exec /usr/bin/rigel-desktop
    fi
fi

if [ -f "$HOME/.bashrc" ]; then
    . "$HOME/.bashrc"
fi
