# 0008. License: MIT OR Apache-2.0

- Status: Accepted
- Date: 2026-12-05
- Deciders: owner

## Context
The owner first wanted "anyone can use it for any purpose, but nobody can monetize it directly". That's a source-available license (e.g. Apache-2.0 + Commons Clause), not open source. Major terminals are all permissive (Alacritty Apache-2.0; WezTerm, Ghostty, Windows Terminal, Zellij MIT; tmux ISC) or GPL (Kitty, Konsole, iTerm2). None restricts commercial use, and in practice nobody monetizes a terminal by reselling its code.

## Decision
Dual license, **MIT OR Apache-2.0**, at the user's option. This is the Rust ecosystem convention (Rust, egui, wgpu, serde). Files: `LICENSE-MIT`, `LICENSE-APACHE`. Every crate sets `license = "MIT OR Apache-2.0"` (inherited from `[workspace.package]`). Unless a contributor states otherwise, contributions are dual-licensed the same way (inbound = outbound), as stated in the README/CONTRIBUTING.

## Alternatives considered
- Apache-2.0 + Commons Clause: matched the original intent, but it isn't open source, keeps it out of distro repos, puts contributors off, and its wording is vague.
- PolyForm Shield: blocks even free competing forks. PolyForm Noncommercial: blocks use at work.
- GPL-3.0: keeps forks open, but limits library choices and complicates plugin licensing.
- MIT alone: no explicit patent grant. Apache alone: incompatible with GPL-2.0-only projects. Dual licensing covers both.

## Consequences
- Dependencies must be permissive. `deny.toml` enforces an allowlist; copyleft dependencies (GPL/LGPL/AGPL) aren't allowed, and MPL or font licenses are allowed only as per-crate exceptions with a reason.
- Bundled assets that are not crates, such as fonts, may use a permissive asset licence like SIL OFL 1.1. `cargo deny` never sees them, so each ships unmodified under `assets/`, with its licence file beside it: Inter Regular and Medium live in `assets/fonts/`, with `assets/fonts/OFL.txt`. Any other asset licence needs a new decision.
- Don't copy code from GPL projects (e.g. COSMIC Terminal, Kitty).
- Third-party notices are kept in distributed builds (Apache NOTICE files, MIT copyright lines).
- Anyone, including commercial users, may sell or rebrand it. The owner accepted this.
