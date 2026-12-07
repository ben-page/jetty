# 0016. Shell integration injected without dotfile edits; client-resolved profiles

- Status: Accepted
- Date: 2026-12-06
- Deciders: owner, Claude session

## Context
Spec §7.3 (profiles), §7.8 (shell integration), §5.1 and §9 (a session is a folder plus the last command); plan `docs/superpowers/plans/2026-12-06-v1-shell-integration-and-profiles.md`, issues #18 and #29. The owner approved D1 to D9 on 2026-12-06.

- **Re-run needs the command.** A shell reports it only if a script in the shell tells us. A program's `/proc/<pid>/cmdline` loses quoting, pipes, aliases and environment assignments.
- **Users own their dotfiles.** Asking them to paste lines into `~/.bashrc` is friction, and editing the files ourselves is not acceptable.
- **Output is untrusted.** Any program can print an OSC mark, so a command read from the terminal could be fake. A re-run types text into a shell.
- **The server lives for days and reads `config.toml` once at start.** The client reloads the file live.

## Decision
- **Inject without touching dotfiles.** The server installs embedded scripts into its private runtime directory (mode 0700) and rewrites only the child's argv or environment: bash `--rcfile`, zsh `ZDOTDIR`, fish `XDG_DATA_DIRS`. Each script sources the user's own startup files and restores the injected variables. `[shell_integration] enabled = false` turns it off. Anything but a plain `bash`, `zsh` or `fish` with `-l`, `--login` or `-i` is left alone. The scripts carry the manual one-liners in their headers.
- **Authenticate marks with a nonce.** Each shell launch gets a random 32-hex nonce (`getrandom`, via `rustix`'s `rand` feature). The scripts keep it in a shell variable and unexport it. Marks (OSC 133/633 and 633 `E` for the command text) carry it. `jetty-core`'s `CommandState` trusts a command only if its marks carry the nonce the server armed for that terminal. Untrusted marks still update state but are never offered for re-run.
- **The client resolves profiles (D1).** The client turns a profile into a `LaunchSpec` (command, cwd, env, integration flag, agent id) and sends it with the new `ClientMsg::Launch`. A new window's first tab has no `Launch` to carry it, so `Attach` gains `launch: Option<LaunchSpec>` (D8) and the server starts the first tab only when it handles `Attach`. A `LaunchCwd::Path` on `Attach` is the first tab's folder; `FromTerminal` and `Default` fall back to the folder the window would inherit. The server keeps no profile table. A user `[[profiles]]` list replaces the two built-ins (`Shell`, `Claude Code here`), it does not merge (D6). A profile command starts through the user's login shell (D2).
- **`last_command` is the running command (D3).** A session record gains an optional `last_command`: the trusted command running when the terminal closed. An idle shell records none.
- **Ask before re-run (D4, D5).** Reopening a record with a command opens a dialog: Reopen and Run, Just Reopen, Cancel. `ReopenClosed` gains `rerun`. The server types the command (control characters removed, wrapped in bracketed paste when the terminal asked for it) at the new shell's first prompt, and drops it with a notice if none appears within `rerun_prompt_timeout` (5 s).
- **One protocol bump.** `PROTO_VERSION` 5: `ClientMsg::Launch` (variant 29), `Attach.launch`, `ReopenClosed.rerun`, `SessionView.last_command`, all appended (ADR-0012).

## Alternatives considered
- **Server resolves profiles by name (D1).** The server would watch the config and the client would send a name. It costs a second watcher and lets the two sides disagree mid-reload. Wrong if profiles must exist where no client has the file, such as a headless server or a restore after reboot with no client attached.
- **Ask users to add a line to their dotfiles.** Zero injection logic, but most users never would, and it can't cover a profile's shell. Wrong if injection keeps breaking users' startup files (see the known limits) faster than we can fix it.
- **Read `/proc/<pid>/cmdline` of the foreground process (D7).** Needs no script and works over any shell. It rebuilds a command line without quoting, pipes, aliases or env assignments, so a re-run could differ from what ran. Wrong if the scripts prove too fragile across shells and prompt frameworks. Filed as an issue, not built.
- **Offer any reported command text (D5).** Also covers remote shells and fish's built-in marks. The dialog shows the text, but a spoofed command is one click from running. Wrong if the nonce check turns out to hide commands users expect, for example in `ssh` sessions, and the dialog proves a sufficient guard.
- **Record the last command that ran, even finished (D3).** It would offer to re-run `git push` or `rm`. Wrong if users expect the history of a session, not its running program.
- **Merge user profiles with the built-ins by name (D6).** Surprising when a user wants fewer profiles. Wrong if users complain the built-ins vanish.
- **Add a prompt marker (OSC 133;B) through `PS1`.** Gives exact input ranges, but edits the user's prompt and fights prompt themes. Wrong if a feature needs the input range.
- **Dialog on reopen versus an in-pane banner (D4).** The banner is the v2 restore design (spec §9) and needs server-held offer state and two more messages. Wrong if the dialog interrupts users who reopen many sessions.

## Consequences
- **The wire gains `Launch`, and a profile's `LaunchSpec` is trusted input.** The server validates its lengths, env keys and text (`CapError::BadText`) but runs what the client asks, like any client request.
- **The scripts are code in four languages.** They are covered by real-shell tests for bash, zsh and fish. A new shell version or prompt framework can break them.
- **Known limits, documented in `docs/user/shell-integration.md`:** bash login injection runs `/etc/bash.bashrc` twice on some distributions and isn't a login shell; a system `zshenv` that sets `ZDOTDIR` skips zsh injection; a `.zshrc` that assigns `precmd_functions` removes the hook; bash `extdebug` or `set -T` marks every prompt as a command; `erasedups` drops the text of repeats; bash-preexec, starship and powerlevel10k are unmeasured.
- **The nonce reaches a child shell only if a shell launch sets it.** Shells without a script still inherit `JETTY_SHELL_INTEGRATION_NONCE` and `JETTY_SHELL_INTEGRATION_DIR`.
- **A reopened session starts the default shell.** It doesn't resume its profile or agent (a later plan).
- **The built-in `Claude Code here` icon is `*`.** egui's default fonts lack `✳`, so it drew as a box.
- **The server must keep reading marks only from armed terminals,** and every new path that starts a shell must go through `prepare_shell` so it gets a nonce.
