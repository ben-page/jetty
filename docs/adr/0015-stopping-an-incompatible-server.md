# 0015. Stopping an incompatible server by pid from the socket's peer credentials

- Status: Accepted; amended by 0029: the server welcomes a newer client at its own version, and the older-server banner offers "Restart Now…" (this ADR's confirmation and stop) or "Later"; amended by 0034: `SIGTERM` still ends every terminal, but keeps the saved workspace layouts for the next server to restore and records no Recently closed sessions
- Date: 2026-12-06
- Deciders: owner, Claude session

## Context
Spec §5.3 (parent spec, `docs/superpowers/specs/2026-12-04-agent-terminal-design.md`): when a newer client finds an older server, it says so and offers to restart the server, and ending running terminals needs confirmation. Plan A shipped the Incompatible banner without a restart action (deviation R43, `docs/superpowers/plans/2026-12-05-v1-plan-a-usable-slice.md`): no shutdown path worked across protocol versions. Issue #29 asks for the action.

- **The old server cannot be asked.** A server refuses a client of another `PROTO_VERSION` after `Hello` (it sends `Incompatible` and hangs up), so no protocol message can reach it. The servers already installed (`PROTO_VERSION` 2) know no shutdown message at all.
- **The socket already names its server.** `SO_PEERCRED` gives the client the pid of the process that created the listening socket, and the client already reads the peer's credentials to check its user (standards §1.5).
- **A bare pid is not safe to signal.** The server may have exited and the pid may name another process by now.

## Decision
The owner approved D5 (plan `docs/superpowers/plans/2026-12-06-v1-fixes-and-hardening.md`) on 2026-12-06:

- **Pin the process at connect.** `SocketTransport::new` takes the peer's pid (`jetty_platform::peer_pid`, from `SO_PEERCRED`) and opens a pidfd on it right after the connect. The pidfd lives as long as the transport, past the socket's end.
- **Check the name.** Before any signal, `/proc/<pid>/comm` must read `jetty-server`; otherwise the stop fails with `StopError::NotOurServer` and nothing is signalled.
- **Signal through the pidfd only** (`pidfd_send_signal`, never `kill(pid)`): `SIGTERM`, wait up to `STOP_GRACE` (5 s) for the pidfd to report the exit, then `SIGKILL` and wait 1 s more; still running is `StopError::StillRunning`.
- **Then start the new server** as on any connect (`connect_or_start_server`): the old lock is gone with the process, and `listen_at` replaces a stale socket file.
- **New servers treat `SIGTERM` as Quit and End Everything.** `apps/server` installs a `ctrlc` handler (feature `termination`: `SIGINT`, `SIGTERM`, `SIGHUP`) before it takes the lock and binds, and the router `select!`s on that channel beside its inbox. On a signal it notes every terminal's folder, ends every terminal (sessions go to Recently closed), sends every window `WindowClosed` and exits.
- **The UI.** For an older server (`server_proto < PROTO_VERSION`) the banner offers "Restart server", behind a confirmation that terminals end. For a newer server it says to close this window and start Jetty again, with no button.

## Alternatives considered
- **A frozen "shutdown" handshake message** (a message whose encoding never changes, accepted before the version check). It cannot stop the servers already installed, which know no such message, and it freezes part of the wire format for good.
- **A pid file** written by the server in the runtime directory. The servers already installed write none, and a pid file can go stale after a crash, so it needs the same name and pidfd checks anyway. The socket's peer credentials name the live server at no extra cost.
- **Asking the user to kill the server** (R43's banner text). Leaves the user to find and kill a background process by hand, which is what §5.3 rules out.

## Consequences
- **The server's process name must stay `jetty-server`** (`/proc/<pid>/comm`, at most 15 bytes). A rename, or a server that renames itself, makes every newer client refuse to stop it (`NotOurServer`).
- **`SIGTERM` must stay a graceful quit** (Quit and End Everything) in every future server. `SIGINT` and `SIGHUP` now do the same, so Ctrl+C on `jetty-server --foreground` records sessions too.
- **Servers already installed (`PROTO_VERSION` 2) die on `SIGTERM`'s default action.** Their sessions are not recorded in Recently closed; the confirmation says every terminal ends.
- **A small window remains between the connect and the pidfd open.** If the server exits in that window and its pid is reused by another process named `jetty-server`, that process could be stopped. Linux 6.5's `SO_PEERPIDFD` would close the window; it is not used, to keep older kernels working.
- **Linux only.** pidfds need Linux 5.3 (`pidfd_open`). Other transports, and a connection whose server could not be pinned, report `StopError::Unsupported`. Windows and macOS need their own way to stop a server.
