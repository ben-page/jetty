#!/usr/bin/env bash
# Check of tools/vt-reference, run by hand (ADR-0031): fmt, clippy (all targets) and tests. The tool is outside the
# workspace, so scripts/check.sh never builds it; run this after a change to vt-diff's API, the corpus or the tool.
# Runs from the repo root. Every cargo command that resolves dependencies runs `--locked`, so a stale
# tools/vt-reference/Cargo.lock fails here. No cargo-deny: the tool is never shipped (ADR-0031).
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
manifest=tools/vt-reference/Cargo.toml
cargo fmt --manifest-path "$manifest" --check
cargo clippy --locked --manifest-path "$manifest" --all-targets -- -D warnings
cargo test --locked --manifest-path "$manifest"
