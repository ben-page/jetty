# 0007. Browser-style restore

- Status: Accepted (v1: recently closed; v2: restore after reboot, built as ADR-0034)
- Date: 2026-12-05
- Deciders: owner

## Context
Processes can't survive a reboot. The owner wants restore to work like a browser: remember where things were, not their state.

## Decision
Persist the layout and each terminal's session record (folder plus agent session ID, or folder plus last command). Don't persist scrollback. On restore:
- Agents get a "Resume?" banner that uses the agent's own resume command.
- Commands get a re-run button; nothing runs automatically.
- Remote-persistent commands (ssh+tmux, mosh) reattach.

## Consequences
Needs shell integration for "last command". Each agent adapter must provide a resume command. Session records live on disk (the `persist` crate), independent of the server's lifetime.
