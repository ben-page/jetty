# Releasing

Read when: preparing a release, or running the windowed gates.

## The windowed gates

- **What each gate measures and its bar: the product spec §6.** `release-gate.sh`'s summary thresholds must match
  it; a change to a bar changes both in one commit.
- **The owner runs `scripts/release-gate.sh`; an agent never starts it.** It opens windows and types into them. Its
  header is the reference for refusals, outcomes, exit codes and the run folder.
- **An agent may prepare (`build_release_apps` in `scripts/bench-common.sh`: `cargo build --release --locked -p <app>`
  for each app alone) and record the results.** Why: one build of several packages unifies features and links other
  binaries than the gate runs.
- **A gate run records every variable the caller set, and refuses test seams outside a test run.** `env.txt` and the
  summary's first line name the knobs set (`CASES=scrolling` shows); the header lists the seams.
- **A release is a commit on `main`.** The script runs on any clean commit, so the owner can also bisect a regression
  by running it from a worktree of an older commit that contains `scripts/release-gate.sh`; it measures the checkout it
  lives in. Commits before it need the individual gate scripts.

## Owner steps

1. Bump the version first: set `[workspace.package] version` and the internal `[workspace.dependencies]` entries'
   `version` in the root `Cargo.toml` (every member inherits it), run `cargo update --workspace` to refresh
   `Cargo.lock`, and land it. The locked gate fails a bump that forgot the lockfile.
2. Choose the commit on `main` and the version to tag it with. The tree is clean.
3. Run `scripts/check-ignored.sh` (the GPU and D-Bus tests the gate skips); a red set blocks the release.
4. Run `scripts/bench-setup.sh` once (again after a pin in `scripts/bench-common.sh` changes): the gate refuses
   reference tools that are missing or off the pins.
5. Stop other work, including other agent sessions' builds; set the governor to `performance`; unlock the screen. The
   script holds a screen-lock inhibitor; if neither `kde-inhibit` nor `systemd-inhibit` exists, turn off automatic
   screen locking and blanking for the run. Approve the latency probe's screen-share dialog once beforehand with a
   separate `LATENCY_TARGET=jetty REFRESH_HZ=<Hz> scripts/perf-latency.sh` run, so it doesn't appear mid-run.
6. Run `REFRESH_HZ=<monitor Hz> scripts/release-gate.sh` and keep hands off until it finishes.
7. Pass (exit 0): record the summary in the release record, tag the commit and push the tag.
8. A gate failed (exit 1): file an issue for each failed gate (the summary names the numbers); don't tag.
9. Anything else (refused, preflight refused, build failed, a gate reported an unfit environment, cancelled): fix what
   stderr or the summary names and rerun; don't tag. The script header lists the exit codes.
10. In every case, restore the governor.

## The release record

- **Write `docs/releases/<version>.md`, named for the tag chosen in step 2, holding the run folder's `summary.txt` and
  `env.txt`. Land it with `scripts/land.sh`** (docs-only, so the code gate is skipped).
- **Record the release's `PROTO_VERSION` in `crates/jetty-protocol/src/lib.rs`'s version list (ADR-0029).** Why: from
  v1.1 each client also speaks the previous release's version, so the next release must know which one that is. Bound:
  `lib.rs` is not docs-only, so `scripts/land.sh` runs the code gate on the change that records it.
