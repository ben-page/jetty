# 0011. Server threading: no async runtime, one I/O thread per terminal

- Status: Accepted
- Date: 2026-12-05
- Deciders: owner, Claude session
- Number: provisional. Plans take the next free ADR number at merge time; `plan/latency-probe` may claim numbers first, so this file may be renumbered when `plan/server-core` merges.

## Context
Standards §8 left "async runtime in the server" open until the server-core plan. The v0 spike's server turned every small PTY read into an allocation plus a channel send to a central core loop. A flat `perf` profile of headless scrolling put about 47% of the time in cross-thread hand-offs (crossbeam send/recv/wake plus libc), against about 28% in actual emulation (spec §4.1, ADR-0009). The problem is too many hand-offs, not the scheduler.

PTY I/O runs on dedicated threads that block on every platform we target. An async runtime would still need blocking threads for it (or a per-OS reactor). On Linux the master is non-blocking only so that the writer can be woken out of a write the program never drains (#293); its thread still blocks, in `poll`. The server holds one user's terminals: tens of PTYs, not thousands.

## Decision
- **No async runtime (tokio or other) in the server core.** Plain threads and `crossbeam-channel`.
- **Per terminal, two threads** (`jetty-pty`):
  - a **reader/parser** thread reads the PTY in batches of up to 1 MiB and feeds the emulator under a short lock hold per read (see the amendment below; originally one per batch). It signals damage through the sink once per batch, and the sink coalesces (below). There is no channel send per read.
  - a **writer** thread owns PTY input, so a blocking write can never stop the reader from draining output (the v0 deadlock rule).
- **Per client, two threads** (`jetty-server`):
  - a **reader** decodes and validates messages. It sends `Pace`/`FrameDone` to the session over a small bounded channel and every other command to the router.
  - a **session** thread owns the client's pacer (ADR-0012) and **all writes to its socket**. It snapshots damaged rows under the terminal lock and encodes them outside it.
- **One router thread** owns the domain `Model` and the terminal handles. It applies commands, executes the model's effects, and sends views to sessions over unbounded channels. It never writes to a socket, so a stuck client stalls only its own session thread.
- **One accept thread**, plus a short-lived handshake thread per connection (peer check, 2 s `Hello` timeout), so a silent peer never blocks the accept loop.
- **Damage path:** the router publishes which client shows which terminal in a read-mostly map. A reader's `damaged(t)` marks `t` dirty in that client's set and does `try_send(())` on the client's `bounded(1)` wake channel. Any number of marks costs one wake-up.
- Terminal I/O stays behind the `TerminalIo` / `TerminalSpawner` traits (spec §4.1). An epoll multiplexer could replace the per-terminal threads if hundreds of terminals ever matter.

## Amendment (2026-12-06): the lock is taken per read, not per batch
The reader still works in batches of up to 1 MiB with one damage signal per batch and no channel send per read, but it now parses each read under the emulator lock before reading again, so the lock is taken once per read (a few KiB) rather than once per batch. Reading a whole batch before parsing any of it left the parser idle while the loop paced itself to the kernel's PTY delivery, about 155k small reads per 100 MB each preceded by a zero-timeout poll, and the program could get only about 64 KiB (the tty buffer) ahead while we parsed. That cost about 78% of the `cat` 100 MB gap to the v0 spike (Plan A gate diagnosis). Parsing each read lets the program refill the PTY while we parse, as Alacritty does on its single reader/parser thread. The per-read lock is uncontended in practice (the diagnosis measured at most a few ms of lock waiting per 100 MB). A separate read thread was measured slightly faster but rejected: it is the per-read hand-off this ADR exists to avoid, and Alacritty shows one thread suffices.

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
