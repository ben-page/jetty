# Workspaces and git context

Jetty knows which git repository, worktree and branch each terminal is in. Tabs show the branch and a colour per
repository. Workspaces group tabs: you can create, rename, switch and end them, and move tabs and panes between them.
With auto workspace per repo on, new tabs go to their repository's workspace.

## Settings

In `~/.config/jetty/config.toml`:

```toml
new_terminal = "tab"        # "tab" (default) or "window"

[workspaces]
window_mode = "window"      # "window" (default), "switcher" or "single"
auto_per_repo = false       # true or false (default)
```

- **`new_terminal`.** With `"window"`, New Tab (its shortcut, the tab bar's **+ New** button, the menu) and every New
  Tab with a profile (the menu, the tab bar's **▾** list) open a new window running that profile in the focused
  terminal's folder. Splits, New Window and reopening a session are unchanged.
- **`window_mode`.** How a window shows workspaces; see [Window modes](#window-modes).
- **`auto_per_repo`.** Auto workspace per repo; see [Auto workspace per repo](#auto-workspace-per-repo).

The settings live in the file only; there is no menu toggle. Jetty reloads the file as you save it, and a change
applies to every open window. An unknown value or key is an error, like every other setting.

## The tab bar

- **The New button** sits after the last tab. **+ New** opens a tab with the default profile. **▾** lists the
  profiles, then New Window, Split Right and Split Down. The splits act on the focused terminal; with no focused
  terminal they are disabled. With the Scroll tab style the tabs scroll and the button stays put at their right;
  with Wrap (the default) it is a **+** and a **▾** after the last tab, on the bottom row.

## Splits

A split (Split Right, Split Down, their shortcuts) opens a shell in the same place: in the focused terminal's folder.

- When the focused terminal was started from a profile that runs a shell (no `command`, no `agent`), the split
  starts that profile again, with its environment.
- Otherwise (a profile with a command, such as `ssh` or `htop`, an agent profile such as Claude Code here, or no
  profile) the split starts the default profile. A split never starts a second agent: if the default profile hosts
  an agent, the split starts your shell.
- A profile's `split` setting overrides this: `"duplicate"` starts the profile again (an `ssh` profile then connects
  again), `"default"` starts the default profile. See [settings](settings.md#profiles).
- **Split with Profile** (in the Pane menu, a pane's right-click menu and the command palette) splits the focused
  terminal to the right with the profile you pick, started as its own `cwd` says.
- **Closing a tab.** Hover a tab and a **×** takes the place of its status marker; click it to close the tab.
  Middle-clicking a tab also closes it. Either way, Jetty asks first if a program is running in the tab (see
  [what counts as running](#known-limits)).

## Windows and the scratch terminal

- **The title.** A window's title is the name of the workspace it shows, then `| Jetty` (`brave-otter | Jetty`). It
  follows a rename or a switch to another workspace.
- **Drag a tab out** of the window and let go outside any Jetty window: the tab opens in a new window of its own.
- **Drop a tab on another Jetty window** and it moves there, where you drop it in the tab bar, or at the end.
- **A window's only tab** stays where it is when you let go outside every Jetty window. Dropped on another window, it
  moves there and its old window closes, ending that window's scratch terminal. If the scratch terminal is running a
  program, Jetty keeps the tab and says so; close the scratch terminal or promote it to a tab first.
- **The scratch terminal** (**F12**, `toggle_scratch`) drops down over the current tab, below the tab bar, at 40% of
  the height. Drag its bottom edge to resize it (15% to 90%); Jetty remembers the height for next time. Hiding it
  (F12 again, or **Hide** in its right-click menu) keeps it running. **Promote to Tab** in its right-click menu, or
  **Workspace → Promote Scratch to Tab**, turns it into a normal tab. It belongs to the workspace: it goes with the
  workspace to another window, and ends when the workspace ends.

## Closing and opening windows

- **Closing a window detaches its workspace.** Its terminals keep running in the Jetty server, and the workspace stays
  in the switcher and the [Overview](notifications-and-tray.md#the-overview), ready to open again.
- **Running `jetty`** opens the workspace you detached most recently, or a new workspace when none is detached. (In
  [single window mode](#window-modes) it raises the window you used last instead.) When other workspaces are still
  detached, a notice at the bottom says so, for example "Reattached brave-otter (2 more detached)"; find them in the
  switcher or the Overview.
- **A terminal ends only** when its program exits, when you close it, when you end its workspace, with **File →
  Quit and End Everything**, or when the Jetty server stops (see [After a crash, a reboot or an
  upgrade](#after-a-crash-a-reboot-or-an-upgrade)). Closing it, ending its workspace and Quit and End Everything put
  its session in Recently Closed.

## After a crash, a reboot or an upgrade

Jetty saves the layout of every workspace as it changes: its tabs, their splits and sizes, and for each terminal its
folder, title and profile, and the command or agent it was running. It never saves what a terminal showed or its
scrollback.

- **When the server stops without Quit and End Everything** (it crashed, you logged out or rebooted, or a newer Jetty
  restarted it with **Restart Now…**), the next server brings every workspace back **detached**, with a fresh shell in
  each terminal's folder. They wait in the switcher and the [Overview](notifications-and-tray.md#the-overview) like any
  detached workspace, and running `jetty` opens the one you used last.
- **Nothing runs again on its own.** A terminal that was running a command, or an agent, comes back as a shell holding
  that command: for Claude Code with a known session, the command that resumes it (`claude --resume=…`); otherwise the
  command its shell was running, or the command it was started with. When a window shows the terminal and no program
  is running in it, Jetty asks "Run this again in *tab*?" with the whole command: **Run** types it at the prompt,
  **Don't Run** forgets it, and **Cancel** leaves it held without asking again in that window. The question takes no
  answer for its first half second, so typing meant for the terminal never answers it. If you started a program in
  the terminal meanwhile, Run keeps the command, Jetty says so, and asks again once the program ends. A held command is
  kept until you answer, even across another restart.
- **Quit and End Everything clears the saved layouts:** the next `jetty` opens one new tab. Closing a window or
  detaching keeps them.
- **A stopped server records nothing in Recently Closed;** its terminals come back in their workspaces instead.
  Saving happens at most once a second, so a crash can lose the last second of changes.
- The layouts live in `~/.local/state/jetty/layouts.json` (`$XDG_STATE_HOME/jetty`), readable only by you. A file
  Jetty cannot read is moved aside as `layouts.json.corrupt-…` and nothing is restored; one written by a newer Jetty
  is left as it is and nothing is restored.

## Branch label and tint

Each tab shows the context of its focused terminal:

- **The branch,** after the title: the branch name, cut to 24 characters with `…`. A detached `HEAD` shows `@` and
  the first 7 digits of the commit id. A terminal outside a repository shows nothing.
- **The tint:** a small dot before the tab's title. The colour comes from your colour scheme's palette (red, green,
  yellow, blue, magenta and cyan, normal and bright) and is chosen by the repository, so it is the same in every window
  and after a restart. Two repositories can share a colour. A tab outside a repository has no dot.

## How repositories and worktrees are recognised

Jetty asks `git` where a folder's repository keeps its data. One repository is one git common directory, so every
worktree of a repository is the same repository: the worktrees share a tint and a workspace, and each shows its own
branch.

- A repository's name is the name of the folder that holds its `.git`, or for a bare repository its folder's name
  without `.git` (`proj.git` is `proj`).
- A submodule is a repository of its own, named after the submodule.
- Inside a bare repository or inside `.git`, the terminal is in the repository but in no worktree.
- A repository that `git` refuses to read, such as one owned by another user (`safe.directory`), shows nothing.

The context updates when a terminal's folder changes, at each prompt (at most once a second per terminal), and within
about 2 seconds of a branch switch made elsewhere, for example in another terminal or an editor.

## Workspaces

The **Workspace** menu holds:

- **New Workspace…**, **Rename Workspace…** and **End Workspace…** (see [Ending a workspace](#ending-a-workspace)).
  New Workspace first asks for a name (from the menu, the workspace dropdown, the command palette or its shortcut);
  Cancel creates nothing. Left empty, or for a workspace made another way (New Window, a moved tab), it gets a two-word
  name such as `brave-otter`; a workspace made for a repository takes the repository's name, and a workspace you named
  or renamed keeps its name.
- **Switch to Workspace:** every workspace, the current one checked. One shown in another window is marked
  "(in another window)".
- **Open Overview**.
- **Move Tab to Workspace:** the other workspaces, then New Workspace.
- **Scratch Terminal** and **Promote Scratch to Tab**, as before.

In menu mode, Switch to Workspace is `w`, and its workspaces are numbered.

**Move Pane to Workspace** is in the **Pane** menu and a pane's context menu: the other workspaces, then New
Workspace. A pane can move only when it is not its workspace's only terminal; otherwise the Pane menu's submenu says
why and the context menu's entry is greyed out.

A tab's context menu has **Move to Workspace**. The command palette has "Switch to Workspace: *name*", "Move Tab to
Workspace: *name*", "Move Pane to Workspace: *name*" (for the focused pane, when it can move), New Workspace, Rename
Workspace and End Workspace. The
actions `new_workspace`, `rename_workspace` and `end_workspace` have no shortcut by default; bind them under `[keys]`.

In the [Overview](notifications-and-tray.md#the-overview), a terminal's row menu has **Move to New Window**, **Move
to** each other workspace, **Move to New Workspace** and, when the terminal is in a repository whose workspace is not
its own, **Move to *repo* workspace**. They follow the same rule as Move Pane to Workspace: not for a workspace's only
terminal. Move to New Window moves only that terminal, never the panes beside it (a terminal alone in its tab takes
the tab), into a new workspace and opens a window on it; Shift+Enter on the row does the same. In `"window"` mode a
new workspace opens a window anyway, so the row menu leaves out Move to New Workspace there; in `"single"` mode it
leaves out Move to New Window. To move a whole tab, use **Tab → Move Tab to New Window** or drag the tab out.

A window's only tab can't be moved out; Jetty says "This window has only one tab." A moved pane becomes a new last tab
of its destination. Nothing is closed or restarted by a move.

Where a moved tab or pane ends up:

| Destination | `window_mode = "window"` | `window_mode = "switcher"` |
|---|---|---|
| shown in this window | stays here | stays here |
| shown in another window | goes there; this window says "Moved to *name*, open in another window." | same |
| not shown, or new | a window opens for it | it waits in the switcher; for "Move to *repo* workspace" and auto placement, this window switches to it |

## Ending a workspace

Ending a workspace ends all its terminals: every tab's, then its scratch terminal's. Each session goes to Recently
Closed with its last folder and the command it was running, as when you close a tab. The workspace is gone from the
switcher, the menus and the Overview.

- **Where.** **Workspace → End Workspace…** and the palette's End Workspace end this window's workspace. In switcher
  mode the workspace dropdown has **End Workspace…** after New Workspace, for this window's workspace too. In the
  Overview, every workspace row's menu has **End Workspace**, whether the workspace is in this window, in another
  window or detached.
- **Jetty always asks first.** The question names the workspace and lists what ends: its tabs (from the Overview, its
  terminals) with "(running)" after each one running a program, then the Scratch Terminal if it has one. **End
  Workspace** ends it; Cancel ends nothing.
- **The window that shows it.** In window mode it closes, as when its last tab closes. In switcher mode it switches
  to the workspace detached most recently and stays open; with no detached workspace left, it closes. A detached
  workspace closes no window. Your other windows are not touched.

## Window modes

- **`"window"` (default): one workspace per window.** Switch to Workspace opens a workspace that no window shows in a
  new window. One already shown elsewhere stays there, and Jetty says "That workspace is open in another window." New
  Workspace opens a new window.
- **`"switcher"`: a workspace dropdown left of the tabs.** Picking a workspace shows it in this window; the one it
  showed stays in the list. Picking one that another window shows swaps them: that window now shows the workspace this
  one was showing. New Workspace replaces this window's workspace with a new one, in the focused terminal's folder.
- **`"single"`: as `"switcher"`, and nothing opens a second window.** New Window, the Overview's Move to New Window and Move Tab to
  New Window are not in the menus or the command palette. New Window's shortcut starts a new workspace in this window
  without asking for a name; Move
  Tab to New Window's does nothing. Opening a detached workspace shows it here, and a tab dragged out of the window
  moves to a new workspace of its own. Where a moved tab or pane ends up follows the switcher column of the table above:
  moved from a menu (Move Tab to Workspace, Move Pane to Workspace), it leaves the window where it is.
  `new_terminal = "window"` opens tabs. The tray's opens go to the window used most recently. Running `jetty` again
  (from the launcher, the taskbar or a shell) raises the window used most recently instead of opening another (a window
  showing only the Overview gets a workspace first); `jetty --new-workspace` also switches it to a new workspace, and
  `jetty --attach-workspace ID` to that workspace (if another window already shows it, that window is raised instead).
  Windows already open when you turn the mode on stay open. `jetty --overview` still opens the Overview on its own.

## Auto workspace per repo

With `auto_per_repo = true`:

- **New tabs go to their repository's workspace.** A new tab, and a session reopened from Recently Closed, opens in
  the workspace of its folder's repository; Jetty creates that workspace, named after the repository, if there is
  none. A folder outside any repository opens in the current workspace. Where the tab is then seen follows the table
  above. Splits and the scratch terminal always stay where they are.
- **Placement waits up to 250 ms for the repository.** When New Tab starts in the focused terminal's folder and that
  terminal's repository is known, the tab is placed at once. Otherwise Jetty waits for `git` to answer, at most
  250 ms, then opens the tab in the current workspace. A tab never appears in one workspace and then jumps.
- **A window's workspace adopts its repository.** A workspace with a single terminal and no repository of its own
  takes that terminal's repository when the terminal's repository becomes known or changes, if no other workspace
  belongs to that repository. It is renamed after the repository (`jetty`, or `jetty-2` when the name is taken),
  unless you renamed it. When that terminal moves into another repository, the workspace follows it under the
  same rules; leaving every repository keeps the last one.

### The move offer

When a terminal `cd`s into a different repository, a toast appears at the bottom right for 8 seconds: "This terminal
is now in *repo*", with a **Move to *repo* workspace** button and a close button. The button moves the terminal (its
tab, if it is alone in the tab) to that repository's workspace, creating it if needed.

The toast appears only with `auto_per_repo = true`, and not:

- for a terminal alone in its workspace (one tab holding only it): its workspace adopts the repository instead, if it
  can;
- when the terminal's workspace already belongs to that repository;
- for a branch switch, a move between worktrees of one repository, or leaving a repository;
- for the scratch terminal;
- again for the same terminal until its repository changes again.

A newer offer replaces an older one.

## `git` must be installed

Jetty runs the `git` program found on the Jetty server's `PATH`, and your git configuration applies. Without it,
terminals have no context: no branch labels, no tints, no placement by repository and no offers. Jetty shows no
notice; the server logs one line and checks again every minute.

Jetty only ever runs `git rev-parse`, at low priority, with a 2-second time limit and without prompts. It never runs
hooks, takes locks or touches the network. Most refreshes read the branch from `HEAD` directly and start no process. A
`git` that hangs, crashes or prints nonsense gives that folder no context for a while and never delays a terminal.

## Known limits

- **What counts as running.** Closing a tab or a pane, and the Overview's End, ask first only for a running
  terminal, and End Workspace marks only a running terminal "(running)". A terminal counts as running when a program
  other than its shell is in its foreground. That misses:
  - a program that replaced the shell with `exec` (for example `exec claude`), since the terminal still looks like
    its shell;
  - a program started less than half a second ago: Jetty checks every 500 ms;
  - an agent running in the background of its shell (`claude &`).
- **Window size and position are not remembered.** Every window opens at 1280×800, where the desktop places it. After
  a restart, restored workspaces open in windows only as you open them.
- **The scratch terminal blocks adoption.** Once a window has opened its scratch terminal, its workspace counts two
  terminals and no longer adopts a repository; and a terminal alone in such a workspace gets no offer either.
- **A new repository inside a known one.** After `git init` or a submodule checkout in a subfolder of a folder Jetty
  already looked up, that subfolder may show the outer repository until Jetty's lookup cache clears.
- **Folders outside any repository** start `git` on every lookup.
