# 0011. Server threading: no async runtime, one I/O thread per terminal

- Status: Accepted
- Date: 2026-12-05
- Deciders: owner, Claude session
- Number: provisional. Plans take the next free ADR number at merge time; `plan/latency-probe` may claim numbers first, so this file may be renumbered when `plan/server-core` merges.

## Context
Standards §8 left "async runtime in the server" open until the server-core plan. The v0 spike's server turned every small PTY read into an allocation plus a channel send to a central core loop. A flat `perf` profile of headless scrolling put about 47% of the time in cross-thread hand-offs (crossbeam send/recv/wake plus libc), against about 28% in actual emulation (spec §4.1, ADR-0009). The problem is too many hand-offs, not the scheduler.

PTYs are blocking file descriptors on every platform we target. An async runtime would still need blocking threads for them (or a per-OS reactor). The server holds one user's terminals: tens of PTYs, not thousands.

## Decision
- **No async runtime (tokio or other) in the server core.** Plain threads and `crossbeam-channel`.
- **Per terminal, two threads** (`jetty-pty`):
  - a **reader/parser** thread reads the PTY in batches of up to 1 MiB and feeds the emulator under one short lock hold per batch. It signals damage through the sink, which coalesces (below). There is no channel send per read.
  - a **writer** thread owns PTY input, so a blocking write can never stop the reader from draining output (the v0 deadlock rule).
- **Per client, two threads** (`jetty-server`):
  - a **reader** decodes and validates messages. It sends `Pace`/`FrameDone` to the session over a small bounded channel and every other command to the router.
  - a **session** thread owns the client's pacer (ADR-0012) and **all writes to its socket**. It snapshots damaged rows under the terminal lock and encodes them outside it.
- **One router thread** owns the domain `Model` and the terminal handles. It applies commands, executes the model's effects, and sends views to sessions over unbounded channels. It never writes to a socket, so a stuck client stalls only its own session thread.
- **One accept thread**, plus a short-lived handshake thread per connection (peer check, 2 s `Hello` timeout), so a silent peer never blocks the accept loop.
- **Damage path:** the router publishes which client shows which terminal in a read-mostly map. A reader's `damaged(t)` marks `t` dirty in that client's set and does `try_send(())` on the client's `bounded(1)` wake channel. Any number of marks costs one wake-up.
- Terminal I/O stays behind the `TerminalIo` / `TerminalSpawner` traits (spec §4.1). An epoll multiplexer could replace the per-terminal threads if hundreds of terminals ever matter.

## Alternatives considered
- **tokio everywhere:** it adds weight (dependencies, binary size, a second concurrency model), and PTYs still need blocking threads (`spawn_blocking`). The profile asks for fewer hand-offs, not a different scheduler.
- **The spike's single core loop fed by per-read channel messages:** this is what measured 47% hand-off overhead.
- **One epoll/mio reactor thread for all PTYs:** fewer threads, but more code per platform (Windows ConPTY has no readiness model). With 20–30 terminals, idle threads cost a few KB each and start in microseconds, against tens to hundreds of ms of shell startup. Alacritty and WezTerm both use a thread per terminal. Kept as an option behind `TerminalIo`.
- **The router writing to sockets directly:** one slow or stuck client would stall every terminal's commands.

## Consequences
- Standards §8 "async runtime" is settled: no tokio in the server core. A later ADR must supersede this one to add a runtime.
- About 2 threads per terminal plus 2 per client plus 2 fixed (router, accept). That's fine at the expected scale and is visible in `ps -L`, with every thread named (`jetty-pty-read-<id>`, `jetty-session-<window>`, …).
- Cross-thread rules are explicit: only the writer thread writes a PTY, only the session thread writes its socket, and only the router touches the model. Emulator state is shared behind one mutex per terminal, held briefly. Row encoding happens outside it.
- The router→session channels are unbounded. A client that stops reading while the router keeps producing views (title changes) grows its queue until it disconnects. That's acceptable for local same-user clients, and could be capped later.
- Tests can run a real server in-process (`run(listener, cfg)`) with fake or real spawners, because everything concrete is injected through `ServerConfig`.
