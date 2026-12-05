#!/usr/bin/env bash
# Install scripts/hooks/* into the repository's shared hooks directory, so every worktree is covered
# (a worktree whose branch predates the hooks still gets them). Re-run after a hook changes.
set -euo pipefail
src="$(cd "$(dirname "${BASH_SOURCE[0]}")/hooks" && pwd)"
dst="$(cd "$(git rev-parse --git-common-dir)" && pwd)/hooks"
mkdir -p "$dst"
for h in "$src"/*; do install -m 0755 "$h" "$dst/$(basename "$h")"; echo "installed $(basename "$h")"; done
