# Jetty shell integration for zsh: the start-up hook.
#
# Jetty starts zsh with ZDOTDIR pointing at this directory, so zsh reads this
# file instead of your .zshenv. It puts ZDOTDIR back as it was (unset if it
# was unset), reads your .zshenv from there, and loads jetty-integration.zsh
# in interactive shells. zsh then reads your other start-up files as usual.
# To load the integration yourself instead, see jetty-integration.zsh.

builtin typeset -g __jetty_zsh_dir=${ZDOTDIR-}
if (( ${+JETTY_ZSH_ZDOTDIR} )); then
    ZDOTDIR=$JETTY_ZSH_ZDOTDIR
    builtin unset JETTY_ZSH_ZDOTDIR
else
    builtin unset ZDOTDIR
fi

if [[ -f "${ZDOTDIR-$HOME}/.zshenv" ]]; then
    builtin source "${ZDOTDIR-$HOME}/.zshenv"
fi

if [[ -o interactive && -n "${__jetty_zsh_dir}" ]]; then
    builtin source "$__jetty_zsh_dir/jetty-integration.zsh"
fi
builtin unset __jetty_zsh_dir
