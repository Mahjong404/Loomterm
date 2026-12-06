# Loomterm: start this distribution's login shell with Loomterm's integration, which WSLENV hands over as LOOMTERM_WSL.
case ${SHELL##*/} in
  zsh)
    [ -n "${ZDOTDIR+set}" ] && export LOOMTERM_ZSH_ZDOTDIR="$ZDOTDIR"
    export ZDOTDIR="$LOOMTERM_WSL/zsh"
    exec "$SHELL" -l
    ;;
  bash)
    export LOOMTERM_BASH_LOGIN=1
    exec "$SHELL" --rcfile "$LOOMTERM_WSL/bash/loomterm.bash"
    ;;
  fish)
    export LOOMTERM_FISH_XDG_DATA_DIRS="${XDG_DATA_DIRS-}"
    export XDG_DATA_DIRS="$LOOMTERM_WSL:${XDG_DATA_DIRS:-/usr/local/share:/usr/share}"
    exec "$SHELL" -l
    ;;
esac
printf 'Loomterm: no integration for %s; its folder goes unreported\n' "${SHELL:?Loomterm: WSL names no login shell}" >&2
exec "$SHELL" -l
