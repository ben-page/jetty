# 0018. Agent adapters, status and consent

- Status: Accepted (2026-12-07)
- Date: 2026-12-07
- Deciders: owner, Claude session

## Context
Spec §7.4 wants a per-terminal status (working, needs you, done, failed, gone quiet), an agent-aware tab title and an activity panel. Claude Code reports through three channels: a transcript file under `~/.claude/projects/`, hook commands configured in its settings, and OSC 7501 program status. Other agents will bring their own formats, and v3 plugins (a WASM shim) must be able to supply an adapter. Plan: `docs/superpowers/plans/2026-12-06-v1-agent-subsystem.md`.

## Decision
- **Message-shaped adapters.** `AgentAdapter` and `AgentMonitor` live in `jetty-core`. They take `AgentInput` values (file contents, hook payloads, process facts) and return `AgentOutput` values (watch requests, activity, title, session id). Adapters do no I/O and own no threads.
- **One agent host thread** (`jetty-agents`) performs the I/O: file reads and 250 ms polling, the hook socket, the settings write. It grants each adapter only the file capabilities it asked for and reaches the router as messages.
- **OSC 7501 is answered in band, in query byte order.** A `7501;?` query is answered before a later `CSI c` in the same feed, so a program's probe sees the capability first. The parser segments the feed at queries.
- **OSC 9/99/777 are parsed only in `jetty-term`** and carried as one `TerminalNotification` per event to the window holding the terminal; the Overview plan forwards them. The router forwards at most 10 per terminal per 10 s and drops the rest (D17), because an overflowing client queue drops the whole window.
- **Status reads the shell's command cycle from the ADR-0016 command tracker.** A command that ends with no exit status reads as Done (D14). A running command counts toward Working only once a non-shell foreground process was seen after its start (D15), a guard for shells the scripts don't control.
- **Foreground state costs one ioctl per terminal per poll (R17).** `TerminalIo::shell_pid` is syscall-free; the poll calls `foreground_pid` once and derives "shell in the foreground" as `pid == shell_pid`. `ForegroundShell(true)` is fed only on a program-to-shell transition, so a 7501 record printed at the prompt by a builtin survives until the next prompt mark.
- **Transcript first; hooks per process for profiles.** Launched agents get hook settings through `--settings`, so no global file changes. A hand-typed `claude` is read from its transcript, found through `~/.claude/sessions/<pid>.json` (undocumented, used tolerantly) or the project folder.
- **Global writes only after Add, with a backup and an atomic write.** The dialog appears only for an agent detected by process. "Not now" lasts until the server restarts; "Add" and "Never" persist in `agent-consent.json`.
  - The server recomputes the merge from the current file at Add; the addition is fixed per adapter.
  - Jetty's global hook entries are matched by their exact command and stale ones are replaced; the user's entries are kept (R14).
  - A stored "Added" whose hooks are missing (stale path, user removed them) asks again and never rewrites silently (R15).
- **The hook transport (D3).** The hook command is `<jetty-server> hook`: it reduces the payload and sends one JSON line to `$XDG_RUNTIME_DIR/jetty/hooks.sock` (peer uid checked), registered `async` so Claude never waits. The global form is the D12 guard, `sh -c '[ -n "$JETTY_HOOK_SOCKET" ] && … exec "<abs path>" hook; exit 0' 'jetty-server hook'`. The trailing string is sh's `$0`, a marker that identifies Jetty's entries.
- **`serde_json` in `jetty-agents` (D9).** Standards §2 now allows it there, to parse foreign formats. `jetty-core` stays free of serde.
- **A reopened session starts its profile (D13).** A record keeps the profile name; the client resolves it to a `LaunchSpec` and sends it in `ReopenClosed.launch`. A missing profile reopens the default shell with a notice. This replaces ADR-0016's "A reopened session starts the default shell".
- **Tab title (D10, R19).** The agent step uses only the agent's session name; the adapter's display name never appears in the title. Order: custom title, session name, OSC 7501 `title`, OSC 0/2, folder.
- **Security rules the host enforces.** Session ids must be safe file stems (`[A-Za-z0-9_-]`, no leading `-`). Transcript watches must resolve inside `projects/` (no `..`, no symlink follow). The resume command is `--resume=<id>`, never a separate argv (R12). Transcript and pidfile reads do not follow symlinks (the user's settings file may be one).
- **Scope kept out.** Subagent commands (D7) and tool calls other than Bash are not in the panel. The scratch terminal has status but no panel (D16).

## Alternatives considered
- **Adapters doing their own I/O.** Rejected: untestable without a filesystem, and a WASM shim could not be sandboxed.
- **inotify through `notify`.** Rejected: a new dependency, platform backends, and a handful of watched files is cheap to poll. Wrong if the 250 ms poll measures as costly.
- **The in-band `terminalSequence` hook transport.** Rejected: the hook must be synchronous, so Claude waits for a process start per tool call, and it relies on a less established field. It would work over ssh.
- **Storing the whole launch in the session record.** Rejected: it would freeze a stale command and env, and the server keeps no profile table (ADR-0016).

## Consequences
- A WASM shim implements the two traits; the host grants file capabilities.
- The wire is protocol 6 (status, activity, consent, `ReopenClosed.launch`).
- The router wakes every 500 ms while terminals live; the status poll and the output-activity bump are unmeasured (performance wave).
- A burst of more than 10 notifications per terminal per 10 s loses the excess.
- A long loop of shell builtins never shows Working (D15).
- The server reads `[status]` once at start; changing it needs a restart.
- A reinstall that moves the server binary costs one re-ask of the consent dialog.
