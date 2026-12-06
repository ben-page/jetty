#!/usr/bin/env bash
# Create a sibling worktree for a new piece of work: <parent of primary clone>/jetty-<name> on branch plan/<name>,
# branched from local main. Prints the worktree's absolute path as the last line.
# Usage: scripts/new-worktree.sh <name>     (name: lowercase letters, digits, hyphens)
set -euo pipefail
name="${1:-}"
[[ "$name" =~ ^[a-z0-9][a-z0-9-]*$ ]] || { echo "usage: $0 <name> (lowercase letters, digits, hyphens)" >&2; exit 2; }
common="$(cd "$(git rev-parse --git-common-dir)" && pwd)"
primary="$(dirname "$common")"
path="$(dirname "$primary")/jetty-$name"
[ -e "$path" ] && { echo "new-worktree: $path already exists" >&2; exit 3; }
if git -C "$primary" show-ref --verify --quiet "refs/heads/plan/$name"; then
  echo "new-worktree: branch plan/$name already exists" >&2; exit 3
fi
git -C "$primary" worktree add -q "$path" -b "plan/$name" main
echo "$path"
