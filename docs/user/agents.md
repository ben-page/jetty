# Agents

Jetty shows what each terminal is doing with a status marker on its tab and in the
[Overview](notifications-and-tray.md#the-overview). For a coding agent such as Claude Code it also names the tab after
the agent's session and lists the shell commands the agent runs in an activity panel beside the terminal.

## Status markers

| Marker | Status | Means |
|---|---|---|
| amber dot | Needs you | A program is waiting for you: a question, a permission, a sign-in. |
| red dot | Failed | Work failed. |
| green dot | Done | Work finished. |
| tan ring | Gone quiet | A program printed for a while, then stopped. It may be waiting. |
| blue ring | Working | Something is running. |
| small grey dot | New output | Output arrived while the terminal was out of sight. |
| none | Idle | Nothing to show. |

Hover a tab to see its status in words, with the program's message if it sent one. A tab shows the loudest status of its terminals, in the order of the table:
Needs you is the loudest, New output the quietest. Every tab keeps room for a marker, so a marker appearing never
moves your tabs.

Looking at a terminal clears Done, Failed and New output: it must be on screen in a focused window, or in the
Overview's preview for about a second. Typing into a terminal clears a Needs you that came from a bell or a
notification.

## How Jetty decides a status

- **The program says so.** Programs that support OSC 7501 report their own status: working, done, blocked (Needs
  you), failed or idle. Claude Code does. A program's Working and Needs you reports are dropped when your shell is
  back in the foreground.
- **Needs you** also comes from a bell, or from a program's own desktop notification (OSC 9, 99 or 777), while a
  program other than your shell is in the foreground and it has sent no status report of its own.
- **Working** also comes from a command that has run for 10 seconds with a program in the foreground.
- **Done** and **Failed** also come from the end of such a Working command: Failed when it exits with an error, Done
  otherwise. Jetty sees commands start and end through [shell integration](shell-integration.md).
- **Gone quiet** comes from a program, not your shell, that printed for at least 2 seconds and then printed nothing for
  30 seconds.
- **New output** comes from any output while the terminal is not on screen.

When several apply, the loudest shows. The three times are settings: `[status]` in [settings](settings.md#status). A
change applies at once, to every terminal.

Some cases these rules miss: a program started with `exec` looks like your shell, and a long loop of shell builtins
never shows Working.

## The tab title

A tab is named, in this order: the title you gave it (Rename Tab), the agent's session name, the title the program
reports in OSC 7501, the window title the program sets, then the folder.

## The activity panel

The activity panel lists the shell commands a detected agent runs, one row each: a mark (✓ passed, ✗ failed, ⋯
running, ■ interrupted), the command's first line and how long it ran. The newest is at the bottom, and the list
follows it unless you scroll up. Click a row to show its output.

- **It stays closed until you open it**, so it never takes width from an agent's terminal in the middle of a turn.
  Once a detected agent has run a command, a quiet **"N commands"** pill shows at the top of its pane, on the panel's
  side; click it to open the panel.
- **Show or hide it** with the pill, Pane › Activity panel, **Ctrl+Shift+Y** (`toggle_activity_panel`), or the
  right-click menu of a tab or a pane. For an agent, Jetty remembers your choice for every agent terminal, in every
  window and after you reattach or restart: it saves `[activity_panel] open_for_agents` in `config.toml`. For a
  terminal without an agent, it changes that terminal's panel in this window only.
- **Side and width:** `[activity_panel] side` and `width_px`, or drag the panel's edge.
- A pane too narrow to keep 20 columns of terminal beside the panel shows no panel.
- The panel lists shell commands only, not file edits, reads or other tool calls, and not the commands of an agent's
  subagents. The scratch terminal has a status but no panel.

## Claude Code

Jetty detects Claude Code in a terminal four ways:

- **Started from a profile** with `agent = "claude-code"`, such as the built-in `Claude Code here`.
- **Typed by hand:** a Claude Code process in the foreground, however it was installed or started. Jetty looks at
  every process of the foreground program, not only the first: `npx` or `bunx`, a launcher script, a renamed link
  (`cc`), and the npm package's wrapper all count. It knows Claude Code by its name or executable
  (`.../claude/versions/...`, `node_modules/@anthropic-ai/claude-code...`), or by the session file Claude Code writes
  for itself, `sessions/<pid>.json` in its config folder (that process's own `CLAUDE_CONFIG_DIR`, else Jetty's),
  whose process id and start time must match the process. Jetty reads only inside its own Claude Code folder
  (`$CLAUDE_CONFIG_DIR` as the Jetty server saw it, else `~/.claude`), so a process pointed at another folder is known
  by its name or executable only. A program it does not know is looked at again over its first few seconds, and
  whenever it starts another program in its place.
- **By its hooks:** a hook event from the terminal (see below), when no process could be named.
- **By its status reports alone**, for example `claude` running over `ssh`. Such a terminal gets a status and a title,
  but no activity panel, since Jetty cannot read its files. If Jetty then finds the process, it switches to the full
  detection.

Claude Code inside tmux, zellij or screen running in a Jetty terminal is not detected by process: it runs under that
multiplexer's own terminal, not in Jetty's. Its status reports still reach Jetty if the multiplexer passes them
through.

The activity panel reads Claude Code's session transcript, under `~/.claude/projects/` (or under `$CLAUDE_CONFIG_DIR`),
and never writes to it. It works with no setup.

**Hooks make the panel instant.** With Claude Code's hooks, the panel updates as soon as a command starts or ends.

- **Claude Code started from a profile** gets the hooks for that process only, on its command line (`--settings`).
  Jetty writes no file. They are the same hooks the dialog below adds, so with both, each hook still runs once.
- **Claude Code typed by hand** can only get them from your own Claude Code settings. The first time Jetty sees it, a
  dialog asks: "Turn on instant activity updates for Claude Code?" It shows the exact file
  (`~/.claude/settings.json`) and the exact text it would add.
  - **Add** writes the hooks. A backup of the current file is saved next to it first, as
    `settings.json.jetty-backup-<time>`. Your own hooks are kept. A symlinked settings file stays a symlink.
  - **Not now** asks again after the Jetty server restarts.
  - **Never** never asks again.
  - Closing the dialog or pressing Esc counts as Not now. Nothing is written without Add.

The hooks Jetty adds do nothing outside Jetty: each one runs only when the terminal was started by Jetty and the
Jetty server program still exists. So `claude` in another terminal, or after you uninstall Jetty, is unaffected.

### Removing the hooks

Open `~/.claude/settings.json` (or `$CLAUDE_CONFIG_DIR/settings.json`) and delete the hook entries whose command
contains `jetty-server hook`, or put back the backup Jetty saved beside it. The activity panel keeps working from the transcript.

Jetty notices that its hooks are gone and asks again, at most once each time the server starts. Choose **Never** to
stop that. Your answers are kept in `~/.local/state/jetty/agent-consent.json` (or under `$XDG_STATE_HOME/jetty`);
delete that file to be asked again.
