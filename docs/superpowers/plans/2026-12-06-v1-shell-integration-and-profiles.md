# V1 Shell Integration and Profiles Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Profiles in the TOML settings (new-tab dropdown, File menu, command palette, shortcuts, new windows); shell integration scripts for bash, zsh and fish, auto-injected without touching dotfiles; server-side command tracking (prompt, running command, exit code, times) recorded as the session's last command; and "re-run" when reopening a Recently closed session, always asked first.

**Architecture:**
- `jetty-term` parses OSC 133/633 into `ShellMark`s. A pure state machine in `jetty-core` (`CommandState`, one per terminal in `TerminalInfo`) turns marks into `CommandEvent`s. Marks carry a per-terminal nonce, so text a program merely prints can't fake a command.
- `jetty-pty` ships the scripts (embedded, installed into the private runtime dir) and rewrites a shell's argv/env to load them. `jetty-server` wires the pieces, records the running command at close, and types a re-run command at the new shell's first prompt.
- Profiles are resolved by the client into a `LaunchSpec` sent with a new `ClientMsg::Launch` or, for a new workspace's first tab, with `ClientMsg::Attach` (decisions D1, D8). The server keeps no profile table.

**Tech Stack:** Rust 1.100 (edition 2024), existing workspace crates only, plus the `rand` feature of the existing `rustix` dependency (Task 6). Scripts: bash ≥ 4.4, zsh ≥ 5.1, fish ≥ 3.1.

**Spec:** `docs/superpowers/specs/2026-12-04-agent-terminal-design.md` §7.3 (profiles), §7.8 (shell integration), §7.9 (settings), §5.1 and §9 (session = folder + last command). Slice design: `docs/superpowers/specs/2026-12-05-v1-slice-design.md`. Issues: #18 (this plan), the re-run item of #29. Binding: `docs/engineering/standards.md`, ADR-0011, ADR-0012.

## Owner decisions — approved

The owner approved every recommendation in this plan on 2026-12-06 (one review of all five v1 plans). Treat each "decision to confirm with the owner" below as **decided to the recommendation**; Task 0/pre-flight still verifies the facts each one rests on, and a fact that turns out false reopens that decision (stop and ask).

Decided: D1–D7 as recommended (the client resolves profiles into launch details; profile commands start through the login shell; last command = the one running at close; re-run asked in a dialog; only nonce-carrying commands; user `[[profiles]]` replaces the built-ins; no `/proc` cmdline fallback, file an issue). The parent spec is amended for D1 (§7.3).

Also decided (2026-12-06, after multiple windows and the scratch terminal landed):
- **D8. New Window carries a profile.** `ClientMsg::Attach` gains `launch: Option<LaunchSpec>` (appended, same `PROTO_VERSION` bump). The server creates a new workspace's first tab only when it handles the client's `Attach` (`router.rs::attach`), so the client sends its default profile there. The model's attach paths take a `Launch`: `attach_window_to_new(w, cwd, launch)` and `attach_window_with(w, now_unix, launch)`, with `attach_window(w, now_unix)` kept as a `Launch::default()` wrapper. Affects Tasks 2, 5, 7, 8.
- **D9. The scratch terminal is always the default shell.** `toggle_scratch` spawns with `Launch::default()` (integration on); `ClientMsg::ToggleScratch` is unchanged. Its records go through `record_closed`, so it gets command tracking and re-run; a re-run scratch record reopens as a tab. Affects Tasks 2, 7.

## Decisions to confirm with the owner

Each has a recommendation, and the plan is written for it. If the owner picks the other option, only the named tasks change.

- **D1. Who resolves a profile.** *Recommended:* the client turns the profile into a `LaunchSpec` (command, cwd, env, integration flag, agent id) and sends it. The server reads `config.toml` only at startup and lives for days, so a server-side table would go stale unless the server also watched the file. *Alternative:* the server watches the config and the client sends a profile name. That costs a second watcher and lets the two sides disagree mid-reload. Affects Tasks 5, 7, 8.
- **D2. How a profile command is started.** *Recommended:* through the user's shell as a login shell, so the PATH additions from login files apply: `<shell> -l -c 'exec "$@"' jetty <command> <args…>` for bash, zsh and sh, `<shell> -l -c 'exec $argv' <command> <args…>` for fish, and the command run directly for any other shell. A server started from the desktop often lacks `~/.local/bin`, where Claude Code's installer puts `claude`. *Alternative:* exec the command directly and document full paths (cheaper, and "Claude Code here" fails when launched from a menu). Affects Task 6 (`wrap_in_shell`) and Task 7.
- **D3. What "last command" means.** *Recommended:* the trusted command that was **running** when the terminal closed (`tail -f app.log`, `ssh host`). An idle shell records none, which matches §5.1 ("a plain idle shell is a command session with no command"). *Alternative:* the last command run, even if finished, which would offer to re-run `git push` or `rm`. Affects Task 2.
- **D4. Where re-run is asked.** *Recommended:* a dialog when the user picks a Recently closed entry that has a last command: "Reopen and Run" / "Just Reopen" / "Cancel", with the full command shown. *Alternative:* an in-pane banner with a Re-run button (spec §9). That is the v2 restore design, and it needs server-held offer state plus two more messages. Affects Tasks 5, 7, 8.
- **D5. Which commands may be re-run.** *Recommended:* only commands authenticated by the terminal's nonce, which only our scripts know. Fish 4's built-in marks, remote shells over ssh, and text printed by `cat` are tracked but never offered. *Alternative:* offer any reported text. The dialog shows it, but a spoofed command is one click from running. Affects Tasks 1 and 3.
- **D6. User profiles and the built-ins.** *Recommended:* a `[[profiles]]` list in the file **replaces** the two built-ins (predictable; users copy what they want). *Alternative:* merge by name. Affects Task 4.
- **D7. Re-run without shell integration** (#29 allows "the foreground process's command line"). *Recommended:* not in this plan; file an issue. Rebuilding a command line from `/proc/<pid>/cmdline` loses quoting, pipes, aliases and env assignments, and the integration now covers bash, zsh and fish. *Alternative:* add the fallback in Task 7 (+1 platform function, re-quoting tests).

Smaller calls this plan makes itself (each is cheap to change): splits use the default profile; no profile has a default shortcut (Ctrl+Shift+digit reports a shifted symbol on most layouts); scripts don't edit `PS1` (no OSC 133;B), so no prompt theme is disturbed; a new window's first tab uses the default profile (D8), and so does the first tab of a workspace that `AttachTo::Default` creates; a reopened session always starts the default shell (profile and agent resume are v2 or the agent plan).

## Files by task

| Task | Creates | Modifies |
|---|---|---|
| 1 | `crates/jetty-core/src/command.rs` | `crates/jetty-core/src/lib.rs` |
| 2 | none | `crates/jetty-core/src/{model.rs, lifecycle.rs, lifecycle/scratch.rs, lifecycle/windows.rs, session.rs, lib.rs}`, `crates/jetty-persist/src/store.rs`, `crates/jetty-server/src/{router.rs, router/commands.rs, view.rs}` (mechanical) |
| 3 | none | `crates/jetty-term/{Cargo.toml, src/osc.rs, src/term.rs, src/lib.rs, src/tests.rs}`, `crates/jetty-pty/src/spawn.rs` (doc only), `Cargo.lock` |
| 4 | `crates/jetty-config/src/profiles.rs` | `crates/jetty-config/src/{settings.rs, keys.rs, lib.rs}` |
| 5 | none | `crates/jetty-protocol/{src/messages.rs, src/caps.rs, src/lib.rs, tests/golden.rs, tests/external_construction.rs}`, `crates/jetty-server/{src/router.rs, src/router/commands.rs, src/listener.rs, src/client.rs, src/view.rs, tests/common/mod.rs, tests/security.rs}`, `crates/jetty-ui/src/{app/commands.rs, conn.rs}`, `tools/jetty-drainbench/src/main.rs` (mechanical: `Attach`'s new field) |
| 6 | `crates/jetty-pty/src/integration.rs`, `crates/jetty-pty/shell-integration/{bash/jetty.bash, zsh/.zshenv, zsh/jetty-integration.zsh, fish/fish/vendor_conf.d/jetty-shell-integration.fish}`, `crates/jetty-pty/tests/shell_integration.rs`, `crates/jetty-pty/tests/common/mod.rs`, `crates/jetty-platform/src/random.rs` | `crates/jetty-pty/{Cargo.toml (dev-dep `tempfile`), src/lib.rs, tests/pty.rs}`, `crates/jetty-platform/src/lib.rs`, root `Cargo.toml` (rustix `rand` feature), `Cargo.lock` |
| 7 | `crates/jetty-server/src/router/launch.rs`, `crates/jetty-server/tests/shell_integration.rs` | `crates/jetty-server/{src/lib.rs, src/router.rs, src/router/commands.rs, src/router/windows.rs, src/damage.rs, src/view.rs, tests/common/mod.rs}`, `apps/server/src/main.rs`, `tools/jetty-drainbench/src/main.rs` |
| 8 | `crates/jetty-ui/src/profiles.rs` | `crates/jetty-ui/src/{lib.rs, menus.rs, tabs.rs, input_router.rs, conn.rs, app.rs, app/commands.rs}`, `apps/client/src/main.rs` (registers `ProfileSource`) |
| 9 | `docs/user/shell-integration.md`, `docs/adr/NNNN-shell-integration-and-profiles.md` | this plan (results), `docs/engineering/standards.md` only if a rule changed |

## Global Constraints

- **Standards in full** (`docs/engineering/standards.md`): `jetty-core` stays pure (no I/O, threads, OS, serde, randomness, clock reads); `thiserror` in libraries; no `unwrap`/`expect` outside tests; rustdoc on public items; `#[non_exhaustive]` on new public protocol and config types; `scripts/check.sh` before every commit; Conventional Commits scoped by crate.
- **Vocabulary (ADR-0006):** terminal, tab, session, workspace. UI text says "profile" and "Recently Closed".
- **Never edit the user's dotfiles.** Injection only changes the child's argv and environment. Every script restores the injection variables, so the shell's own children see `ZDOTDIR` and `XDG_DATA_DIRS` exactly as before (unset stays unset).
- **Environment names (exact):** `JETTY_SHELL_INTEGRATION_NONCE` (32 lowercase hex chars, set for every shell launch; scripts copy it to a shell variable and unexport it), `JETTY_SHELL_INTEGRATION_DIR` (the installed script directory, set for every shell launch when installed), `JETTY_BASH_INJECT=1`, `JETTY_BASH_LOGIN=1`, `JETTY_ZSH_ZDOTDIR`, `JETTY_FISH_XDG_DATA_DIR`, `JETTY_FISH_XDG_DATA_DIRS_UNSET=1`. Profile `env` is applied **before** these and `TERM`/`COLORTERM`, so a profile can't override them.
- **Marks (exact wire forms our scripts emit; ST = `ESC \`):** `OSC 133;A;jetty=<nonce> ST` at each prompt; `OSC 633;E;<escaped command>;<nonce> ST` then `OSC 133;C;jetty=<nonce> ST` before a command runs; `OSC 133;D;<exit>;jetty=<nonce> ST` after it; `OSC 7;file://<host><percent-encoded path> ST` at each prompt. Escaping in `E`: `\` → `\\`, `;` → `\x3b`, every byte < 0x20 and 0x7f → `\xHH` (lowercase hex). The parser also accepts VS Code's `633;A|B|C|D` as aliases of `133;…`, and kitty's `133;C;cmdline_url=<percent-encoded>` (untrusted text).
- **Limits:** `jetty_core::MAX_COMMAND_LEN = 16 * 1024` bytes of command text (longer is dropped, never truncated). The OSC buffer is `4 * MAX_COMMAND_LEN + 1024` bytes. Re-run waits at most `ServerConfig::rerun_prompt_timeout` (default 5 s) for the first prompt. A launched command (not a shell) that exits non-zero within 2 s gets a `Notice`.
- **Settings (exact TOML):** `default_profile = "<name>"` (optional; default: the first profile), `[shell_integration] enabled = true`, `[[profiles]]` with `name` (required, unique, 1–64 chars), `command` (array, optional: absent = the user's shell), `cwd` (`"current"` default, or `"~"`, `"~/…"`, or an absolute path), `env` (table of strings), `icon` (≤ 4 chars), `shortcut` (chord), `agent` (opaque id, `[a-z0-9_-]{1,64}`). Built-ins: `Shell` (icon `>_`) and `Claude Code here` (`command = ["claude"]`, `cwd = "current"`, `agent = "claude-code"`, icon `*`: the chrome font has no `✳`, see Results). The agent plan must register its Claude Code adapter under the id `claude-code`.
- **Wire evolution (ADR-0012):** every wire change in this plan lands in Task 5 under **one** `PROTO_VERSION` bump: main's value + 1 at landing (5 expected if the fixes plan lands first; main is 3, and the fixes plan takes 4). Append only: `ClientMsg::Launch` goes after the last existing variant, `launch` after `to` in `Attach` (D8), `rerun` after `session` in `ReopenClosed`, `last_command` after `cwd` in `SessionView`. Variant numbers in this plan are expected-at-landing: `Launch` = 29 (0x1d), after main's `PromoteScratch` (27) and the fixes plan's `SelectTextAbs` (28); 28 (0x1c) if this plan lands first. Re-derive them from the enum as it stands at landing: count `ClientMsg`'s variants from 0, then update the golden bytes and the last-variant pins in `golden.rs` (`client_messages_are_pinned`, `server_messages_are_pinned`).
- **Persist format:** `recently-closed.json` stays version 1. `last_command` is an optional field (`#[serde(default, skip_serializing_if = "Option::is_none")]`), so old files load and old builds ignore it.
- **Hot path (standards §1.4):** the OSC scanner keeps its `memchr` skip to `ESC ]`; new parsing runs only when an OSC ends. No new channel sends per PTY read: marks ride the existing per-batch `TerminalSink::events`.
- **Agent subsystem is out of scope.** It consumes `CommandEvent` through `Router::on_command_event` (Task 7) and reads `TerminalInfo::agent`. This plan adds no status logic and no protocol message for command marks.
- **Already on main** (multiple windows, scratch terminal, command palette; ADR-0014): one client process per window, each loading its own `Settings`, so each resolves profiles itself (D1 holds). Keep `new_tab`/`split` as wrappers so their callers (`attach_window_to_new`, `reopen_closed`, the router) don't change.
- **Parallel execution.** This plan may run alongside: (a) `2026-12-06-v1-fixes-and-hardening.md`, (b) `2026-12-06-v1-performance.md`, (c) the agent-subsystem plan. Likely collisions, by file:
  - **(b) starts together with this plan; neither waits for the other.** Overlap files: `crates/jetty-server/src/{router.rs, router/commands.rs, lib.rs, client.rs}` (`client.rs` only for D8's two `ClientLink`/`start` lines), `crates/jetty-server/tests/common/mod.rs`, `apps/client/src/main.rs`, `tools/jetty-drainbench/src/main.rs` (and, only if its profile selects them, `damage.rs`, `jetty-term/src/{term.rs, osc.rs}`; keep (b)'s read-path changes there, since this plan only changes what happens when an OSC finishes). Whichever lands second rebases and re-runs the gate. Keep router edits in small, separable hunks: new behaviour in new functions or a new `router/` module (e.g. `router/launch.rs` for `launch_of`, pending re-runs and `on_command_event`), with one-line calls from `apply`, `handle` and `term_events`.
  - **cwd tracking with (a):** (a) makes `TerminalInfo.cwd` a `Cwd` enum (`Unknown`/`Observed`/`Reported`), renames `Router::record_cwds` to `observe_cwds`, changes `known_cwd`, `split`'s fallback (`live_cwd`) and `view::tab_title`. This plan's Task 2 adds fields to the same struct, and Task 7 edits `term_events` (the `Cwd` arm's neighbour) and calls `known_cwd` for `LaunchCwd::FromTerminal`. Rebase onto (a) if it lands first and keep its preference rule. Our scripts make bash and zsh report OSC 7, so (a)'s `/proc` path then matters mainly for shells without integration.
  - **Config writes with (a):** (a) writes View-menu choices back with `toml_edit` and re-checks the result with the normal loader, so `Profile` needs no `Serialize`; an invalid `[[profiles]]` also blocks those writes, with the same error text.
  - **`PROTO_VERSION`, `messages.rs`, `golden.rs` with (a), (b), (c):** see Wire evolution.
  - **`jetty-server/src/listener.rs` with (a):** both touch the handshake (D8 here); keep the `Attach` change to the destructuring line.
  - **`router/commands.rs::term_events` and `TerminalInfo` with (c):** (c) hooks `on_command_event`. Don't duplicate mark handling.

## Pre-flight (verify before acting)

Before Task 1, check these claims against the repo and the pinned crates. A claim that turns out false is a ruling for the ledger.
- The file and symbol names in the Files table and the Interfaces blocks still exist as written: `Effect::SpawnTerminal { id, cwd }` (built in `lifecycle.rs` and `lifecycle/scratch.rs`), `Model::reopen_closed(ws, session)`, `Model::record_closed` (called by `end_one` and `retire_if_empty`; `quit_all` builds its record inline), `Model::attach_window(w, now_unix)`, `Model::attach_window_to_new(w, cwd)`, `RouterMsg::TermExited(t)` (in `router.rs`), `ClientMsg::Attach { to }`, `ServerConfig`'s fields, `KeyRouter::route(ev, bindings, modes)`, `tab_bar(ui, tabs, active, style, tab_rects)`, `PaletteSource`/`PaletteContext { settings, bindings }` and `AppOptions::palette_sources`, and `ClientMsg`'s last variant (`PromoteScratch`, 27, on main). Parallel plans may have moved them.
- `PROTO_VERSION` on main (3 at 6b8274d; the fixes plan takes 4).
- Re-verify against the landed fixes plan (its Tasks 15–20 are unwritten; these come from its text or its unlanded branch): `TerminalInfo.cwd: Cwd` (`Unknown`/`Observed`/`Reported`, `path()`, `is_reported()`), `Model::observe_cwd`, `Router::observe_cwds` (replacing `record_cwds`), `split`'s `live_cwd`, `Router::guarded()` for calls into a terminal, `Router::send`/`broadcast` taking `&mut self`, `jetty_config::write_setting` re-checking with `settings::parse` (Task 18), its `ClientMsg::SelectTextAbs` variant index, any handshake change in `listener.rs` (Task 17), and the ADR number it takes.
- rustix 1.x exposes `rand::getrandom` behind its `rand` feature (seen in rustix 1.1.6's `lib.rs` and `Cargo.toml`; confirm for the version in `Cargo.lock`).
- portable-pty's `CommandBuilder::new` starts from the server's environment (`get_base_env` in 0.9), so `base_env` in `prepare_shell` reads the same values the child would inherit.
- Fish >= 4.0 has the `mark-prompt` feature on (seen in fish 4.9.3: `status features`), and its 133 marks lack our nonce. Whether fish emits OSC 7 on its own in Jetty is unverified; the script emits its own either way.
- `bash --rcfile` on the owner's machine still runs `/etc/bash.bashrc` first (observed with bash 5.3). `ZDOTDIR` injection and fish `vendor_conf.d` via `XDG_DATA_DIRS` were checked with zsh 5.9 and fish 4.9 while writing this plan. Recheck if the shells changed.
- The latency probe has presets `alacritty` and `spike` only; `LATENCY_TARGET` also takes a shell command (see `scripts/perf-latency.sh`).

## Review Focus

1. **The user's shell customizations keep working.** Their `PROMPT_COMMAND`, existing `DEBUG` trap, `bash-preexec`, starship, oh-my-zsh or powerlevel10k hooks, a `ZDOTDIR`-based zsh setup, `$?` in their prompt, `set -u` in their rc. A reasonable person expects their prompt to look and behave exactly as before. → Task 6 tests `bash_keeps_user_prompt_command_and_status`, `zsh_reports_commands_and_restores_zdotdir`, `bash_ignorespace_never_reports_the_previous_command`.
2. **Children don't inherit the injection.** A `zsh` or `fish` started inside the terminal, an editor's `:terminal`, or `env` must see the original `ZDOTDIR`/`XDG_DATA_DIRS` and no nonce. → Task 6 tests `bash_children_do_not_inherit_the_nonce`, `fish_reports_commands_and_restores_xdg_data_dirs`.
3. **Marks that aren't ours.** `cat` of a file containing OSC 133/633, or `ssh` into a host whose shell has its own integration, must not end the local running command or become a re-runnable command. → Task 1 tests `once_authenticated_marks_without_nonce_are_ignored`, `wrong_nonce_is_unauthenticated`; Task 7 test `marks_without_the_nonce_are_not_rerunnable`.
4. **Re-running a hostile or odd command.** Embedded escapes (`\e[201~` to break out of bracketed paste), newlines and very long text must be shown in full before running and typed inertly. → Task 1 test `rerun_input_frames_and_strips_controls`; Task 3 test `long_command_line_up_to_cap_is_kept_and_over_cap_dropped`; Task 8 test `rerun_dialog_shows_the_whole_command`.
5. **A profile whose program can't start** (not on the server's PATH, typo, folder gone). The tab must not just flash and vanish: the user is told what failed. → Task 7 test `launch_of_a_missing_program_reports_and_ends_the_terminal`.

---

### Task 1: Command tracker in `jetty-core`

**Files:**
- Create: `crates/jetty-core/src/command.rs`
- Modify: `crates/jetty-core/src/lib.rs` (module + re-exports)

**Interfaces:**
- Produces (all `pub`, re-exported from `jetty_core`):
  - `const MAX_COMMAND_LEN: usize = 16 * 1024;`
  - `enum MarkKind { PromptStart, PromptEnd, CommandStart, CommandEnd { exit: Option<i32> }, CommandLine(String) }`
  - `struct ShellMark { pub kind: MarkKind, pub nonce: Option<String> }`
  - `enum CommandPhase { Unknown, Prompt, Running, Finished }` (`Finished` = after `D`, before the next `A`)
  - `struct CommandRun { pub text: Option<String>, pub trusted: bool, pub started_ms: u64 }`
  - `struct FinishedCommand { pub text: Option<String>, pub trusted: bool, pub exit: Option<i32>, pub started_ms: u64, pub ended_ms: u64 }`
  - `enum CommandEvent { Prompt { at_ms: u64 }, Started(CommandRun), Finished(FinishedCommand) }`. **This is the documented interface the agent plan consumes.** Its rustdoc states the ordering guarantees: `Finished` before the `Prompt` that follows it, and at most one `Started` per command.
  - `struct CommandState` (`Clone, Debug, Default, PartialEq, Eq`) with `fn arm(&mut self, nonce: String)`, `fn apply(&mut self, mark: ShellMark, now_ms: u64, out: &mut Vec<CommandEvent>)`, `fn phase(&self) -> CommandPhase`, `fn running(&self) -> Option<&CommandRun>`, `fn last(&self) -> Option<&FinishedCommand>`, `fn rerunnable(&self) -> Option<&str>` (the running command's text when trusted)
  - `fn rerun_input(command: &str, bracketed: bool) -> Vec<u8>`
- All derive `Clone, Debug, PartialEq, Eq` (`TerminalInfo` derives `Eq`).

Transition rules (the tests pin them; this is the table to implement):
- **Authentication.** A mark is *authentic* when the state is armed and `mark.nonce` equals the armed nonce. The first authentic mark sets `authenticated`. From then on, non-authentic marks are ignored entirely. Before that, every mark is accepted, as untrusted.
- **`CommandLine(text)`:** valid when `text.len() <= MAX_COMMAND_LEN` and it has no control characters other than `\n` and `\t`; invalid text is dropped. If the phase is `Running` and the running command has no text, attach the text (with `trusted = authentic`), with no event. Otherwise keep it as the pending line.
- **`PromptStart`:** while `Running`, emit `Finished { exit: None, … }` first. From `Unknown`, `Running` or `Finished`, emit `Prompt`; from `Prompt`, nothing (a prompt redraw). Clear the pending line. Phase becomes `Prompt`.
- **`CommandStart`:** ignored while `Running` (a duplicate). Otherwise phase becomes `Running` and the pending line becomes the run's text; emit `Started`.
- **`CommandEnd { exit }`:** ignored unless `Running`. Otherwise move the run to `last`, phase becomes `Finished`, and emit `Finished`.
- **`PromptEnd`:** ignored.

- [x] **Step 1: Write the failing tests** (in-module). With `n = || Some("n".to_owned())` and a helper `mark(kind, nonce)`:
  - `prompt_then_command_then_exit_produces_events`: armed `"n"`. `A@1` gives `[Prompt{at_ms:1}]`. `CommandLine("cargo test")@1` gives `[]`. `C@2` gives `[Started(CommandRun{text:Some("cargo test"), trusted:true, started_ms:2})]`. `D(Some(101))@5` gives `[Finished{text:Some("cargo test"), trusted:true, exit:Some(101), started_ms:2, ended_ms:5}]`. `A@6` gives `[Prompt{at_ms:6}]`. After that, `phase() == Prompt` and `last().unwrap().exit == Some(101)`.
  - `repeated_prompt_marks_are_one_prompt`: `A, A` gives one `Prompt`.
  - `prompt_while_running_finishes_with_unknown_exit`: `A, C, A` gives `Finished{exit:None,..}` then `Prompt`, in that order.
  - `end_without_start_is_ignored`: `A, D(Some(0))` gives no `Finished`, and `last() == None`.
  - `duplicate_start_is_ignored`: `A, C, C` gives exactly one `Started`.
  - `once_authenticated_marks_without_nonce_are_ignored`: armed `"n"`. Run `A(n)`, `CommandLine("ssh host")(n)`, `C(n)`, then `A(None)`, `D(Some(0))(None)` (marks from the remote shell). The last two give no events; `phase() == Running` and `rerunnable() == Some("ssh host")`.
  - `wrong_nonce_is_unauthenticated`: armed `"n"`. `CommandLine("x")(Some("m"))` then `C(None)` gives `Started` with `trusted:false`, and `rerunnable() == None`.
  - `unarmed_terminal_tracks_but_never_trusts`: never armed. `A`, `CommandLine("git status")`, `C`, `D(Some(0))`, all with `None`, give `Prompt`, `Started{trusted:false}`, `Finished{exit:Some(0), trusted:false}`.
  - `command_line_after_start_attaches_to_running`: armed. `A(n), C(n), CommandLine("ls")(n)` leaves `running().unwrap().text == Some("ls")` with `trusted`.
  - `stale_command_line_is_cleared_at_prompt`: `CommandLine("old"), A, C` gives a run with `text == None`.
  - `command_text_with_controls_or_too_long_is_dropped`: these give `text == None`: `"rm\u{1b}[2J"`, and `"a".repeat(MAX_COMMAND_LEN + 1)`. These are kept: `"for i in 1 2\ndo echo $i\ndone"`, `"a\tb"`.
  - `rerun_input_frames_and_strips_controls`:
    ```rust
    assert_eq!(rerun_input("ls\u{1b}[201~; rm", true), b"\x1b[200~ls[201~; rm\x1b[201~\r");
    assert_eq!(rerun_input("a\nb", false), b"a\rb\r");
    assert_eq!(rerun_input("echo\u{7}hi", false), b"echohi\r");
    ```
- [x] **Step 2: Run them and see them fail.** Run `cargo test -p jetty-core command::`. Expected: compile errors (the module doesn't exist).
- [x] **Step 3: Implement `crates/jetty-core/src/command.rs`** to the table above. `rerun_input` drops every `char::is_control` except `\n` and `\t`. In bracketed mode it wraps the result in `ESC[200~`…`ESC[201~` and keeps `\n`. Otherwise it maps `\n` to `\r`. Both end with `\r`.
- [x] **Step 4: Run them and see them pass.** Run `cargo test -p jetty-core`. Name the counts (Passed: N, Failed: 0).
- [x] **Step 5: Commit** `feat(jetty-core): command tracker for shell integration marks`, staging the two files by path.

### Task 2: Model: launches, command state, last command in session records

**Files:**
- Modify: `crates/jetty-core/src/model.rs` (`TerminalInfo` fields; new `Launch`), `crates/jetty-core/src/lifecycle.rs` (`Effect`, `new_tab_with`, `split_with`, `reopen_closed`, `attach_window_with`, `arm_shell_integration`, `shell_mark`, `record_closed`, and `quit_all` switched to `record_closed`), `crates/jetty-core/src/lifecycle/windows.rs` (`attach_window_to_new` takes a `Launch`; test literal at the `attach_window_to_new` test), `crates/jetty-core/src/lifecycle/scratch.rs` (`toggle_scratch` spawns with `Launch::default()`, D9; test literal), `crates/jetty-core/src/session.rs` (`SessionRecord::last_command`), `crates/jetty-core/src/lib.rs`
- Modify (mechanical, to keep the tree building): `crates/jetty-persist/src/store.rs` (`RecordDto.last_command`), `crates/jetty-server/src/router.rs` (`apply`: `SpawnTerminal { id, cwd, launch: _ }`, plus a `TypeAtFirstPrompt` arm that logs at `debug` and drops it until Task 7; `attach` passes `Launch::default()` until Task 7), `crates/jetty-server/src/router/commands.rs` (`reopen_closed(ws, session.into(), false)`), `crates/jetty-server/src/view.rs` (test literal)

**Interfaces:**
- Consumes: Task 1's `CommandState`, `ShellMark`, `CommandEvent`.
- Produces:
  - `pub struct Launch { pub command: Vec<String>, pub env: Vec<(String, String)>, pub shell_integration: Option<bool>, pub profile: Option<String>, pub agent: Option<String> }` (`Clone, Debug, Default, PartialEq, Eq`). Empty `command` = the server's shell. `shell_integration: None` = the server's default.
  - `TerminalInfo` gains `pub command: CommandState`, `pub profile: Option<String>`, `pub agent: Option<String>` (the opaque adapter id the agent plan reads).
  - `Effect::SpawnTerminal { id, cwd, launch: Launch }`; new `Effect::TypeAtFirstPrompt { id: TerminalId, text: String }`.
  - `Model::new_tab_with(&mut self, ws: WorkspaceId, cwd: Option<String>, launch: Launch) -> Vec<Effect>`. `new_tab(ws, cwd)` keeps its signature and delegates with `Launch::default()`.
  - `Model::split_with(&mut self, ws: WorkspaceId, target: TerminalId, dir: SplitDir, cwd: Option<String>, launch: Launch) -> Vec<Effect>` uses `cwd` exactly as given. `split(ws, target, dir, <fallback cwd>)` keeps its current cwd rule (fixes plan: `live_cwd` and its preference order) and delegates.
  - `Model::attach_window_to_new(&mut self, w: WindowId, cwd: Option<String>, launch: Launch)` starts its tab with `new_tab_with` (D8). `Model::attach_window_with(&mut self, w: WindowId, now_unix: u64, launch: Launch)` uses `launch` only when it creates a workspace (a detached one is reattached as is). `attach_window(w, now_unix)` stays a wrapper with `Launch::default()`, so its 50-odd test callers don't change.
  - `toggle_scratch` spawns its first terminal with `Launch::default()` (D9).
  - `Model::reopen_closed(&mut self, ws: WorkspaceId, session: SessionId, rerun: bool) -> Vec<Effect>` appends `TypeAtFirstPrompt { id: <new terminal>, text }` when `rerun` and the record has a `last_command`. A scratch terminal's record reopens as a tab, like any other.
  - `Model::arm_shell_integration(&mut self, t: TerminalId, nonce: String)` and `Model::shell_mark(&mut self, t: TerminalId, mark: ShellMark, now_ms: u64, out: &mut Vec<CommandEvent>)`. Unknown terminals are ignored by both.
  - `SessionRecord { …, pub last_command: Option<String> }`, filled from `info.command.rerunnable()` (D3) in `record_closed`, the one helper behind `end_one`, `retire_if_empty` (a retired workspace's scratch terminal) and `quit_all`.

- [x] **Step 1: Write the failing tests** (in `lifecycle.rs`'s test module; `attach_window` + `active_terminal`-style setup exists in `reopen_closed_spawns_in_cwd_and_removes_record`). Feed marks through `shell_mark` with nonce `"n"` after `arm_shell_integration(t, "n")`:
  - `closing_a_running_trusted_command_records_it`: `A, CommandLine("tail -f log"), C`, then `close_terminal`. Assert `recently_closed()[0].last_command == Some("tail -f log")`.
  - `closing_an_idle_shell_records_no_command`: `A, CommandLine("ls"), C, D(Some(0)), A`, then close. Assert `last_command == None`.
  - `quit_all_records_running_commands`: two terminals, one running `"npm run dev"`. After `quit_all`, exactly one record has `Some("npm run dev")`.
  - `reopen_with_rerun_types_the_command_at_first_prompt`: close a terminal running `"tail -f log"`, then `reopen_closed(ws, sid, true)`. The effects contain a `SpawnTerminal { id: new, .. }` and `TypeAtFirstPrompt { id: new, text: "tail -f log" }` with the same `new`. With `rerun == false` there is no `TypeAtFirstPrompt`. A record without a command plus `rerun == true` also gives none.
  - `new_tab_with_carries_the_launch`: a launch with `command: ["claude"]` and `agent: Some("claude-code")`. The `SpawnTerminal` effect's `launch` equals it, and `terminal(id).agent == Some("claude-code")`.
  - `split_with_uses_the_given_cwd`: with `set_cwd(t, "/srv")`, `split_with(ws, t, Right, Some("/fixed"), Launch::default())` spawns with `cwd == Some("/fixed")`.
  - `attach_window_to_new_carries_the_launch` (in `lifecycle/windows.rs`): the new tab's `SpawnTerminal` has the given launch and `terminal(id).profile` matches. `attach_window_with` reattaching a detached workspace spawns nothing.
  - `scratch_records_its_running_command_and_reopens_as_a_tab` (in `lifecycle/scratch.rs`): `toggle_scratch` spawns with `launch == Launch::default()`. Arm the scratch terminal, run `"tail -f log"`, close it: its record has that `last_command`. `reopen_closed(ws, sid, true)` adds a tab (the workspace's `scratch` stays `None`) and gives `TypeAtFirstPrompt` for the new tab's terminal.
  - `retiring_a_workspace_records_its_scratch_command`: closing a workspace's last tab while its scratch runs `"npm run dev"` records that command.
  - `shell_mark_for_an_unknown_terminal_is_ignored`: no panic, and `out` is empty.
  - In `crates/jetty-persist/src/store.rs` tests: `last_command_round_trips_and_old_files_load`. Save a record with `last_command: Some("ssh host")` and load it back equal. Loading a hand-written version-1 file without the field gives `None`.
- [x] **Step 2: Run them and see them fail.** Run `cargo test -p jetty-core -p jetty-persist`. Expected: compile errors on the new names.
- [x] **Step 3: Implement** the Interfaces block. Update the existing tests that build or pattern-match `Effect::SpawnTerminal { id, cwd }` (`lifecycle.rs`, `lifecycle/scratch.rs`, `lifecycle/windows.rs`) to use `..` or `launch: Launch::default()`.
- [x] **Step 4: Run** `cargo test --workspace` (the server must still build and pass). Name the counts.
- [x] **Step 5: Commit** `feat(jetty-core): launches, per-terminal command state, last command in session records`, staging each file by path.

### Task 3: OSC 133/633 parsing in `jetty-term`

**Files:**
- Modify: `crates/jetty-term/Cargo.toml` (add `jetty-core.workspace = true`; an inward edge), `crates/jetty-term/src/osc.rs`, `crates/jetty-term/src/term.rs`, `crates/jetty-term/src/lib.rs`, `crates/jetty-term/src/tests.rs`, `crates/jetty-pty/src/spawn.rs` (the `TerminalSink::events` doc), `Cargo.lock`

**Interfaces:**
- Consumes: `jetty_core::{ShellMark, MarkKind, MAX_COMMAND_LEN}`.
- Produces: `TermEvent::Shell(ShellMark)`, appended to the `#[non_exhaustive]` enum. `OscScanner::scan` hands its callback a `pub(crate) enum OscEvent { Cwd(String), Shell(ShellMark) }`. `MAX_OSC_LEN` becomes `4 * MAX_COMMAND_LEN + 1024`. `parse_file_url`'s percent decoding is factored into `fn percent_decode(&[u8]) -> Option<Vec<u8>>` and reused for `cmdline_url`.

Parsing rules: split the payload on `;`.
- `133` or `633`, then `A|B|C|D`, then params. For `D`, a first param that parses as `i32` is the exit code. Params of the form `k=v` are collected: `jetty` is the nonce, and on `C` a `cmdline_url` emits `CommandLine(<decoded>)` (nonce as on the mark) **before** `CommandStart`.
- `633;E;<escaped>[;<nonce>]` unescapes `\\` and `\xHH`. Any other backslash sequence, invalid UTF-8, or more than `MAX_COMMAND_LEN` bytes after unescaping drops the mark.
- Other kinds (`133;P`, `133;L`, `633;P`, …) are ignored.

- [x] **Step 1: Write the failing tests** (in `src/tests.rs`, using its `term()` and `feed()` helpers; the OSC 7 tests show the pattern):
  - `osc133_marks_and_exit_codes`: feeding `"\x1b]133;A;jetty=n\x07\x1b]133;C;jetty=n\x1b\\\x1b]133;D;2;jetty=n\x07"` gives exactly `[Shell(PromptStart,n), Shell(CommandStart,n), Shell(CommandEnd{exit:Some(2)},n)]`.
  - `osc133_d_without_exit_and_unknown_kinds`: `"\x1b]133;D\x07"` gives `CommandEnd{exit:None}` with nonce `None`. `133;P;k=i`, `133;L` and `133;Z` give no `Shell` event.
  - `osc633_e_unescapes_and_carries_nonce`: payload `633;E;echo a\x3bb \\ c\x0a;n` (backslashes literal in the bytes) gives `CommandLine("echo a;b \\ c\n")` (one real backslash, one newline) with nonce `Some("n")`.
  - `osc633_e_bad_escape_is_dropped`: `633;E;bad\q;n` gives no event.
  - `osc133_c_cmdline_url_gives_untrusted_line_then_start`: `133;C;cmdline_url=git%20status` gives `[Shell(CommandLine("git status"),None), Shell(CommandStart,None)]`.
  - `osc633_e_split_across_feeds`: for every split point of the full `ESC ] 633;E;… ST` bytes, two `feed` calls give the same single event.
  - `long_command_line_up_to_cap_is_kept_and_over_cap_dropped`: `E` with `MAX_COMMAND_LEN` escaped `\x41` bytes (4× expansion) gives one event. `MAX_COMMAND_LEN + 1` gives none. A `133;A` fed right after either still parses.
  - `vscode_633_marks_alias_133`: `633;A` gives `PromptStart` and `633;D;0` gives `CommandEnd{exit:Some(0)}`.
- [x] **Step 2: Run them and see them fail.** Run `cargo test -p jetty-term`.
- [x] **Step 3: Implement** the rules in `osc.rs` and map `OscEvent` to `TermEvent` in `TermState::feed`. Update `TermEvent`'s rustdoc and the `TerminalSink::events` doc in `crates/jetty-pty/src/spawn.rs` ("title, working-directory, shell-mark or bell events").
- [x] **Step 4: Run** `cargo test --workspace`. Name the counts, and confirm the existing `osc7_*` tests are among the passes.
- [x] **Step 5: Commit** `feat(jetty-term): parse OSC 133/633 shell marks`.

### Task 4: Profiles and the shell integration setting in `jetty-config`

**Files:**
- Create: `crates/jetty-config/src/profiles.rs`
- Modify: `crates/jetty-config/src/settings.rs` (fields, defaults, validation), `crates/jetty-config/src/keys.rs` (factor the reserved-chord check into `pub(crate) fn check_reserved(chord: &Chord, what: &str) -> Result<(), ConfigError>`), `crates/jetty-config/src/lib.rs`

**Interfaces:**
- Produces (re-exported from `jetty_config`):
  - `struct Profile { pub name: String, pub command: Option<Vec<String>>, pub cwd: ProfileCwd, pub env: BTreeMap<String, String>, pub icon: Option<String>, pub shortcut: Option<String>, pub agent: Option<String> }`, with `#[serde(deny_unknown_fields)]`, `#[non_exhaustive]` and `Default`.
  - `enum ProfileCwd { Current, Fixed(String) }`, deserialized from a string: `"current"` gives `Current`; `"~"`, `"~/…"` and absolute paths give `Fixed`; anything else is an error.
  - `struct ShellIntegrationSettings { pub enabled: bool }` (default `true`).
  - `fn default_profiles() -> Vec<Profile>` (the two built-ins in Global Constraints).
  - `fn profile_bindings(profiles: &[Profile]) -> Result<Vec<(Chord, usize)>, ConfigError>` (the index into `profiles`).
  - `Settings` gains `pub profiles: Vec<Profile>` (default `default_profiles()`; a file list replaces it, D6), `pub default_profile: Option<String>`, `pub shell_integration: ShellIntegrationSettings`, and `pub fn default_profile_index(&self) -> usize`.

- [x] **Step 1: Write the failing tests** (in `profiles.rs` and `settings.rs`, using `settings.rs`'s `write()` helper):
  - `defaults_have_shell_and_claude_code_here`: names are `["Shell", "Claude Code here"]`. Shell has `command == None` and `cwd == Current`. Claude has `command == Some(vec!["claude"])` and `agent == Some("claude-code")`. `default_profile_index() == 0` and `shell_integration.enabled`.
  - `user_profiles_replace_the_defaults`: a file with one `[[profiles]]` (`name="Logs"`, `command=["tail","-f","/var/log/x"]`, `cwd="~/logs"`, `env={A="1"}`, `shortcut="ctrl+shift+l"`) loads exactly that profile, with `cwd == Fixed("~/logs")`.
  - `profile_validation_rejects` (each rejected by `load`): duplicate names; `name = ""`; `command = []`; `cwd = "relative/dir"`; env key `"A=B"`; env key `""`; `shortcut = "ctrl+l"`; `shortcut = "ctrl+shift+t"` (the `new_tab` chord); two profiles with the same shortcut; `default_profile = "Nope"`; `agent = "Bad Id!"`; `profiles = []`; an unknown key inside a profile.
  - `profile_bindings_resolve_chords_to_indexes`: a shortcut on the second profile gives `vec![(parse_chord("ctrl+shift+l")?, 1)]`.
  - `shortcut_clash_follows_overridden_actions`: with `[keys] new_tab = "ctrl+shift+y"`, a profile on `ctrl+shift+t` loads, and a profile on `ctrl+shift+y` fails with a message naming `new_tab`.
  - `shell_integration_can_be_turned_off`: `[shell_integration]\nenabled = false` loads with `enabled == false`.
- [x] **Step 2: Run them and see them fail.** Run `cargo test -p jetty-config`.
- [x] **Step 3: Implement.** Validation lives in `Settings::validate` and calls `profiles::validate(&self.profiles, &bindings, self.default_profile.as_deref())`.
- [x] **Step 4: Run** `cargo test -p jetty-config`, then `cargo test --workspace`. Name the counts.
- [x] **Step 5: Commit** `feat(jetty-config): profiles and the shell_integration setting`.

### Task 5: Wire changes (one `PROTO_VERSION` bump)

**Files:**
- Modify: `crates/jetty-protocol/src/messages.rs`, `crates/jetty-protocol/src/caps.rs`, `crates/jetty-protocol/src/lib.rs` (re-exports, version doc list), `crates/jetty-protocol/tests/golden.rs`, `crates/jetty-protocol/tests/external_construction.rs`
- Modify (mechanical): `crates/jetty-server/src/router/commands.rs` (pass `rerun` to `reopen_closed`; `Launch` falls through to the ignored arm until Task 7), `crates/jetty-server/src/view.rs` (`session_views` copies `last_command`), `crates/jetty-ui/src/app/commands.rs` (`ReopenClosed { session, rerun: false }`), and `Attach`'s new field (D8): `crates/jetty-server/src/listener.rs` (destructures `Attach { to, launch }`), `crates/jetty-server/src/client.rs` (`ClientLink` and `start` carry `launch: Option<LaunchSpec>` beside `attach`; the router ignores it until Task 7), `crates/jetty-ui/src/conn.rs` (sends `launch: None` until Task 8), `crates/jetty-server/tests/{common/mod.rs, security.rs}`, `tools/jetty-drainbench/src/main.rs` (`launch: None`)

**Interfaces:**
- Produces (all `#[non_exhaustive]`, with `Default` where shown):
  - `enum LaunchCwd { #[default] Default, FromTerminal(TerminalId), Path(String) }`
  - `struct LaunchSpec { pub profile: String, pub command: Vec<String>, pub cwd: LaunchCwd, pub env: Vec<(String, String)>, pub shell_integration: bool, pub agent: Option<String> }`
  - `enum LaunchPlace { #[default] NewTab, Split { term: TerminalId, dir: SplitDir } }`
  - `ClientMsg::Launch { spec: LaunchSpec, place: LaunchPlace }` (appended last)
  - `ClientMsg::Attach { to: AttachTo, launch: Option<LaunchSpec> }` (field appended, D8): the launch for the first tab when the attach creates a workspace (`AttachTo::NewWorkspace`, or `AttachTo::Default` with nothing detached); ignored otherwise. A `LaunchCwd::FromTerminal` in it is ignored (`NewWorkspace.cwd_from` says the folder).
  - `ClientMsg::ReopenClosed { session: SessionId, rerun: bool }` (field appended)
  - `SessionView { …, pub last_command: Option<String> }` (field appended)
  - Caps: `pub const MAX_ARGS: usize = 256`, `pub const MAX_ARG: usize = 4096` (bytes; applies to each command arg, env key and value, and `LaunchCwd::Path`), `pub const MAX_ENV: usize = 256`, `pub const MAX_AGENT_ID: usize = 64`, `pub const MAX_COMMAND: usize = jetty_core::MAX_COMMAND_LEN`. The profile name is ≤ `MAX_TITLE` chars. Any NUL is rejected, and so are empty env keys or keys containing `=`. The same checks apply to `Attach.launch` (one shared `check_launch_spec`). `validate_server_msg` caps each `ClosedSessions` entry's `last_command` at `MAX_COMMAND`.
  - `PROTO_VERSION` = main's + 1 at landing (5 expected; see Wire evolution). Its doc list gains "N: `ClientMsg::Launch`, `Attach.launch`, `ReopenClosed.rerun`, `SessionView.last_command`."

- [x] **Step 1: Write the failing tests.** Byte strings below assume `PROTO_VERSION` 5 and `Launch` = variant 29; re-derive both at landing (Wire evolution).
  - In `golden.rs`: rename `proto_version_is_<N-1>` to `proto_version_is_<N>`, and update the `Hello` bytes' version byte (`05`). Add `launch_and_reopen_are_pinned`. `ClientMsg::ReopenClosed { session: SessionId(8), rerun: true }` gives `"03 00 00 00 12 08 01"` (variant 18). A `ClientMsg::Launch` with an empty profile, empty command, `LaunchCwd::Default`, no env, `shell_integration: true`, no agent and `LaunchPlace::NewTab` gives `"08 00 00 00 1d 00 00 00 00 01 00 00"`. Move the last-variant pin in `client_messages_are_pinned` from `PromoteScratch` to `Launch`. The existing `Attach` pins (variant 22) gain a trailing `00` for `launch: None` (e.g. `"04 00 00 00 16 01 07 00"`); add one with `launch: Some(<the empty spec above>)`.
  - In `messages.rs`: add a `Launch` with every field set, a `Split` place, and an `Attach` with `launch: Some(..)`, to `client_msgs()`, so the existing round-trip test covers them.
  - In `caps.rs`: `launch_caps_reject_hostile_specs`. Each of these is rejected by `validate_client_msg`: 257 args; one arg of 4097 bytes; an arg containing `\0`; env key `"A=B"`; env key `""`; 257 env pairs; a profile of 257 chars; an agent of 65 bytes; `LaunchCwd::Path` containing `\0`. A spec at every limit is accepted. The same hostile spec inside `Attach.launch` is rejected too. Also `closed_session_command_is_capped` for `validate_server_msg`.
  - In `external_construction.rs`: build a `LaunchSpec` from outside the crate (`Default` plus field assignment), as `jetty-ui` will.
- [x] **Step 2: Run them and see them fail.** Run `cargo test -p jetty-protocol`.
- [x] **Step 3: Implement**, plus the mechanical server and ui edits listed under Files.
- [x] **Step 4: Run** `cargo test --workspace`. Name the counts.
- [x] **Step 5: Commit** `feat(jetty-protocol): Launch, launch on Attach, re-run on reopen and last command (protocol N)`, with N the number taken.

### Task 6: Shell integration scripts and injection (`jetty-pty`, `jetty-platform`)

**Files:**
- Create: `crates/jetty-pty/src/integration.rs`, the four scripts under `crates/jetty-pty/shell-integration/` (Files table), `crates/jetty-pty/tests/common/mod.rs` (move `TestSink`, `Harness`, `start`, `start_sized`, `screen`, `wait_until` there from `tests/pty.rs`, adding `start_spec(spec: SpawnSpec) -> Harness`; the fixes plan adds tests to `tests/pty.rs`, so move whatever helpers it holds at rebase), `crates/jetty-pty/tests/shell_integration.rs`
- Create (also): `crates/jetty-platform/src/random.rs`
- Modify: `crates/jetty-pty/Cargo.toml` (dev-dependency `tempfile.workspace = true`), `crates/jetty-pty/src/lib.rs`, `crates/jetty-pty/tests/pty.rs` (use `common`), `crates/jetty-platform/src/lib.rs`, root `Cargo.toml` (add `"rand"` to rustix's features), `Cargo.lock`

**Interfaces:**
- Produces:
  - `jetty_platform::random_nonce() -> Result<String, PlatformError>`: 16 bytes from the OS RNG, as 32 lowercase hex chars. First check that rustix's `rand::getrandom` exists in the pinned version. If not, use `std::fs::read` of `/dev/urandom` and say so in the commit.
  - `jetty_pty::ShellKind { Bash, Zsh, Fish }` with `fn detect(program: &str) -> Option<ShellKind>`: compares the basename with a leading `-` stripped, exactly `bash`, `zsh` or `fish`.
  - `jetty_pty::IntegrationDir` (wraps a `PathBuf`; `fn path(&self) -> &Path`) and `fn install_shell_integration(dir: &Path) -> Result<IntegrationDir, PtyError>`. It writes the `include_str!`-embedded scripts with directories 0700 and files 0600 (`jetty_platform::create_private_dir_all` / `create_private_file`), each written to a temporary file and renamed. It overwrites whatever is there, so an upgraded server never serves old scripts.
  - `fn prepare_shell(spec: &mut SpawnSpec, dir: Option<&IntegrationDir>, nonce: Option<&str>, inject: bool, base_env: &dyn Fn(&str) -> Option<String>) -> Injected`. It always appends `JETTY_SHELL_INTEGRATION_NONCE` and `JETTY_SHELL_INTEGRATION_DIR` when available, replacing any same-named entries already in `spec.env`. When `inject`, a `dir` exists, the shell is detected and its args are safe, it rewrites the shell for injection. `base_env` reads the server's own environment (injected for tests).
    - **bash:** args ⊆ {`-l`, `--login`, `-i`}. Becomes `[prog, "--rcfile", <dir>/bash/jetty.bash]`, plus `JETTY_BASH_INJECT=1`, plus `JETTY_BASH_LOGIN=1` if `-l`/`--login` was given.
    - **zsh:** args ⊆ {`-l`, `--login`, `-i`}. Sets `ZDOTDIR=<dir>/zsh`, and `JETTY_ZSH_ZDOTDIR=<original>` only if `ZDOTDIR` was set (in `spec.env`, else `base_env`).
    - **fish:** args ⊆ {`-l`, `--login`, `-i`}. Sets `XDG_DATA_DIRS=<dir>/fish:<original or "/usr/local/share:/usr/share">` and `JETTY_FISH_XDG_DATA_DIR=<dir>/fish`, plus `JETTY_FISH_XDG_DATA_DIRS_UNSET=1` when it was unset.
  - `enum Injected { Yes(ShellKind), No }`.
  - `fn wrap_in_shell(shell: &[String], command: &[String]) -> Vec<String>` (D2). For bash, zsh and sh: `[shell[0], "-l", "-c", "exec \"$@\"", "jetty", command…]`. For fish: `[shell[0], "-l", "-c", "exec $argv", command…]`. For an unknown shell, `command` unchanged.

Script requirements (the tests below check them; write the scripts against these, not against another terminal's script):
- **Every script:** does nothing unless interactive and `JETTY_SHELL_INTEGRATION_NONCE` is set. Guards against loading twice. Copies the nonce to a shell variable and unexports the env var. Emits exactly the Global Constraints marks: `D` only after a `C`; `E` then `C` before each command; OSC 7 and `A` at each prompt. Prints nothing else, and never fails under `set -u`. Leaves `$?` as the user's prompt would see it. Chains the user's hooks instead of replacing them. Requires bash ≥ 4.4: an older bash returns early, unmarked.
- **bash:** if `JETTY_BASH_INJECT`, source what bash would have read (`~/.bashrc`; with `JETTY_BASH_LOGIN`, `/etc/profile` then the first of `~/.bash_profile`, `~/.bash_login`, `~/.profile`). On the owner's Arch-based system, `/etc/bash.bashrc` already ran before `--rcfile` (observed while writing this plan), so the script doesn't source it again. Then unset the inject variables. If `bash-preexec` is loaded, use its `preexec_functions`/`precmd_functions`. Otherwise chain an existing `DEBUG` trap, and prepend to `PROMPT_COMMAND` (string or array) so the hook sees the real `$?`. Take the command text from `history 1`, but only when the history number changed since the last prompt (`HISTCONTROL=ignorespace`/`ignoredups`); otherwise emit no `E`.
- **zsh:** `.zshenv` restores `ZDOTDIR` (from `JETTY_ZSH_ZDOTDIR`, else unsets it), unsets `JETTY_ZSH_ZDOTDIR`, sources the user's `.zshenv` from the restored location, and, if interactive, loads `jetty-integration.zsh`. That file registers `precmd`/`preexec` with `add-zsh-hook` in the first `precmd`, so hooks added by `.zshrc` frameworks run before it. The command text is `preexec`'s `$1`.
- **fish:** always (even when not interactive) remove `JETTY_FISH_XDG_DATA_DIR` from `XDG_DATA_DIRS`, erasing the variable if `JETTY_FISH_XDG_DATA_DIRS_UNSET`. Then, if interactive, hook `fish_prompt`, `fish_preexec` (text is `$argv[1]`), `fish_postexec` (`$status`) and `--on-variable PWD`. Fish ≥ 4 emits its own un-nonced 133 marks and possibly OSC 7. The script still emits all of its own (the core ignores un-nonced marks once authenticated).
- **Manual snippet:** each script's header has a comment with the one line that loads it from the user's rc file: `source "$JETTY_SHELL_INTEGRATION_DIR/<path>"` guarded by `[ -n "$JETTY_SHELL_INTEGRATION_DIR" ]` (fish: `set -q JETTY_SHELL_INTEGRATION_DIR; and source …`).

- [x] **Step 1: Write the failing unit tests** (in `integration.rs`, with a fake `base_env`):
  - `detect_shell_kinds`: `/usr/bin/bash` → Bash, `-zsh` → Zsh, `fish` → Fish; `bash5`, `/bin/sh`, `nu` → `None`.
  - `prepare_injects_bash_rcfile`: shell `["/bin/bash"]` becomes `["/bin/bash","--rcfile","<dir>/bash/jetty.bash"]`; env has `JETTY_BASH_INJECT=1`, the nonce and the dir.
  - `prepare_maps_bash_login_flag`: `["/bin/bash","-l"]` becomes the same argv plus `JETTY_BASH_LOGIN=1`.
  - `prepare_skips_unsafe_args`: `["bash","-c","x"]`, `["bash","--norc"]`, `["zsh","-f"]`, `["fish","--no-config"]` keep their argv and give `Injected::No`, and the nonce and dir are still set.
  - `prepare_zsh_sets_zdotdir_and_remembers_the_original`: with base `ZDOTDIR=/h/.zsh`, `JETTY_ZSH_ZDOTDIR=/h/.zsh`; without it, there's no `JETTY_ZSH_ZDOTDIR`.
  - `prepare_fish_prepends_the_data_dir`: with it unset, `"<dir>/fish:/usr/local/share:/usr/share"` plus the UNSET flag; with `"/a:/b"`, `"<dir>/fish:/a:/b"`.
  - `inject_false_sets_only_the_nonce_and_dir`.
  - `profile_env_cannot_override_integration_vars`: `spec.env` holding `JETTY_SHELL_INTEGRATION_NONCE=evil` ends with exactly one entry for that key, the real nonce.
  - `install_writes_every_script_privately`: every script exists; the top dir is mode 0700; reinstalling over a modified file restores it.
  - `wrap_in_shell_passes_args_positionally`: `(["/usr/bin/fish"], ["claude","--x y"])` gives `["/usr/bin/fish","-l","-c","exec $argv","claude","--x y"]`; bash gives `["/bin/bash","-l","-c","exec \"$@\"","jetty","claude","--x y"]`; `["nu"]` gives the command unchanged.
  - In `jetty-platform`: `random_nonce_is_32_hex_and_varies` (two calls differ, both match `^[0-9a-f]{32}$`).
- [x] **Step 2: Write the failing real-shell tests** in `tests/shell_integration.rs`. Each test has a temporary `HOME` and `XDG_CONFIG_HOME`, has `ZDOTDIR` and `XDG_DATA_DIRS` removed from the spec env, installs into a tempdir, calls `prepare_shell`, starts with `start_spec`, and collects `TermEvent::Shell` from `TestSink`. A missing `bash`, `zsh` or `fish` fails the test with a message naming it (they are required dev tools).
  - `bash_reports_commands_exit_codes_and_cwd`: type `cd "<tmp>/a b/é%;"` then `false`. The events include `CommandLine("false")` with the nonce, `CommandStart`, `CommandEnd{exit:Some(1)}`, `PromptStart`, and `TermEvent::Cwd` equal to that path.
  - `bash_keeps_user_prompt_command_and_status`: `.bashrc` sets `PROMPT_COMMAND='echo PC-RAN'`, `PS1='[$?]\$ '` and `alias jj='echo RC-OK'`. After `jj` then `false`, the screen shows `RC-OK`, `PC-RAN` and `[1]$`.
  - `bash_ignorespace_never_reports_the_previous_command`: `HISTCONTROL=ignorespace`. Run `echo a`, then ` echo b`. The second command's `CommandLine` is never `"echo a"`.
  - `bash_children_do_not_inherit_the_nonce`: `env | grep -c JETTY_SHELL_INTEGRATION_NONCE` prints `0`.
  - `zsh_reports_commands_and_restores_zdotdir`: `.zshrc` defines an alias that works. `print -r -- ${ZDOTDIR-unset}` prints `unset`, and `false` gives `CommandEnd{exit:Some(1)}` with the nonce.
  - `fish_reports_commands_and_restores_xdg_data_dirs`: `set -q XDG_DATA_DIRS; echo $status` prints `1`; `false` gives an authentic `CommandLine("false")` and `CommandEnd{exit:Some(1)}`.
  - `integration_off_leaves_bash_untouched`: with `inject = false`, bash starts, the alias from `.bashrc` works, and no `Shell` event carries the nonce.
- [x] **Step 3: Run both sets and see them fail.** Run `cargo test -p jetty-pty -p jetty-platform`.
- [x] **Step 4: Implement** `integration.rs`, `random.rs` and the scripts.
- [x] **Step 5: Run** `cargo test -p jetty-pty -p jetty-platform` three times in a row (shell startup timing; a failure that comes and goes gets an issue, per the landing rules). Name the counts.
- [x] **Step 6: Commit** `feat(jetty-pty): shell integration scripts for bash, zsh and fish, auto-injected`, and in the commit body justify the rustix feature (or the `/dev/urandom` choice).

### Task 7: Server wiring: launches, injection, marks, re-run

**Files:**
- Modify: `crates/jetty-server/src/lib.rs` (`ServerConfig`), `crates/jetty-server/src/router.rs` (`RouterMsg::TermExited(t, code)`, `spawn`, `apply`, `attach`; one-line calls into `router/launch.rs`), `crates/jetty-server/src/router/commands.rs` (`Launch` arm, `TermEvent::Shell` arm), `crates/jetty-server/src/router/windows.rs` (`next_wake` also waits for the earliest re-run deadline), `crates/jetty-server/src/damage.rs` (sends `TermExited(t, code)`; `exited` already receives `code`), `crates/jetty-server/src/view.rs`, `crates/jetty-server/tests/common/mod.rs` (new config fields; `TestServer::start_with_config` stays the way to vary them; attach options gain `launch`), `apps/server/src/main.rs`, `tools/jetty-drainbench/src/main.rs`
- Create: `crates/jetty-server/src/router/launch.rs` (`launch_of`, pending re-runs, quick-exit tracking, `on_command_event`), `crates/jetty-server/tests/shell_integration.rs`

**Interfaces:**
- Consumes: Tasks 2, 3, 5 and 6.
- Produces:
  - `ServerConfig` gains `pub integration_dir: Option<jetty_pty::IntegrationDir>`, `pub shell_integration: bool` (the default for launches that don't say: an `Attach` without `launch`, legacy `NewTab`/`Split`, the scratch terminal, reopen), and `pub rerun_prompt_timeout: Duration`.
  - `apps/server` installs into `runtime_dir()?.join("shell-integration")`. On error it logs a warning and passes `None`. It reads `settings.shell_integration.enabled`.
  - `Router::on_command_event(&mut self, t: TerminalId, ev: &CommandEvent)`: the single place command events land. Its rustdoc says the agent plan hooks its status engine here. In this plan it only fires a pending re-run on `Prompt`.
  - Router state: `pending_input: HashMap<TerminalId, PendingInput { text: String, deadline: Instant }>`, plus `started: HashMap<TerminalId, (Instant, String)>` for launched commands (the quick-exit notice).

Behaviour:
- **Spawning** (`spawn(id, cwd, launch)`):
  - An empty `launch.command` takes the shell path with its fallbacks. The router generates a nonce with `random_nonce()` (on error: log, no nonce), calls `prepare_shell(spec, dir, nonce, launch.shell_integration.unwrap_or(cfg.shell_integration), &|k| std::env::var(k).ok())`, then `model.arm_shell_integration(id, nonce)`.
  - A non-empty command becomes `spec.shell = wrap_in_shell(&self.shell, &launch.command)` with `spec.env = launch.env`, gets no nonce, and is recorded in `started`.
- **`Attach { to, launch: Some(spec) }` (D8):** `attach` passes `launch_of(spec)` to `attach_window_to_new` (`NewWorkspace`) or `attach_window_with` (`Default`); `None` gives `Launch::default()`. `cwd_from` keeps choosing the folder.
- **Scratch terminal (D9):** `ToggleScratch` is unchanged; its spawn arrives as `SpawnTerminal { launch: Launch::default(), .. }` and takes the shell path below, nonce included.
- **`ClientMsg::Launch { spec, place }`:** `fn launch_of(spec: &LaunchSpec) -> jetty_core::Launch` in `router/launch.rs` maps `command`, `env` and `agent` as-is, `profile` to `None` when empty, and `shell_integration` to `Some(flag)`. cwd is `FromTerminal(t)` → `known_cwd(t)`, `Path(p)` → `Some(p)`, `Default` → `None`. `NewTab` → `new_tab_with`. `Split { term, dir }` (only if the client owns `term`) → `split_with`.
- **`TermEvent::Shell(mark)`** → `model.shell_mark(t, mark, now_ms(), &mut scratch)`, then `on_command_event` for each event. `now_ms()` is Unix milliseconds, like `now_unix()`.
- **`Effect::TypeAtFirstPrompt`** → `pending_input`. On `Prompt`, write `rerun_input(text, modes().bracketed_paste)` with `TerminalIo::write`. The router wakes at the earliest deadline (`next_wake`), drops expired entries and sends `Notice { text: "Did not re-run `<cmd>`: the shell showed no prompt within 5 s (is shell integration off?)" }` to the client whose workspace holds the terminal. Entries for ended terminals are removed.
- **`TermExited(t, code)`:** if `t` is in `started`, less than 2 s ago, with `code != Some(0)`, send to the client whose workspace holds `t` (each window is its own client process, ADR-0014) `Notice { text: "`<command>` (profile <name>) exited with status <code> right after starting. Check its command in config.toml." }`.

- [x] **Step 1: Write the failing tests** in `tests/shell_integration.rs`. Every test that starts `bash` keeps the owner's dotfiles out with `common::HomeSpawner { home: <tempdir> }`. It's a `TerminalSpawner` that pushes `HOME=<tempdir>` onto `spec.env` and delegates to `PtySpawner`, the same wrapping pattern as `RejectingSpawner` in `tests/shell.rs`. Don't call `std::env::set_var`: it's `unsafe` in edition 2024, and tests run in parallel. Use the default `/bin/sh` config unless stated; `/bin/sh` gets the nonce env too, so `printf` can emit authentic marks: `printf '\033]133;C;jetty=%s\033\\' "$JETTY_SHELL_INTEGRATION_NONCE"`. Base them on `lifecycle.rs::reopen_closed_starts_in_cwd` for the attach, close and `closed` plumbing.
  - `marks_from_the_shell_are_recorded_at_close`: emit `A`, `E "sleep 30"`, `C`, then `CloseTerminal`. The `ClosedSessions` entry has `last_command == Some("sleep 30")`.
  - `marks_without_the_nonce_are_not_rerunnable`: the same with `jetty=wrong`, giving `last_command == None`.
  - `reopen_with_rerun_types_the_command_after_the_first_prompt`: config `shell = ["bash"]`, `integration_dir` installed into a tempdir, `spawner: HomeSpawner`. Run `echo RERUN-$((40+2)); sleep 30`, close, then `ReopenClosed { rerun: true }`. The new terminal's screen shows `RERUN-42`.
  - `reopen_without_rerun_runs_nothing`: the same record with `rerun: false`. After 1 s the screen has no `RERUN-42`.
  - `rerun_is_dropped_with_a_notice_when_no_prompt_arrives`: `/bin/sh` (no `A` at its prompt), `rerun_prompt_timeout = 200 ms`, a record made with `printf` marks. Reopen with re-run gives a `Notice` starting `Did not re-run`, and the command's output never appears.
  - `launch_starts_the_profile_command_with_env_and_cwd`: `Launch { command: ["sh","-c","echo P=$PROF; pwd; sleep 30"], env: [("PROF","yes")], cwd: Path(<tmp>), place: NewTab }` gives a new tab whose screen shows `P=yes` and `<tmp>`.
  - `launch_split_places_the_terminal_and_uses_the_given_cwd`: `place: Split { term, dir: Down }` gives the tab with two leaves, and the new one prints `<tmp>`.
  - `launch_of_a_missing_program_reports_and_ends_the_terminal`: `command: ["/nonexistent/prog"]` gives a `Notice` containing `/nonexistent/prog` and `exited with status`, and the tab is gone.
  - `integration_setting_off_sets_no_injection_env`: config `shell = ["bash"]`, `shell_integration = false`. `echo ${JETTY_BASH_INJECT-none}` prints `none`.
  - `new_window_attach_starts_the_launched_profile` (D8): a second client attaches with `AttachTo::NewWorkspace { cwd_from: None }` and `launch: Some(<sh -c 'echo NW=$PROF; sleep 30' with PROF=yes>)`. Its first tab shows `NW=yes`. The same attach with `launch: None` starts the shell.
  - `scratch_terminal_gets_the_nonce_and_records_its_command` (D9): `ToggleScratch`, then `printf` marks for `"sleep 30"` in the scratch terminal, then `CloseTerminal` on it. The `ClosedSessions` entry has `last_command == Some("sleep 30")`.
  - In `view.rs`: `session_views_carry_the_last_command`.
- [x] **Step 2: Run them and see them fail.** Run `cargo test -p jetty-server --test shell_integration`.
- [x] **Step 3: Implement** the Behaviour list, the `apps/server` install, and the new fields in the drainbench and test harness configs (drainbench: `integration_dir: None`, `shell_integration: false`).
- [x] **Step 4: Run** `cargo test --workspace` twice. Name the counts. Run `cargo run -p jetty-drainbench --release -- <100 MB file>` on this branch and at `git merge-base main HEAD`, interleaved, three runs each, and paste both medians into the commit body. A regression over 10% needs a justification there (standards §3).
- [x] **Step 5: Commit** `feat(jetty-server): profile launches, shell integration injection, command tracking and re-run`.

### Task 8: Client: profiles in the UI, re-run dialog

**Files:**
- Create: `crates/jetty-ui/src/profiles.rs`
- Modify: `crates/jetty-ui/src/lib.rs`, `crates/jetty-ui/src/menus.rs` (`Command::NewTabWith(usize)`, a File → "New Tab with Profile ▸" submenu, `MenuContext` gains `profiles: &'a [Profile]` and `profile_bindings: &'a [(Chord, usize)]`), `crates/jetty-ui/src/tabs.rs` (a `▾` button after `+` opening a profile list: icon, name, shortcut label; `tab_bar(ui, tabs, active, style, tab_rects)` gains the profiles and their labels, and the button stays out of `tab_rects`, which tab drags hit-test), `crates/jetty-ui/src/input_router.rs` (`Routed::Profile(usize)`; `route` gains `profile_bindings: &[(Chord, usize)]`, checked after action bindings), `crates/jetty-ui/src/app.rs` (`profile_bindings` field rebuilt with `bindings` on reload; `home: Option<String>` from `HOME` at construction; `Dialog::Rerun { session: SessionId, command: String, label: String }` beside `Confirm`/`Rename`/`Palette`; the default profile's `LaunchSpec` handed to the connection for `Attach`, D8), `crates/jetty-ui/src/conn.rs` (`Connection::new` and `connect_or_start_at` take `launch: Option<LaunchSpec>` beside `attach` and send it in `Attach`), `crates/jetty-ui/src/app/commands.rs`, `apps/client/src/main.rs` (`palette_sources: vec![Box::new(ProfileSource)]`)

**Interfaces:**
- Consumes: `jetty_config::{Profile, ProfileCwd, profile_bindings}`, `Settings::default_profile_index`, `jetty_protocol::{LaunchSpec, LaunchCwd, LaunchPlace}`, and the palette's `PaletteSource`/`PaletteContext { settings, bindings }`/`PaletteTarget::Command`.
- Produces:
  - `pub fn launch_spec(profile: &Profile, focused: Option<TerminalId>, home: Option<&str>, shell_integration: bool) -> LaunchSpec`.
  - `Command::NewTabWith(usize)`.
  - `pub struct ProfileSource` in `profiles.rs`, implementing `PaletteSource`: one entry per `cx.settings.profiles` entry, label `"New Tab: <name>"`, keywords `"profile <name>"`, shortcut label from `profile_bindings(&cx.settings.profiles)`, target `PaletteTarget::Command(Command::NewTabWith(i))`. `apps/client` registers it in `AppOptions::palette_sources` (the composition root; built-in actions stay first).
  - `pub(super) fn reopen_request(s: &SessionView) -> Reopen` with `enum Reopen { Ask { command: String }, Send(ClientMsg) }`.
  - `pub(super) fn rerun_choice(session: SessionId, run: bool) -> ClientMsg`.
- Behaviour:
  - `Command::NewTab` and `Command::Split(t, dir)` now send `ClientMsg::Launch` with the default profile. A split uses `LaunchCwd::FromTerminal(t)` when that profile's cwd is `Current`. `NewTabWith(i)` uses profile `i`.
  - Every connection's `Attach` carries the default profile's `LaunchSpec` (`focused: None`), so a New Window (`--new-workspace`) or a first window that creates a workspace starts that profile (D8). `Command::NewWindow` itself is unchanged: the new client process resolves the profile from its own settings.
  - The scratch terminal stays the shell (D9): `ToggleScratch` is unchanged.
  - `Command::ReopenClosed` goes through `reopen_request`. `Ask` opens `Dialog::Rerun`: the full command in a monospace, wrapped, scrollable label, and the buttons "Reopen and Run", "Just Reopen" and "Cancel" (Escape = Cancel).

- [x] **Step 1: Write the failing tests:**
  - `profiles.rs`, `launch_spec_resolves_cwd_and_home`: `Current` with focused `Some(t)` → `FromTerminal(t)`; `Current` with `None` → `Default`; `Fixed("~/logs")` with home `/home/u` → `Path("/home/u/logs")`; `Fixed("~")` → `Path("/home/u")`; `Fixed("~/x")` with no home → `Default`; `Fixed("/srv")` → `Path("/srv")`; `command: None` → empty vec; the env map comes out as sorted pairs; the integration flag, agent and name pass through.
  - `profiles.rs`, `profile_source_lists_each_profile_as_new_tab`: with the built-ins and a shortcut on profile 1, `ProfileSource.entries` gives `"New Tab: Shell"` → `Command(NewTabWith(0))` and `"New Tab: Claude Code here"` → `Command(NewTabWith(1))` with that shortcut's label; a `Palette` built from `ActionSource` plus it finds the second by the query `"claude"`.
  - `conn.rs`, next to the existing attach tests: `attach_carries_the_launch`: the second message sent is `Attach { to, launch }` with the launch given to `Connection::new`.
  - `input_router.rs`, `profile_shortcut_routes_to_profile`: default bindings plus `[(ctrl+shift+l, 1)]`. Ctrl+Shift+L routes to `Routed::Profile(1)`, Ctrl+Shift+T still routes to `Routed::Action(NewTab)`, and the following `Text` event is suppressed (as `route_key` does for actions).
  - `app/commands.rs` (next to `quit_all_always_asks_first`):
    - `reopen_with_a_last_command_asks_before_rerunning`: a `SessionView` with `last_command: Some("tail -f log")` gives `Reopen::Ask`; without one, `Send(ReopenClosed { rerun: false })`.
    - `rerun_dialog_buttons_send_the_choice`: `rerun_choice(s, true)` gives `rerun: true`, and `false` gives `false`.
    - `rerun_dialog_shows_the_whole_command`: the dialog label for a 3-line, 2,000-char command contains it unchanged (no truncation).
- [x] **Step 2: Run them and see them fail.** Run `cargo test -p jetty-ui`.
- [x] **Step 3: Implement.**
- [x] **Step 4: Run** `cargo test --workspace`. Name the counts. Then, in a graphical session, run `cargo run -p jetty-client-app -- --screenshot <scratch>/menu.png 1500` with the dropdown open. Use `--debug-action` if an action can open it; otherwise check by hand and say so. Check the `✳` glyph renders, and switch the default to `*` if it doesn't.
- [x] **Step 5: Commit** `feat(jetty-ui): profiles in the new-tab dropdown, File menu, command palette, shortcuts and new windows; ask before re-running`.

### Task 9: Docs, ADR, gates, issues (closing)

**Files:**
- Create: `docs/user/shell-integration.md` (no home for user docs exists yet; this creates `docs/user/`), `docs/adr/NNNN-shell-integration-and-profiles.md` (next free number at landing: 0015 on main at 6b8274d; the fixes plan may take it first)
- Modify: this plan (gate results), `docs/engineering/standards.md` only if a rule changed

- [x] **Step 1: Rebase first** (specs-and-plans rule: before the closing task). Then look for other plans that touched `messages.rs`, `golden.rs`, `lifecycle.rs`, `lifecycle/*.rs`, `router*.rs`, `router/*.rs`, `listener.rs`, `client.rs`, `conn.rs`, `osc.rs`, `menus.rs` or `settings.rs`, and re-read both sides; re-derive `PROTO_VERSION` and the variant numbers (Wire evolution). Rebuild and run `scripts/check.sh`. Name the counts.
- [x] **Step 2: Write `docs/user/shell-integration.md`:** what is injected and how (one paragraph per shell), how to turn it off (`[shell_integration] enabled = false`), the manual one-liners from the script headers, and what "re-run" offers and why only for commands from Jetty's scripts.
- [x] **Step 3: Write the ADR:** auto-injection without dotfile edits; nonce-authenticated marks; client-resolved profiles (D1 as decided, including the launch on `Attach`, D8); `last_command` = the running command (D3 as decided). Include the alternatives and the evidence that would make each wrong.
- [ ] **Step 4: Latency gate** (standards §3: this plan touches term, pty, server, protocol and ui). Read `scripts/perf-latency.sh`'s header for the shell-command form of `LATENCY_TARGET`, and run it against the release client with `REFRESH_HZ` set to the monitor's rate. If that form can't launch Jetty, record NOT RUN here with the reason and link #3. Record the drainbench medians from Task 7 here too.
- [ ] **Step 5: File issues:** re-run without shell integration (D7, if deferred); a reopened session doesn't use its profile or agent; the remaining §7.9 settings from #18 that this plan doesn't cover. Comment on #29 that its re-run item is done (with the sha after landing) and its other items are elsewhere. Label each issue per the tracker rules.
- [x] **Step 6: Commit** `docs: shell integration user guide and ADR`. Then land with `scripts/land.sh` and report the `land: LANDED <sha>` line.

## Results (as of 2026-12-06)

Twenty-three commits on main a523b3e (rebased after the fixes plan landed): twelve for Tasks 1 to 8, two for Task 9, eight from the final review's fix wave and this results update. Every commit passes `cargo check --workspace --all-targets`.

**Gates.** After the fix wave: `scripts/check.sh` exit 0 (fmt, clippy `-D warnings`, `cargo test --workspace`, `cargo deny`): Passed 720, Failed 0, Ignored 6. `cargo test -p jetty-pty --test shell_integration`: Passed 17, Failed 0, three runs; `cargo test -p jetty-server --test shell_integration`: Passed 16, Failed 0, three runs. Before it (Task 9): Passed 705, Failed 0, Ignored 6, twice. The #12 flake (`large_paste_into_flooding_program_does_not_deadlock`) failed all session under load (load average 15 to 29), so Tasks 1 to 8 ran with it skipped (R6); it passed unskipped in both rebased runs and in the fix wave's gate. `PROTO_VERSION` 5, `ClientMsg::Launch` = 29 (0x1d) (R13).

**Latency gate: NOT RUN.** `scripts/perf-latency.sh` runs the probe against a shell command in `LATENCY_TARGET`, which needs a release client with a profile that runs `cat > /dev/null`, no cursor blink, and an isolated server. The probe also opens a screen-share dialog that needs approval and types into the focused window, so it can't run unattended on the owner's live session (Wayland, 120 Hz panel; load average 13.8 on 32 cores at the time of writing). Run it with `REFRESH_HZ=120` and link the result on #3. The change adds no work to the PTY read path: marks ride the existing per-batch events.

**Drainbench.** 100 MB base64 file, three interleaved runs of five each, base = merge-base a523b3e (a temporary detached worktree, removed afterwards), branch = this branch at 15b5ac7. Re-run after the rebase, load average 11 to 14 on 32 cores (not quiet: the bar was about 4; the builds beforehand and other sessions contributed):

| run | base median | branch median |
|---|---|---|
| 1 | 1817.0 ms | 1785.4 ms |
| 2 | 1809.9 ms | 1757.2 ms |
| 3 | 1827.6 ms | 1725.4 ms |

The branch was 1.7% to 5.6% faster in every pair; no regression, and well under the 10% bar. The earlier Task 7 run (before the rebase, load average 20 to 23, medians 6573.7 ms base and 6950.3 ms branch, +5.7%) was inconclusive. No read-path code changed: marks ride the existing per-batch events, and the bench's `cat` emits none. A run under load below 4 is still worth doing (draft issue).

**Deviations and rulings that changed the plan.**
- R2: a profile's `env` applies on both spawn paths (shell and command), before the integration variables and `TERM`/`COLORTERM`.
- R3: the no-prompt notice shows the configured timeout, not a literal "5 s".
- R7: the fish real-shell test compares `XDG_DATA_DIRS` with a fish started without integration instead of asserting "unset", because a vendor file on the test machine sets it in every fish.
- R8 and fix round 1: bash unexports the nonce before sourcing the user's startup files, and the bash script survives shared history, `bind -x` and `set -e` (each with a failing-then-passing real-shell test).
- R9: on `Attach` with a launch, `LaunchCwd::Path` is the first tab's folder. `attach_window_with` gained a `cwd` parameter, which D8 did not name.
- R10: `integration_setting_off_sets_no_injection_env` checks `__jetty_loaded` on and off. The brief's `JETTY_BASH_INJECT` probe can never fail, because the script unsets it.
- R11: a broken first-tab profile keeps its window: the router opens a default shell tab so the notice is visible, instead of closing the window.
- R12: the built-in `Claude Code here` icon is `*`, not `✳`: the chrome font has no glyph for it (a font-coverage test pins this). Global Constraints now says so.
- R13: protocol 5 and variant 29 (the fixes plan took 4 and 28). The rebase adopted the fixes plan's `Cwd` enum and `known_cwd` preference.
- R15, R16: the `known_cwd` hunk was folded into the commit that needs it so every commit builds. The re-run write in `on_command_event` stays outside `guarded()` (flag reads and an unbounded send).
- R17 (final review, critical): a re-run is typed once the terminal turns bracketed paste on after the first prompt, or 150 ms after it, not at the prompt mark. bash and zsh send that mark before readline or zle take the tty, so a command over 4095 bytes ran as a truncated prefix and a multi-line command ran line by line. The re-run logic moved to `router/rerun.rs`; a prompt that arrives after the deadline now gets the notice too.
- R18: `last_command` is recorded only when Jetty ended the terminal (close, Quit and End Everything, a retired scratch terminal). A shell that exits on its own records none, so typing `exit` is no longer offered for re-run.
- R19: profile validation enforces the launch caps (256 arguments, 256 env pairs, 4096 bytes per argument, env name, value and `cwd`, no NUL), so a profile that loads never breaks the handshake; the numbers are repeated in `jetty-config` (a leaf crate) and pinned equal in `jetty-ui`. The listener logs an invalid `Attach` at warn.
- Final fix wave, also: zsh skips E under `hist_ignore_space` and fish for a leading space; zsh takes the nonce out of the environment before the user's `.zshenv` and keeps it unexported under `allexport`; a loaded `last_command` that core would not keep is dropped, not sent to clients; protocol rustdoc for `SessionView.last_command` and `LaunchSpec.profile`; the user guide and ADR corrected where they contradicted the code, with bash `ignoredups`/`ignoreboth` documented as a known limit.

**Tests beyond the brief.** jetty-config: name over 64 and icon over 4 characters rejected. jetty-pty: two real-shell tests (`bash_chains_an_existing_debug_trap_under_set_u`, `zsh_keeps_a_zdotdir_setup_and_nounset`) plus one per fix-round bug; nine real-shell tests before the fixes. jetty-server: a deliberate close clears quick-exit tracking (no false notice), no re-run is queued for a failed spawn, a re-run past its deadline is not typed, the R11 fallback tab. jetty-ui: control characters shown in caret notation, chrome font coverage for the icon. jetty-core: a phase pin after a stray command end (12 `command::` tests, mutation-checked). Fix wave: jetty-core `a_shell_that_exits_on_its_own_records_no_command`, `once_authenticated_an_untrusted_command_line_is_ignored`; jetty-persist `a_last_command_core_would_not_keep_is_dropped_on_load`; jetty-config `profile_validation_enforces_the_launch_caps`; jetty-ui `profile_limits_are_the_wire_caps`, `a_profile_at_every_config_limit_passes_launch_validation`; jetty-server `a_long_command_is_rerun_in_full`, `a_multi_line_command_is_rerun_as_one_command_line`, `launch_split_of_a_terminal_the_client_does_not_own_is_refused` and two `rerun::` unit tests; jetty-pty `zsh_hist_ignore_space_is_not_reported`, `fish_leading_space_is_not_reported`, `zsh_children_do_not_inherit_the_nonce`, `zsh_startup_files_do_not_see_the_nonce`.

**Deferred to issues (draft only; the owner files them).** Re-run without shell integration (D7); a reopened session ignoring its profile and agent; the §7.9 settings #18 left; bash `extdebug`/`set -T`; bash-preexec baseline timing; splitting `app/commands.rs` (1102 lines); a quiet-machine drainbench; the #29 comment after landing; #12's flake under load; the bash `ignoredups` heuristic; real-shell tests of E escaping, multi-command lines and the bash login path; end-to-end zsh and fish re-run tests.
