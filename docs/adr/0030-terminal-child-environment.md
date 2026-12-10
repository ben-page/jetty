# 0030. The terminal child's environment is defined in one function

- Status: Accepted; amended 2026-12-10 (#304, protocol 18): windows send the four session variables on `Attach`; shells still ignore them (#294)
- Date: 2026-12-10
- Deciders: owner, Claude session

## Context
A shell inherited whatever the server had: the variables of the terminal or multiplexer that first started the server
(`TMUX`, `KITTY_WINDOW_ID`, `VSCODE_*`), one-shot launch variables (`XDG_ACTIVATION_TOKEN`, `NOTIFY_SOCKET`), and the
per-terminal variables of an outer Jetty. `portable-pty`'s `CommandBuilder::new` copies the server's environment, and
`cwd: None` was documented as "the server's own folder", which is wherever the first client ran. Issue #238.

## Decision
`jetty_pty::env::child_env` (pure; it takes the server's environment as a value) returns the child's whole environment.
`TerminalHandle::spawn` calls `env_clear()` on the builder and sets exactly that.

Order: the server's environment; remove the lists below; apply `SpawnSpec::env` (so a launch may set a removed name,
for example `TMUX`); then `TERM=xterm-256color`, `COLORTERM=truecolor`, `TERM_PROGRAM=jetty` and
`TERM_PROGRAM_VERSION` (the package version), which the spec cannot override. Names and values are `OsString`:
non-UTF-8 data passes untouched.

- **Terminal identity, by name:** `TMUX`, `TMUX_PANE`, `STY`, `WINDOW`, `WINDOWID`, `TERMCAP`, `COLUMNS`, `LINES`,
  `TERM_SESSION_ID`, `LC_TERMINAL`, `LC_TERMINAL_VERSION`, `VTE_VERSION`, `KONSOLE_VERSION`, `TERMINATOR_UUID`,
  `TILIX_ID`, `INSIDE_EMACS`, `NVIM`, `VIM_TERMINAL`, `ZED_TERM`, `TERMINAL_EMULATOR`, `COLORFGBG` (an outer
  terminal's colours, wrong for Jetty's).
- **Terminal identity, by prefix:** `KITTY_`, `ALACRITTY_`, `WEZTERM_`, `GHOSTTY_`, `ITERM_`, `KONSOLE_DBUS_`,
  `GNOME_TERMINAL_`, `ZELLIJ` (so `ZELLIJ` itself and `ZELLIJ_*`) and `VSCODE_`. `KITTYX` does not match `KITTY_`.
  `GIT_ASKPASS` is removed only when `VSCODE_GIT_ASKPASS_MAIN` was set (VS Code's helper), not when the user set it.
- **Kept despite a prefix (the user's own configuration, documented by the program that reads it):**
  `KITTY_CONFIG_DIRECTORY`, `WEZTERM_CONFIG_FILE`, `WEZTERM_CONFIG_DIR`, `ZELLIJ_CONFIG_DIR`, `ZELLIJ_CONFIG_FILE`.
  The exemption is by exact name (`PREFIX_EXEMPT`), not a `*_CONFIG_*` pattern.
- **One-shot:** `XDG_ACTIVATION_TOKEN`, `DESKTOP_STARTUP_ID`, `NOTIFY_SOCKET`, `LISTEN_PID`, `LISTEN_FDS`,
  `LISTEN_FDNAMES`, `INVOCATION_ID`, `JOURNAL_STREAM`, `GIO_LAUNCHED_DESKTOP_FILE`, `GIO_LAUNCHED_DESKTOP_FILE_PID`.
- **Jetty's own, removed (set per terminal by the server or the shell integration):** `JETTY_TERMINAL_ID`,
  `JETTY_HOOK_SOCKET`, `JETTY_SHELL_INTEGRATION_NONCE`, `JETTY_SHELL_INTEGRATION_DIR`, `JETTY_BASH_INJECT`,
  `JETTY_BASH_LOGIN`, `JETTY_ZSH_ZDOTDIR`, `JETTY_FISH_XDG_DATA_DIR`, `JETTY_FISH_XDG_DATA_DIRS_UNSET`. A copy in the
  server's environment belongs to an outer Jetty; the launch sets this terminal's own after the removal.
- **Jetty's own, kept (configure a process, not a terminal):** `JETTY_LOG`, `JETTY_LATENCY_TRACE`, `JETTY_TRAY`, and the
  test seams `JETTY_DBUS_SEED` and `JETTY_SMOKE_DUMP`. They are not listed in the code.
- **Session variables pass through as the server has them:** `DISPLAY`, `WAYLAND_DISPLAY`, `SSH_AUTH_SOCK`,
  `DBUS_SESSION_BUS_ADDRESS`. Taking them from the launching client (they differ per window) needs a wire change and is
  deferred to a follow-up issue. Amended 2026-12-10 (#304): the wire change is made. A window sends its own four
  variables in `Attach.env` (`ClientEnv`, protocol 18; empty or invalid values are dropped). Only the tray helper uses
  one, the bus address (ADR-0026); shells still take the server's, and applying the rest is #294.

**Rule for adding to the lists.** The lists are explicit, not a `JETTY_` prefix, so a new process knob is not stripped
silently. A new variable Jetty sets for one terminal goes in `JETTY_PER_TERMINAL`; a new terminal or launcher variable
that would mislead a program in the child goes in the identity or one-shot list. A variable a prefix takes that is
user configuration the program documents (a config file or folder, not a description of a running terminal) goes in
`PREFIX_EXEMPT` by its exact name. Every addition gets a case in `env.rs`'s tests.

**Folder.** `cwd: None` starts in `jetty_platform::home_dir()`, passed explicitly; with no home, `portable-pty`'s own
fallback applies. A `Some` folder that is missing or not a directory is `PtyError::NotAFolder`, returned before the
PTY is opened, so the server's retry without a folder (`router/launch.rs`) runs.

## Consequences
- `portable-pty` always sets `SHELL` (the builder's `$SHELL` if executable, else the passwd shell) after the
  environment. That is accepted; apart from `SHELL`, the child gets exactly `child_env`'s output.
- A user's own variables survive unless the user gave one a listed name or a name that starts with a listed prefix
  (a user's `KITTY_FOO` goes; the exempt configuration names stay), or it is `GIT_ASKPASS` beside VS Code's marker.
- A program that read an outer terminal's variables (`TMUX`, `KITTY_WINDOW_ID`) no longer misdetects its terminal.
- Tests of the function never set a process variable.
