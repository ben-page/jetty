# 0020. Jetty's own VT engine

- Status: Accepted (2026-12-07); decision 6 (where the comparison engines live) amended by 0030
- Date: 2026-12-07
- Deciders: owner, Claude session
- Supersedes: [0018](0018-rio-vt-for-emulation.md)

## Context
ADR-0018 put `rio-vt` behind `jetty-term` and kept writing an engine from scratch as the most expensive alternative.
Running on it showed the cost of depending on another project's engine:
- Two core bugs (raphamorim/rio#2151, #2152) are fixed upstream but not released, so Jetty builds rio-vt from the
  owner's fork to carry the fixes.
- `jetty-term` carries nine workarounds for things an engine should do: a second OSC scan, reply reordering and
  filtering, absolute line numbers rebuilt from an eviction count (with the gap in #41), damage and
  synchronized-update patches, mouse encoding, text extraction, and cell translation for the wire.
- Reading rio-vt, alacritty_terminal and xterm side by side for the
  [inventory](../superpowers/specs/2026-12-07-vt-engine-inventory.md) found bugs both engines share (ED 1, LNM,
  SGR 21, RIS and the palette), so neither engine can define correct behavior.

Jetty has not had a v1 release, and v1 to v3 need more from the engine: typed shell-integration and status events,
stable line numbers, search, hyperlinks, images.

## Decision
1. **Jetty writes its own engine, `jetty-vt`,** in `crates/jetty-vt`, from scratch. It depends on no Jetty crate;
   `jetty-term` adapts it. Design:
   [`2026-12-07-jetty-vt-engine-design.md`](../superpowers/specs/2026-12-07-jetty-vt-engine-design.md).
2. **The engine owns everything defined by the terminal's state or protocol;** the host owns policy and presentation,
   passing policy in as parameters. So the engine also encodes input (keys, paste, focus, mouse), searches scrollback
   (with `regex-automata`), finds selection spans, stores shell marks with their rows, and gives positions that
   survive a resize. Key encoding moves out of the client, and the client sends key events.
3. **What it must do is the inventory,** tiered v1, v2, v3 and won't by the owner. rio-vt, alacritty_terminal and
   xterm were read only to find what to cover.
4. **Expected behavior is ruled by the design's principles, never by rio-vt or alacritty:** xterm is the reference
   for what programs rely on (Jetty sets `TERM=xterm-256color`); where xterm deliberately differs from DEC, xterm
   wins; an xterm limitation or defect may be fixed if nothing xterm's terminfo promises breaks; where xterm is
   silent, the protocol's own spec, then what modern terminals agree on; security beats compatibility. The builder
   rules and records sources and principle in each case; the owner reviews each plan's rulings before it lands.
5. **Jetty switches in one change** when every v1 row is covered by a passing case and speed and memory are no worse
   than rio-vt as Jetty builds it. Until then Jetty stays on rio-vt 0.5.32 with the fork's two fixes.
6. **rio-vt and alacritty_terminal stay as comparison engines in `vt-diff`** after the switch, a source of leads for
   new cases.

## Alternatives considered
- **Stay on rio-vt, upstream first (ADR-0018).** Every fix waits on one maintainer's release, and the workarounds stay.
- **Fork rio-vt (`piling`).** Cheaper at first, but Jetty would own an engine it did not design, with the 16-bit style
  and extras caps, the event type mixed with Rio-app actions, and the workarounds' causes still in place.
- **Return to alacritty_terminal.** It misses the memory budget (24-byte cells) and has the same shared bugs.

## Consequences
- **Gains:** fixes ship with Jetty; engine APIs fit Jetty (one ordered event stream, stable line numbers, text access);
  `jetty-term` shrinks to policy and adaptation.
- **Costs:** Jetty owns a parser and grid for good: their bugs, their performance, and keeping up with new terminal
  extensions. The corpus must be written by hand from the specs. The wire protocol changes (key events, positions,
  search and span requests), and the v1 input plan's client-side encoder is replaced.
- **What we now must do:** build `jetty-vt` and the corpus (plans under `docs/superpowers/plans/`); the standards'
  workspace layout (§1.2) names `jetty-vt` and `jetty-term`'s new role at the switch; close or re-scope the issues
  the design doc lists.
