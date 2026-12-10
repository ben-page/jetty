# 0032. Saved workspace layouts, restored detached with fresh shells

- Status: Proposed (the owner approved the restore rule in the recommendations review; the file format awaits review)
- Date: 2026-12-10
- Deciders: owner, Claude session

## Context
Spec §4.5 and §9 choose browser-style restore: remember where each pane was and what it ran, not its process state
(ADR-0007). Until now only Recently closed survived the server: a reboot, a logout or a newer client restarting the
server (ADR-0015) sent `SIGTERM`, which ended every terminal into a flat Recently closed list with no workspaces, tabs or
splits, and a crash or `SIGKILL` wrote nothing at all, so the sessions themselves were lost. Processes cannot survive
the server (spec §5.3), so what can survive is the arrangement: windows' workspaces, their tabs and split trees, and
each terminal's folder and what it ran.

Two risks bound the design. Saved scrollback puts secrets on disk in plain text (kitty and Windows Terminal store it).
Running a saved command again on its own is unsafe: it may be destructive, interactive or tied to a context that is
gone (Zellij holds commands behind "Press ENTER to run"; tmux-resurrect runs only a safe list).

## Decision
- **What is saved.** The server keeps every workspace's layout in `$XDG_STATE_HOME/jetty/layouts.json`: its name,
  whether the user named it, its repo, its tabs in order with the active tab, each tab's split tree with ratios, its
  focused terminal and custom title, and its scratch terminal. Per terminal: its folder, title, profile name, the
  command it was launched with, the agent detected or launched in it (adapter and session id), the trusted command its
  shell was running (shell integration), and a command still held from an earlier restore. Never the screen,
  scrollback or the launch's environment.
- **The format.** A versioned JSON store file like the others in `jetty-persist` (`{"version":1,"workspaces":[…]}`,
  with their shared rules). A split is `{"split": {dir, ratio, a, b}}` and a terminal is `{"leaf": {...}}`. The file is
  private (0600 in a 0700 folder) and written atomically: a private temp file beside it, `fsync`, rename; a failed
  write leaves the previous file whole. An unreadable file is moved aside (`layouts.json.corrupt-<time>`) and nothing
  is restored; a file from a newer version restores nothing, is warned about once, and is never overwritten. On load,
  a field core or the wire would refuse (a command with control characters or over the cap, an invalid agent id, a
  profile name the wire refuses) is dropped and logged, never the terminal; titles are cut to the wire's cap. A format
  change bumps `version` with its migration step, as for every store.
- **When it is saved.** The router marks the layouts changed on every message it handles and on a folder it observes
  changing. At most once per second after a change it builds the layouts from the model and, if anything besides
  terminal titles differs from the last save, sends them to the existing `jetty-persist` thread, which coalesces to the
  newest and writes. A program retitling itself many times a second never rewrites the file; its title rides along with
  the next real change. Nothing is saved on a PTY read loop or the render path, and the router never touches the disk.
- **Restore.** On start, the server restores whatever the file holds. The file holds workspaces only when the last
  server ended without Quit and End Everything and with workspaces open: a crash, `SIGKILL`, a reboot, a logout or a
  restart for an upgrade. Each workspace comes back **detached**, the most recently used last, so a plain `jetty`
  reattaches it first; every terminal starts as the shell in its saved folder (the server's folder if that is gone),
  with its profile's name and saved title. The Overview lists them like any detached workspace.
- **Nothing runs on its own.** A terminal that ran something other than a plain shell holds one command: a command
  still held from before; else the agent's resume command from its adapter (the optional `AgentAdapter::resume_command`,
  reached through `AgentService::resume_command`; Claude Code: `claude --resume=<id>`, only for a safe id); else the trusted command its shell was running; else the command it was launched
  with, quoted for a shell. A window showing the terminal, while no program runs in it, asks with the re-run dialog
  ("Run" / "Don't Run" / Cancel) and answers with `ClientMsg::AnswerHeld`. Run types the command at the prompt (in the
  terminal's paste mode); a terminal whose foreground is a program, or whose shell reports a running command, keeps its
  command, the window gets a notice and asks again once the terminal is idle. Cancel leaves the command held and that
  window does not ask again; another window does. A held
  command is saved, so it survives further restarts until answered.
- **Ending.** Quit and End Everything clears the saved layouts at once (the user ended everything on purpose;
  restoring would surprise). Closing a window and detaching keep them. A server that exits because its last terminal
  ended saves an empty layout on its way out. A panic that ends everything saves nothing more: the layouts last saved
  are restored, as after a crash.
- **`SIGTERM` keeps the layouts.** This amends ADR-0015's "`SIGTERM` stays Quit and End Everything": on `SIGTERM`,
  `SIGINT` or `SIGHUP` the server still notes every terminal's folder, ends every terminal, tells every window
  `WindowClosed` and exits, but it saves the layouts instead of clearing them and records **no** Recently closed
  sessions, since the next server restores them. If a terminal ended on its own since the last save, the pending change
  is not saved: when a session shuts down, its shells can die before the server handles its own signal, and the layout
  from before that is the one to restore.

## Alternatives considered
- **Save scrollback** (kitty's `restore_session_after_logout`, Windows Terminal from 1.21). Puts secrets on disk in
  plain text and makes the file large; the owner's browser-style restore rules it out.
- **Run saved commands again automatically,** or a safe list (tmux-resurrect). A command's safety depends on its
  context, which a list cannot know; holding every command behind the re-run dialog costs one click.
- **Restore attached, reopening the windows.** Windows open where the desktop places them (no size or position is
  remembered, spec §7) and several windows at once after a login is a surprise; detached workspaces wait in the
  Overview and the switcher, and a plain `jetty` reattaches the most recent one.
- **Save on every change** without the one-second delay. A burst (a split, a resize, a few `cd`s) would `fsync` the
  file for each; one second bounds both the writes and what a crash loses.
- **A periodic save** (Zellij every 60 s). Loses up to a minute on a crash and writes while nothing changes.
- **Keep recording Recently closed on `SIGTERM`.** Every restart would push the restored terminals' sessions into
  Recently closed as well, evicting the user's real history (it holds 50) with duplicates of terminals that came back.
- **Quit and End Everything puts whole workspaces into Recently closed** for reopening with their layout. Larger (a
  new kind of Recently closed entry, its menu and Reopen path); the owner chose clearing.
- **Processes that survive the server** (iTerm2-style per-terminal holder processes). Keeps the programs themselves
  running through a crash or an upgrade; large on Unix and not planned.

## Consequences
- A crash or a reboot costs the processes and their screens, not the arrangement; an upgrade restart through
  "Restart Now…" brings the workspaces back once both the old and the new server save layouts.
- `jetty-core` holds the saved types and the restore rule (`Model::saved_layout`, `Model::restore`,
  `Model::end_for_restart`, `SavedTerminal::held_command`) and the `LayoutStore` port; `jetty-persist` holds the JSON
  format; the server holds the save timing (`LayoutSaver`) and the restore at start. File I/O stays on the persist
  thread.
- The wire carries a terminal's held command (`TerminalView::held_command`) and its answer (`ClientMsg::AnswerHeld`),
  protocol 20. The held-command dialog is one the user did not open, so it arms before it takes an answer, as the
  consent dialog does.
- A held command typed before the shell's line editor starts lands in its cooked-mode line buffer (4095 bytes); the
  window asks only once the terminal is shown, so in practice the prompt is up.
- Every `ServerConfig` names a `LayoutStore`; tests and tools that need none use `NoLayouts`.
