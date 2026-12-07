# V1 Agent Subsystem and Activity Panel Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The server knows what every terminal is doing (Needs you, Failed, Done, Working, Gone quiet, New output) and shows it on tabs. It recognises Claude Code, names its tab after the session, captures its session id, and feeds an activity panel of the agent's shell commands beside its terminal. A reopened session starts its profile again (#47), and bash's `extdebug`/`set -T` no longer marks every prompt as a command (#49).

**Architecture:**
- `jetty-core` gains a pure **status engine** (one per terminal, fed timestamped inputs) and a message-shaped **`AgentAdapter` / `AgentMonitor` port** (owned data in, owned data out, ADR-0004). Adapters never do I/O: they ask the host for reads and watches with messages. The status engine reads the shell's command cycle from the existing command tracker (`jetty_core::CommandEvent`, `crates/jetty-core/src/command.rs`, ADR-0016); it adds no mark parsing.
- `jetty-term` turns OSC 7501, OSC 9/99/777 and BEL into `TermEvent`s and answers the OSC 7501 capability query. OSC 133/633 are already parsed (`TermEvent::Shell`, `crates/jetty-term/src/term.rs:38`).
- A new adapter crate, `jetty-agents`, holds the generic OSC 7501 adapter, the Claude Code adapter, and the **agent host**: one thread that runs monitors, polls watched files, takes hook events from a per-user socket, and does the consented settings write.
- `jetty-server`'s router owns the status board and the activity logs, and talks to the host only through channels. Nothing new runs on a PTY reader thread except one atomic increment per batch.
- `jetty-ui` draws status markers on tabs, the activity panel, and the consent dialog. Each window is its own client process (ADR-0014): a window gets activity and consent requests only for terminals in the workspace it shows, and keeps its panel state in its own process.
- Two sources of commands, kept apart: the **shell's** commands come from OSC 133/633 marks through the command tracker and drive Working/Done/Failed for long commands; the **agent's** shell commands (Claude's Bash tool calls, which never run in the PTY) come from the transcript and hooks and fill the activity panel.

**Tech Stack:** Rust 1.100 (edition 2024); alacritty_terminal 0.26; crossbeam-channel 0.5; serde 1 + serde_json 1 (`preserve_order`, which pulls in indexmap 2, already in `Cargo.lock`); base64 0.22 (already in `Cargo.lock` transitively); egui/eframe 0.38; postcard 1. No async runtime (ADR-0011).

**Spec:** `docs/superpowers/specs/2026-12-04-agent-terminal-design.md` §5, §5.1, §5.2 (tab loudness), §7.4, §7.5, §7.9 (status thresholds and activity panel side are settings). Binding as well: `docs/engineering/standards.md`, ADR-0004 (message-shaped ports), ADR-0006 (vocabulary), ADR-0011 (threads), ADR-0012 (wire evolution), ADR-0014 (one client process per window), ADR-0016 (shell integration and profiles). Issues: #15, #47, #49.

## Owner decisions — approved

The owner approved every recommendation in this plan on 2026-12-06 (one review of all five v1 plans). Treat each of D1–D12 below as **decided to the recommendation**; Task 0/pre-flight still verifies the facts each one rests on, and a fact that turns out false reopens that decision (stop and ask). D13–D17 were approved as recommended on 2026-12-07 (D17: the 10-per-terminal-per-10-s notification flood guard).

Decided: D1–D12 as recommended. D6's Ctrl+Shift+Y must still pass a clash check in Task 0 (desktop, shells, editors, Claude Code); a clash reopens only the key, not the panel defaults. Jetty's own side passes on `main` fccc12f: no default binding uses `y` (`crates/jetty-config/src/keys.rs:172-198`) and the built-in profiles have no shortcut (`crates/jetty-config/src/profiles.rs:58-73`). D9 changes the standards' serde rule: do it in the same commit as the code that needs it.

Decided 2026-12-07: D13–D16 as recommended. **No F-key default bindings** (they break mc and htop): this plan proposes none (its only new default is `ctrl+shift+y`, D6). `main` already binds F12 to `ToggleScratch` (`crates/jetty-config/src/keys.rs:196`); that predates this plan and is raised with the owner, not changed here.

Owner requirement 2026-12-07: Jetty forwards programs' own notification escape codes (OSC 9, OSC 99, OSC 777;notify) as desktop notifications, **one notification per event**. This plan owns the parsing (Task 3) and carries a structured event through the server to clients (Tasks 4, 6); the Overview plan (#16) does the forwarding and its settings (Global Constraints, "Interface for the Overview plan").

## Research (sources; claims marked *verify* are re-checked in Task 0)

| Fact | Source |
|---|---|
| OSC 7501 syntax: `OSC 7501 ; k=v:k=v ST` (BEL or `ESC \`). Keys `[a-z]+`. Values `[A-Za-z0-9_.,+/=-]*`. `title`/`msg` are base64 UTF-8 with no control characters after decoding. A report breaking any limit, failing to decode, or containing a control character is discarded whole. Unknown keys are ignored; malformed pairs are skipped. | https://www.superlogical.com/rex/docs/build/program-status (rev 0.4, 2026-10-10) |
| States: `idle working done blocked error clear`. `kind` (`permission question auth`) applies only with `blocked`. `progress` 0–100 applies only with working/blocked. A record is keyed by `id` (path `seg/seg`, segments `[A-Za-z0-9_.+-]{1,32}`, ≤ 8 levels, ≤ 128 bytes). Each report replaces its record. `clear` removes the record and its descendants (no id: all). | same |
| Lifetime: when the process exits or a prompt starts (OSC 133 A), drop `working`/`blocked`; `done`/`error` survive. Records are per terminal, not per screen. RIS removes all. | same |
| Limits: sequence ≤ 4096 bytes; title ≤ 192 decoded; msg ≤ 2048 decoded; app ≤ 32; ≥ 64 records per terminal (cap 256, evict least recently updated). | same |
| Capability query `OSC 7501 ; ?`. The minimal valid reply is `OSC 7501 ; ? ST` (absent `states=`/`kinds=` mean the fixed defaults). A program treats the protocol as unsupported if the DA (`CSI c`) reply arrives first. | same |
| **The page names no adopters.** The spec's list (Codex, OpenCode, Copilot CLI, goose, Amp) is unverified. | same |
| Claude Code documents OSC 7501 support (v2.1.295+). `CLAUDE_CODE_DISABLE_TERMINAL_TITLE=1` turns it off; inside tmux it checks tmux instead. | https://code.claude.com/docs/en/terminal-config.md, https://code.claude.com/docs/en/env-vars.md |
| Local Claude Code 2.1.337 probes `OSC 7501 ; ?` at start. It **emits status only once the reply arrives**, and records "no reply" if the probe's flush completes first. It emits `state=…:app=claude-code[:id=…][:kind=…][:progress=…][:title=b64][:msg=b64]`, and `state=clear` on exit. | strings in `~/.local/share/claude/versions/2.1.337` (inspected 2026-12-06), *verify* |
| CLI: `--settings <file-or-json>` (more settings for this process), `--session-id <uuid>`, `-n/--name` (display name, also shown in the terminal title), `-r/--resume <id or name>`. | `claude --help` (2.1.337); https://code.claude.com/docs/en/cli-reference.md |
| `--settings` overrides the same keys "for this session", and "most lists merge". **Whether a `hooks` block there adds to or replaces the user's hooks is not stated.** Precedence: managed > command line > local > project > user. | https://code.claude.com/docs/en/settings.md, cli-reference.md, *verify* |
| Hook events used here: `SessionStart` (`source`: startup/resume/clear/compact/fork), `SessionEnd` (`reason`), `PreToolUse`, `PostToolUse`, `PostToolUseFailure` (`error` starts `Exit code N` for Bash), `Notification` (`notification_type`, e.g. `permission_prompt`, `idle_prompt`), `Stop`. Common fields: `session_id`, `transcript_path`, `cwd`, `hook_event_name`; tool events add `tool_name`, `tool_input`, `tool_use_id`. Hooks inherit the claude process's environment. `"async": true` runs a hook without blocking Claude. Hooks have no controlling TTY. | https://code.claude.com/docs/en/hooks.md, hooks-guide.md, *verify* |
| Transcript: `~/.claude/projects/<cwd with every non-alphanumeric character replaced by "-">/<session-id>.jsonl`. Names over 200 characters are truncated and hashed. The entry format is internal and "can break on any release". `CLAUDE_CONFIG_DIR` moves all of it. | https://code.claude.com/docs/en/sessions.md, env-vars.md |
| Transcript shapes (structure read from local files, no content copied): each line is a JSON object with `type`. A Bash call is a `type:"assistant"` line whose `message.content[]` holds `{type:"tool_use", id, name:"Bash", input:{command, description, timeout?, run_in_background?}}`, plus `timestamp` (ISO 8601 UTC, ms). Its result is a `type:"user"` line whose `message.content[]` holds `{type:"tool_result", tool_use_id, content:<string>, is_error:<bool>}`, plus `toolUseResult` (an object `{stdout, stderr, interrupted, …}` on success, a string on error). No exit-code field exists: failures carry `is_error:true` with content starting `Exit code N`, or another message (e.g. a permission denial). Name records: `{type:"custom-title", customTitle}`, `{type:"ai-title", aiTitle}`. Many other `type`s exist and must be ignored. | `~/.claude/projects/-home-ben-page-Solutions-jetty/*.jsonl` (2.1.337), *verify* |
| `~/.claude/sessions/<pid>.json` (undocumented) holds `pid, sessionId, cwd, name, nameSource, status (idle/busy/waiting/shell), procStart, …` for each running interactive claude. A running claude shows `comm` = `claude`. | local files and `/proc` (2.1.337), *verify* |

## Global Constraints

- **Standards in full** (`docs/engineering/standards.md`): `jetty-core` has no I/O, threads, OS, GUI or serde. `thiserror` in libraries, `anyhow` only in `apps/*`, `tools/*` and tests. No `unwrap`/`expect` outside tests except documented invariants. Rustdoc on public items. `scripts/check.sh` passes before every commit. Conventional Commits scoped by crate (`feat(jetty-core): …`). Stage by path.
- **Vocabulary (ADR-0006):** terminal, tab, workspace, window, session. An agent's own session is an **agent session** (`AgentSessionId`). UI copy says "terminal", never "pane", in user-facing strings.
- **Hot path (standards §1.4):** the PTY reader may do one relaxed atomic increment per batch for activity sampling, nothing more: no channel send per read, no allocation, no clock read. Agent work runs on the agent host thread; the router never reads a file. The UI never repaints continuously: a running entry's live duration repaints at most 1 Hz, and only while it is on screen.
- **ADR-0004:** `AgentAdapter` and `AgentMonitor` take and return owned data, no borrowed callbacks, no I/O inside impls. A WASM shim must be able to implement them.
- **Owner's rules (spec §7.4):** global Claude settings are written only after an explicit **Add** in the consent dialog, which shows the exact JSON and the exact path. Per-process hooks only for agents Jetty launches through a profile. The transcript feed works without hooks. Unknown or malformed transcript entries are ignored, never fatal.
- **Status states and default loudness:** `NeedsYou > Failed > Done > GoneQuiet > Working > NewOutput > Idle` (spec fixes the first four; the rest is decision D1).
- **Wire evolution (ADR-0012):** one `PROTO_VERSION` bump for this plan's wire changes, append-only, golden bytes updated in the same commit. **`PROTO_VERSION` = the value on `main` + 1 when this branch lands** (5 on fccc12f, `crates/jetty-protocol/src/lib.rs:37`, so 6 if nothing else bumps first), and new variants go after whatever is last on `main` then (on fccc12f: `ClientMsg::Launch` = 29, `ServerMsg::TabDropOffered` = 10). The "last variant" pins in `crates/jetty-protocol/tests/golden.rs` (lines 111-112 and 203-209) move to the new last variants.
- **ADR numbers:** this plan's ADR takes the next free number at merge time (0017 on fccc12f).
- **Overview, tray and notifications are a later plan** (#16; ADR-0014 notes the tray needs its own owner process). Expose status in `WorkspaceView` (per tab and per terminal) and keep `StatusEngine` reusable; build no Overview, tray, or desktop notifications.
- **Interface for the Overview plan (it depends on these; change them only with that plan):** `jetty_core::notify::{TerminalNotification, NotifySource, Urgency, Occasion}` (Task 1, public, re-exported at the crate root), `TermEvent::Notification(TerminalNotification)` (Task 3, the only parser of OSC 9/99/777), and `ServerMsg::TerminalNotification` with `NotificationView` (Task 4), sent by the router to the window holding the terminal (Task 6). This plan adds no desktop notification, no setting, and no client handling beyond the wildcard arm; the Overview plan forwards each event as its own desktop notification, owns the settings, and decides what a detached terminal's notifications do (dropped here) and whether the tray helper connects for them.
- **Already on `main`, used as is:** multiple windows, the scratch terminal, the command palette and New Window (ADR-0014); the fixes-and-hardening plan (bounded client queues, `Router::guarded` panic isolation, absolute selections, `Cwd`/`observe_cwds`, `toml_edit` config writes, ADR-0015); shell integration and profiles (ADR-0016). Concretely:
  - **Command marks:** `Router::on_command_event` (`crates/jetty-server/src/router/launch.rs:146-160`) is the single place command events land, and its doc reserves it for this plan's status engine. The status engine takes `jetty_core::CommandEvent` (Task 1). This plan never parses 133/633.
  - **Profiles:** a profile's adapter id already rides on `LaunchSpec.agent` → `Launch.agent` → `TerminalInfo.agent: Option<String>` (`crates/jetty-core/src/model.rs:52-53, 67-68`; `router/launch.rs:33`), validated as `[a-z0-9_-]{1,64}` (`crates/jetty-config/src/profiles.rs:111-115`, wire cap `MAX_AGENT_ID` = 64, `crates/jetty-protocol/src/caps.rs:27`). The router turns it into an `AdapterId` (Task 2) at the boundary. A profile with a command starts through `Router::spawn_command` (`router/launch.rs:107-127`, through the login shell, no integration), which is where Task 9 calls `agent_launch`. The built-in `Claude Code here` profile carries `agent = "claude-code"` (`profiles.rs:66-73`).
  - **Palette:** `ActionSource` (`crates/jetty-ui/src/palette.rs:51-63`) lists every `Action`, so the new `Action::ToggleActivityPanel` appears in the palette with only a label in `action_label` (`palette.rs:66-99`).
- **The performance plan is paused** (owner, 2026-12-07: features first, performance is a later focused wave). Its landed shape when this plan starts is whatever is on `main` (Task 0 records it); its Task 7 (router → session terminal ops) will not be in flight. This plan runs only `scripts/check.sh` as its gate: no benchmarks, latency probe or owner perf sessions. The standing design rules still bind (standards §1.4): nothing blocks a PTY read loop or the render loop, no per-frame or per-cell allocation on hot paths, agent work runs off those loops. A change whose cost on those loops is unmeasured gets an issue for the performance wave (Task 13).
- **Parallel with the git-context-and-workspaces plan (#14)** if it runs: it touches tab titles and `WorkspaceView`. D10's title order must leave room for a branch label: the branch is its own field (never folded into the title string), `tab_title` stays one function (`crates/jetty-server/src/view.rs:43`) with the agent step inserted, and this plan only appends `TabView.status` and `WorkspaceView.terminals`. Whichever lands second appends after the other's fields.
- **UI layout (#50):** splitting `crates/jetty-ui/src/app/commands.rs` (1102 lines) will likely land first. New UI code goes in new modules (`activity.rs`, `app/activity_view.rs`, `consent.rs`, `status.rs`); `app/commands.rs` (or the module #50 moves dialogs to) gets only dispatch arms.
- **Notices (#42):** a notice takes height from the panes and resizes every terminal. This plan adds notices only on rare paths (a failed settings write, a reopened profile that no longer exists); it adds none on a timer or per event. A non-reflowing notice is #42's fix, not this plan's.
- Before each task, run `git log main --oneline -15` and re-read any file in the table below that another plan changed since this plan's base.

### Files each task touches (overlaps flagged)

| Task | Files | Likely overlap |
|---|---|---|
| 0 | none (findings go in the ledger) | — |
| 1 | `crates/jetty-core/src/status.rs` (new), `crates/jetty-core/src/notify.rs` (new), `crates/jetty-core/src/lib.rs` | `lib.rs`: every plan adding core types |
| 1A | `crates/jetty-pty/shell-integration/bash/jetty.bash`, `crates/jetty-pty/tests/shell_integration.rs`, `docs/user/shell-integration.md` (known limits) | none known |
| 2 | `crates/jetty-core/src/agent.rs`, `crates/jetty-core/src/activity.rs` (new), `crates/jetty-core/src/ports.rs`, `crates/jetty-core/src/lib.rs`, `crates/jetty-core/Cargo.toml` (`conformance` feature) | `lib.rs` |
| 3 | `crates/jetty-term/src/osc.rs`, `crates/jetty-term/src/program_status.rs` (new), `crates/jetty-term/src/notify.rs` (new), `crates/jetty-term/src/term.rs`, `crates/jetty-term/src/tests.rs`, `crates/jetty-term/Cargo.toml`, root `Cargo.toml` | performance plan paused; check `main` (Task 0) |
| 4 | `crates/jetty-protocol/src/messages.rs`, `crates/jetty-protocol/src/caps.rs`, `crates/jetty-protocol/src/lib.rs`, `crates/jetty-protocol/tests/golden.rs` | **high**: every plan bumping `PROTO_VERSION` |
| 5 | `crates/jetty-pty/src/spawn.rs` (`TerminalIo` trait), `crates/jetty-pty/src/io.rs` (impl), `crates/jetty-platform/src/proc.rs`, `crates/jetty-platform/src/lib.rs`, `crates/jetty-pty/tests/pty.rs`, `crates/jetty-server/tests/isolation.rs` (`PanickingIo`) | every plan adding a fake `TerminalIo` |
| 6 | `crates/jetty-server/src/router.rs`, `crates/jetty-server/src/router/commands.rs`, `crates/jetty-server/src/router/launch.rs` (`on_command_event`), `crates/jetty-server/src/router/status.rs` (new), `crates/jetty-server/src/output_activity.rs` (new), `crates/jetty-server/src/damage.rs`, `crates/jetty-server/src/view.rs`, `crates/jetty-server/src/lib.rs`, `crates/jetty-config/src/settings.rs`, `crates/jetty-config/src/lib.rs`, `apps/server/src/main.rs`, `crates/jetty-server/tests/common/mod.rs`, `crates/jetty-server/tests/status.rs` (new) | **high**: router and view (every server-side plan); `Router::new` if performance Task 6 is on `main` |
| 7 | `crates/jetty-agents/**` (new crate: `Cargo.toml`, `src/lib.rs`, `src/generic.rs`, `src/claude/{mod,transcript,pidfile,hooks}.rs`, `tests/conformance.rs`, `tests/fixtures/`), root `Cargo.toml`, `deny.toml` (if needed), `docs/engineering/standards.md` §2 | standards file |
| 8 | `crates/jetty-agents/src/{service,host,hook_listener,settings_write}.rs`, `crates/jetty-persist/src/consent.rs` (new), `crates/jetty-persist/src/lib.rs`, `apps/server/src/main.rs`, `apps/server/Cargo.toml` | none known |
| 9 | `crates/jetty-server/src/router/agents.rs` (new), `crates/jetty-server/src/router.rs`, `crates/jetty-server/src/router/commands.rs`, `crates/jetty-server/src/router/launch.rs`, `crates/jetty-server/src/view.rs`, `crates/jetty-server/src/lib.rs`, `crates/jetty-server/Cargo.toml`, `crates/jetty-core/src/session.rs`, `crates/jetty-core/src/model.rs`, `crates/jetty-core/src/lifecycle.rs`, `crates/jetty-persist/src/store.rs`, `crates/jetty-server/tests/common/mod.rs`, `crates/jetty-server/tests/agents.rs` (new) | **high**: router, `view.rs` (#14) |
| 9A | `crates/jetty-core/src/session.rs`, `crates/jetty-core/src/lifecycle.rs`, `crates/jetty-persist/src/store.rs`, `crates/jetty-server/src/router/commands.rs` (`ReopenClosed` arm), `crates/jetty-server/src/router/launch.rs`, `crates/jetty-server/src/view.rs` (`session_views`), `crates/jetty-server/tests/lifecycle.rs`, `crates/jetty-ui/src/app/commands.rs` (or #50's `app/dialogs.rs`: `reopen_request`, `rerun_choice`), `crates/jetty-ui/src/profiles.rs` | `tests/lifecycle.rs` and the save path (performance Task 6, if on `main`), #50 |
| 10 | `crates/jetty-ui/src/tabs.rs`, `crates/jetty-ui/src/status.rs` (new), `crates/jetty-ui/src/app.rs`, `crates/jetty-ui/src/app/session.rs`, `crates/jetty-ui/src/lib.rs` | #38 (tab bar allocations), #14 (tab titles) |
| 11 | `crates/jetty-ui/src/activity.rs` (new), `crates/jetty-ui/src/app/activity_view.rs` (new), `crates/jetty-ui/src/app/view.rs`, `crates/jetty-ui/src/panes.rs`, `crates/jetty-ui/src/menus.rs`, `crates/jetty-ui/src/palette.rs` (`action_label`), `crates/jetty-ui/src/app/commands.rs` (dispatch arm only), `crates/jetty-ui/src/app/session.rs`, `crates/jetty-ui/src/app.rs`, `crates/jetty-config/src/keys.rs`, `crates/jetty-config/src/settings.rs`, `crates/jetty-config/src/lib.rs` | #50 (`app/commands.rs`) |
| 12 | `crates/jetty-ui/src/app.rs` (`Dialog`), `crates/jetty-ui/src/app/commands.rs` (or #50's `app/dialogs.rs`), `crates/jetty-ui/src/app/session.rs`, `crates/jetty-ui/src/consent.rs` (new) | #50 |
| 13 | `docs/adr/NNNN-agent-adapters-and-consent.md` (new), `docs/adr/0016-shell-integration-and-profiles.md` (pointer lines only), `docs/engineering/standards.md`, this plan (ledger), GitHub issues | every plan's closing task |

## Decisions (recommendation first; the plan is written to the recommendation)

### Approved (D1–D12)

- **D1 Loudness of the two states the spec leaves unranked:** `NeedsYou > Failed > Done > GoneQuiet > Working > NewOutput > Idle`. Gone quiet hints that the agent may be waiting; New output is the weakest signal. Alternative: Gone quiet and New output below Working.
- **D2 Threshold defaults:** `long_running_secs = 10`, `quiet_after_secs = 30`, `busy_min_secs = 2` (output must have flowed this long before silence counts as "went quiet").
- **D3 Hook transport:** the hook command is `<jetty-server> hook`. It reduces the payload to a few fields and sends one JSON line to `$XDG_RUNTIME_DIR/jetty/hooks.sock` (peer uid checked), registered `"async": true` so Claude never waits. Cost: a second listener. Cheaper alternative: answer through Claude's documented `terminalSequence` hook output as a private OSC, in-band. That needs no socket and works over ssh, but the hook must be synchronous (Claude waits for a process start per tool call) and relies on a less established field.
- **D4 Activity history caps:** 500 entries, 256 KiB of output per entry, 8 MiB of output per terminal (oldest outputs dropped first; the entries' headers stay).
- **D5 Consent scope:** "Not now" lasts until the server restarts. "Never" and "Add" persist in `$XDG_STATE_HOME/jetty/agent-consent.json`. The dialog appears only when Claude is detected **by process** in a terminal not launched through a hooked profile.
- **D6 Panel defaults:** open by default for terminals with a detected agent, `side = "right"`, `width_px = 360`, shortcut `ctrl+shift+y` (*verify* that it clashes with none of Claude Code, bash/zsh/fish readline, Windows Terminal or Konsole defaults).
- **D7 Subagent commands:** v1 shows only the main transcript's Bash calls (not `subagents/*.jsonl`).
- **D8 Undocumented `~/.claude/sessions/<pid>.json`:** used, tolerantly, for the session id and name of a hand-typed `claude` when no hook has reported them. Fallback: find `projects/*/<session-id>.jsonl`, else the newest transcript in the encoded-cwd folder modified after the process started.
- **D9 `serde_json` in `jetty-agents`:** standards §2 allows serde only in `protocol`, `config` and `persist`, but agent transcripts and settings are JSON. Recommend allowing `serde_json` in `jetty-agents` (parsing foreign formats), recorded in this plan's ADR and in §2.
- **D10 Title priority for an agent terminal:** adapter session name > OSC 7501 root `title` > OSC 0/2 title > folder. The tab's custom title still wins over all of them.
- **D11 Notification/BEL semantics:** they raise NeedsYou only while a non-shell program is in the foreground and no OSC 7501 record exists for the terminal. User input to the terminal clears that NeedsYou.
- **D12 Guarded global hook command:** `sh -c '[ -n "$JETTY_HOOK_SOCKET" ] && [ -x "<abs path>" ] && exec "<abs path>" hook; exit 0'`, so a claude outside Jetty, or after Jetty is uninstalled, is unaffected.

### Approved 2026-12-07 (D13–D16)

- **D13 Reopen with the profile (#47): the client resolves the profile by name at reopen.** A session record keeps `profile: Option<String>` (the name from `TerminalInfo.profile`); `SessionView` carries it; the client turns it into a `LaunchSpec` with `profiles::launch_spec` (`crates/jetty-ui/src/profiles.rs:18`) and sends it in a new `ReopenClosed.launch: Option<LaunchSpec>` field; the server starts that launch in the record's folder. A profile that no longer exists reopens the default shell with a notice. This follows ADR-0016 D1 (the client resolves profiles; the server keeps no profile table). Cost: two appended wire fields (inside this plan's one bump) and one notice path (#42). Alternative: store the whole `Launch` (command, env, integration flag, agent) in the record and reopen it server-side; no client lookup, but the profile's env lands in the state file and later profile edits are ignored. The agent's resume command stays v2 (`resume_command`, Task 7).
- **D14 A command that ends with no exit status reads as Done.** `FinishedCommand.exit` is `None` when the next prompt arrived without a `133;D` (`crates/jetty-core/src/command.rs:140-143`); the scripts report a signal as `128+n`, so `None` means "unknown", not "killed". Recommend Done (a red marker on an unknown result is a false alarm). Cost: a command whose shell lost its `D` mark after a failure shows Done. Alternative: Failed.
- **D15 Status guard against a prompt that looks like a command (#49):** a running command counts toward Working only once a non-shell foreground process was seen after its `Started` (`ForegroundShell(false)`). Task 1A fixes the bash script itself; this guard covers shells and prompt frameworks the scripts don't control. Cost: a long loop of shell builtins (`while :; do :; done`) never shows Working. Alternative: the script fix alone.
- **D16 The scratch terminal gets status but no marker and no activity panel in v1.** Its status is in `WorkspaceView.terminals` (the scratch is in `Workspace::terminals()`, `crates/jetty-core/src/model.rs:113-123`) but it has no tab, and a panel inside the drop-down would squeeze it. Cost: an agent run in the scratch terminal shows no panel until promoted to a tab (`PromoteScratch`). Alternative: a panel inside the scratch terminal.

### Decisions to confirm with the owner (not yet approved)

- **D17 Per-terminal notification flood guard:** the router forwards at most 10 `TerminalNotification`s per terminal per 10 s and drops the rest (counted, logged at `debug`). Each forwarded event is still its own notification. Reason: client queues are bounded and a client whose queue overflows is dropped (`Router::drop_overflowed`, `crates/jetty-server/src/router.rs:661`), so a program printing OSC 9 in a loop could otherwise disconnect its window. Cost: a burst over the limit loses notifications. Alternative: no guard here; the Overview plan rate-limits at the desktop side (the wire still floods).

## Review Focus

1. **The capability reply and the DA reply arrive in one read** (`ESC]7501;?ESC\` then `ESC[c`). Claude Code decides "unsupported" if the DA answer comes first, and then never sends status. Replies must be written in the byte order of their queries → Task 3 test `program_status_query_reply_precedes_da_reply`.
2. **Transcript drift and damage:** a half-written last line, unknown `type`s, non-object lines, invalid UTF-8, a 20 MB line, the file truncated or replaced, the session switching (`/clear`). Expected: nothing crashes, nothing is duplicated, garbage is skipped → Task 7 tests `transcript_*`.
3. **A remote or hostile program spoofs status** (`app=claude-code` over ssh, huge or control-laden `msg`). It may label the terminal, but it must never trigger file reads, a consent dialog, or a write. Text is sanitised and capped → Task 3 test `program_status_rejects_control_chars_and_oversize`, Task 8 test `spoofed_app_without_local_process_reads_nothing`.
4. **The global settings file is odd:** missing, invalid JSON, containing the user's own hooks for the same events, a symlink, read-only, or Jetty's hooks already present. Expected: never corrupted, never written without Add, Add is idempotent, the user's hooks are kept, the original is backed up → Task 7 tests `merge_*`, Task 8 test `settings_write_*`.
5. **An output flood in a background terminal** (`cat` of 100 MB). Status sampling adds no per-read channel send or allocation, NewOutput is set once → Task 6 test `output_flood_sets_new_output_once`; throughput is measured in the performance wave (Task 13 issue).
6. **A prompt that reports itself as a command** (bash `extdebug`/`set -T`, #49; a prompt framework that emits `133;C`). An idle prompt must never read as Working → Task 1A tests `bash_extdebug_prompt_is_not_a_command`, `bash_set_t_prompt_is_not_a_command`; Task 1 test `command_without_foreground_program_never_works` (D15).
7. **A program floods or abuses notification escapes** (OSC 9 in a loop, endless OSC 99 chunks with `d=0`, huge or control-laden text). Each event stays its own notification, memory stays bounded, text is capped, and the window is not dropped for an overflowing queue → Task 3 tests `osc99_pending_ids_are_bounded`, `notification_text_is_sanitised_and_capped`; Task 6 test `program_notification_reaches_its_window_once_per_event` (D17).

---

### Task 0: Pre-flight (no commit)

**Files:** none. Record each finding in a `## Ledger` section appended to this plan in Task 13.

- [ ] **Step 1: Re-check the code claims.** Run `git log main --oneline -20`. Confirm against `main` (line numbers are from fccc12f):
  - `TermEvent` (`crates/jetty-term/src/term.rs:24-39`) is `#[non_exhaustive]` and has `Bell` and `Shell(ShellMark)`. `OscScanner::finish` (`crates/jetty-term/src/osc.rs:113-128`) dispatches OSC 7 and 133/633 only. `MAX_OSC_LEN` is `4 * MAX_COMMAND_LEN + 1024` (`osc.rs:12`). `TermState::feed` advances the parser before it scans (`term.rs:136-152`).
  - `TerminalSink::damaged` is called once per batch (`crates/jetty-pty/src/feed.rs:126`); `TerminalIo` is declared in `crates/jetty-pty/src/spawn.rs:99` and implemented in `io.rs:210`.
  - `PROTO_VERSION` (`crates/jetty-protocol/src/lib.rs:37`), the last `ClientMsg` and `ServerMsg` variants, and the fields of `TabView`, `WorkspaceView`, `SessionView` and `ClientMsg::ReopenClosed` (`crates/jetty-protocol/src/messages.rs`). **This plan's version is that value + 1 at landing.** `MAX_COMMAND` and `MAX_AGENT_ID` exist in `caps.rs` (lines 27-29).
  - `BUSY_POLL`, `poll_busy_all` and `Router::next` (which waits without a timeout while no client is attached) in `crates/jetty-server/src/router.rs` (lines 38, 559, 210-228); `Router::on_command_event` in `router/launch.rs:148`.
  - **The performance plan's landed shape on `main`** (it is paused; record what is there). If its Task 6 landed: `crates/jetty-server/src/persist.rs` (`PersistWriter`) exists, `Router::new` returns `Result`, and Tasks 6, 9 and 9A add record fields only, never a save call. Task 7 has not landed: the router still runs terminal-state commands under `Router::guarded`, and `Router.terms` holds `Box<dyn TerminalIo>`.
  - **#50:** whether `crates/jetty-ui/src/app/commands.rs` was split and where `reopen_request`, `rerun_choice` and the dialogs live now (`app/dialogs.rs` in #50's text). Use that layout in Tasks 9A, 11 and 12.
  - **#14:** whether the git-context plan landed fields on `TabView`/`WorkspaceView` or changed `tab_title`; append after them.
  - **D6, Jetty side:** `grep -n '"y"' crates/jetty-config/src/keys.rs crates/jetty-config/src/profiles.rs` finds nothing. Then the external clash check (Claude Code, bash/zsh/fish readline, Windows Terminal, Konsole, the owner's desktop).
- [ ] **Step 1b: Reproduce #49** (agent work, headless): in `bash --norc -i` with the integration loaded (as `crates/jetty-pty/tests/shell_integration.rs` does), `shopt -s extdebug`, then press Enter at an empty prompt twice; the captured output holds a `133;C` with no `633;E` per prompt. Record it, then repeat with `set -T`.
- [ ] **Step 2: Re-check Claude Code** (`claude --version`). In a scratch dir, run `claude -p --settings '<json registering a SessionStart and a PreToolUse(Bash) hook that append their stdin to a scratch file, with "async": true>' "run: true"`. Confirm:
  - the hooks fire and the payload fields match the Research table;
  - **the user's own hooks still fire** (merge, not replace).

  If `--settings` replaces user hooks, stop and ask the owner. Without such a ruling, launched agents get no per-process hooks; the rest of the plan is unchanged.
- [ ] **Step 3:** In a scratch dir, run `printf '\e]7501;?\e\\\e[c'` inside Jetty after Task 3, or inside a terminal known to reply. Confirm that `strings` of the current Claude binary still contain `OSC 7501 reply` and `state=clear`. Re-read one local transcript's structure with a key-only script (never copy content into the repo).

### Task 1: Status engine (pure)

**Files:**
- Create: `crates/jetty-core/src/status.rs`, `crates/jetty-core/src/notify.rs`
- Modify: `crates/jetty-core/src/lib.rs` (modules and re-exports)

**Interfaces:**
- Produces (all in `jetty_core::status`, re-exported at the crate root):
  - `enum Status { Idle, NewOutput, Working, GoneQuiet, Done, Failed, NeedsYou }`: derive `Ord`; declaration order is loudness (D1). `fn loudest(it: impl IntoIterator<Item = Status>) -> Status` (Idle if empty).
  - `struct StatusThresholds { long_running: Duration, quiet_after: Duration, busy_min: Duration }` with `Default` = 10 s / 30 s / 2 s.
  - `enum ReportState { Idle, Working, Done, Blocked, Error, Clear }`, `enum BlockedKind { Permission, Question, Auth }`.
  - `struct StatusReport { state: ReportState, id: Option<String>, kind: Option<BlockedKind>, progress: Option<u8>, app: Option<String>, title: Option<String>, msg: Option<String> }`: already validated by the parser (Task 3).
  - `enum StatusInput { Report(StatusReport), Notification(String), Bell, Command(CommandEvent), Output, UserInput, ForegroundShell(bool), Visible(bool), Seen }`. `CommandEvent` is the existing `jetty_core::command::CommandEvent` (`Prompt`, `Started(CommandRun)`, `Finished(FinishedCommand)`); the engine reads only the variant and `FinishedCommand.exit`, and times commands with its own `now` (the events' `*_ms` fields are unix time).
  - `struct StatusEngine` with:
    - `fn new(t: StatusThresholds) -> Self`
    - `fn apply(&mut self, input: StatusInput, now: Duration) -> bool` (true if `status()` or `message()` changed)
    - `fn tick(&mut self, now: Duration) -> bool`
    - `fn status(&self) -> Status`, `fn message(&self) -> Option<&str>`
    - `fn app(&self) -> Option<&str>` (root record's `app`, or the nearest one), `fn title(&self) -> Option<&str>` (root record's title)
    - `fn next_deadline(&self) -> Option<Duration>`
  - `const MAX_RECORDS: usize = 64`.
- Produces in `jetty_core::notify` (public, re-exported; the Overview plan's input):
  - `enum NotifySource { Osc9, Osc99, Osc777 }`, `enum Urgency { Low, Normal, Critical }`, `enum Occasion { Always, Unfocused, Invisible }` (OSC 99's `o`; the Overview plan applies it in its visibility rules).
  - `struct TerminalNotification { source: NotifySource, title: Option<String>, body: String, urgency: Option<Urgency>, occasion: Option<Occasion> }`, built only through `TerminalNotification::new(..) -> Option<Self>`, which removes control characters and caps `title` at `MAX_NOTIFY_TITLE` = 256 chars and `body` at `MAX_NOTIFY_BODY` = 2048 chars (cut on a char boundary); `None` when both are empty. The terminal id is added by the router.
  - `fn status_text(&self) -> String` (`"title: body"`, or the body alone) for `StatusInput::Notification`.
  - `now` is a `Duration` since server start, passed in by the router (standards §3: no clock inside core).

- [ ] **Step 1: Write the failing tests** in `status.rs` (`mod tests`), one per rule:
  - `loudest_follows_declared_order`: `loudest([Working, Done, NewOutput]) == Done`; `loudest([]) == Idle`; `NeedsYou > Failed > Done > GoneQuiet > Working > NewOutput > Idle`.
  - `report_states_map`: blocked→NeedsYou, error→Failed, done→Done, working→Working, idle→Idle; `msg` is surfaced by `message()`.
  - `records_combine_loudest_and_clear_subtrees`: root `idle` plus `id=build/test` `blocked` gives NeedsYou. `clear` with `id=build` removes `build/test` and gives Idle. `clear` without id removes all.
  - `report_replaces_whole_record`: a second report for the same id without `msg` makes `message()` None.
  - `record_cap_evicts_least_recently_updated`: 65 distinct ids leave 64; the first-updated one is gone.
  - `shell_foreground_drops_working_and_blocked_keeps_done`: `ForegroundShell(true)` after working→Idle; after done→Done; `Command(Prompt { .. })` behaves the same.
  - `seen_clears_done_failed_new_output_but_not_blocked`.
  - `long_command_becomes_working_then_done_or_failed`: `Command(Started(_))` at 0 s, then `ForegroundShell(false)` at 0.5 s; `tick(9 s)` gives Idle; `tick(10 s)` gives Working with `next_deadline() == Some(10 s)` before it. `Finished` with `exit: Some(0)` at 12 s gives Done; with `Some(2)` it gives Failed; with `None` it gives Done (D14).
  - `command_without_foreground_program_never_works` (D15): `Command(Started(_))` at 0 s with only `ForegroundShell(true)` reported, then `tick(60 s)`, gives Idle; a later `ForegroundShell(false)` starts the long-running clock from the `Started` time.
  - `short_command_leaves_no_status`: `Started` at 0, `Finished` with `exit: Some(1)` at 3 s gives Idle.
  - `busy_then_quiet_is_gone_quiet`: with `ForegroundShell(false)`, `Output` at 0, 1, 2, 3 s, then `tick(33 s)` gives GoneQuiet. Output at 0 s only (under `busy_min`), then `tick(40 s)`, gives Idle. With `ForegroundShell(true)`, never GoneQuiet. `Output` or `UserInput` clears GoneQuiet.
  - `output_while_hidden_is_new_output`: `Visible(false)` + `Output` gives NewOutput; `Visible(true)` + `Output` stays Idle; `Seen` clears it.
  - `notification_and_bell_need_a_program_and_no_7501` (D11): Bell with `ForegroundShell(true)` gives Idle. Bell with `ForegroundShell(false)` gives NeedsYou, and `UserInput` clears it. After any `Report`, Bell and Notification change nothing.
  - `next_deadline_is_earliest_pending_timer`.
  - `notify.rs`: `notification_caps_and_strips_controls` (a 300-char title and a 3000-char multi-byte body are cut on char boundaries; `\x1b` and `\n` are removed); `empty_notification_is_none`.
- [ ] **Step 2: Run** `cargo test -p jetty-core status::` and confirm the tests fail to compile (types undefined).
- [ ] **Step 3: Implement** in `status.rs`. Keep records in a `Vec` (≤ 64; linear scan is cheaper than a map at this size), each with a last-updated counter. Derive the status as `loudest` over: records, command state, quiet state, notification state, new-output flag. `message()` comes from the loudest record that has a `msg`, else the notification text.
- [ ] **Step 4: Run** `cargo test -p jetty-core` and record "Passed: N, Failed: 0".
- [ ] **Step 5: Commit** `feat(jetty-core): status engine for terminal attention states`.

### Task 1A: bash `extdebug` and `set -T` do not mark every prompt as a command (#49)

The status engine reads `Started` as "a command is running" (Task 1), so a prompt that emits `133;C` would read as Working (D15 guards it; this task removes the cause). With `extdebug` or `set -T` the `DEBUG` trap is inherited by functions, so it fires inside Jetty's own prompt functions after `__jetty_arm` has set `__jetty_armed` (`crates/jetty-pty/shell-integration/bash/jetty.bash:130-150`), and `__jetty_preexec` emits `133;C` with no command text.

**Files:**
- Modify: `crates/jetty-pty/shell-integration/bash/jetty.bash`, `crates/jetty-pty/tests/shell_integration.rs`, `docs/user/shell-integration.md` (drop the `extdebug`/`set -T` known limit, line 156)

- [ ] **Step 1: Write the failing tests** in `crates/jetty-pty/tests/shell_integration.rs`, with the existing `launch`/`wait_prompt`/`run`/`authentic` helpers (as `bash_survives_set_e` does):
  - `bash_extdebug_prompt_is_not_a_command`: `.bashrc` = `shopt -s extdebug\n`. Two empty lines (`run("")`) give no `CommandStart` mark; then `run("true")` gives exactly one `CommandStart` and a `CommandEnd { exit: Some(0) }`, both authentic.
  - `bash_set_t_prompt_is_not_a_command`: the same with `set -T\n`.
  - `bash_extdebug_with_set_e_and_a_skipping_trap_survives`: `.bashrc` = `shopt -s extdebug\nset -e\ntrap 'false' DEBUG\n` (under `extdebug` a non-zero trap skips the command); `run("echo alive")` returns within the harness timeout and the next prompt appears (no hang); whether `alive` prints is bash's choice, recorded in the ledger.
- [ ] **Step 2: Run** `cargo test -p jetty-pty --test shell_integration bash_` and confirm the first two fail (Step 1b of Task 0 showed why).
- [ ] **Step 3: Fix** `__jetty_debug`: return at once (status untouched) when the trap fires inside one of the script's own functions (`${FUNCNAME[1]-}` starts with `__jetty_`). Never change the user's `extdebug`/`functrace` settings.
- [ ] **Step 4: Run** `cargo test -p jetty-pty` and `cargo test -p jetty-server --test shell_integration`; record the counts. Update `docs/user/shell-integration.md`.
- [ ] **Step 5: Commit** `fix(jetty-pty): bash extdebug and set -T no longer mark every prompt as a command` (body names #49; Task 13 closes it).

### Task 2: Agent port, activity log and consent port (pure)

**Files:**
- Create: `crates/jetty-core/src/agent.rs`, `crates/jetty-core/src/activity.rs`
- Modify: `crates/jetty-core/src/ports.rs` (add `ConsentStore`), `crates/jetty-core/src/lib.rs`, `crates/jetty-core/Cargo.toml` (`[features] conformance = []`)

**Interfaces:**
- Produces in `jetty_core::agent`:
  - Newtypes with validated constructors returning `Result<_, AgentError>` (`thiserror`):
    - `AdapterId` (`[a-z0-9_-]{1,64}`, the profile rule `valid_agent_id` in `crates/jetty-config/src/profiles.rs:111-115` and the wire cap `MAX_AGENT_ID`; `AdapterId::generic()` = `"generic"`, `AdapterId::claude_code()` = `"claude-code"`). The router builds it from `TerminalInfo.agent`; a string that fails validation means no adapter.
    - `AgentSessionId` (1–128 printable ASCII)
    - `ActivityKey` (1–128 bytes, no control characters)
  - `struct ForegroundProcess { pid: u32, name: String, argv: Vec<String>, start_ticks: u64 }`
  - `struct DetectContext { profile_adapter: Option<AdapterId>, foreground: Option<ForegroundProcess>, status_app: Option<String> }`
  - `enum Detection { No, ByProfile, ByProcess, ByStatusApp }`
  - `struct MonitorContext { terminal: TerminalId, cwd: Option<String>, detection: Detection, hooks_per_process: bool, foreground: Option<ForegroundProcess> }`
  - `enum AgentInput { Foreground(Option<ForegroundProcess>), FileRead { path: String, bytes: Vec<u8> }, FileMissing { path: String }, FileAppended { path: String, bytes: Vec<u8> }, FileReset { path: String }, Hook { json: Vec<u8> }, Tick }`
  - `enum WatchFrom { Start, End }`
  - `enum AgentOutput { Title(String), Session(AgentSessionId), Activity(ActivityEvent), ActivityReset, Read { path: String }, Watch { path: String, from: WatchFrom }, Unwatch { path: String } }`
  - `enum ActivityEvent { CommandStarted { key: ActivityKey, command: String, at_unix_ms: Option<u64> }, CommandFinished { key: ActivityKey, outcome: CommandOutcome, output: String, at_unix_ms: Option<u64> } }`
  - `enum CommandOutcome { Passed, Failed { exit: Option<i32> }, Interrupted }`
  - `struct LaunchRequest { terminal: TerminalId, argv: Vec<String> }`, `struct LaunchPlan { args: Vec<String>, env: Vec<(String, String)> }`
  - `struct GlobalIntegration { path: String, addition: String }`: the exact text shown in the dialog.
  - `enum ConsentChoiceCore { Add, NotNow, Never }`: the user's answer, mirrored from the wire type at the server boundary.
  - `enum IntegrationError { Unparsable(String), Unsupported(String) }`
  - Traits (contracts documented per standards §1.3: called on the agent host thread only, must not block or do I/O, must never panic on any input):
    ```rust
    pub trait AgentAdapter: Send + Sync {
        fn id(&self) -> AdapterId;
        fn display_name(&self) -> String;
        fn detect(&self, cx: &DetectContext) -> Detection;
        fn monitor(&self, cx: MonitorContext) -> (Box<dyn AgentMonitor>, Vec<AgentOutput>);
        fn launch_plan(&self, req: &LaunchRequest) -> Option<LaunchPlan>;
        fn resume_command(&self, session: &AgentSessionId) -> Option<Vec<String>>;
        fn global_integration(&self) -> Option<GlobalIntegration>;
        fn integration_present(&self, current: Option<&[u8]>) -> bool;
        fn apply_integration(&self, current: Option<&[u8]>) -> Result<Vec<u8>, IntegrationError>;
    }
    pub trait AgentMonitor: Send {
        fn handle(&mut self, input: AgentInput) -> Vec<AgentOutput>;
    }
    ```
  - `pub mod conformance` (behind `#[cfg(any(test, feature = "conformance"))]`, feature added to `jetty-core/Cargo.toml`): `fn adapter_conformance(a: &dyn AgentAdapter, samples: &[DetectContext])`. It asserts:
    - `id()` round-trips through `AdapterId::new`;
    - `detect` on an empty context is `No`;
    - `monitor(...)` followed by a fixed stream of garbage inputs (empty, random bytes, `FileReset`, `Tick`, unknown paths) never panics and emits no `Activity` from garbage;
    - `apply_integration(Some(b"not json"))` is `Err`, never `Ok`.
- Produces in `jetty_core::activity`:
  - `struct ActivityEntryId(u64)`, `enum EntryState { Running, Passed, Failed { exit: Option<i32> }, Interrupted }`
  - `struct ActivityEntry { id, key: ActivityKey, command: String, state: EntryState, started_unix_ms: Option<u64>, duration_ms: Option<u64>, output: String, output_truncated: bool }`
  - `struct ActivityLimits { max_entries: usize, max_entry_output: usize, max_total_output: usize }`, with `Default` = 500 / 262_144 / 8_388_608 (D4)
  - `struct ActivityLog` with `new(ActivityLimits)`, `apply(&mut self, ev: ActivityEvent) -> Option<ActivityEntryId>` (the changed entry), `reset(&mut self)`, `entries(&self) -> impl Iterator<Item = &ActivityEntry>` (oldest first), `get(&self, id) -> Option<&ActivityEntry>`, `generation(&self) -> u64` (bumped by `reset`)
  - `const MAX_COMMAND_CHARS: usize = 4096` (4096 chars × 4 bytes fits the wire's existing `MAX_COMMAND` = `MAX_COMMAND_LEN` = 16 KiB, `crates/jetty-protocol/src/caps.rs:29`). Unlike the shell tracker, which drops longer text (`command.rs:3-4`), the activity log truncates on a char boundary: an agent's command is shown, never re-run.
- Produces in `jetty_core::ports`: `enum ConsentState { Added, Never }`, and `trait ConsentStore { fn load(&self) -> Result<Vec<(AdapterId, ConsentState)>, StoreError>; fn save(&self, items: &[(AdapterId, ConsentState)]) -> Result<(), StoreError>; }`.

- [ ] **Step 1: Write the failing tests.**
  - `agent.rs`: `adapter_id_validates` (`"claude-code"`, `"my_agent"` and 64 chars ok; `""`, `"Claude"`, 65 chars, `"a b"` rejected); `session_id_rejects_control_and_overlong`.
  - `activity.rs`:
    - `start_then_finish_sets_state_duration_output`: start at 1_000 ms, finish at 5_200 ms with `Failed{exit:Some(1)}` gives `duration_ms == Some(4200)`.
    - `duplicate_start_is_ignored` (hooks plus transcript both report).
    - `finish_for_unknown_key_is_dropped`.
    - `second_finish_is_ignored`.
    - `entry_cap_evicts_oldest`.
    - `entry_output_truncated_at_limit_on_char_boundary` (multi-byte text at the edge).
    - `total_output_budget_drops_oldest_outputs_first` (headers remain).
    - `command_capped_at_4096_chars`.
    - `missing_timestamps_leave_duration_none`.
- [ ] **Step 2: Run** `cargo test -p jetty-core agent:: activity::` and expect compile failures.
- [ ] **Step 3: Implement.** `ActivityLog` uses a `VecDeque<ActivityEntry>` plus a running output total. Look keys up by linear search from the back (recent entries finish first; ≤ 500).
- [ ] **Step 4: Run** `cargo test -p jetty-core` and record the counts.
- [ ] **Step 5: Commit** `feat(jetty-core): message-shaped agent adapter port and activity log`.

### Task 3: OSC 7501, notifications and the capability reply in `jetty-term`

**Files:**
- Create: `crates/jetty-term/src/program_status.rs`, `crates/jetty-term/src/notify.rs`
- Modify: `crates/jetty-term/src/osc.rs`, `crates/jetty-term/src/term.rs`, `crates/jetty-term/src/tests.rs`, `crates/jetty-term/Cargo.toml` (add `base64`; `jetty-core` is already a dependency), root `Cargo.toml` (`base64 = "0.22"` in `[workspace.dependencies]`; 0.22.1 is already in `Cargo.lock`: say so in the commit)

**Interfaces:**
- Consumes: `jetty_core::status::{StatusReport, ReportState, BlockedKind}`, `jetty_core::notify::{TerminalNotification, NotifySource, Urgency, Occasion}`.
- Produces:
  - New `TermEvent` variants (appended after `Shell`): `ProgramStatus(StatusReport)` and `Notification(TerminalNotification)` (one per complete notification). `Bell` already exists.
  - `pub(crate) fn parse_program_status(payload: &[u8]) -> Option<StatusReport>` (payload after `7501;`, never `?`).
  - `notify.rs` (jetty-term): the only parser of OSC 9, 99 and 777.
    - OSC 9: `9;<body>` → `Osc9`, no title. ConEmu's numeric forms (`9;1`, `9;4;…`, any payload starting with digits then `;` or end) are not notifications.
    - OSC 777: `777;notify;<title>;<body>` → `Osc777`; any other `777` subcommand is ignored.
    - OSC 99 (kitty), the title/body subset: `99;<k=v:…>;<payload>`. Keys used: `i` (id, ≤ 64 bytes), `d` (`0` = more chunks follow, default `1`), `p` (`title` default, `body`; any other value, including `?` queries, `icon` and `buttons`, is ignored and never answered), `e` (`1` = payload is base64), `u` (`0`/`1`/`2` → `Low`/`Normal`/`Critical`), `o` (`always`/`unfocused`/`invisible` → `Occasion`; any other value → `None`). `u` and `o` are taken from the chunks of an id, last value wins. OSC 9 and 777 carry `urgency: None, occasion: None`. Chunks with the same `i` accumulate until `d=1`, then emit one `Osc99` event. At most 4 ids are pending per terminal (the oldest is dropped), and a pending id's text is capped as the final event is, so chunks cannot grow memory.
    - Text that is not valid UTF-8 after decoding is replaced lossily, then capped by `TerminalNotification::new`.
  - Capability reply bytes, exactly `ESC ] 7501 ; ? ESC \`.

- [ ] **Step 1: Write the failing tests** in `crates/jetty-term/src/tests.rs` (existing helpers `term()` and `feed()`):
  - `program_status_report_parses_fields`: `ESC]7501;state=blocked:kind=permission:app=claude-code:id=a/b:progress=40:msg=<b64 "Allow rm?">:title=<b64 "fix-auth">ESC\` yields `ProgramStatus` with each field. The same report terminated by BEL yields the same.
  - `program_status_skips_bad_pairs_and_unknown_keys`: `state=done:zzz=1:noequals:=x` yields `Done`.
  - `program_status_requires_known_state`: no `state`, or `state=busy`, yields no event.
  - `program_status_rejects_control_chars_and_oversize`: these yield **no event**:
    - a `msg` decoding to text containing `\n`;
    - `msg` over 2732 encoded bytes;
    - `title` over 192 decoded bytes;
    - `app` with `!`;
    - an id with 9 levels or a 33-byte segment;
    - invalid base64;
    - a whole sequence over 4096 bytes (the scanner buffers up to `MAX_OSC_LEN`, 66 560 bytes, so the 7501 cap is the parser's job).

    An unknown `kind` yields an event with `kind: None`; `progress=101` yields `progress: None`.
  - `program_status_query_gets_reply`: `ESC]7501;?ESC\` yields `PtyWrite(b"\x1b]7501;?\x1b\\")` and no `ProgramStatus`.
  - `program_status_query_reply_precedes_da_reply`: `ESC]7501;?ESC\ESC[c` in **one** `feed` call yields `PtyWrite` events whose first is the 7501 reply and whose second is the DA reply. Repeat with the input split mid-OSC across two feeds.
  - `osc9_text_is_notification_but_conemu_codes_are_not`: `ESC]9;Build finishedBEL` yields `Notification { source: Osc9, title: None, body: "Build finished", urgency: None }`. `ESC]9;4;1;50BEL` and `ESC]9;1BEL` yield none.
  - `osc777_notify_has_title_and_body`: `ESC]777;notify;Claude;Needs inputBEL` yields `Osc777` with title `Claude` and body `Needs input`. `777;other;x` yields none.
  - `osc99_title_and_body_chunks_make_one_notification`: `99;i=1:d=0:p=title;Build` then `99;i=1:d=0:p=body;fin` then `99;i=1:p=body;ished` yields exactly one `Osc99` with title `Build`, body `finished`, after the last chunk only.
  - `osc99_single_chunk_urgency_and_base64`: `ESC]99;;HelloESC\` yields title `Hello` (the default `p` is `title`); `99;u=2:e=1;<b64>` decodes and yields `urgency: Some(Critical)`; `99;o=invisible;x` yields `occasion: Some(Invisible)`, and `o=sometimes` yields `occasion: None`.
  - `osc99_queries_and_other_payloads_are_ignored`: `99;p=?;`, `99;p=icon;…` and `99;p=buttons;…` yield nothing and no `PtyWrite`.
  - `osc99_pending_ids_are_bounded`: 5 ids left open with `d=0` keep 4 pending; finishing the first-opened id yields nothing.
  - `each_notification_is_its_own_event`: two identical OSC 9 sequences in one feed yield two events.
  - `notification_text_is_sanitised_and_capped`.
  - The existing `osc7_*` and shell-mark tests still pass unchanged.
- [ ] **Step 2: Run** `cargo test -p jetty-term` and expect failures.
- [ ] **Step 3: Implement.**
  - Extend `OscScanner::finish` (today: 7 and 133/633) with 9, 99, 777 and 7501, as new `OscEvent` variants. Every other OSC is ignored as today. `parse_program_status` checks the 4096-byte sequence cap itself (`MAX_OSC_LEN` stays as sized for `633;E`).
  - **Ordering:** today `TermState::feed` advances the parser, drains alacritty's events (the DA reply arrives as `Event::PtyWrite`), then scans (`term.rs:136-152`), so a 7501 reply would follow the DA reply. Instead the scanner runs over `bytes` **before** `parser.advance` and records the end offset of every capability query. `feed` then advances the parser in segments split at those offsets, pushing each query's `PtyWrite` between segments. Bytes with no query take the existing single-`advance` path (no extra work on the hot path). `Feeder::route` (`crates/jetty-pty/src/feed.rs:131-142`) queues `PtyWrite`s in event order, so the byte order of queries is kept end to end.
  - Base64 uses the `base64` crate's standard engine with optional padding.
- [ ] **Step 4: Run** `cargo test -p jetty-term` and record the counts. Run `cargo test -p jetty-pty` (the `feed.rs` tests route `PtyWrite` to the writer) and record those counts too.
- [ ] **Step 5: Commit** `feat(jetty-term): OSC 7501 program status, notifications and capability reply`.

### Task 4: Wire types for status, activity, consent and reopen

**Files:**
- Modify: `crates/jetty-protocol/src/messages.rs`, `crates/jetty-protocol/src/caps.rs`, `crates/jetty-protocol/src/lib.rs` (re-exports, `PROTO_VERSION` and its doc list), `crates/jetty-protocol/tests/golden.rs`

**Interfaces:**
- Produces (all `#[non_exhaustive]`, `Default` where a struct, appended per ADR-0012):
  - `enum StatusView { Idle, NewOutput, Working, GoneQuiet, Done, Failed, NeedsYou }` (default `Idle`)
  - `struct AgentView { adapter: String, name: String, title: Option<String>, session_id: Option<String> }`
  - `struct TerminalView { id: TerminalId, status: StatusView, status_msg: Option<String>, agent: Option<AgentView> }`
  - `TabView.status: StatusView` (new last field, after `focused`). `WorkspaceView.terminals: Vec<TerminalView>` (new last field, after `scratch`; one entry per terminal of `Workspace::terminals()`, the scratch terminal included).
  - `enum EntryStateView { Running, Passed, Failed { exit: Option<i32> }, Interrupted }`
  - `struct ActivityEntryView { id: u64, command: String, state: EntryStateView, started_unix_ms: Option<u64>, duration_ms: Option<u64>, output_bytes: u32, output_truncated: bool }`
  - `struct ConsentView { adapter: String, agent_name: String, path: String, addition: String }`
  - `enum ConsentChoice { Add, NotNow, Never }`
  - D13 (#47): `SessionView.profile: Option<String>` (new last field, after `last_command`; ≤ 256 chars like `LaunchSpec.profile`) and `ClientMsg::ReopenClosed.launch: Option<LaunchSpec>` (new last field, after `rerun`; validated as `Launch` is).
  - `enum NotifySourceView { Osc9, Osc99, Osc777 }`, `enum UrgencyView { Low, Normal, Critical }`, `enum OccasionView { Always, Unfocused, Invisible }`, `struct NotificationView { term: TerminalId, source: NotifySourceView, title: Option<String>, body: String, urgency: Option<UrgencyView>, occasion: Option<OccasionView> }` (the Overview plan's input).
  - `ServerMsg` appended (variants 11–14 if `TabDropOffered` = 10 is still last):
    - `Activity { term: TerminalId, reset: bool, entries: Vec<ActivityEntryView> }`: upserts by `id`; `reset` empties the list first.
    - `ActivityOutput { term: TerminalId, entry: u64, text: String, truncated: bool }`
    - `ConsentRequest(ConsentView)`
    - `TerminalNotification(NotificationView)`: one per event, never merged.
  - `ClientMsg` appended (variants 30, 31, 32 if `Launch` = 29 is still last): `MarkSeen { term: TerminalId }`, `ActivityOutput { term: TerminalId, entry: u64 }`, `Consent { adapter: String, choice: ConsentChoice }`
  - Caps (`caps.rs` constants, re-exported). Reused: `MAX_COMMAND` (16 KiB, `ActivityEntryView.command`) and `MAX_AGENT_ID` (64, `AgentView.adapter`, `ConsentView.adapter`, `ClientMsg::Consent.adapter`). New:
    - `MAX_STATUS_MSG = 2048` bytes
    - `MAX_ACTIVITY_ENTRIES = 1000` per message
    - `MAX_ACTIVITY_OUTPUT = 1_048_576`
    - `MAX_CONSENT_TEXT = 16_384`
    - `MAX_NOTIFY_TITLE = 256` (equal to `MAX_TITLE`) and `MAX_NOTIFY_BODY = 2048`, pinned equal to the core constants by a test in `jetty-server`, which sees both crates

    Enforced in `validate_server_msg` and `validate_client_msg`.
  - `PROTO_VERSION`: the value on `main` + 1 when this branch lands (Global Constraints). The doc list (`lib.rs:30-36`) gains one line naming these changes.

- [ ] **Step 1: Write the failing tests.**
  - `golden.rs`: rename `proto_version_is_5` to the new number. Add pinned bytes for `ClientMsg::MarkSeen { term: 7 }`, for `ServerMsg::Activity` with one `Failed { exit: Some(1) }` entry, for a `Workspace` view with one tab whose `status` is `NeedsYou`, and for `ReopenClosed` with a `launch`, and for a `TerminalNotification` with a title, `urgency: Some(Critical)` and `occasion: Some(Unfocused)`; update the existing `ReopenClosed` and `Workspace` pins (golden.rs:136, 195-202) for the appended fields. Move both "last variant" pins (lines 111-112 and 203-209) to the new last variants. Write the expected hex from the encoding (postcard varint layout); never paste observed output unchecked.
  - `caps.rs` tests: `activity_caps_enforced` (1001 entries rejected; a 16_385-byte command rejected; 1 MiB + 1 output rejected), `consent_caps_enforced`, `notification_caps_enforced`, `adapter_id_cap_enforced_on_client_consent` (`MAX_AGENT_ID`), `reopen_launch_is_validated_like_launch`.
  - In `messages.rs` tests: round-trip every new variant.
- [ ] **Step 2: Run** `cargo test -p jetty-protocol` and expect failures.
- [ ] **Step 3: Implement** the types and caps.
- [ ] **Step 4:** Add `launch: None` where `ClientMsg::ReopenClosed` is built and `..` where it is destructured (`grep -rn 'ReopenClosed {' crates`: `router/commands.rs:124`, `jetty-ui/src/app/commands.rs:774, 1028-1047`, `tests/lifecycle.rs:66`, `tests/shell_integration.rs:153`); Task 9A uses the field. New `ServerMsg`/`ClientMsg` variants fall into the existing wildcard arms. Run `cargo test --workspace` and record the counts.
- [ ] **Step 5: Commit** `feat(jetty-protocol): status, activity, consent and reopen-with-profile messages (proto N)`.

### Task 5: Foreground process identity

**Files:**
- Modify: `crates/jetty-platform/src/proc.rs`, `crates/jetty-platform/src/lib.rs`, `crates/jetty-pty/src/spawn.rs` (the `TerminalIo` trait, line 99), `crates/jetty-pty/src/io.rs` (`impl TerminalIo for TerminalHandle`, line 210), `crates/jetty-pty/tests/pty.rs`, and every fake `TerminalIo` (`grep -rn 'impl TerminalIo' crates`: `crates/jetty-server/tests/isolation.rs:28` `PanickingIo` on fccc12f)

**Interfaces:**
- Produces:
  - `jetty_platform::ProcIdentity { name: String, argv: Vec<String>, start_ticks: u64 }`
  - `jetty_platform::proc_identity(pid: u32) -> Option<ProcIdentity>`: the name from the existing `process_name` (`/proc/<pid>/comm`, `crates/jetty-platform/src/proc.rs:199`), then `/proc/<pid>/cmdline` (NUL-split, ≤ 64 KiB, ≤ 256 args, lossy UTF-8) and field 22 of `/proc/<pid>/stat` (parse after the last `)`).
  - `TerminalIo::foreground_pid(&self) -> Option<u32>`: the foreground process group leader, `None` after exit. Cheap: one ioctl, no file read.

- [ ] **Step 1: Write the failing tests.**
  - `jetty-platform` unit test `proc_identity_of_self`: for `std::process::id()`, `name` is non-empty, `argv[0]` ends with the test binary's name, `start_ticks > 0`.
  - `proc_identity_parses_comm_with_parens_and_spaces`: test the stat parser with `123 (a) b) S …`.
  - `proc_identity_of_missing_pid_is_none`.
  - `crates/jetty-pty/tests/pty.rs` test `foreground_pid_follows_child` (beside `foreground_is_shell_false_while_sleep_runs`, line 138): in a real PTY shell, `foreground_pid()` equals the shell's pid; after typing `sleep 5\r` it becomes a different pid whose `proc_identity` name is `sleep`.
- [ ] **Step 2: Run** `cargo test -p jetty-platform -p jetty-pty` and expect failures.
- [ ] **Step 3: Implement.** `foreground_pid` reuses the `process_group_leader()` call `foreground_is_shell` already makes (`io.rs:243-249`, the master lock held for one ioctl), guarded by `pidfd.has_exited()` the way `cwd()` is (`io.rs:251-257`).
- [ ] **Step 4: Run** `cargo test --workspace` and record the counts.
- [ ] **Step 5: Commit** `feat(jetty-pty,jetty-platform): foreground process identity`.

### Task 6: Status in the server and on the wire

**Files:**
- Create: `crates/jetty-server/src/router/status.rs`, `crates/jetty-server/src/output_activity.rs`, `crates/jetty-server/tests/status.rs`
- Modify: `crates/jetty-server/src/router.rs` (fields, the poll call, `Router::new` takes the server start `Instant`), `crates/jetty-server/src/router/commands.rs` (`term_events` arms, `Input`/`Paste`/`MarkSeen`), `crates/jetty-server/src/router/launch.rs` (`on_command_event`), `crates/jetty-server/src/damage.rs` (`ServerSink`), `crates/jetty-server/src/view.rs`, `crates/jetty-server/src/lib.rs` (`ServerConfig.status`), `crates/jetty-server/tests/common/mod.rs` (default `status` in the test config, line 85), `crates/jetty-config/src/settings.rs`, `crates/jetty-config/src/lib.rs`, `apps/server/src/main.rs`

**Interfaces:**
- Consumes: Task 1 `StatusEngine`, Task 3 `TermEvent::{ProgramStatus, Notification, Bell}`, Task 4 views, Task 5 `foreground_pid`.
- Produces:
  - `jetty_config::StatusSettings { long_running_secs: u32, quiet_after_secs: u32, busy_min_secs: u32 }` under `[status]` in `Settings` (appended after `shell_integration`, `crates/jetty-config/src/settings.rs:222-244`; `#[serde(default, deny_unknown_fields)]` like `ShellIntegrationSettings`; each value 1..=86_400, else `ConfigError::Invalid`). `apps/server` converts it to `StatusThresholds` beside `shell_integration` (`apps/server/src/main.rs:104-107, 142-152`). The server reads `config.toml` once at start (ADR-0016 Context); live reload of server settings is an issue filed in Task 13.
  - `ServerConfig.status: StatusThresholds`.
  - `pub(crate) struct OutputActivity`: per-terminal `AtomicU64` counters behind a `parking_lot::RwLock<HashMap<TerminalId, Arc<AtomicU64>>>`. Methods: `register(t)`, `forget(t)`, `bump(t)` (read lock + `fetch_add(1, Relaxed)`, called from `ServerSink::damaged`), and `changed_since(t, last: &mut u64) -> bool`.
  - `pub(crate) struct StatusBoard` in `router/status.rs`: owns `HashMap<TerminalId, StatusEngine>`. Methods:
    - `apply(t, StatusInput, now) -> bool`
    - `tick_all(now) -> Vec<TerminalId>` (changed terminals)
    - `next_deadline() -> Option<Duration>`
    - `status(t) -> Status`, `message(t) -> Option<&str>`
    - `tab_status(tab: &Tab) -> Status`: `loudest` over the tab's terminals, spec §5.2.
  - Router behaviour:
    - `term_events` (`router/commands.rs:240-279`) maps `ProgramStatus` to `Report`, `Bell` to `Bell` (it falls in the `_` arm today), and `Notification(n)` to `StatusInput::Notification(n.status_text())` **and** to one `ServerMsg::TerminalNotification` for the window whose workspace holds the terminal (`Client.terms`), subject to the D17 guard. A terminal no window holds drops it (the Overview plan decides otherwise). Clients ignore the message until the Overview plan (wildcard arm in `crates/jetty-ui/src/app/session.rs:112-143`).
    - `on_command_event` (`router/launch.rs:148`) feeds every `CommandEvent` to `StatusInput::Command` before its re-run handling. All of a terminal's tracker events count, trusted or not: status labels, it never runs anything.
    - `ClientMsg::Input` and `Paste` feed `UserInput`.
    - The poll tick samples `OutputActivity` into `Output`, the foreground pid into `ForegroundShell(pid == shell)`, and runs `tick_all`, for **every live terminal**, attached or not. Today `poll_busy_all` (`router.rs:559`) walks attached clients only and `Router::next` waits with no timeout while no client is attached (`router.rs:210-215`); `next` now takes a deadline whenever the model has a live terminal, and the status poll is its own function in `router/status.rs`, called beside `poll_busy_all` in `run` (`router.rs:186-189`).
    - `refresh` publishes `Visible(true/false)` for terminals entering or leaving a client's active tab.
    - `ClientMsg::MarkSeen` feeds `Seen` (only for terminals the client owns).
    - `Router::next_wake` (`router/windows.rs:104-110`) also takes `StatusBoard::next_deadline()`.
    - The scratch terminal has a status like any terminal (D16); `tab_status` covers tab terminals only.
    - A status change refreshes the owning workspace only if that terminal's `TerminalView` or its tab's `status` changed.
  - `view.rs`: `workspace_view(wk, model, cwd_of)` (`view.rs:11`) fills `TabView.status` and `WorkspaceView.terminals`. Bundle `cwd_of` (`CwdOf<'a>`, `view.rs:8`) and `status: &StatusBoard` into a `ViewInputs<'a>` struct, which Task 9 and #14 extend instead of adding parameters.

- [ ] **Step 1: Write the failing tests.**
  - `router/status.rs` unit tests:
    - `tab_status_is_loudest_terminal`: a split tab, one terminal Working and one Done, gives Done.
    - `output_flood_sets_new_output_once`: an invisible terminal with `bump` called 10_000 times between two ticks yields exactly one change, to NewOutput.
  - `output_activity.rs`: `bump_on_unregistered_terminal_is_a_noop`.
  - `crates/jetty-server/tests/status.rs` (uses `TestServer::start` and `attach` from `tests/common`, real shell):
    - `osc7501_blocked_reaches_tab_status`: `type_str` `printf '\033]7501;state=blocked:app=demo\033\\'\r`, then `wait_workspace` until `tabs[0].status == StatusView::NeedsYou` and `terminals[0].status_msg == None`.
    - `capability_query_is_answered_in_band`: run `printf '\033]7501;?\033\\'; read -rs -t 2 -d '\\' r; printf '%q\n' "$r"`. bash reads its own terminal's reply; the test config's shell is `/bin/sh` (`tests/common/mod.rs:85`), so use `TestServer::start_with_config(|c| c.shell = vec!["bash".into(), "--norc".into()])`. Assert the screen shows `7501`.
    - `program_notification_reaches_its_window_once_per_event`: `printf '\033]777;notify;T;B\a\033]777;notify;T;B\a'` gives exactly two `TerminalNotification`s with `term`, `source: Osc777`, title `T`, body `B` to the owning window and none to a second window; 20 in a burst give 10 (D17).
    - `long_command_marks_reach_working_then_done`: with integration on (the test default) and `c.status.long_running = 1 s`, run `sleep 2` in bash; the tab goes Working, then Done after the prompt.
    - `mark_seen_clears_done_for_owner_only`: a second window (its own client connection, ADR-0014) sending `MarkSeen` for a terminal outside its workspace changes nothing.
    - `program_exit_drops_working`: `printf '…state=working…'; sleep 1` inside `sh -c`. Once the foreground is back to the shell, the status returns to Idle within 2 polls.
  - `jetty-config` test `status_settings_validate_ranges`.
- [ ] **Step 2: Run** `cargo test -p jetty-server -p jetty-config` and expect failures.
- [ ] **Step 3: Implement** per the Interfaces block. `router.rs` is 668 lines on fccc12f (#50 proposes moving `spawn` out): add no logic there; the glue goes in `router/status.rs`.
- [ ] **Step 4: Run** `cargo test --workspace` and record the counts.
- [ ] **Step 5: Commit** `feat(jetty-server): status engine per terminal, tab status on the wire`.

### Task 7: `jetty-agents` crate: generic and Claude Code adapters (pure logic)

**Files:**
- Create: `crates/jetty-agents/Cargo.toml` (deps: `jetty-core` with feature `conformance` for dev, `serde`, `serde_json` with `preserve_order`, `thiserror`, `tracing`), `crates/jetty-agents/src/lib.rs`, `src/generic.rs`, `src/claude/mod.rs`, `src/claude/transcript.rs`, `src/claude/pidfile.rs`, `src/claude/hooks.rs`, `tests/conformance.rs`, `tests/fixtures/claude/*.jsonl` (synthetic, written by hand, never copied)
- Modify: root `Cargo.toml` (`jetty-agents` path dep; `serde_json` gains `features = ["preserve_order"]` only in this crate's `Cargo.toml`), `docs/engineering/standards.md` §2 Serde line (D9: "…and `jetty-agents`, which parses agents' JSON formats")

**Interfaces:**
- Consumes: Task 2 port.
- Produces:
  - `GenericAdapter::new() -> GenericAdapter`. Id `generic`. Detection `ByProfile` for profile id `generic`, `ByStatusApp` for any `status_app`, else `No`. Its monitor emits nothing (the router names the tab from the OSC 7501 root title, D10). No launch plan, no integration.
  - `ClaudeConfig { config_dir: PathBuf, hook_command: Vec<String> }`, built in `apps/server` from `CLAUDE_CONFIG_DIR` or `~/.claude` and `current_exe()`. `ClaudeCodeAdapter::new(ClaudeConfig)`. Id `claude-code`, display name `Claude Code`.
  - Detection order: profile id `claude-code` gives `ByProfile`. A foreground `name == "claude"`, or `argv[0]`'s file name `claude`, or `argv[1]` ending in `/claude` or `/cli.js` with `name == "node"` (npm installs, *verify*), gives `ByProcess`. `status_app == "claude-code"` gives `ByStatusApp`.
  - Monitor rules:
    - On start with `ByProcess` it emits `Read { config_dir/sessions/<pid>.json }`.
    - From the pidfile: `Session(sessionId)` and `Title(name)` (only if `nameSource` is present or the name isn't empty), then `Watch { transcript, from: Start }`. Transcript path: `config_dir/projects/<encode(cwd)>/<id>.jsonl` if it exists, else via a `Read` of `config_dir/projects`, a directory listing the host supplies as newline-separated names in `FileRead`, to find `*/<id>.jsonl`.
    - On `Tick` it re-reads the pidfile every 2 s (D8); a changed `sessionId` gives `ActivityReset`, `Unwatch` old, `Watch` new.
    - `ByStatusApp` alone emits **no** reads (Review Focus 3).
    - `Hook` input: `SessionStart` gives `Session`, plus `Watch transcript_path` if it is inside `config_dir/projects` after lexical normalisation (no `..`), else it is ignored and logged. `source=clear|resume|fork` with a new id gives `ActivityReset` first. `PreToolUse`/`PostToolUse`/`PostToolUseFailure` with `tool_name == "Bash"` give `Activity` keyed by `tool_use_id`. `PostToolUseFailure` exit comes from a leading `Exit code (\d+)`.
  - `pub fn encode_project_dir(cwd: &str) -> String`: every non-ASCII-alphanumeric byte becomes `-`. Paths over 200 characters return `None` (documented as hashed; don't guess, fall back to the listing).
  - `transcript.rs`: `struct TranscriptParser`, with `fn feed(&mut self, bytes: &[u8]) -> Vec<ActivityEvent>` and `fn names(&self) -> Option<&str>` (last `customTitle`, else `aiTitle`). It buffers a partial last line (≤ 16 MiB; a longer line is skipped up to its newline). Rules:
    - `assistant` `tool_use` with `name == "Bash"` and string `input.command` gives `CommandStarted`;
    - `user` `tool_result` for a known id gives `CommandFinished`. `is_error == false` is `Passed`. `toolUseResult.interrupted == true` is `Interrupted`. `is_error == true` is `Failed{exit}` with exit from a leading `Exit code N`, else `None`.
    - Output: `toolUseResult.stdout` + `"\n"` + `stderr` when it's an object, else the `content` string or the concatenated text items.
    - `timestamp` is parsed by hand (`YYYY-MM-DDTHH:MM:SS(.sss)?Z`) to unix ms; anything else gives `None`.
    - Lines with `isSidechain == true` are skipped (D7). Every other line or shape is ignored.
  - `hooks.rs`:
    - `fn hook_settings_json(hook_command: &[String]) -> String`: the `{"hooks":{…}}` block. Events `SessionStart`, `SessionEnd`, `Notification`, `Stop` with no matcher; `PreToolUse`, `PostToolUse`, `PostToolUseFailure` with `"matcher":"Bash"`. Each entry is `{"type":"command","command":<cmd>,"async":true}`. The `<cmd>` for global settings is the D12 guarded form.
    - `launch_plan` returns `args = ["--settings", <hook_settings_json>]`.
    - `fn merge_hooks(current: Option<&[u8]>, addition: &str) -> Result<Vec<u8>, IntegrationError>`: parse with `preserve_order`; the top level must be an object (else `Unparsable`). Append Jetty's entries to each event's array, keeping the user's entries. Skip an event whose array already holds a command containing `jetty-server hook` (idempotent). Pretty-print with 2-space indent and a trailing newline.
    - `fn hooks_present(current) -> bool`.
    - `reduce_hook_payload(&[u8]) -> Option<Vec<u8>>`: keeps `hook_event_name, session_id, transcript_path, cwd, source, reason, tool_name, tool_use_id, notification_type`, plus `message` and the first line of `error`, each ≤ 2048 chars. Used by the hook client (Task 8).
  - `resume_command(id)` gives `["claude", "--resume", id]`.

- [ ] **Step 1: Write the failing tests** (fixtures are synthetic JSONL lines built with the shapes in the Research table):
  - `transcript_bash_start_and_finish`: a pass with duration 4200 ms; a fail with `Exit code 2` gives `Failed{exit:Some(2)}`; a permission-denied-shaped error gives `Failed{exit:None}`; `interrupted:true` gives `Interrupted`.
  - `transcript_partial_line_is_buffered`: feed one line split at every byte offset and get the same events.
  - `transcript_ignores_unknown_and_garbage`: unknown `type`, a JSON array line, `null`, invalid UTF-8, an empty line, a non-Bash `tool_use`, and a `tool_result` for an unknown id all yield nothing and no panic.
  - `transcript_skips_oversized_line_and_recovers`: a 17 MiB line, then a valid line, yields only the valid line's events.
  - `transcript_skips_sidechain`.
  - `transcript_names_prefer_custom_title`.
  - `encode_project_dir_matches_docs`: `/home/a/x.y/.claude/w` gives `-home-a-x-y--claude-w`.
  - `merge_into_missing_file`, `merge_keeps_user_hooks_and_order`, `merge_is_idempotent`, `merge_rejects_invalid_json_and_non_object`.
  - `launch_plan_passes_settings_json`: the args parse back as JSON with all 7 events and `async: true`.
  - `hook_payload_reduction_drops_tool_response`: a payload with a 5 MB `tool_response.stdout` reduces to < 4 KiB and keeps `tool_use_id`.
  - `hook_transcript_outside_config_dir_is_ignored`: `transcript_path = "/etc/passwd"` and `"<config>/projects/../../x"` emit no `Watch`.
  - `spoofed_status_app_emits_no_reads`: a monitor started with `Detection::ByStatusApp` emits no `Read`/`Watch`.
  - `session_switch_resets_activity`: a pidfile re-read with a new id gives `ActivityReset`, `Unwatch`, `Watch` in that order.
  - `tests/conformance.rs`: `adapter_conformance` for both adapters.
- [ ] **Step 2: Run** `cargo test -p jetty-agents` and expect failures.
- [ ] **Step 3: Implement** per the Interfaces block. Every `serde_json` access goes through `Value::get`/`as_*`; never use typed structs with required fields (format drift).
- [ ] **Step 4: Run** `cargo test --workspace` and `cargo deny check`; record the counts.
- [ ] **Step 5: Commit** `feat(jetty-agents): generic and Claude Code adapters` (body: the D9 standards change, and serde_json/indexmap already in the lockfile).

### Task 8: Agent host thread, hook socket, consent store, hook client

**Files:**
- Create: `crates/jetty-agents/src/service.rs`, `src/host.rs`, `src/hook_listener.rs`, `src/settings_write.rs`, `crates/jetty-persist/src/consent.rs`
- Modify: `crates/jetty-agents/src/lib.rs`, `crates/jetty-agents/Cargo.toml` (+ `jetty-platform`, `crossbeam-channel`), `crates/jetty-persist/src/lib.rs`, `apps/server/src/main.rs`, `apps/server/Cargo.toml` (+ `jetty-agents`, `serde_json`)

**Interfaces:**
- Consumes: Tasks 2, 5, 7.
- Produces:
  - `enum AgentCmd`:
    - `TerminalStarted { terminal: TerminalId, cwd: Option<String>, profile_adapter: Option<AdapterId> }`
    - `Foreground { terminal: TerminalId, pid: Option<u32> }`
    - `StatusApp { terminal: TerminalId, app: String }`
    - `TerminalEnded { terminal: TerminalId }`
    - `Consent { adapter: AdapterId, choice: ConsentChoiceCore }` (a core-side mirror enum `Add | NotNow | Never` in `jetty_core::agent`)
  - `enum AgentEvent`:
    - `Detected { terminal, adapter: AdapterId, name: String }`, `Ended { terminal }`
    - `Title { terminal, title: String }`, `Session { terminal, session: AgentSessionId }`
    - `Activity { terminal, event: ActivityEvent }`, `ActivityReset { terminal }`
    - `ConsentNeeded { terminal, adapter: AdapterId, agent_name: String, integration: GlobalIntegration }`
    - `Notice(String)`
  - `trait AgentSink: Send + Sync { fn event(&self, ev: AgentEvent); }`: must not block; the server's impl sends on the router's unbounded channel.
  - `trait AgentService: Send + Sync { fn send(&self, cmd: AgentCmd); fn launch_plan(&self, adapter: &AdapterId, req: &LaunchRequest) -> Option<LaunchPlan>; }`. `send` never blocks; `launch_plan` is pure and fast (callable on the router thread).
  - `AgentHost::start(adapters: Vec<Arc<dyn AgentAdapter>>, consent: Box<dyn ConsentStore + Send>, hook_socket: Option<PathBuf>, sink: Arc<dyn AgentSink>) -> Result<Arc<AgentHost>, AgentsError>` (`AgentsError`: the crate's `thiserror` enum; `Listen` and `Thread` variants carry the path or thread name). `AgentHost` implements `AgentService`. Thread `jetty-agents`:
    - It runs detection when `Foreground`/`StatusApp` changes, reading `proc_identity` on this thread only. Generic is tried last.
    - It runs monitors and executes `Read`/`Watch`/`Unwatch`. A directory path is answered with sorted entry names; reads are capped at 64 MiB.
    - It polls watched files every 250 ms: size grew means `FileAppended` (read only the new bytes); size shrank or inode changed means `FileReset` and re-read from the start.
    - It sends `Tick` every 2 s.
    - Consent: on `Detected` by **process**, unless `hooks_per_process`, it checks `integration_present(read(path))`. If absent and the stored state is neither `Never` nor `Added`, and not "not now" in memory (D5), it emits `ConsentNeeded` once per server run per adapter.
    - On `Consent{Add}` it calls `settings_write::apply(path, adapter)`: read the file (following a symlink to its target), `apply_integration`, write `<target>.jetty-backup-<unix>` with the original bytes, write a temp file in the same folder with the original mode, `fsync`, rename over the target, re-read and verify `integration_present`. Any failure emits `Notice` and leaves the original untouched. It then stores `Added`.
  - `hook_listener`: `listen_at(hook_socket)` (`jetty-platform`), one accept thread. Each connection gets a short thread that checks `peer_is_us` and reads one line ≤ 64 KiB with a 2 s timeout (standards §1.5). The line is `{"terminal":<u64>,"event":{…reduced…}}`; it becomes a monitor `Hook{json}` for that terminal if the terminal has a monitor.
  - `jetty_persist::JsonConsentStore::new(dir)`: `agent-consent.json`, `{"version":1,"items":[{"adapter":"claude-code","state":"never"}]}`, written with `atomic::write_atomic` and quarantined with `atomic::quarantine` when corrupt, as `JsonClientStateStore` does (`crates/jetty-persist/src/client_state.rs`).
  - `apps/server`: `jetty-server hook` subcommand, one more arm of `match args.as_slice()` (`apps/server/src/main.rs:38`); it runs before `init_tracing` and never daemonizes. It reads stdin (≤ 16 MiB), calls `reduce_hook_payload`, and reads `JETTY_TERMINAL_ID` and `JETTY_HOOK_SOCKET`. It connects with `connect_at` (verifying the server's peer uid), writes one line, and **always exits 0**. Missing variables, a connect failure, or a timeout over 1 s exit silently. `serve()` builds `ClaudeCodeAdapter` + `GenericAdapter`, `JsonConsentStore::new(&state_dir())`, and `AgentHost` with `hook_socket = runtime_dir()/hooks.sock` (beside `shell-integration`, `main.rs:131`), after the server lock is taken (`main.rs:116-123`) so a second server never steals the hook socket. A server stopped for incompatibility (ADR-0015) takes its socket with it; the hook client then exits 0 silently.

- [ ] **Step 1: Write the failing tests** (`crates/jetty-agents/tests/host.rs`; a temp `config_dir` with synthetic `sessions/<pid>.json` using `std::process::id()` and a synthetic transcript; a recording `AgentSink` over a channel; waits use channel timeouts, never sleeps):
  - `detects_claude_by_process_and_streams_transcript`: append two lines after start and receive `Activity` events in order within 2 s.
  - `transcript_truncation_resets_and_rereads`.
  - `spoofed_app_without_local_process_reads_nothing`: `StatusApp{app:"claude-code"}` yields `Detected` (by status app) and no file is opened (use a `config_dir` with mode 000 and assert no `Notice`, no `Activity`).
  - `consent_needed_once_and_never_persists`: `Never` written to the store gives no `ConsentNeeded` after a restart.
  - `settings_write_backs_up_and_is_idempotent`, `settings_write_keeps_symlink_and_mode`, `settings_write_refuses_invalid_json` (the file is unchanged byte for byte, and a `Notice` is emitted).
  - `settings_write_failure_leaves_original` (read-only folder).
  - `hook_socket_rejects_oversize_and_slow_peers`: a 65 KiB line is dropped; a peer silent for 3 s is dropped without blocking a second peer.
  - `jetty-persist` test `consent_store_round_trips_and_quarantines_corrupt`.
  - `apps/server` test (in `main.rs` `mod tests`) `hook_client_exits_zero_without_env`.
- [ ] **Step 2: Run** `cargo test -p jetty-agents -p jetty-persist -p jetty-server-app` and expect failures.
- [ ] **Step 3: Implement** per the Interfaces block. The host loop is `crossbeam_channel::select!` over the command receiver and a `tick(250 ms)`.
- [ ] **Step 4: Run** `cargo test --workspace` and record the counts.
- [ ] **Step 5: Commit** `feat(jetty-agents): agent host, hook socket and consented settings write`.

### Task 9: Agents in the router: detection, titles, session ids, activity, consent relay

**Files:**
- Create: `crates/jetty-server/src/router/agents.rs`, `crates/jetty-server/tests/agents.rs`
- Modify: `crates/jetty-server/src/router.rs` (`RouterMsg::Agent(AgentEvent)`, fields), `crates/jetty-server/src/router/commands.rs` (new client messages), `crates/jetty-server/src/router/launch.rs` (`spawn_command`, `shell_spec`), `crates/jetty-server/src/view.rs`, `crates/jetty-server/src/lib.rs` (`ServerConfig.agents: Arc<dyn AgentService>`, `ServerConfig.hook_socket: Option<String>`), `crates/jetty-server/Cargo.toml` (+ `jetty-agents`), `crates/jetty-core/src/model.rs`, `crates/jetty-core/src/lifecycle.rs`, `crates/jetty-core/src/session.rs`, `crates/jetty-persist/src/store.rs`, `crates/jetty-server/tests/common/mod.rs` (a no-op `AgentService` default in the test config), `apps/server/src/main.rs`

**Interfaces:**
- Consumes: Tasks 2, 4, 6, 8.
- Produces:
  - `jetty_core::model::AgentInfo { adapter: AdapterId, name: String, title: Option<String>, session: Option<AgentSessionId> }` and `TerminalInfo.detected: Option<AgentInfo>` (the detected agent; `TerminalInfo.agent: Option<String>` stays the launch's adapter id, `model.rs:52-53`). `Model::set_detected_agent(t, Option<AgentInfo>)`, `Model::set_agent_title(t, String)`, `Model::set_agent_session(t, AgentSessionId)`.
  - `SessionRecord.agent: Option<AgentSessionRef { adapter: AdapterId, session: AgentSessionId }>`, filled at close when known (spec §5.1, §9), in the record built at `crates/jetty-core/src/lifecycle.rs:169-175`, beside Task 9A's `profile`. `JsonSessionStore` reads files without the field and writes it only when present (`#[serde(default, skip_serializing_if = "Option::is_none")]`, as `last_command` at `crates/jetty-persist/src/store.rs:41`; `VERSION` stays 1). It feeds v2's resume; #47's reopen uses `profile` (Task 9A).
  - The router spawns every terminal with env `JETTY_TERMINAL_ID=<id>` and, if set, `JETTY_HOOK_SOCKET=<path>`, added after the launch's env in both `shell_spec` (`router/launch.rs:83-104`) and `spawn_command` (`router/launch.rs:107-127`) so a profile cannot override them, as the integration variables are. It sends `TerminalStarted` (with `profile_adapter` = `AdapterId::new(TerminalInfo.agent)`), `Foreground` on each change of `foreground_pid`, `StatusApp` when a `StatusEngine::app()` first appears or changes, and `TerminalEnded`.
  - `router/agents.rs` holds `HashMap<TerminalId, ActivityLog>` and applies `AgentEvent`s:
    - `Activity` gives `ActivityLog::apply` and, for the client owning the terminal, `ServerMsg::Activity { reset: false, entries: [changed] }`.
    - `ActivityReset` gives `reset` plus `Activity { reset: true, entries: [] }`.
    - When a terminal enters a client's `terms`, it sends that client a full `Activity { reset: true, entries: all }`.
    - `ClientMsg::ActivityOutput` answers `ServerMsg::ActivityOutput` for owned terminals only.
    - A terminal "belongs to" the window whose `Client.terms` holds it (`router.rs:73-75`: every terminal of its workspace, scratch included). A tab moved between windows (`MoveTabToNewWindow`, a claimed drop; ADR-0014) enters the new window's `terms`, so that window gets the full snapshot.
    - `ConsentNeeded` goes to the window the terminal belongs to as `ServerMsg::ConsentRequest`. If no window holds it (its workspace is detached), the request is held until one attaches, at most one per adapter.
    - `ClientMsg::Consent` gives `AgentCmd::Consent`. `Notice` is broadcast.
  - Launch-plan hook: `fn agent_launch(&self, adapter: Option<&AdapterId>, argv: &mut Vec<String>, env: &mut Vec<(String, String)>)` in `router/agents.rs`, called from `spawn_command` (`router/launch.rs:107`) on the profile's `launch.command` **before** `wrap_in_shell`, with the adapter from `Launch.agent`. The built-in `Claude Code here` profile thus starts `claude --settings <hooks json>`. A shell launch (no command) gets no launch plan.
  - `view.rs`: `TerminalView.agent` from `AgentInfo`. `tab_title` (`view.rs:43`) order (D10): custom title, agent name/title, `StatusEngine::title()` (through `ViewInputs`), program title, folder, `terminal`. No branch text joins the title (#14 adds its own field).

- [ ] **Step 1: Write the failing tests.**
  - `view.rs` unit test `agent_name_beats_program_title_but_not_custom`.
  - `jetty-core` `session.rs` test `record_carries_agent_session`; `jetty-persist` test `store_reads_v1_file_without_agent_field`.
  - `crates/jetty-server/tests/agents.rs`, with a fake `AgentService` whose `send` records commands and which can inject `AgentEvent`s through the router's sink:
    - `terminal_env_has_id_and_hook_socket`: `echo $JETTY_TERMINAL_ID` shows the id.
    - `detected_agent_names_tab_and_reaches_view`.
    - `activity_snapshot_on_attach_then_upserts`: a window attaching to the detached workspace (`AttachTo::Workspace`) gets `reset: true` with all entries.
    - `activity_output_only_for_owned_terminals`.
    - `consent_request_held_until_terminal_shown`.
    - `activity_snapshot_follows_a_moved_tab`: window A's tab with activity is claimed by window B (as `claimed_drop_moves_the_tab_to_the_claiming_window` in `tests/windows.rs` does); B gets `reset: true` with all entries, and A gets no more `Activity` for it.
    - `profile_launch_gets_hook_settings`: a `ClientMsg::Launch` whose spec has `agent = "claude-code"` and `command = ["true"]` reaches the fake `AgentService::launch_plan`, and the spawned argv (a test spawner that records its `SpawnSpec`) carries its args before the login-shell wrap.
    - `foreground_change_is_reported_to_agents`: `sleep 2` gives a `Foreground` with a non-shell pid, then the shell pid again.
- [ ] **Step 2: Run** `cargo test -p jetty-server -p jetty-core -p jetty-persist` and expect failures.
- [ ] **Step 3: Implement** per the Interfaces block. `apps/server/src/main.rs` passes `agents` and `hook_socket` (the host is built in Task 8; wire it into `ServerConfig` here). If `PersistWriter` is on `main` (performance Task 6), records reach disk only through it; add no save call.
- [ ] **Step 4: Run** `cargo test --workspace` and record the counts.
- [ ] **Step 5: Commit** `feat(jetty-server): agent detection, titles, session ids and activity feed`.

### Task 9A: A reopened session starts its profile again (#47, D13)

Reopening a Recently closed session starts the default shell in its folder (`Model::reopen_closed`, `crates/jetty-core/src/lifecycle.rs:442-466`, calls `new_tab`), so a `Claude Code here` tab comes back as a plain shell. The record keeps the profile name; the client resolves it, as for any launch (ADR-0016 D1).

**Files:**
- Modify: `crates/jetty-core/src/session.rs` (`SessionRecord.profile`), `crates/jetty-core/src/lifecycle.rs` (record at lines 169-175; `reopen_closed` takes `Option<Launch>`), `crates/jetty-persist/src/store.rs` (optional field, as `last_command`), `crates/jetty-server/src/router/commands.rs` (`ReopenClosed` arm, line 124), `crates/jetty-server/src/router/launch.rs` (`launch_of`), `crates/jetty-server/src/view.rs` (`session_views` fills `profile`), `crates/jetty-server/tests/lifecycle.rs`, `crates/jetty-ui/src/app/commands.rs` or #50's `app/dialogs.rs` (`reopen_request`, `rerun_choice`), `crates/jetty-ui/src/profiles.rs`

**Interfaces:**
- Consumes: Task 4 (`SessionView.profile`, `ReopenClosed.launch`).
- Produces:
  - `SessionRecord.profile: Option<String>`: `TerminalInfo.profile` at close.
  - `Model::reopen_closed(ws, session, rerun, launch: Option<Launch>)`: with a launch, `new_tab_with(ws, rec.cwd, launch)` (the record's folder wins over the profile's); without, as today. `rerun` types `last_command` only when the launch runs a shell (empty `command`): a profile command runs no integration and records no `last_command` (ADR-0016).
  - Server: `ReopenClosed { launch: Some(spec), .. }` becomes `launch_of(&spec)`; its `cwd` is ignored (the record's folder is used) and its lengths are checked as for `Launch`.
  - `jetty_ui::profiles::reopen_launch(s: &SessionView, profiles: &[Profile], home: Option<&str>, shell_integration: bool) -> Result<Option<LaunchSpec>, String>`: `Ok(None)` when `s.profile` is `None`; `Ok(Some(launch_spec(..)))` for the profile of that name; `Err(name)` when it no longer exists. `rerun_choice` sends `launch`; on `Err` the client reopens without a launch and shows the notice `Profile "{name}" no longer exists; reopened a shell instead.` (a notice reflows panes until #42).
- [ ] **Step 1: Write the failing tests.**
  - `lifecycle.rs` (core) `close_records_the_profile` and `reopen_with_launch_starts_it_in_the_records_folder`; `reopen_with_a_command_launch_does_not_rerun`.
  - `jetty-persist` `store_reads_a_file_without_profile` and round-trips `profile`.
  - `jetty-ui` `reopen_launch_resolves_by_name_and_reports_a_missing_profile`.
  - `crates/jetty-server/tests/lifecycle.rs` `reopened_profile_session_runs_its_command`: launch a profile with `command = ["sh", "-c", "echo profile-ran; exec sh"]`, close its tab, reopen with the same spec; the new tab's screen shows `profile-ran` and `ClosedSessions` carried `profile`.
- [ ] **Step 2: Run** `cargo test -p jetty-core -p jetty-persist -p jetty-ui -p jetty-server` and expect failures.
- [ ] **Step 3: Implement** per the Interfaces block.
- [ ] **Step 4: Run** `cargo test --workspace` and record the counts.
- [ ] **Step 5: Commit** `feat(jetty-core,jetty-server,jetty-ui): reopen a closed session with its profile` (body names #47 and D13).

### Task 10: Status markers on tabs, and Seen

**Files:**
- Create: `crates/jetty-ui/src/status.rs`
- Modify: `crates/jetty-ui/src/tabs.rs` (`tab_bar` line 48, `TabInput` gains `status`, `draw_tab` line 121), `crates/jetty-ui/src/app.rs` (store `terminals: HashMap<TerminalId, TerminalView>` and `seen_sent`), `crates/jetty-ui/src/app/session.rs` (`set_workspace`, line 151: fill `terminals` and prune both maps with `live`, as `busy` is at line 170), `crates/jetty-ui/src/lib.rs`

**Interfaces:**
- Consumes: Task 4 views.
- Produces:
  - `status::marker(s: StatusView) -> Option<Marker { color: Color32, filled: bool, label: &'static str }>`, with this table:

    | Status | Color | Fill | Label |
    |---|---|---|---|
    | NeedsYou | `#e5a50a` | filled | "Needs you" |
    | Failed | `#cc6666` | filled | "Failed" |
    | Done | `#b5bd68` | filled | "Done" |
    | GoneQuiet | `#c5a46a` | ring | "Gone quiet" |
    | Working | `#81a2be` | ring | "Working" |
    | NewOutput | `#8a8a8a` | small filled | "New output" |
    | Idle | — | none | — |

    It is drawn with the painter (no font glyphs), never animated. The tooltip and AccessKit label give `label` plus `status_msg`.
  - `status::seen_to_send(window_focused: bool, visible: &[TerminalId], terminals: &HashMap<TerminalId, TerminalView>, sent: &mut HashMap<TerminalId, StatusView>) -> Vec<ClientMsg>`: one `MarkSeen` per visible terminal whose status is Done, Failed or NewOutput, while the window has OS focus, once per distinct status value.

- [ ] **Step 1: Write the failing tests:** `marker_table_matches_spec_order`, `seen_only_when_focused_and_visible`, `seen_sent_once_per_status_change`, `needs_you_is_never_auto_seen`.
- [ ] **Step 2: Run** `cargo test -p jetty-ui status::` and expect failures.
- [ ] **Step 3: Implement.** `tab_bar` takes the tab's `status` from `TabView` (no extra argument); the marker adds no per-frame allocation (#38 already tracks the tab bar's). The scratch terminal gets no marker (D16). The app calls `seen_to_send` after `drain` each frame, using `ctx.input(|i| i.focused)` (as `app/commands.rs:99` does); `visible` is the active tab's terminals plus the scratch terminal while shown, the set the router publishes (`router.rs:499-504`).
- [ ] **Step 4: Run** `cargo test --workspace` and record the counts. Launch `jetty` by hand only if the owner asks; GUI checks are the owner's (don't launch GUI programs from an agent session).
- [ ] **Step 5: Commit** `feat(jetty-ui): status markers on tabs and mark-seen`.

### Task 11: Activity panel

**Files:**
- Create: `crates/jetty-ui/src/activity.rs`, `crates/jetty-ui/src/app/activity_view.rs`
- Modify: `crates/jetty-ui/src/panes.rs`, `crates/jetty-ui/src/app/view.rs` (`layout_tab`, line 367: carve each open panel from its pane's outer rect before `grid_rect`, so `pane_widgets`' `grid_dims` (line 409) and the `Resize` it sends reflect the narrower grid; panel rects live in `geom` beside `panes`), `crates/jetty-ui/src/menus.rs`, `crates/jetty-ui/src/palette.rs` (`action_label`), `crates/jetty-ui/src/app/commands.rs` (dispatch arm only; #50), `crates/jetty-ui/src/app/session.rs`, `crates/jetty-ui/src/app.rs`, `crates/jetty-config/src/keys.rs`, `crates/jetty-config/src/settings.rs`, `crates/jetty-config/src/lib.rs`

**Interfaces:**
- Consumes: Task 4 `Activity`/`ActivityOutput`, Task 9 behaviour, Task 10 `terminals`.
- Produces:
  - `jetty_config::ActivityPanelSettings { side: PanelSide /* Left | Right, default Right */, width_px: f32 /* 160.0..=1200.0, default 360.0 */, open_for_agents: bool /* default true */ }` under `[activity_panel]` (appended to `Settings` after Task 6's `[status]`). The client reloads `config.toml` live, so a changed side or width applies at once.
  - `Action::ToggleActivityPanel` named `"toggle_activity_panel"`, default chord `ctrl+shift+y` (D6), appended to `actions!` and `default_bindings` (`keys.rs:172-198`). Update `default_bindings_match_spec` (its table and `Action::ALL.len()` 30 → 31, `keys.rs:296`). Palette label `"Toggle Activity Panel"` in `action_label`; `ActionSource` lists it.
  - `menus::Command::ToggleActivityPanel(TerminalId)`. Entries: View menu "Activity panel" (`view_menu`, `menus.rs:194`; checkbox, focused terminal), `tab_menu` "Activity panel" (the tab's focused terminal: extend `tab_menu(ui, index, tab_count)` (`menus.rs:266`) with `focused: TerminalId` and `panel_open: bool`), `pane_menu` "Activity panel" (`menus.rs:290`). `scratch_menu` gets none (D16).
  - `panes::panel_split(pane: Rect, side: PanelSide, width: f32, min_grid: f32) -> (Rect, Option<Rect>)`: no panel when `pane.width() - width < min_grid` (`min_grid` = 20 cells × cell width), so a narrow pane never gets an unusable grid.
  - `activity::ActivityPanel` (pure, per terminal): `apply(&mut self, msg: &ServerMsg)` (upsert by id, reset), `entries()`, `toggle(id) -> Option<ClientMsg>` (sends `ActivityOutput` once per entry when expanding without cached output), `output(id) -> Option<&str>`, `has_running() -> bool`, and `fn row_text(e: &ActivityEntryView, now_unix_ms: u64) -> RowText { mark: char /* ✓ ✗ ⋯ ■(interrupted) */, command: String /* first line, ≤ 200 chars, "…" */, duration: String /* "0.1s", "4.2s", "1m 03s", "(running)" */ }`.
  - Panel open state: `HashMap<TerminalId, bool>` in the app. Default: open if `TerminalView.agent.is_some()` and `open_for_agents`. A user toggle overrides it for that terminal for the life of this window's process (ADR-0014); a tab moved to another window falls back to the default there.
  - Drawing (`activity_view.rs`): an `egui::ScrollArea::vertical().stick_to_bottom(true)` (egui 0.38 has it at `containers/scroll_area.rs:725`) gives newest at the bottom, with auto-scroll unless the user has scrolled up. The header reads "Agent activity". Rows use the proportional font for the mark and duration and monospace for the command. Clicking toggles expansion. Expanded output is a read-only selectable monospace block, max height 300 px with its own scroll. While a running row is visible, `request_repaint_after(1 s)`; no other timed repaints.

- [ ] **Step 1: Write the failing tests:**
  - `panel_split_right_and_left`, `panel_hidden_when_pane_too_narrow`;
  - `activity_upsert_reset_and_order`;
  - `toggle_requests_output_once`;
  - `row_text_marks_and_durations` (4200 ms gives "4.2s"; 63_000 gives "1m 03s"; running gives "(running)"; multi-line commands show the first line plus "…");
  - `default_open_only_for_agents`;
  - `jetty-config`: `activity_panel_settings_validate`, `toggle_activity_panel_has_default_chord`;
  - `jetty-ui` palette: `palette_lists_toggle_activity_panel_with_its_chord`.
- [ ] **Step 2: Run** `cargo test -p jetty-ui -p jetty-config` and expect failures.
- [ ] **Step 3: Implement** per the Interfaces block.
- [ ] **Step 4: Run** `cargo test --workspace` and record the counts.
- [ ] **Step 5: Commit** `feat(jetty-ui,jetty-config): activity panel beside agent terminals`.

### Task 12: Consent dialog

**Files:**
- Create: `crates/jetty-ui/src/consent.rs`
- Modify: `crates/jetty-ui/src/app.rs` (`Dialog::Consent(ConsentView)`, appended to `enum Dialog`, line 193), `crates/jetty-ui/src/app/commands.rs` or #50's `app/dialogs.rs` (drawing), `crates/jetty-ui/src/app/session.rs` (`ServerMsg::ConsentRequest`, beside the arms at lines 113-142)

**Interfaces:**
- Consumes: Task 4 `ConsentRequest`, `ClientMsg::Consent`.
- Produces: `consent::dialog_text(v: &ConsentView) -> (String /* heading */, String /* body */)`. Exact copy:
  - Heading: `Turn on instant activity updates for {agent_name}?`
  - Body: `Jetty can add hooks to your {agent_name} settings so the activity panel updates as soon as a command starts or ends. This adds the following to {path}:` + the `addition` (shown monospace, selectable, scrollable) + `A backup of the current file is saved next to it. Jetty never changes this file without asking. The activity panel keeps working without these hooks.`
  - Buttons in order: **Add**, **Not now**, **Never**. Escape and closing the window mean Not now.

- [ ] **Step 1: Write the failing tests:** `dialog_text_names_path_and_shows_exact_addition`; `escape_means_not_now` (the pure mapping from dialog outcome to `ClientMsg`).
- [ ] **Step 2: Run** `cargo test -p jetty-ui consent::` and expect failures.
- [ ] **Step 3: Implement.** The app holds one `dialog: Option<Dialog>` (`app.rs:384`): a consent request that arrives while any dialog is open is queued and shown when it closes. Only the window holding the terminal gets the request (Task 9).
- [ ] **Step 4: Run** `cargo test --workspace` and record the counts.
- [ ] **Step 5: Commit** `feat(jetty-ui): consent dialog before writing agent settings`.

### Task 13: Gates, ADR, standards, issues

**Files:**
- Create: `docs/adr/NNNN-agent-adapters-and-consent.md` (next free number at merge)
- Modify: `docs/adr/0016-shell-integration-and-profiles.md` (pointer lines only: its "A reopened session starts the default shell" consequence and the `extdebug`/`set -T` known limit each gain "see ADR NNNN" / "fixed, #49"), `docs/engineering/standards.md` (§1.2: the `agents/` line already exists; add "and the agent host thread"; §1.4: "the PTY reader's only agent-related work is one relaxed atomic increment per batch"), this plan (append `## Ledger`)

- [ ] **Step 1: Rebase** onto `main` (`scripts/land.sh` rebases too; do it first to run the gates on the rebased tree). Re-read every file in the overlap table that `main` changed. Set `PROTO_VERSION` to `main` + 1 and renumber the golden pins if `main` bumped. Rebuild.
- [ ] **Step 2: Gate.** `scripts/check.sh`: record Passed/Failed counts per crate. No benchmarks (the performance wave measures later).
- [ ] **Step 3: ADR.** Context: spec §7.4 and the research findings. Decision:
  - message-shaped `AgentAdapter`/`AgentMonitor` in core; adapters do no I/O;
  - one agent host thread;
  - OSC 7501 answered in band, in query byte order;
  - OSC 9/99/777 parsed only in `jetty-term` and carried as one `TerminalNotification` per event to the window holding the terminal, the interface the Overview plan forwards (D17 flood guard);
  - status reads the shell's command cycle from the ADR-0016 command tracker (D14, D15);
  - transcript first, hooks per process for profiles;
  - global writes only after Add, with a backup and an atomic write;
  - the hook transport (D3);
  - `serde_json` in `jetty-agents` (D9);
  - a reopened session starts its profile, resolved by the client (D13; replaces ADR-0016's "A reopened session starts the default shell").

  Alternatives: adapters doing their own I/O; inotify via `notify`; the in-band `terminalSequence` transport; storing the whole launch in the record. Consequences: a WASM shim implements the two traits; the host grants file capabilities.
- [ ] **Step 4: Issues** (`gh issue create -R ben-page/jetty`, label `feature` or `bug`, milestone as fitting), one per deferral:
  - RIS should clear OSC 7501 records (the scanner's fast path doesn't see `ESC c`);
  - subagent commands in the panel (D7);
  - other tool calls in the panel (spec §7.5 "later setting");
  - a UI to remove Jetty's global hooks;
  - the Windows hook command (D12 uses `sh`);
  - live reload of server settings (`[status]`; the server reads `config.toml` once at start);
  - an activity panel for the scratch terminal (D16), if the owner wants one;
  - other agents' adapters, once their OSC 7501 support is verified;
  - **for the performance wave**, one issue listing what this plan left unmeasured: the cost of the capability-query scan and segmented `parser.advance` in `TermState::feed` (Task 3), the `OutputActivity` bump in `ServerSink::damaged` (Task 6), the status poll over every live terminal (Task 6), the agent host's 250 ms file polling, and idle CPU with an idle `claude`.

  Then comment on #15 with the landed sha; close #47 and #49 with it; comment on #48 that status thresholds and the activity panel side shipped.
- [ ] **Step 5: Ledger and commit.** Append `## Ledger` (rulings, each with its reason and cost if wrong; Task 0 findings; gate numbers). Commit `docs: agent subsystem ADR, standards and ledger`.

## Self-review notes (author)

- Spec coverage:
  - §7.4 status engine: Tasks 1, 3, 6.
  - States on tabs: Tasks 6, 10.
  - Adapter interface: Task 2.
  - Generic + Claude adapters: Task 7.
  - Title, session id, transcript feed: Tasks 7, 9.
  - Per-process hooks: Tasks 7, 9 (profiles with an `agent` id are on `main`).
  - Consent: Tasks 8, 12.
  - Detection by profile/process: Tasks 7, 8.
  - §7.5 panel (side/width, toggles, pass/fail, duration, running, auto-scroll, expand): Task 11.
  - §7.9 settings (status thresholds, activity panel side; part of #48): Tasks 6, 11.
  - §5.2 loudness: Tasks 1, 6.
  - Resume command: Task 7 (used in v2).
  - Overview/tray/notifications: deliberately absent; status is exposed in `WorkspaceView.terminals`, and program notifications (OSC 9/99/777) reach the owning window as `ServerMsg::TerminalNotification` for the Overview plan to forward.
- OSC 133/633 parsing and the command tracker are ADR-0016's (on `main`). This plan reads `CommandEvent` through `Router::on_command_event` and changes the bash script only for #49 (Task 1A).
- #47 (reopen with profile): Tasks 4, 9A. #49 (extdebug): Tasks 1, 1A.

## Ledger

Base `main` a7174c9, rebased onto `main` 080518b at landing (polish plan A had taken `PROTO_VERSION` 6 for `CursorShape::Unset`, the git-context plan 7 for workspaces and git context). `PROTO_VERSION` 7 to 8. ADR: [0019](../../adr/0019-agent-adapters-and-consent.md).

### Task 0 findings

- Bash `extdebug` and `set -T` reproduced #49 (2/2 prompts emitted `133;C`).
- Claude's `--settings` hooks merge with project hooks; the user-level merge is inferred, not observed (R5).
- Transcript and `~/.claude/sessions/<pid>.json` shapes match the research.
- Last wire tags before this plan: `ClientMsg::Launch` 29, `ServerMsg::TabDropOffered` 10; golden pins in `jetty-protocol` renumbered once.
- ADRs 0017 and 0018 were taken on `main`, so this plan's ADR is 0019.

### Rulings (reason; cost if wrong)

- **R1** Task 0's in-Jetty `printf` OSC 7501 check is covered by Task 3's and Task 6's tests; no manual run. Cost: what those tests miss.
- **R2** Task 8 built the host with a logging sink; Task 9 replaced it with the router sink. Cost: one extra edit.
- **R3** `encode_project_dir(cwd) -> Option<String>`, `None` over 200 characters (the rule text beat the shorthand signature). Cost: trivial.
- **R4** D6 `ctrl+shift+y` stands: no clash with Jetty or KDE measured; Claude Code, Windows Terminal and Konsole NOT MEASURED. Cost: the owner rebinds one key.
- **R5** Per-process hooks for launched agents go ahead on the observed project+flag merge. Cost: a user's own hooks shadowed in Jetty-launched `claude` only.
- **R6** Bell and Notification count as blocked only while a 7501 record exists (D11 text), not after any report. Cost: none (fixed before review).
- **R7** Task 1A test 3 uses `shopt -s extdebug` plus a DEBUG trap and no `set -e`: the brief's rc kills plain bash 5.3 at startup with no Jetty. Cost: the `set -e` plus skipping trap combination is untested (`bash_survives_set_e` covers `set -e`).
- **R8** Controller commit `chore(deps): serde_json 1.0.157` (lockfile only) fixes RUSTSEC-2026-0649, which failed `cargo deny` at the merge-base. Cost: the owner may prefer it landed separately (single cherry-pickable commit).
- **R9** The 4096-byte OSC cap counts the 2-byte ST, so a BEL-terminated exactly-4096 report is rejected (1 byte stricter than the protocol); a feed with a query runs `after_parse`/`drain` per piece. Open choices accepted: a bad value discards the report, OSC 99 without `i` is an empty id, unknown later `u`/`o` resets to None. Cost: a maximal BEL report dropped.
- **R10** One `foreground_is_shell()` ioctl per terminal per poll, shared with `poll_busy` (ForegroundBusy up to 500 ms stale). `ForegroundShell(true)` is fed only on program-to-shell transitions. Cost: a program that reports working and exits within one poll keeps its record until the next prompt mark.
- **R11** Task 7 accepts: workspace dep line in Task 8; `encode_project_dir` per UTF-16 unit; npm detection narrowed to `/@anthropic-ai/claude-code/cli.js`; `tool_input.command` kept to 2048 bytes; Bash hook events only while no transcript is watched; SessionStart resets on any new id. Cost: odd installs detected only by the status app.
- **R12** Security: `resume_command` emits `--resume=<id>` and rejects ids outside `[A-Za-z0-9_-]` or with a leading `-` (argument injection). Cost: none (unused until v2). Claude CLI acceptance of `--resume=<id>` NOT MEASURED.
- **R13** Hook `Watch` only when reads are allowed (ByStatusApp never reads). Cost: missed-by-process installs get activity only when detected otherwise.
- **R14** (I4) `hooks_present(current, addition)` compares the exact current command; merge replaces stale Jetty-marked entries and keeps the user's. Cost: more merge code.
- **R15** A stored `Added` whose integration is missing (stale path, user removed) asks again, never rewrites silently. Cost: one re-ask after a reinstall.
- **R16** Task 8 accepts the `ProcessLookup` seam; the spoof test uses a readable config dir (mode 000 would make a wrong read silent); no `serde_json` in `apps/server`; extra modules `files.rs`, `host/consent.rs`, `host/terminal.rs`; `jetty-platform` helpers `open_read_no_follow`, `create_new_private_file`, `file_identity`. Cost: none known.
- **R17** `TerminalIo::shell_pid()` is syscall-free; the poll derives shell-in-foreground as `foreground_pid == shell_pid`. Cost: one more trait method.
- **R18** Late-bound sink (`ServerConfig.agent_events`, public `NoAgents`); `JETTY_HOOK_SOCKET` set empty when there is no socket; oversize consent dropped with a warning; agent name and title capped at `MAX_TITLE`. Cost: none known.
- **R19** D10 wins over the plan's GenericAdapter text: the tab title's agent step uses only the session name, never the display name. Cost: an agent with no session name shows its program or status title instead of "Claude Code".
- **R20** Painted check and cross marks (egui fonts lack the glyphs); a running row shows live elapsed time. Cost: none known.
- **R21** `main` unmoved at the final review: no rebase then, `PROTO_VERSION` 6 (8 after the landing rebase), ADR 0019; the controller files issues after the final review and cites only landed shas. Cost: issues filed a step later.
- **R22** (final review I1) A terminal started with a command (`spawn_command`) counts as a program in the foreground whatever its pid: the login shell `exec`s the command, keeping the shell's pid, so profile programs always read as the shell (no Needs you from a bell or OSC 9/99/777, no Gone quiet). The host looks the foreground identity up again on every tick while a ByProfile monitor has not yet seen its agent process (`exec` keeps the pid but changes the name). Cost: a profile command that is itself a shell reads as a program (only bell and quiet semantics; no Working-guard issue).
- **R23** (I2, was m35) `current_exe()` reads `<path> (deleted)` after an upgrade in place: the mark is stripped when the stripped path exists, otherwise no hook command is built (no launch plan, no consent offer). Cost: none.
- **R24** (I3, plan defect) The activity panel opens by default only once its terminal has at least one activity entry (and a detected agent, and `open_for_agents`): generic and status-app-only detection has no activity source and opened an empty 360 px panel. No wire change. Cost: an agent's panel appears at its first command rather than at detection.
- **R25** (I4, was m43) Every tab reserves the marker width: a marker appearing changed the tab's width, so a Wrap row could gain or lose a tab and resize every terminal. Cost: 14 pt per tab.
- **R26** (I5) Batching: one `AgentEvent::Activity` per `drive()` per terminal carries all its activity, and the router sends one `ServerMsg::Activity` with at most `MAX_ACTIVITY_ENTRIES` changed entries; one message per transcript event could overflow the 4096-message client queue and drop the window. Cost: an API change inside `jetty-agents` and `jetty-server`.
- **R27** The cheap final-review items were folded into the single fix wave: m26, m32, m13, m42, m5, m27 with the ADR symlink sentence (monitor reads open `O_NOFOLLOW | O_NONBLOCK` and `fstat` a regular file; the settings write keeps following its symlink), the host requires a pending question for `Consent{Add}`, ADR 0019 corrections (symlink sentence, R17/R22 foreground rule, the m46 `[ -x ]` guard), and these ledger additions. The rest is deferred to issues. Cost: none beyond the wave.

Owner decisions D13-D17 are in the Decisions section. D17 (flood guard, 10 per terminal per 10 s) is implemented in `router/status.rs`.

### Notes

- `jetty-platform` `socket::tests::stale_socket_is_replaced` is load-flaky (AlreadyRunning under heavy load; passes alone). Not checked at the merge-base.
- Task 1A: the bash script chains the user's DEBUG trap; under `extdebug` a skipping trap keeps `echo alive` from running (`alive` is not printed, asserted since the final fix wave), and the shell does not hang.
- m18 (the holder lookup duplicated three times) was resolved in Task 9 (`Router::holder_of`).

### Commits by task

| Task | Commits |
|---|---|
| 1 | b88afa9, fix ca93605 |
| 1A | cba4ee1 |
| 2 | 70b55a5, 7f93123 (R8), a969a63 |
| 3 | de2fda7 |
| 4 | 6a619ce |
| 5 | 877b687, 82681c6 |
| 6 | 052cbf1 |
| 7 | 0ff8c4d, 0f516e2 |
| 8 | e09f8ce |
| 9 | 8276305, 902317f, f2aae7a |
| 9A | 130f366, 0f06bc7 |
| 10 | cf78c22, 76cd4aa |
| 11 | c2ba9dc, c57fc31, c3b2d13 |
| 12 | f9d5a97, be3477d |
| 13 | 374c3b6 |
| Final fix wave | 4b866ca, f4de5bd, 72fa6cd, f000acf, f344a08, 92a50e8, 484f4b9, and the docs commit |

### Gate (`scripts/check.sh`, exit 0, at be3477d plus the docs of Task 13)

fmt, clippy `-D warnings` and `cargo deny` (advisories, bans, licenses, sources) ok. Passed / Failed per crate (unit, integration and doc tests summed; ignored in brackets):

jetty-agents 52/0; jetty-config 38/0; jetty-core 148/0; jetty-latency-probe 116/0 [4]; jetty-persist 17/0; jetty-platform 28/0; jetty-protocol 41/0; jetty-pty 60/0 [1]; jetty-render 16/0 [1]; jetty-server 130/0; jetty-term 63/0; jetty-ui 199/0; apps client 9/0, server 4/0; jetty-drainbench 4/0. Total Passed 925, Failed 0. No benchmarks (the performance wave measures).

After the final fix wave (`scripts/check.sh` exit 0 at 484f4b9): Passed 941, Failed 0, Ignored 6.

### Deferred to issues (filed after the final review)

From the brief:
- RIS (`ESC c`) should clear OSC 7501 records (the scanner's fast path doesn't see it).
- Subagent commands in the panel (D7).
- Other tool calls in the panel (spec §7.5 "later setting").
- A UI to remove Jetty's global hooks.
- The Windows hook command (D12 uses `sh`).
- Live reload of server settings (`[status]`; `config.toml` is read once at start).
- An activity panel for the scratch terminal (D16), if the owner wants one.
- Other agents' adapters, once their OSC 7501 support is verified.
- Performance wave (one issue): unmeasured cost of the capability-query scan and segmented `parser.advance` in `TermState::feed` (m10), the `OutputActivity` bump in `ServerSink::damaged` (m19), the status poll over every live terminal, the host's 250 ms file polling, the router's 500 ms wake while terminals live, `poll_busy_all` building every tab title per poll per client (m40), and idle CPU with an idle `claude`.
- After landing: comment on #15 with the sha, close #47 and #49 with it, comment on #48 that status thresholds and the activity-panel side shipped.

From review minors:
- m1 `TerminalNotification` public fields bypass `new` sanitising.
- m2 a busy burst spans gaps shorter than `quiet_after`.
- m3 `ForegroundShell(true)` without Prompt or Finished leaves Working latched.
- m4 `snapshot()` clones the message twice per apply.
- m6 a 7501 reply can precede DA/DSR replies issued inside a mode-2026 sync update.
- m7 OSC 99 base64 is decoded per chunk (lossy UTF-8 when a chunk splits a character).
- m8 a final OSC 99 chunk with an unknown `p` leaves the id pending.
- m9 `progress=+40` is accepted.
- m11 small polish in `osc.rs`, `program_status.rs`, `notify.rs`.
- Task 2: conformance garbage lacks `Foreground(Some)` and large payloads; the id round-trip doc overstates (cannot fail by construction); duplicate detection sees only kept entries; `ChattyMonitor` inline path.
- m12 no caps on `AgentView.name/title/session_id`, `ConsentView.agent_name`, `WorkspaceView.terminals.len()` (`MAX_FRAME` bounds the total).
- m14 `proc_identity` reads comm, cmdline and stat separately (pid reuse could mix).
- m15 user docs for `[status]` and `[activity_panel]` (no settings reference exists under `docs/user`).
- m16 `publish_visibility` drops `apply()`'s changed flag (a timer fired inside Visible for another workspace waits for the next refresh).
- m17 no tests for visible-to-hidden (tab switch or detach gives NewOutput) or "shown elsewhere".
- m20 `router.rs` grew 668 to 726 lines.
- m21 the global hook command appends `'jetty-server hook'` as `$0` (recorded in ADR-0019).
- m22 a fresh `claude` start lists up to 1024 project dirs before falling back.
- m23 re-following the same `claude` pid resets the pidfile edge trigger; keep the last followed pid across unfollow.
- m24 a monitor restart on detection change emits `ActivityReset`.
- m25 atomic rename keeps the file mode, not the owner.
- m28 directory listing collects all names before the cap.
- m30 `not_now` has no observable effect beyond the pending ask.
- m31 a failed `Never` save is only logged; show a notice.
- m34 read-only (0444) settings file behaviour unstated and untested.
- m36 a hook client panic prints to stderr; install a silent panic hook.
- m37 host test "served within 2 s" may flake under load.
- m38 an agent session is lost if the agent ends before the tab closes (`Ended` clears detected); v2 resume wants the last session.
- m39 the bad `Launch.agent` debug log omits the id.
- m41 no server test with a spec cwd different from the record cwd.
- m44 selected activity output is selectable but not copyable (egui copy is disabled by the app).
- m45 `AtlasState` reads `text_options` from the `Ui`, not the global style.
- Task 11: exactly-one `Resize` per panel toggle is reasoned, not tested (nor the relayout when an `Activity` message flips a panel's default, R24).

From the final review:
- Duplicate hooks when per-process (`--settings`) and global integration are both present: a Jetty-launched `claude` with the global hooks added sends each hook event twice.
- `queued_size` counts `ActivityOutput`, `Activity` and `ConsentRequest` as 64 bytes against the client's byte budget.
- A consent question is lost when the client disconnects with the dialog open: the host counts it as asked (and pending) until the server restarts.
- Per-row `String` copies in `activity_view` each frame.

Fixed in the final fix wave (no issue): I1-I5 (R22-R26), m5, m13, m26, m27, m29, m32, m33, m35, m42, m43, m46, and `Consent{Add}` without a pending question.
