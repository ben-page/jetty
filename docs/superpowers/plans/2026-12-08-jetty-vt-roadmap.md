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
| 06 | [Text, search, selection spans, shell marks](2026-12-08-jetty-vt-06-text-search-marks.md) | 03, 04 | wave 2 |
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
  pending-wrap state, host-input steps and queries. Wave-1 plans add cases, never schema.
- **File ownership.** Each plan owns the engine modules listed in § Ownership and edits no other module's code. Corpus
  case files are per plan (`corpus/<plan>-<family>.toml`).
- **Shared data files, rebase rule.** `corpus/uncovered.txt`: on a rebase conflict, take either side and regenerate it
  (`cargo run -p vt-diff -- uncovered > tools/vt-diff/corpus/uncovered.txt`). `corpus/known-failures.toml`: keep the
  union of both sides' entries, then delete entries that no longer fail.
- **Progress metric.** 01 adds `jetty-vt` as a third engine in `vt-diff`. Every case `jetty-vt` fails is a
  known failure until the plan that owns its row makes it pass and deletes the entry. At the switch (08) `jetty-vt`
  has no known failures.

## Ownership

Every v1 row of the inventory belongs to exactly one plan. A plan writes cases for its rows (ruled under design
§6.1, with sources and principle) and makes them pass on `jetty-vt`.

| Plan | Inventory rows (v1) | Engine modules |
|---|---|---|
| 01 | Engine behaviors: parser state machine, parameter limits, private markers, OSC parameters, string size caps, string termination, ground fast path, pending wrap, autowrap off, wide characters, wide char at the right edge, overwriting half a wide char, combining and zero-width marks, variation selectors, unprintable code points, damage tracking, typed events, reply order, reply policy. C0: UTF-8 decoding, `CR`, `LF` · `VT` · `FF` (without LNM), `BS`, `BEL`, `NUL` and other ignored C0. Modes: `DECSET 7`. Unknown or empty OSC, unknown DCS, other APC/PM/SOS (consumed). | `lib`, `config`, `event`, `parser/*`, `dispatch` (the table), `cell`, `style` (types and the interface), `row`, `screen` (struct, cursor, print), `damage`, `modes` (flag storage) |
| 02 | All v1 rows of ESC sequences, CSI sequences and SGR not listed for 03 or 04; C0 `HT`, `SO`/`SI`; `SM 4`, `SM 20`, `DECSET 6`; engine behaviors: insert mode printing, character sets, tab stops, scroll region (top/bottom), background color erase, DECSC contents. Style storage without a 16-bit cap (design §5.5). | `ops/c0`, `ops/esc`, `ops/cursor`, `ops/erase`, `ops/edit`, `ops/tabs`, `ops/charset`, `ops/sgr`, `style` (storage) |
| 03 | All v1 OSC rows; DCS `= 1 s` · `= 2 s`; all v1 Replies rows in "Identification and status" and "Window reports" (`CSI 18 t`), the 7501 reply and `CSI ? flags u`; DEC private modes 1, 3, 9 (state), 12, 25, 1000-1007 (state), 1004, 1042, 2004, 2026; CSI rows for DECSCUSR, DECRQM, DA, DSR, XTVERSION, XTMODKEYS, kitty keyboard set/push/pop/query, `CSI t` (title stack; window operations consumed), DECSTR, RIS; engine behaviors: synchronized updates, kitty keyboard stack, modifyOtherKeys level, title and title stack, cursor shape and blink, RIS contents, DECSTR contents. | `ops/modes` (side effects), `ops/reply`, `ops/osc`, `ops/dcs`, `ops/title`, `sync`, `ops/reset` |
| 04 | `DECSET 47`, `1047` · `1048`, `1049`; `CSI 2 J`, `CSI 3 J`; engine behaviors: scroll region into scrollback, scrollback storage, viewport, alternate screen, resize: rows, resize: columns, resize side effects, minimum size, absolute line numbers (stable positions, design §5.4). | `history`, `position`, `reflow`, `ops/altscreen`, `viewport` |
| 05 | Replies rows under "Input the program receives": bracketed paste, paste sanitizing, focus, mouse reports (X10, 1005, SGR), keys and xterm modifiers, modifyOtherKeys reports, kitty key reports; engine behavior: mouse modes and encodings. | `input/*` |
| 06 | Engine behaviors: text extraction, word and line boundaries, regex search over scrollback, occupied line length, prompt row marks. | `text`, `search`, `spans`, `marks` |
| 07 | None (speed and memory, design §7). | any, for measured fixes only; each fix keeps its owner's tests green |
| 08 | None new: every v1 case passes; `jetty-term`'s nine workarounds are deleted. | `crates/jetty-term` |
| 09 | None new (wire and client). | `crates/jetty-protocol`, `crates/jetty-server`, `crates/jetty-ui` |

`vt-diff` itself: 01 owns `src/spec.rs`, `src/conformance.rs` and the engine adapters; later plans touch only corpus
files, `known-failures.toml` and `uncovered.txt`, except 07, which adds the `jetty-vt` arms to `bench` and `mem`.

## Contracts (01 pins the exact signatures; later plans code against them)

- **`Terminal`**: one terminal. `Terminal::new(Config)`; `feed(&mut self, bytes: &[u8], now: Instant, sink: &mut impl Sink)`;
  read access to screens, cursor, modes, damage; `resize`; input encoding entry points (bodies in 05); text, search,
  span and mark queries (bodies in 06); scroll the viewport (04).
- **`Config`**: size, scrollback cap, identity (DA1 codes, DA2 and XTVERSION text), enabled reply kinds, feature
  switches (kitty keyboard protocol).
- **`Event`** (non-exhaustive) and **`Sink`**: the one ordered output stream (design §5.2): `Reply(bytes)`, title and
  icon name set/reset, bell, cwd, shell marks with raw options, program status payload and query, notifications,
  progress. 01 defines every v1 variant; 03 produces most of them.
- **Cells and styles**: an 8-byte-class `Cell` (char, style id, flags: wide, wide spacer, soft wrap, reserved
  protection bit, extras marker); `StyleId` and a `Styles` interface (intern, look up) whose storage 02 replaces
  without changing the interface; extras (zero-width marks; hyperlinks and image references later).
- **`Row`**: cells plus metadata (soft-wrap continuation, shell-mark kinds starting on it).
- **`Screen`**: rows on screen, cursor (with pending wrap), saved cursor, margins, tab stops, charsets. One per screen
  (primary, alternate).
- **History** (04): scrollback behind an interface 01 defines minimally (push a row scrolled off the top, read by
  index, len); 04 replaces the storage with the recycling ring and positions.
- **`Position`**: a place in the text that survives resize (design §5.4); 01 defines the type and its screen tag; 04
  implements the numbering.
- **`Modes`**: every v1 mode flag; the kitty keyboard flag stack per screen and the modifyOtherKeys level live beside
  it.
- **`Damage`**: rows changed plus "cursor or modes changed"; every operation that changes a row marks it.

## Cross-session notes

- `plan/v1-input` (another session) built client-side kitty encoding in `jetty-ui`. 05 builds the engine's encoder
  independently; 09 moves the client to sending key events and retires the client encoder. 05 may reuse that branch's
  test vectors once it has landed.
- `plan/v1-performance` (another session) owns Plan B performance work; 07 measures `jetty-vt` only and touches no
  product crate.
- 08 and 09 touch `jetty-term`, `jetty-server`, `jetty-protocol` and `jetty-ui`, which other plans also change: each
  checks open worktrees for overlaps in its pre-flight.
