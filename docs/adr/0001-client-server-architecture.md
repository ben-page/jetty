# 0001. Separate background server and GUI client

- Status: Accepted
- Date: 2026-12-05
- Deciders: owner, Claude session

## Context
Terminals (especially running agents) must keep running when windows close, and through GUI crashes and upgrades (spec §2, §4.1).

## Decision
A per-user background **server** owns the PTYs, terminal state (`alacritty_terminal`), the workspace model, agent and context state, and persistence. **GUI clients** are viewers that talk to it over a local socket (named pipe on Windows) using the `protocol` crate. Opening the app starts the server if it isn't running. The server exits when it has no live terminals and no clients.

## Alternatives considered
- A single process that hides to the tray: a crash or update kills every agent, and moving to a split later means a rewrite.
- tmux control mode, dtach or shpool as the backend: Unix only.
- Embedding Zellij (0.46 library): it renders screens to ANSI for its clients, which isn't suitable for a GUI, and would tie us to its model.

## Consequences
- The protocol (screen updates, flow control, versioning) is the hardest part of v1.
- A server upgrade doesn't hand over live PTYs. The client detects the old server and offers a restart (spec §5.3).
- The v2 CLI comes almost free: it's another client.
