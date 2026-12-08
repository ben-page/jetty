# 0018. rio-vt for VT emulation

- Status: Superseded by [0020](0020-own-vt-engine.md)
- Date: 2026-12-07
- Deciders: owner, Claude session
- Supersedes: [0003](0003-alacritty-terminal-for-emulation.md)

## Context
ADR-0003 put `alacritty_terminal` behind `jetty-term`. Issue #57 listed the triggers for revisiting that. Two of them have fired:
- **Scrollback memory.** Plan B's memory budget for 10,000 lines at 103 columns is 34.72 MB. The v0 spike measured 44 MB, and alacritty stores 24 bytes per cell.
- **Wrapper cost.** The `jetty-term` wrapper took 15.1% to 24.5% of reader-thread time in Plan B's baseline. Part of that is a second byte scan for OSC sequences alacritty never reports (`osc.rs`). The rest is line tracking done through a sentinel selection (`lines.rs`), because alacritty keeps no count of lines scrolled into history.

The rio-vt spike (#75, results in `docs/superpowers/plans/2026-12-07-rio-vt-spike.md`) compared `rio-vt` 0.5.32 with `alacritty_terminal` 0.26 by feeding both the same byte streams. Results:
- **Speed:** about 8x faster on plain text and full-screen scrolling, 2.2–2.4x on unicode, 1.1–1.2x on dense cells, and 0.93–0.96x on scrolling short lines.
- **Memory:** 8.7 MB against 24.8 MB for 10,000 lines at 103 columns. Cells are 8 bytes, with styles stored once per grid in a style table.
- **Absolute line numbers:** the grid keeps a count of lines evicted from scrollback (`lines_evicted`). Added to `history_size`, it gives an absolute line number.
- **Wider support:** it parses OSC 7, 133, 7501, 9;4, 9 and 777, and OSC 8 hyperlinks. It has sixel, kitty and iTerm2 images, and grapheme clustering (mode 2027).
- **Threads:** `Crosswords` is `Send`.
- **Supply chain:** `cargo deny` accepts it.

The spike also found two bugs in core VT behavior. Each was checked against the DEC manuals, xterm, and at least one other independent terminal, not only against alacritty:
- **Origin mode.** Setting or resetting origin mode (DECOM) must home the cursor; rio-vt leaves it in place. Reported as raphamorim/rio#2151, fix in PR #2153.
- **Blank lines.** Blank lines from scrolling, inserting or deleting lines, or clearing the screen keep the current inverse, underline or strikethrough attribute. They should take only the current background color. Reported as raphamorim/rio#2152, fix in PR #2154.

## Decision
1. **Use `rio-vt` from crates.io for parsing and grid state, behind `jetty-term`.**
   - Turn off its default features. Images (#56) turn on `graphics` when that work starts.
   - Pin an exact version (`=`) and upgrade on purpose.
   - Keep `jetty-term`'s public API: no other crate names a `rio-vt` type, so a later fork or replacement changes only `jetty-term`.
2. **Mode 2027 stays off until a program asks for it** (`set_grapheme_clustering(false)`). Readline and most TUIs assume wcwidth widths, and would disagree with a terminal that clusters by default.
3. **Keep Jetty's own scan for OSC 7 and OSC 133/633.** rio-vt drops what Jetty needs:
   - the `jetty=` nonce that authenticates shell marks;
   - OSC 633 and its `E` command line;
   - kitty's `cmdline_url`.
   rio-vt also refuses OSC 7 from remote hosts, where Jetty ignores the host. Other OSC sequences come from rio-vt's events.
4. **Upstream first, fork as the fallback.**
   - Report rio-vt bugs upstream with minimal reproducers and fixes.
   - If a fix Jetty needs isn't released upstream in reasonable time, or the API blocks Jetty, fork into a separate project (`piling`) behind the same wrapper.
   - Fork files taken from Alacritty keep their Apache-2.0 notices; the rest is MIT.
5. **The switch waits for the two fixes.** Jetty switches to `rio-vt` with a release that contains the origin-mode and blank-line fixes (#2153, #2154). If no such release is out by 2027-01-04, the owner chooses one of:
   - fork now;
   - switch with the two bugs as recorded known regressions;
   - keep waiting.

   *Owner decision, 2026-12-07:* switch now on 0.5.32 with the two bugs as known regressions (raphamorim/rio#2151, #2152; two ignored `jetty-term` tests pin them). Move to a 0.5.32 build with both fixes from the owner's fork, then to the upstream release that contains them.

   *Done the same day:* Jetty uses `rio-vt` from the fork **`github.com/ben-page/rio`, branch `jetty/rio-vt-0.5.32-fixes`**: the `v0.5.32` tag plus #2153 and #2154, backported unchanged. It enters through the workspace `[patch.crates-io]` at a pinned `rev`, and `deny.toml` allows that one git repository (`allow-git`). It is a patch branch, not the `piling` fork of decision 4: Jetty carries no other changes, and the patch and the `allow-git` entry go when an upstream release contains both fixes (#112). The files taken from Alacritty keep their Apache-2.0 headers.
6. **Keep the differential harness as a regression check.** It feeds the same bytes to `rio-vt` and `alacritty_terminal` and compares the grids.
   - A difference is a lead, not a verdict. Before either side is called a bug, it is judged against the DEC manuals (VT100, VT510), xterm, and at least one other independent terminal (tmux, kitty or Ghostty).
   - The spike showed why: on reset of origin mode alacritty is the one that's wrong.

## Alternatives considered
- **Keep `alacritty_terminal`.** It misses the memory budget, and the wrapper cost stays: the second OSC scan, and line tracking through the sentinel selection, with its known limits. It has no image support (its `vte` parser ignores DCS and APC).
- **Fork `rio-vt` into `piling` now.** That means owning an engine from day one, before upstream has had a chance to take fixes. It remains the fallback, and the wrapper keeps it cheap.
- **Write `piling` from scratch**, borrowing from both projects (Apache-2.0 and MIT). Nothing measured says it would beat a fork, and it is the most work.
- **WezTerm's term crates, `vt100`.** Rejected in ADR-0003 for the same reasons: WezTerm's crates are less standalone, and `vt100` is too limited.

## Consequences
- **Gains:**
  - The scrollback memory budget becomes reachable. The performance wave measures it.
  - Plain-text throughput rises.
  - Line tracking can count lines instead of following a sentinel.
  - Images, hyperlinks, progress reports and grapheme clustering become `jetty-term` work rather than parser work.
- **Known limits of `rio-vt` 0.5.32, which Jetty accepts:**
  - Styles are interned per grid with a `u16` id. Past 65,536 live styles, new cells fall back to the default style, so long truecolor gradients can lose their colors. A spike corpus case shows this.
  - The extras table (combining marks, hyperlinks) probably has a similar `u16` cap: NOT MEASURED.
  - `RioEvent` mixes terminal events with Rio-app actions, so `jetty-term` must filter it.
  - The crate is labelled MIT, but its grid, selection, search and image files carry Alacritty's Apache-2.0 headers. Jetty already meets Apache-2.0 obligations for `alacritty_terminal`. The labelling is upstream's to fix.
  - One maintainer wrote almost all of it, so the bus factor is one.
  - Until an upstream release has the origin-mode and blank-line fixes, Jetty builds `rio-vt` from the fork branch of decision 5 (a git dependency and a `cargo deny` exception).
  - Titles over 255 bytes or with invalid UTF-8 are dropped (#109).
  - Benchmark figures for the port: NOT MEASURED (the load average stayed above the plan's 1.0 bar).
- **What we now must do:**
  - Port `jetty-term`. The plan is `docs/superpowers/plans/2026-12-07-jetty-term-rio-vt-port.md`.
  - Track the upstream PRs.
  - Judge every difference the harness reports, and record each verdict where the harness reads it.
  - The standards' workspace layout (§1.2) and the design spec's emulator lines name `rio-vt` (done with the port).
