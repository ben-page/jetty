# 0030. The reference engines live outside the workspace, in `tools/vt-reference`

- Status: Accepted
- Date: 2026-12-10
- Deciders: owner, Claude session
- Amends: [0020](0020-own-vt-engine.md) decision 6
- Number: the next free number when written (0029 was the last on `main`); renumber at land time if another branch claims it.

## Context
ADR-0020 decision 6 kept rio-vt and alacritty_terminal as comparison engines in `vt-diff` after the switch to
`jetty-vt`. `vt-diff` is a workspace member, so `scripts/check.sh` built and tested both engines on every commit (#242):

- `tests/conformance.rs` ran every corpus case on all three engines and held their known failures exact, both ways.
  Every entry named `alacritty` (83) or `rio` (71); none named jetty-vt. A patch release of either engine could break
  the gate with no Jetty change, and every new jetty-vt case had to be triaged on two engines Jetty does not ship.
- `tests/corpus.rs` checked rio-vt against alacritty on the built-in corpus, which says nothing about Jetty.
- The root `Cargo.toml` patched rio-vt to the owner's fork at a fixed rev, and `deny.toml` allowed that git source. If
  the fork became unreachable, a fresh clone could not resolve the workspace.
- rio-vt brought a C++ build (`simdutf`) into every workspace build (#244).

## Decision
1. **Two tools.** `tools/vt-diff` stays in the workspace and in the gate. It holds the case loader, the jetty-vt
   adapter, the comparison, both ratchets, the corpus, the random generators and the measurements, and names no
   foreign engine. Its `known-failures.toml` lists jetty-vt's failures only (none today). `tools/vt-reference` holds
   the rio-vt and alacritty adapters, their supported-feature rule, `verdicts.toml`, the reference engines' known
   failures, the differential commands (`diff`, `fuzz`, `dump`), a three-engine `conformance` and `bench`, and the
   speed and memory gate against rio (`gate`, with `mem` for its child runs). It depends on `vt-diff` by path and
   reaches its runner through `vt_diff::conformance::EngineUnderTest`.
2. **Outside the workspace.** `tools/vt-reference` is in the root `exclude` list (as `spike/` is) and is its own
   workspace root, with its own `Cargo.lock` and `target/`. The root graph holds neither engine and no git source;
   `deny.toml` has no `allow-git`. The tool's lockfile was seeded from the root's, so the engines stay at the judged
   versions: rio-vt 0.5.32 at the fork rev `b054f40`, alacritty_terminal 0.26.0.
3. **Checked by hand.** `scripts/check-vt-reference.sh` runs fmt, clippy (`-D warnings`, all targets) and the tests,
   all `--locked`. The tool copies the root's lint tables; `scripts/tests/repo.test.sh` keeps the copy equal. It is
   never added to `members`, to `scripts/check.sh` or to a root manifest table, and runs no cargo-deny: it never ships.

This amends ADR-0020 decision 6: rio-vt and alacritty_terminal stay as comparison engines, in `tools/vt-reference`,
not in `vt-diff`, and the gate no longer runs them.

## Alternatives considered
- **Keep them in `vt-diff` (ADR-0020 as written).** The gate keeps pinning two foreign engines and the fork.
- **A cargo feature on `vt-diff` that turns the engines on.** The root lockfile and `cargo deny` still resolve the
  fork and the C++ build, and a `--workspace --all-features` run builds them anyway.
- **Run `vt-reference` in the gate.** The fork and both engines are back in every commit.

## Consequences
- **Gains:** the gate depends on jetty-vt alone; a fresh clone resolves the workspace without the fork; the root graph
  loses rio-vt, alacritty_terminal and the C++ build: 16 fewer packages in `Cargo.lock`.
- **Costs:** run by hand, the tool can go stale. A new corpus case that a reference engine fails, or a change to
  `vt-diff`'s API, breaks it unseen until the next run of `scripts/check-vt-reference.sh`. Its criterion baselines
  (`feed/{payload}/rio`) sit in its own `target/`, apart from `vt-diff`'s `feed/{payload}/jetty-vt`.
- **What we now must do:** run `scripts/check-vt-reference.sh` after changing `vt-diff`'s public API or the corpus;
  triage a reference engine's new failure there, not in the gate.
