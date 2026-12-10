# Tray notice for a settings error: design

Issue: #346. Status: approved by the owner on 2026-12-10 (the approach below, with its defaults). The click's route and the
first-Overview rule were refined during review (see the plan's ledger); the final review settled an error's identity,
the first-Overview rule, a window's effect on a popup and Pause Notifications.

## Intent

When `config.toml` has an error and no window is open to show it, the user is not told: the server and the tray only
log it (plan 05's decision 3). A broken save made while every window is closed then goes unnoticed until a window
opens. The tray, which keeps running after the last window closes, tells the user with a desktop notification.

## Goals

- A reload of `config.toml` that has errors, while no window shows a workspace, posts one desktop notification.
- The same set of errors is not announced again on every save; a different set is.
- A load with no errors withdraws the notification.
- Clicking it opens a window, which reports the errors (its notice shows the count and the first; the settings
  dialog's banner lists them).

## Non-goals

- No server notice and no protocol change (`ServerMsg::Notice` stays as it is).
- No change to what windows show.
- No notification when `[notifications] enabled = false` (the tray then has no notification client).

## Anti-goals

- A desktop popup and a window notice for the same error at the same time.
- A popup on every save while the user is editing the file.

## Approaches

| Approach | Trade-off | Chosen |
|---|---|---|
| Notify only when no window shows a workspace | Fills exactly the gap; nothing shows twice. A window with no workspace (an empty window) is invisible to the tray, so the tray may notify while that window shows its own notice. | yes |
| Notify on every reload with errors | Simpler rule; but with a window open the user gets a popup and a window notice for the same error, on every save. | no |
| The server broadcasts `ServerMsg::Notice` | Reaches windows too, but windows already load the file themselves; it edits the server (`LiveSettings`, the router) and the wire. | no |

## Design

- **Where.** The tray's watcher callback (`apps/tray`) passes each reload's errors (as user-facing text) to the
  `TrayService` through a new input. The decision is pure, in `jetty-tray`, beside the notification policy: inputs
  are the reload's error texts, whether a window shows a workspace (any `OverviewWorkspace.window` is `Some` in the
  last Overview), and what was last announced; outputs are show, close or nothing.
- **"Seen".** The tray remembers the last set of errors the user has been shown, by a window or by the tray. An error
  is known by its top-level key and message, not its place: an edit above an unfixed error moves it without making it
  new, and errors that trade places are the same set. A reload while a window shows a workspace records its errors as
  seen (the window shows them) and posts nothing; if the set differs from the seen one, it also closes a notification
  on screen (and one on its way). A reload with no window and an unseen, non-empty set posts the notification
  (replacing an earlier one) and records the set, unless notifications are paused (the tray's Pause Notifications):
  then it posts nothing and leaves "seen" as it was, so a reload after the pause decides again.
- **Withdraw.** A reload with no errors closes the notification if one is on screen and clears "seen", with a window
  open or not, paused or not.
- **Text.** Summary: `config.toml has an error` or `config.toml has N errors`. Body: the first error's place and message
  (`line:col: message`, without the file's path), escaped when the service renders markup, capped like the policy's other bodies. Normal urgency.
- **Click.** Asks the server to show the Overview (`ClientMsg::ShowOverview`), as the tray icon does: an open
  Overview is raised, and with no window the server has the tray open one. The click's activation token goes with it.
- **Before the first Overview.** The errors at the tray's start, and any reload before its first Overview, are held;
  the first Overview decides on the latest held set as a reload would, with that Overview's windows: a window showing
  a workspace makes them seen, none announces them. (The server starts the tray when a window opens, but also restarts
  it after a crash or a lost bus, or when the tray or notifications are switched back on, possibly with no window.)

## Left to the builder

- How the notification service's id is tracked for a notification that is not about a terminal (the service's
  bookkeeping is keyed by `TerminalId` today): a subject type covering terminals and the settings notice, or a
  separate slot. Keep the policy pure and the worker's ordering guarantees.
- Tests: the pure decision table (window/no window × seen/unseen × empty/non-empty), the service end to end with the
  test notifier (show, no repeat, replace, withdraw, click launches), and `apps/tray` passing errors through.
