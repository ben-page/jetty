# 0026. The server restarts the tray helper by its process, not its connection

- Status: Accepted (2026-12-08, at the owner's request); amended 2026-12-09 (v1 completion D10): a goodbye is forgotten when `config.toml` turns the helper back on (`[tray] enabled` or `[notifications] enabled`); amended 2026-12-10: the helper exits unsuccessfully when its session bus connection ends or its reader refuses a server message; amended 2026-12-10 (review 08, #250): a helper whose connection the server dropped (its queue overflowed) is started again when its process ends, even successfully, unless it said goodbye; amended 2026-12-10 (#304): every launch is given the D-Bus session bus address of the latest window that sent one, and a goodbye is forgotten when a window names a bus while the file wants a helper
- Date: 2026-12-08
- Deciders: owner, Claude session

## Context
ADR-0021 had the server start `jetty-tray` once, when the first window with a workspace attaches, and start it
again only when a connected helper disconnected without saying goodbye. Two ends were never noticed: a helper that
failed before it connected (a crash at start, a failed attach), and a launch that failed (no `jetty-tray` beside the
server, as after installing only the client and the server). Either left the server with no tray and no
notifications until it restarted, and the helper's stderr went nowhere, so the log said nothing about why.

## Decision
This supersedes ADR-0021's "starts it once … starts it again when it disconnects without saying goodbye".

- The launcher reports when the helper **process** ends (the reaper thread it already had), with how it ended.
- An unsuccessful end (a non-zero exit, a panic, a signal) starts the helper again at once. A successful exit (a
  goodbye, or no server to attach to) does not.
- Every window with a workspace that attaches starts the helper when none is running, so a failed launch or an exited
  helper is tried again.
- The helper ends unsuccessfully, without a goodbye, when its session bus connection ends (for any reason) or when
  its reader refuses a server message (it fails validation or does not decode), so the restart rule above brings it
  back. A server that hangs up, `WindowClosed` and a goodbye end it successfully. A server that always sends the bad
  message uses up the budget, then the tray stays off.
- A goodbye still means never again for this server's life. All launches share ADR-0021's budget of 3 per 10 minutes.
- The helper's stderr is the server's (the server log when daemonized).

## Alternatives considered
- **Keep restarting on disconnect, and add a timer that relaunches a helper that never connects:** two signals for one
  fact, and a timeout to tune; the process end is exact.
- **Retry a failed launch on a timer:** a missing binary stays missing; a new window is the natural moment to try
  again, and it needs no timer in the router.

## Consequences
- A helper that keeps its connection but stops working (hung, not dead) is not restarted; nothing watches for that.
- A helper that exits successfully without a goodbye is started again only by the next window, unless the server
  dropped its connection (amended 2026-12-10): then it is started again when it ends.
- Amended 2026-12-10 (#304): a window's `Attach` carries its `DBUS_SESSION_BUS_ADDRESS` (`ClientEnv::session_bus`,
  protocol 18). `HelperLauncher::launch` takes the latest one, `Option<&str>`, at every launch, and the launcher sets
  it on the helper's environment (`None`: the helper keeps the server's own). A window with none leaves the
  remembered address alone. A running helper is never restarted for a new address: it may serve another, still-live
  login. While the file wants a helper, any non-tray
  attach with a session bus address forgets a goodbye and starts the helper (subject to the budget; when the process
  that said goodbye still runs, when it ends). The address itself does not matter: on systemd it is the same path in
  every login, so comparing addresses would never fire. A goodbye with the file wanting a helper means the helper
  found nothing to serve, most often no bus, and a window naming a bus is evidence one may exist now. A window that
  names a bus while a launch runs, when that launch then says goodbye, revives it too. A window with no address
  revives nothing. Cost: with no tray host and notifications off, each window attach can start a helper that says
  goodbye again, at most the budget's 3 per 10 minutes.
- `HelperLauncher::launch` takes a `HelperExit` to report on; a launcher that never reports leaves the helper counted
  as running.
