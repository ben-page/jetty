#!/usr/bin/env bash
# Pre-commit gate: fmt, script tests, clippy, tests, cargo-deny. Runs from the repo root.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
cargo fmt --check
bash scripts/tests/run-all.sh
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo deny check
