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

[[ $- == *i* && -n "${JETTY_SHELL_INTEGRATION_NONCE-}" ]] || builtin return 0
# Loaded already.
[[ -n "${__jetty_nonce-}" ]] && builtin return 0

if ((BASH_VERSINFO[0] < 4 || (BASH_VERSINFO[0] == 4 && BASH_VERSINFO[1] < 4))); then
    builtin unset JETTY_SHELL_INTEGRATION_NONCE
    builtin return 0
fi

__jetty_nonce=$JETTY_SHELL_INTEGRATION_NONCE
builtin unset JETTY_SHELL_INTEGRATION_NONCE
__jetty_running=0 # 1 between a command's C mark and its D mark
__jetty_armed=    # set once the prompt is drawn; the next command is the user's
__jetty_histno=   # the newest history number when the prompt was drawn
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
# so hooks after this one see it too.
__jetty_precmd() {
    builtin local s="$?"
    if [[ $__jetty_running == 1 ]]; then
        builtin printf '\e]133;D;%s;jetty=%s\e\\' "$s" "$__jetty_nonce"
        __jetty_running=0
    fi
    __jetty_osc7
    builtin printf '\e]133;A;jetty=%s\e\\' "$__jetty_nonce"
    __jetty_last_history
    builtin return "$s"
}

# Runs once a command line is read, before it runs. The command text comes
# from history, only if the line was added to it (HISTCONTROL may skip it).
__jetty_preexec() {
    builtin local LC_ALL=C prev="$__jetty_histno" line hex
    __jetty_last_history
    if [[ -n $__jetty_histno && $__jetty_histno != "$prev" ]]; then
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
    # bash-preexec owns the DEBUG trap and PROMPT_COMMAND: use its hooks.
    precmd_functions=(__jetty_precmd "${precmd_functions[@]}")
    preexec_functions+=(__jetty_preexec)
else
    # The last thing PROMPT_COMMAND runs: from now on, the first command the
    # DEBUG trap sees is the user's. Returns $? untouched.
    __jetty_arm() {
        builtin local s="$?"
        __jetty_armed=1
        builtin return "$s"
    }

    # The DEBUG trap; $1 is the caller's $_, so `$_` survives the call.
    # Returns $? untouched for a trap chained after it.
    __jetty_debug() {
        builtin local s="$?"
        if [[ -n $__jetty_armed && -z "${COMP_LINE-}" ]]; then
            __jetty_armed=
            # An empty line: PROMPT_COMMAND runs again, no command ran.
            [[ $BASH_COMMAND == __jetty_precmd* ]] || __jetty_preexec
        fi
        builtin return "$s"
    }

    __jetty_trap=$(builtin trap -p DEBUG)
    __jetty_trap=${__jetty_trap#"trap -- '"}
    __jetty_trap=${__jetty_trap%"' DEBUG"}
    __jetty_trap=${__jetty_trap//"'\\''"/"'"}
    if [[ -n $__jetty_trap ]]; then
        builtin trap -- "__jetty_debug \"\$_\"; $__jetty_trap" DEBUG
    else
        # `:` keeps $_ and makes the trap succeed (extdebug skips a command
        # whose DEBUG trap fails).
        builtin trap -- '__jetty_debug "$_"; builtin : "$_"' DEBUG
    fi
    builtin unset __jetty_trap

    if [[ "$(builtin declare -p PROMPT_COMMAND 2>/dev/null)" == "declare -a"* ]]; then
        PROMPT_COMMAND=(__jetty_precmd "${PROMPT_COMMAND[@]}" __jetty_arm)
    else
        PROMPT_COMMAND=$'__jetty_precmd\n'"${PROMPT_COMMAND-}"$'\n__jetty_arm'
    fi
fi
