# Jetty shell integration for bash (4.4 or newer).
#
# Jetty loads this file automatically (bash --rcfile). To load it yourself
# instead, add this line to ~/.bashrc:
#
#   [ -n "${JETTY_SHELL_INTEGRATION_DIR-}" ] && source "$JETTY_SHELL_INTEGRATION_DIR/bash/jetty.bash"
#
# It reports each prompt, command line, command start and exit status to Jetty
# (OSC 133/633 marks carrying the terminal's nonce) and the current folder
# (OSC 7). It prints nothing else and leaves your prompt and $? alone.

# Take the nonce out of the environment before anything else runs, so
# nothing the startup files start (exec tmux, keychain) inherits it.
if [[ -n "${JETTY_SHELL_INTEGRATION_NONCE-}" ]]; then
    __jetty_nonce=$JETTY_SHELL_INTEGRATION_NONCE
    builtin export -n __jetty_nonce # even under `set -a`
    builtin unset JETTY_SHELL_INTEGRATION_NONCE
fi

# Injected through --rcfile: read the startup files bash would have read
# (bash already ran its system bashrc, if it has one). Kept at top level so
# `declare` in those files stays global.
if [[ -n "${JETTY_BASH_INJECT-}" ]]; then
    builtin unset JETTY_BASH_INJECT
    # A copy of this file sourced from those files waits for this one.
    __jetty_injecting=1
    if [[ -n "${JETTY_BASH_LOGIN-}" ]]; then
        builtin unset JETTY_BASH_LOGIN
        [[ -r /etc/profile ]] && builtin source /etc/profile
        if [[ -r ~/.bash_profile ]]; then
            builtin source ~/.bash_profile
        elif [[ -r ~/.bash_login ]]; then
            builtin source ~/.bash_login
        elif [[ -r ~/.profile ]]; then
            builtin source ~/.profile
        fi
    else
        [[ -r ~/.bashrc ]] && builtin source ~/.bashrc
    fi
    builtin unset __jetty_injecting
elif [[ -n "${__jetty_injecting-}" ]]; then
    builtin return 0
fi

[[ $- == *i* && -n "${__jetty_nonce-}" ]] || builtin return 0
# Loaded already.
[[ -n "${__jetty_loaded-}" ]] && builtin return 0
((BASH_VERSINFO[0] > 4 || (BASH_VERSINFO[0] == 4 && BASH_VERSINFO[1] >= 4))) || builtin return 0

__jetty_loaded=1
__jetty_running=0 # 1 between a command's C mark and its D mark
__jetty_armed=    # set once the prompt is drawn; the next command is the user's
__jetty_histno=   # the newest history number once PROMPT_COMMAND has run
__jetty_line=

# Sets __jetty_line to the newest history entry and __jetty_histno to its
# number (both empty when history is empty or off).
__jetty_last_history() {
    __jetty_line=$(HISTTIMEFORMAT='' builtin history 1)
    if [[ $__jetty_line =~ ^\ *([0-9]+)[\ *]\ (.*)$ ]]; then
        __jetty_histno=${BASH_REMATCH[1]}
        __jetty_line=${BASH_REMATCH[2]}
    else
        __jetty_histno=
        __jetty_line=
    fi
}

# OSC 7 with $PWD percent-encoded, byte by byte.
__jetty_osc7() {
    builtin local LC_ALL=C p="$PWD" out='' c i
    if [[ $p == *[!A-Za-z0-9/._~-]* ]]; then
        for ((i = 0; i < ${#p}; i++)); do
            c=${p:i:1}
            case $c in
            [A-Za-z0-9/._~-]) out+=$c ;;
            *) builtin printf -v c '%%%02X' "'$c" && out+=$c ;;
            esac
        done
    else
        out=$p
    fi
    builtin printf '\e]7;file://%s%s\e\\' "${HOSTNAME-}" "$out"
}

# Runs before each prompt; $? is the last command's status, and is returned
# so hooks after this one see it too (callers guard it from `set -e`).
__jetty_precmd() {
    builtin local s="$?"
    if [[ $__jetty_running == 1 ]]; then
        builtin printf '\e]133;D;%s;jetty=%s\e\\' "$s" "$__jetty_nonce"
        __jetty_running=0
    fi
    __jetty_osc7
    builtin printf '\e]133;A;jetty=%s\e\\' "$__jetty_nonce"
    builtin return "$s"
}

# Whether the line just read, which left the history number unchanged, is
# the newest history entry again: ignoredups skipped it, or erasedups
# dropped its older copy. $BASH_COMMAND (the line's first simple command)
# must be the whole entry or end where a separator follows. Never when
# anything else may have kept the line out, since a kept-out line leaves
# the number unchanged too and nothing a DEBUG trap can read tells it from
# a repeat: ignorespace or ignoreboth, HISTIGNORE, or history off.
__jetty_repeated() {
    builtin local sep=$'^[[:blank:]]*($|[;&|\n])'
    builtin local hc=":${HISTCONTROL-}:"
    [[ -o history && -z ${HISTIGNORE-} ]] &&
        [[ $hc == *:ignoredups:* || $hc == *:ignoreboth:* || $hc == *:erasedups:* ]] &&
        [[ $hc != *:ignorespace:* && $hc != *:ignoreboth:* ]] &&
        [[ -n $BASH_COMMAND && $__jetty_line == "$BASH_COMMAND"* ]] &&
        [[ ${__jetty_line:${#BASH_COMMAND}} =~ $sep ]]
}

# Runs once a command line is read, before it runs. The command text comes
# from history, only if the line was added to it (HISTCONTROL may skip it)
# or repeats the newest entry.
__jetty_preexec() {
    builtin local LC_ALL=C prev="$__jetty_histno" line hex
    __jetty_last_history
    if [[ -n $__jetty_histno ]] && { [[ $__jetty_histno != "$prev" ]] || __jetty_repeated; }; then
        line=${__jetty_line//\\/\\\\}
        line=${line//;/\\x3b}
        while [[ $line =~ [[:cntrl:]] ]]; do
            builtin printf -v hex '\\x%02x' "'${BASH_REMATCH[0]}"
            line=${line//"${BASH_REMATCH[0]}"/$hex}
        done
        builtin printf '\e]633;E;%s;%s\e\\' "$line" "$__jetty_nonce"
    fi
    builtin printf '\e]133;C;jetty=%s\e\\' "$__jetty_nonce"
    __jetty_running=1
}

if [[ -n "${bash_preexec_imported-}${__bp_imported-}" ]]; then
    # bash-preexec owns the DEBUG trap and PROMPT_COMMAND: use its hooks. It
    # sets $? for each precmd function itself, so these return 0 (`set -e`).
    __jetty_bp_precmd() { __jetty_precmd || builtin :; }
    precmd_functions=(__jetty_bp_precmd "${precmd_functions[@]}" __jetty_last_history)
    preexec_functions+=(__jetty_preexec)
else
    # The last thing PROMPT_COMMAND runs, so nothing may follow it there.
    # The history baseline is taken here, after the user's PROMPT_COMMAND
    # (`history -n` may read other sessions' lines), and from now on the
    # first command the DEBUG trap sees is the user's. Returns $? untouched,
    # except under `set -e`, where a failure would end the shell (bash
    # restores $? for the prompt after PROMPT_COMMAND either way).
    __jetty_arm() {
        builtin local s="$?"
        __jetty_last_history
        __jetty_armed=1
        [[ $- == *e* ]] && builtin return 0
        builtin return "$s"
    }

    # The DEBUG trap; $1 is the caller's $_, so `$_` survives the call.
    # Returns $? untouched for a trap chained after it. Commands run by a
    # `bind -x` key binding (READLINE_POINT is set only then) and by
    # completion are not the user's command line.
    __jetty_debug() {
        builtin local s="$?"
        # `extdebug` and `set -T` make functions inherit the trap, so it also
        # fires inside this script's own prompt functions: not the user's.
        [[ ${FUNCNAME[1]-} == __jetty_* ]] && builtin return "$s"
        if [[ -n $__jetty_armed && -z "${COMP_LINE-}" && -z "${READLINE_POINT+x}" ]]; then
            __jetty_armed=
            # An empty line: PROMPT_COMMAND runs again, no command ran.
            [[ $BASH_COMMAND == __jetty_precmd* ]] || __jetty_preexec
        fi
        builtin return "$s"
    }

    # Elsewhere a non-zero status is passed on only as the left side of
    # `&&`, where it cannot trip the user's `set -e`.
    __jetty_trap=$(builtin trap -p DEBUG)
    __jetty_trap=${__jetty_trap#"trap -- '"}
    __jetty_trap=${__jetty_trap%"' DEBUG"}
    __jetty_trap=${__jetty_trap//"'\\''"/"'"}
    if [[ -n $__jetty_trap ]]; then
        builtin trap -- "__jetty_debug \"\$_\" && builtin : \"\$_\"; $__jetty_trap" DEBUG
    else
        # The trap must succeed: extdebug skips a command whose DEBUG trap
        # fails. `:` keeps $_.
        builtin trap -- '__jetty_debug "$_" || builtin : "$_"' DEBUG
    fi
    builtin unset __jetty_trap

    if [[ "$(builtin declare -p PROMPT_COMMAND 2>/dev/null)" == "declare -a"* ]]; then
        PROMPT_COMMAND=('__jetty_precmd && builtin :' "${PROMPT_COMMAND[@]}" __jetty_arm)
    else
        PROMPT_COMMAND=$'__jetty_precmd && builtin :\n'"${PROMPT_COMMAND-}"$'\n__jetty_arm'
    fi
fi
