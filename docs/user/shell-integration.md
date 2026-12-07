# Shell integration and profiles

Jetty can learn from your shell which command is running, where you are, and how each command ended. It uses this to
reopen a Recently Closed session and, if you ask, run its command again. It works for bash, zsh and fish.

You don't set anything up. Jetty never edits your dotfiles.

## What Jetty injects

Jetty starts each shell with a small change to its arguments or environment, so the shell loads a script that Jetty
ships. The scripts live in the `shell-integration` folder of Jetty's private runtime directory (mode 0700). Each script
puts back every variable Jetty changed, so programs you start from the shell see your original environment.

The scripts send marks to Jetty: where each prompt starts, the command line, when a command starts and its exit
status, and the current folder. They print nothing else. They leave your prompt and `$?` alone.

- **bash (4.4 or newer).** Jetty starts bash with `--rcfile` pointing at its script. The script then reads the files
  bash would have read: `~/.bashrc`, or for a login shell `/etc/profile` and the first of `~/.bash_profile`,
  `~/.bash_login` and `~/.profile`. It chains any `DEBUG` trap and `PROMPT_COMMAND` you set. Older bash gets no marks.
- **zsh.** Jetty sets `ZDOTDIR` to a folder with its own `.zshenv`. That file puts `ZDOTDIR` back as it was (unset
  stays unset), reads your `.zshenv`, and loads the script in interactive shells. zsh then reads your other startup
  files as usual. The script uses `preexec` and `precmd` hooks.
- **fish (3.1 or newer).** Jetty puts its folder first in `XDG_DATA_DIRS`. fish reads `vendor_conf.d` from there and
  loads the script, which puts `XDG_DATA_DIRS` back as it was. The script uses fish's event handlers.

Jetty injects only when the shell is exactly `bash`, `zsh` or `fish` and its arguments are only `-l`, `--login` or
`-i`. Any other shell or argument list starts as you wrote it.

Every shell Jetty starts gets a random 32-character nonce in `JETTY_SHELL_INTEGRATION_NONCE`. The scripts copy it to
a shell variable and remove it from the environment.

## Turn it off

In `~/.config/jetty/config.toml`:

```toml
[shell_integration]
enabled = false
```

Shells then start as plain shells, with no marks and no re-run offer. The server reads this setting when it starts, so
restart it for shells it starts itself. A profile launch follows the setting of the client that opens it.

## Load it by hand

Use this when Jetty can't inject, for example a shell started with other arguments. Add one line to your startup file.
Jetty sets `JETTY_SHELL_INTEGRATION_DIR` in every shell it starts, and the line does nothing outside Jetty.

bash, in `~/.bashrc`:

```sh
[ -n "${JETTY_SHELL_INTEGRATION_DIR-}" ] && source "$JETTY_SHELL_INTEGRATION_DIR/bash/jetty.bash"
```

zsh, in `~/.zshrc`:

```sh
[ -n "${JETTY_SHELL_INTEGRATION_DIR-}" ] && source "$JETTY_SHELL_INTEGRATION_DIR/zsh/jetty-integration.zsh"
```

fish, in `~/.config/fish/config.fish`:

```fish
set -q JETTY_SHELL_INTEGRATION_DIR; and source "$JETTY_SHELL_INTEGRATION_DIR/fish/fish/vendor_conf.d/jetty-shell-integration.fish"
```

A script that was loaded already does nothing the second time.

## Re-run

When a terminal closes while a command is running, Jetty records that command with the session. An idle shell records
none. Finished commands are never recorded, so Jetty never offers to run `git push` or `rm` again.

Pick that session in Recently Closed. Jetty asks first, and shows the whole command:

- **Reopen and Run** opens the session in its folder and types the command at the new shell's first prompt. If no
  prompt appears within 5 seconds, Jetty doesn't type it and says so.
- **Just Reopen** opens the shell in the folder and runs nothing.
- **Cancel** does nothing.

Jetty offers only commands that came from its own scripts. Every mark carries the terminal's nonce, which only the
scripts know. Text that a program merely prints (for example `cat` of a hostile file), a remote shell over `ssh`, and
fish's own built-in marks are tracked but never offered. Without this check, a spoofed command would be one click from
running. Control characters are removed from the command before it is typed, and a command over 16 KiB is dropped.

## Profiles

A profile is a named way to start a terminal: a command, a folder, extra environment, an icon, a shortcut. Profiles
appear in the new-tab dropdown, the File menu and the command palette. New windows start the default profile.

Jetty has two built-in profiles:

| Name | Command | Icon |
|---|---|---|
| `Shell` | your shell | `>_` |
| `Claude Code here` | `claude` | `*` |

Write `[[profiles]]` in `~/.config/jetty/config.toml`:

```toml
default_profile = "Logs"   # optional; the first profile by default

[[profiles]]
name = "Logs"                       # required, unique, 1 to 64 characters
command = ["tail", "-f", "app.log"] # optional; absent runs your shell
cwd = "~/project"                   # "current" (default), "~", "~/...", or an absolute path
env = { RUST_LOG = "debug" }        # extra environment variables
icon = "L"                          # optional, at most 4 characters
shortcut = "ctrl+shift+l"           # optional chord
agent = "claude-code"               # optional agent id: a-z, 0-9, _ and -, up to 64
```

- **A `[[profiles]]` list replaces the built-ins.** It does not merge with them. Copy the built-in you still want.
- `cwd = "current"` starts in the focused terminal's folder.
- A command starts through your shell as a login shell, so the `PATH` from your login files applies.
- `env` is applied before Jetty's own variables, so a profile can't change the nonce or the integration variables.
- A shortcut may not be a bare Ctrl+letter, and may not clash with another profile or a Jetty action.
- A command that exits with an error within 2 seconds shows a notice. If it was the window's only terminal, the window
  stays open with a shell.
- A reopened session always starts your default shell. It doesn't use the profile or agent it started with.

## Known limits

- **bash login shells.** The injected login shell runs `/etc/bash.bashrc` twice on distributions such as Arch, and it
  isn't a true login shell, so `~/.bash_logout` doesn't run.
- **zsh `ZDOTDIR` in `/etc/zsh/zshenv`.** If the system file sets `ZDOTDIR`, zsh doesn't use Jetty's folder and gets no
  integration.
- **zsh `precmd_functions`.** A `.zshrc` that assigns `precmd_functions=(...)` instead of appending removes the hook.
- **bash `extdebug` and `set -T`.** They make the `DEBUG` trap fire inside Jetty's own prompt code, so every prompt
  looks like a running command.
- **bash `erasedups`.** A repeated command is not added to history again, so Jetty can't read its text and records no
  command for it.
- **Prompt frameworks.** bash-preexec, starship and powerlevel10k haven't been measured. A shared-history
  `PROMPT_COMMAND` with bash-preexec may record the wrong command.
- **bash subshell-only lines.** A line that is only `( ... )` gets no marks.
