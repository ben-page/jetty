# Jetty shell integration for fish (3.1 or newer).
#
# Jetty loads this file automatically (its directory is put first in
# XDG_DATA_DIRS, and fish reads vendor_conf.d from there). To load it yourself
# instead, add this line to ~/.config/fish/config.fish:
#
#   set -q JETTY_SHELL_INTEGRATION_DIR; and source "$JETTY_SHELL_INTEGRATION_DIR/fish/fish/vendor_conf.d/jetty-shell-integration.fish"
#
# It reports each prompt, command line, command start and exit status to Jetty
# (OSC 133/633 marks carrying the terminal's nonce) and the current folder
# (OSC 7). It prints nothing else and leaves your prompt and $status alone.

# Put XDG_DATA_DIRS back as it was, in every fish (interactive or not), so
# programs started from here see the original.
if set -q JETTY_FISH_XDG_DATA_DIR
    if set -q JETTY_FISH_XDG_DATA_DIRS_UNSET
        set -eg XDG_DATA_DIRS
    else if set -q XDG_DATA_DIRS
        set -l __jetty_dirs (string split : -- "$XDG_DATA_DIRS")
        set -l __jetty_i (contains -i -- "$JETTY_FISH_XDG_DATA_DIR" $__jetty_dirs)
        and set -e __jetty_dirs[$__jetty_i]
        set -gx XDG_DATA_DIRS (string join : -- $__jetty_dirs)
    end
    set -eg JETTY_FISH_XDG_DATA_DIR
    set -eg JETTY_FISH_XDG_DATA_DIRS_UNSET
end

if status is-interactive; and set -q JETTY_SHELL_INTEGRATION_NONCE; and not set -q __jetty_nonce
    set -g __jetty_nonce $JETTY_SHELL_INTEGRATION_NONCE
    set -eg JETTY_SHELL_INTEGRATION_NONCE
    # 1 between a command's C mark and its D mark.
    set -g __jetty_running 0

    function __jetty_osc7 --on-variable PWD
        printf '\e]7;file://%s%s\e\\' $hostname (string escape --style=url -- $PWD)
    end

    function __jetty_prompt --on-event fish_prompt
        __jetty_osc7
        printf '\e]133;A;jetty=%s\e\\' $__jetty_nonce
    end

    function __jetty_preexec --on-event fish_preexec
        # Every `string` call gets exactly one argument: with none it would
        # read the terminal.
        set -l line "$argv[1]"
        # fish keeps a line that starts with a space out of history: so do we.
        if string match -q -- ' *' "$line"
            set line ''
        end
        if test -n "$line"
            set line (string replace -a -- '\\' '\\\\' "$line" | string collect)
            set line (string replace -a -- ';' '\\x3b' "$line" | string collect)
            if string match -qr '[\x01-\x1f\x7f]' -- "$line"
                for hex in 01 02 03 04 05 06 07 08 09 0a 0b 0c 0d 0e 0f 10 11 12 13 14 15 16 17 18 19 1a 1b 1c 1d 1e 1f 7f
                    set -l c (printf "\\x$hex" | string collect -N)
                    set line (string replace -a -- "$c" "\\x$hex" "$line" | string collect)
                end
            end
            printf '\e]633;E;%s;%s\e\\' "$line" $__jetty_nonce
        end
        printf '\e]133;C;jetty=%s\e\\' $__jetty_nonce
        set -g __jetty_running 1
    end

    function __jetty_postexec --on-event fish_postexec
        set -l s $status
        if test $__jetty_running = 1
            printf '\e]133;D;%s;jetty=%s\e\\' $s $__jetty_nonce
            set -g __jetty_running 0
        end
    end
end
