# Jetty — Agent-Aware Terminal Emulator — Design

Date: 2026-12-04
Status: Approved 2026-12-05
Name: **Jetty** (ADR-0010)
Roadmap: GitHub milestones `v1`, `v2`, `v3`, `Windows`, `macOS` on `ben-page/jetty`, with one issue per plan and its dependencies. See what's next with `gh issue list --milestone v1`. This spec says *what*; the milestones say *in what order*.

## 1. Intent

A lightweight, cross-platform (macOS, Windows, Linux) GUI terminal emulator, written in Rust, whose emphasis is **making it easier to run and supervise many coding agents at once**.

The owner loves pieces of many terminals but none fits:

- **Konsole / Windows Terminal** have the UI that Mac and Windows users expect (real tabs, menus, mouse everywhere, splits, profiles), but know nothing about agents.
- **Zellij (incl. 0.46 `zellij terminal`)** has the agent features they love: it picks up the agent's session name as the title, knows when a session is idle or waiting on the user, groups sessions, keeps sessions alive when the window closes, and has a session manager and an attention inbox. But its UI is a terminal drawn inside a terminal. It has a single row of tabs and uses the monospace font everywhere. Not everything can be done with the mouse, it has one window that switches sessions (you can't easily get a window per session), and features are hard to discover without visible menus.

This project = the familiar desktop-terminal UI + Zellij's agent features, polished + more quality-of-life, especially around **git worktrees** (the owner runs one agent per worktree) and **seeing what the agent is doing beside the conversation**.

The primary user today is the owner, who uses Claude Code. The product should support the major agents and be customizable enough for others ("let people pick as many personal choices as are reasonable to implement").

Zed + delta was considered as an alternative and rejected. As far as we could tell, Zed's terminals and agents end when Zed closes. Zed is editor-centric, with one project per window, and it isn't a general terminal (no ssh/psql workflow, no wrapping tabs or floating panes). Its rich Claude Code integration (ACP) isn't available with a Claude subscription, only its Terminal Threads. delta remains useful and may be used to render diffs (v2).

## 2. Goals, non-goals, anti-goals

**Goals**
- Desktop-native-feeling terminal on all three OSes, with full mouse and keyboard parity.
- Terminals keep running when the window closes (and through GUI crashes or upgrades).
- Agent awareness: title from the agent, working/waiting/done/error state, an Overview with a tray icon, notifications, and a live **command-and-output feed** beside the agent's pane.
- Free-form **workspaces** (the equivalent of Zellij sessions) are the only grouping concept, with an optional auto workspace per repo. The Overview sub-groups terminals by worktree inside a workspace. Non-git terminals are handled gracefully.
- Highly customizable through settings; any reasonable personal preference is a setting (e.g. scrolling vs. wrapping tabs).
- Very good performance, verified against Alacritty (see §6).
- Pluggable: launch profiles, agent adapters, context providers.

**Non-goals**
- Multiplayer / shared workspaces and a web client.
- Remote attach over the network in v1 to v3. A client away from the server (e.g. a phone) is a later idea, kept in mind by new protocol work (#137).
- Zellij-style modal keybindings.
- Being an editor.
- Warp-style AI command input: the agents running in the terminal already do that job.
- Restoring process state across reboots (restore is browser-style, §9).

**Anti-goals (failure even if it "works")**
- Heavy or sluggish: worse typing latency or throughput than mainstream GPU terminals, or noticeable idle CPU.
- Default shortcuts that clash with Claude Code, shells, or editors.
- Features reachable only by keyboard, or only discoverable by reading docs.
- Plugins able to slow down typing or drawing.

## 3. Constraints

- Rust. Final targets are macOS, Windows 10+, and Linux (X11 + Wayland; the owner runs CachyOS, likely Wayland).
- **Platform order (owner's decision):** **Linux only until the app is in good shape** (not tied to a version number), then **Windows**, then **macOS**. The owner has no Mac for testing yet. Keep the core portable from day one: use cross-platform crates (portable-pty, a cross-platform IPC crate), put OS-specific code (process cwd, IPC transport, menus, notifications, tray) behind small platform modules, and allow no Linux-only assumptions in the session model, protocol or agent subsystem. CI should at least *compile* for Windows and macOS from early on (builder's call).
- Lightweight: small binary, low idle CPU and memory.
- On Wayland, apps can't place their own windows, so a dragged-out tab opens wherever the compositor decides. The owner accepts this.

## 4. Approaches considered (decided)

### 4.1 Session persistence
- **A. Separate background server + GUI client (CHOSEN).** The server owns PTYs, terminal state and agent state; windows are viewers. Agents survive GUI crashes and updates, several windows can view one server, and the v2 CLI falls out naturally. Cost: the client/server protocol is the hardest part of v1, and Windows needs named-pipe plumbing.
- B. A single process that hides to the tray. Simpler, but a crash or update kills every agent, and moving to A later means a rewrite.
- Existing backends rejected: **tmux control mode** (iTerm2-style) and dtach/shpool are Unix-only. **Embedding Zellij** (a library since 0.46) renders screens to ANSI for its clients, which doesn't feed a GUI, and would tie us to its model.

### 4.2 UI toolkit
- **egui/eframe + our own wgpu terminal renderer (CHOSEN)**, conditional on the v0 performance spike (§10) meeting targets. The terminal grid is drawn by our renderer, which handles shaping, ligatures and emoji, so egui's lack of ligature support only affects the chrome. egui is the lightest and fastest to iterate with, releases actively, and has AccessKit.
- iced: good text and terminal prior art (COSMIC Terminal), but no release in a year and no menus or docking upstream.
- gpui (Zed): best text and ready-made docks, but heavier and its API is churning during the move to a standalone repo.
- If the spike fails its targets, revisit (iced is the fallback).

### 4.3 Plugins (v3)
- **WASM plugins run in wasmtime, with Rust as the only officially supported SDK (CHOSEN)**, plus **declarative rules in the settings file** for simple cases. The sandbox is cross-platform with capability permissions and runs near native speed.
- Rejected: native Rust dylibs (no sandbox, unstable ABI); out-of-process plugins in any language (no cross-platform sandbox, and the owner doesn't want Python or Java plugins in the mix).
- **Hard rule:** plugins are event-driven and never sit on the input or render path. Every call has a time limit. A slow plugin can delay a label update, never a keystroke.

### 4.4 Terminal emulation
- `jetty-vt`, Jetty's own engine, for VT parsing and grid state (CHOSEN; ADR-0020, which replaced `rio-vt`, ADR-0018, itself replacing `alacritty_terminal`, ADR-0003).

### 4.5 Restore after reboot
- **Browser-style (CHOSEN):** remember where each pane was and what it was, not its process state (§9). The alternative, snapshotting scrollback and auto-relaunching commands, was rejected as heavier and riskier.

## 5. Architecture

```
┌──────────── GUI client (one process per OS window) ──────────────┐
│ egui chrome: menu bar, workspace switcher, tab bars, panes,       │
│ scratch terminal, Overview, activity panel, command palette, tray │
│ wgpu terminal renderer (glyph atlas, shaping, damage tracking)    │
└───────────────▲──────────────────────────────┬───────────────────┘
   screen updates, events                       input, commands
                │   local socket (Unix) / named pipe (Windows)
┌───────────────┴──────────────────────────────▼───────────────────┐
│ Server (background, one per user)                                 │
│ PTYs (portable-pty; ConPTY on Windows)                            │
│ jetty-vt grid per pane, typed OSC events (7501, 7,                │
│   9/99/777, 133/633, title)                                       │
│ Model: workspaces/tabs/terminals/sessions, profiles               │
│ Agent subsystem: status engine + adapters (Claude Code first)     │
│ Context subsystem: git provider (v1), others (v3)                 │
│ Persistence: session records + recently closed (v1),              │
│   full restore after reboot (v2)                                  │
│ Plugin host (v3, wasmtime)                                        │
└──────────────────────────────────────────────────────────────────┘
```

### 5.1 Vocabulary (owner-agreed; also used in the UI)

| Term | Meaning |
|---|---|
| **Window** | An OS window. It shows exactly one workspace at a time. |
| **Workspace** | A named, free-form set of tabs (with their split panes) and its layout, plus each window's scratch terminal. This is the equivalent of a Zellij session. You can create one ad hoc at any time, and it can be auto-created per repo (§7.7). |
| **Tab** | A tab in a workspace. It holds one or more terminals (splits). |
| **Terminal** | One pane: one PTY and its process tree. This is the unit that has a title, status, folder and context (e.g. repo/worktree/branch), and appears in the Overview. Terminals can be moved freely between tabs, workspaces and windows; a scratch terminal can be promoted to a tab. |
| **Session** | What a terminal is running, recorded so it can be restored: the working folder plus either an **agent session** (agent, its session ID, its resume command) or a **command session** (the last command run, e.g. `tail -f app.log`). A plain idle shell is a command session with no command. |
| **Context** | Facts about where a terminal is, reported by context providers: git (repo, worktree, branch) in v1; ssh host, database, etc. via plugins in v3. Context drives tab labels and the Overview's **sub-groups inside a workspace**. It never moves terminals. |

There is **no separate "group" concept** (owner's decision): the workspace is the grouping unit.

The list of every workspace and terminal across windows is the **Overview** in code, UI and docs, never "Inbox".

### 5.2 Lifecycle (my calls, refined with the owner)
- A tab's tint, branch label and status marker come from its focused terminal. The status marker shows the "loudest" state among its terminals (needs-you > error > done > working).
- **Closing a terminal or tab ends its processes**, but **its session is remembered** in a "Recently closed" list, like a browser's. The list survives reboots, and reopening an entry restores it as §9 describes. If an agent or a non-shell foreground process is running, ask for confirmation first.
- **Closing a window detaches its workspace.** All its terminals keep running in the server, and the workspace stays listed in the Overview and the workspace switcher, ready to reopen. Quitting the GUI detaches every workspace. The app menu also has an explicit **"Quit and end everything"**.
- **Ending a workspace** (explicit action, with confirmation) ends its terminals; their sessions go to Recently closed.
- *Note (2026-12-10, owner-approved recommendations):* a plain launch that reattaches the most recently detached workspace while others are still detached shows the notice "Reattached *name* (N more detached)" (`ServerMsg::Notice`), so detached workspaces do not pile up unseen.
- *Note (2026-12-09, v1 completion plan):* ending a workspace is implemented: Workspace → End Workspace…, the action `end_workspace`, the switcher's dropdown and every workspace row of the Overview, always behind a confirmation that lists what ends (`ClientMsg::EndWorkspace`, protocol 16). A window showing it closes, or in switcher mode switches to the most recently detached workspace. The confirmation marks running terminals from the busy flag, which misses a program run with `exec`, one started within the last poll and a background agent. See `docs/user/workspaces.md`.
- **A terminal is shown in at most one place at a time.** "Open here" or "Open in new window" *moves* it. Mirroring one terminal in two windows is out of scope.
- The server keeps running while it has any live terminal or any connected client, and exits when it has neither. **Opening the app always starts the server if it isn't running**, so from the user's point of view it's always there when the terminal opens. Session records live on disk, not only in the server. Opening the app always starts it if it isn't running, so from the user's point of view it is always there when the terminal opens.
- *Note (2026-12-10, ADR-0035, proposed):* a window showing only the Overview counts as a client here, so `jetty --overview` on a fresh server (after a reboot) shows Recently closed and restored workspaces without a stray shell; the tray helper never counts, and once Quit and End Everything or a shutdown has begun nothing keeps the server. `jetty --overview --confirm-quit-all` with no server exits without starting one.

### 5.3 Upgrades (my call)
- Running terminals survive **GUI** upgrades and crashes. A **server** upgrade doesn't hand live PTYs over to the new server: that's large on Unix, likely infeasible with ConPTY, and not worth it.
- When a newer client finds an older server, it says so and offers to restart the server later or now. Ending running terminals requires confirmation.
- The protocol is versioned so that a newer client can still list and attach to an older server for at least one release. Without v2 restore, an old server can't be restarted without ending its running terminals, so this window has to exist.
- v2 restore (§9) makes server restarts cheap: the workspaces come back detached with fresh shells, and agents resume from their own session IDs when the user says Run. `SIGTERM` (an upgrade restart, a reboot) ends every terminal but keeps the saved layouts and records nothing in Recently closed (ADR-0034).
- *Note (2026-12-09, v1 completion plan):* version negotiation and "Restart Now… / Later" are built ([ADR-0029](../../adr/0029-protocol-versions-from-1-0.md)). The handshake messages are frozen; the server welcomes a newer client at its own version; from 1.0 wire changes are new variants, sent only to peers whose negotiated version has them. From v1.1 each client keeps the previous release's protocol, so it can attach to the previous release's server and offer the restart for later; v1.0 speaks one version, so a v1.0 client refused by an older server offers Restart Now… or Later (closes the window).

### 5.4 Data flow
- The server holds the authoritative terminal state. Clients get screen updates (diffs of the visible grid plus scrollback on demand). Diffs versus snapshots, update coalescing, and encoding are left to the builder, subject to §6.
- More than one client can attach at once: several GUI windows, and the v2 CLI.
- The server starts on demand when the first client launches. Optional start-at-login comes in v2.
- If the client and server versions don't match, the client must detect it and handle it gracefully (exact policy is the builder's call).

## 6. Performance targets

These are the release bars. `scripts/release-gate.sh` runs the three windowed gates on a quiet machine (the
`performance` governor, the same grid as Alacritty, interleaved runs) and its summary thresholds match this section;
how to run it: `docs/rules/process/releasing.md`.
- **Input latency** (`scripts/perf-latency.sh`, `LATENCY_TARGET=jetty`): the median keystroke-to-composited-frame
  latency is at most one frame above Alacritty's on the same machine.
- **Throughput** (`scripts/bench-slice.sh`): `cat` of 100 MB and every vtebench case each reach at least 0.80 of
  Alacritty's speed (Alacritty's time divided by Jetty's).
- **Idle** (`scripts/bench-idle-mem.sh`): at most 0.20% CPU over 30 s for the server plus one client window with an
  idle shell. egui runs in reactive repaint mode, with no continuous redraw. The tray helper is not yet in the
  measurement: the script cannot run it without putting a second icon in the desktop's tray.
- **Memory** (`scripts/bench-idle-mem.sh`): client RSS under 100,000,000 bytes for one window with an idle shell;
  server RSS under 10,000,000 bytes idle, and under 10,000,000 + 10,000 × columns × 24 bytes after 200,000 lines of
  output have filled the default 10,000 lines of scrollback.
- Agent, context and plugin work never blocks the PTY read loop or the render loop.

## 7. Version 1 — "agents and most of the UI"

### 7.1 Windows, tabs, panes
- Tab bar style is a setting: **wrap onto multiple rows** or **scroll**.
- Each tab shows a status marker (working, waiting, done, error), the agent/session title, and a git branch label. Tabs from the same repo share a color tint.
- Drag tabs to reorder them. Drag a tab out to make a new window. Drop a tab on another window to merge it there.
- A setting controls whether new terminals open in a new tab or a new window by default.
- Workspace switcher dropdown to the left of the tab bar (when window mode is "switcher", §7.7).
- Split panes, resizable by dragging. A split is a shell in the same place: in the focused terminal's folder, it starts the focused terminal's profile again when that profile runs a shell (no command, no agent), else the default profile; it never starts a second agent. A profile's `split = "duplicate" | "default"` overrides that (an ssh profile can connect again). "Split with Profile" picks the profile. The client learns each terminal's profile from `TerminalView.profile` (protocol 19).
- **Scratch terminal** (owner decision, issue #17; replaces floating panes in v1): one drop-down terminal per window, Quake/Yakuake-style, toggled by a shortcut (F12), dropping over the current tab below the tab bar at ~40% height, resizable, kept running while hidden, "Promote to tab" from its context menu. Per-tab floating layers may come later.
- **One client process per window** (owner decision): each OS window is its own client process and server connection; dragging a tab out opens a new client process.
- **Menu bar:** drawn by egui (Linux now; Windows later). Native on macOS via `muda` when macOS support arrives. Menus: File, Edit, View, Workspace, Window, Help.
- Right-click menus on tabs, terminals, and Overview rows.
- **Command palette** listing every action with its shortcut.
- Everything is reachable by both mouse and keyboard.
- *Note (2026-12-07, owner decision, v1 polish plan A):* the menus are Terminal, Tab, Workspace, Window, View, Help, arranged by noun; this replaces "File, Edit, View, Workspace, Window, Help" above. Menu mode: Ctrl+Shift+Space (action `menu_mode`) or a lone Alt tap, then a letter picks a menu and a letter picks an entry; Esc backs out one level. Letters are assigned from the labels, shown as badges on the titles and entries, with a breadcrumb after the titles. Help has Keyboard Shortcuts, User Guides and About Jetty. User guides: `docs/user/keyboard.md`.
- *Note (2026-12-09, menus and dialogs plans 1 and 2):* the menus are File, Edit, Pane, Tab, Workspace, Window, Help; this replaces the Terminal and View menus in the note above. Every built-in entry is always present, greyed when it cannot run, so menu-mode letters never move; only single window mode (§7.7) leaves out the entries that open a window. A pane can leave its split and become a new tab after its own, still running (Promote Pane to Tab, `ClientMsg::PromotePane`, protocol 15). Every modal dialog shares one padded, content-sized frame. A dialog whose buttons end processes, type commands or write global settings (the confirmations, Re-run, Consent) has no default button: Enter presses only a button the user has moved the keyboard to, and the first Tab moves it to the safe button (Cancel, Not now, Just Reopen; Cancel for a held command). A dialog that opens without the user's action (Consent, a held command) takes no answer for its first half second. A rename dialog's field takes Enter as Rename. Entries and menu-mode letters: `docs/user/keyboard.md`.
- *Note (as built, ADR-0014):* the cross-window drop was timed on KWin Wayland: release to claim took 6 to 9 ms, well inside `ENTER_SLACK` (500 ms) and `OFFER_TTL` (250 ms), so the constants stand. GNOME and Sway are not measured.
- Chrome uses a proportional UI font (§7.10); only terminal content is monospace.

### 7.2 Keyboard and text
- Default shortcuts follow Windows Terminal and Konsole conventions (e.g. Ctrl+Shift+T new tab on Win/Linux, Cmd+T on macOS). No modal editing: typing always reaches the program unless the user enters a keyboard mode (menu, resize, search, select), and Esc leaves it. All shortcuts can be remapped.
- *Note (as built, owner decisions in the v1 polish plan):* no default shortcut uses F1 to F11, which TUI programs such as mc and htop use; F12 toggles the scratch terminal (the drop-down terminal convention). Close Tab, Rename Tab and Reopen Last Closed have no default: Konsole's chords clash (Ctrl+Shift+W is Close Pane here, as in Windows Terminal; Ctrl+Alt+S is Emacs's `isearch-forward-regexp`). Ctrl+Shift+Left/Right move the tab (Konsole), so nano and micro lose them for word selection.
- Keyboard select-and-copy mode, plus mouse selection (drag, double-click word, triple-click line, Ctrl+Alt+drag
  block, kitty's chord: one line per row). Select mode is Ctrl+Shift+M; arrows, word and page moves, Shift
  extends, Enter or Ctrl+Shift+C copies, Esc leaves.
- Scrollback search, with regular expressions and every match highlighted (#60). The search bar is Ctrl+Shift+F;
  Enter (Find Next, toward older text) and Shift+Enter (Find Previous, toward newer) move between matches, Alt+R toggles regex, Esc closes. Both are keyboard modes, exclusive with
  menu mode and resize mode (ADR-0023).
- Optional programming ligatures for punctuation runs (`font.ligatures`, default off; ADR-0023).
- Kitty keyboard protocol (#58), so programs such as Claude Code and Neovim can tell keys like Shift+Enter from Enter.
- IME input with the preedit text drawn in the terminal (#59), for CJK and other composed input.
- *Note (2026-12-09, v1 input plan):* input methods compose in the grid at the cursor and only committed text is typed; the kitty keyboard protocol is on by default and `[keyboard] kitty_protocol` turns it off. See `docs/user/keyboard.md`.

### 7.3 Profiles
- The client resolves a profile into full launch details (command, args, folder, environment) and sends them to the server; the server doesn't read or watch the settings file (owner decision). Profile commands start through the user's login shell so `claude` resolves when Jetty is launched from the desktop.
  - *Note (as built, 2026-12-09):* profiles are still resolved by the client, but `apps/server` now reads and watches `config.toml` for the server's own settings (`[status]`, `[keyboard] kitty_protocol`, `scrollback_lines`, `shell`, `[shell_integration] enabled`, and `[tray]`/`[notifications] enabled` for the helper) and hands them to `jetty-server` as `ServerConfig` and `LiveSettings`. The `jetty-server` crate itself has no `jetty-config` dependency.
- Defined in the settings file. Each has a name, command and arguments, a starting folder (fixed, or "the current pane's folder"), environment, icon, optional shortcut, and optional agent adapter.
- They appear in the new-tab dropdown, the command palette, and on their shortcuts. Without a shortcut of its own, the Nth of the first nine profiles opens with Ctrl+Shift+N (Windows Terminal's convention). Digit chords match the key's place (the physical key), then the typed key, so they work on any layout (Ghostty does the same).
- Ships with defaults for the user's shell and "Claude Code here."

### 7.4 Agent subsystem
- **Status engine.** The primary source is **OSC 7501** ("program status": `state`, `kind`, `progress`, `title`, `msg`, `app`, `id`; spec at https://www.superlogical.com/rex/docs/build/program-status). Claude Code, Codex, OpenCode, Copilot CLI, goose, Amp and others emit it. Fallbacks are OSC 9/99/777 notifications, BEL, OSC 133/633 exit codes, a long-running-command threshold, and "busy output went quiet" (thresholds configurable).
  - *Bound (as built):* only Claude Code's OSC 7501 output has been checked against Jetty; the other agents above are listed from their own claims. How Jetty decides each status: `docs/user/agents.md`.
- **Status states** (shown in tabs and the Overview), matching Zellij's inbox: Needs you, Failed, Done, Working, Gone quiet, New output.
- **Adapter interface:** one adapter per agent. It provides detection (from the profile, or from any process of the terminal's foreground group by its name, executable or an identity file the adapter names, such as Claude Code's `sessions/<pid>.json` matched by pid and start time), title/session name, session ID, an activity feed source, and a resume command (used in v2). v1 ships the **Claude Code adapter** plus a **generic OSC 7501 / heuristic adapter**.
- **Claude Code adapter:**
  - Title comes from Claude's session name.
  - The session ID is captured for v2 restore.
  - Activity feed sources (owner's decision):
    1. **Default: read Claude's local session transcript** (JSONL under `~/.claude/projects/…`). Read-only, needs no setup. The builder must tolerate format drift: unknown fields or entries are ignored, never fatal.
    2. **Agents the terminal launches itself** (via a profile): enable Claude's hooks **for that process only**, through command-line arguments or environment variables (e.g. a per-session settings file passed on the command line). Global config is never touched. The builder verifies which mechanism current Claude Code supports.
    3. **`claude` typed by hand in a plain shell** (detected by process): show a **one-time, clearly worded prompt** offering to add the hooks to the user's global Claude settings. It says exactly what will be written and where, and gives "Add", "Not now" and "Never" choices. Nothing is written without consent. The transcript keeps working either way.
  - **Principle:** the terminal may change an agent's settings, but only after telling the user what it'll change and getting their OK.

### 7.5 Activity panel ("what the agent is doing")
- A collapsible column beside an agent's pane (right side by default; side and width configurable). Toggle it from a menu, a shortcut, or the tab's right-click menu.
- Shows the **shell commands the agent ran and their output**: one entry per command with a pass/fail mark, duration, and a "running" state. Newest is at the bottom, with auto-scroll unless the user has scrolled up. Click an entry to expand its full output.
- v1 shows shell commands only. Showing other tool calls (file edits, reads) is a later setting.
- *Note (2026-12-10, owner-approved recommendations):* the panel no longer opens by itself (`open_for_agents` defaults to false): opening at the agent's first command shrank its terminal mid-turn while it streamed. A quiet "N commands" pill at the top of an agent's pane opens it. Opening or closing an agent's panel is one choice for every agent terminal, saved to `open_for_agents`, so it holds in every window and after a reattach.

```
┌─ claude: fix-auth-tests ──────────┬─ Agent activity ─────────────┐
│ > I'll run the test suite...      │ ✓ git status          0.1s   │
│                                   │ ✗ cargo test auth     4.2s ▸ │
│                                   │ ✓ rg "fn refresh" src  0.0s  │
│                                   │ ⋯ cargo test auth  (running) │
└───────────────────────────────────┴──────────────────────────────┘
```

### 7.6 Overview (inbox + session manager in one) and tray
- **One Overview window** replaces Zellij's separate session manager and inbox. You open it from the tray icon, the menu, the command palette or a shortcut.
- **Arranged by workspace.** Each workspace is a section; it shows its window if it's open, or is marked detached. Inside a workspace, terminals are **sub-grouped by context**: by worktree when they're in a git repo (the common case, a per-repo workspace), with terminals that have no context listed plainly. Context-provider plugins (v3) can contribute additional sub-group arrangements (e.g. by ssh host or database); when more than one applies, the user picks which to use for each workspace (my call).

```
▾ terminal-emulator                       window 1
    main        ● claude: plan-architecture   idle
    feat-tabs   ● claude: multiline-tabs      ⚠ needs you
    feat-pty    ● claude: conpty-backend      working
                ○ zsh
▾ ops                                     detached
                ○ ssh deploy@prod-box
                ○ psql staging
▸ Recently closed (4)
```
- Each terminal row shows its status, title, branch, and which workspace/window it's in.
- **Filter** by state, e.g. "Needs me", with Zellij's states: Needs you, Failed, Done, Working, Gone quiet, New output.
- **Live preview** of the selected terminal. You can **type into the preview** without switching to it.
- Actions: open here or in a new window, move to a workspace, rename, mark seen, mute, watch, end.
- Also lists **detached workspaces** (with reopen) and **Recently closed** sessions (with restore).
- **Tray icon (v1)** with a "needs you" count; clicking it opens the Overview. On Linux this uses StatusNotifierItem. Some desktops (e.g. stock GNOME) need an extension to show tray icons, so the Overview must always be reachable without the tray.
- **No "jump to next" shortcut** (owner's decision); the Overview and tray cover it.
- Desktop notifications, configurable per state, with "only when the terminal isn't visible and focused" as the default.
- **As built (ADR-0021; user guide `docs/user/notifications-and-tray.md`):**
  - The Overview is an overlay inside the window it is opened from (Ctrl+Shift+O, Workspace → Open Overview, the palette), not a separate window. Opened from the tray with no window open, a new window shows only the Overview and attaches whatever you pick in place. There is no pop-out window.
  - A small helper, `jetty-tray`, owns the tray icon and the desktop notifications, so both work with no window open. The server starts it and restarts it a bounded number of times.
  - **Mute** silences a terminal and drops it from the tray count; **Watch** notifies on every change into a state other than Idle.
  - Notifications stack (one per event) and are withdrawn when someone looks at the terminal or it ends. A Needs you
    notification never expires on its own (`expire_timeout` 0) and keeps normal urgency: critical would break through
    Do Not Disturb on Plasma and GNOME, many times a day. Programs' own notifications (OSC 9, 99, 777) are forwarded under the same rules, with their own setting (`program`).
- *Note (as built, UI refresh and UI feedback rounds; where it differs from the arrangement and filter above, it wins):*
  - The Overview is a panel centred over the dimmed window; a window opened with only the Overview fills with it.
  - **Group by Status** is the default: one heading per status in loudness order, idle terminals under a folded
    **Quiet**; scratch terminals are listed too, as the Needs-you badge counts them. **Group by Workspace** shows each workspace as a card (its header: name, repo and branch, where it is
    shown) with its terminals sub-grouped by worktree, and Recently closed. **Show** filters the workspace view to one
    status; **Clear all** marks every Done, Failed and New output terminal seen (`MarkAllSeen`). The grouping and the
    Quiet and Recently closed folds are remembered across windows and restarts (client state); Show and the search
    are per window, so a stale filter never hides a Needs-you row.
  - A single click selects a row and previews it, and never switches or raises anything; a double click or Enter
    opens it. A terminal row's **Move to New Window** (Shift+Enter) moves only that terminal, not its tab, into a new
    workspace with its own window (`MoveTerminalToNewWindow`, protocol 21), as Konsole, kitty, WezTerm and iTerm2 do;
    the whole tab moves with Tab → Move Tab to New Window. While the keyboard is in the preview, the terminal takes the preview's size, and gets its own window's
    size back when the preview lets go (ADR-0021).
  - The menu bar has an **Overview** button with a Needs-you badge. User guide: `docs/user/notifications-and-tray.md`.

### 7.7 Workspaces, windows and context
- **Git context:** the main repo is resolved through git's common dir, so all worktrees of a repo are recognised as one repo; then worktree and branch. If a terminal moves its folder (`cd`) to another worktree, its context and its Overview sub-group update automatically, but its workspace doesn't change.
- **Workspaces** are free-form, as in Zellij: create one ad hoc at any time, name it, and move terminals in and out.
- **Auto workspace per repo** (setting, off/on): a new terminal started in a repo goes into that repo's workspace, which is created if needed and named after the repo. Terminals outside any repo go into the current workspace. This applies automatically only when a terminal is created. If a terminal later `cd`s into a **different repo** (moving between worktrees of the same repo doesn't count), it is **not** moved automatically (owner's decision: moving it would be confusing). Instead a small **toast** says "This terminal is now in *<repo>*" and offers a **Move to <repo> workspace** button. My calls: the toast appears only when auto workspace per repo is on; it dismisses itself after a few seconds; and it isn't shown again for that terminal until it changes repo again. **Exception (owner, 2026-12-07; ADR 0028 ruling R7):** a terminal alone in its workspace (one tab holding only it; the scratch terminal doesn't count) gets no toast. Instead, when no other workspace has that repo, its workspace adopts it (taking the repo's name unless the user renamed the workspace); otherwise nothing happens. A workspace follows its lone terminal: when that terminal enters another repo, the workspace adopts that one under the same rules; leaving every repo keeps the last (owner, 2026-12-10, issue #370).
- **Window mode** (setting):
  - **One workspace per window:** opening a workspace opens its own window.
  - **Workspace switcher:** a dropdown to the left of the tab bar switches the window between workspaces, Zellij-style. Workspaces shown elsewhere are marked, and choosing one moves it here.
- A new window with no workspace gets a new auto-named workspace, which can be renamed.
- *Note (2026-12-09, UI feedback round):* new workspaces are named with two words, adjective-noun (`brave-otter`), not `workspace-N`; repo-adopted and per-repo workspaces still take the repo's name, and a renamed workspace keeps its name. A third window mode, `single` (`[workspaces] window_mode`; default stays `window`), is the switcher with no second window: what would open a window uses the window used most recently instead, a tab dragged outside the window moves to a new detached workspace, and launching `jetty` again hands its request to that window and exits. Details: `docs/user/workspaces.md`.
- **Working-folder tracking:** OSC 7 from shell integration first, with platform process-cwd polling as the fallback (Linux `/proc`, macOS libproc; on Windows shell integration is effectively required). An OSC 7 folder counts only when its host is empty, `localhost` or this machine's host name; one from another host (a shell over ssh) is ignored, so the terminal keeps its last local folder.

### 7.8 Shell integration
- Shipped scripts for bash, zsh, fish and PowerShell. They emit OSC 7 (folder), OSC 133 (prompt and command marks, exit code) and the command text (OSC 633;E style).
- v1 uses them for folder tracking and exit codes. v2 uses them for "last command" restore.
- Install method (auto-inject vs. documented snippet) is the builder's call. Prefer auto-injection where it's safe, as WezTerm and VS Code do.

### 7.9 Settings
- A settings file (format: **TOML**, my call), reloaded live when it changes.
- v1 settings include: font family/size/fallbacks, ligatures on/off, color scheme (ships a few), tab bar style (wrap/scroll), tab position, activity panel side, keybindings, profiles, notification rules, status thresholds, scrollback size, cursor style, opacity, and default new-terminal target (tab vs. window), window mode (one workspace per window vs. switcher), and auto workspace per repo.
- **The Settings dialog** (File › Settings…, Ctrl+,, the palette) edits every single-value setting. It renders from one catalogue (`jetty_config::entries`); lists and maps (`[keys]`, `[[profiles]]`, `font.fallbacks`, `shell`) stay in the file, and the dialog opens it. It is modal, with Cancel and Save and no Apply. Look settings preview in the window as they change; keyboard settings and those that act outside the window apply at Save. Save writes only the changed keys, in one write; Cancel puts the window back. A row says when its change waits (new terminals, after restart), and a setting that does nothing yet gets no row. User guide: `docs/user/settings.md`.
- *Note (2026-12-09, UI feedback round):* `[workspaces] window_mode` also accepts `single` (§7.7).
- *Note (2026-12-10):* `[selection] word_chars` (default Konsole's and kitty's `:@-./_~?&=%+#`) sets what a
  double-click word and select mode's word moves take in; a double-click word drops one trailing `.`, `:` or `,`.
- *Note (2026-12-09, v1 completion plan):* every setting follows the file live, except opacity below 1.0 in a window opened opaque (it applies when the window is reopened). The server's settings (`[status]` at once; `kitty_protocol`, `scrollback_lines`, `shell` and `shell_integration.enabled` for terminals started after) and `[tray] enabled` follow it too. See `docs/user/settings.md`.
- *Note (2026-12-07, v1 polish plan A):* implemented so far: `font.family`, `font.size_px`, `font.fallbacks`, `[colors] scheme` (jetty-dark, solarized-dark, solarized-light, gruvbox-dark; per-field colour overrides were later removed, and custom colours wait for the theme editor, #20), `tabs.style`, `tabs.position` (top or bottom only; vertical tabs are deferred), `cursor.style` (block, beam, underline; no blinking), `window.opacity`, `scrollback_lines`, `emoji_font`, `[keys]`, `[[profiles]]`, `default_profile`, `shell`, `shell_integration.enabled`, `[menus] alt_tap` and `alt_letters`. Ligatures belong to plan B. Every setting with its default and range: `docs/user/settings.md`.

### 7.10 Look (owner's taste; binds new UI)
- Modern and simple, roomy rather than dense. A new piece of UI gets a mockup the owner picks from before it is built.
- **Fonts.** The chrome uses Inter (Regular, and Medium for emphasis such as the selected tab) at about 10 pt (13.5 egui
  points), bundled under the SIL OFL (ADR-0024). Only terminal content is monospace.
- **No separator lines.** Fills and space separate things, not rules, accent bars or stripes. The lines kept are the
  ones that carry meaning: the drop outline of a dragged tab, split separators (the resize handles) and the
  activity panel's edge. With more than one pane shown, the panes without the keyboard are dimmed slightly toward the
  background (`[panes] unfocused_dim`, default 0.2) and their cursor is a hollow box; there is no focus border.
- **Quiet pills** for small labels and counts.
- **Colours come from the colour scheme** (`ChromeColors`, derived from the terminal's palette), and chrome text keeps
  a WCAG contrast of at least 4.5 against its fills.
- **Nothing shifts on a state change.** Every tab reserves its status marker's slot whether one shows or not, and an
  Overview row does not move while its status stays the same.
- **Window size.** A window opens at 1280×800; size and position are not remembered (owner). The intended end state is
  xdg-session-management-v1 (#133). Running under XWayland to get positions back is rejected.

## 8. Version 2 — worktree and agent conveniences
- **Restore after reboot**, browser-style (§9; built, ADR-0034), plus optional server start at login.
- **New agent in new worktree:** enter a branch name; the terminal creates the worktree (location configurable) and launches an agent profile in it, in the repo's workspace. One-click removal of a worktree when done, with a warning about uncommitted changes.
- **Changed-files view** per worktree, beside the activity feed. It may use `delta` for diff rendering if it's installed.
- **Ctrl/Cmd+click file paths** (`src/pty.rs:42`) in output to open them in the configured editor at that line. URLs are clickable too.
  - As of 2026-12-09, links have shipped: Ctrl+click opens paths and URLs, and OSC 8 links are stored and clickable
    ([links spec](2026-12-09-links-and-previews-design.md), [ADR-0036](../../adr/0036-links-window-asks-server.md)).
    Media previews are the second plan.
  - Hovering a path to an image, audio or video file previews it: metadata, and a thumbnail for images and cover art. Ctrl+click opens media in the desktop's default application; nothing plays inside Jetty (#155).
- Saved layouts (e.g. agent pane + activity panel + shell below) usable as profiles. Swap layouts are optional.
- Stacked panes, pinned floating panes, break a pane out to a new tab, and broadcast input to every terminal in a tab or workspace.
- CLI control: run, act, and stream events as JSON.
- **Agent control:** an agent starts other agents (any vendor) in new tabs with a prompt, waits for them and reads their results, through a server control API exposed over MCP (#136, [design](2026-12-08-agent-control-design.md)).
- From other terminals (survey, 2026-12-06; each issue names the terminals that have it):
  - OSC 8 hyperlinks, drawn and clickable (#61).
  - Prompt navigation from shell-integration marks: jump between prompts, select or copy a command's output (#62).
  - OSC 9;4 progress shown in the tab (#63).
  - Pane zoom and directional pane navigation (#64).
  - Quick-select hints: pick a hash, path or URL on screen from the keyboard (#65).
  - Drag and drop files to paste their paths (#66).
  - Paste safety: warn on multi-line and large pastes (#67).
  - Follow the system light/dark theme (#68).
  - Screen reader access to terminal text (#69).

## 9. Restore design (v2)
Built ([ADR-0034](../../adr/0034-saved-workspace-layouts-and-restore.md); user guide `docs/user/workspaces.md`):
- Saved continuously, at most once a second after a change and only when more than titles changed: every workspace with its tabs, split trees and ratios, focus and custom titles, plus each terminal's **session** (§5.1): folder, title, profile, launch command, agent (adapter and session ID) and the running command from shell integration. Window assignment is not saved: workspaces come back detached.
- Screen contents and scrollback are **not** saved.
- On a server start after an unclean end (a crash, a reboot or logout, a restart for an upgrade), every workspace comes back detached, each pane a fresh shell in its saved folder; a plain launch reattaches the most recently used one. Quit and End Everything clears the saved layouts; closing a window keeps them.
- **Nothing re-runs automatically.** A pane holds one command: the agent's resume command (Claude: `claude --resume=<id>`), else the running command, else the launch command. The window asks with the re-run dialog (Run / Don't Run / Cancel) instead of a banner.
- A command that attached to a session persisting elsewhere (ssh into tmux/zellij/screen, mosh) needs nothing special: running it again reattaches.

## 10. Version 0 — performance spike (first piece of work, throwaway)
- A minimal server + client: one PTY, alacritty_terminal, the wgpu grid renderer inside an egui window, and the IPC link.
- Measure against Alacritty for the §6 targets: latency, throughput, idle CPU, memory. Measure the **renderer, the toolkit and the IPC hop separately**, so that a miss can be attributed to one of them.
- Exit (my call):
  - Targets met → continue with egui.
  - Toolkit is the cause → switch toolkit (iced is the fallback).
  - IPC hop is the cause → optimize the transport (update coalescing, shared memory, smarter diffs) while **keeping the client/server architecture**, because persistence is core.
  - Still missing after that → take it back to the owner before relaxing any §6 target.
- Code is not kept by default.

## 11. Version 3 — opening it up
- WASM plugin host (wasmtime, typed interface via WIT/component model), Rust SDK, capability permissions shown to the user at install, time limits, event-driven only.
- Plugin kinds: launch profiles (already config), **agent adapters**, **context providers**.
- Context providers: ssh (remote host), postgres/other DB CLIs (engine · host · database). Their output drives tab labels **and** extra Overview sub-group arrangements inside a workspace (e.g. by host or by database).
- Declarative settings-file rules for the easy cases (e.g. "process `psql` → label from `-d`").
- Dedicated adapters for agents that don't emit OSC 7501 (Gemini CLI, Aider, Cursor CLI).
- In-app settings screen and theme editor.
- **Getting-started window** (my call to place it here; the owner said "eventually"). On first run it detects installed agents and offers their integrations (e.g. Claude hooks), explaining each change. It sets up shell integration, then picks font, theme and tab style. New users will just type `claude`, so the out-of-the-box experience depends on this.
- Open scrollback in `$EDITOR`.
- From other terminals (survey, 2026-12-06):
  - Output triggers: regex rules that highlight, notify or set status (#70).
  - Shell integration over ssh (#71).
  - Appearance settings: minimum contrast, font features, visual bell, background blur (#72).
  - Cursor trail animation, off by default (#73).
  - tmux control mode (`tmux -CC`): remote tmux windows as Jetty tabs (#74). This is a client feature; §4.1 rejects tmux only as Jetty's own server.
  - Command blocks: each command and its output as one unit, as in Warp (#115).
  - Inline images: the kitty graphics protocol, sixel and iTerm2's OSC 1337 (#56). The engine inventory puts them in v3; jetty-vt parses them, places them on absolute lines, and the protocol and renderer carry them.

## 11a. Later — Windows (after Linux is in good shape)
- ConPTY via portable-pty, named-pipe IPC, PowerShell shell integration (required for folder tracking), Windows notifications and tray, and an installer.

## 11b. Later — macOS (after Windows)
- Native menu bar via `muda`, libproc cwd, notifications and menu-bar icon, app signing and notarization, Cmd-based default keymap.

## 12. Left to the builder
- Crate choices beyond those named: IPC library, git library (`gix` vs `git2` vs shelling out), shaping library (cosmic-text / swash / parley), config crate.
- Wire protocol and encoding, and screen-update strategy (within §6).
- Exact default keymap (within the WT/Konsole conventions and no-clash rule).
- Shell-integration install mechanism.
- Repo layout and workspace structure.
- Project name.
