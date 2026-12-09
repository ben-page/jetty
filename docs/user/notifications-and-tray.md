# The Overview, notifications and the tray

The Overview lists every workspace and terminal in one place, with each terminal's status. Jetty also shows desktop
notifications when a terminal needs you, and a tray icon with a count. A small helper process, `jetty-tray`, runs the
tray icon and the notifications, so both keep working when no Jetty window is open.

## The Overview

Open it with the **Overview** button at the right end of the menu bar, from **Window → Open Overview**, with
**Ctrl+Shift+O** (rebindable as `open_overview`, see [Keyboard](keyboard.md)), from the command palette, or from the
tray menu. It is a layer inside the window you opened it from; the Overview button, Ctrl+Shift+O or Escape closes it.
It needs no tray, so everything below is reachable without one.

- **The badge** on the Overview button counts the terminals that need you (status Needs you) in every workspace,
  including detached ones. Muted terminals are left out. The badge is hidden at 0 and shows 99+ above 99.
- The button is drawn pressed while the Overview is open. A window that shows only the Overview has no button, and a
  window too narrow to fit it beside the menus hides it.

- Workspaces are sections, with their terminals grouped by worktree when they are in a git repository. A workspace
  shows its window, or is marked detached. **Recently closed** lists sessions you can restore.
- The filter chips (All, Needs you, Failed, Done, Working, Gone quiet, New output) narrow the list.
- The **preview** shows the selected terminal live. Move the keyboard into it (Ctrl+Tab) and what you type goes to
  that terminal. The preview never resizes the terminal. Ctrl+Shift+O and Paste keep their meaning inside it.
- **Dwell to mark seen:** a terminal in the preview is marked seen (clearing Done, Failed or New output) after the
  window has shown it for about a second, or as soon as you type into it. Moving the selection past a row does not mark
  it, and a row that stops matching the filter stays selected until you move off it.
- Enter opens the row (Shift+Enter in a new window); a terminal shown in another window raises that window. Ctrl+Enter
  or the Menu key opens the row menu: Open, Open in New Window, Move to a workspace, Rename, Mark Seen, Mute, Watch,
  End.

A window opened from the tray while no Jetty window is open shows only the Overview. Pick a
detached workspace, or New Window, and it attaches in place. Closing the Overview closes that window.

## Settings

In `~/.config/jetty/config.toml`; the defaults are shown.

```toml
[notifications]
enabled = true          # master switch
when = "unfocused"      # "unfocused": only while no Jetty window has focus, or "always"
needs_you = true
failed = true
done = true
gone_quiet = false
working = false
new_output = false
program = true          # notifications programs raise themselves (OSC 9, 99, 777;notify)

[tray]
enabled = true          # the tray icon; read when the helper starts
```

An unknown key or value is an error, like every other setting. `[notifications]` follows the file as you save it.
Changing `[tray] enabled` applies the next time Jetty starts.

## Notifications

- Each event is its own notification, so several stack. A terminal's notifications go away when you look at it (the
  moment its window has focus and shows it, or the Overview previews it) and when it ends. Clicking one raises that
  window and tab.
- With `when = "unfocused"`, nothing shows while you are looking at the terminal.
- Nothing is shown for terminals already waiting when Jetty or the helper starts.
- **Mute** (a terminal's Overview row menu) silences it and leaves it out of the tray count; its status still shows.
  **Watch** notifies on every change into a state other than idle, whatever the per-state switches say.
- **Program notifications** are the ones a program raises itself. Try
  `printf '\033]777;notify;Build;done\007'`. A program notification and the Needs you it causes give one notification.
  At most 10 per terminal per 10 seconds are forwarded.
- Text from terminals is shown as plain text, cut to a safe length.

## The tray

The icon carries the count of terminals that need you. Its menu lists each workspace with its terminals (choose one to
jump to it, or reattach a detached workspace) and:

- **Open Overview**, **New Window**.
- **Clear All Notifications**.
- **Pause Notifications**: for 1 hour or until tomorrow (local midnight). **Resume Notifications** replaces it while
  paused.
- **Hide Icon**: until the next launch, or permanently (sets `[tray] enabled = false`).
- **Close All…**: asks first, listing what will end, then ends every terminal and quits.

At most 20 workspaces and 30 terminals are listed; "More in the Overview…" opens the rest.

## What to install

Notifications need a notification service and the tray needs a StatusNotifierItem host. About three seconds after
Jetty starts it checks, and tells you once if something is missing (and the Overview shows a standing line).

The tray and notifications come from `jetty-tray`, which `scripts/install.sh` installs ([installing](install.md)).

- **KDE Plasma**: both are built in.
- **GNOME**: install the AppIndicator and KStatusNotifierItem Support extension for the tray icon. Without it,
  everything stays reachable from **Window → Open Overview**.
- **Tiling window managers**: a bar with a tray (waybar, for example) and a notification daemon (mako or dunst).

## Turning the helper off

Set `JETTY_TRAY=0` in the environment that starts Jetty and the server never starts the helper: no tray icon and no
desktop notifications. Without a session bus, or with both `[notifications] enabled = false` and `[tray] enabled =
false`, the helper says goodbye and is not restarted.
