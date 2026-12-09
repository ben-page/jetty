# 0012. Screen updates: feedback-tuned push

- Status: Accepted
- Date: 2026-12-05
- Deciders: owner, Claude session
- Number: provisional. Plans take the next free ADR number at merge time; `plan/latency-probe` may claim numbers first, so this file may be renumbered when `plan/server-core` merges.

## Context
Standards §8 left the update message shape and pacing open until the server-core plan. A terminal must show a keystroke's echo as soon as possible (latency). It must also survive floods (`cat` of 100 MB, `yes`) without drowning a client that draws slower than the server produces, or a minimized window. The spike used a fixed minimum interval plus an unacknowledged-update cap. A fixed interval adds up to one tick of latency to every echo (spec §4.2).

## Decision
- **Push when there is something new.** The server pushes a terminal's changed rows as soon as the pacer allows. An idle terminal's echo goes out immediately: there's no timer wait when the minimum interval since the last push has already passed.
- **The client reports its pace:**
  - `Pace { refresh_hz }` on attach and whenever its display changes;
  - `FrameDone { seq, draw_ms }` for every update it drew.
- **Per-client pacer** (`jetty_core::PushPacer`, owned by the client's session thread):
  - a credit window of at most `MAX_IN_FLIGHT = 2` unacknowledged pushes;
  - a minimum interval between pushes of `max(1000 / refresh_hz, ema(draw_ms))` ms, with `refresh_hz` defaulting to 60 and an EMA alpha of 0.2;
  - client-reported values are clamped (refresh 1–1000 Hz, draw time ≤ 1 s, non-finite ignored).
- **During floods, damage coalesces in the emulator.** While the pacer says wait, nothing is copied. The next push takes all damage accumulated since the last one. If the client falls behind (slow GPU, minimized), acks slow down and the EMA rises, so the interval stretches. When it catches up, the interval shrinks.
- **Message shape** (`jetty-protocol`):
  - `TermUpdate { term, seq, cols, rows, changed, full, cursor, modes, display_offset, history }` carries changed viewport rows as attribute runs with palette-indexed colors.
  - `full: true` replaces the whole viewport. It's sent when a terminal becomes visible (attach, tab switch) and after an update was dropped.
  - All `TermUpdate`s of one push share its `seq`. The pacer counts the push once, and duplicate acks of a `seq` are ignored.
  - Workspace changes, including titles, go as a full `Workspace` view (no deltas). A client that reads slowly gets only the newest pending view and Recently closed list: the server replaces one not yet written rather than queueing more.
- **Oversized updates** (frame over 64 MiB) are logged and dropped, and the terminal's next update is full. The connection is kept.
- The scrollback viewport is server-side: the client sends `Scroll` (relative), `ScrollToOffset` (an absolute offset, clamped to the history) and `ScrollToBottom`, and updates carry the viewport rows plus `display_offset`/`history`. Selection requests (`SelectText`) name live-relative lines (0 = top of the live screen, negative = history), resolved against the server's own scroll position.
- **Wire evolution:**
  - Bump `PROTO_VERSION` on every wire change: a new message or field, a changed encoding, or a changed meaning (as live-relative `SelectText` lines were). A client and server of different builds then refuse each other cleanly at the handshake (`Incompatible`) instead of misreading frames. Version 2 added `WindowClosed` and `SetRatio` and made `SelectText` lines live-relative.
  - Append only: new enum variants and struct fields go at the end, and existing ones are never reordered or removed, since postcard encodes variants by index and fields by position.
  - `jetty-protocol/tests/golden.rs` pins the framed bytes of representative messages. A failing golden test means the wire changed: bump the version and update the bytes in the same commit.

## Alternatives considered
- **A fixed timer** (push every N ms): adds up to one tick of latency to every echo, and doesn't adapt to a slow client.
- **A client request per frame (pull):** costs an extra round trip per frame for information the acks already carry, and adds latency to the first echo after idle.
- **No pacing, push on every change:** a flood outruns the client, socket buffers fill, and latency for everything else grows.
- **Cell-level diffs instead of rows:** a smaller wire size for single-cell changes, but more complex encoding and decoding. Rows with runs are cheap to produce outside the lock, and the spike showed the IPC hop isn't the bottleneck (ADR-0009).

## Consequences
- Echo latency is bounded by the server's own path (PTY read, parse, snapshot, encode, write), not by a tick. `idle_echo_is_pushed_without_waiting` holds it under 50 ms on a loaded machine; it measures well under 1 ms on an idle one.
- Clients must ack every `TermUpdate` `seq` they draw, or they stop receiving updates after two pushes. This is by design: a frozen client costs the server nothing.
- `seq` identifies a push batch, not a terminal update. Clients ack each distinct `seq` once (duplicates are harmless).
- A delta protocol for workspace views, if ever needed, means a protocol version bump (`PROTO_VERSION`), like every other wire change.
- Standards §8 "wire message shape" is settled for v1; postcard framing stays (ADR-0009).
