# 0005. Linux only until the app is in good shape, then Windows, then macOS

- Status: Accepted
- Date: 2026-12-05
- Deciders: owner

## Context
The owner runs Linux (CachyOS, Wayland) and has no Mac to test on.

## Decision
Ship and test on Linux only until the app is in good shape. Windows comes next, then macOS. The code stays portable from day one: cross-platform crates, OS code isolated in `platform`/`pty` behind traits, and no Linux assumptions in `core`, `protocol` or `agents`. CI compiles for Windows and macOS as soon as it's practical.

## Consequences
Windows-specific needs (ConPTY, named pipes, PowerShell integration for cwd) must not be designed out. Revisit the `platform` traits before Windows work starts.
