# 0010. Project name: Jetty

- Status: Accepted
- Date: 2026-12-05
- Deciders: owner

## Context
The project needed a name before production crates, binaries and on-disk paths existed (standards §8). The owner wanted a name that suggests a terminal (like Ghostty and Kitty, which end in "tty", or Konsole).

## Decision
The project is named **Jetty**.
- A jetty is a pier where boats tie up: agents dock here while they work.
- "Jet" suggests speed.
- It ends in "tty".

The name is used as follows:
- crate prefix `jetty-` (for example `jetty-core`, `jetty-server`);
- client binary `jetty`, server binary `jetty-server`;
- app id `jetty`, giving `$XDG_CONFIG_HOME/jetty/`, `$XDG_STATE_HOME/jetty/` and `$XDG_RUNTIME_DIR/jetty/`;
- UI text "Jetty"; window title `"<workspace name> | Jetty"`, or "Jetty" while the window shows no workspace (taskbar previews tell windows apart by it).

## Alternatives considered
Vigil, Ostra, Quince, Orchard, Pult and others (see the conversation of 2026-12-05). "roost", "atrium" and "mezzanine" were excluded because competing agent terminals already use them.

## Consequences
- **Known namesake:** Eclipse Jetty, a Java web server (Eclipse Foundation). Searches for "jetty" will be shared with it, and some distributions ship `jetty` packages. A trademark check was **deferred by the owner until release.**
- Revisit this name before any public release.
