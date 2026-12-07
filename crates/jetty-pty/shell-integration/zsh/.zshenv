# Jetty shell integration for zsh: the start-up hook.
#
# Jetty starts zsh with ZDOTDIR pointing at this directory, so zsh reads this
# file instead of your .zshenv. It puts ZDOTDIR back as it was (unset if it
# was unset), reads your .zshenv from there, and loads jetty-integration.zsh
# in interactive shells. zsh then reads your other start-up files as usual.
# To load the integration yourself instead, see jetty-integration.zsh.

# Take the nonce out of the environment before your .zshenv runs, so nothing
# the start-up files start inherits it; jetty-integration.zsh picks it up
# from here. Each variable is unexported after it is set: under allexport
# (in /etc/zsh/zshenv, say) an assignment exports, even `typeset +x v=…`.
if (( ${+JETTY_SHELL_INTEGRATION_NONCE} )); then
    builtin typeset -g __jetty_zsh_nonce=$JETTY_SHELL_INTEGRATION_NONCE
    builtin typeset -g +x __jetty_zsh_nonce
    builtin unset JETTY_SHELL_INTEGRATION_NONCE
fi

builtin typeset -g __jetty_zsh_dir=${ZDOTDIR-}
builtin typeset -g +x __jetty_zsh_dir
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
builtin unset __jetty_zsh_dir __jetty_zsh_nonce
