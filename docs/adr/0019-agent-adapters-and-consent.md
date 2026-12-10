# 0019. Agent adapters, status and consent

- Status: Accepted (2026-12-07); amended 2026-12-09 (v1 completion D9): the server follows `[status]` live, so a change reaches every terminal without a restart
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
  - A terminal started with a launch's command (`Router::spawn_command`) counts as a program in the foreground whatever its pid (R22). The login shell `exec`s the command and keeps the shell's pid, so `pid == shell_pid` would hold for the program's whole life: its bell and OSC 9/99/777 would never raise Needs you (D11), Gone quiet would never fire, and its busy flag would stay false.
  - For the same reason the server reports no foreground change when the login shell becomes the agent. While a monitor started for its profile (`ByProfile`) has a foreground its adapter would not detect by process, the agent host looks the identity up again on every tick (2 s) and hands a changed one to the monitor (R22).
- **Transcript first; hooks per process for profiles.** Launched agents get hook settings through `--settings`, so no global file changes. A hand-typed `claude` is read from its transcript, found through `~/.claude/sessions/<pid>.json` (undocumented, used tolerantly) or the project folder.
- **Global writes only after Add, with a backup and an atomic write.** The dialog appears only for an agent detected by process. "Not now" lasts until the server restarts; "Add" and "Never" persist in `agent-consent.json`.
  - The server recomputes the merge from the current file at Add; the addition is fixed per adapter.
  - Jetty's global hook entries are matched by their exact command and stale ones are replaced; the user's entries are kept (R14).
  - A stored "Added" whose hooks are missing (stale path, user removed them) asks again and never rewrites silently (R15).
  - Add is honoured only as the answer to a question asked in this server run and not yet answered; "Not now" and "Never" only ever ask less, so they count either way.
  - A write that reads back without the integration is undone only while the file still holds Jetty's bytes: the original goes back, or a file Jetty created is removed. A file another writer changed meanwhile is left alone, and the notice says which happened.
- **The hook transport (D3).** The hook command is `<jetty-server> hook <adapter-id>`: the named adapter reduces the payload (`AgentIntegration::reduce_hook`) and the client sends one JSON line, `{"terminal":…,"adapter":"<adapter-id>","event":{…}}`, to `$XDG_RUNTIME_DIR/jetty/hooks.sock` (peer uid checked), registered `async` so the agent never waits. The host delivers a line only to a monitor of the adapter it names. An unknown or invalid id sends nothing.
  - The global form is the D12 guard, `sh -c '[ -n "$JETTY_HOOK_SOCKET" ] && [ -x "<abs path>" ] && exec "<abs path>" hook <adapter-id>; exit 0' 'jetty-server hook'`, so a `claude` outside Jetty, or after Jetty is uninstalled, is unaffected. The trailing string is sh's `$0`, a marker that identifies Jetty's entries.
  - A bare `hook` (an entry written before commands named their adapter) means Claude Code: it reduces through that adapter and sends a line naming `claude-code`. Such an entry is stale: a stored "Added" asks once to update it.
  - A line with no `adapter` is still delivered as before, for hook clients from builds before the id (an older `jetty-server` at another path).
  - `<abs path>` is the server's own executable. After an upgrade in place Linux reports it as `<path> (deleted)`; the mark is stripped when a file exists at `<path>`, and otherwise no hook command is built: no launch plan and no consent offer, rather than hooks naming a file that is gone (R23).
  - A hook socket that cannot be bound leaves the agent host running without hooks; transcripts still feed the activity.
- **`serde_json` in `jetty-agents` (D9).** Standards §2 now allows it there, to parse foreign formats. `jetty-core` stays free of serde.
- **A reopened session starts its profile (D13).** A record keeps the profile name; the client resolves it to a `LaunchSpec` and sends it in `ReopenClosed.launch`. A missing profile reopens the default shell with a notice. This replaces ADR-0016's "A reopened session starts the default shell".
- **Activity reaches a window in batches (R26).** The host collects one step's activity for a terminal into one event (a replayed transcript of thousands of commands included), and the router answers it with one `Activity` message of the changed entries, each once, as the log keeps them (at most `MAX_ACTIVITY_ENTRIES` per message). One message per command could overflow a client's 4096-message queue and drop the window.
- **The panel and the markers never reflow terminals needlessly.** A terminal's activity panel opens by default only once it has a detected agent, at least one activity entry, and `open_for_agents` set (R24): an agent detected by its status app alone (any program printing OSC 7501 `app=`, or a `claude` over ssh) has no activity source, and an empty panel would only take width from the terminal. Every tab reserves the status marker's width whether one shows or not (R25), so a marker appearing never moves a wrapped tab row.
- **Tab title (D10, R19).** The agent step uses only the agent's session name; the adapter's display name never appears in the title. Order: custom title, session name, OSC 7501 `title`, OSC 0/2, folder.
- **Security rules the host enforces.** Session ids must be safe file stems (`[A-Za-z0-9_-]`, no leading `-`). Transcript watches must resolve inside `projects/` (no `..`). Resuming a session is not built; when it is, the id goes as `--resume=<id>`, never a separate argv (R12).
  - Every monitor read and watch is confined to its adapter's `file_roots`, read once at start. The path is normalised lexically (`.` and `..` resolved without touching the filesystem) and compared by component, and the normalised path is the one opened. A read outside every root answers `FileMissing`; a watch outside is not started. An adapter with no roots reads nothing.
  - Every monitor read and watch (transcripts, pidfiles, folder listings) opens its path once with `O_NOFOLLOW | O_NONBLOCK` and checks what it opened with `fstat`. A symlink in the last component is never followed, a FIFO swapped in never stalls the host thread, and a folder is listed from the handle that was checked.
  - The user's settings file is read and written through its symlink (dotfiles often keep it elsewhere), still opened `O_NONBLOCK` and checked by `fstat`.
- **Scope kept out.** Subagent commands (D7) and tool calls other than Bash are not in the panel. The scratch terminal has status but no panel (D16).

## Alternatives considered
- **Adapters doing their own I/O.** Rejected: untestable without a filesystem, and a WASM shim could not be sandboxed.
- **inotify through `notify`.** Rejected: a new dependency, platform backends, and a handful of watched files is cheap to poll. Wrong if the 250 ms poll measures as costly.
- **The in-band `terminalSequence` hook transport.** Rejected: the hook must be synchronous, so Claude waits for a process start per tool call, and it relies on a less established field. It would work over ssh.
- **Storing the whole launch in the session record.** Rejected: it would freeze a stale command and env, and the server keeps no profile table (ADR-0016).

## Consequences
- A WASM shim implements `AgentAdapter` and `AgentMonitor`, and `AgentIntegration` only if it offers a global integration (optional: `AgentAdapter::integration` defaults to none); the host grants file capabilities within the declared `file_roots`.
- The wire is protocol 8 (status, activity, consent, `ReopenClosed.launch`); 6 is `CursorShape::Unset` and 7 workspaces and
  git context.
- The router wakes every 500 ms while terminals live; the status poll and the output-activity bump are unmeasured (performance wave).
- A burst of more than 10 notifications per terminal per 10 s loses the excess.
- A long loop of shell builtins never shows Working (D15).
- The server reads `[status]` once at start; changing it needs a restart.
- A reinstall that moves the server binary costs one re-ask of the consent dialog.
- A profile whose command is itself a shell (`bash`) reads as a program in the foreground: its bell raises Needs you and its busy flag is set (R22).
- An agent's panel appears at its first command, not at detection (R24); every tab is 14 pt wider (R25).
- A `projects` folder under Claude's config folder that is itself a symlink is not listed (the fallback scan); the encoded-folder lookup still reaches transcripts through it.
