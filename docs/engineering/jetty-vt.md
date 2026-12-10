# jetty-vt: engine architecture

`crates/jetty-vt` is Jetty's VT engine: it turns the bytes a program writes into screen state, replies and events,
and turns host input into the bytes the program expects. It is pure: no I/O, threads, clocks or OS calls (standards
§1.1); time arrives as an `Instant`. The design is
[the engine design](../superpowers/specs/2026-12-07-jetty-vt-engine-design.md); the module map with owners is
[plan 01 § Module map](../superpowers/plans/2026-12-08-jetty-vt-01-foundation.md#module-map).

## Layers

```
parser -> dispatch -> ops -> state -> grid        leaves: config, event, width, flags
                      input, query: beside ops, read only
terminal: the public facade over all of it
```

Each layer uses only the layers to its right.

- `grid` is storage: cells, styles, rows, scrollback, damage, and the primitives that keep their invariants (a wide
  character is two cells, a row's zero-width marks stay with their cells). It names nothing from `state`, `ops`,
  `dispatch` or `parser`, so it can be tested and reasoned about alone.
- `state` is what the terminal remembers: `State` holds the screens, modes, styles and one small struct per feature.
  It names nothing from `ops`.
- `ops` is behavior, one module per family (cursor, erase, edit, print, replies, ...). An operation takes a `Ctx`
  (the state, the event sink and the time of the feed) and typed arguments, and changes state through the primitives
  below it. No operation names the parser.
- `dispatch` routes the parser's actions to named operations through tables (C0, ESC, CSI, OSC, DCS, modes) and
  decodes their arguments; it does no work of a sequence and frames a few payloads. `Sequence` and `Params` stay in
  `parser` and `dispatch`. Dispatch decodes:
  - counts (CUU, CUD, CUF, CUB, CNL, CPL, VPR, HPR, CHT, CBT, SU, SD, ICH, DCH, IL, DL, ECH, REP and the kitty pop):
    a `NonZeroU16`, so 0 or missing is 1 and no op sees 0; the op applies any clamp to the screen or line;
  - positions (CHA, HPA, VPA, CUP, HVP, DECSTBM): 1-based parameters, 0 or missing 1, passed 0-based; DECSTBM's
    bottom is `None` when missing or 0, and the op reads `None` or a row past the screen as the last row;
  - selectors, as the op they pick: `CSI J`, `CSI K`, `CSI g`, `CSI n` (5 and 6), `CSI t` (18, and 22 and 23 with
    their title selector, a `TitleParts`), DA1 and DA2 (only `Ps` 0), `CSI s` and `CSI u` (only without
    parameters), DECSCUSR (a `CursorStyle`), XTMODKEYS (a `ModifyOtherKeys` level) and the kitty set mode (a
    `KittySetMode`);
  - values: the DECRQM mode number and the kitty flags (`KittyFlags`, a value past 255 read as 255);
  - SGR (`dispatch/sgr.rs`): the parameter groups, each a parameter and its sub-parameters, as a lazy iterator of
    `SgrChange`s, the pen changes they name (a reset, attributes on or off, an underline, a blink or a color); no
    groups are one reset, a group that names no change yields none, and an invalid color still consumes its groups.
    `ops::sgr` applies the changes;
  - the modes: a mode without a hook has its flag stored by dispatch; a mode with a hook leaves its flag to the
    hook, which may decline to store it (DECCOLM).
- `parser` turns bytes into actions with a table-driven state machine and decodes UTF-8. It knows no terminal state.
- The leaves have no dependencies on the layers: `config` and `event` are the embedder's vocabulary, `width` pins the
  Unicode width table, `flags` is the bit-set macro.

## A feed

`Terminal::feed` builds a `Ctx` and a `Dispatcher` and runs the parser over the bytes. The parser calls the
dispatcher (print, execute, ESC, CSI, OSC, DCS); the dispatcher matches the routing table and calls one `ops`
function; that function changes `State` and may call `Ctx::emit` or `Ctx::reply`. Both go straight to the `Sink`, so
replies and events arrive in the byte order of what caused them; `Ctx::reply` first checks `Config::replies`. A DCS
in progress is kept in `Hooked` on the `Terminal`, and the parser keeps its own place, so a feed may end anywhere.
Every operation that changes what a row shows marks it in the grid's `Damage`; setting the tab-start bit is the one row
change that does not, because the bit is invisible.

## How the host reads

After a feed the host calls `take_damage` for the changed rows and whether the cursor or a mode changed, then reads
rows through `grid()` or `viewport_row()`, the cursor through `cursor()`, the modes through `modes()`. `Position` names
text so it survives scrolling; `text`, `search`, `span`, `prompt` and `command_output` are bounded read-only queries
over the screens. Input goes the other way: `encode_key`, `encode_paste`, `encode_focus`, `encode_mouse` and
`encode_text` append to a buffer and never change state.

## Why it is shaped this way

- **`grid` takes no `State` or `Ctx`.** A primitive that needs the pen or the margins takes them as arguments, so the
  invariants of storage cannot depend on terminal behavior.
- **`State` and `Screen` are aggregates of types owned by one module each** (`Modes`, `TabStops`, `Charsets`,
  `KittyStack`, `TitleState`, `SyncState`, `Viewport`), and each type keeps its own invariants behind private fields
  and methods (`KittyStack::push` and `pop`, `TitleState::push`). A plan adds fields to its own type and never edits
  the aggregate; `State::new` builds each part with `default()`. `State::reset` and `Screen::reset` destructure every
  field, so a field added to either does not compile until its reset says what RIS does with it.
- **`input` and `query` take the narrowest state they need** (`&Modes`, `KittyFlags`, `&Screens`), not `State`, so they
  cannot change anything and are tested without a terminal.
- **`Cursor` keeps its rules behind private fields**: the moves (`move_to`, `move_to_row`, `move_to_col`) clear a
  pending wrap and a tab (`tab_to`) keeps it; printing (`advance`) makes a wrap pending when it passes the last
  column, and no move does; the pen and erase style change together (`set_pens`). The methods that put back a saved
  place or follow a resize carry the pending wrap with the place: `restore_wrap_and_pens` takes the saved one,
  `follow_grid` the one the grid's resize gave, `follow_column_resize` keeps it only on the last column, and
  `follow_rows_moved` changes only the row. The cursor does not know the screen's size, so callers clamp the place
  they give it (`ops::cursor::go_to`).
- **The public API is one curated list** in `lib.rs`; everything else is `pub(crate)` or private.

## Invariants

These hold on both screens after every feed and resize, and on the active screen's viewport after every viewport
scroll. The engine indexes cells and rows directly, so its freedom from panics rests on them. One function checks
them all: `check_invariants` in `terminal/random.rs`, which calls the grid's own check in `grid/testing.rs`. The
seeded random test runs it after every step of generated bytes and resizes.

- The grid is the terminal's size: as many rows as the screen, each with as many cells as it has columns.
- A wide cell is followed by its spacer. A leading spacer sits only in the last column of a row that wraps.
- History holds no more rows than its cap. Each held row starts where the one before it ended, and the live screen
  starts where history ends.
- The cursor and the saved cursor are inside the screen.
- The margins are in order (the top margin at or above the bottom one) and inside the screen.
- The tab stops cover every column.
- The viewport is no further into history than history holds (the active grid's).
- The last live row of a grid does not wrap: nothing follows it to continue on.

## Parser

The table follows Paul Williams' DEC parser (`vt100.net/emu/dec_ansi_parser`). It departs from it in these places:

- **BEL ends an OSC**, as well as ST, because shells and programs terminate OSC strings with BEL.
- **`:` makes sub-parameters** (`38:2::255:0:0`, kitty and curly underlines) instead of sending the sequence to
  `csi_ignore`.
- **Bytes `0x80`-`0x9F` are decoded as UTF-8**, not run as C1 controls: the stream is UTF-8, where they are
  continuation bytes.
- **ESC inside an OSC or DCS string** goes through `OscEsc` or `DcsEsc`. A following `\` is an ST; any other byte
  abandons the string and is read again in `Escape`.
- **A byte at or above `0x80` in `Escape`** abandons the sequence: nothing is dispatched, the parser returns to
  Ground and decodes the byte as text, so `ESC é abc` prints `é` and `abc`. The Williams table runs `0x80`-`0x9F`
  as C1 controls, which cancel the sequence, and reads `0xA0`-`0xFF` as their GL counterparts `0x20`-`0x7F`, so the
  lead byte of `é` (`0xC3`) would itself end the sequence as the final `C`.
- **C0 controls run in the DCS header states** (`DcsEntry`, `DcsParam`, `DcsIntermediate`), as in the CSI header
  states; the Williams table ignores them there.
- **A byte at or above `0x80` in `EscapeIntermediate` or a CSI header** (`CsiEntry`, `CsiParam`,
  `CsiIntermediate`, `CsiIgnore`) abandons the sequence as in `Escape`: nothing is dispatched and the byte is decoded
  as text, so `ESC [ 1 é m` prints `é` and `m`. The Williams table reads such bytes as in `Escape` (C1 controls
  cancel, `0xA0`-`0xFF` as GL; xterm also reads U+00A0-U+00FF as GL), but in a UTF-8 stream such a byte starts or
  continues a character; xterm, which decodes first, abandons the sequence on a character above U+00FF and drops it.
- **A byte at or above `0x80` in a DCS header** (`DcsEntry`, `DcsParam`, `DcsIntermediate`) sends the string to
  `DcsIgnore`: nothing is hooked and the string is consumed to its ST (or CAN, SUB, or an ESC that does not start an
  ST). A DCS ends at ST, not at its final byte, so decoding the rest as text would print its data (sixel, tmux); xterm
  likewise reads the header as part of the string and keeps it to ST.
- **A third intermediate** makes the sequence ignored: `Intermediates` keeps two; once a third arrives the final
  byte dispatches nothing for ESC and CSI, and a DCS goes to `dcs_ignore`.
- **BEL inside DCS passthrough** is both put and executed, as in xterm: the consumer sees the byte and the bell
  rings. This is a special case in the `Put` arm (`parser/mod.rs`), not a table entry: it is one byte in
  one state, and a special case keeps `Put` a single action.

## Contracts and stubs

The signatures in the plan's § Interfaces are a contract many plans code against: a wrong one stops the work. Every
module of every later plan exists from the start with its contract signature and an empty or minimal body, so plans
edit only their own files and never the routing tables.

A stub's doc comment ends `Body: plan 0N.` (only in files plan 0N owns). A lint that only the empty body trips
carries `#[expect(<lint>, reason = "body: plan 0N")]`; it fails once the body exists, and its author deletes it. A
primitive that no operation calls yet carries `#[expect(dead_code, reason = "used by plan 0N")]`, with
`cfg_attr(not(test), ...)` where its own tests use it. The routing tables belong to plan 01: later plans fill the
bodies the tables name; a plan edits a table only to correct it, and lists the change under the parser's departures.

## Input encoding

`input/` turns host events into the bytes a program receives. Every encoder is a stateless function that reads the
live `Modes`, `KittyFlags` (and for the mouse the active `ScreenKind`) and appends to `out`.

- `mod.rs`: the five entry points, focus, and the newline-mode pass. `seq.rs`: `CSI`/`SS3`/decimal writers.
- `paste.rs`: bracketing and sanitizing. `mouse_report.rs`: tracking filter, button codes, the three encodings,
  alternate scroll (reads tracking level, encoding, DECCKM, 1007 and the screen kind).
- `key.rs`, `mouse.rs`: the public event types; their rustdoc is the host's half of the contract. `keymap.rs`: one
  table row per `NamedKey` (class, legacy form, kitty form).
- `legacy.rs`: xterm key bytes (DECCKM, DECKPAM). `modify_other_keys.rs`: `CSI 27 ; m ; k ~`. `kitty.rs`: the kitty
  keyboard protocol.

**Key pipeline.** With kitty flags set, `kitty::encode` writes the escape-coded keys; a key it does not code falls
back to `legacy::encode`. With no flag, a release produces nothing, then modifyOtherKeys (level 1 or 2) reports what
it covers, then `legacy::encode` writes the rest. Last, if newline mode (LNM) is set, every CR written becomes CR LF.
modifyOtherKeys never runs while a kitty flag is set. `kitty::encode` takes `KittyFlags` and no `&Modes`: it reads no
mode, and the fallback and LNM pass run in `mod.rs`, which holds `&Modes`.

**The host's half.** The encoders are stateless, so the contract lives in `KeyEvent` and `MouseEvent`: send a move
only when the pointer changes cell, put the held button in `Move`, report keypad keys by Num Lock, and give
`Key::Char` the unshifted character.

**Paste** has its markers (`ESC [ 200 ~`, `ESC [ 201 ~`) removed and every other control turned into a space (line
breaks become CR), in one pass: pasted text must not end the bracket or type controls, whether or not the program
asked for brackets.

**Alternate scroll** (1007) is the one mouse path that reads the active screen: with no tracking, the alternate
screen shown and 1007 set, a wheel press sends one cursor up or down (`SS3` under DECCKM). xterm sends five per
notch (its default `scroll-back(5,line)` binding); here the host sends one press per line it wants scrolled.

**Text without a key** (an IME commit) goes through `encode_text`: with kitty flags 8 and 16 set it is
`CSI 0 ; ; code-points u` with its control characters left out (nothing if none remain); otherwise the text as typed.

The rulings are in `docs/superpowers/plans/2026-12-08-jetty-vt-05-input.md`.

## Where the engine follows xterm over the first plan

Plan 01's corpus ruled these against primary sources (xterm-snapshots fe8ad11, the VT100 user guide, Ghostty); each has
a corpus case in `tools/vt-diff/corpus/01-*.toml` with the quotes.

- **BEL inside a string rings the bell.** Inside DCS passthrough the byte is still `put` as data and also rings; inside
  APC, PM, SOS and an ignored DCS it rings (xterm `CASE_BELL`). Only OSC treats BEL as its terminator.
- **SUB cancels a sequence and prints U+2426**, the error glyph (xterm `CASE_SUB` for terminal id above 200). CAN prints
  nothing.
- **A wide character in the last column with autowrap off is dropped**, and the cursor stays (inventory; Ghostty).
- **A zero-width mark at column 0 is dropped**, also right after a soft wrap.

## Modes, replies, events and synchronized updates (plan 03)

Rulings: [plan 03](../superpowers/plans/2026-12-08-jetty-vt-03-modes-replies-events.md).

- **Replies** are built in `ops::reply` (device attributes, status and mode reports, text-area size) and, for the
  kitty query, in `ops::keyboard`. All go through `Ctx::reply`, which applies the `Config::replies` policy.
- **OSC payloads are reported raw** and the host validates them (design §3.1). The engine parses two: OSC 9;4
  progress and OSC 50 cursor shape. It bounds one: titles (`MAX_TITLE_BYTES`, `TITLE_STACK_DEPTH`).
- **Synchronized updates.** The `?2026` flag records the program's request; `SyncState` holds presentation until the
  program ends the update, the host calls `flush_sync`, or a `feed` or `take_damage` whose `now` is at or past the
  deadline ends it. Each begin re-arms the deadline 1 s from its `now`, never past a cap 2 s after the first begin
  since a frame was last presentable (no hold pending at the start of a `feed` or `take_damage`), so an end and a
  begin in the same output cannot extend it. A hold that expired owes one frame: the next `take_damage` reports even
  if the same output began a new update. `sync_deadline` never passes the cap; expiry, like `flush_sync`, keeps
  `?2026` set; and `ops::resize` never touches the deadline. `sync_releases` counts holds released before their end
  (expiry or `flush_sync`), so a reader that does not take the damage can tell it has a frame to show.
- **One blink state.** DECSCUSR and `?12` both read and write `DecMode::CursorBlink`.
- **Resets.** RIS resets `State` in place (`State::reset`), building no grid: each grid blanks its rows and drops its
  scrollback, keeping its row buffers. It keeps the configuration (and with it the size), the titles and their
  stack, xterm's two resource-backed modes (`?1007`, `?1042`) and line numbering; everything else returns to what
  `State::new` makes, and a synchronized update ends, as `?2026l` does (its cap stays; #311). DECSTR acts on the
  active screen only; modes are terminal-wide.

## Grid operations (plan 02)

- `ops::cursor` motion, `go_to`, DECSC/DECRC; `ops::scroll` margins, IND, NEL, RI, SU, SD; `ops::erase` ED, EL, ECH;
  `ops::edit` ICH, DCH, IL, DL, REP, DECALN, insert mode; `ops::tabs` HT, CHT, CBT, HTS, TBC; `ops::charset` SO, SI,
  designate; `ops::sgr` the pen and style collection. `state::tabs` holds the stops, `state::charset` G0, G1, GL and
  DEC Special Graphics (G2 and G3 are not kept: nothing invokes them).
- An operation changes the screen only through `Grid` and `Row` primitives, so no operation writes cells itself.
  Blanks are `Screen::blank()`: the pen's background only, never its attributes.
- Every span an erase, insert or delete cuts repairs the wide pair at each end (`Grid::clear_wide_pair`); half a
  wide character is never left behind. Erasing a row's last column clears its soft wrap; shell marks never change.
  The `Row` primitives keep the leading-spacer rule of § Invariants:
  `Row::delete_cells` (DCH) turns it into a blank before it shifts the row, and `Row::end_line` does the same to
  every wrap it clears because the row's continuation is gone (#280).
- Which operations clear the pending wrap is the table in
  [plan 02 § Pending-wrap rule](../superpowers/plans/2026-12-08-jetty-vt-02-grid.md#pending-wrap-rule-xterm-resetwrap-call-sites-fe8ad11).
  `ops::cursor::go_to` places the cursor by row and column (absolute moves, DECALN home, restore): with origin mode
  on, rows are relative to the top margin and clamped to the margins; otherwise they clamp to the screen. Column-only
  moves go through the private `set_col`, which clamps to the last column.
- `Styles` interns each distinct `Style` once. A collection is due when the table passes twice its size at the last
  collection (never below a floor); `ops::sgr::collect_styles` marks the styles of every cell, history row, pen,
  erase style and saved cursor of both screens, and frees the rest for reuse. Any new holder of a `StyleId` outside
  those must join the roots, and an embedder must not keep an id across feeds (D4).
- `TabStops` mirrors xterm's fixed array: column 0 never holds a stop, shrinking forgets nothing, TBC 3 also covers
  columns a later grow adds, and untracked columns get a stop every eighth column (D3).
- `note_control` runs before every control, ESC, CSI other than REP, OSC and DCS and forgets `last_printed`, so REP
  repeats the last graphic character only if nothing but printing came between.

## Storage: scrollback, positions, screens and resize (plan 04)

**A `Position`** is a screen, a logical line number and a content offset in that line. A wide character counts 2 and a
leading spacer 0, so an offset depends on the text and not on the width: reflow re-splits a line without changing any
offset in it, and a position keeps naming its character. Numbers rise and are never reused; a live row's number
can still change (see "What may change meaning").

**Where numbers live.** `History` owns them: its `LineIndex` keeps the first held row of each held line, so a row's
start is found by line in O(1) and by history row in O(log lines), then O(rows of the line) within the line. A live
row's start is derived from live row 0's start and the wraps above it (a wrapped row continues its line by
`content_len`; any other row starts the next line), so neither `Row` nor an operation carries a number. Numbers continue
through eviction, clearing and RIS, so a position from before a reset names nothing after it.

**What may change meaning.** Live rows a program edits in place (design §5.4), and rows a rows-shrink drops below the
cursor. History positions never change; evicted or cleared text has no location. The alternate screen keeps no
scrollback: entering 1049, leaving 1047 and ED 2 retire its numbers. Live rows carry no line id: a soft-wrap flag
changing on a live row (erase to the end of a wrapped row, or any edit that ends its wrap) renumbers every live row
below it, so a position held below an in-place redraw can name another row afterwards (#314 tracks a line id on live
rows).

**Wrap flags and row moves.** A grid row move (RI, SD, IL, DL, SU, or a linefeed inside a region) clears the soft-wrap
flag of a row whose continuation moved away: on a live row, and on the newest history row when a region at the top
scrolls without reaching history (`History::end_line_before_live`). Autowrap at the bottom margin still pairs its
rows (`Grid::scroll_up_continuing`), and a row that enters history keeps its flag.

**Region scrolls and scrollback.** Only a scroll of the whole screen sends rows to history. Output scrolled inside a
region smaller than the screen never reaches scrollback; programs that pin a status row lose that text. DL on row 0
with margins on the whole screen shifts the whole screen, so the deleted rows enter history, as in xterm (`DeleteLine`
saves them when the cursor is on row 0 of the main screen); below row 0, or on row 0 of a region that ends above the
last row, they do not.

**The viewport** is anchored to the text at its top row, not to an offset, so it stays put as output arrives. If that
text is evicted it pins to the oldest row. It returns to the bottom on a screen switch and on ED 3; snapping on output
is host policy.

**Screen switches.** The target screen takes the cursor (with pending wrap and pen), margins, tab stops and charsets of
the screen being left; each screen keeps its own saved cursor and kitty stack, and every target row is damaged.
Clearing follows xterm per mode: 47 never, 1047 on exit, 1049 on entry. ED 2 pushes rows up to the last non-blank one
into scrollback; ED 3 clears it.

**Resize** takes columns first, then rows, on both screens. The primary screen reflows; the alternate one truncates.
Shrinking rows pushes only the top rows needed to keep the cursor on screen and drops rows below it; growing pulls
rows back from history. A saved cursor moves with its rows. A column change places its column by
`Cursor::follow_column_resize`: the column, plus one if a wrap was pending, is a plain column when it fits the new
width, else the last column with the wrap still pending; it is not only clamped. Margins reset, tab stops follow the
width, DECOM resets.

**Reflow** (`grid/reflow`): locate the cursor by line and offset; take the held rows and the used screen rows; re-split
each soft-wrapped line with `Rewrapper`, carrying a row's shell marks and exit status to the row that receives its
first cell; rebuild `History` from the rows above the screen; relocate the cursor by its offset (one past the last
column is a pending wrap, beyond it clamps). Placement keeps the old screen-top text on screen with the rest of its
line, so history rows joined to that line can move onto the screen; scrollback is not otherwise pulled down. In one
column a wide character becomes two blanks, so no later offset shifts.

**`GridCursor`.** `grid` cannot name `state`, so the cursor crosses the boundary as a `GridCursor` (row, column,
pending wrap) that `Cursor::grid_cursor` builds and `Cursor::follow_grid` unpacks.

## Queries and shell marks (plan 06)

**`query` is read-only.** It takes `&Screens` and never mutates; `ops` is the only writer. Results name positions on the
active screen only (`position_at` names active points; a point on the other screen could not be converted back), so
other-screen and stale positions are typed errors.

**One definition of a row's text.** `query::lines` (`Lines`, text cells, occupied length) is shared by extraction and
search, so a match is always copyable text: trailing blanks are dropped except where a soft wrap ends a row, a wide
character's spacer maps to its first cell, zero-width marks stay with their character. Extraction alone restores tabs
(search matches the spaces the cells hold): HT sets the tab-start bit on the first cell it crosses when every crossed
cell is blank, any write to that cell clears it, and extraction emits a tab only while the blanks still reach the next
stop. ICH, DCH and insert mode move the bit with its cell, which is safe for that reason; reflow drops it, so text
copied after a resize holds spaces. A stream selection that ends inside a line's text keeps every cell it covers,
blanks included; only the blank tail past the row's text (`occupied_len`) is dropped, and a block drops trailing
blanks.

**Budgets and resume.** `text` and `search` take a work budget and return `More` with where to resume, so a call stays
short on a huge scrollback. Text may split a logical line between rows; search counts whole logical lines, because DFA state cannot live
in a `Position`, so a line is never split and a megabyte line is scanned in one call. `search_range` collects every
match starting between two positions (up to a cap) the same way, tiling each logical line once however many matches
it holds, and resumes at the next line's first cell.

**Search** compiles the pattern to two lazy DFAs (regex-automata `hybrid`), a forward one that finds a match end and a
reverse one that, bounded by the forward start, finds its start. Both are stepped over cells' UTF-8 bytes. Caches are
created per search call (see [plan 06](../superpowers/plans/2026-12-08-jetty-vt-06-text-search-marks.md)), so `Search` is immutable, `Send` and `Sync`. A match never crosses a hard line break and is never
empty.

**Spans** classify cells as blanks, word characters (alphanumerics plus the host's set) or single-character
punctuation classes, and join soft-wrapped rows; a line span is whole rows of the logical line.

**Marks are row metadata.** `ops::marks` sets them before the mark's event (A and N fresh-line first); the grid's row
primitives and 04's reflow move them with their row. Prompt navigation and command output read row metadata only, never
cells.
A mark with more than 16 `;`-separated fields is no mark: nothing is recorded and no event is sent, as for an OSC
cut at the size cap. The fields are counted before any is copied.

Rules, vectors and decisions: [plan 06](../superpowers/plans/2026-12-08-jetty-vt-06-text-search-marks.md).

## Measuring speed and memory (plan 07)

Design §7 gates the switch on speed and memory against rio-vt as Jetty builds it: the owner's fork, grapheme clustering
off as in `jetty-term`. The thresholds, the exact rules and the recorded results are in
[plan 07](../superpowers/plans/2026-12-08-jetty-vt-07-performance.md).

**Speed is an in-process A/B.** rio-vt and `jetty-vt` run in one release binary on the same payload, rounds interleaved
(the order alternates each round), so clock drift and cache warmth hit both sides and a ratio stays comparable across
fixes. The verdict rule is `scripts/bench-ab.sh`'s: a median ratio past the threshold counts only when the two sample
ranges do not overlap. An A/A run (rio against a second rio) first sets the noise floor: if it reads "slower" or
"faster" on any payload, the machine is too noisy to judge anything.

**Quiet machine.** The gate reads the CPU governor (`performance`) and the one-minute load average (under 1.00) before
and after the run. A debug build, a machine that is not quiet, or a noisy A/A gives NOT MEASURED, which is not a
verdict: the gate never changes the machine to obtain one.

**Memory runs in child processes**, because resident memory does not shrink after a drop: `mem <engine>` feeds 200,000
lines in a fresh process, and the gate compares the medians of five runs per engine, alternating, against rio-vt and
the server's byte budget.

**Commands.** The gate needs rio-vt, so it runs from `tools/vt-reference`, outside the workspace (ADR-0031):
`cargo run --release --manifest-path tools/vt-reference/Cargo.toml -- gate` decides it, `bench` there prints a quick
throughput table over all three engines, and `mem <engine>` is one memory run. On jetty-vt alone, in the workspace:
`cargo run --release -p vt-diff -- fingerprint` prints a hash of the engine's whole final snapshot per payload, taken
on a fresh engine fed that payload once, and `bench` and `mem` measure it; `cargo bench -p vt-diff --bench feed` is the
criterion bench of all five payloads (ids `feed/{payload}/jetty-vt`), for before and after baselines, and
`cargo bench --manifest-path tools/vt-reference/Cargo.toml --bench feed` is rio-vt's (`feed/{payload}/rio`).

**Measuring a fix.** A fix to `jetty-vt` lands with a criterion baseline comparison, unchanged fingerprints (the fix
changed speed, not behavior) and a gate re-run on a quiet machine. The end-to-end `scripts/bench-ab.sh` check through
the real server belongs to plan 08, the first plan in which the server runs `jetty-vt`.

## Embedding: jetty-term (plan 08)

`jetty-term` is the only product crate that names `jetty_vt` types; it keeps `TermState`'s public API and the wire types.
The engine takes policy as parameters (design §3.1), so everything Jetty-specific lives in the adapter: which
identity and reply kinds the engine answers with, which OSC payloads become events, and how rows reach the wire.

| Module | Responsibility |
|---|---|
| `policy` | `engine_config`: identity (DA1 `62;22`), `V1_DEFAULT` reply kinds, the kitty keyboard switch |
| `events` | a `jetty_vt::Sink` turning engine events into `TermEvent`s in byte order |
| `marks` | OSC 133/633 raw marks as `ShellMark`s |
| `notify` | OSC 9 and 777 notifications, and OSC 99 chunk assembly |
| `program_status` | OSC 7501 reports and the capability query |
| `decode` | byte decoders shared by the policies |
| `encode` | viewport rows copied under the lock, encoded outside it |
| `modes` | modes and cursor shape between engine and wire |
| `wire` | wire types to engine types and back: keys, positions, spans, search, mouse events |
| `input` | the engine's key, text, paste, focus and mouse encoders behind `TermState` |
| `query` | text, span and search in resumable chunks; each viewport row's position |
| `term` | the `TermState` facade; each method delegates and translates types |

**Event policy.** The shell mark's nonce is read here and checked by the server, not by the adapter. A 7501 report
that breaks a limit, fails to decode or holds a control character is discarded whole. OSC 99 chunks are assembled in
`notify` (at most four pending, ids up to 64 bytes). Jetty's caps (title, command line, notification title and body,
mark and URL bytes) apply after the engine's own, so a long title is truncated, not dropped. Progress and icon-name
events have no consumer and are dropped.

**Feed and locking.** One `feed` per PTY read, stamped with `Instant::now()`. Viewport rows are copied under the
terminal lock into `RawRows` and encoded outside it, so encoding never blocks the read loop.

**Wide-character cursor.** The engine's cursor column is the raw column. On the second cell of a wide character
`TermState` reports the first cell's column, so the cursor sits on the glyph.

**Kitty keyboard.** Off by default (`KITTY_DEFAULT`): programs keep seeing a terminal without the protocol until the
host setting (`[keyboard] kitty_protocol`, design §5.1) turns it on. The client already sends full key events, so the
switch is policy only. The wire `Modes` carry no kitty field.

**Bench.** `crates/jetty-term/benches/pipeline.rs` measures the bare engine and `TermState` over the same bytes;
rio-vt remains only inside `tools/vt-reference` as a comparison engine.

### Over the wire (plan 09)

**Host input is encoded by the server.** The client sends portable key events (`ClientMsg::Key`), committed text with
no key (`Text`), raw paste text (`Paste`), focus changes (`FocusReport`) and mouse events (`Mouse`). The server's
`router/input.rs` encodes each under the terminal's lock, with the modes the program has set at that moment, into a
fresh buffer, then drops the lock and writes to the PTY. The client cannot know the modes in force when a key is
processed: its copy is a frame old, and a program that changes a mode and reads a key can race it. The engine is also
the one place that knows kitty, legacy and application-mode encodings. A panic in an encoder kills one terminal, not
the router (`guarded`).

**Positions on the wire.** `Pos { screen, line, offset }` mirrors `jetty_vt::Position`: the screen, a logical line
number, and a cell offset within that line. `TermUpdate::row_starts` holds the position of every viewport row's first
cell (always `rows` entries), and the client computes a cell's position as its row's start plus its column. That needs
the engine's numbering to count cells within a logical line, not rows; `positions_count_cells_within_a_logical_line`
in `jetty-vt` pins it. `TermUpdate::oldest` is the first position the screen still holds, so the client sees eviction.
Both cost about 7 bytes per viewport row per update. Selections are `PosRange`s, so they survive a resize, a reflow and
scrolling, which absolute line numbers did not.

**Queries.** `SelectRange` (text), `Span` (word or line around a position) and `Search` are requests answered
by the server. The router hands each to the asking window's session thread, which runs it in steps of at most
`QUERY_BUDGET_ROWS` (512) rows, taking the terminal's lock again for every step (`jetty-server`'s `query`), so the
PTY reader waits for one step, never a whole scrollback. A `Chunk::More` resumes from the returned position, toward
the later endpoint. A span is one engine call. Between steps the session serves the window's other output, so a very
large scrollback delays only that window's later answers, never the router or another window. A position the engine
does not know (forged, or evicted) answers empty, `None` or `Gone`; a panicking query still answers exactly once and
stops that terminal.

**Conversions live in `jetty-term`.** `wire.rs` is the only place that converts between `jetty-protocol` and
`jetty-vt` types; `jetty-server` and `jetty-ui` never name an engine type, and `jetty-protocol` has no engine
dependency. Protocol enums are `#[non_exhaustive]`, so conversions carry wildcards: an unknown key name sends nothing,
an unknown screen reads as primary, an unknown span as a word. The list of key names in `wire.rs` is the one place to
extend when the protocol gains a key.

**The old wire's leftovers (ADR-0012: append only).** `ClientMsg::Input` stays, raw bytes written as given, for tests
and tools. `Paste` now carries raw text the server encodes. `SelectText` (live-relative lines) is answered through
positions. `SelectTextAbs` is answered with one empty `SelectedText`. `TermUpdate::epoch` and `scrolled` are always 0.
The `Modes` fields the client no longer reads are still filled truthfully. `PROTO_VERSION` went up by one.
