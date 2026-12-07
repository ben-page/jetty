# 0003. alacritty_terminal for VT emulation

- Status: Superseded by [0018](0018-rio-vt-for-emulation.md)
- Date: 2026-12-05
- Deciders: owner, Claude session

## Context
Writing a correct VT emulator is a large, solved problem.

## Decision
Use the `alacritty_terminal` crate for parsing and grid state. Wrap it in our `term` crate so the rest of the code never depends on its types directly. The wrapper intercepts OSC sequences we care about (7, 133/633, 7501, 9/99/777) before or alongside the parser.

## Alternatives considered
WezTerm's term crates (less standalone), `vt100` (too limited), writing our own (no).

## Consequences
We follow its release cadence, and the wrapper keeps upgrades contained.
