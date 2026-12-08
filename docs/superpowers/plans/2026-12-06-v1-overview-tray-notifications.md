# V1 Overview, Tray and Notifications Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [x]`) syntax for tracking.

**Goal:** An Overview (inbox and session manager) that opens as an overlay in any window: every workspace and terminal
with its status, filter by state, a live preview you can type into, row actions, detached workspaces and Recently
closed. A tray icon with a needs-you count and the owner's menu. Desktop notifications for status changes and for
programs' own notification escape codes, which focus the right window and tab when clicked. Everything stays reachable
without a tray.

**Architecture:**
- **The Overview is an overlay inside a window** (owner decision 2), drawn over the pane area without changing pane
  geometry. The window subscribes to a server-built `OverviewView` while the overlay is open and streams one extra
  terminal for the preview. With no window open, a window opens straight into the Overview and attaches **no
  workspace** until the user picks one (fork F1).
- **Selecting a terminal shown in another window raises that window:** the requesting window obtains an xdg-activation
  token for its own surface with the click or key serial; the server passes it to the target window, which activates
  its surface with it; with no token the target requests attention (decisions 2 and 4).
- **A headless tray helper process** (`jetty-tray`, decision 1), started by the server, owns the StatusNotifierItem
  and the freedesktop notifications. It connects as `AttachTo::Tray`, decides what to notify (pure policy in a new
  `jetty-tray` library), forwards programs' OSC 9/99/777 notifications, and spawns windows with the desktop's
  activation token.
- **Our own minimal D-Bus client** (decision 3), a new library crate `jetty-dbus` linked only by the tray helper:
  address parsing, SASL EXTERNAL, the wire format, calls with reply matching, signals, exported objects, a reader
  thread. Threads only (ADR-0011). On top: Notifications, StatusNotifierItem and `com.canonical.dbusmenu`.

**Tech Stack:** Rust 1.100 (edition 2024); eframe/egui/egui-wgpu 0.38; postcard 1; crossbeam-channel 0.5; `rand` 0.9
(already a workspace dependency) for the decoder's randomized tests. The Wayland activator uses `wayland-client` 0.31,
`wayland-backend` 0.3, `wayland-protocols` 0.32 and `raw-window-handle` 0.6, already in `Cargo.lock` through winit.
No ksni, no zbus, no notify-rust; no new license.

**Spec:** `docs/superpowers/specs/2026-12-04-agent-terminal-design.md` §7.6 (Overview, tray, notifications), §7.4
(status states), §7.7 (context sub-groups), §7.9 (notification rules setting), §7.1 (right-click menus on Overview
rows; everything by mouse and keyboard). Issues: #16 (with the owner's tray-menu and notification requirements of
2026-12-06), the notification-rules item of #48. Binding: `docs/engineering/standards.md`, ADR-0001, ADR-0002,
ADR-0006, ADR-0011, ADR-0012, ADR-0014. Reference product (ideas only, our own code): Zellij's desktop terminal (0.46+,
MIT, `github.com/zellij-org/zellij`): `zellij-terminal/src/app/desktop/{dbus,notifier,tray}/`,
`src/app/desktop/services.rs`, `src/window/wayland_activation.rs`, `src/window/platform/wayland.rs`; docs
`https://zellij.dev/documentation/inbox.html`.

## Owner decisions — approved

The owner decided on 2026-12-07. Each item is decided; Task 0 still verifies the facts each rests on, and a fact that
turns out false reopens that item (stop and ask).

1. **The tray helper (was D1): approved.** A small headless `jetty-tray` owns the tray and notifications; the server
   starts it after the first window attaches, it lives as long as the server, and the server restarts a helper that
   disconnects without saying goodbye, at most 3 times per 10 minutes. With no window open the icon, its menu and
   notifications keep working.
2. **The Overview (was D2): changed.** Not its own process: an overlay inside the window it is opened from, at no extra
   process. From the tray (or anywhere) with no window open, a new window opens straight into the Overview. No pop-out
   window in v1. Selecting a terminal shown in **another** window activates that window: the requesting window obtains
   an xdg-activation token (its own surface plus the click or key serial), the server passes it to the target window,
   which calls `xdg_activation_v1.activate`; no token → `request_user_attention`. Typing into the preview and row
   actions stay. The server-side `OverviewView` stays; the window subscribes to it.
3. **D-Bus (was D3): changed.** No ksni, zbus or notify-rust. Our own minimal D-Bus client: session-bus address
   parsing, SASL EXTERNAL, message encode/decode, method calls with reply matching, signals, `AddMatch`,
   `RequestName`, `NameHasOwner`, a reader thread, threads only. On top: freedesktop Notifications (`Notify`,
   `CloseNotification`, `GetCapabilities`; signals `ActivationToken`, `ActionInvoked`, `NotificationClosed`) and
   StatusNotifierItem + `com.canonical.dbusmenu` (including `ProvideXdgActivationToken`), registering with the watcher
   and re-registering on `NameOwnerChanged`. Testing is mandatory: randomized (property/fuzz-style) tests on the
   decoder, a fake bus for every notifier and tray test, ignored tests against a real `dbus-daemon`. No `deny.toml`
   exception.
4. **Wayland activation (was D5): approved.** xdg-activation with the desktop's token, fallback to attention; used for
   notification clicks, tray activation and Overview cross-window raises.
5. **Notifications: changed.** (a) Each event is its own notification: they **stack** (no replacing). All of a
   terminal's notifications are withdrawn when someone looks at it or it ends. (b) Programs' own notification escape
   codes (OSC 9, OSC 99 in the parts that map to freedesktop, OSC 777;notify) are forwarded as desktop notifications
   under the same visibility and mute rules, with their own setting. The agent plan owns their parsing in `jetty-term`
   and exposes a structured event (`TerminalNotification`); this plan delivers it to the tray helper and forwards it.
6. **Tray menu:** #16's items (workspaces and their terminals with jump, Open Overview, New Window, Close All… with a
   confirmation listing what ends) plus Clear All Notifications, Pause Notifications (for 1 hour / until tomorrow) and
   Hide Icon (until next launch / permanently, through the setting). About 3 s after start, a service check: if no
   StatusNotifierWatcher or no notification service owns its name, the user is told once what to install (the GNOME
   AppIndicator extension; waybar, mako or dunst on tiling window managers), never repeatedly.
7. **D6–D10 approved as recommended** (D7 adjusted by item 5). D11 approved. D8: Ctrl+Shift+O approved. **No F-key
   defaults anywhere** (they break mc and htop).
8. **Memory:** the Overview costs no process. The helper's memory is an issue for the performance wave (Task 16).

Also decided (2026-12-07): features first, so this plan's only gate is `scripts/check.sh`; menus are arranged by noun
(Terminal, Tab, Workspace, Window, View, Help) and their chord letters come from the polish plan; "Open Overview" goes
in the Window menu.

### The approved recommendations, as this plan uses them

- **D4 (layout), adjusted for decision 3:** `crates/jetty-dbus` (the D-Bus client and the Notifications/SNI/dbusmenu
  protocol code; nothing OS-specific beyond a Unix socket, no `unsafe`), `crates/jetty-tray` (the helper's decisions
  and service loop, depends on `jetty-dbus`), `apps/tray` (binary `jetty-tray`). The Wayland activator is a
  `wayland-activation` feature module of `jetty-platform` (the only crate allowed `unsafe`). The server links none of
  them (checked with `cargo tree`).
- **D6:** Seen is the agent plan's (clears Done, Failed and New output, never Needs you). **Mute**: no notifications
  (status or program) and left out of the tray count; its status still shows. **Watch**: notifies on every change
  into a state other than Idle, whatever the per-state switches say; still quiet while someone looks (unless
  `when = "always"`). One server-held `Attention { Normal, Muted, Watched }` per terminal, not persisted.
- **D7 as adjusted:** defaults `needs_you`, `failed`, `done`, `program` on; `gone_quiet`, `working`, `new_output` off;
  `when = "unfocused"`. Status notifications fire on transitions observed after the helper's first view (none at
  start; a change made while someone looks never fires later). Every event is its own notification; a terminal's
  notifications are all withdrawn when someone looks at it or it ends. A program notification and the Needs-you it
  raises (agent plan D11) give one notification, not two (Task 10).
- **D8:** Ctrl+Shift+O opens or closes the Overview.
- **D9:** the count as an overlay pixmap (digits 1–9, then "9+"), plus SNI status `NeedsAttention` and the tooltip.
- **D10:** Close All… from the tray opens the Overview with the confirmation listing every terminal by workspace.
- **D11:** #42 is not folded in. The Overview is an overlay (no pane reflow). The one notice this plan can add to a
  terminal window is the once-only desktop-services hint (fork F3).

## Forks (approved as recommended, 2026-12-07)

The owner approved F1 (a workspace-less window for the Overview), F3 (a once-ever notice plus a standing Overview
line) and the agent plan's D17 flood guard on 2026-12-07, so this plan's own fallback guard in Task 5 is not needed.
F4 (seeded generators on `rand`) stays within the standards and is the plan's call.

- **F1. A window opened for the Overview with no window open.** *Recommended:* it attaches **no workspace**
  (`AttachTo::Overview`) and shows only the Overview. Choosing a detached workspace or one of its terminals attaches
  that workspace **into this window** (`ClientMsg::AttachWorkspace`); choosing a terminal shown in another window
  raises that window and closes this empty one; New Window from it attaches a new workspace in place; closing the
  overlay closes the window. Never a stray window or shell. Cost: a workspace-less window state in `ClientApp` (its
  `ws` is already `Option<WorkspaceView>`, `crates/jetty-ui/src/app.rs:346`) and in the router (handled like the tray,
  as a connection without a workspace, until it attaches; Task 4), one more message. *Alternative:* attach as a normal
  launch does (`AttachTo::Default`: the most recently detached workspace, else a new one with a shell) and open the
  overlay on top. No new state, but opening a different detached workspace then leaves that window behind.
- **(F2 resolved, no decision needed.)** The refreshed agent plan already exposes the structured event this plan
  consumes (see "Depends on unlanded plans"); this plan never touches `jetty-term`.
- **F3. Where the once-only desktop-services hint appears.** *Recommended:* the helper remembers, in a small state file
  `$XDG_STATE_HOME/jetty/tray-hints` (one word per line, no serde), which hint it has given (tray host missing,
  notification service missing), so each is told **once ever**: as a `Notice` in the most recently focused window (or
  the next window that attaches), plus a standing line in the Overview while the service is missing. Cost: that one
  notice reflows the panes once until #42 is fixed. *Alternative:* the Overview line only (never a notice); users who
  never open the Overview are never told.
- **F4. Randomized decoder tests without a new dependency.** *Recommended:* seeded generators on the existing `rand`
  0.9 (round-trip random values of random signatures; mutate and truncate valid messages; decode never panics or
  allocates past the caps), run by `cargo test`. *Alternative:* `proptest` (shrinking, a new dev-dependency) or a
  `cargo fuzz` target (nightly, outside `scripts/check.sh`).

Smaller calls this plan makes itself (each cheap to change): the tray helper honours `JETTY_TRAY=0` (inherited from the
client that starts the server) so tests and private test environments register no icon on the real bus; "Open in New
Window" on a terminal moves its **tab** (moving one split pane is #14's terminal move); an only tab's "Open in New
Window" is "Open"; the preview never sends `Resize`, `Scroll` or `Mouse` (it would change the real terminal under its
window); the preview draws at the window's font size, clipped, keeping the cursor row in view (no second glyph atlas);
"until tomorrow" means the next local midnight; notification urgency is `normal` except a program's own urgency (OSC 99 `u`); the tray menu shows at most 20 workspaces and 30 terminals each, then "More in the Overview…".

## Depends on unlanded plans (interfaces re-verified in Task 0)

Written against plans that had not landed on 2026-12-07 (main `fccc12f`). Names below are planned interfaces, not
facts; Task 0 records every difference as a ruling.

- **Agent subsystem** (`docs/superpowers/plans/2026-12-06-v1-agent-subsystem.md`, #15; the refreshed copy is in
  `/home/ben-page/Solutions/jetty-v1-agents-refresh`). Used: `jetty_core::Status` (`Idle, NewOutput, Working,
  GoneQuiet, Done, Failed, NeedsYou`) and `loudest`; the router's `StatusBoard` (`router/status.rs`: `status(t)`,
  `message(t)`); `StatusInput::{Visible(bool), Seen, Notification(..)}`; `jetty_protocol::{StatusView, AgentView,
  TerminalView}`, `TabView.status`, `WorkspaceView.terminals`; `ClientMsg::MarkSeen { term }`;
  `jetty_ui::status::{marker, seen_to_send}`; its D11 (BEL and OSC 9/99/777 raise Needs you only with a non-shell
  foreground and no OSC 7501 record). **Program notifications, its "Interface for the Overview plan" bullet (consumed
  by exactly these names):** `jetty_core::notify::{TerminalNotification, NotifySource, Urgency}` (`source`, `title:
  Option<String>` ≤ 256 chars, `body` ≤ 2048 chars, `urgency: Option<Urgency>`, control characters stripped; an
  optional `occasion` for OSC 99 `o=` has been requested), `TermEvent::Notification(TerminalNotification)` (the only
  OSC 9/99/777 parser, mapping OSC 99 keys `i`, `d`, `p`, `e`, `u`), and `ServerMsg::TerminalNotification(
  NotificationView)` with `NotificationView { term, source: NotifySourceView, title, body, urgency:
  Option<UrgencyView> }`, which its router sends to the window holding the terminal. Its D17 (pending the owner): at
  most 10 notifications per terminal per 10 s are forwarded. It builds no Overview, tray or desktop notifications.
- **Git context and workspaces** (`docs/superpowers/plans/2026-12-06-v1-git-context-and-workspaces.md`, #14). Used: a
  per-terminal context (repo, worktree, branch) the server knows; its workspace messages (create, rename, move a
  terminal to a workspace). **Not landed when this plan runs:** the Overview lists terminals flat in tab order,
  `OverviewTerminal` has no context field (that plan appends it under its own bump), and "Move to Workspace…" is not
  offered. Nothing here reimplements its messages.

## Files by task

| Task | Creates | Modifies (⚠ = likely overlap with a parallel plan) |
|---|---|---|
| 0 | none (findings go in the Rulings ledger) | — |
| 1 | `crates/jetty-core/src/lifecycle/overview.rs` | `crates/jetty-core/src/{model.rs ⚠, lifecycle.rs ⚠, lib.rs ⚠}` |
| 2 | `crates/jetty-config/src/notifications.rs` | `crates/jetty-config/src/{settings.rs ⚠, keys.rs ⚠, write.rs, lib.rs}`, `crates/jetty-ui/src/palette.rs ⚠` (one label arm) |
| 3 | none | `crates/jetty-protocol/{src/messages.rs ⚠, src/caps.rs ⚠, src/lib.rs ⚠, tests/golden.rs ⚠, tests/external_construction.rs}` |
| 4 | `crates/jetty-server/src/router/observers.rs`, `crates/jetty-server/src/overview_view.rs`, `crates/jetty-server/tests/overview.rs` | `crates/jetty-server/src/{router.rs ⚠, router/commands.rs ⚠, client.rs, lib.rs}`, `crates/jetty-server/tests/common/mod.rs ⚠` |
| 5 | none | `crates/jetty-server/src/{router/observers.rs, router.rs ⚠, router/commands.rs ⚠}`, `crates/jetty-server/tests/overview.rs` |
| 6 | `crates/jetty-server/src/helper.rs` | `crates/jetty-server/src/{lib.rs, router.rs ⚠}`, `apps/server/src/main.rs ⚠`, `crates/jetty-server/tests/{overview.rs, common/mod.rs ⚠}` |
| 7 | `crates/jetty-dbus/{Cargo.toml, src/lib.rs, src/address.rs, src/auth.rs, src/wire.rs, src/value.rs, src/message.rs}` | root `Cargo.toml` |
| 8 | `crates/jetty-dbus/src/{conn.rs, bus.rs, object.rs, testing.rs}`, `crates/jetty-dbus/tests/real_daemon.rs` | `crates/jetty-dbus/{Cargo.toml, src/lib.rs}` |
| 9 | `crates/jetty-dbus/src/{notifications.rs, sni.rs, dbusmenu.rs}` | `crates/jetty-dbus/{src/lib.rs, tests/real_daemon.rs}` |
| 10 | `crates/jetty-tray/{Cargo.toml, src/lib.rs, src/policy.rs, src/menu.rs, src/badge.rs}` | root `Cargo.toml` |
| 11 | `crates/jetty-tray/src/{service.rs, conn.rs, launch.rs, services_check.rs, hints.rs}`, `apps/tray/{Cargo.toml, src/main.rs}`, `crates/jetty-platform/src/localtime.rs` | `crates/jetty-tray/src/lib.rs`, `crates/jetty-platform/{Cargo.toml, src/lib.rs}`, `scripts/install-desktop.sh` |
| 12 | `crates/jetty-platform/src/activation.rs` | `crates/jetty-platform/{Cargo.toml, src/lib.rs}` |
| 13 | `crates/jetty-ui/src/overview/{mod.rs, model.rs, actions.rs}`, snapshots under `crates/jetty-ui/src/overview/snapshots/` | `crates/jetty-ui/{src/lib.rs, Cargo.toml (dev-dep insta)}` |
| 14 | `crates/jetty-ui/src/overview/{overlay.rs, list.rs, preview.rs, dialogs.rs}`, `crates/jetty-ui/src/app/overview.rs` | `crates/jetty-ui/src/{lib.rs, app.rs ⚠, app/session.rs ⚠, app/view.rs ⚠}` |
| 15 | `crates/jetty-ui/src/app/raise.rs` | `crates/jetty-ui/{Cargo.toml, src/app.rs ⚠, src/app/session.rs ⚠, src/app/windows.rs, src/app/overview.rs, src/menus.rs ⚠}`, the module holding `Command` dispatch (`app/commands.rs` or its split, #50 ⚠), `apps/client/src/main.rs ⚠` |
| 16 | `docs/adr/NNNN-overview-tray-and-notifications.md`, `docs/user/notifications-and-tray.md` | `docs/engineering/standards.md` (§1.2 layout), `docs/superpowers/specs/2026-12-04-agent-terminal-design.md` (§7.6 notes), this plan (results, rulings) |

## Global Constraints

- **Standards in full** (`docs/engineering/standards.md`): `jetty-core` pure; `thiserror` in libraries, `anyhow` only
  in `apps/*`, `tools/*` and tests; no `unwrap`/`expect` outside tests except documented invariants; rustdoc on public
  items; `#[non_exhaustive]` on new public protocol and config types; serde only in `protocol`, `config` and
  `persist`; Conventional Commits scoped by crate; stage by path.
- **Gate:** `bash scripts/check.sh` before every commit, and nothing else (features first; performance is a later
  wave): no benchmarks, latency probe or windowed perf runs. The ignored real-`dbus-daemon` tests are run explicitly
  where a task says so.
- **Standing design rules:** nothing blocks a PTY read loop or the render loop; no per-cell or per-frame allocation on
  hot paths. The router builds the `OverviewView` at most once per loop iteration, only when something changed and a
  subscriber exists. The overlay rebuilds its rows when the view, filter or collapse state changes, not per frame.
  Token requests are asynchronous (polled per frame up to `TOKEN_WAIT`, `crates/jetty-ui/src/app/windows.rs:19`).
- **ADR-0011:** no async runtime anywhere in this plan. `jetty-dbus` uses threads and channels. The server links
  neither `jetty-dbus` nor `jetty-tray` (Tasks 9 and 11 check with `cargo tree`).
- **Vocabulary (ADR-0006):** window, workspace, tab, terminal, session, context. UI copy: "Overview", "Needs you",
  "Failed", "Done", "Working", "Gone quiet", "New output", "Mark Seen", "Mute", "Watch", "Recently Closed",
  "Detached", "Close All…", "Clear All Notifications", "Pause Notifications", "Hide Icon". The scratch terminal is
  labelled `scratch`.
- **Menus are arranged by noun** (Terminal, Tab, Workspace, Window, View, Help). "Open Overview" goes in **Window**.
  Every entry is added through `crates/jetty-ui/src/menus.rs`'s existing `item`/`menu_button` structure; the polish
  plan derives keyboard chord letters from labels, so this plan invents no mnemonic scheme. The tray menu is dbusmenu
  and separate.
- **No F-key defaults** in anything this plan adds (owner decision 7).
- **Wire evolution (ADR-0012):** all wire changes land in Task 3 under **one** `PROTO_VERSION` bump: main's value + 1
  at landing (5 at `fccc12f`). Append only; golden bytes regenerated in the same commit.
- **Connections without a workspace** (the tray, and a window opened for the Overview before it attaches one) never
  count for `Model::should_exit` (`crates/jetty-core/src/lifecycle.rs:611`, called at
  `crates/jetty-server/src/router.rs:190` with `self.clients.len()`).
- **Security (standards §1.5):** a connection may type only into terminals it shows (its workspace, or the one it
  previews). Activation tokens are capped (`MAX_ACTIVATION_TOKEN = 256` bytes, printable ASCII `0x21..=0x7e`) on the
  wire and before any Wayland or D-Bus use. D-Bus input is untrusted: every length, depth and count is capped before
  an allocation (Task 7). Notification text is plain: control characters removed, `&`, `<`, `>` escaped (servers with
  `body-markup` parse HTML), each part capped.
- **Terminal content is never logged** above `trace`, and never put in a notification beyond the title, the state
  label, a program's own notification text or OSC 7501 message (both sanitised by the agent plan) and the workspace
  name.
- **UI code goes in new modules** (#50 splits `crates/jetty-ui/src/app/commands.rs`); Task 0 re-reads the layout.
- **No GUI launched from an agent session.** GUI checks are the owner's (Task 16's by-hand list).
- **ADR numbers** are taken at merge time. **Parallel execution:** never base work on another plan's unlanded branch;
  rebase before Task 16 and re-read every ⚠ file that changed on `main`.

## Pre-flight (Task 0 runs it)

Checked at `fccc12f`; re-check, they may have moved:
- `AttachTo` is `#[non_exhaustive]` and says "the switcher, the Overview" append variants
  (`crates/jetty-protocol/src/messages.rs:370-387`); `PROTO_VERSION` is 5 (`crates/jetty-protocol/src/lib.rs:37`).
- The router keeps one `Client` per window with one `workspace` (`router.rs:71-83`), limits commands to that
  workspace's terminals (`router/commands.rs:13-20`, `owned`; `guarded` at `:26-52`), publishes visibility in
  `refresh` (`router.rs:484-533`), and coalesces `Workspace`, `ClosedSessions` and `ForegroundBusy` in `LatestSlot`
  (`crates/jetty-server/src/client.rs:169-174`).
- `Model` has no workspace iterator and no `detached` accessor (`lifecycle.rs:52-59`); it has
  `move_tab_to_new_workspace` (`lifecycle/windows.rs:11`), `move_tab_to_workspace` (`:36`), `attach_window_to`
  (`:72`), `attach_window_to_new` (`:84`), `reopen_closed(ws, session, rerun)` (`lifecycle.rs:442`), `quit_all`
  (`:416`), `focus` (`:567`), `select_tab` (`:584`), `rename_tab(ws, tab, title)` (`:519`), `close_tab` (`:324`),
  `close_terminal` (`:314`).
- Windows are spawned through the injected `OpenWindow` with `WindowTarget::{Workspace, NewWorkspace}`
  (`crates/jetty-ui/src/app.rs:71-95`), waiting up to `TOKEN_WAIT` for a token (`app/windows.rs:19,120-135`);
  `apps/client/src/main.rs` builds the command line in `window_command`.
- winit 0.30.13 on Wayland: `focus_window` is empty (`winit-0.30.13/src/platform_impl/linux/wayland/window/mod.rs:629`);
  an outside token is used only at creation (`:176-179`); `request_activation_token` sets the surface but no input
  serial (`:546-560`); `request_user_attention` asks for its own serial-less token (`:520-543`). eframe exposes raw
  handles (`eframe-0.38.0/src/epi.rs:797,806`); `wayland-backend` 0.3.17 has `Backend::from_foreign_display`
  (`src/sys/mod.rs:102`).
- `assets/icons/jetty-symbolic.svg` exists and `scripts/install-desktop.sh` installs it as
  `symbolic/apps/jetty-symbolic.svg`; no PNG export of it, so the SNI pixmap fallback uses
  `assets/icons/hicolor/{22x22,24x24,32x32}/apps/jetty.png`.
- `jetty_config::write_setting(path, &SettingChange)` (`crates/jetty-config/src/write.rs:35`) with
  `SettingChange::{TabStyle, FontSize}` (`:16-21`); `jetty_config::watch` (`watch.rs:34`);
  `jetty_platform::own_euid()` (`crates/jetty-platform/src/socket.rs:166`) for SASL EXTERNAL.
- The Quit and End Everything dialog lists nothing (`crates/jetty-ui/src/app/commands.rs:739-746`).
- `default_bindings` (`crates/jetty-config/src/keys.rs:171-197`) has no Ctrl+Shift+O. It binds F12 to the scratch
  terminal (`:194`, the windows plan): outside this plan, but reported to the owner (decision 7) in Task 16.

---

### Task 0: Pre-flight (no commit)

**Files:** none. Findings go into the Rulings ledger (written in Task 16's commit).

- [x] **Step 1: Landed state.** `git log main --oneline -30`. Record `PROTO_VERSION`, the last `ClientMsg`,
  `ServerMsg` and `AttachTo` variants, and which of the agent, git-context, fixes, polish and #50 work has landed.
  Re-check every claim in Pre-flight; a moved line is a note, a missing symbol a ruling.
- [x] **Step 2: Agent plan interfaces.** Find each name in "Depends on → Agent subsystem" with `grep -rn` in
  `crates/`. Record: whether `MarkSeen` is limited to owned terminals (Task 5 widens it); where
  `StatusInput::Visible` is published (Task 4 adds previews); the one place a status change is noticed (Task 4 hooks
  the dirty flag there). **Notifications: the agent plan owns OSC 9/99/777 and BEL parsing in `jetty-term`; this plan
  never parses them and only delivers the agent plan's event.** Confirm the landed names match the "Interface for the
  Overview plan" names under "Depends on" exactly (`TerminalNotification`, `NotifySource`, `Urgency`,
  `TermEvent::Notification`, `ServerMsg::TerminalNotification`, `NotificationView`, `UrgencyView`), whether `occasion`
  landed, whether D17's guard landed and where in `term_events` it sits (Task 5 fans out after it). A name that differs
  is a ruling; nothing here changes `jetty-term`. If the agent plan has not landed, **stop**: this plan needs status
  and notifications on the wire.
- [x] **Step 3: Git plan interfaces.** Landed: record the context type and where the server holds it, and the exact
  names of its workspace messages. Not landed: record "flat Overview, no Move to Workspace".
- [x] **Step 4: UI layout.** `wc -l crates/jetty-ui/src/app/*.rs crates/jetty-server/src/router.rs
  crates/jetty-core/src/lifecycle.rs`; where `Command` dispatch, dialogs and `quit_all_dialog` live (#50); the noun
  menus in `menus.rs` as landed (polish plan) and where Window's items go.
- [x] **Step 5: Shortcut.** Ctrl+Shift+O unbound on main and in the defaults of Windows Terminal, Konsole and Claude
  Code; a clash reopens only the chord.
- [x] **Step 6: Protocols.** Read the D-Bus specification (wire format, alignment, header fields, SASL, `Hello`, the
  maximum message and array sizes), the freedesktop Notifications spec (1.2+: `ActivationToken` ordering relative to
  `ActionInvoked`; capabilities `actions`, `body-markup`), the KDE StatusNotifierItem spec (properties, `NewIcon`,
  `NewStatus`, `NewToolTip`, `NewOverlayIcon`, `ProvideXdgActivationToken`), `com.canonical.dbusmenu` (`GetLayout`,
  `GetGroupProperties`, `Event`, `AboutToShow`, `LayoutUpdated`), and `xdg-activation-v1`. Read Zellij's files named
  under **Spec** for ideas (MIT; no code copied); record useful design points (watcher re-registration, token
  handling, service checks) as notes.
- [x] **Step 7: Wayland.** Confirm the winit facts in Pre-flight, and that the lock's `wayland-backend` is built with
  `client_system` (directly or through `dlopen`), which `from_foreign_display` needs. If not, decision 4 falls back to
  attention only: stop and ask.
- [x] **Step 8: Real bus.** `which dbus-daemon` (needed for the ignored tests); note the owner's notification server
  and tray host (Plasma) for Task 16.

### Task 1: Core — attention, reveal, reopen into a new workspace, enumeration

**Files:** create `crates/jetty-core/src/lifecycle/overview.rs` (child module of `lifecycle`); modify
`crates/jetty-core/src/model.rs`, `lifecycle.rs` (`mod overview;`), `lib.rs` (re-export `Attention`).

**Interfaces (Produces):**
```rust
// model.rs
pub enum Attention { #[default] Normal, Muted, Watched }   // Clone, Copy, Debug, Default, PartialEq, Eq
pub struct TerminalInfo { /* existing */ pub attention: Attention }
// lifecycle/overview.rs
impl Model {
    pub fn workspaces(&self) -> impl Iterator<Item = &Workspace>;          // id order
    pub fn detached(&self) -> &[WorkspaceId];                               // most recently detached last
    pub fn workspace_of(&self, t: TerminalId) -> Option<WorkspaceId>;       // tab or scratch terminal
    pub fn workspace_of_tab(&self, tab: TabId) -> Option<WorkspaceId>;
    pub fn set_attention(&mut self, t: TerminalId, a: Attention) -> Vec<Effect>;   // WorkspaceChanged, or nothing
    /// Selects `t`'s tab and focuses it, or shows the scratch terminal if `t` is the scratch. None if unknown/exited.
    pub fn reveal(&mut self, t: TerminalId) -> Option<(WorkspaceId, Vec<Effect>)>;
    /// Reopens a Recently closed session as the only tab of a new detached workspace. None if unknown.
    pub fn reopen_closed_detached(&mut self, session: SessionId, rerun: bool, now_unix: u64)
        -> Option<(WorkspaceId, Vec<Effect>)>;
}
```

- [x] **Step 1: Failing tests** in `overview.rs` (state built as `lifecycle/windows.rs` tests build it, with
  `test_support::{w, spawned, first_terminal}`):
  - `workspaces_iterate_in_id_order_and_detached_follows_detach_order`: attach w1, w2, w3; detach w3 then w1:
    `detached() == [ws3, ws1]`; `workspaces()` yields ws1, ws2, ws3.
  - `workspace_of_finds_tab_and_scratch_terminals`: a split pane, a second tab's terminal and the scratch terminal map
    to their workspace; unknown → `None`.
  - `set_attention_changes_once`: `Muted` → `[WorkspaceChanged(ws)]`; again → `[]`; unknown → `[]`; new terminals
    start `Normal`.
  - `reveal_selects_the_tab_and_focuses_the_split_pane`: tab 0 active; revealing the right pane of a split in tab 2
    gives `active_tab == 2`, that tab's `focused` the pane, effects with `WorkspaceChanged(ws)`.
  - `reveal_shows_a_hidden_scratch`: `shown` becomes true; `active_tab` unchanged.
  - `reveal_in_a_detached_workspace_changes_the_model_only`: `shown_in` stays `None`; a later `attach_window_to` shows
    the revealed tab active.
  - `reopen_closed_detached_makes_a_detached_workspace`: one tab with the record's cwd, the record gone, effects with
    `PersistRecentlyClosed`; with `rerun` and a last command, `TypeAtFirstPrompt`. Unknown session: `None`, no change.
- [x] **Step 2:** `cargo test -p jetty-core overview` → FAIL to compile.
- [x] **Step 3:** Implement. `reveal` reuses `select_tab` and `focus`; `reopen_closed_detached` uses the private
  `create_workspace(None, Some(now))` then `reopen_closed`.
- [x] **Step 4:** `cargo test -p jetty-core`; record "Passed: N, Failed: 0".
- [x] **Step 5:** Commit `feat(jetty-core): attention, reveal and reopening into a new workspace`.

### Task 2: Config — notification rules, tray switch, the Overview action

**Files:** create `crates/jetty-config/src/notifications.rs`; modify `settings.rs` (two appended `Settings` fields,
`deny_unknown_fields` kept), `keys.rs`, `write.rs` (`SettingChange::TrayEnabled(bool)`), `lib.rs`,
`crates/jetty-ui/src/palette.rs` (the label arm).

**Interfaces (Produces):**
```rust
pub struct NotificationSettings {   // [notifications]; serde(default, deny_unknown_fields); non_exhaustive
    pub enabled: bool,              // true
    pub when: NotifyWhen,           // Unfocused
    pub needs_you: bool, pub failed: bool, pub done: bool,            // true, true, true
    pub gone_quiet: bool, pub working: bool, pub new_output: bool,    // false, false, false
    pub program: bool,              // true: forward programs' OSC 9/99/777 notifications
}
pub enum NotifyWhen { #[default] Unfocused, Always }   // snake_case
pub struct TraySettings { pub enabled: bool }          // [tray], default true
// Settings gains `notifications`, `tray`. keys.rs: OpenOverview => "open_overview", "Open or close the Overview.",
// default ctrl+shift+o. write.rs: SettingChange::TrayEnabled(bool) writes `tray.enabled`.
```

- [x] **Step 1: Failing tests:** `notification_defaults` (the values above; `tray.enabled`);
  `notifications_parse_and_reject_unknown_keys` (`when = "always"`, `program = false` parse; `seen = true` is a
  `ConfigError` naming `seen`; `when = "never"` errors); `open_overview_is_bound_to_ctrl_shift_o`;
  `write_tray_enabled_keeps_the_rest_of_the_file` (following the existing `write.rs` tests: comments preserved).
- [x] **Step 2:** `cargo test -p jetty-config` → FAIL.
- [x] **Step 3:** Implement; add `Action::OpenOverview => "Open Overview"` to `palette.rs`'s `action_label` so the tree
  builds (dispatch arrives in Task 15).
- [x] **Step 4:** `bash scripts/check.sh`; record counts.
- [x] **Step 5:** Commit `feat(jetty-config): notification rules, tray switch and the open_overview action`.

### Task 3: Protocol — the Overview view, workspace-less attaches, raise (one `PROTO_VERSION` bump)

**Files:** modify `crates/jetty-protocol/src/messages.rs`, `caps.rs`, `lib.rs` (re-exports, `PROTO_VERSION` doc
list), `tests/golden.rs`, `tests/external_construction.rs`.

**Interfaces (Produces;** new types `#[non_exhaustive]`, `Default` where a struct, appended per ADR-0012**):**
```rust
pub enum AttachTo { /* existing */ Overview, Tray }            // Overview: a window with no workspace yet (F1)
pub enum OverviewRequest { #[default] Show, ConfirmQuitAll }
pub enum AttentionView { #[default] Normal, Muted, Watched }
pub struct DesktopServicesView { pub checked: bool, pub tray_host: bool, pub notification_service: bool }
pub struct OverviewView { pub workspaces: Vec<OverviewWorkspace>, pub desktop: DesktopServicesView }
pub struct OverviewWorkspace {
    pub id: WorkspaceId, pub name: String,
    pub window: Option<WindowId>, pub detached_at_unix: Option<u64>,
    pub active_tab: u32, pub tabs: Vec<OverviewTab>,
    pub scratch_terminal: Option<OverviewTerminal>,
}
pub struct OverviewTab { pub id: TabId, pub title: String, pub status: StatusView, pub terminals: Vec<OverviewTerminal> }
pub struct OverviewTerminal {
    pub id: TerminalId, pub title: String, pub cwd: Option<String>,
    pub status: StatusView, pub status_msg: Option<String>, pub agent: Option<AgentView>,
    pub attention: AttentionView,
    pub looking: bool,   // shown in a focused window's active tab, or previewed in a focused window's open Overview
    pub busy: bool,      // foreground process is not the shell
    // + `context` from the git plan only if it has landed (Task 0 Step 3)
}
// ClientMsg, appended:
SubscribeOverview { on: bool },
Preview { term: Option<TerminalId> },
Reveal { term: TerminalId, activation_token: Option<String> },
SetAttention { term: TerminalId, attention: AttentionView },
WindowFocused { focused: bool },
ShowOverview { activation_token: Option<String>, request: OverviewRequest },
AttachWorkspace { to: AttachTo },                 // from a workspace-less window only: Workspace(id) or NewWorkspace
DesktopServices { tray_host: bool, notification_service: bool, hint: Option<String> },   // from the tray only
// ServerMsg, appended:
Overview(OverviewView),
Raise { activation_token: Option<String> },
OpenOverview { request: OverviewRequest },        // no window to show it in: the requester spawns `jetty --overview`
OverviewRequest(OverviewRequest),                  // open the overlay (with this request) in this window
// (program notifications reuse the agent plan's ServerMsg::TerminalNotification(NotificationView); nothing new here)
// caps.rs:
pub const MAX_ACTIVATION_TOKEN: usize = 256;
pub const MAX_OVERVIEW_TERMINALS: usize = 4096;
```

- [x] **Step 1: Failing tests.**
  - `golden.rs`: `proto_version_is_N` (main + 1). Pinned bytes written from postcard's varint layout (never pasted
    unchecked): `Attach { to: AttachTo::Overview, launch: None }`; `Reveal { term: 7, activation_token: Some("t") }`;
    `Raise { activation_token: None }`; an `OverviewView` with one detached workspace, one tab, one terminal
    (`NeedsYou`, `Muted`).
  - `caps.rs`: `activation_token_cap_and_charset` (257 bytes, a space or `\n` rejected; 256 printable accepted) on
    `Reveal`, `ShowOverview`, `Raise`; `overview_caps` (4097 terminals, an over-long title, an over-cap `status_msg`
    rejected); `desktop_hint_cap`. (Notification text caps are the agent plan's.)
  - `messages.rs`: round-trip every new variant; `Hello` still decodes with an unchanged layout.
- [x] **Step 2:** `cargo test -p jetty-protocol` → FAIL.
- [x] **Step 3:** Implement types and caps; add the `PROTO_VERSION` doc line.
- [x] **Step 4:** `bash scripts/check.sh` (a non-exhaustive match that breaks gets an explicit ignore arm, logged at
  `debug`); record counts.
- [x] **Step 5:** Commit `feat(jetty-protocol): the Overview view, workspace-less attaches and raise (proto N)`.

### Task 4: Server — workspace-less connections, the Overview subscription, who is looking

**Files:** create `crates/jetty-server/src/router/observers.rs`, `crates/jetty-server/src/overview_view.rs`,
`crates/jetty-server/tests/overview.rs`; modify `router.rs`, `router/commands.rs`, `client.rs`
(`LatestSlot.overview`, coalesced like `workspace`), `lib.rs`, `tests/common/mod.rs`.

**Interfaces:**
- Consumes: Task 1, Task 3; the agent plan's `StatusBoard`.
- Produces:
  - `pub(crate) fn overview_view(model: &Model, status: &StatusBoard, looking: &dyn Fn(TerminalId) -> bool,
    busy: &dyn Fn(TerminalId) -> bool, desktop: &DesktopServicesView, cwd_of: CwdOf<'_>) -> OverviewView`
    (`overview_view.rs`; tab titles via `view::tab_title`, terminal titles agent title first, per the agent plan).
  - Router: `observers: BTreeMap<WindowId, Observer>` for connections without a workspace, `struct Observer { link:
    ClientLink, role: Role /* EmptyWindow | Tray */, preview: Option<TerminalId>, focused: bool, focused_at:
    Option<Instant>, goodbye: bool }`; `Client` gains `subscribed: bool`, `preview: Option<TerminalId>`, `focused:
    bool`, `focused_at: Option<Instant>`; `overview_dirty: bool`; `fn publish_overview(&mut self)` at the end of each
    `run` iteration (one view if dirty and any subscriber — subscribed windows, empty windows, the tray — exists);
    `fn looking(&self, t) -> bool`.
  - `Outbox::overview(&self, v: OverviewView) -> bool` (replaces a queued one).
  - `tests/common`: `attach_with(server, to: AttachTo) -> TestClient`, `TestClient::wait_overview(cond)`.
- Behaviour:
  - `attach` (`router.rs:251`) sends `AttachTo::Overview`/`Tray` to `attach_observer`: no model change; it sends
    `ClosedSessions` and a first `Overview`. Empty windows and the tray are always subscribed.
  - `SubscribeOverview { on }` from a window toggles `subscribed`; `on` sends a fresh view at once.
  - The dirty flag is set by: every `apply`, title/cwd events, a status change (agent plan hook, Task 0 Step 2), busy
    changes, attach/detach, `WindowFocused`, `Preview`, `SetAttention`, `DesktopServices`.
  - `poll_busy_all` (`router.rs:559`) covers every live terminal while any subscriber exists.
  - `looking(t)`: a focused window has `t` in `visible`, or a focused window with its overlay open (or a focused empty
    window) previews `t`.
  - `should_exit` keeps counting `self.clients` only.

- [x] **Step 1: Failing tests.**
  - `overview_view.rs` unit tests: `view_lists_shown_and_detached_workspaces`, `view_carries_status_attention_and_looking`,
    `scratch_terminal_is_listed_separately`.
  - `tests/overview.rs` (real shell, `TestServer::start`, `attach` from `tests/common`):
    - `subscribed_window_sees_every_workspace`: two windows, one detached by `Detach`; the other subscribes and gets
      both, the detached one with `window == None`; after `SubscribeOverview { on: false }`, a rename sends no
      `Overview`.
    - `empty_window_and_tray_do_not_keep_the_server_alive`: both attached, the only real window sends `QuitAll`; the
      server exits and both read end of stream.
    - `looking_follows_window_focus_and_active_tab`.
    - `views_are_coalesced`: 50 `RenameTab`s reach a non-acking subscriber as a few `Overview`s, the last with the
      final title.
    - `empty_window_commands_for_workspaces_are_ignored`: `NewTab`, `Resize`, `Scroll` from an empty window change
      nothing and it stays connected.
- [x] **Step 2:** `cargo test -p jetty-server overview` → FAIL.
- [x] **Step 3:** Implement; logic in `router/observers.rs`, only fields and calls in `router.rs`.
- [x] **Step 4:** `bash scripts/check.sh`; record counts.
- [x] **Step 5:** Commit `feat(jetty-server): the Overview subscription and workspace-less connections`.

### Task 5: Server — preview, typing, reveal and raise, attention, row actions, program notifications

**Files:** modify `crates/jetty-server/src/router/observers.rs`, `router.rs` (`owned` widened), `router/commands.rs`,
`tests/overview.rs`.

**Interfaces (behaviour):**
- `Preview { term }` (a subscribed window or an empty window): sets `preview`; visibility through
  `DamageMap::set_shown` and `Outbox::show` as `refresh` does (a window's set is its active tab, the shown scratch,
  plus the preview), so it gets a full update then damage; feeds `StatusInput::Visible`. Unknown or exited: cleared.
- `Input`, `Paste`: allowed for terminals the connection shows (its workspace or its preview), through `guarded`.
  `MarkSeen`: widened to the preview.
- `Reveal { term, activation_token }` (any connection): `Model::reveal`. Shown in the requester's own window: nothing
  more. Shown in window `w` ≠ requester: `w` gets its `Workspace` view, then `Raise { activation_token }`. Detached:
  the requester gets `OpenWindow { workspace }` (an empty window attaches it instead, Task 15).
- `AttachWorkspace { to }` from an empty window: `Workspace(id)` → `attach_window_to`; `NewWorkspace { cwd_from }` →
  `attach_window_to_new`; on success the observer becomes a `Client` (same `WindowId`, same link) and gets its
  `Workspace` view; refused → `Notice`, and it stays empty. From a window with a workspace: ignored.
- `SetAttention`: `Model::set_attention`.
- `ShowOverview { activation_token, request }`: the most recently focused window (by `focused_at`) gets `Raise {
  activation_token }` then `OverviewRequest(request)`; no window → the requester gets `OpenOverview { request }`.
- From the overlay, resolved by id rather than by the requester's workspace: `RenameTab`, `CloseTab`, `CloseTerminal`
  (via `workspace_of_tab`/`workspace_of`); `MoveTabToNewWindow { tab }` (the requester gets `OpenWindow`);
  `ReopenClosed` → `reopen_closed_detached`, then into an empty requester it is attached in place, else the requester
  gets `OpenWindow`. The git plan's move-terminal message (if landed) gets the same treatment.
- **Delivering program notifications.** In the agent plan's `term_events` arm for `TermEvent::Notification(n)`,
  after its D17 guard (or, if D17 was not approved, after the same guard added here: at most 10 per terminal per 10 s,
  so the helper's queue cannot overflow either), the router builds the agent plan's `NotificationView` once and
  sends `ServerMsg::TerminalNotification(view)` to **every `Tray` observer, for every terminal, whether or not a
  window holds it** (a terminal in a detached workspace still notifies). Windows keep receiving it as the agent plan
  sends it, and ignore it: the helper is the only source of desktop notifications, so there are never two. With no
  helper connected (disabled, no bus, not started yet) the event is dropped; its status side (agent plan D11, Needs
  you) still shows in tabs and the Overview. It is sent before the loop's `publish_overview`, so the helper sees it
  before the Needs-you it may cause.
- `DesktopServices { tray_host, notification_service, hint }` from the tray: stored and shown in
  `OverviewView.desktop`; a `hint` (F3, already de-duplicated by the helper) goes as one `Notice` to the most recently
  focused window, or is held for the next window that attaches, then dropped.
- `Detach` from an observer sets `goodbye` and closes it.

- [x] **Step 1: Failing tests** in `tests/overview.rs`:
  - `preview_streams_screen_and_typing_reaches_it`: window A previews a terminal of window B's workspace; `type_str`
    of `echo preview-ok\r` from A appears on A's preview screen and on B's.
  - `input_to_a_terminal_neither_shown_nor_previewed_is_dropped` (a sentinel typed afterwards by its own window proves
    order); `preview_never_resizes` (`Resize` from A for B's terminal leaves `size_of` unchanged).
  - `reveal_raises_the_other_window_with_the_token`: B gets a `Workspace` view with the tab active, then `Raise {
    activation_token: Some("tok") }`; A gets no `Raise`.
  - `reveal_in_own_window_raises_nothing`; `reveal_of_a_detached_terminal_asks_the_requester_to_open_it`.
  - `empty_window_attaches_a_chosen_workspace`: an `AttachTo::Overview` connection sends `AttachWorkspace {
    Workspace(detached) }` and receives that `Workspace` view; a second attempt for a shown workspace gives a `Notice`
    and leaves it empty.
  - `show_overview_goes_to_the_last_focused_window_or_back`: with no window, the tray gets `OpenOverview`; with two,
    the most recently focused gets `Raise` and `OverviewRequest(ConfirmQuitAll)`.
  - `program_notification_reaches_the_tray`: a real shell runs `sh -c "printf '\033]777;notify;Build;done\007';
    sleep 1"`; the tray gets one `TerminalNotification` with `title: Some("Build")`, `body: "done"`, `source: Osc777`.
  - `program_notification_of_a_detached_terminal_reaches_the_tray`: the same after the window sent `Detach`.
  - `program_notification_without_a_tray_is_dropped_quietly`: no tray attached; nothing queued, no error, the window
    stays connected.
  - `program_notification_flood_is_capped_for_the_tray`: 20 in a burst give the tray 10.
  - `desktop_hint_is_one_notice_and_is_held_without_a_window`.
  - `attention_is_in_the_view`.
- [x] **Step 2:** `cargo test -p jetty-server overview` → FAIL.
- [x] **Step 3:** Implement.
- [x] **Step 4:** `bash scripts/check.sh`; record counts.
- [x] **Step 5:** Commit `feat(jetty-server): preview, reveal and raise, row actions and program notifications`.

### Task 6: Server — starting the tray helper

**Files:** create `crates/jetty-server/src/helper.rs`; modify `lib.rs` (`ServerConfig.helper`), `router.rs`,
`apps/server/src/main.rs` (launcher: sibling `jetty-tray`; `JETTY_TRAY=0` disables), `tests/overview.rs`,
`tests/common/mod.rs` (`helper: None`).

**Interfaces (Produces):**
```rust
/// Starts the tray helper. Contract: returns once spawned (never waits); called on the router thread.
pub trait HelperLauncher: Send + Sync { fn launch(&self) -> std::io::Result<()>; }
pub struct ServerConfig { /* existing */ pub helper: Option<Arc<dyn HelperLauncher>> }
pub(crate) struct RespawnBudget;   // at most HELPER_RESPAWNS = 3 launches within HELPER_WINDOW = 600 s
impl RespawnBudget { pub(crate) fn try_take(&mut self, now: Instant) -> bool; }
```
Launch once when the first window with a workspace attaches; again when a `Tray` observer leaves without `goodbye`
while the server runs, if the budget allows (a refusal is logged at `warn`). A launch error counts.

- [x] **Step 1: Failing tests:** `respawn_budget_allows_three_per_window`; with a fake launcher (channel):
  `helper_starts_after_the_first_real_window_only` (empty window and tray first: none; first real window: one; second:
  none), `helper_restarts_after_an_unannounced_exit`, `helper_goodbye_is_not_restarted`; `apps/server`
  `jetty_tray_0_disables_the_helper`.
- [x] **Step 2:** `cargo test -p jetty-server -p jetty-server-app` → FAIL.
- [x] **Step 3:** Implement. The launcher spawns with null stdio and reaps on a thread named `jetty-tray-wait`.
- [x] **Step 4:** `bash scripts/check.sh`; record counts.
- [x] **Step 5:** Commit `feat(jetty-server): start and restart the tray helper`.

### Task 7: `jetty-dbus` — address, SASL EXTERNAL, the wire format (pure)

**Files:** create `crates/jetty-dbus/{Cargo.toml, src/lib.rs, src/address.rs, src/auth.rs, src/wire.rs, src/value.rs,
src/message.rs}`; modify root `Cargo.toml`. Dependencies: `thiserror`, `tracing`; dev: `rand`.
`#![forbid(unsafe_code)]`. The crate doc says: a session-bus client for the tray helper; never a dependency of the
server, `core` or the UI.

**Interfaces (Produces):**
```rust
// address.rs
pub enum BusAddress { UnixPath(PathBuf), UnixAbstract(Vec<u8>) }
pub fn parse_addresses(s: &str) -> Result<Vec<BusAddress>, DbusError>;    // `;`-separated, %-escapes, guid ignored, other transports skipped
pub fn session_addresses(env: Option<&str>, runtime_dir: Option<&Path>) -> Result<Vec<BusAddress>, DbusError>;  // default unix:path=$XDG_RUNTIME_DIR/bus
// auth.rs: line-based client state machine, no I/O
pub struct SaslClient;
impl SaslClient {
    pub fn new(uid: u32) -> Self;
    pub fn start(&mut self) -> Vec<u8>;                                  // "\0AUTH EXTERNAL <hex of decimal uid>\r\n"
    pub fn feed(&mut self, line: &[u8]) -> Result<SaslStep, DbusError>;  // "OK <guid>" → Done(b"BEGIN\r\n"); REJECTED/ERROR → Err
}
// value.rs
pub enum Value { Byte(u8), Bool(bool), I16(i16), U16(u16), I32(i32), U32(u32), I64(i64), U64(u64), F64(f64),
                 Str(String), Path(String), Sig(String), Array(Signature, Vec<Value>),
                 Dict(Signature, Signature, Vec<(Value, Value)>), Struct(Vec<Value>), Variant(Box<Value>) }
pub struct Signature(String);
impl Signature { pub fn parse(s: &str) -> Result<Self, DbusError>; }      // ≤ 255 bytes; ≤ 32 nested arrays and 32 nested structs
// wire.rs
pub fn encode_body(values: &[Value], sig: &Signature, out: &mut Vec<u8>) -> Result<(), DbusError>;
pub fn decode_body(bytes: &[u8], big_endian: bool, sig: &Signature) -> Result<Vec<Value>, DbusError>;
// message.rs
pub enum MessageType { MethodCall, MethodReturn, Error, Signal }
pub struct Message { pub kind: MessageType, pub serial: u32, pub reply_serial: Option<u32>, pub path: Option<String>,
                     pub interface: Option<String>, pub member: Option<String>, pub error_name: Option<String>,
                     pub destination: Option<String>, pub sender: Option<String>, pub signature: Signature,
                     pub body: Vec<Value>, pub no_reply: bool }
impl Message {
    pub fn encode(&self) -> Result<Vec<u8>, DbusError>;                   // always little-endian
    pub fn decode(bytes: &[u8]) -> Result<(Message, usize), DbusError>;   // either endianness; usize = bytes used
    pub fn needed(prefix: &[u8]) -> Result<Option<usize>, DbusError>;     // total length once 16 bytes are known
}
pub const MAX_MESSAGE: usize = 1 << 20;   // 1 MiB: far above what the tray exchanges; larger is an error, never an allocation
pub const MAX_ARRAY: usize = 1 << 16;     // elements per array
```
Unix fds (`h`) are an unsupported type (error).

- [x] **Step 1: Failing tests:**
  - `address.rs`: `parses_path_abstract_escapes_and_lists`; `skips_other_transports` (`tcp:` skipped; none usable →
    error); `default_is_runtime_dir_bus`.
  - `auth.rs`: `external_handshake` (`start` is exactly `\0AUTH EXTERNAL 31303030\r\n` for uid 1000; `OK 1234abcd`
    → `BEGIN`); `rejected_is_an_error`; `garbage_line_is_an_error`; `overlong_line_is_an_error` (> 512 bytes).
  - Fixed vectors: a `Hello` method call encoded byte for byte per the spec's header layout; a `GetCapabilities` reply
    `as` decoded; a `NotificationClosed(uu)` signal; alignment of `(yv)` holding an `a{sv}`; a big-endian message
    decoded.
  - Randomized (F4; seeded, 2000 cases each, the seed printed on failure): `random_values_round_trip` (random
    signatures up to depth 6 with random values → encode → decode equals); `mutated_messages_never_panic` (flip,
    insert, delete and truncate bytes of valid messages → `decode` returns `Ok` or `Err`, never panics);
    `hostile_lengths_are_refused` (array length `0xFFFF_FFF0`, a string length past the end, nesting 64 deep, a header
    field array claiming 1 GiB → `Err` with no allocation beyond `MAX_MESSAGE`); `needed_rejects_oversize` (a header
    claiming 2 MiB → `Err`).
- [x] **Step 2:** `cargo test -p jetty-dbus` → FAIL.
- [x] **Step 3:** Implement. Every count and length is checked against the remaining input and the caps before any
  `Vec::with_capacity`.
- [x] **Step 4:** `bash scripts/check.sh`; record counts.
- [x] **Step 5:** Commit `feat(jetty-dbus): bus address, SASL EXTERNAL and the D-Bus wire format`.

### Task 8: `jetty-dbus` — connection, bus calls, exported objects, the fake bus

**Files:** create `crates/jetty-dbus/src/{conn.rs, bus.rs, object.rs, testing.rs}`, `crates/jetty-dbus/tests/real_daemon.rs`;
modify `Cargo.toml` (feature `testing` exposing `testing.rs`, enabled by dev-dependents), `src/lib.rs`.

**Interfaces (Produces):**
```rust
// conn.rs
pub struct Connection;   // Clone (Arc inside)
impl Connection {
    pub fn session() -> Result<Self, DbusError>;                              // session_addresses, connect, auth, Hello
    pub fn over(stream: UnixStream, uid: u32) -> Result<Self, DbusError>;     // `session` and tests
    pub fn unique_name(&self) -> &str;
    pub fn call(&self, msg: Message, timeout: Duration) -> Result<Message, DbusError>;   // reply or Error, matched by reply_serial
    pub fn send(&self, msg: Message) -> Result<u32, DbusError>;               // no reply expected
    pub fn signals(&self, rule: MatchRule) -> Result<Receiver<Message>, DbusError>;      // AddMatch plus a local filter
    pub fn export(&self, path: &str, handler: Box<dyn ObjectHandler>) -> Result<(), DbusError>;
    pub fn emit(&self, path: &str, interface: &str, member: &str, sig: &str, body: Vec<Value>) -> Result<(), DbusError>;
}
// object.rs
pub trait ObjectHandler: Send {   // runs on the connection's dispatch thread; must not block
    fn call(&mut self, msg: &Message) -> Reply;   // Reply::{Ok(Signature, Vec<Value>), Error(name, text), Ignore}
}
pub struct Properties;   // org.freedesktop.DBus.Properties Get/GetAll (Set refused) from a property table
// bus.rs (org.freedesktop.DBus)
pub fn request_name(c: &Connection, name: &str) -> Result<RequestNameReply, DbusError>;
pub fn release_name(c: &Connection, name: &str) -> Result<(), DbusError>;
pub fn name_has_owner(c: &Connection, name: &str) -> Result<bool, DbusError>;
pub fn name_owner_changes(c: &Connection, name: &str) -> Result<Receiver<(Option<String>, Option<String>)>, DbusError>;
// testing.rs (feature `testing`)
pub struct FakeBus;   // an in-process bus over socket pairs: SASL and Hello, routing between its clients, a log of
                      // every message; tests claim names, answer calls with closures and emit signals
impl FakeBus { pub fn new() -> Self; pub fn connect(&self) -> Connection; pub fn peer(&self, name: &str) -> FakePeer;
               pub fn log(&self) -> Vec<Message>; }
```
Threads: one reader thread per connection (`jetty-dbus-read`) decodes frames and routes replies (a pending map serial →
one-shot channel), signals (subscriber channels) and method calls, which go to a second thread
(`jetty-dbus-dispatch`) so a slow handler never stalls reply delivery. Writes go through one mutex-held stream clone;
serials are an atomic counter skipping 0. A timed-out call removes its pending entry and a late reply is dropped. The
connection ending fails every pending call and closes every signal channel.

- [x] **Step 1: Failing tests** (all on `FakeBus`): `hello_gives_a_unique_name`;
  `call_matches_reply_by_serial_out_of_order`; `call_times_out_and_late_reply_is_dropped`;
  `error_reply_is_an_error_with_its_name`; `signals_are_filtered_by_rule`;
  `exported_object_answers_and_unknown_method_is_an_error` (`org.freedesktop.DBus.Error.UnknownMethod`);
  `properties_get_and_get_all`; `bus_going_away_fails_pending_calls`; `name_owner_changes_are_reported`.
  `tests/real_daemon.rs`, each `#[ignore = "needs dbus-daemon; run with --ignored"]`, each starting `dbus-daemon
  --session --nofork --print-address=1 --address=unix:dir=<tempdir>` and connecting with `Connection::over` (never the
  user's session bus): `real_hello_and_request_name`, `real_name_has_owner`, `real_signal_round_trip`.
- [x] **Step 2:** `cargo test -p jetty-dbus` and `cargo test -p jetty-dbus -- --ignored --test-threads=1` → FAIL.
- [x] **Step 3:** Implement.
- [x] **Step 4:** both pass; `bash scripts/check.sh`; record counts (ignored included).
- [x] **Step 5:** Commit `feat(jetty-dbus): connection, bus calls, exported objects and a fake bus`.

### Task 9: `jetty-dbus` — Notifications, StatusNotifierItem and dbusmenu

**Files:** create `crates/jetty-dbus/src/{notifications.rs, sni.rs, dbusmenu.rs}`; modify `src/lib.rs`,
`tests/real_daemon.rs`.

**Interfaces (Produces):**
```rust
// notifications.rs
pub struct Notifications;
pub enum NotificationEvent { Clicked { id: u32, token: Option<String> }, Closed { id: u32 } }
pub struct Notification { pub summary: String, pub body: String, pub urgency: u8 }
impl Notifications {
    pub fn new(c: &Connection, events: Sender<NotificationEvent>) -> Result<Self, DbusError>;  // subscribes to the three signals
    pub fn capabilities(&self) -> Result<Vec<String>, DbusError>;
    pub fn notify(&self, n: &Notification) -> Result<u32, DbusError>;   // app "Jetty", icon "jetty", replaces_id 0, actions ["default","Show"], hints desktop-entry + urgency
    pub fn close(&self, id: u32) -> Result<(), DbusError>;
}
// sni.rs + dbusmenu.rs
pub struct TrayModel { pub tooltip: String, pub attention: bool, pub badge: Vec<u8>, pub badge_size: u32,
                       pub icon_pixmaps: Vec<(u32, Vec<u8>)>, pub menu: Vec<MenuItem> }
pub enum MenuItem { Action { id: u32, label: String, enabled: bool }, Submenu { label: String, items: Vec<MenuItem> }, Separator }
pub enum TrayEvent { Activated { token: Option<String> }, Menu { id: u32, token: Option<String> } }
pub struct StatusNotifier;
impl StatusNotifier {
    pub fn start(c: &Connection, model: TrayModel, events: Sender<TrayEvent>) -> Result<Self, DbusError>;
    pub fn set(&self, model: TrayModel) -> Result<(), DbusError>;   // NewIcon/NewStatus/NewToolTip/NewOverlayIcon/LayoutUpdated as needed
    pub fn hide(&self) -> Result<(), DbusError>;                     // releases the item name until `show`
    pub fn show(&self) -> Result<(), DbusError>;
}
```
- Notifications: an `ActivationToken(id, token)` is paired with the next `ActionInvoked(id, "default"|"Show")` of the
  same id (order per the spec read in Task 0; a token arriving within 50 ms after the action still attaches).
- SNI: requests `org.kde.StatusNotifierItem-<pid>-1`, exports `/StatusNotifierItem` (properties `Category`
  `ApplicationStatus`, `Id` `jetty`, `Title` `Jetty`, `Status`, `IconName` `jetty-symbolic`, `IconPixmap`,
  `OverlayIconPixmap`, `ToolTip`, `ItemIsMenu` false, `Menu` `/MenuBar`; methods `Activate`, `SecondaryActivate`,
  `ContextMenu` and `Scroll` (no-ops), `ProvideXdgActivationToken`) and `/MenuBar` (`GetLayout`,
  `GetGroupProperties`, `Event`, `EventGroup`, `AboutToShow`, `AboutToShowGroup`; `LayoutUpdated` with a revision
  counter). Registers with `org.kde.StatusNotifierWatcher.RegisterStatusNotifierItem`, and again whenever
  `NameOwnerChanged` gives the watcher a new owner. A token from `ProvideXdgActivationToken` attaches to the next
  `Activate` or menu `Event` within 100 ms.

- [x] **Step 1: Failing tests** (`FakeBus` with a fake notification server and a fake watcher as `FakePeer`s):
  `notify_sends_the_fields_and_returns_the_id` (app name, icon, actions, `desktop-entry` hint, urgency byte);
  `notifications_stack` (two `notify` calls → two ids, `replaces_id` 0 both times); `close_calls_close_notification`;
  `click_carries_the_token` (`ActivationToken` then `ActionInvoked`); `click_without_token`;
  `closed_signal_is_reported`; `capabilities_are_read`; `sni_registers_with_the_watcher`;
  `sni_reregisters_when_the_watcher_restarts`; `sni_properties_follow_set` (`Status` `NeedsAttention`, `ToolTip`,
  `OverlayIconPixmap`, one signal per change); `activate_with_provided_token`; `menu_layout_and_click` (`GetLayout`
  lists labels and submenus with ids; `Event(id, "clicked")` → `Menu { id }`; a new menu bumps the revision and emits
  `LayoutUpdated`); `hide_releases_the_name_until_show`. Ignored, private daemon:
  `real_notify_against_a_fake_server`, `real_sni_registration`.
- [x] **Step 2:** `cargo test -p jetty-dbus` (and `-- --ignored --test-threads=1`) → FAIL.
- [x] **Step 3:** Implement.
- [x] **Step 4:** both pass; `bash scripts/check.sh`; `cargo tree -p jetty-server -i jetty-dbus` prints nothing; record
  counts.
- [x] **Step 5:** Commit `feat(jetty-dbus): notifications, StatusNotifierItem and dbusmenu`.

### Task 10: `jetty-tray` — notification policy, tray menu, badge (pure)

**Files:** create `crates/jetty-tray/{Cargo.toml, src/lib.rs, src/policy.rs, src/menu.rs, src/badge.rs}`; modify root
`Cargo.toml`. Dependencies: `jetty-protocol`, `jetty-config`, `jetty-dbus` (for `TrayModel`/`MenuItem`), `thiserror`,
`tracing`, `crossbeam-channel`. No egui, no OS code.

**Interfaces (Produces):**
```rust
// policy.rs (time comes in as `Instant` arguments; no clock reads)
pub struct NotifyPolicy;
pub enum NotifyAction { Show { term: TerminalId, summary: String, body: String, urgency: u8 }, Close(u32) }
impl NotifyPolicy {
    pub fn new() -> Self;
    pub fn on_view(&mut self, view: &OverviewView, s: &NotificationSettings, now: Instant) -> Vec<NotifyAction>;
    pub fn on_program(&mut self, n: &NotificationView, view: &OverviewView, s: &NotificationSettings, now: Instant) -> Vec<NotifyAction>;
    pub fn shown(&mut self, term: TerminalId, id: u32);
    pub fn closed(&mut self, id: u32);
    pub fn term_of(&self, id: u32) -> Option<TerminalId>;
    pub fn clear_all(&mut self) -> Vec<NotifyAction>;          // Close for every shown id
    pub fn pause_until(&mut self, until: Option<Instant>);     // None resumes
    pub fn paused(&self, now: Instant) -> bool;
}
pub fn notification_text(title: &str, label: &str, msg: Option<&str>, ws: &str) -> (String, String);   // sanitised
// menu.rs
pub enum TrayAction { Reveal(TerminalId), OpenOverview, NewWindow, ClearNotifications, PauseHour, PauseUntilTomorrow,
                      Resume, HideUntilRestart, HidePermanently, CloseAll }
pub struct MenuState { pub paused: bool }
pub fn needs_you_count(view: &OverviewView) -> usize;                                       // NeedsYou and not Muted
pub fn tray_model(view: &OverviewView, state: &MenuState) -> (TrayModel, Vec<TrayAction>);  // MenuItem ids index the actions
// badge.rs
pub fn badge_argb(count: usize, size: u32) -> Vec<u8>;    // SNI ARGB32 big-endian; size*size*4; empty for 0
```
Policy rules the tests pin: the first view primes and shows nothing; a status transition into an enabled state (any
non-Idle state when Watched) shows one notification; every event is its own notification (stacking); a terminal's
shown ids are all closed when it is `looking` or absent from the view; muted shows nothing; `when = Always` ignores
`looking`; program notifications need `program = true`, respect mute and `looking` (unless `when = Always`, or the
program asked OSC 99 `o=always` if the agent plan's optional `occasion` landed), use the program's title (else the
terminal's) and body, and map `urgency` (`Low` 0, `Normal` or `None` 1, `Critical` 2); a program notification
suppresses the status notification of a Needs-you transition of the same terminal within 2 s (one event, one
notification); while paused nothing shows (events are consumed, not queued); `enabled = false` shows nothing.

- [x] **Step 1: Failing tests** (fixtures in `lib.rs`'s `#[cfg(test)] mod fixtures`):
  - `policy.rs`: `first_view_primes_without_notifying`; `transition_into_an_enabled_state_notifies` (summary the title,
    body starts `Needs you`; Done with `done = false` → nothing); `events_stack` (Working → NeedsYou → Working → Failed
    → two `Show`s, both ids tracked after `shown`); `looking_suppresses_and_never_fires_later`;
    `looking_withdraws_all_of_a_terminals_notifications`; `ended_terminal_withdraws_all`;
    `muted_never_notifies_watched_always_does` (Watched + NewOutput with the switch off → `Show` `New output`);
    `program_notification_shows_with_its_title`; `program_respects_mute_looking_and_setting`;
    `program_always_overrides_looking` (only if `occasion` landed); `program_urgency_maps`; `program_then_needs_you_is_one_notification` (program at t, Needs-you view at
    t+1 s → one `Show`; at t+3 s → two); `pause_drops_events_and_resume_restores`; `clear_all_closes_everything`;
    `disabled_notifies_nothing`; `text_is_plain_capped_and_escaped` (`a<b>&\x1b[31m` → `a&lt;b&gt;&amp;[31m`; a
    5000-char message cut to 200 plus `…`; the workspace name on the body's last line).
  - `menu.rs`: `count_excludes_muted_and_other_states`; `menu_lists_workspaces_terminals_then_commands` (disabled
    header `2 need you`; submenus `name — window 3` / `name — detached` with `title — Needs you` items → `Reveal`; then
    Separator, "Open Overview", "New Window", Separator, "Clear All Notifications", "Pause Notifications" submenu ("For
    1 Hour", "Until Tomorrow"), "Hide Icon" submenu ("Until Next Launch", "Permanently"), Separator, "Close All…";
    tooltip `Jetty — 2 need you`, `attention`); `paused_menu_offers_resume`; `menu_caps_long_lists` (20 workspaces /
    30 terminals, then `More in the Overview…` → `OpenOverview`); `idle_terminals_have_no_state_suffix`;
    `scratch_is_labelled_scratch`.
  - `badge.rs`: `zero_is_empty`; `badge_has_the_right_size_and_corner_disc` (size 32 → 4096 bytes; disc centre alpha
    255 in `#e5a50a`, the agent plan's Needs-you colour; an outside corner alpha 0); `digits_differ` (1, 7, 12 differ;
    12 and 99 identical, "9+").
- [x] **Step 2:** `cargo test -p jetty-tray` → FAIL.
- [x] **Step 3:** Implement (a const 3x5 bitmap for 0–9 and `+`; the disc covers the lower-right 60%).
- [x] **Step 4:** `bash scripts/check.sh`; record counts.
- [x] **Step 5:** Commit `feat(jetty-tray): notification policy, tray menu and badge`.

### Task 11: The tray helper — service loop, connection, launches, service check, `apps/tray`

**Files:** create `crates/jetty-tray/src/{service.rs, conn.rs, launch.rs, services_check.rs, hints.rs}`,
`apps/tray/{Cargo.toml, src/main.rs}` (package `jetty-tray-app`, binary `jetty-tray`: 10 bytes, fits
`/proc/<pid>/comm`), `crates/jetty-platform/src/localtime.rs`; modify `crates/jetty-tray/src/lib.rs`,
`crates/jetty-platform/{Cargo.toml (libc, already in Cargo.lock), src/lib.rs}`, `scripts/install-desktop.sh` (the
install hint names `apps/tray`).

**Interfaces (Produces):**
```rust
// jetty-platform localtime.rs: unsafe libc localtime_r/mktime, item-level allow with // SAFETY:
pub fn next_local_midnight(now: SystemTime) -> Option<SystemTime>;
// conn.rs: a blocking tray connection; never starts a server
pub fn connect_tray(stream: jetty_platform::Stream) -> Result<(Sender<ClientMsg>, Receiver<ServerMsg>), TrayError>;
// launch.rs
pub enum Launch { AttachWorkspace(WorkspaceId), NewWorkspace, Overview(OverviewRequest) }
pub trait Launcher: Send { fn launch(&self, what: Launch, token: Option<String>) -> std::io::Result<()>; }
// ports the service drives; impls for the jetty-dbus types live in this crate
pub trait Notifier: Send { fn notify(&self, n: &Notification) -> Result<u32, TrayError>; fn close(&self, id: u32) -> Result<(), TrayError>; }
pub trait TrayIcon: Send { fn set(&self, m: TrayModel) -> Result<(), TrayError>; fn hide(&self) -> Result<(), TrayError>; }
pub trait ConfigWriter: Send { fn hide_permanently(&self) -> Result<(), TrayError>; }   // SettingChange::TrayEnabled(false)
// services_check.rs
pub struct ServiceCheck { pub tray_host: bool, pub notification_service: bool }
pub fn hint_for(check: &ServiceCheck, told: &Hints) -> Option<String>;   // F3: once per missing service, ever
// hints.rs: $XDG_STATE_HOME/jetty/tray-hints, one word per line (`tray`, `notifications`), written atomically
pub struct Hints { pub told_tray: bool, pub told_notifications: bool }
impl Hints { pub fn load(path: &Path) -> Self; pub fn save(&self, path: &Path) -> Result<(), TrayError>; }
// service.rs
pub struct TrayService<N: Notifier, T: TrayIcon, L: Launcher, W: ConfigWriter>;
impl<…> TrayService<N, T, L, W> {
    pub fn new(notifier: Option<N>, tray: Option<T>, launcher: L, writer: W, settings: NotificationSettings, hints: Hints, hints_path: PathBuf) -> Self;
    /// Until the server connection ends or `WindowClosed`. Never panics on bad input.
    pub fn run(self, out: Sender<ClientMsg>, server: Receiver<ServerMsg>, notes: Receiver<NotificationEvent>,
               tray: Receiver<TrayEvent>, settings: Receiver<NotificationSettings>, check: Receiver<ServiceCheck>,
               clock: &dyn Fn() -> Instant, midnight: &dyn Fn() -> Option<Instant>);
}
```
Service rules: `Overview(v)` → `policy.on_view` → notifier (`shown` with each id) → `tray.set` only when the model
changed; `TerminalNotification(n)` → `policy.on_program`; `Clicked { id, token }` → `Reveal { term, token }`; `Closed` →
`policy.closed`; tray `Activated` → `ShowOverview { token, Show }`; menu `Reveal(t)` → `Reveal { t, token }`;
`OpenOverview` → `ShowOverview`; `CloseAll` → `ShowOverview { token, ConfirmQuitAll }`; `NewWindow` →
`launcher.launch(NewWorkspace, token)`; `ClearNotifications` → `policy.clear_all`; `PauseHour`, `PauseUntilTomorrow`
(next local midnight), `Resume`; `HideUntilRestart` → `tray.hide()`; `HidePermanently` → `writer.hide_permanently()`
then `tray.hide()`; server `OpenWindow { workspace }` → `launcher.launch(AttachWorkspace(ws), token)` and
`OpenOverview { request }` → `launcher.launch(Overview(request), token)`, each with the token of the desktop event
that caused it (kept 5 s). The `check` result (sent once by `apps/tray` about 3 s after start: `NameHasOwner` for
`org.kde.StatusNotifierWatcher` and `org.freedesktop.Notifications`) → `DesktopServices { tray_host,
notification_service, hint: hint_for(..) }`, then the hints saved. Neither notifier nor tray → `Detach` and return.

`apps/tray/src/main.rs`: tracing from `JETTY_LOG`; settings via `jetty_config::load` and `jetty_config::watch` (live
`[notifications]`; `[tray] enabled` read at start); `jetty_platform::connect()` (no server: exit 0);
`Connection::session()` (no bus: neither adapter → goodbye); builds `Notifications` (unless notifications are
disabled) and `StatusNotifier` (unless the tray is disabled) with the embedded 22/24/32 px colour PNGs decoded once
(`png`, a workspace dependency) as `icon_pixmaps`; the `Launcher` runs the sibling `jetty` with `--attach-workspace
ID`, `--new-workspace` or `--overview [--confirm-quit-all]` and the token in `XDG_ACTIVATION_TOKEN` /
`DESKTOP_STARTUP_ID`, as `window_command` in `apps/client/src/main.rs` does.

- [x] **Step 1: Failing tests:**
  - `localtime.rs`: `next_midnight_is_after_now_and_within_a_day`.
  - `hints.rs`: `missing_file_is_nothing_told`, `round_trip`, `unknown_lines_are_ignored`.
  - `service.rs` (fakes record calls; every wait `recv_timeout(2 s)`; injected clock): `click_reveals_with_the_token`;
    `reveal_of_detached_launches_with_the_saved_token` (6 s later → `None`); `tray_click_and_close_all_ask_for_the_overview`;
    `open_overview_reply_launches_it`; `tray_model_is_set_only_on_change`; `clear_pause_resume_from_the_menu`;
    `hide_until_restart_and_permanently` (the writer only for permanently); `program_notification_is_shown`;
    `server_gone_ends_the_loop`; `window_closed_ends_the_loop`; `everything_disabled_says_goodbye`;
    `settings_reload_applies_to_the_next_view`; `service_check_hint_once` (missing watcher → a hint the first time;
    `told_tray` already true → `hint: None`; both present → `None`).
  - Fake-bus integration: a `FakeBus` with a fake notification server and watcher and a real `TrayService` on the
    `jetty-dbus` adapters: a scripted `Overview` sequence → the fake server sees `Notify`; the fake emits
    `ActionInvoked` → the out channel gets `Reveal`.
  - `conn.rs`: `connect_tray_reports_incompatible`, `connect_tray_attaches_as_tray` (an in-process server through
    `jetty_server::run` on a temp socket; `jetty-server` as a dev-dependency only).
  - `apps/tray`: `overview_launch_args` (`["--overview", "--confirm-quit-all"]`).
- [x] **Step 2:** `cargo test -p jetty-tray -p jetty-tray-app -p jetty-platform` → FAIL.
- [x] **Step 3:** Implement.
- [x] **Step 4:** `bash scripts/check.sh`; `cargo tree -p jetty-server -i jetty-tray` prints nothing; record counts.
- [x] **Step 5:** Commit `feat(jetty-tray): the tray helper process`.

### Task 12: `jetty-platform` — the Wayland activator (feature `wayland-activation`)

**Files:** create `crates/jetty-platform/src/activation.rs`; modify `crates/jetty-platform/Cargo.toml` (optional
`wayland-client`, `wayland-backend` with `client_system`, `wayland-protocols` with `staging`, `raw-window-handle`;
feature `wayland-activation`), `src/lib.rs`.

**Interfaces (Produces):**
```rust
/// Our own view of eframe's Wayland connection: a private event queue on the foreign display, our own wl_seat
/// keyboard and pointer listeners (to learn the latest input serial on our surface), and xdg_activation_v1.
pub struct Activator;
impl Activator {
    /// None when the handles are not Wayland or the compositor lacks xdg_activation_v1.
    pub fn new(display: RawDisplayHandle, window: RawWindowHandle) -> Result<Option<Self>, PlatformError>;
    /// Once per frame: dispatches our queue without blocking (events eframe's loop already read from the socket).
    pub fn pump(&mut self);
    /// Starts a token request for our surface with the latest input serial and its seat.
    pub fn request_token(&mut self);
    /// The token once the compositor answers; None while pending.
    pub fn poll_token(&mut self) -> Option<String>;
    /// Activates our surface with a token another client obtained.
    pub fn activate(&mut self, token: &str) -> Result<(), PlatformError>;
}
pub(crate) struct SerialTracker;   // pure bookkeeping of (serial, seat) from enter/key/button/leave events
```
`unsafe` only around `Backend::from_foreign_display` and `ObjectId::from_ptr` for the surface, each item-level
`#[allow(unsafe_code)]` with a `// SAFETY:` comment (pointers from a live eframe window, used on its thread; we never
close the display connection). No blocking on the render path: the registry and seat setup happen once in `new` at
window start; tokens are polled.

- [x] **Step 1: Failing tests:** `non_wayland_handles_give_none` (an Xlib pair → `Ok(None)`, no unsafe path);
  `activate_checks_the_token` (empty or non-printable → `Err` before any Wayland call); `serial_tracker_keeps_latest`
  (synthetic enter/key/button events: the latest serial and its seat win; leave clears). Real activation is a by-hand
  check (Task 16).
- [x] **Step 2:** `cargo test -p jetty-platform --features wayland-activation` → FAIL.
- [x] **Step 3:** Implement.
- [x] **Step 4:** `bash scripts/check.sh`; `cargo tree -p jetty-server -e features -i wayland-client` shows no path from
  `jetty-server`. Record counts.
- [x] **Step 5:** Commit `feat(jetty-platform): Wayland activation tokens with input serials, and activation`.

### Task 13: UI — the Overview model (pure)

**Files:** create `crates/jetty-ui/src/overview/{mod.rs, model.rs, actions.rs}`; modify `crates/jetty-ui/src/lib.rs`,
`crates/jetty-ui/Cargo.toml` (dev-dependency `insta`, standards §3).

**Interfaces (Produces):**
```rust
// model.rs
pub enum StateFilter { All, Only(StatusView) }   // chips: All, Needs you, Failed, Done, Working, Gone quiet, New output
pub enum Place { Window(WindowId), Detached }
pub enum Row {
    Notice { text: String },                       // OverviewView.desktop: a missing service (F3)
    Workspace { id: WorkspaceId, name: String, place: Place, here: bool, collapsed: bool },
    Group { label: String },
    Terminal { id: TerminalId, ws: WorkspaceId, tab: Option<TabId>, title: String, status: StatusView,
               branch: Option<String>, attention: AttentionView, busy: bool, here: bool },
    ClosedHeader { count: usize, collapsed: bool },
    Closed { session: SessionId, title: String, cwd: Option<String>, has_command: bool },
}
pub struct Collapsed;   // workspace ids and the Recently closed section
pub fn rows(view: &OverviewView, closed: &[SessionView], filter: StateFilter, collapsed: &Collapsed, here: Option<WindowId>) -> Vec<Row>;
pub fn select_next(rows: &[Row], current: Option<usize>, delta: isize) -> Option<usize>;   // Terminal, Workspace and Closed rows only
// actions.rs
pub enum RowAction { Open, OpenInNewWindow, MoveToWorkspace(WorkspaceId), Rename, MarkSeen, Mute, Unmute, Watch,
                     Unwatch, End, OpenWorkspace, Restore }
pub fn row_actions(row: &Row, view: &OverviewView) -> Vec<RowAction>;
pub enum Outcome { Send(ClientMsg), RevealWithToken(TerminalId), AttachHere(AttachTo), Launch(WindowTarget),
                   Confirm { text: String, then: ClientMsg }, RenameDialog(TabId), RerunDialog(SessionId),
                   CloseOverlay, CloseWindow }
pub fn outcome(action: RowAction, row: &Row, view: &OverviewView, has_workspace: bool) -> Vec<Outcome>;
pub fn quit_all_text(view: &OverviewView) -> String;   // D10
```
Rules the tests pin: the desktop notice first (if any); sections in view order (shown windows first with this window
marked `here`; detached by `detached_at_unix`, newest first), then "Recently Closed (N)"; sub-groups only with the git
plan's context, terminals without context after the groups, unlabelled; the scratch terminal last, titled `scratch`;
a filter hides non-matching terminals and emptied sections, and hides Recently closed.
Outcomes of `Open` on a terminal: in this window → `Send(Reveal { token: None })`, `CloseOverlay`; in another window
→ `RevealWithToken(t)` (Task 15 fills the token), plus `CloseWindow` in a workspace-less window (F1); detached → in a
workspace-less window `AttachHere(Workspace(id))` then `Send(Reveal)`, else `Send(Reveal)` (the server answers
`OpenWindow`). `OpenInNewWindow` on an only tab = `Open`. `End` on a busy terminal = `Confirm`. `OpenWorkspace` on a
detached workspace row: workspace-less → `AttachHere`, else `Launch(Workspace(id))`. `Restore` with a last command =
`RerunDialog`, else `Send(ReopenClosed { rerun: false })`. `MoveToWorkspace` only with the git plan's message.

- [x] **Step 1: Failing tests:** `insta` text snapshots (one line per row, indented by depth):
  `snapshot_two_windows_and_a_detached`, `snapshot_filter_needs_you`, `snapshot_collapsed_and_closed`,
  `snapshot_scratch_last`, `snapshot_missing_services_notice`, and only with the git plan landed
  `snapshot_grouped_by_worktree` (the spec §7.6 sketch). Plus `select_next_skips_headers_and_clamps`,
  `filter_with_no_match_is_empty_not_a_panic`, `row_actions_by_row_kind`, `open_here_reveals_and_closes`,
  `open_elsewhere_needs_a_token`, `open_elsewhere_from_an_empty_window_closes_it`,
  `open_detached_from_an_empty_window_attaches_here`, `only_tab_new_window_is_open`, `end_busy_asks_first`,
  `mute_toggles_attention`, `restore_with_command_asks`, `quit_all_text_lists_every_terminal_by_workspace`.
- [x] **Step 2:** `cargo test -p jetty-ui overview` → FAIL. Snapshots are accepted only after reading each `.snap.new`.
- [x] **Step 3:** Implement.
- [x] **Step 4:** `bash scripts/check.sh`; record counts.
- [x] **Step 5:** Commit `feat(jetty-ui): the Overview model`.

### Task 14: UI — the Overview overlay in a window

**Files:** create `crates/jetty-ui/src/overview/{overlay.rs, list.rs, preview.rs, dialogs.rs}`,
`crates/jetty-ui/src/app/overview.rs` (the `ClientApp` glue); modify `crates/jetty-ui/src/lib.rs`, `app.rs` (an
`overview: Option<OverviewState>` field), `app/session.rs` (`Overview`, `OverviewRequest` and the preview's
`TermUpdate`s), `app/view.rs` (draw the overlay last, over the pane area).

**Interfaces:**
- Consumes: Task 13; `TermView` (`crates/jetty-ui/src/term_view.rs:14`); the window's `RenderResources` and
  `TermCallback` (`crates/jetty-render/src/pipeline.rs:519-581`) through an `egui_wgpu` paint callback as
  `app/view.rs:259` does; `input::{key_to_bytes, paste_bytes}`; the agent plan's `status::marker` and `seen_to_send`.
- Produces:
  - `pub(crate) struct OverviewState { filter, collapsed, selected, focus: Focus, preview: Option<TerminalId>,
    preview_view: Option<TermView>, dialog: Option<OverviewDialog> }`.
  - `pub enum Focus { List, Filter, Preview }` with `next()` / `prev()`.
  - `preview::visible_rows(rows: u16, fit: u16, cursor_row: u16) -> std::ops::Range<u16>`: the rows drawn when the
    grid is taller than the preview, keeping the cursor row in view (bottom-anchored otherwise).
  - `ClientApp::{open_overview(request), close_overview(), toggle_overview()}`.
- Behaviour:
  - Opening sends `SubscribeOverview { on: true }`; closing sends `on: false` and `Preview { term: None }`. The overlay
    is an `egui::Area` over the central pane rect: pane geometry and PTY sizes never change (no `Resize`).
  - Layout: filter chips on top; rows left (status markers, muted/watched marks, this window's workspace first);
    preview right with the terminal's title; dialogs (rename, confirm end, the D10 quit list, the existing re-run
    dialog reused) inside the overlay.
  - Selecting a terminal row sends `Preview { term: Some(t) }` unless `t` is in this window's workspace (its `TermView`
    exists already); the preview draws that grid at the window's font size, clipped to `visible_rows`.
  - Keyboard (no F-keys): Ctrl+Shift+O toggles; Escape closes (List or Filter focus only); Up, Down, PageUp, PageDown,
    Home, End; Enter = Open; Shift+Enter = Open in New Window; Delete = End; Ctrl+Enter or the Menu key = the row menu
    (Rename, Mark Seen, Mute, Watch, …); Ctrl+Tab / Ctrl+Shift+Tab cycle List → Filter → Preview; in Preview every
    other key goes to the terminal through `key_to_bytes` with its `modes`, and Ctrl+Shift+V pastes. Right-click a row
    = the row menu.
  - Sends the agent plan's `seen_to_send` for the previewed terminal while the window is focused.
- [x] **Step 1: Failing tests** (logic level; GUI checks are the owner's): `focus_cycles_list_filter_preview`;
  `escape_closes_only_from_list_or_filter`; `preview_keys_go_to_the_terminal_except_overlay_chords`;
  `selection_change_sends_preview_once_and_not_for_own_terminals`; `opening_and_closing_subscribe_and_unsubscribe`;
  `overlay_never_sends_resize` (a recorded message list across open, select, close);
  `visible_rows_keeps_the_cursor_row`; `confirm_quit_all_request_opens_the_list_dialog`.
- [x] **Step 2:** `cargo test -p jetty-ui overview` → FAIL.
- [x] **Step 3:** Implement. Rows are rebuilt only when the view, filter or collapse state changes.
- [x] **Step 4:** `bash scripts/check.sh`; record counts.
- [x] **Step 5:** Commit `feat(jetty-ui): the Overview overlay`.

### Task 15: UI — opening the Overview, workspace-less windows, raise and tokens

**Files:** create `crates/jetty-ui/src/app/raise.rs`; modify `crates/jetty-ui/Cargo.toml` (enables
`jetty-platform/wayland-activation`), `app.rs` (`WindowTarget::Overview { request }`, an `Option<Activator>`,
`focused`), `app/session.rs`, `app/windows.rs` (the new target in the launch queue), `app/overview.rs`, `menus.rs`
(Window → "Open Overview" through the existing structure; `Command::OpenOverview`), the `Command` dispatch module
(#50), `apps/client/src/main.rs` (`--overview [--confirm-quit-all]`, exclusive with
`--attach-workspace`/`--new-workspace`; `window_command` for the new target).

**Interfaces (Produces):**
- `jetty --overview` attaches with `AttachTo::Overview` and opens the overlay at once (with `ConfirmQuitAll` when
  asked). While it has no workspace: no tab bar or panes, only the overlay; closing the overlay closes the window (no
  detach); `AttachHere` sends `AttachWorkspace`, and the `Workspace` view that follows turns it into a normal window
  with the overlay closed; `CloseWindow` closes it after the `Reveal` is sent.
- `Command::OpenOverview` (Window menu, palette, Ctrl+Shift+O) toggles the overlay in this window (no round trip).
- `OverviewRequest(req)` from the server (the tray's Open Overview / Close All…): open the overlay with `req`.
  `OpenOverview { request }`: queue a launch of `WindowTarget::Overview { request }`.
- `raise.rs`: `Raise { activation_token }` → next frame: `Activator::activate(token)` when present on Wayland, plus
  `ViewportCommand::Focus`; no token or no activator → `ViewportCommand::RequestUserAttention(Informational)`.
- `RevealWithToken(t)`: `Activator::request_token()` at the click or key, polled per frame up to `TOKEN_WAIT`
  (300 ms), then `Reveal { t, token }` (or `None`); with no activator (X11) at once with `None`. `Activator::pump`
  runs once per frame.
- `WindowFocused { focused }` sent once per change of `ctx.input(|i| i.focused)` and once after connecting.
- [x] **Step 1: Failing tests:** `overview_window_has_no_workspace_until_it_attaches`;
  `closing_an_empty_overview_window_exits`; `attach_here_sends_attach_workspace`;
  `open_elsewhere_closes_an_empty_window`; `open_overview_toggles_locally`; `overview_request_opens_the_overlay`;
  `open_overview_reply_queues_a_launch`; `token_request_waits_then_sends`; `raise_without_token_asks_for_attention`;
  `focus_changes_send_window_focused_once`; `window_menu_has_open_overview_with_its_shortcut`; `apps/client`
  `parses_overview`, `overview_excludes_attach_options`, `window_command_for_overview`.
- [x] **Step 2:** `cargo test -p jetty-ui -p jetty-client-app` → FAIL.
- [x] **Step 3:** Implement.
- [x] **Step 4:** `bash scripts/check.sh`; record counts.
- [x] **Step 5:** Commit `feat(jetty-ui): open the Overview anywhere; raise other windows with activation tokens`.

### Task 16: Closing — ADR, docs, gate, tracker

**Files:** create `docs/adr/NNNN-overview-tray-and-notifications.md`, `docs/user/notifications-and-tray.md`; modify
`docs/engineering/standards.md` (§1.2 layout: `crates/jetty-dbus`, `crates/jetty-tray`, `apps/tray`), the parent spec
§7.6 (notes: the Overview is an in-window overlay; the helper owns tray and notifications; mute/watch; stacking
notifications; program notifications), this plan (Results, Rulings).

- [x] **Step 1: Rebase** onto `main` (before this task); re-read every ⚠ file other plans changed; re-take
  `PROTO_VERSION` and regenerate golden bytes if another bump landed; rebuild; `bash scripts/check.sh`.
- [x] **Step 2: ADR:** connections without a workspace and the Overview subscription; the overlay and workspace-less
  windows (F1); the tray helper (decision 1); our own D-Bus client and why (decision 3, ADR-0011); Wayland activation
  with input-serial tokens (decision 4); consequences (`jetty-tray` must stay the helper's process name;
  `JETTY_TRAY=0`; the server never links `jetty-dbus`; the decoder's caps).
- [x] **Step 3: User doc:** `[notifications]` (including `program`) and `[tray]` with defaults; mute, watch, pause,
  clear, hide; reaching everything without a tray (Window → Open Overview, Ctrl+Shift+O, the palette); what to install
  (the GNOME AppIndicator extension; waybar, mako or dunst); `JETTY_TRAY=0`.
- [x] **Step 4: Gate:** `bash scripts/check.sh` (record fmt, clippy, "Passed: N, Failed: 0" per test binary, deny);
  `cargo test -p jetty-dbus -- --ignored --test-threads=1` (record counts). Nothing else.
- [x] **Step 5: By-hand checklist for the owner** (not run by the agent): tray icon, count and menu on Plasma Wayland
  (jump to a shown and a detached workspace, New Window, Clear, Pause, Hide, Close All…); a Needs-you notification from
  `printf '\033]7501;state=blocked:app=demo\033\\'` in a background tab, and a program one from
  `printf '\033]777;notify;Build;done\007'`; clicking either focuses that window and tab; several stack; looking at the
  terminal withdraws them; the overlay preview accepts typing; Open on a terminal in another window raises it; the
  tray's Open Overview with no window open; GNOME without the extension: one hint, everything reachable from Window →
  Open Overview.
- [x] **Step 6: Tracker:** issues for what this plan deferred (an Overview pop-out window; a `[tray] enabled` change
  without restart; anything NOT MEASURED), and one for the performance wave (the RSS of `jetty-tray` and its binary
  size); comment on #16 with what shipped; tick #48's "notification rules"; tell the owner that F12 (scratch, the
  windows plan) is an F-key default. Write Results and the Rulings ledger.
- [x] **Step 7:** Commit `docs: Overview, tray and notifications ADR, user doc and results`.

## Review Focus

1. **Hostile or broken D-Bus input** — a bus or a rogue peer sends truncated frames, huge lengths, deep nesting or a
   wrong-endian header. Expected: an error and a dropped message or connection, never a panic or a giant allocation →
   Task 7 tests `mutated_messages_never_panic`, `hostile_lengths_are_refused`, `needed_rejects_oversize`.
2. **A notification flood, or notifications left behind** — the helper restarts with ten terminals already Needs you;
   a status flaps; a program prints OSC 9 in a loop; a terminal ends with three notifications shown. Expected: none at
   start, each real event once, all withdrawn when looked at or ended; pause and clear work → Task 10 tests
   `first_view_primes_without_notifying`, `events_stack`, `ended_terminal_withdraws_all`,
   `program_then_needs_you_is_one_notification`, `pause_drops_events_and_resume_restores`.
3. **Hostile text in a notification or the tray menu** — `<a href>`, `&`, escape sequences or 5000 characters from a
   title, an OSC 7501 `msg` or an OSC 9 body. Expected: inert plain text, capped → Task 10 test
   `text_is_plain_capped_and_escaped`; Task 3 test `overview_caps` (the agent plan caps notification text).
4. **Typing into the wrong terminal, or resizing someone else's** — the selection moves while keys are in flight, the
   previewed terminal ends, the overlay opens over a split. Expected: input reaches only shown or previewed terminals;
   the overlay never resizes a PTY → Task 5 tests `input_to_a_terminal_neither_shown_nor_previewed_is_dropped`,
   `preview_never_resizes`; Task 14 test `overlay_never_sends_resize`.
5. **No tray host, no notification service, no window, no bus** — stock GNOME, a bare window manager, every
   workspace detached, no `DBUS_SESSION_BUS_ADDRESS`. Expected: one hint per missing service, never repeated; the
   Overview opens from Window → Open Overview and Ctrl+Shift+O; the tray opens a workspace-less window that attaches
   what you pick; the helper says goodbye instead of restarting forever → Task 11 tests `service_check_hint_once`,
   `everything_disabled_says_goodbye`; Task 5 test `empty_window_attaches_a_chosen_workspace`; Task 6 test
   `helper_goodbye_is_not_restarted`; Task 4 test `empty_window_and_tray_do_not_keep_the_server_alive`.

## Results (as of 2026-12-08)

Built on branch `plan/v1-overview-tray`, rebased onto `main` at `c645e4f` (main's changes were VT work; no conflicts).
`PROTO_VERSION` is 9 (main was at 8; no other bump landed). Not landed: the owner lands it.

Commits per task (the final review's fixes are listed last):

| Task | Commits |
|---|---|
| 1 core | `ac1a6dd` |
| 2 config | `1cf59d1` |
| 3 protocol | `f67b12d` |
| 4 server, observers | `dec6edd` |
| 5 server, preview and row actions | `4187845`, `274b3e5` |
| 6 server, helper start | `5af83fb`, `6cf6ac4` |
| 7 jetty-dbus wire | `adff7f9` |
| 8 jetty-dbus connection | `c91bc0f`, `99591e4` |
| 9 jetty-dbus services | `5ed144e`, `e9cd3d6` |
| 10 jetty-tray policy | `38407bc`, `4071588` |
| 11 tray helper | `98e1672`, `72e8af3` |
| 12 Wayland activator | `68ab57f`, `b02b1ee` |
| 13 Overview model | `9345e82`, `d07011e` |
| 14 Overview overlay | `881fd7c`, `d43e790` |
| 15 open, raise, tokens | `98271b2` |
| final review | `4a63706`, `8f408f4` (reverted by `1ad6db2`), `c24ab8c` |
| 16 closing | the revert `1ad6db2`, then the docs commit |

Gate on the rebased tree (`bash scripts/check.sh`): fmt clean, clippy `-D warnings` clean, `cargo deny check` ok
(the `thiserror-impl` duplicate warning is pre-existing). Tests: Passed: 1596, Failed: 0, Ignored: 13 (summed over
every test binary and doc-test). Per changed crate, all its binaries and doc-tests summed: jetty-core 188,
jetty-config 62, jetty-protocol 54 (41 unit, `golden` 8, `external_construction` 5), jetty-server 228 (56 unit, 172
integration, `overview` 29), jetty-dbus 100 (61 unit, `fake_bus` 21, `randomized` 5, `vectors` 12, 1 doc-test),
jetty-tray 70 (69 unit, `fake_bus` 1), jetty-tray-app 4, jetty-platform 40 (36 unit, `exclusive` 2, 2 doc-tests),
jetty-ui 363, jetty-client-app 14, jetty-server-app 8; each with Failed: 0. Ignored tests against a private `dbus-daemon`: `cargo test -p jetty-dbus -- --ignored
--test-threads=1`: 7 passed, 0 failed (`tests/real_daemon.rs`). The server tree has no `jetty-dbus` or `jetty-tray`
(`cargo tree -p jetty-server -e all | grep -c jetty-dbus` prints 0).

By-hand checklist for the owner (pending the owner; nothing below was run by the agent):

- Tray icon, count and menu on Plasma Wayland: jump to a shown and a detached workspace, New Window, Clear, Pause,
  Hide, Close All…
- A Needs-you notification from `printf '\033]7501;state=blocked:app=demo\033\\'` in a background tab, and a program
  one from `printf '\033]777;notify;Build;done\007'`; clicking either focuses that window and tab; several stack;
  looking at the terminal withdraws them.
- The overlay preview accepts typing; dwell-to-mark-seen in the preview (a Done terminal selected under the Done
  filter is marked seen after about a second, the next row is not marked just by selection, and typing marks at once).
- Open on a terminal in another window raises it (Wayland); X11 Raise with a token only asks for attention (owner
  decision: whether to do more, #126).
- The tray's Open Overview with no window open.
- GNOME without the extension: one hint, everything reachable from Window → Open Overview.
- Tell the owner: F12 (scratch, the windows plan) is an F-key default, against decision 7.

Tracker (all linked to this plan): #118 Overview pop-out window; #119 `[tray] enabled` live; #120 jetty-dbus
follow-ups; #121 jetty-tray polish; #122 Overview UI polish and test gaps; #123 server Overview caps; #124 server
Overview follow-ups; #125 protocol goldens and empty token; #126 platform ports and X11 raise; #127 Reveal/Detach flush
on close; #128 panes behind an open overlay still count as looked at (the follow-up to the reverted `6b6161c`); #129
double New Window in an empty window; #130 palette dead actions in an empty window; #131 performance wave; #132 NOT
MEASURED real desktops. #16 has a comment; #48's "notification rules" has a comment (its list is not a task list).

## Rulings ledger

Deviations from this plan's text while executing, each with the reason and the cost if wrong. R1–R25 are Task 0's
rulings (`task-0-findings.md`, adopted as written); the rest were made by the controller while executing.

| # | Task | Ruling | Reason | Cost if wrong |
|---|---|---|---|---|
| R1 | 3 | `PROTO_VERSION` 8 → 9; discriminants appended (ClientMsg 38–45, ServerMsg 17–20, `AttachTo::Overview` 3, `Tray` 4) | main was at 8, the plan assumed 5 | a golden test fails at once |
| R2 | 1 | No new `workspaces()`; `reopen_closed_detached` takes `launch` | it exists; a profile reopen must work from the Overview | a compile error, or a reopen ignoring its profile |
| R3 | 3, 13 | `OverviewTerminal` embeds `TerminalView` | `seen_to_send` takes it unchanged | a later bump to add context |
| R4 | 5, 13 | Move to Workspace offered, by widening `MoveTerminalToWorkspace`/`MoveTabToWorkspace` to resolve the source by id | spec §7.6 lists it | more Task 5 tests; else a spec gap |
| R5 | 5, 15 | Workspace-less attach reuses `SwitchWorkspace{to, launch}`, no `AttachWorkspace` | one variant fewer, carries `launch` | a variant's meaning depends on the connection kind (documented) |
| R6 | 5 | `program_notification` guards once, then fans out to the holder and every tray | D17's guard was skipped for detached terminals | the detached-terminal test cannot pass |
| R7 | 4 | Overview dirty hook at the top of `Router::status_changed` and the other funnels | the one funnel for status changes | a missed update path |
| R8 | 4 | `busy` from `foreground_is_shell == Some(false)` | already sampled per poll, no new ioctls | `busy` lags one poll (500 ms) |
| R9 | 4, 5 | Previews count as visible and as shown elsewhere | a holder's refresh would clear `Visible` under a preview | visibility flicker |
| R10 | 4 | Observer routing explicit in `handle`/`attach`/`command` | the wildcard arms swallowed observers | observers silently ignored |
| R11 | 4 | `terminal_title` extracted from `tab_title` | no duplicated title logic | duplicated logic |
| R12 | 5 | Reveal of a detached terminal uses `deliver` semantics | switcher mode landed after the plan | wrong window mode behaviour |
| R13 | 2 | Ctrl+Shift+O tests move to another chord; `help.rs` joins Task 2 | the chord is now bound | three tests fail |
| R14 | 15 | Menu and dispatch locations named (`menus/entries.rs`, `keys.rs`, `commands.rs`) | the plan predates the menu split | none |
| R15 | 14 | One owner for the Overview chord: the binding; the overlay hardcodes nothing; Preview exempts the configured chords | rebindable action, no double toggle | a double toggle |
| R16 | 14 | Preview `TermUpdate`s bypass `self.terms` | `set_workspace` prunes them and the server then sends only damage | a frozen preview |
| R17 | 11, 12 | `nix::libc` for local time; wayland deps in `[workspace.dependencies]` | standards require workspace-declared deps | one dependency line |
| R18 | 13 | Task 13 does not edit `jetty-ui/Cargo.toml` | `insta` is already a dev-dependency | none |
| R19 | 6 | `helper_enabled(Option<&str>) -> bool` is pure | `set_var` is unsafe in edition 2024 | none |
| R20 | 9, 10 | Summary never escaped; body escaped only with `body-markup` | the spec; escaping shows `&amp;` literally | ugly text, not unsafe |
| R21 | 11 | Activatable names count in the service check; tray host = watcher owned and host registered | dunst, mako ship `.service` files | a false "install mako" hint |
| R22 | 9, 10, 11 | dbusmenu ids 1-based; amended: ids are stable (fixed actions reserved, terminals derive from `TerminalId`, unknown ids ignored) | `Event` carries no revision, so sequential ids let a stale click run another action | menu.rs and its tests change |
| R23 | 10 | `Occasion::Always` notifies even while looking; others use the looking rule | `looking` is the only signal in the view | a rare key behaves as default |
| R24 | 12 | Feature unification accepted: the workspace build enables `wayland-activation` for every dependent; the server tree has no path | a separate crate needs a second place for `unsafe` | `cargo install --path apps/server` is the only check |
| R25 | 4, 15 | `jetty --overview` that starts the server attaches as `Default` and opens the overlay; observers set `had_client` | only a CLI user can hit it | an observers-only server lingers |
| — | 3 | `MAX_DESKTOP_HINT` = 2048 bytes | the brief named none; same order as the body cap | one constant |
| — | 4/5 | `QuitAll` from an empty window is honoured | Close All… with no window open confirms in one | one match arm |
| — | 4/5 | Task 4 minors 1, 5, 6 carried into Task 5 | Task 5 rewrites `observers.rs` | a larger Task 5 diff |
| — | 5 | `ReopenClosed` from a window with a workspace reopens into it | the wire is frozen; the same message serves Recently closed | one router branch |
| — | 5 | Tab move between windows reclassified Important (new window misses rows); stale-preview test added | a regression in an existing feature | a fix-round item |
| — | 6 | No integration test that a promoted empty window is the first launch | unreachable: an observers-only server exits | one untested path |
| — | 6 | "Show a new check failing once" applies to the budget and `helper_enabled` tests | core rule | a mutation run |
| — | 7 | Nesting: 64 containers allowed, the 65th refused | matches the D-Bus spec and libdbus | one constant |
| — | 7 | Task 7 minors 1–3 carried into Task 8's reader | it decodes every incoming message | small additions |
| — | 8 | Well-known sender checked locally against the owner | `AddMatch` does not filter unicast signals (a forged `ActionInvoked`) | first subscription costs two bus calls; early signals dropped until the owner is known |
| — | 9 | "`cargo tree -p jetty-server -i jetty-dbus` prints nothing" read as "did not match any packages" plus a grep count of 0 | the same fact | none |
| — | 9 | Round 1 also took dedupe, click cap and trial encode | peer-controlled amplification | small |
| — | 10 | Withdraw on the looking edge, for every `when` and occasion | level-triggered withdrawal closes notifications shown while looking | a notification lingers until clicked |
| — | 10 | Clean-then-fall-back summary, consumed 2 s dedup | rejected or missed notifications | small |
| — | 11 | Round 1 took hide priority, in-flight close and token recheck | user-visible or security | small |
| — | 12 | Fully sound `Activator` (borrowed handles, `!Send`, `close(self, &display)`, drop leaks) instead of the raw-handle signature | the plan's signature is unsound from safe code | Task 15 passes `frame` to each call; a leak at exit |
| — | 13 | Round 1 took CloseOverlay after attach, workspace-row open raises, quit order | the interface Tasks 14 and 15 consume | small |
| — | 14 | Round 1 took the per-event `Vec`, keyboard Recently Closed, a Close button | no per-frame allocation; spec §7.1 | small |
| — | final | Review fixes first, then Task 16 | the issues and the ledger need the triage | a later rebase conflict (none came) |
| — | final | Revert `6b6161c`; track the real fix (#128) | its regression (a window's own previewed terminal stopped counting as looking) is worse than the minor it fixed | panes behind an open overlay keep suppressing their notifications until #128 |
| — | 16 | The `Activator` module doc states its limit (one Wayland connection per process) instead of "unconditionally sound" | the pointer-equality proof misses address reuse and cross-connection pairs | a doc only |
