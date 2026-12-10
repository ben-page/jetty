# 0024. Licences of bundled assets such as fonts

- Status: Accepted
- Date: 2026-12-08
- Deciders: owner, Claude session

## Context
ADR-0008 sets the licence of Jetty's own code and has `deny.toml` police the licences of crate dependencies. Jetty also bundles files that are not crates: the Inter Regular and Medium fonts in `assets/fonts/`, under the SIL Open Font License 1.1 (the UI refresh's chrome: `docs/superpowers/plans/2026-12-08-ui-refresh-1-chrome.md` and piece 1, Font, of `docs/superpowers/specs/2026-12-08-ui-refresh-design.md`). `cargo deny` never sees them, and ADR-0008 does not say which licences such assets may use.

## Decision
- A bundled asset that is not a crate, such as a font, may use a permissive asset licence like SIL OFL 1.1.
- Each asset ships unmodified, with its licence file beside it.
- Bundled assets are listed here:
  - Inter Regular and Medium, `assets/fonts/`, SIL OFL 1.1, licence in `assets/fonts/OFL.txt`.
  - Liberation Mono Regular 2.1.5, `crates/jetty-render/testdata/fonts/`, SIL OFL 1.1, licence in `crates/jetty-render/testdata/fonts/OFL.txt`; for tests only, never shipped.
- Any other asset licence, or a modified asset, needs a new decision.

This adds a case ADR-0008 does not cover. It does not supersede it.

## Alternatives considered
- Amend ADR-0008: accepted ADRs are not edited beyond their status line.

## Consequences
- Adding a font or other asset means adding its licence file beside it and a line to this list.
- Nothing checks this mechanically; review does.
