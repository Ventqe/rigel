# Rigel 0.24 root console prompt (serial tty rescue shell).
if [ -n "${PS1:-}" ]; then
    PS1='[root@rigel \W]# '
fi
