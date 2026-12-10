# 0031. Single window mode and the launch handoff

- Status: Accepted (2026-12-09, the owner approved single window mode in the UI feedback round)
- Date: 2026-12-09
- Deciders: owner, Claude session

## Context
The owner wants one window that switches between workspaces and never opens a second window. Spec §7.7 has two
window modes: one workspace per window (`window`) and the workspace switcher (`switcher`). In switcher mode many paths
still open a window: New Window, opening a detached workspace, Move Tab to New Window, a tab dropped outside the
window, `new_terminal = "window"`, the tray's opens, the server's `OpenWindow` deliveries, and running `jetty` again.

Each window is its own client process (ADR-0014), so running `jetty` always starts a new process. To show nothing, the
new process must learn, before it opens a window, that a window already exists, and hand its request over. This
refines ADR-0014's launch: one process per window still holds, but a launch may end without a window. The wire is
append-only and versioned (ADR-0012, ADR-0029).

## Decision
- **A third `window_mode` value, `single`** (`[workspaces] window_mode`; the default stays `window`). It is the switcher
  plus one rule: nothing opens a second window. On the wire, `WindowModeView::Single` is sent in `ClientPrefs`;
  `WindowMode::switches()` is true for it as for `Switcher`.
- **Every open goes to the window instead.** New Window starts a new workspace in this window; opening a detached
  workspace shows it here; Move Tab to New Window, and a tab dropped outside every window, move the tab to a new
  detached workspace and the window stays where it is; `new_terminal = "window"` opens tabs. New Window, Open in New
  Window and Move Tab to New Window are left out of the menus, the row menus and the palette.
- **The server's `open_window` is the one place it sends `OpenWindow`**, so the rule holds for every path. A window in
  single window mode is told nothing (the workspace stays detached). From the tray, while any window is in single
  window mode, the window used most recently shows the workspace in place and is raised; with no window open, the
  tray still opens one.
- **"The window used most recently" is `Router::last_focused_window()`**: the window, with or without a workspace, that
  last reported `WindowFocused { focused: true }`. No new message and no per-frame traffic.
- **The launch handoff.** A client in single window mode reads the mode from its own `config.toml` before it shows
  anything, and attaches with `AttachTo::Handoff { request, activation_token }` (protocol 17). `HandoffRequest` is
  `Raise` (a plain `jetty`), `NewWorkspace` (`jetty --new-workspace`) or `Workspace(id)` (`jetty --attach-workspace`).
  - With a window open, the server carries out the request in `last_focused_window()`, raises it with the launch's
    activation token, and answers `ServerMsg::HandedOff`; the connection closes and the process exits with no window.
    A `Raise` to a window showing only the Overview first gives it a workspace, as `AttachTo::Default` would; a
    `Workspace` shown in another window raises that window instead.
  - With no window open, the same connection attaches as the request maps (`Default`, `NewWorkspace`, `Workspace`),
    and the process goes on to show its window.
  - The client waits at most `HANDOFF_WAIT` (2 s) for the answer before it shows its window; a late `HandedOff` then
    closes it.
- **`jetty --overview` and the tray's attach are exempt:** they open as in the other modes.
- **Windows already open stay open** when the mode is turned on live; nothing closes them. New opens go to the window
  used most recently.

## Alternatives considered
- **A separate `single_window = true` flag beside `window_mode`.** Rejected: the modes are mutually exclusive, and a
  flag allows the meaningless `window_mode = "window"` with `single_window = true`.
- **Tracking the window used most recently with per-frame or periodic messages.** Rejected: `WindowFocused` already
  says it.

## Consequences
- Launching `jetty` in single window mode costs one extra round trip before any window appears (bounded by
  `HANDOFF_WAIT`), and a process start that shows nothing.
- Any new path that would open a window must go through `Router::open_window` (server) or check single window mode
  (client), or the mode leaks a second window.
- A protocol-16 server cannot hand off: v1.0 speaks one version, so there is no fallback for it (ADR-0029).
- `ServerMsg::HandedOff` is a link state (`ConnState::HandedOff`) the banner ignores.
