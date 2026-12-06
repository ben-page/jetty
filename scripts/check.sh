#!/usr/bin/env bash
# Pre-commit gate: fmt, clippy, tests, cargo-deny. Runs from the repo root.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo deny check
