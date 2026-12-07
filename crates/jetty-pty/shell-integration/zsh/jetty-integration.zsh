# Jetty shell integration for zsh.
#
# Jetty loads this file automatically (through ZDOTDIR). To load it yourself
# instead, add this line to ~/.zshrc:
#
#   [ -n "${JETTY_SHELL_INTEGRATION_DIR-}" ] && source "$JETTY_SHELL_INTEGRATION_DIR/zsh/jetty-integration.zsh"
#
# It reports each prompt, command line, command start and exit status to Jetty
# (OSC 133/633 marks carrying the terminal's nonce) and the current folder
# (OSC 7). It prints nothing else and leaves your prompt and $? alone.

# The nonce: from the environment, or taken out of it already by Jetty's
# .zshenv (before your start-up files ran).
[[ -o interactive && -n ${JETTY_SHELL_INTEGRATION_NONCE-${__jetty_zsh_nonce-}} ]] || builtin return 0
# Loaded already.
(( ${+__jetty_nonce} )) && builtin return 0

# Unexported after they are set: under allexport an assignment exports, even
# `typeset +x v=…`. The hooks assign under `emulate -L zsh` (allexport off).
builtin typeset -g __jetty_nonce=${JETTY_SHELL_INTEGRATION_NONCE-${__jetty_zsh_nonce-}}
builtin typeset -gi __jetty_running=0  # 1 between a command's C and D marks
builtin typeset -g +x __jetty_nonce __jetty_running
builtin unset JETTY_SHELL_INTEGRATION_NONCE __jetty_zsh_nonce

# OSC 7 with $PWD percent-encoded, byte by byte.
__jetty_osc7() {
    builtin emulate -L zsh -o no_multibyte
    builtin local p=$PWD out= c hex
    builtin integer i
    if [[ $p == *[^A-Za-z0-9/._~-]* ]]; then
        for (( i = 1; i <= $#p; i++ )); do
            c=$p[i]
            case $c in
            ([A-Za-z0-9/._~-]) out+=$c ;;
            (*) builtin printf -v hex '%%%02X' "'$c"; out+=$hex ;;
            esac
        done
    else
        out=$p
    fi
    builtin printf '\e]7;file://%s%s\e\\' "${HOST-}" "$out"
}

# precmd hook; $? is the last command's status, and is returned for the
# hooks after it.
__jetty_precmd() {
    builtin local s=$?
    builtin emulate -L zsh
    if (( __jetty_running )); then
        builtin printf '\e]133;D;%s;jetty=%s\e\\' "$s" "$__jetty_nonce"
        __jetty_running=0
    fi
    __jetty_osc7
    builtin printf '\e]133;A;jetty=%s\e\\' "$__jetty_nonce"
    builtin return $s
}

# preexec hook; $1 is the command line as typed. A line hist_ignore_space
# keeps out of history (a leading space) is not reported either.
__jetty_preexec() {
    builtin local line=$1 hex
    [[ -o hist_ignore_space && $line == ' '* ]] && line=
    builtin emulate -L zsh -o no_multibyte -o extended_glob
    if [[ -n $line ]]; then
        line=${line//\\/\\\\}
        line=${line//;/\\x3b}
        while [[ $line == (#b)*([$'\x01'-$'\x1f'$'\x7f'])* ]]; do
            builtin printf -v hex '\\x%02x' "'$match[1]"
            line=${line//$match[1]/$hex}
        done
        builtin printf '\e]633;E;%s;%s\e\\' "$line" "$__jetty_nonce"
    fi
    builtin printf '\e]133;C;jetty=%s\e\\' "$__jetty_nonce"
    __jetty_running=1
}

# Register the real hooks at the first prompt, after .zshrc has run, so the
# hooks a framework or prompt theme adds there run before these. zsh runs the
# hooks it had when the prompt began, so this one marks the first prompt
# itself (no command has run, so the status does not matter).
__jetty_install() {
    builtin emulate -L zsh
    add-zsh-hook -d precmd __jetty_install
    builtin unfunction __jetty_install
    add-zsh-hook precmd __jetty_precmd
    add-zsh-hook preexec __jetty_preexec
    __jetty_precmd
}

builtin autoload -Uz add-zsh-hook
add-zsh-hook precmd __jetty_install
