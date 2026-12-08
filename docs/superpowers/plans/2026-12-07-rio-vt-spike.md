# rio-vt spike: results

Issue #75, the first step of the ADR-0003 revisit (#57). Throwaway harness: `spike/vt-eval` (removed from the tree after the spike; in git at `ba43231`; its own Cargo
workspace; not built by `scripts/check.sh`). No Jetty product code changed.

**Question:** can `rio-vt` replace `alacritty_terminal` behind `jetty-term`, or should a separate engine (`piling`)
be written?

## Method

- Versions: `rio-vt` 0.5.32 (`default-features = false`), `alacritty_terminal` 0.26.0.
- **Differential test** (`vt-eval diff`, `vt-eval fuzz SEED N`): the same byte stream goes to both engines; the
  snapshots compare every line of scrollback and screen (text including zero-width characters, fg, bg, attributes,
  wide/spacer/wrap flags) and the cursor. Normalized before comparing, because neither draws them differently:
  rio's empty cell (`\0`) versus alacritty's space; alacritty's `\t` cell; named colors 0–15 versus the same
  indexed colors; on a blank cell, fg and fg-only attributes (bold, italic, dim, hidden). rio runs with grapheme
  clustering (mode 2027) off, since alacritty has none; rio defaults it on.
- Corpus: 42 targeted cases (cursor motion, scroll regions, insert/delete, erase, alt screen, tabs, origin mode,
  save/restore, insert mode, autowrap, SGR forms, wide and combining characters, ZWJ and VS16 emoji, reflow on
  resize, more than 65,536 distinct styles, the Plan B bench payloads). Fuzz: random well-formed streams on small
  grids with resizes; each failing stream is shrunk to a minimal reproducer.
- **Speed** (`vt-eval bench`): best of 7 rounds per ~1 MiB payload after a warm-up pass fills scrollback, 103x28,
  10,000 lines of scrollback. Payloads from `crates/jetty-term/benches/pipeline.rs`, plus a unicode one.
- **Memory** (`vt-eval mem`): RSS growth after 200,000 numbered lines at 103x28 with 10,000 lines of scrollback,
  one process per engine.
- Environment: `performance` governor, load average 2.2 (not a quiet machine).

## Results

### Correctness

Targeted corpus: **42 cases, 39 the same, 3 different**:

| Case | Finding | Verdict |
|---|---|---|
| `styles_over_65536` | rio interns styles with a `u16` id; past 65,536 live styles new cells fall back to the default style, so colors are lost | **rio bug** (truecolor images, gradients, lolcat-style output) |
| `reflow_narrow_then_wide` | after a reflow, alacritty drops a trailing space that spilled onto its own row; rio keeps the row | policy difference, harmless |
| `zwj_family_mode2027` | rio honours mode 2027 (one two-cell cluster); alacritty has no mode 2027 | expected |

With mode 2027 on (rio's default), ZWJ and VS16 emoji also differ: rio gives them their cluster width, alacritty
the wcwidth sum. Programs that assume wcwidth (readline, most TUIs) then disagree with rio about the cursor until
they opt into mode 2027; Jetty would turn the default off (`set_grapheme_clustering(false)`).

Fuzz, seed 1: **5,000 streams, 3,368 the same, 1,632 different** (first difference: attrs 433, color 325, cursor
173, size 401, text 300). Minimal reproducers, judged against xterm:

| Reproducer | alacritty | rio | Verdict |
|---|---|---|---|
| `abc ESC[?6h` | cursor homes (0,0) | cursor stays (0,3) | **rio bug**: setting DECOM must home the cursor (VT100, xterm); several size and cursor differences after resize follow from it |
| `ESC[7m ESC[0M`, `ESC[4m … \r\n` (scroll), `ESC[9m … \n` | new blank lines carry bg only | new blank lines keep inverse, underline or strike | **rio bug**, visible (inverse or underlined bars) |
| `ESC[48;2;…m … ESC[1T`, scroll-region scrolls | new blank lines take the current bg (BCE) | default bg | **rio bug**, visible; xterm applies BCE |
| `0123456789␠␠\r\n` then narrow resize | trailing spaces dropped in reflow | kept, one more history line | policy difference, harmless |
| wide character at the last column after alt screen + resize, insert mode + wide characters | | | not triaged |

Fuzz coverage is limited to the generator's tokens: no OSC, DCS, APC, mouse or keyboard modes, and no recordings of
real programs (vim, htop, Claude Code). NOT MEASURED.

### Speed (MiB/s, two runs)

| Payload | alacritty | rio | rio / alacritty |
|---|---|---|---|
| scrolling (`y\r\n`) | 185.5, 189.4 | 172.2, 181.2 | 0.93, 0.96 |
| scrolling_fullscreen | 166.5, 166.6 | 1401.0, 1322.0 | 8.41, 7.94 |
| dense_cells | 330.0, 302.4 | 367.4, 364.9 | 1.11, 1.21 |
| text (80-column lines) | 147.3, 161.6 | 1298.1, 1284.9 | 8.81, 7.95 |
| unicode | 258.3, 276.3 | 609.3, 612.0 | 2.36, 2.22 |

The bench payloads give identical grids in both engines (the `bench_*` corpus cases are the same), so the speed is
not skipped work. The plain-text gain matches rio's SIMD UTF-8 and ASCII fast paths (`simd_utf8.rs`).

### Memory

10,000 lines of scrollback at 103 columns: **alacritty ~24.8 MB, rio ~8.7 MB** (two runs each, within 0.1 MB).
rio's cell is 8 bytes (`size_of::<Square>() == 8`) with styles interned per grid; alacritty's is 24.

### Fit with Jetty

- **Threads:** `Crosswords<VoidListener>` is `Send` (compile-time check in `vt-eval`), so it can sit behind
  Jetty's emulator lock as `Term` does.
- **OSC handled inside the parser:** OSC 133 (prompt marks per row, `CommandFinished { exit_status, duration }`),
  OSC 7501 (`ProgramStatus`), OSC 9;4 (`ProgressReport`), OSC 7 and 9;9 (`CurrentDirectoryChanged`), OSC 9 and 777
  (`DesktopNotification`), OSC 8 hyperlinks. Jetty's second byte scan (`osc.rs`) could mostly go. OSC 633 not
  found (`grep 633`).
- **Line identity:** the grid keeps `total_lines_scrolled`, a stable absolute row space (used for image anchors);
  Jetty's sentinel-selection line tracking (`lines.rs`) could be rebuilt on it. Not tried.
- **Images:** sixel, iTerm2 and kitty graphics, delivered as `RioEvent::UpdateGraphics`.
- **Kitty keyboard modes:** tracked (`keyboard_mode` in `crosswords/mod.rs`); encoding stays Jetty's (#58).
- **Damage:** per-line damage (`TerminalDamage`, `mark_line_damaged`).
- **API shape:** `RioEvent` mixes terminal events with Rio-app actions (`CreateNativeTab`, `ToggleQuake`,
  `UpdateFontSize`, …); the core is extracted from an app, not designed as a library. Docs cover 57% of items.
- **Integration cost into `jetty-term`** (snapshot and encode through the style table, damage mapping, the OSC
  events replacing `osc.rs`): NOT MEASURED.

### Supply chain

- License: crate says MIT, but 17 of 44 source files carry headers saying they were taken from Alacritty under
  Apache-2.0 (the whole grid: `grid/{mod,row,storage,resize}.rs`, plus selection, search, sixel, graphics), and the
  crate ships no license text. Jetty already carries Apache-2.0 obligations for `alacritty_terminal`; the labelling
  is an upstream issue to raise.
- `cargo deny --config ../../deny.toml check licenses bans sources`: **bans ok, licenses ok, sources ok**
  (duplicates are from having both engines in one tree).
- `unsafe`: in `simd_utf8.rs`, `simd_base64.rs`, the kitty graphics file path checks (libc `fcntl`, Windows drive
  type) and `clipboard.rs` (feature-gated). The README's "all `unsafe` lives in librio" is not accurate.
- Maintenance: Rio (7,805 stars, 360 open issues, MIT) is one maintainer's project: 4,354 commits by the author, the
  next contributor 17; 84 of the 91 commits since 2026-09-07 are the author's. Very active, bus factor one.

## Recommendation

`rio-vt` is far ahead of `alacritty_terminal` where Jetty is weakest (plain-text throughput ~8x, scrollback memory
~2.8x smaller), already parses the OSC sequences Jetty scans for by hand, has images, and is `Send`. Against it: real
correctness bugs in core VT behavior found in one fuzz session, an app-shaped API, and a single maintainer.

Options for the owner:

1. **Depend on upstream `rio-vt` behind `jetty-term`**, report the bugs with the reproducers above and contribute
   fixes; pin the version; keep the differential harness as a regression gate. Cheapest; the wrapper keeps a later
   fork cheap. Risk: fixes depend on one maintainer's review.
2. **Start `piling` as a fork of `rio-vt`**: own the engine from day one with rio's head start (8-byte cells, SIMD
   paths, images, OSC handling); fix the bugs, remove the app events, shape the API for Jetty. Licensing: the
   Alacritty-derived files stay Apache-2.0 with their notices, the rest MIT.
3. **Write `piling` from scratch**, borrowing from both (Apache-2.0 and MIT). Most work; nothing measured here
   says it beats option 2.

Recommended: **option 1 now, with option 2 as the planned escape hatch**: if the bugs are not fixed upstream in a
reasonable time or the API blocks Jetty's needs, fork into `piling` behind the same wrapper. Adopting needs a new
ADR superseding ADR-0003 and a plan for the `jetty-term` port.
