# Rigel 0.20 live user bash settings.
case $- in
    *i*) ;;
    *) return ;;
esac

export PATH="$HOME/.local/bin:/usr/local/bin:/usr/bin:/bin:/usr/local/sbin:/usr/sbin:/sbin"
export EDITOR=nano
export PAGER=less
# The desktop colour parser recognizes prompt lines that start with "rigel:".
PS1='rigel:\w\$ '
