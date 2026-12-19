# Rigel 0.17 root console prompt (serial tty rescue shell).
if [ -n "${PS1:-}" ]; then
    PS1='[root@rigel \W]# '
fi
