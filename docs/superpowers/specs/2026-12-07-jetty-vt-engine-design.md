# Jetty's own VT engine (`jetty-vt`): design

Status: draft for the owner's review. As of 2026-12-07.

What it must cover: [the VT engine inventory](2026-12-07-vt-engine-inventory.md) (tiers approved by the owner).
The decision it records: [ADR-0020](../../adr/0020-own-vt-engine.md), which supersedes ADR-0018.

## 1. Intent

Jetty writes its own terminal engine: the parser, the grid state, and everything else defined by the terminal's state
or protocol, behind `jetty-term`.
- **Why:** a bug or a missing feature in the engine must never wait on another project's release. Today Jetty builds
  rio-vt from the owner's fork to carry two core fixes (rio#2153, #2154) upstream has not released, and keeps
  workarounds in `jetty-term` for things the engine should do. The owner wants the result that is best in the long
  run, decided from first principles rather than from where code happens to live today.
- **Who it serves:** every Jetty user (correct terminal behavior), and Jetty's own features: agent status, shell
  integration, selection and scrollback search (v1), clickable links and paths (v2), images and "open scrollback in
  `$EDITOR`" (v3).
- **Success:** Jetty runs on `jetty-vt`; every v1 row of the inventory is covered by a passing case; speed and memory
  are no worse than rio-vt as Jetty builds it; the `jetty-term` workarounds listed in the inventory are gone.

## 2. Goals, non-goals, anti-goals

**Goals**
- Implement every **v1** row of the inventory, including the fixes for bugs both engines share.
- Own everything defined by the terminal's state or protocol (§3.1), including input encoding, search, selection
  boundaries and shell marks.
- Move the nine `jetty-term` workarounds (inventory, "Jetty workarounds that move into the engine") into engine APIs.
- A conformance corpus whose expected results come from the specs under the ruling principles (§6.1), never from an
  engine.
- Keep the design open for the v2 and v3 rows (hyperlinks, styled underlines on the wire, images) without a redesign.

**Non-goals**
- v2 and v3 rows (they come in later plans, in the inventory's order).
- Rendering, PTYs, and UI gestures (whether a click selects or goes to the program, what a shortcut does).
- Window operations (`CSI t` move, resize, iconify...): parsed and ignored (owner).

**Anti-goals** (failure even if it works)
- Slower or larger than rio-vt (as Jetty builds it) on the Plan B payloads and the 10,000-line scrollback measure.
- Behavior defined by imitating rio-vt or alacritty. They are checklists and sources of leads only.
- Jetty policy inside the engine (§3.1).
- A feed or a query that holds the server's terminal lock long enough to stall the PTY reader.
- A long period where Jetty ships with both engines. The switch is one change, when the gate in §7 passes.

## 3. Constraints

### 3.1 What belongs in the engine (owner-approved principle)

- **The engine owns everything defined by the terminal's state or protocol:** what the bytes mean, what the screen
  and scrollback hold (with their marks and links), and what the program receives (replies and input encoding).
- **The host owns policy and presentation:** settings, gestures, consent, drawing. Where policy shapes a mechanism,
  the engine takes it as a parameter (the word characters, smart case, which replies are on) instead of leaving the
  mechanism outside.
- So the engine never checks the shell-mark nonce, validates OSC 7501 reports, or asks for clipboard consent: it
  parses and reports, and Jetty decides.

### 3.2 Technical constraints

- **Pure crate** (standards §1.1): no I/O, threads, OS calls or clocks. Time comes in as an argument (the
  synchronized-update deadline is computed from an `Instant` the caller passes).
- **No dependency on any Jetty crate,** so it could be published on its own later. `jetty-term` adapts it to Jetty's
  types. Errors use `thiserror`; no `serde` in the crate.
- **Dependencies:** `regex-automata` for search (owner-approved, 2026-12-07), and the `unicode-width` table (§5.5).
  Any other dependency needs the owner's approval.
- **`Send`**: the server keeps it behind a mutex across the reader, session and router threads.
- **Hot path** (core rules): no allocation per byte, cell or frame; `feed` never blocks. Work that can be long
  (search, text of a large range) is bounded per call and resumable, so the server can release the lock between
  calls.
- **Memory:** 8-byte-class cells; within the 34.72 MB budget for 10,000 lines at 103 columns, and no more than rio-vt
  (8.7 MB) on the same measure.
- **Written from scratch.** rio-vt and alacritty source may be read to find what to cover, never copied. If a passage
  is ever adapted, it keeps its source's license notice (Apache-2.0 or MIT) in the file.
- **Public repo:** nothing from any employer or private project (core rules).

## 4. Approaches

Decided with the owner on 2026-12-07.

**Where the engine lives**
- **A new crate `crates/jetty-vt` in this workspace (chosen).** Independent of Jetty's crates, publishable later, no
  second repo to run now.
- *A separate project (ADR-0018's `piling`).* Lost: a second repo, CI and release process before there is anything to
  publish.
- *A module inside `jetty-term`.* Lost: the engine would grow Jetty dependencies, and `jetty-term` would mix
  emulation with Jetty policy.

**Where expected results come from**
- **Written from the specs under the ruling principles (chosen).** Each case's expected values are written from the
  sources §6.1 orders, with a citation.
- **Recorded from tmux, as a second opinion only.** A helper runs a case in tmux and prints its screen; it informs a
  hand-written expected value, never replaces it.
- *Recorded from a reference terminal as the oracle.* Lost: it inherits that terminal's quirks.
- *Porting esctest2.* Lost: a Python suite driving a live terminal, and its license was not checked.

**The parser**
- **Jetty's own state machine (chosen)**, after Paul Williams' DEC parser diagram, with bulk paths for printable runs.
  Several gaps sit in the parser itself (8-bit C1, DCS, string limits behind #109), and the bulk paths need control
  of the parser.
- *Reuse `vte`.* Lost: it keeps a dependency on alacritty's project for the part that decides what bytes mean.

**What the engine owns** (§3.1, decided from first principles)
- **Input encoding in the engine (chosen).** The engine encodes keys, paste, focus and mouse against its own current
  modes. No stale copy of the modes in the client can race a mode change; paste sanitizing happens where the
  bracketed-paste mode lives; every input source (a window, the Overview's live preview, a future CLI, plugins) gets
  the same encoding. *Client-side key encoding* (the v1 input plan's D4) lost for those reasons.
- **Search and selection boundaries in the engine (chosen).** Both need the whole scrollback, soft wraps and wide
  characters, which only the engine holds; one implementation serves double-click, keyboard select mode and (v2)
  Ctrl+click paths. *Search in `jetty-term` over extracted text* lost: it copies scrollback into strings under the
  lock. *Word boundaries in the client* lost: the client holds visible rows only, and the rules would exist twice.
- **Shell marks stored with rows (chosen).** Marks must move with their lines through reflow and eviction, and only
  the engine reflows. *Marks kept by Jetty, keyed by line number* lost: every resize would lose them.
- **Positions that survive a resize (chosen).** *Renumbering on every column change* (today's epochs) lost: it
  invalidates selections, search matches and marks whenever a window is resized.

## 5. The engine

### 5.1 Shape

One terminal is one value (call it `Terminal`), created from a configuration:
- size, scrollback cap;
- identity: DA1 attribute codes, DA2 and XTVERSION text (Jetty answers DA1 as `CSI ? 62 ; 22 c`, inventory
  decision 7);
- which reply kinds are on (the host turns off what it has not judged);
- feature switches the host owns: the kitty keyboard protocol (`[keyboard] kitty_protocol`), and later ones.

It has two screens (primary with scrollback, alternate without), each with its own cursor, saved cursor, kitty
keyboard flag stack and modes, as the inventory's engine-behavior rows specify.

### 5.2 Output from the program

- **`feed(bytes, now, sink)`.** Parses bytes and applies them. Everything the host must see goes to `sink` as one
  ordered stream of events, in the byte order of what caused them:
  - **replies** (bytes to write to the PTY), so a reply the host adds in answer to an event lands in order
    (workaround 2 disappears);
  - **title and icon name** (set, reset), already length-limited and truncated, never dropped (#109);
  - **bell**;
  - **OSC 7 cwd**, **OSC 133/633 shell marks** with every option as raw key/value pairs (Jetty checks `jetty=` and
    reads `cmdline_url`), **OSC 7501** payloads and capability queries, **OSC 9, 99, 777** notifications and
    **OSC 9;4** progress, each typed but unvalidated beyond framing;
  - v2 rows add clipboard requests (OSC 52), color queries, hyperlinks.
- **No other side channel.** The engine never calls back into the host during a feed except through `sink`.
- **Unknown or ignored sequences** are consumed to their end and produce nothing (window operations included).

### 5.3 Input to the program

The engine turns host input into the bytes the program receives, against the modes in force at that moment:
- **Keys:** a portable key event (logical key, physical key, text, modifiers, press, repeat or release, and the
  shifted and base-layout keys the kitty protocol reports) becomes legacy, modifyOtherKeys or kitty bytes, following
  DECCKM, DECKPAM, the modifyOtherKeys level and the active kitty flags. Events the current mode does not report
  (a release without kitty flag 2, say) produce nothing.
- **Paste:** text becomes bytes, wrapped in `CSI 200 ~` / `CSI 201 ~` when bracketed paste is on, with any embedded
  paste-end marker and other unsafe controls removed (inventory rows "Bracketed paste" and "Paste sanitizing").
- **Focus:** in or out becomes `CSI I` / `CSI O` when focus reporting is on.
- **Mouse:** an event becomes a report in the current mouse mode and encoding, X10, UTF-8 (1005) and SGR included
  (workaround 6). Whether a mouse event goes to the program or to selection is the client's call (a gesture).

This moves key encoding out of the client: the client sends key events over the wire instead of bytes. The v1 input
plan (kitty keyboard, IME) must change before it lands; IME composition stays in the client, and only committed text
reaches the engine.

### 5.4 Reading state

- **Damage:** rows changed since the last take, plus "cursor or modes changed", so the host never adds the cursor row
  by hand (workaround 5). While a synchronized update is pending, damage accumulates and is reported when it ends.
  A resize keeps a pending synchronized update and its deadline.
- **Rows:** the host reads viewport and history rows as cells that map directly to Jetty's wire format: an empty cell
  is a space, there are no background-only cells or "dim" named colors (workaround 8). Zero-width characters and
  (v2) hyperlinks come through the cell's extras.
- **Cursor and modes:** position, shape (or "unset"), visibility; every mode Jetty's `Modes` carries; the active
  kitty keyboard flags.
- **Positions:** a position names a place in the text, not a row on screen, and survives a resize (workaround 3):
  - a line keeps its identity from the moment it is written until it is evicted, through scrolling into history and
    through reflow on a column change. A selection, search match or mark made before a resize names the same text
    after it;
  - lines are identified by logical line (the rows joined by soft wraps) plus an offset within it, or an equivalent
    scheme the builder picks; numbers are never reused, so a position names its text or nothing, and the epochs of
    today's `LineBase` go away;
  - the two screens number separately; a position says which screen it is on;
  - rows a program edits in place on the live screen (insert or delete lines, a scroll inside a region) may change
    what a live-screen position names, as in any terminal; history is stable. A scroll inside a region pushes lines
    into history only when the region is the whole screen (inventory decision 9), which closes #41's gap;
  - cost the builder must bound: an index from logical lines to rows, and very long single lines (a megabyte with no
    newline) must not make lookups or reflow quadratic.
- **Text:** stream and block text between positions, joining soft wraps; the second cell of a wide character maps to
  the first (workaround 7). Large ranges are produced in bounded chunks.
- **Search:** forward and backward over scrollback and screen with `regex-automata`, matching across soft wraps and
  wide characters, run over the cells without first copying lines into strings. Smart case and literal versus regex
  are parameters. Work per call is bounded and resumable; matches come back as position ranges.
- **Selection boundaries:** the word, logical line and (v2) URL or path span around a position, with the word
  characters as a parameter (a setting). The client draws the selection and asks the server for the span, so
  double-click, keyboard select mode and Ctrl+click share one implementation.
- **Shell marks:** OSC 133/633 marks are stored with their rows (prompt start, input start, output start, command end
  with its exit status) and move with them through reflow and eviction. The engine answers "previous or next prompt
  from here" and "the output range of a command". It also reports each mark as an event (§5.2).
- **Scroll the viewport** by a checked amount (workaround 9).

### 5.5 Storage

- **Cells in the 8-byte class:** a character, a style reference, and flags (wide, wide spacer, soft wrap, a reserved
  protection bit for DECSCA in v3, and a marker for extras).
- **Rows** carry a little metadata beyond their cells: the soft-wrap continuation and the shell-mark kinds that start
  on them.
- **Styles and extras without a 16-bit cap.** A program that emits more than 65,536 distinct styles (long truecolor
  gradients) must keep its colors, and the extras (combining marks, hyperlinks, later image references) must not drop
  entries when a table fills. How (per-row style tables, wider ids, reference counting) is the builder's call,
  measured against the memory budget.
- **Scrollback** is a ring of rows that recycles row buffers; evicting the oldest line costs no allocation.
- **Room for images (v3):** the cell's extras marker and the stable positions are how placements and kitty Unicode
  placeholder cells will attach; nothing in the v1 design may make that need a new cell format.
- **Widths:** Unicode East Asian Width with emoji presentation as wide, the same table as the `unicode-width` crate,
  at a pinned Unicode version that changes only on purpose (inventory decision 15). Depend on the crate pinned exactly,
  or generate the same table: the builder's call. Mode 2027 is v2.

### 5.6 The parser

- A table-driven state machine for ground, escape, CSI, OSC, DCS, and SOS/PM/APC strings, including 8-bit C1 controls
  as the inventory tiers them, and CAN/SUB/ESC aborts as the inventory's C0 rows specify.
- Printable runs (ASCII and valid UTF-8) take a bulk path that writes many cells per call.
- Invalid UTF-8 becomes U+FFFD; the inventory's "UTF-8 decoding" row gives the exact rule.
- String sequences (OSC, DCS, APC) have length limits; past a limit the sequence is consumed and either truncated
  (titles) or dropped (everything else), never mis-parsed.

## 6. Tests

### 6.1 Ruling principles (owner-approved)

Every expected value is a ruling. The builder makes it, records it in the case with its sources and the principle it
used, and each plan ends with its list of rulings for the owner's review before it lands.
1. **xterm is the reference for what programs rely on.** Jetty sets `TERM=xterm-256color`, so programs read xterm's
   terminfo and expect xterm's behavior.
2. **Where xterm deliberately differs from DEC, follow xterm.** Deliberately means documented in ctlseqs, explained in
   a source comment, or chosen by a resource's default. Where they agree, follow them, whatever either engine does.
3. **Where xterm has a limitation or a defect, Jetty may fix it** (it does not reflow; it limits titles). A fix must
   not break what xterm's terminfo promises or what vim, tmux, readline or ncurses rely on.
4. **Where xterm is silent:** the protocol's own spec first (kitty keyboard, OSC 133 semantic prompts, OSC 7501,
   synchronized output); then what modern terminals agree on (kitty, Ghostty, WezTerm, foot, tmux); for behavior only
   Jetty has (damage, positions, search, marks), this design.
5. **Security beats compatibility** (no title reports; clipboard reads off by default; paste sanitizing).

### 6.2 The conformance corpus

- **Data, not code.** Cases are TOML files grouped by inventory family. Each case has:
  - a name, and `covers`: the inventory key or keys it tests;
  - the starting size, and steps: bytes from the program (written with escapes such as `\e`), resizes, host input
    (key events, paste, focus, mouse) and queries (text between positions, search, a selection span, prompt
    navigation);
  - the expected results it cares about, each optional: screen text, scrollback text, chosen cells' attributes,
    cursor position and pending-wrap state, modes, bytes to the program (replies and encoded input), events, query
    results;
  - `sources`, one source per entry (manual section, xterm source file and function, a protocol spec, another
    terminal's source), and `principle`: which of §6.1's principles decided it.
- **One runner, any engine.** `tools/vt-diff` grows into the runner: it already feeds rio-vt and alacritty the same
  bytes. It gains `jetty-vt` as a third engine and the corpus with expected results, and keeps its differential mode
  and fuzzing as a source of leads. No product crate depends on it; it depends on `jetty-vt`. Steps and results an
  engine cannot express (rio-vt has no key encoding) count as "not supported" for that engine, not as a pass.
- **Known failures are recorded per engine.** For rio-vt and alacritty, every case they fail is listed with a reason.
  A bug both engines share must fail on both: that is the proof the case can fail ("show every new check failing
  once"). `jetty-vt` has no known failures among v1 cases at the switch.
- **Coverage is checked.** A test reads the inventory's tables and fails if a v1 row is named by no case's `covers`.
  A row whose home is not the engine is listed in one table in the corpus, with its reason; under §3.1 that list is
  expected to stay empty or nearly so, and adding to it is a reviewed change.
- **tmux as a second opinion.** A `vt-diff` subcommand runs a case in tmux and prints the screen, for writing an
  expected value when the sources are unclear. Not part of the gate.

### 6.3 Inside the crate

- Unit tests per module (parser states, grid operations, storage, encoders, search), written first (TDD).
- `insta` snapshots for text-level screen state where a case is easier to read as a picture.
- `criterion` benches for parse and bulk print, on the Plan B payloads that `vt-diff` already carries, and for search
  over a full scrollback.

## 7. Switching Jetty over

- `jetty-term` keeps its public API where it can; it is rewritten on `jetty-vt`, and the nine workarounds are deleted.
  Input encoding, search, selection spans and positions change the wire protocol (key events instead of bytes, the
  new position type, span and search requests), so the client and server change with it.
- **The switch gate:**
  - every v1 case passes on `jetty-vt`, and every v1 row is covered (or listed with a reason, §6.2);
  - the existing tests of `jetty-term`, the server and the client pass, except those that pinned rio-vt bugs, which
    flip to the correct behavior, and those whose subject moved into the engine, which move with it;
  - speed and memory are no worse than the baseline, on a quiet machine:
    - **baseline:** rio-vt as Jetty builds it at the switch (today 0.5.32 plus the two fixes, from the owner's fork);
    - **engine speed:** `vt-diff bench` gains a `jetty-vt` arm. On every Plan B payload, `jetty-vt` must not be
      "slower" by `scripts/bench-ab.sh`'s rule (median ratio above 1.10 with its minimum above the baseline's
      maximum), after an A/A run sets the noise floor (standards §6);
    - **memory:** `vt-diff mem` gains a `jetty-vt` arm; on the 10,000-line, 103-column measure `jetty-vt` uses no more
      than the baseline, and stays within the 34.72 MB budget;
    - **end to end:** `scripts/bench-ab.sh` (cat and the vtebench cases through the real server) does not read
      "slower".
- After the switch, rio-vt and alacritty remain only in `vt-diff`, as comparison engines. `jetty-term` and the
  product binaries no longer depend on them.
- Issues that change meaning: #113 (closed at the switch: `jetty-vt` reports what Jetty needs, so the second scan
  goes), #108 (the kitty flags and the kitty encoder are in `jetty-vt`), #109 (fixed by truncation), #41 (closed by
  stable positions), #111 (what remains of it is folded into the runner work), and the v1 input plan (§5.3).

## 8. Left to the builder

- The exact public API names and types, within §5.
- The position scheme and storage internals, within §5.4 and §5.5, chosen by measurement.
- The corpus file layout and TOML schema details, within §6.2.
- How the work splits into plans. Expected order: corpus format and runner first (with cases that already fail on
  both engines), then the parser, the grid and core sequences, modes and replies, scrollback, positions and reflow,
  input encoding, search, selection spans and marks, synchronized updates, then the `jetty-term` port, the protocol
  change and the performance gate.
