# jetty-vt roadmap: plans, order and parallel lanes

As of 2026-12-08. Spec: [the jetty-vt design](../specs/2026-12-07-jetty-vt-engine-design.md) (approved),
[the inventory](../specs/2026-12-07-vt-engine-inventory.md), [ADR-0020](../../adr/0020-own-vt-engine.md). Done before
this roadmap: [the conformance runner](2026-12-07-jetty-vt-conformance-runner.md) (`tools/vt-diff`, landed).

## The plans

| # | Plan | Depends on | Lane |
|---|---|---|---|
| 01 | [Foundation: crate, parser, print path, contracts](2026-12-08-jetty-vt-01-foundation.md) | runner | wave 0, alone |
| 02 | [Grid operations](2026-12-08-jetty-vt-02-grid.md) | 01 | wave 1 |
| 03 | [Modes, replies, OSC events, synchronized updates](2026-12-08-jetty-vt-03-modes-replies-events.md) | 01 | wave 1 |
| 04 | [Scrollback, positions, alternate screens, resize and reflow](2026-12-08-jetty-vt-04-storage.md) | 01 | wave 1 |
| 05 | [Input encoding: keys, paste, focus, mouse](2026-12-08-jetty-vt-05-input.md) | 01 | wave 1 |
| 06 | [Text, search, selection spans, shell marks](2026-12-08-jetty-vt-06-text-search-marks.md) | 02, 03, 04 | wave 2 |
| 07 | [Performance: speed and memory gate](2026-12-08-jetty-vt-07-performance.md) | 02, 04 | wave 2 |
| 08 | [jetty-term on jetty-vt (the switch)](2026-12-08-jetty-vt-08-port.md) | 02-06; lands after 07 passes | wave 3 |
| 09 | [Wire protocol and client: key events, positions, spans, search](2026-12-08-jetty-vt-09-protocol-client.md) | 08 | wave 4 |

**Parallel sessions:** wave 1 runs four sessions at once (02, 03, 04, 05); wave 2 runs two (06, 07); 08 may start
while 07 runs but lands only when 07's gate passes; 09 follows 08. Each plan has its own worktree and lands on its own
when its gate passes. Until 08 lands, no product crate depends on `jetty-vt`; it is exercised only by its own tests
and by `vt-diff`.

## How the lanes stay out of each other's way

- **01 fixes every shared interface** (§ Contracts). A wave-1 plan that needs a contract changed stops and reports;
  it does not change a contract on its own.
- **01 writes the whole dispatch table.** Every v1 control, escape, CSI, OSC and DCS key is routed to a named function
  in the module that owns it, with an empty body where a later plan fills it in. Wave-1 plans fill bodies in their own
  modules and never edit the table.
- **01 stores every v1 mode flag.** Set and reset of every v1 DEC private and ANSI mode updates `Modes`. Plans add the
  side effects (02 origin mode, 03 synchronized updates, 04 alternate screens) and read flags (05).
- **01 extends the corpus format once** for everything later plans assert: replies, events, modes, scrollback,
  pending-wrap state, host-input steps (committed text included), viewport scrolling and the viewport, and queries.
  Later plans add cases, never schema.
- **File ownership.** Each plan owns the engine modules listed in § Ownership and edits no other module's code. Corpus
  case files are per plan (`corpus/<plan>-<family>.toml`).
- **Calls across a wave.** A plan may call a routed function of a plan it does not depend on (01 wrote its stub, so it
  compiles: 04's mode 1049 calls 02's DECSC/DECRC); a case that needs that body is a known failure naming its owner
  until the owner lands. No code may rely on such a body for its own unit tests.
- **Shared data files, rebase rule.** `corpus/uncovered.txt`: on a rebase conflict, take either side and regenerate it
  (`cargo run -p vt-diff -- uncovered > tools/vt-diff/corpus/uncovered.txt`). `corpus/known-failures.toml`: keep the
  union of both sides' entries, then delete entries that no longer fail. `docs/engineering/jetty-vt.md`: each plan
  adds its own section; keep both sides' sections. `Cargo.lock`: take the base's side and rebuild.
- **Progress metric.** 01 adds `jetty-vt` as a third engine in `vt-diff`. Every case `jetty-vt` fails is a
  known failure until the plan that owns its row makes it pass and deletes the entry. At the switch (08) `jetty-vt`
  has no known failures.

## Ownership

Every v1 row of the inventory belongs to exactly one plan. A plan writes cases for its rows (ruled under design
§6.1, with sources and principle) and makes them pass on `jetty-vt`. Engine modules are paths under
`crates/jetty-vt/src/`, exactly as [plan 01's module map](2026-12-08-jetty-vt-01-foundation.md#module-map) lists
them, with their layers (`parser` → `dispatch` → `ops` → `state` → `grid`; `input` and `query` read). Where 01 writes
a minimal body or a type in a later plan's file, the later plan owns the file.

| Plan | Inventory rows (v1) | Engine modules |
|---|---|---|
| 01 | Engine behaviors: parser state machine, parameter limits, private markers, OSC parameters, string size caps, string termination, ground fast path, pending wrap, autowrap off, wide characters, wide char at the right edge, overwriting half a wide char, combining and zero-width marks, variation selectors, unprintable code points, damage tracking, typed events, reply order, reply policy. C0: UTF-8 decoding, `CR`, `LF` · `VT` · `FF` (without LNM), `BS`, `BEL`, `NUL`, `ENQ`, `DEL`, Other C0, `CAN` · `SUB`, `ESC`, C0 inside CSI or ESC, C0 inside OSC, DCS, APC, Unused `ESC Fe` forms. Modes: `DECSET 7`. Unknown or empty OSC, unknown DCS, other APC/PM/SOS (consumed). | `lib`, `terminal`, `config`, `event`, `flags`, `width`, `parser/*`, `dispatch/*` (the routing tables and mode-flag storage), `ops/mod` (`Ctx`), `ops/control`, `ops/print`, `state/mod`, `state/screen`, `state/modes`, `grid/mod`, `grid/cell`, `grid/style` (types and interface), `grid/row`, `grid/damage` |
| 02 | All v1 rows of ESC sequences, CSI sequences and SGR not listed for 03 or 04; C0 `HT`, `SO`/`SI`; `SM 4`, `SM 20`, `DECSET 6`; engine behaviors: insert mode printing, character sets, tab stops, scroll region (top/bottom), background color erase, DECSC contents. Style storage without a 16-bit cap (design §5.5). | `ops/cursor`, `ops/scroll`, `ops/erase`, `ops/edit`, `ops/tabs`, `ops/charset`, `ops/sgr`, `state/tabs`, `state/charset`, `grid/style` (storage) |
| 03 | All v1 OSC rows except Unknown or empty OSC (01); DCS `= 1 s` · `= 2 s`; `ESC Z` (DECID); all v1 Replies rows in "Identification and status" and "Window reports" (`CSI 18 t`), the 7501 reply and `CSI ? flags u`; DEC private modes 1, 3, 9 (state), 12, 25, 1000-1007 (state), 1004, 1042, 2004, 2026; CSI rows for DECSCUSR, DECRQM, DA, DSR, XTMODKEYS, kitty keyboard set/push/pop/query, `CSI t` (title stack; window operations consumed), DECSTR, RIS (`ESC c`, through 01's `Screens::reset`); engine behaviors: synchronized updates, kitty keyboard stack, modifyOtherKeys level, title and title stack, cursor shape and blink, RIS contents, DECSTR contents. | `ops/modes`, `ops/keyboard`, `ops/reply`, `ops/osc`, `ops/title`, `ops/sync`, `ops/reset`, `state/title`, `state/sync` |
| 04 | `DECSET 47`, `1047` · `1048`, `1049`; `CSI 2 J`, `CSI 3 J`; engine behaviors: scroll region into scrollback, scrollback storage, viewport, alternate screen, resize: rows, resize: columns, resize side effects, minimum size, absolute line numbers (stable positions, design §5.4). | `ops/altscreen`, `ops/scrollback`, `ops/resize`, `state/screens`, `state/viewport`, `grid/history`, `grid/position`, `grid/reflow` |
| 05 | Replies rows under "Input the program receives": bracketed paste, paste sanitizing, focus, mouse reports (X10, 1005, SGR), keys and xterm modifiers, modifyOtherKeys reports, kitty key reports (text without a key included: `Terminal::encode_text`); engine behavior: mouse modes and encodings (alternate scroll: the wheel as cursor keys on the alternate screen while `DECSET 1007` is set and no tracking mode is on). | `input/*` |
| 06 | Engine behaviors: text extraction (tabs restored from 01's tab-start bit, which 02's HT sets), word and line boundaries, regex search over scrollback, occupied line length, prompt row marks. | `query/*`, `ops/marks`; the `regex-automata` lines in the root and `crates/jetty-vt` manifests; `crates/jetty-vt/benches/search.rs` |
| 07 | None (speed and memory, design §7). | any, for measured fixes only; each fix keeps its owner's tests green |
| 08 | None new: every v1 case passes; `jetty-term`'s nine workarounds are deleted. | `crates/jetty-term` |
| 09 | None new (wire and client). | `crates/jetty-protocol`, `crates/jetty-server`, `crates/jetty-ui`, and `crates/jetty-term` after 08 has landed; no `jetty-vt` or `vt-diff` code |

`vt-diff` itself (paths under `tools/vt-diff/src/`): 01 splits it into `engine/` (one adapter per engine),
`spec/`, `conformance/` and `measure.rs`, and owns all of them except `measure.rs`. 07 owns `measure.rs` (the
`jetty-vt` arms of `bench` and `mem`), the new `gate.rs` and `tools/vt-diff/benches/feed.rs` with its `criterion`
dev-dependency, and adds their command lines to 01's `lib.rs` and `main.rs` (no other plan edits them in wave 2). Every
other plan touches only corpus files, `known-failures.toml` and `uncovered.txt`.

## Contracts (01 pins the exact signatures; later plans code against them)

- **`Terminal`**: one terminal. `Terminal::new(Config)`; `feed<S: Sink>(&mut self, bytes: &[u8], now: Instant, sink: &mut S)`;
  read access to the active `Grid`, cursor, modes, styles, damage; `resize(Size)`; input encoding entry points
  for keys, committed text with no key, paste, focus and mouse (bodies in 05); text, search, span and mark queries
  returning `Position`s and `TextRange`s (bodies in 06); scroll
  the viewport (04).
- **`Config`**: `Size` (both dimensions at least 1 by construction), scrollback cap, identity (DA1 codes, DA2 and
  XTVERSION text), enabled reply kinds, feature switches (kitty keyboard protocol).
- **`Event`** (non-exhaustive) and **`Sink`**: the one ordered output stream (design §5.2): `Reply(bytes)`, title and
  icon name set/reset, bell, cwd, shell marks with raw options, program status payload and query, notifications,
  progress. 01 defines every v1 variant; 03 produces most of them.
- **Cells and styles**: an 8-byte `Cell` (char, style id, `CellKind` narrow/wide/spacer/leading spacer, reserved
  protection bit, extras marker, tab-start bit (02 sets it, 06 reads it); soft wrap is a row property, not a cell
  flag); a terminal-wide `u32` `StyleId` and a
  `Styles` interface (intern, look up) whose storage 02 replaces without changing the interface; extras (zero-width
  marks; hyperlinks and image references later).
- **`Row`**: cells plus metadata (soft-wrap continuation, shell-mark kinds starting on it, exit status), with the
  storage primitives that keep marks with their cells (fill, insert, delete).
- **`Grid`** (public, storage): rows, history and damage of one screen, with scroll and wide-pair primitives; it knows
  nothing of the cursor or modes.
- **`Screen`** (crate-internal state): a `Grid` plus cursor (with pending wrap), saved cursor, margins, tab stops,
  charsets and the kitty keyboard flag stack. `Screens` holds primary and alternate and switches between them (04);
  `Screens::reset` blanks both for RIS (03 calls it; 04 keeps line numbers rising through it).
- **`State`** and **`Ctx`**: `State` aggregates module-owned state (screens, modes, styles, cursor style, title (03),
  synchronized updates (03), viewport (04)); `Ctx` (state, sink, time) is what every routed operation receives.
- **History** (04): scrollback behind an interface 01 defines minimally (push a row scrolled off the top, read by
  index, len); 04 replaces the storage with the recycling ring and positions.
- **`Position`** and **`Point`**: a `Position` names a place in the text that survives resize (design §5.4); 01
  defines the type and its screen tag, 04 implements the numbering and makes `Position::{new, line, offset}` public
  (09 carries positions on the wire). A `Point` is a row (negative = history) and
  column, the host's way to name a cell.
- **`Modes`**: every v1 mode flag (keypad as an enum); the kitty keyboard flag stack per screen and the
  modifyOtherKeys level live beside it. Input encoders read `&Modes` and the active `KittyFlags` only (the mouse
  encoder also the active `ScreenKind`).
- **`Damage`**: rows changed plus "cursor or modes changed"; every operation that changes a row marks it.

## Cross-session notes

- `plan/v1-input` (another session) built client-side kitty encoding in `jetty-ui`. 05 builds the engine's encoder
  independently; 09 moves the client to sending key events and retires the client encoder. 05 may reuse that branch's
  test vectors once it has landed.
- `plan/v1-performance` (another session) owns Plan B performance work; 07 measures `jetty-vt` only and touches no
  product crate.
- 08 and 09 touch `jetty-term`, `jetty-server`, `jetty-protocol` and `jetty-ui`, which other plans also change: each
  checks open worktrees for overlaps in its pre-flight.
