# Rigel 0.21 root console prompt (serial tty rescue shell).
if [ -n "${PS1:-}" ]; then
    PS1='[root@rigel \W]# '
fi
