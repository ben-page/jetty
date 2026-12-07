# 0017. Quiet-machine gates run through one owner-run command

- Status: Accepted (2026-12-07)
- Date: 2026-12-07
- Deciders: owner, Claude session

## Context
ADR-0013 and standards §3 required every plan that touches the hot crates to pass the latency gate before merge. The three windowed gates (throughput, idle and memory, latency) need a quiet machine, a graphical Wayland session and an owner who keeps hands off, so plans skipped them:
- `docs/superpowers/plans/2026-12-06-v1-fixes-and-hardening.md` landed before its latency run, by the owner's choice.
- `docs/superpowers/plans/2026-12-06-v1-shell-integration-and-profiles.md` records "Latency gate: NOT RUN".
- `docs/superpowers/plans/2026-12-06-v1-windows-scratch-palette.md` records the latency gate as NOT MEASURED.

Spec: `docs/superpowers/specs/2026-12-06-release-gate-design.md`.

## Decision
The quiet-machine gates run through one owner-run command, `scripts/release-gate.sh`: in each performance plan's closing session (owner decision 3413de2, standards §6) and before every release. Feature plans run `scripts/check.sh` only. Performance plans judge individual changes with `scripts/bench-ab.sh`, a headless A/B that agents can run: "slower" is a B/A median above 1.10 with B's min above A's max, "faster" a median below 0.90 with B's max below A's min, anything else "no measurable change"; a verdict needs an A/A run (`scripts/bench-ab.sh HEAD`) first, and an A/A run that reads "slower" or "faster" means the machine is too noisy.

## Alternatives considered
- **B. `scripts/land.sh` runs the headless A/B when hot crates change.** Rejected: it adds minutes to every landing, and under the load seen in practice the comparison is noisy enough to make the landing gate flaky.
- **C. Rules only: rewrite §3 and list the three scripts in a checklist.** Rejected: three setups, three environment checks and three result files collected by hand every release.

## Consequences
- A latency regression from a feature plan is found by the next performance plan or release, and located by running `release-gate.sh` from the checkout of an older commit. That works for commits that contain `scripts/release-gate.sh`; older commits need the individual gate scripts.
- ADR-0013's "plans … must pass the gate before merge" is superseded; the probe stays the latency gate.
- Each release leaves a record in `docs/releases/<version>.md` ([releasing](../rules/process/releasing.md)).
