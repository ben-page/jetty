# 0035. An empty Overview window keeps the server

- Status: Proposed (2026-12-10; the owner approved the recommendation behind it, "fix them all")
- Date: 2026-12-10
- Deciders: owner, Claude session

## Context
ADR-0021 decided that "an observers-only server with no terminals exits, so neither an empty window nor the tray
keeps it alive". The server counted only windows with a workspace (`Router::clients`) in its exit check.

So `jetty --overview` could not show an Overview on a server it had just started: the server would exit at once. The
client worked around it (`attach_after_start`): when it had to start the server, it attached by default instead,
which on a fresh server creates a workspace with a shell the user did not ask for, with the Overview over it.

The main use of `jetty --overview` on a fresh server is after a reboot, to reopen something from Recently closed,
which is on disk (or, since ADR-0034, to pick a restored workspace). The workaround left a stray workspace behind
every time. `--confirm-quit-all` with no server (a race: the tray normally implies a server) started a server and a
workspace only to ask whether to end them.

## Decision
- **An empty window keeps a server with no terminals alive.** The exit check counts every window and every empty
  window (an observer with `Role::EmptyWindow`): `Router::keeping_alive`. Closing the last one, with no terminals
  left, exits the server as before.
- **The tray helper never keeps it.** It has no window to show, and a server kept only for the tray would never exit.
- **Once everything is ending** (Quit and End Everything, a shutdown, a panic), an empty window keeps nothing: Quit All
  from an empty window (the tray's Close All… with no window open) still ends the server.
- **The client attaches as asked when it starts the server.** `attach_after_start` is gone: `jetty --overview` on a
  fresh server shows only the Overview (Recently closed, New Window, restored workspaces) and no new workspace.
- **`jetty --overview --confirm-quit-all` with no server exits 0** without starting one: there is nothing to quit.
- This supersedes ADR-0021's sentence quoted above, and only that sentence. The rest of ADR-0021 stands.
  ADR-0031 is unchanged: `jetty --overview` is still exempt from the launch handoff.

## Alternatives considered
- **Keep the workaround, but create no shell.** An empty workspace would still have to be shown, named and later
  ended, and the window would still not be the Overview-only window the user asked for.
- **Let the tray keep the server too.** The helper runs for as long as the server does, so a server with no terminals
  and no windows would never exit.
- **Keep the server for a fixed time after the last terminal.** It guesses at how long a user takes, and still shows
  nothing when `jetty --overview` starts the server.

## Consequences
- A user who opens `jetty --overview` after a reboot sees Recently closed and the restored workspaces, with no stray
  shell. Closing that window with nothing running exits the server.
- An empty window left open keeps a server with no terminals running. It costs a little memory and nothing else.
- Any new kind of observer must decide whether it keeps the server, in `Router::keeping_alive`.
