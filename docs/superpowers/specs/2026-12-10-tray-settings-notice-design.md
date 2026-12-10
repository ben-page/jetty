# Tray notice for a settings error: design

Issue: #346. Status: approved by the owner on 2026-12-10 (the approach below, with its defaults). The click's route and the
first-Overview rule were refined during review (see the plan's ledger).

## Intent

When `config.toml` has an error and no window is open to show it, the user is not told: the server and the tray only
log it (plan 05's decision 3). A broken save made while every window is closed then goes unnoticed until a window
opens. The tray, which keeps running after the last window closes, tells the user with a desktop notification.

## Goals

- A reload of `config.toml` that has errors, while no window shows a workspace, posts one desktop notification.
- The same set of errors is not announced again on every save; a different set is.
- A load with no errors withdraws the notification.
- Clicking it opens a window, which lists every error (its start notice and the settings banner).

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
- **"Seen".** The tray remembers the last set of errors the user has been shown, by a window or by the tray. A reload
  while a window shows a workspace records its errors as seen (the window shows them) and posts nothing. The errors
  at the tray's start are seen (a window opening is what starts the tray). A reload with no window and an unseen,
  non-empty set posts the notification (replacing an earlier one) and records the set.
- **Withdraw.** A reload with no errors closes the notification if one is on screen and clears "seen".
- **Text.** Summary: `config.toml has an error` or `config.toml has N errors`. Body: the first error's text (with its
  place), escaped when the service renders markup, capped like the policy's other bodies. Normal urgency.
- **Click.** Asks the server to show the Overview (`ClientMsg::ShowOverview`), as the tray icon does: an open
  Overview is raised, and with no window the server has the tray open one. The click's activation token goes with it.
- **Before the first Overview.** A reload that arrives before the tray's first Overview counts as a window being
  open (a window opening is what starts the tray).

## Left to the builder

- How the notification service's id is tracked for a notification that is not about a terminal (the service's
  bookkeeping is keyed by `TerminalId` today): a subject type covering terminals and the settings notice, or a
  separate slot. Keep the policy pure and the worker's ordering guarantees.
- Tests: the pure decision table (window/no window × seen/unseen × empty/non-empty), the service end to end with the
  test notifier (show, no repeat, replace, withdraw, click launches), and `apps/tray` passing errors through.
