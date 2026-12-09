# V1 Completion Implementation Plan (end a workspace, version negotiation, live reload, notices)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Close the gaps the v1 scope audit (2026-12-09) found against spec §5.2, §5.3 and §7, so v1.0 ships what
the spec promises:
- a workspace can be ended on purpose, with confirmation, and its sessions go to Recently closed;
- a client and server of different builds negotiate a protocol version, and an incompatible older server offers
  "Restart now" or "Later";
- the settings the server reads follow `config.toml` live, and so does the tray icon;
- notices and the resize-mode hint stop reflowing the panes;
- the Overview can move a terminal to a new workspace or to its repository's workspace, and detached terminals that
  send no OSC 7 keep their context.

This is the last v1 feature plan.

**Architecture:**
- **Ending a workspace** is one pure model operation (`Model::end_workspace`, built on the existing
  `end_terminals` path, so retiring, the scratch terminal and Recently closed behave as when the last tab closes).
  One new wire message, `ClientMsg::EndWorkspace { workspace }`, names the workspace by id from any window or from an
  empty window's Overview. The router notes the terminals' folders first, as Quit All does. A window in switcher mode
  that shows the workspace switches to the most recently detached workspace first; any other window showing it
  closes. The client always asks first (spec §5.2), listing the terminals that will end and marking running ones.
- **Version negotiation** changes no handshake message. `Hello`, `Welcome` and `Incompatible` stay frozen
  (`FrameReader` rejects trailing bytes, so changing them would make every installed server drop a new client without
  `Incompatible`). The client announces its newest version in `Hello.proto`. The server picks the newest version it
  speaks that is not above the client's. The client accepts the pick if it speaks it. A v1.0 server therefore answers
  a v1.1 client with `Welcome { proto: <v1.0> }`, where today it answers `Incompatible`. A new ADR fixes the rules
  from 1.0: wire changes append variants only, senders gate new variants on the negotiated version, each client
  supports the previous release, servers speak one version.
- **"Restart later":** the banner for an incompatible older server offers "Restart Now…" (the ADR-0015 path) and
  "Later" (closes this window; the old server and its windows keep running). The banner decision is a pure function
  of the client's supported list and the negotiated version. That way the v1.1 case (connected on an older
  protocol, Later only hides the banner) is built and tested now, but unreachable until a client keeps a second
  version.
- **Live server settings:** `apps/server` watches `config.toml` with `jetty_config::watch`, as the tray helper does.
  It sends a `jetty_server::LiveSettings` on a channel, and the router `select!`s on that channel beside its inbox.
  `[status]` applies to every terminal at once. `kitty_protocol`, `scrollback_lines`, `shell` and
  `shell_integration.enabled` apply to terminals started after the change. `jetty-server` still does not depend on
  `jetty-config`.
- **Notices as overlays:** the notice line and the resize hint draw in a non-interactive `egui::Area` over the
  terminal area's bottom-left corner, as the repo-offer toast draws at the bottom-right. Nothing in the chrome takes
  height for them.

**Tech Stack:** Rust 1.100, edition 2024; eframe/egui/egui-wgpu 0.38.0; winit 0.30.13; postcard 1;
crossbeam-channel 0.5; notify (already a `jetty-config` dependency). No new dependency.

**Spec:** `docs/superpowers/specs/2026-12-04-agent-terminal-design.md` §5.2 (ending a workspace; confirmation
before ending agents or non-shell programs), §5.3 (upgrades: "list and attach to an older server for at least one
release", restart later or now), §7.6 (Overview actions: move to a workspace, end), §7.7 (context), §7.9 (the
settings file is reloaded live). **Issues:** #170, #171, #42, #119, and one item each from #122, #96 and #39.
**Binding:** `docs/engineering/standards.md`, ADR-0006 (vocabulary), ADR-0011 (no async runtime; the router never
blocks), ADR-0012 (append-only wire), ADR-0014 (one client process per window), ADR-0015 (stopping an incompatible
server), ADR-0028 (git context and workspaces), ADR-0021 (Overview, tray and notifications).

## Owner decisions — approved (2026-12-09)

The owner approved D1 to D16 as recommended on 2026-12-09. Task 0 still checks the facts each decision rests on; a
fact that turns out false reopens its decision (stop and ask).

## Decisions (approved 2026-12-09; recommendation first)

- **D1. One new message ends a workspace atomically: `ClientMsg::EndWorkspace { workspace: WorkspaceId }`.**
  - The server ends every terminal of the workspace: its tabs' terminals, then its scratch terminal. Each session
    goes to Recently closed. The workspace is removed from the model and from the detached list.
  - `Model::end_workspace` reuses `end_terminals`, so the retire rule stays in one place (`retire_if_empty`,
    `lifecycle.rs:143-169`, "the one place that decides 'this workspace is over'").
  - It is accepted from a window with a workspace (any workspace, by id, like `RenameWorkspace`) and from an empty
    window's Overview. It is not accepted from the tray connection.
  - **Cost:** the plan's only wire change: one appended variant and one `PROTO_VERSION` bump.
  - *Cheaper alternative:* no wire change. The client sends `CloseTab` for every tab plus `CloseTerminal` for the
    scratch terminal; both are row actions by id (`overview_actions.rs:14-24`). Not atomic: a tab opened between the
    messages survives, Recently closed is saved once per message, and a client without an Overview view does not
    know another workspace's tab ids.
- **D2. What happens to the window showing it depends on that window's mode.**
  - **Window mode:** the window closes, exactly as when its last tab closes (`CloseWindow` → `WindowClosed`).
  - **Switcher mode:** the window switches to the most recently detached workspace before the end, so it stays
    open. With no detached workspace left, it closes.
  - The router reads the mode from the client's stored `ClientPrefs` (`router/workspaces.rs:96-101`). It switches
    through the existing switch path, then ends the now-detached workspace.
  - **Cost:** about 20 router lines and two server tests.
  - *Cheaper alternative:* always close the window, in both modes (no router logic; a switcher-mode user loses the
    window).
- **D3. Always ask first, and list what ends.** Spec §5.2 says "with confirmation", and Quit All already always asks
  (`app/commands.rs:66-69`).
  - The question names the workspace and lists its tabs (or, from the Overview, its terminals), with "(running)"
    after each one whose busy flag is set, and the Scratch Terminal when it has one. The OK button is
    "End Workspace".
  - Busy comes from the window's own busy flags for its own workspace (`ServerMsg::ForegroundBusy`, which covers
    every tab and the scratch terminal, `router.rs:814-851`). It comes from `OverviewTerminal.busy` for any workspace
    picked in the Overview.
  - Agents count as running whenever the busy flag says so. Task 0 Step 3 records exactly when that is.
  - **Cost:** one pure text builder with a snapshot test.
  - *Alternative:* ask only when something is busy, as Close Tab does. This contradicts the spec, and a detached
    workspace picked from the menu has no busy flags on the client.
- **D4. Where it is offered.**
  - The Workspace menu: "End Workspace…" for this window's workspace, after Rename Workspace…, disabled without a
    workspace.
  - A new action, `end_workspace`, unbound by default (palette label "End Workspace", this window's workspace).
  - The workspace switcher's dropdown: "End Workspace…" after New Workspace, for this window's workspace.
  - The Overview: "End Workspace" on every workspace row (shown here, shown in another window, detached).
  - **Cost:** UI plumbing only.
  - *Alternative:* a right-click menu per entry in the switcher dropdown, to end any workspace from there. An egui
    context menu inside a `ComboBox` popup may close the combo or never open (Task 0 Step 6 checks). The Overview
    already reaches every workspace.
- **D5. Negotiation without changing the handshake messages.**
  - The client sends `Hello { proto: <its newest> }` as today. The server answers
    `Welcome { proto: pick_proto(SUPPORTED_PROTOS, hello.proto) }`, or `Incompatible` when the pick is `None`. The
    client accepts a `Welcome` whose version is in its own `SUPPORTED_PROTOS`; any other version ends the connection
    as `ConnState::Incompatible`, as today (`conn.rs:321-337`).
  - Both functions are pure, in a new `jetty-protocol/src/version.rs`.
    - `pick_proto(ours, client_newest)`: the newest version in `ours` that is not above `client_newest`.
    - `accepts(ours, chosen)`: whether `chosen` is in `ours`.
  - `SUPPORTED_PROTOS = &[PROTO_VERSION]` in v1.0.
  - **Why not announce a list in `Hello`:** `FrameReader::read_msg` rejects trailing bytes (`framing.rs:87-90`), and
    a missing field is an unexpected end. An appended `Hello` field, or a new `HelloV2` variant, would make every
    installed server drop a v1.0 client before answering `Incompatible`, so the "Restart Now…" banner would never
    show (`ServerGone` instead).
  - **Why it is enough:** under D8 each side speaks a contiguous run of releases (a client speaks this release and
    the one before; a server speaks one). For two contiguous runs, "the newest server version not above the client's
    newest" is the newest common version whenever one exists. The server checks it is at least its own oldest, and
    the client checks it is at least its own oldest.
  - **Cost:** no wire change for negotiation. If servers ever speak non-contiguous sets, a list must be added then,
    as a new frozen message tried after `Incompatible` (one more bump).
  - *Alternative:* the owner's literal wording, a list of versions in `Hello`, with a server-side fallback that
    decodes the old `Hello` shape first. It still breaks every server installed today (point above).
- **D6. Message order: a v1.0 client keeps sending `Attach` right after `Hello`; the ADR binds future clients.**
  - A v1.0 client speaks one version, and a server that welcomes it speaks that version, so a pipelined `Attach` is
    always well-formed.
  - The v1.0 server already reads `Attach` only after it has sent `Welcome`, within the 2 s handshake deadline
    (`listener.rs:111-135`). A v1.1 client that waits for `Welcome`, then encodes `Attach` at the negotiated version,
    therefore works against it unchanged.
  - The ADR states the rule: a client that speaks more than one version sends nothing after `Hello` until `Welcome`
    arrives. The v1.0 server must keep accepting that order, and Task 4 pins it with a test.
  - **Cost:** none now. v1.1 adds the write gate.
  - *Alternative:* build the gate now: the writer holds every queued message until the reader accepts `Welcome`.
    Cost: one local round trip before `Attach`, plus a test of an ordering v1.0 does not need.
- **D7. "Restart later."**
  - **Incompatible older server** (a v1.0 client with a pre-1.0 server, or any server whose pick the client
    rejects): the banner reads "Jetty was updated. The running server (version X) is older than this window
    (version Y) and can't show your terminals here. Restart it now (every terminal ends) or later (this window
    closes; your other windows keep working)."
    - Buttons: **Restart Now…** (the existing confirmation and ADR-0015 stop, `view.rs:111-120`) and **Later**
      (closes this window; the next launch asks again).
  - **Connected on an older negotiated protocol** (v1.1 onward): the window works. The banner reads "The Jetty
    server is from an older version (X). Restart it to finish the update; every terminal ends." Buttons:
    **Restart Now…** and **Later**, which hides the banner for this window.
    - Built now as a pure decision `banner(link, negotiated)` (Task 5), tested with a two-version supported list.
      Unreachable in v1.0.
  - **Newer server:** unchanged ("Close it and start Jetty again"), still no button.
  - **Cost:** a second button, and the banner rules moved to `app/banner.rs` (`view.rs` is 842 lines).
  - *Alternative:* "Later" only hides the banner and leaves a window that can show nothing in v1.0.
- **D8. An ADR fixes the wire rules from 1.0 (next free number at landing; amends ADR-0012's "Wire evolution").**
  - `Hello` (`ClientMsg` variant 0), `Welcome` (`ServerMsg` variant 0) and `Incompatible` (variant 1) are frozen:
    same variant index, same fields, forever. `golden.rs` pins their bytes against literal arrays.
  - Negotiation per D5 and message order per D6.
  - **Append-only means new variants only.** Postcard encodes fields by position with no length, and framing rejects
    trailing bytes. So from 1.0 no field is appended to any message or nested type that a peer of the previous
    release decodes. A changed message is a new variant carrying a new struct; the old variant stays while a
    supported release still uses it.
  - **The sender gates by the negotiated version.** A new variant, including a new value of a nested enum, goes only
    to a peer whose negotiated version has it. An older peer fails the whole frame on an unknown variant: the client
    treats that as `ServerGone` (`conn.rs:315-319`), and the server drops the connection.
  - **Who supports what:** each client supports the previous release's version. Servers speak one version, and an
    older client meeting a newer server is told to restart Jetty (unchanged).
  - **Releases are recorded:** each release records its `PROTO_VERSION` in `jetty-protocol/src/lib.rs`'s version
    list, and the releasing rule gains that step (Task 11).
  - **Cost:** a v1.1 that wants to extend a message writes a new variant instead of a field.
  - *Alternative:* allow appended fields, with per-version decode structs in the client for every message that
    changed. Each change then costs a type per version and a mapping.
- **D9. The server follows `config.toml` live.**
  - `apps/server` calls `jetty_config::watch(&config_path(), …)` (inotify via notify; a thread blocked in a read)
    and maps each good reload to `LiveSettings` with the functions it already uses at start (`status_thresholds`,
    `shell_choice`, `main.rs:64-70, 398-402`). The result goes on a `crossbeam_channel` given in
    `ServerConfig::live`.
  - The router applies only the newest pending value.
    - `[status]`: every engine's thresholds are replaced (`StatusEngine::set_thresholds`). Deadlines are computed from
      them on every tick (`status.rs:296-321`), so running timers follow at once.
    - `kitty_protocol`, `scrollback_lines`, `shell` (with its fallbacks) and `shell_integration.enabled`: terminals
      started after the change. A running terminal keeps what it started with.
  - A file that fails to parse changes nothing in the server (logged at `warn`; every window already shows "Settings
    not applied").
  - **Cost:** a watcher thread in the server, a `ServerConfig` field (every test server gets `never()`), and one
    `select!` arm.
  - *Cheaper alternative:* only `[status]` and `kitty_protocol` (the audit's two). `scrollback_lines` and `shell`
    then still silently need a restart, although `settings.md` says the file is reloaded when it changes.
  - *Other alternative:* clients forward the server's settings in `SetPrefs`. That is a wire change, and nothing
    applies while no window is open.
- **D10. `[tray] enabled` and `[notifications] enabled` apply live (#119).**
  - The helper's watcher passes both. The service drops its icon when `tray.enabled` turns false (dropping it
    unregisters the item; Task 0 Step 8 checks) and starts one through an injected factory when it turns true. It
    does the same for the notification client if Task 0 confirms that enabling notifications live does nothing today
    (the notifier is created only when enabled at start, `apps/tray/src/main.rs:231-238`).
  - When both turn off, the helper says goodbye as at start. When the file turns either back on, the server
    restarts a helper that said goodbye (from D9's `LiveSettings::helper_wanted`), once, if a window with a workspace
    is open. `JETTY_TRAY=0` still wins.
  - Builds on `plan/tray-respawn` (it rewrites `helper.rs`) if that has landed by Task 7.
  - #119's third item (Resume label and menu pushed to a hidden icon) is not taken.
  - **Cost:** a tray factory port, one input, and one rule in `helper.rs`.
  - *Cheaper alternative:* the helper toggles its icon live while it runs. Re-enabling after a goodbye still needs
    the next launch (documented).
- **D11. Opacity stays as documented: a window opened at 1.0 stays opaque until it is reopened.**
  - Why:
    - winit can change transparency after creation only on some platforms (X11 sets it only at creation; Task 0
      Step 9 checks the pinned source).
    - egui-wgpu picks the surface's alpha mode when it creates the surface.
    - Making every window transparent-capable has a compositor cost (blending, losing direct scanout) that the
      latency and idle gates have not measured.
  - The notice "Opacity takes effect in new windows." (`app.rs:331-336`) stays. The closing task drafts a `perf`
    issue to measure always-transparent windows.
  - *Alternative:* create every window transparent-capable and clear with the configured alpha (one line in
    `apps/client`, at that unmeasured cost).
- **D12. The notice and the resize hint are overlays (#42).**
  - A non-interactive `egui::Area` at the bottom-left of the terminal area (the layout area, so it sits above a
    bottom tab bar), 8 points in, at most half the area's width, with the popup frame the toast uses.
  - The toast keeps the bottom-right corner. While a notice shows, the resize hint replaces it as today.
  - Clicks pass through to the terminal.
  - **Cost:** the overlay may cover the bottom-left cells for up to 6 s (`NOTICE_TIME`).
  - *Alternative:* reserve the notice line permanently (one row less for every terminal, always).
- **D13. The Overview offers "Move to New Workspace" and "Move to *repo* workspace" (#122, that item only).**
  - Both use `WorkspaceTarget::New` and `WorkspaceTarget::Repo`, which the server already resolves by terminal id
    (`overview_actions.rs:133-136`, `router/workspaces.rs:74-81`).
  - Same rule as the existing moves: not for the workspace's only terminal (`overview/actions.rs:96-105`).
  - *repo* only when the terminal has a repo (`ContextView`) and its workspace is not that repo's workspace (from the
    window's workspace list, `WorkspaceSummary::repo`).
  - The label is the toast's button text ("Move to *repo* workspace", `toast.rs:80`). No wire change.
- **D14. Detached terminals that send no OSC 7 keep their context (#96, that item only).**
  - Every fourth busy poll (2 s), the router observes the `/proc` folder of every live terminal that no window's
    workspace holds and that reports no folder (`observe_cwds`, `router.rs:905-914`).
  - **Cost:** one `/proc` readlink per such terminal per 2 s on the router thread. That is suspected cheap but not
    measured; the closing task drafts a `perf` note for W14 (#106, the router's poll costs).
  - *Alternative:* leave it, and keep the known limit in `docs/user/workspaces.md`.
- **D15. From #39, take two items that sit in files this plan already edits.**
  - `listener.rs` matches `Attach` twice, and the handshake deadline lives in the long-lived `SharedStream`
    (Task 4).
  - The missing `quit_all`-with-scratch test (Task 1).
  - Several #39 items look done on main: a hidden scratch terminal's selection is dropped (`app/scratch.rs:30-31`);
    a tab drag ends on `primary_released` (`app/windows.rs:237`); `quit_all` calls `record_closed`
    (`lifecycle.rs:447-453`). Task 0 re-checks them, and the closing task drafts a comment trimming #39.
  - The Measurement items belong to the performance wave. The rest stay on #39.
- **D16. Sequencing with the v1 performance wave** (`2026-12-06-v1-performance.md`).
  - Run after its W1 (dispatcher split, #99 and #50) lands, and before its measuring tasks (W5 onward) begin.
  - Task 0 checks W1. If it has not landed, each task adds at most one arm to `Router::command` and one to
    `ClientApp::run`, calling into this plan's own modules.

Smaller calls this plan makes itself:
- `EndWorkspace` for an unknown id, or one already ending, does nothing. Ending the last workspace with no other
  client lets the server exit as usual (`ServerMayExit`).
- The OK label of the end confirmation is "End Workspace", and the Cancel label is the dialog's usual one.
- "Later" closes the window the way Close Window does when it has no connection: no `Detach` is sent, since the
  server refused the window.
- `LiveSettings` values arriving faster than the router reads them are coalesced: the router takes the last one.

## Files by task

⚠ marks a file a parallel plan also edits (see Global Constraints). Paths are relative to the repo root. Line
numbers are main at c69a247 (`PROTO_VERSION` 15).

| Task | Creates | Modifies |
|---|---|---|
| 0 | — | this plan (rulings) |
| 1 | `crates/jetty-core/src/lifecycle/end.rs` | `crates/jetty-core/src/lifecycle.rs` (`mod end;` only), `crates/jetty-core/src/lifecycle/scratch.rs` (one test) |
| 2 | `crates/jetty-server/src/router/end_workspace.rs` | `crates/jetty-protocol/src/{messages.rs ⚠, lib.rs ⚠}`, `crates/jetty-protocol/tests/golden.rs ⚠`, `crates/jetty-server/src/router.rs ⚠` (`mod` line), `crates/jetty-server/src/router/commands.rs ⚠` (one arm; or W1's workspace dispatch), `crates/jetty-server/src/router/observers.rs ⚠` (one arm), `crates/jetty-server/tests/workspaces.rs` |
| 3 | `crates/jetty-ui/src/end_workspace.rs`, `crates/jetty-ui/src/overview/snapshots/*` (insta) | `crates/jetty-config/src/keys.rs` (action, count), `crates/jetty-ui/src/{lib.rs, menus.rs (Command), menus/entries.rs, palette.rs, workspaces.rs, app/keys.rs, app/commands.rs ⚠ (one arm), app/workspaces.rs, overview/actions.rs, overview/list.rs, overview/tests.rs}`, plus any action table Task 0 Step 5 finds |
| 4 | `crates/jetty-protocol/src/version.rs` | `crates/jetty-protocol/src/lib.rs ⚠`, `crates/jetty-protocol/tests/golden.rs ⚠`, `crates/jetty-server/src/listener.rs ⚠ (perf W4)`, `crates/jetty-server/tests/security.rs`, `crates/jetty-ui/src/conn.rs ⚠ (perf W4, W12)`, `crates/jetty-tray/src/conn.rs` |
| 5 | `crates/jetty-ui/src/app/banner.rs` | `crates/jetty-ui/src/app/view.rs ⚠` (banner code moves out; one call), `crates/jetty-ui/src/app.rs ⚠` (`mod banner;`, one field), `crates/jetty-ui/src/app/session.rs ⚠ (perf W4)` only if the negotiated version is read there |
| 6 | `crates/jetty-server/src/router/live_settings.rs`, `crates/jetty-server/tests/live_settings.rs` | `crates/jetty-core/src/status.rs` (`set_thresholds`), `crates/jetty-server/src/{lib.rs ⚠, router.rs ⚠, router/status.rs}`, `crates/jetty-server/tests/common/mod.rs ⚠ (perf W9, W10)`, `apps/server/src/main.rs ⚠ (perf W4; tray-respawn)` |
| 7 | — | `crates/jetty-tray/src/{service.rs, ports.rs, lib.rs}`, the service's tests, `apps/tray/src/main.rs ⚠ (tray-respawn)`, `crates/jetty-server/src/helper.rs ⚠ (tray-respawn)`, `crates/jetty-server/src/router/live_settings.rs`, `crates/jetty-server/tests/overview.rs ⚠ (tray-respawn)` |
| 8 | `crates/jetty-ui/src/app/notice.rs` | `crates/jetty-ui/src/app/view.rs ⚠` (the two panels go; one call), `crates/jetty-ui/src/app.rs ⚠` (`mod notice;`) |
| 9 | — | `crates/jetty-ui/src/overview/{actions.rs, list.rs, overlay.rs (only if it passes the workspace list), tests.rs}` |
| 10 | — | `crates/jetty-server/src/router/context.rs`, `crates/jetty-server/src/router.rs ⚠` (one call in the poll), `crates/jetty-server/tests/context.rs` |
| 11 | `docs/adr/NNNN-protocol-versions-from-1-0.md` | `docs/adr/0012-feedback-tuned-push-protocol.md` (status line only), `docs/rules/process/releasing.md` (one step), `docs/user/{settings.md, workspaces.md, notifications-and-tray.md, keyboard.md}`, the spec (§5.2, §5.3, §7.9 notes), this plan (results) |

## Global Constraints

- **Standards in full** (`docs/engineering/standards.md`):
  - `jetty-core` stays pure: `end_workspace` and `set_thresholds` do no I/O.
  - `thiserror` in libraries, `anyhow` only in `apps/*`, `tools/*` and tests; no `unwrap`/`expect` outside tests
    except documented invariants.
  - Rustdoc on public items; `#[non_exhaustive]` on new public protocol types.
  - `jetty-server` gains no dependency on `jetty-config`. Check: `cargo tree -p jetty-server -e normal | grep -c
    jetty-config` prints 0.
  - New behavior goes in new modules. A file over about 400 lines gets no new logic beyond one call or one arm.
- **Vocabulary (ADR-0006):** window, workspace, tab, terminal, session. **UI copy (exact):** "End Workspace…" (menu
  and switcher), "End Workspace" (palette, Overview row, OK button), "Restart Now…", "Later", "Move to New
  Workspace", "Move to *repo* workspace" (the toast's text), and the banner texts in D7.
- **Gate (features first, owner decision 2026-12-07):** `scripts/check.sh` before every commit and after every
  rebase, and nothing else. No benchmark, windowed gate, latency probe or GUI started by an agent. Name the counts
  ("Passed: N, Failed: 0" per test binary). Show every new test failing once before it passes.
- **Hot paths (standards §1.4, §6):**
  - Nothing new runs in a PTY read loop or the renderer.
  - The notice overlay allocates nothing per frame: it draws from the `String` stored when the notice arrived, and
    from the `&'static` hint.
  - `LiveSettings` are applied on the router thread from a channel, never with a lock held across I/O. The watcher's
    file read and parse run on notify's thread.
  - The unshown-terminal folder poll (D14) runs at most every 2 s, one readlink per terminal that needs it.
  - A cost suspected but not measured becomes a drafted `perf` issue (Task 11).
- **Wire evolution (ADR-0012; D8 from 1.0):**
  - This plan bumps `PROTO_VERSION` **once**, in Task 2, to main + 1 at landing (15 on main at c69a247; re-derive
    it at landing).
  - Its only wire change is the appended `ClientMsg::EndWorkspace { workspace: WorkspaceId }`. No `ServerMsg`
    changes. No handshake message changes.
  - Task 4 changes the server's answer to a newer client (`Welcome` at its own version instead of `Incompatible`).
    That ships in the same bump; the version list in `lib.rs` says "16: `EndWorkspace`; servers negotiate (D5)".
  - Update `golden.rs` (`client_messages_are_pinned`, the `proto_version_is_*` test) and the "appended in" doc list
    in `messages.rs` in the same commit.
- **Shared with the v1 performance wave** (`2026-12-06-v1-performance.md`):
  - W1 (dispatcher split): `crates/jetty-server/src/router/{commands.rs, workspaces.rs, overview_actions.rs,
    observers.rs}`, `crates/jetty-server/src/router.rs`, `crates/jetty-ui/src/app/commands.rs`,
    `crates/jetty-ui/src/app.rs` and the `app/` modules that receive arms.
  - W2–W4 (on `plan/v1-perf-wave`, unlanded at c69a247; the latency trace):
    - `crates/jetty-server/src/{listener.rs, lib.rs, router.rs, session.rs}`;
    - `crates/jetty-ui/src/{conn.rs, app.rs, app/session.rs}`;
    - `apps/server/src/main.rs`, `apps/client/src/main.rs`;
    - `crates/jetty-server/tests/common/mod.rs`.
  - W9: `crates/jetty-server/tests/common/mod.rs`. W10: `crates/jetty-server/src/{router.rs, router/commands.rs}`
    and `tests/common/mod.rs`. W12: `crates/jetty-ui/src/conn.rs`.
  - **Rules:**
    - Run after W1 lands and before W5 starts (D16).
    - Keep every edit to a shared file a small, separable hunk.
    - Whichever lands second rebases and re-runs the gate.
    - Never base work on another session's unlanded branch.
- **Other sessions' branches at c69a247:**
  - `plan/tray-respawn` rewrites `crates/jetty-server/src/helper.rs`, touches `apps/server/src/main.rs`,
    `apps/tray/src/main.rs`, `router.rs`, `router/observers.rs` and `tests/overview.rs`, and adds an ADR. Task 7
    waits for it, or builds the rule on today's `helper.rs` and records a ruling.
  - `plan/italic-overhang` touches only `jetty-render` and docs; there is no overlap.
- **ADR numbers** are taken at landing (next free in `docs/adr/`; 0025 is the highest on main at c69a247, and
  `plan/tray-respawn` also claims one).

## Review Focus

1. **Ending the wrong thing, or too much.** Examples: ending a workspace another window shows; ending a detached
   one; ending this window's in switcher mode with and without another detached workspace; ending the only
   workspace; ending while a terminal exits on its own; pressing Cancel. A person expects only that workspace's
   terminals to end, every session to appear in Recently closed with its last folder, their other windows
   untouched, and nothing to end on Cancel.
   → Task 1 `end_workspace_*` tests; Task 2 `end_workspace_shown_elsewhere_closes_that_window`,
   `end_workspace_in_switcher_mode_keeps_the_window`, `end_detached_workspace_closes_no_window`; Task 3
   `cancel_sends_nothing`.
2. **A running agent ended without a question.** The confirmation must always show, and "(running)" must mark what
   the busy flag knows. Task 0 Step 3 records what the busy flag misses, and the user docs say it.
   → Task 3 `end_confirmation_lists_running_terminals` (snapshot).
3. **Builds of different versions meeting.**
   - A v1.0 client with a pre-1.0 server: Restart Now… / Later.
   - A pre-1.0 dev client with a v1.0 server: `Incompatible`, "close this window".
   - A future client announcing a newer version to a v1.0 server: `Welcome` at v1.0, then `Attach` works.
   - A frozen handshake byte changed by accident.
   → Task 4 `newer_client_is_welcomed_at_the_servers_version`, `older_client_gets_incompatible`,
   `attach_after_welcome_is_accepted`, `handshake_messages_are_frozen`, the `pick_proto` table; Task 5
   `older_server_offers_restart_now_and_later`.
4. **A settings reload the server mishandles.** A bad file, `[status]` changed while a command is running,
   `kitty_protocol` turned off with terminals open, the tray turned off and on again, `JETTY_TRAY=0`. A person
   expects running terminals not to change what they started with (except status timing), and no helper restart
   loop.
   → Task 6 `status_thresholds_follow_the_file`, `kitty_off_applies_to_new_terminals_only`,
   `bad_file_changes_nothing`; Task 7 `tray_off_then_on_restarts_the_helper_once`, `jetty_tray_0_wins`.
5. **Overlays that still reflow, or that cover what matters.** Entering resize mode or getting a notice must not
   resize any pane (no SIGWINCH, the selection kept). The notice must not swallow clicks, and must not hide the
   repo-offer toast.
   → Task 8 `chrome_leaves_the_same_area_with_a_notice_or_the_resize_hint`, `notice_is_not_interactable`.

---

### Task 0: Pre-flight (no commit)

Check these claims against main before Task 1. A claim that turns out false is a ruling in the ledger, and if a
decision rests on it, that decision goes back to the owner.

- [ ] **Step 1: What landed.**
  - `git log main --oneline -30`. Record whether these landed: the perf wave's W1 (`#[expect(clippy::too_many_lines)]`
    still on `Router::command`, `router/commands.rs:95-99`, and `ClientApp::run`, `app/commands.rs:22-27`) and
    W2–W4; `plan/tray-respawn`; `plan/italic-overhang`; any menus-and-dialogs or pointer-drag branch.
  - Record the current `PROTO_VERSION` (`crates/jetty-protocol/src/lib.rs`).
  - **W1 landed:** use its layout. `EndWorkspace` goes in the workspace dispatch, and Tasks 2 and 3 add their arms
    where W1 put workspace commands.
  - **W1 not landed:** each task adds one arm to each big dispatcher, calling this plan's modules (D16). Tell the
    owner that W1 should land first if they prefer that order.
- [ ] **Step 2: Layout.** Confirm or record where these moved:
  - `Model::end_terminals`, `end_one`, `retire_if_empty`, `quit_all` (`lifecycle.rs:364-470, 143-169`), `detached()`
    (`lifecycle/overview.rs:11`), `switch_window` (`lifecycle/workspaces.rs:185`).
  - `Router::end_everything` (`router.rs:415-419`), `observe_cwds` (`:905-914`), `record_scratch_cwd_if_emptied`
    (`:919`), `switch_workspace` and `set_prefs` (`router/workspaces.rs:96`), `empty_window_command`
    (`router/observers.rs:193`), `run`/`next` (`router.rs:331-409`).
  - `handshake` (`listener.rs:68-148`), `Connection::new` and `handle` (`conn.rs:189-361`), the tray's handshake
    (`jetty-tray/src/conn.rs:57-80`), `banner`/`incompatible_banner` (`app/view.rs:63-120`), the notice panels
    (`view.rs:152-156, 224-240`).
  - `ServerConfig` (`jetty-server/src/lib.rs:56-109`), and the server's settings load and `ServerConfig` build
    (`apps/server/src/main.rs:394-458`).
- [ ] **Step 3: The close-confirmation question (audit).** Does the close confirmation fire for every agent or
  non-shell foreground program, or only on the busy flag? Read the code and record the answer as a ruling. At
  planning time, reading main gave this:
  - The client asks only when its busy flag for a closed terminal is set (`close_question`,
    `app/commands.rs:411-422`, through `is_busy`, `:261`).
  - The flag is `!shell_owns`: the terminal's foreground process group is not its root process, or the terminal
    runs a launch's command (`router.rs:827-831`, `router/status.rs:95-100`, `jetty-pty/src/io.rs:244-250`). So any
    program run from the shell counts, agents included, and so does a profile whose command is the agent (R22).
  - Gaps:
    1. A program that replaced the shell with `exec` never counts.
    2. The flag is a 500 ms poll (`BUSY_POLL`, `router.rs:69`), so a program started less than one poll ago may not
       count yet.
    3. A detected agent that is not the foreground job (run in the background) does not count.
    4. The client has flags only for its own workspace's terminals (`poll_busy` iterates `c.terms`). The Overview's
       End uses `OverviewTerminal.busy`, which covers every terminal.
  - Confirm with one throwaway test, not committed: in `crates/jetty-server/tests/status.rs`'s harness, a terminal
    running `exec sleep 30` reports `ForegroundBusy { busy: false }`.
  - Record the answer. The gaps become an issue draft (Task 11), not code in this plan.
- [ ] **Step 4: Postcard and framing.**
  - `FrameReader::read_msg` rejects trailing bytes (`framing.rs:87-90`). Confirm with a throwaway test: a `Hello`
    frame with 4 extra bytes is refused. Record the result for the ADR (D5, D8).
  - Variant indices: `ClientMsg::Hello` = 0, `ServerMsg::Welcome` = 0, `Incompatible` = 1.
- [ ] **Step 5: Action tables.** `grep -rn 'RenameWorkspace' crates/jetty-ui/src crates/jetty-config/src` lists
  every table an action appears in (`keys.rs` `actions!`, `Action::ALL.len() == 52` at `:350`, the palette label
  `palette.rs:120`, `app/keys.rs:322`, `menus/entries.rs:286`, `app/empty_window.rs:234`, help or shortcuts if any).
  Task 3 adds `EndWorkspace` to each.
- [ ] **Step 6: egui 0.38.** Check in `~/.cargo/registry/src/*/egui-0.38.0`:
  - `ComboBox::show_ui` entries can be added after a separator (the switcher already does this,
    `workspaces.rs:183-186`).
  - Whether `Response::context_menu` works inside a `ComboBox` popup (for D4's alternative only).
  - `Area::interactable(false)` lets clicks through (it is already used for pane overlays, `app/modes.rs:27-31`).
- [ ] **Step 7: Status thresholds.** `StatusEngine` stores `t: StatusThresholds` and computes every deadline from it
  on each call (`jetty-core/src/status.rs:198, 296-321, 366`), so `set_thresholds` needs no timer bookkeeping.
  `StatusBoard::new` copies the thresholds into each new engine (`router/status.rs:56-66`).
- [ ] **Step 8: Tray.**
  - Does dropping `SniTray`/`StatusNotifier` unregister the item from the watcher (read `jetty-dbus`)? If not,
    Task 7 adds an explicit stop.
  - Does enabling `[notifications] enabled` live do anything when the helper started with it off? (The notifier is
    created only when enabled, `apps/tray/src/main.rs:231-238`.)
  - Record both results. D10 covers what they show.
- [ ] **Step 9: winit 0.30.13 transparency.** Read `Window::set_transparent`'s platform notes in the pinned winit,
  and egui-wgpu 0.38's choice of `CompositeAlphaMode`. Record them for D11. If both allow a runtime switch on
  Wayland and X11 with no surface rebuild, tell the owner (D11 could become live). Otherwise D11 stands.
- [ ] **Step 10: #39 status.** Re-check the items D15 says are done (`app/scratch.rs:30`, `app/windows.rs:237`,
  `lifecycle.rs:447-453`) and the two this plan takes (`listener.rs:119-135`; no `quit_all` test with a scratch
  terminal, `grep -rn 'fn .*quit_all' crates/jetty-core/src`).
- [ ] **Step 11: Overview inputs.** Does the window (and an empty window) receive `ServerMsg::Workspaces` with
  `WorkspaceSummary::repo`, for D13's "not already that repo's workspace" rule? If an empty window does not, offer
  *repo* whenever the terminal has a repo, and confirm the server leaves a terminal already in its repo's workspace
  where it is (`router/workspaces.rs:401`).
- [ ] **Step 12: Base counts.** `scripts/check.sh`: record Passed, Failed and Ignored per test binary.

### Task 1: `Model::end_workspace` (pure)

**Files:** create `crates/jetty-core/src/lifecycle/end.rs`; modify `crates/jetty-core/src/lifecycle.rs` (`mod end;`
only) and `crates/jetty-core/src/lifecycle/scratch.rs` (one test, D15).

**Interfaces (Produces):**
```rust
impl Model {
    /// Ends workspace `ws`: every terminal of its tabs, then its scratch terminal, each recorded in Recently closed
    /// (their running command kept, as for a close). The workspace is removed; the window showing it, if any, gets
    /// `CloseWindow` (the router first switches a switcher-mode window away, D2). Unknown `ws`: no effects.
    pub fn end_workspace(&mut self, ws: WorkspaceId, now_unix: u64) -> Vec<Effect>;
}
```
- Built on `end_terminals(&ts, now_unix, true)` with `ts` = the tabs' terminals in tab order, then the scratch
  terminal. Do not add a second retire path: the last tab's removal runs `retire_if_empty`, which ends the scratch
  terminal and closes the window.

- [ ] **Step 1: Failing tests** in `lifecycle/end.rs` (state from `test_support::two_windows` and the scratch
  helpers that `scratch.rs::closing_last_tab_ends_the_scratch_too` uses):
  - `end_workspace_ends_every_terminal_once`: a workspace with two tabs (one split) and a scratch terminal. Exactly
    one `KillTerminal` per terminal; one Recently closed record per terminal; one `PersistRecentlyClosed`;
    `CloseWindow(w)` for its window; the workspace gone from `workspaces()`.
  - `end_workspace_leaves_other_workspaces_alone`: the other window's workspace, terminals and view are unchanged,
    with no `WorkspaceChanged` for it.
  - `end_detached_workspace_closes_no_window`: detach it first. No `CloseWindow`; it is gone from `detached()`.
  - `end_the_last_workspace_lets_the_server_exit`: the only workspace. `ServerMayExit` is among the effects, and
    `should_exit(0)` is true.
  - `end_unknown_or_ended_workspace_does_nothing`: an unknown id, and the same id twice. The second call returns no
    effects.
  - `end_workspace_records_running_commands`: a terminal with a running command (as
    `command.rs::quit_all_records_running_commands` sets one up) keeps it in its record.
  - In `scratch.rs`: `quit_all_ends_and_records_the_scratch_terminal` (#39).
- [ ] **Step 2:** `cargo test -p jetty-core`: FAIL (`end_workspace` does not exist). Show it once.
- [ ] **Step 3: Implement.**
- [ ] **Step 4:** `cargo test -p jetty-core` passes; name the counts. `scripts/check.sh`.
- [ ] **Step 5: Commit** `feat(jetty-core): end a workspace and record its sessions`.

### Task 2: `EndWorkspace` on the wire and in the router (the one `PROTO_VERSION` bump)

**Files:**
- Modify `crates/jetty-protocol/src/messages.rs`: append the variant last, documented "Ends a workspace: every
  terminal of it ends and its sessions go to Recently closed (spec §5.2). Appended in `PROTO_VERSION` N." Add it to
  the appended-variants list in the tests.
- Modify `lib.rs` (the version and its list entry) and `tests/golden.rs`.
- Create `crates/jetty-server/src/router/end_workspace.rs`. Modify `router.rs` (`mod` line), `router/commands.rs`
  (one arm, or W1's workspace dispatch) and `router/observers.rs` (one arm in `empty_window_command`).
- Tests: `crates/jetty-server/tests/workspaces.rs`.

**Interfaces:**
```rust
// jetty-protocol, ClientMsg (appended last):
EndWorkspace { workspace: WorkspaceId },

// jetty-server, router/end_workspace.rs:
impl Router {
    /// `EndWorkspace` from connection `w` (D1, D2): notes the terminals' folders (`observe_cwds`), switches a
    /// switcher-mode window showing it to the most recently detached other workspace, then applies
    /// `Model::end_workspace`. Unknown ids do nothing.
    pub(super) fn end_workspace(&mut self, w: WindowId, ws: WorkspaceId);
}
```

- [ ] **Step 1: Failing tests:**
  - `golden.rs`: the `proto_version_is_*` test gets the new number. `client_messages_are_pinned` gains
    `EndWorkspace { workspace: WorkspaceId(7) }` with its bytes.
  - `tests/workspaces.rs` (helpers `attach_with_two_tabs`, `detached_workspace`, `set_mode`, `wait_entry` already
    build the state):
    - `end_workspace_shown_elsewhere_closes_that_window`: client A ends client B's workspace. B gets
      `WindowClosed`. A's view is unchanged. The workspace list drops it. `ClosedSessions` gains B's terminals.
    - `end_detached_workspace_closes_no_window`: nobody gets `WindowClosed`; the list drops it.
    - `end_workspace_in_switcher_mode_keeps_the_window`: A is in switcher mode with a detached workspace D, and ends
      its own workspace. A gets D's `Workspace` view and no `WindowClosed`.
    - `end_own_workspace_in_window_mode_closes_the_window`: A gets `WindowClosed`.
    - `end_workspace_records_last_folders`: a shell that ran `cd /tmp` without OSC 7 (as `tests/context.rs`
      `proc_observed_cd_is_located` sets up) has `/tmp` in its Recently closed record.
  - `tests/overview.rs`: `empty_window_can_end_a_workspace`: an empty window's `EndWorkspace` ends a detached
    workspace.
- [ ] **Step 2:** `cargo test -p jetty-protocol -p jetty-server`: FAIL. Show it once.
- [ ] **Step 3: Implement.** Bump `PROTO_VERSION` to main + 1 (re-derive at landing).
- [ ] **Step 4:** `scripts/check.sh` passes; name the counts.
- [ ] **Step 5: Commit** `feat(jetty-protocol,jetty-server): EndWorkspace ends a workspace from any window`.

### Task 3: End Workspace in the menu, palette, switcher and Overview

**Files:**
- `crates/jetty-config/src/keys.rs`: `EndWorkspace => "end_workspace", "End this window's workspace (unbound by
  default)."`, and the count becomes 53.
- Create `crates/jetty-ui/src/end_workspace.rs`, holding the pure question text and the dialog.
- Modify `menus.rs` (`Command::EndWorkspace(WorkspaceId)`), `menus/entries.rs`, `palette.rs`, `workspaces.rs` (the
  switcher entry), `app/keys.rs`, `app/commands.rs` (one arm), `app/workspaces.rs` (the handler),
  `overview/actions.rs` (`RowAction::EndWorkspace`), `overview/list.rs` (label) and `overview/tests.rs`.

**Interfaces:**
```rust
/// The question End Workspace asks: the workspace's name, then one line per tab (or terminal) that ends, "(running)"
/// after busy ones, and the Scratch Terminal. `lines` are (title, busy).
pub fn end_question(name: &str, lines: impl IntoIterator<Item = (String, bool)>, scratch: Option<bool>) -> String;
```
- **Menu and palette:** `Command::EndWorkspace(ws.id)` opens
  `Dialog::Confirm { text: end_question(..), ok: "End Workspace", then: Confirmed::Send(vec![EndWorkspace { .. }]) }`.
  Busy comes from `self.busy` for this window's tabs and scratch terminal.
- **Overview:** `RowAction::EndWorkspace` on `Row::Workspace` rows of every place gives
  `Outcome::Confirm { text: end_question(..) from the OverviewWorkspace, then: EndWorkspace }`.
- **Switcher:** "End Workspace…" after New Workspace returns `Command::EndWorkspace(<here>)`.

- [ ] **Step 1: Failing tests:**
  - `jetty-config`: `end_workspace_action_parses_and_is_unbound`; `default_bindings_match_spec` with 53 actions.
  - `end_workspace.rs`: `end_confirmation_lists_running_terminals` (insta snapshot: two tabs, one busy, a busy
    scratch terminal); an empty workspace says "There are no terminals." as `quit_all_text` does.
  - `menus/tests.rs`: the Workspace menu has "End Workspace…" after Rename Workspace…, disabled without a workspace
    (update its insta snapshot).
  - `overview/tests.rs`: `workspace_rows_offer_end_workspace` (detached, other window, here); its outcome is a
    `Confirm` whose `then` is `EndWorkspace { workspace }`; the label is "End Workspace".
  - App glue, in the `app/test_support.rs` harness: `end_workspace_command_asks_first` (dialog open, nothing sent);
    `cancel_sends_nothing`; `confirm_sends_end_workspace`.
  - `workspaces.rs`: `palette_has_end_workspace_action`, through the action label table.
- [ ] **Step 2:** `cargo test -p jetty-config -p jetty-ui`: FAIL. Show it once.
- [ ] **Step 3: Implement.**
- [ ] **Step 4:** `scripts/check.sh` passes; name the counts.
- [ ] **Step 5: Commit** `feat(jetty-config,jetty-ui): End Workspace in the menu, palette, switcher and Overview`.

### Task 4: Protocol version negotiation

**Files:**
- Create `crates/jetty-protocol/src/version.rs`; modify `lib.rs` (`pub mod version;` and re-exports) and
  `tests/golden.rs`.
- `crates/jetty-server/src/listener.rs` and `tests/security.rs`.
- `crates/jetty-ui/src/conn.rs`.
- `crates/jetty-tray/src/conn.rs`.

**Interfaces:**
```rust
// jetty-protocol/src/version.rs
/// The protocol versions this build speaks, newest first. v1.0 speaks one (ADR NNNN: each client also speaks the
/// previous release's from v1.1; servers speak one).
pub const SUPPORTED_PROTOS: &[u32] = &[PROTO_VERSION];
/// The server's pick for a client whose newest version is `client_newest`: the newest of `ours` not above it.
#[must_use] pub fn pick_proto(ours: &[u32], client_newest: u32) -> Option<u32>;
/// Whether a client speaking `ours` accepts the server's `chosen`.
#[must_use] pub fn accepts(ours: &[u32], chosen: u32) -> bool;

// jetty-ui/src/conn.rs
impl<T: Transport> Connection<T> {
    /// The negotiated protocol version once `Welcome` was accepted; `None` before.
    pub fn proto(&self) -> Option<u32>;
}
```
- **Server:** `pick_proto(SUPPORTED_PROTOS, hello.proto)`. `Some(p)` → `Welcome { proto: p }`. `None` →
  `Incompatible { server_proto: PROTO_VERSION }`.
- **#39 fold:** match `Attach` once (bind its fields in the first match), and keep the handshake deadline local to
  the handshake: clear it before `client::start`, as now, but without storing it in the long-lived `SharedStream`
  if Task 0 finds a simple way. If the deadline must stay where it is, record a ruling.
- **Client:** `handle` takes the supported list as a parameter (production passes `SUPPORTED_PROTOS`) and stores the
  accepted version in `Shared` (an `AtomicU32`; 0 = none). `ConnState` does not change shape.
- **Tray:** accept `Welcome` through `accepts(SUPPORTED_PROTOS, proto)` instead of `== PROTO_VERSION`.
- **D6:** no write gate. The doc comment on `Connection::new` states the ADR's rule for multi-version clients.

- [ ] **Step 1: Failing tests:**
  - `version.rs` table `pick_proto_picks_the_newest_common_version`:
    - `ours = [16]`: client 16 → `Some(16)`; 20 → `Some(16)`; 15 → `None`.
    - `ours = [20, 16]` (a v1.1 build): 16 → 16; 18 → 16; 20 → 20; 25 → 20; 15 → `None`.
    - `accepts([20, 16], 16)` is true; `accepts([20, 16], 18)` is false.
  - `golden.rs` `handshake_messages_are_frozen`: `Hello { proto: 16, client_version: "1.0.0" }`,
    `Welcome { proto: 16, server_version: "1.0.0" }` and `Incompatible { server_proto: 16, server_version: "1.0.0" }`
    framed, compared with literal byte arrays written in the test (never regenerated).
  - `tests/security.rs` (helper `send_hello` builds the raw socket state):
    - `newer_client_is_welcomed_at_the_servers_version`: `Hello { proto: PROTO_VERSION + 5 }` →
      `Welcome { proto: PROTO_VERSION }`.
    - `attach_after_welcome_is_accepted`: a client that reads `Welcome` before sending `Attach` gets its `Workspace`
      (the v1.1 order, D6).
    - `older_client_gets_incompatible`: `PROTO_VERSION - 1` → `Incompatible { server_proto: PROTO_VERSION }`.
      Rename or keep `incompatible_proto_gets_incompatible` (`:131`) for the older case.
  - `conn.rs`:
    - `welcome_at_a_supported_older_version_is_accepted`: `handle` with `[P, P - 3]` and `Welcome { P - 3 }` →
      `Ready`, `proto() == Some(P - 3)`.
    - `welcome_at_an_unsupported_version_is_incompatible`: `Welcome { P - 1 }` with `[P]` → `Incompatible`.
    - `proto_is_none_before_welcome`.
  - `jetty-tray` conn tests: a `Welcome` at the server's version is accepted (existing test, now through `accepts`).
- [ ] **Step 2:** `cargo test -p jetty-protocol -p jetty-server -p jetty-ui -p jetty-tray`: FAIL. Show it once.
- [ ] **Step 3: Implement.**
- [ ] **Step 4:** `scripts/check.sh` passes; name the counts.
- [ ] **Step 5: Commit** `feat(jetty-protocol,jetty-server,jetty-ui,jetty-tray): negotiate the protocol version at the handshake`.

### Task 5: "Restart now" or "Later"

**Files:** create `crates/jetty-ui/src/app/banner.rs` (the banner rules, moved from `view.rs:50-120` and extended);
modify `crates/jetty-ui/src/app/view.rs` (draws two buttons; one call into `banner`) and `crates/jetty-ui/src/app.rs`
(`mod banner;`, and a `restart_later: bool` field for hiding the v1.1 banner).

**Interfaces:**
```rust
pub(super) enum BannerAction { None, Reconnect, RestartNowOrLater { closes_window: bool } }
/// What the banner shows for `link`, given the negotiated version (`None` before `Welcome`) and whether the user
/// chose Later on a connected window.
pub(super) fn banner(link: &LinkStatus, negotiated: Option<u32>, later: bool) -> Option<(String, BannerAction)>;
```
- **Incompatible, server older:** the D7 text, with `RestartNowOrLater { closes_window: true }`.
- **Ready, with `negotiated < PROTO_VERSION`:** the D7 v1.1 text, with `RestartNowOrLater { closes_window: false }`,
  unless `later`.
- **Restart Now…** opens `restart_server_dialog()` as today. **Later** closes the window (`closes_window`) or sets
  `restart_later`.

- [ ] **Step 1: Failing tests** in `banner.rs` (move `banner_offers_restart_only_for_an_older_server`, `view.rs:800`,
  and its helpers here):
  - `older_server_offers_restart_now_and_later`: the exact text and `closes_window: true`.
  - `newer_server_offers_no_button` (unchanged text).
  - `connected_on_an_older_protocol_offers_later_that_hides`: `Ready` with `negotiated = P - 1` →
    `closes_window: false`; with `later = true` → `None`.
  - `connected_on_this_protocol_shows_nothing`: `negotiated = P` → `None`.
  - App glue: `later_closes_a_refused_window` (the harness records `ViewportCommand::Close`; no `Detach` is sent).
- [ ] **Step 2:** `cargo test -p jetty-ui banner`: FAIL. Show it once.
- [ ] **Step 3: Implement.**
- [ ] **Step 4:** `scripts/check.sh` passes; name the counts.
- [ ] **Step 5: Commit** `feat(jetty-ui): an older server offers Restart Now or Later`.

### Task 6: The server follows `config.toml` live

**Files:**
- `crates/jetty-core/src/status.rs` (`StatusEngine::set_thresholds`).
- `crates/jetty-server/src/lib.rs` (`LiveSettings`, `ServerConfig::live`).
- Create `router/live_settings.rs`. Modify `router.rs` (fields read by `base_spec` stay where they are; one `Wake`
  variant and one `select!` arm) and `router/status.rs` (`StatusBoard::set_thresholds`).
- `tests/common/mod.rs` (`live: never()` by default; a `TestServer` that keeps the sender for the new test file).
- Create `tests/live_settings.rs`.
- `apps/server/src/main.rs` (the watcher and the mapping).

**Interfaces:**
```rust
// jetty-core
impl StatusEngine { /// Replaces the time limits; the next tick applies them to running timers.
    pub fn set_thresholds(&mut self, t: StatusThresholds); }

// jetty-server
/// What the server applies while it runs when `config.toml` changes (D9).
#[derive(Clone, Debug)]
pub struct LiveSettings {
    pub shell: Vec<String>, pub fallback_shells: Vec<Vec<String>>,
    pub scrollback: usize, pub kitty_keyboard: bool, pub shell_integration: bool,
    pub status: StatusThresholds,
    /// `[notifications] enabled || [tray] enabled` (Task 7).
    pub helper_wanted: bool,
}
pub struct ServerConfig { /* … */ pub live: Receiver<LiveSettings> }

// apps/server
fn live_settings(s: &jetty_config::Settings) -> jetty_server::LiveSettings;
```
- The composition root starts the watcher after the lock and the listener (a second server exits before watching).
  A reload error is logged at `warn` and sends nothing.

- [ ] **Step 1: Failing tests:**
  - `jetty-core` `set_thresholds_applies_to_a_running_command`: an engine with `long_running = 10 s` and a command
    started at t0. After `set_thresholds(long_running = 1 s)`, a tick at t0 + 2 s reports Working; without it, not.
  - `tests/live_settings.rs` (state as in `tests/status.rs`'s long-running test and `tests/kitty_keyboard.rs`):
    - `status_thresholds_follow_the_file`: with `long_running` sent as 1 s, a terminal running `sleep 5` becomes
      Working well before the default 10 s. Wait with a timeout, no sleeps.
    - `kitty_off_applies_to_new_terminals_only`: after `kitty_keyboard: false`, a new tab's `CSI ? u` gets no reply,
      while the first terminal still answers.
    - `scrollback_and_shell_apply_to_new_terminals`: a new tab runs the new `shell` (a script printing a marker).
    - `bad_file_changes_nothing`: covered in `apps/server` (nothing is sent on `Err`), unit-tested on the mapping
      callback.
  - `apps/server` `live_settings_maps_every_field`.
- [ ] **Step 2:** `cargo test -p jetty-core -p jetty-server -p jetty-server-app` (`apps/server`'s package): FAIL. Show it once.
- [ ] **Step 3: Implement.**
- [ ] **Step 4:** `scripts/check.sh` passes; name the counts. `cargo tree -p jetty-server -e normal | grep -c
  jetty-config` prints 0.
- [ ] **Step 5: Commit** `feat(jetty-core,jetty-server): the server follows config.toml live`.

### Task 7: The tray and notifications follow the file live (#119)

**Files:**
- `crates/jetty-tray/src/{ports.rs, service.rs, lib.rs}` and the service's tests.
- `apps/tray/src/main.rs`.
- `crates/jetty-server/src/helper.rs` (rebased on `plan/tray-respawn` if it landed) and `router/live_settings.rs`.
- `crates/jetty-server/tests/overview.rs`.

**Interfaces:**
```rust
// jetty-tray/src/ports.rs
/// Starts the tray icon or the notification client on demand (the bus lives in the composition root).
pub trait Starter<T> { fn start(&self) -> Option<T>; }

// TrayService gains: Inputs::enabled: Receiver<(bool /* notifications */, bool /* tray */)>
// jetty-server/src/helper.rs
impl Helper { /// The file wants a helper: launch one if the last said goodbye and a window is open (once per change).
    pub(crate) fn wanted(&mut self, on: bool, now: Instant); }
```
- `tray` false → `self.tray = None` (unregister, per Task 0 Step 8). True with none → `Starter::start`, then push
  the current model.
- Notifications the same way if Task 0 Step 8 found the gap.
- Both off → say goodbye, as at start.

- [ ] **Step 1: Failing tests:**
  - Service:
    - `tray_off_drops_the_icon`.
    - `tray_on_starts_one_and_pushes_the_current_model` (a fake starter counts calls).
    - `both_off_says_goodbye`.
    - `notifications_on_starts_the_client` (only if Step 8 found the gap).
  - `tests/overview.rs` (fake helper launcher, as the existing helper tests build it):
    - `tray_off_then_on_restarts_the_helper_once`: goodbye, then `helper_wanted = true` → exactly one launch; a
      second `true` → none.
    - `jetty_tray_0_wins`: no launcher configured → no launch.
- [ ] **Step 2:** `cargo test -p jetty-tray -p jetty-server`: FAIL. Show it once.
- [ ] **Step 3: Implement.**
- [ ] **Step 4:** `scripts/check.sh` passes; name the counts.
- [ ] **Step 5: Commit** `feat(jetty-tray,jetty-server): the tray icon and notifications follow the file live`.

### Task 8: Notices and the resize hint as overlays (#42)

**Files:** create `crates/jetty-ui/src/app/notice.rs` (`draw_notice`, the hint text moved from `view.rs:165`);
modify `crates/jetty-ui/src/app/view.rs` (remove `notice_panel` and its two uses, `:152-156, 224-240`; one call)
and `crates/jetty-ui/src/app.rs` (`mod notice;`).

- The Area is anchored at `geom.area.left_bottom() + vec2(8, -8)`, falling back to the screen rect when the
  geometry is not valid. `pivot(LEFT_BOTTOM)`, `interactable(false)`, `Order::Foreground`, max width half the area.
  It keeps `request_repaint_after` for the notice's expiry.

- [ ] **Step 1: Failing tests** in `notice.rs`, using the `app/test_support.rs` harness's `frame_in`:
  - `chrome_leaves_the_same_area_with_a_notice_or_the_resize_hint`: run `chrome(ui)` and record
    `ui.available_rect_before_wrap()`. Do it with no notice, with `show_notice("x")`, and with `resize_mode` set.
    All three rects are equal. This fails today: the bottom panel takes height.
  - `notice_is_not_interactable`: a click at the notice's rect reaches the pane (the harness's `press_at`, as in
    `pointer_tests.rs`).
  - `notice_expires`: after `NOTICE_TIME` the notice is gone and no area is drawn.
- [ ] **Step 2:** `cargo test -p jetty-ui notice`: FAIL. Show it once.
- [ ] **Step 3: Implement.**
- [ ] **Step 4:** `scripts/check.sh` passes; name the counts.
- [ ] **Step 5: Commit** `fix(jetty-ui): notices and the resize hint no longer resize the panes`.

### Task 9: The Overview moves a terminal to a new or its repo's workspace (#122 item)

**Files:** `crates/jetty-ui/src/overview/{actions.rs, list.rs, tests.rs}`; `overlay.rs` only if the workspace list
must be passed in.

**Interfaces:** `RowAction::MoveToNewWorkspace` and `RowAction::MoveToRepoWorkspace(TerminalId)`. The label comes
from the terminal's `ContextView::repo_name`, with the toast's text. Their outcomes are
`MoveTerminalToWorkspace { term, to: New }` and `{ term, to: Repo }`.

- [ ] **Step 1: Failing tests** in `overview/tests.rs`:
  - `terminal_rows_offer_new_and_repo_workspace`: offered after the existing workspaces, under the same "not the
    only terminal" rule.
  - *repo* is not offered without a context, nor when the workspace is already that repo's (or per Task 0 Step 11's
    ruling).
  - Outcomes send the two messages. Labels are "Move to New Workspace" and "Move to jetty workspace".
- [ ] **Step 2:** `cargo test -p jetty-ui overview`: FAIL. Show it once.
- [ ] **Step 3: Implement.**
- [ ] **Step 4:** `scripts/check.sh` passes; name the counts.
- [ ] **Step 5: Commit** `feat(jetty-ui): the Overview moves a terminal to a new or its repo's workspace`.

### Task 10: Context for detached terminals without OSC 7 (#96 item)

**Files:** `crates/jetty-server/src/router/context.rs` (`observe_unshown_cwds`); `router.rs` (one call in the poll
block, `:354-358`, every 4th poll); `crates/jetty-server/tests/context.rs`.

- [ ] **Step 1: Failing test** `detached_terminal_cd_is_located`, modeled on `proc_observed_cd_is_located` (`:132`).
  Detach the window first (or attach a second window to another workspace), then `cd` in the shell without OSC 7.
  The Overview row (or the workspace's context on reattach) shows the new repo within a few seconds. Wait with a
  timeout.
- [ ] **Step 2:** `cargo test -p jetty-server --test context`: FAIL. Show it once.
- [ ] **Step 3: Implement.**
- [ ] **Step 4:** `scripts/check.sh` passes; name the counts.
- [ ] **Step 5: Commit** `feat(jetty-server): detached terminals without OSC 7 keep their context`.

### Task 11: Closing: rebase, gate, ADR, user docs, issue drafts

- [ ] **Step 1: Rebase first** (specs-and-plans rule), before this task's edits.
  - Run `git rebase main`. List what landed in the shared files
    (`git diff --name-only $(git merge-base main HEAD) main`) and re-read both sides of every ⚠ file.
  - Re-take `PROTO_VERSION` (main + 1) and regenerate the `EndWorkspace` golden bytes if another plan bumped it. The
    frozen handshake bytes never change.
  - Rebuild and run `scripts/check.sh`; name the counts per test binary.
- [ ] **Step 2: ADR** `docs/adr/NNNN-protocol-versions-from-1-0.md` (next free number):
  - The frozen handshake.
  - Negotiation (D5), including why `Hello` carries no list (framing rejects trailing bytes, with Task 0 Step 4's
    result), and the order rule for multi-version clients (D6).
  - Variants-only appends and gating by the negotiated version (D8).
  - Each client supports the previous release; servers speak one version.
  - "Restart later" (D7).
  - Consequences: the release step, and that a v1.1 message change is a new variant.
  - ADR-0012's status line becomes "Accepted; wire evolution from 1.0 amended by NNNN".
- [ ] **Step 3: Releasing rule:** `docs/rules/process/releasing.md` gains one step: "Record the release's
  `PROTO_VERSION` in `crates/jetty-protocol/src/lib.rs`'s version list (ADR NNNN)". Keep the file under its limit.
- [ ] **Step 4: User docs.**
  - `settings.md`:
    - Add a `new_terminal` row (top level) and a `[workspaces]` table (`window_mode`, `auto_per_repo`), each linking
      to `workspaces.md`.
    - Remove "a change needs a server restart" from `[status]`, and say when each server-read setting applies:
      `[status]` at once; `kitty_protocol`, `scrollback_lines`, `shell` and `shell_integration` for terminals
      started after.
    - `tray.enabled` applies at once.
    - The opacity limit stays (D11).
  - `workspaces.md`: End Workspace (where, what ends, what the window does in each mode, the confirmation); the
    Overview's two new moves; remove the "Hidden workspaces without shell integration" limit (Task 10).
  - `notifications-and-tray.md`: `[tray] enabled` live; re-enabling after both were off.
  - `keyboard.md`: the `end_workspace` action.
  - Name the busy-flag gaps from Task 0 Step 3 under a known limit wherever closing is described.
- [ ] **Step 5: Spec notes** (dated, this plan):
  - §5.2: ending a workspace is implemented.
  - §5.3: negotiation and Restart later are built; clients keep the previous release's protocol from v1.1; ADR NNNN.
  - §7.9: every setting follows the file live except opacity below 1.0 in a window opened opaque.
- [ ] **Step 6: Issue drafts** (text only; the owner files and closes; agents never touch GitHub):
  - Close #170, #171, #42 and #119 (minus its third item) with the landing sha.
  - Comments trimming #122, #96 and #39: their taken items done, plus D15's items found already done on main.
  - New: the busy-flag gaps from Task 0 Step 3, if the owner wants them closed.
  - New (v1.1): a client keeps the v1.0 protocol (write gate, gating new variants, the "connected on an older
    protocol" banner goes live).
  - `perf`: always-transparent windows (D11).
  - `perf` note for W14/#106: the unshown-terminal folder poll (D14) and the server's watcher thread at idle.
  - Anything left NOT MEASURED.
- [ ] **Step 7: Gate:** `scripts/check.sh` (fmt, clippy, deny, and "Passed: N, Failed: 0" per test binary). No
  performance evidence (features first); the results say so.
- [ ] **Step 8:** Fill in "Results" and the Rulings ledger. Commit
  `docs: v1 completion ADR, user guides, spec notes and results`. Run `scripts/land.sh` only when the owner asks, and
  report `land: LANDED <sha>`.

---

## Results

As of 2026-12-09. On branch `plan/v1-completion`, rebased onto main 4b4a5e9; not landed. Shas are the rebased ones
and change if `scripts/land.sh` rebases again.

### What shipped, by task

| Task | Commit(s) | What a person gets |
|---|---|---|
| 0 | none (pre-flight) | Every claim held; no decision reopened. Findings feed the ledger below. |
| 1 | b48bb67 | `Model::end_workspace`: every terminal of a workspace ends once, each session goes to Recently closed with its running command, the workspace retires through the existing `retire_if_empty`. Also `quit_all_ends_and_records_the_scratch_terminal` (#39). |
| 2 | 0e3554e | `ClientMsg::EndWorkspace { workspace }` (variant 56), `PROTO_VERSION` 15 → 16. The router notes folders, switches a switcher-mode window to the most recently detached workspace, then ends it; from any window or an empty window's Overview, not from the tray. |
| 3 | 16c23a1 | End Workspace in the Workspace menu, the palette (`end_workspace`, unbound; 53 actions), the switcher dropdown and every Overview workspace row, always behind a confirmation that lists tabs or terminals with "(running)". |
| 4 | 49595d9 | Negotiation: `version.rs` (`SUPPORTED_PROTOS`, `pick_proto`, `accepts`); the server welcomes a newer client at its own version; the client and tray accept by list; frozen handshake bytes pinned by hand-written arrays. `listener.rs` matches `Attach` once (#39). |
| 5 | 3af832b | `app/banner.rs`: an older server offers Restart Now… and Later (closes the window, no `Detach`); the v1.1 "connected on an older protocol" banner is built and tested, unreachable in v1.0. |
| 6 | 93dadd0, 9e334e0 | The server watches `config.toml`: `[status]` at once, `kitty_protocol`, `scrollback_lines`, `shell` (and fallbacks) and `shell_integration.enabled` for terminals started after. `jetty-server` still has no `jetty-config` edge (`cargo tree … \| grep -c jetty-config` → 0). |
| 7 | 1cb4af5, 1d2c2ad | `[tray] enabled` and `[notifications] enabled` live in the helper (#119); both off says goodbye; turning either back on relaunches the helper once, only on a false → true change and only with a window open, else at the next window. `JETTY_TRAY=0` wins. |
| 8 | 67bcf05 | The notice and the resize hint draw as a non-interactive overlay at the bottom-left; panes no longer resize (#42). |
| 9 | d622b00 | Overview terminal rows offer Move to New Workspace and Move to *repo* workspace (#122 item). |
| 10 | c5f7602 | Every 2 s the router reads the `/proc` folder of live terminals no window shows that report no OSC 7 folder (#96 item). |
| 11 | this commit | ADR-0029, ADR-0012's status line, the releasing step, user guides, spec notes, these results. Code comments now cite ADR-0029 (`golden.rs`, `conn.rs`, `lib.rs`'s version list). |

No performance evidence was taken (features first, owner decision 2026-12-07): no benchmark, windowed gate, latency
probe or GUI run.

### Final gate

`scripts/check.sh` (fmt, clippy `-D warnings`, `cargo test --workspace`, `cargo deny`): base at 8082361 (Task 0)
Passed 2698, Failed 0, Ignored 19 over 90 binaries. After the rebase onto 4b4a5e9 and again before this commit:
exit 0; fmt, clippy and deny clean; **Passed 2763, Failed 0, Ignored 19 over 91 binaries** both times (per-binary
counts identical between the two runs). The binaries this plan changed:

| Binary | Base | Now | Binary | Base | Now |
|---|---|---|---|---|---|
| jetty-config lib | 72 | 73 | jetty-core lib | 194 | 202 |
| jetty-protocol lib | 50 | 52 | jetty-protocol golden | 12 | 13 |
| jetty-server lib | 71 | 76 | jetty-server context | 6 | 7 |
| jetty-server overview | 39 | 45 | jetty-server security | 8 | 10 |
| jetty-server workspaces | 11 | 18 | jetty-server live_settings (new) | — | 3 |
| jetty-server-app main | 9 | 11 | jetty-tray lib | 69 | 73 |
| jetty-ui lib | 641 | 664 | total | 2698 | 2763 |

Every row has Failed 0; every other binary is unchanged from the base and passes with 0 failed (Task 0's table).
Ignored: 19, as at the base (`real_daemon` 7, `gpu_smoke` 5, `live` 4, `pty`, `jetty-render` lib and `storage` 1
each).

### By-hand checks for the owner (not run by an agent)

1. **The notice overlay in a real window.** `draw_notice` is called from `panes()`, which needs a wgpu frame, so the
   harness tests call `draw_notice` directly. Save a `config.toml` with an error (the "Settings not applied" notice)
   and enter resize mode (Ctrl+Shift+R): the text sits at the bottom-left over the panes, no pane
   resizes, and clicks under it reach the terminal.
2. **End Workspace's dialogs:** from the menu, the switcher (switcher mode, with and without a detached workspace) and
   the Overview; the list, "(running)", the "End Workspace" button, Cancel.
3. **Restart Now… / Later** against an older server (any pre-16 build's `jetty-server`): the banner text, and that
   Later closes only this window. The tests call `later()` directly; the button wiring is not exercised.
4. **The tray live:** with a real StatusNotifierItem host and notification service, set `[tray] enabled = false`
   (the icon goes), `true` (it returns with the count), then both tables off and one back on with a window open
   (one new helper, in `server.log`).
5. **Opacity on X11 and Wayland:** a window opened at 1.0 stays opaque after the file sets 0.8 (the notice says new
   windows), and a new window is translucent.

### Issue drafts (text only; the owner files and closes)

`<sha>` is the sha `scripts/land.sh` prints. The plan does not say which of #170 and #171 tracks which gap, so one
comment serves both.

1. **Close #170 and #171** — "Landed in `<sha>`. Ending a workspace (spec §5.2): Workspace → End Workspace…, the
   `end_workspace` action, the switcher dropdown and every Overview workspace row, always asking first
   (`ClientMsg::EndWorkspace`, protocol 16). Version negotiation and Restart Now… / Later (spec §5.3): ADR-0029. The
   server follows `config.toml` live (spec §7.9): `[status]` at once; `kitty_protocol`, `scrollback_lines`, `shell`
   and `shell_integration.enabled` for terminals started after. Opacity below 1.0 in a window opened opaque still
   needs the window reopened (see the `perf` issue on always-transparent windows)."
2. **Close #42** — "Landed in `<sha>`. Notices and the resize-mode hint draw as an overlay at the bottom-left of the
   terminal area; no pane resizes and clicks pass through."
3. **Close #119** — "Landed in `<sha>`. `[tray] enabled` and `[notifications] enabled` follow the file live; with
   both off the helper says goodbye, and turning either back on starts it again once (at once with a window open,
   else with the next window). `JETTY_TRAY=0` still wins. The third item (the Resume label and menu pushed to a
   hidden icon) was not taken: moved to #NEW."
   - **New (`feature`)**: "Tray: the Resume label and menu pushed to a hidden icon. Split from #119 (its third
     item, not taken by the v1 completion plan); the details are on #119."
4. **Comment on #122** — "Done in `<sha>`: the Overview's terminal rows offer Move to New Workspace and Move to
   *repo* workspace. The other items stay open."
5. **Comment on #96** — "Done in `<sha>`: a terminal no window shows that sends no OSC 7 has its `/proc` folder read
   every 2 s, so its context follows a `cd`. The other items stay open."
6. **Comment on #39** — "Done in `<sha>`: `listener.rs` matches `Attach` once; a `quit_all` test with a scratch
   terminal. Found already done on main (checked 2026-12-09): a hidden scratch terminal's selection is dropped
   (`app/scratch.rs`); a tab drag ends on `primary_released` (`app/windows.rs`); `quit_all` records closed sessions
   (`lifecycle.rs`). Still open: the handshake deadline stays in the long-lived `SharedStream`, because the reader is
   a `SharedStream` clone moved into `client::start`, and a local deadline means changing the reader type through
   `client.rs`. The Measurement items belong to the performance wave."
7. **New (`bug`, if the owner wants them closed): "Close confirmations miss some running programs."** "Close Tab and
   the Overview's End ask, and End Workspace marks "(running)", only from the busy flag: the terminal's foreground
   process group is not its shell. It misses: (1) a program that replaced the shell with `exec` (checked:
   `exec sleep 30` stays not busy); (2) a program started within the last 500 ms poll; (3) a detected agent that is
   not the foreground job; (4) the client holds flags only for its own workspace's terminals (today every caller has
   the flags it needs: menu actions act on this window, the Overview uses `OverviewTerminal.busy`). Documented in
   `docs/user/workspaces.md` (Known limits)."
8. **New (`feature`, `blocked` on the v1.0 release): "v1.1: the client keeps the v1.0 protocol."** "ADR-0029: from
   v1.1 each client also speaks the previous release's version. Needs: `SUPPORTED_PROTOS = [v1.1, v1.0]`; the write
   gate (nothing after `Hello` until `Welcome`, then `Attach` encoded at the negotiated version); every variant added
   after v1.0 sent only when the negotiated version has it, in both directions' senders; the "connected on an older
   protocol" banner goes live (`app/banner.rs`, built and tested). Show the server's version in that banner:
   `Welcome.server_version` arrives but `conn.rs` drops it, so the banner says "protocol N" today."
9. **New (`perf`): "Measure always-transparent windows."** "Opacity below 1.0 applies only to windows opened below
   1.0, because X11 fixes transparency at window creation (winit's `set_transparent` is a no-op there) and egui-wgpu
   picks the alpha mode at surface creation. Creating every window transparent-capable would make opacity live, at a
   compositor cost (blending, losing direct scanout) the latency and idle gates have not measured. Measure both with
   `scripts/release-gate.sh`, then decide."
10. **Comment on #106 (`perf`, for W14)** — "Two router-side costs from the v1 completion plan, suspected cheap and
    not measured: (1) every 2 s, one `/proc` readlink per live terminal that no window shows and that reports no OSC
    7 folder; the 'unshown' filter is a nested `contains` scan (terminals × clients × their terminals), linear with a
    set; (2) the server's `config.toml` watcher thread (notify/inotify) at idle, and the router's extra `select!`
    arm."
11. **New (`bug`): "A settings reload re-applies every server setting."** "Every good reload of `config.toml` sends
    all `LiveSettings`, so after the server fell back from a bad `shell`, any unrelated edit (a theme) sets the bad
    shell again for new terminals. Also: an edit between the server's first read and the watcher's start is missed
    until the next change, and a fast off → on of the tray can reach the server before the old helper's goodbye, so
    no helper restarts while the file says on (rare, never a loop)."
12. **New (`chore`): "Tray starters run D-Bus calls on the service loop."** "`service.rs`'s module doc says the loop
    never makes a bus call, but turning the tray or notifications on live calls `StatusNotifier::start` / register
    from the loop thread, which may block for seconds. Move the start to a worker or correct the doc. Also: the
    service tests rely on ordering across channels (`enabled` against `settings`), a flake risk under load."
13. **New (`chore`): "Tests the v1 completion reviews deferred."** "Not covered: a server-level test that ending the
    only workspace lets the server exit (model level only); the most-recently-detached choice with two detached
    workspaces; a window-mode client ending a switcher-mode window's workspace; live `shell_integration`,
    `fallback_shells` and thresholds for engines created after a change (mutations survive); a future client
    (`PROTO_VERSION + 5`) followed by `Attach`; the banner's Later button wiring; the Overview's End Workspace
    question with "(running)"; the notice overlay's invalid-geometry fallback and half-width cap; the Overview's
    `homes` refresh; `end_workspace_records_last_folders` can pass through the 500 ms poll instead of
    `observe_cwds`."

## Rulings ledger

Each ruling: the deviation from the plan, the reason, and the cost if wrong.

### Rulings

- **R1. W1 had not landed (D16): each task added at most one arm per big dispatcher**, calling this plan's modules.
  Reason: Task 0 Step 1 prescribes the fallback. Cost if wrong: whichever of W1 and this plan lands second rebases
  its arms.
- **R-final. Final-review fix wave:** `service.rs` now drains a pending `enabled` change before each event (a
  stress run on the old code failed 3 of 384, the intermittent `notifications_on_starts_the_client`); five ADR
  status lines amended (Q3); stale rustdoc in `jetty-server` and the tray module doc corrected; `context.rs` uses
  `LIVENESS`. Reason: the whole-branch review. Cost: none.
- **R2. The version list entry grew in two steps:** Task 2 wrote "16: `EndWorkspace`", Task 4 extended it to
  "servers negotiate". Reason: the Global Constraints give the final text. Cost: none. Task 11 replaced the plan
  reference "(D5)" with "(ADR-0029)".
- **R3. Task 2 added `empty_window_can_end_a_workspace` to `tests/overview.rs`,** a file its Files row omits.
  Reason: the step names it there. Cost: none.
- **R4. Task 4 changed `listener.rs` and `conn.rs` (over 400 lines) in place;** the new pure logic is in
  `version.rs`. Reason: the plan mandates the handshake edits. Cost: a reviewer may flag the size.
- **R5. Task 0's layout shifts** (a few lines each, from `plan/tray-respawn`) went to implementers as found. Cost:
  none.
- **R6. The handshake deadline stays in `SharedStream`.** The reader is a `SharedStream` clone moved into
  `client::start`; a local deadline means changing reader types through `client.rs` and the session signatures,
  beyond R4's in-place scope. The plan allows this with a ruling. Cost if wrong: the #39 item stays open (comment
  draft 6).
- **R7. No re-review for Task 4's fix round:** the finding was evidence only (three tests never shown failing);
  mutation runs showed each failing, with no code change. Cost if wrong: none to code.

### Deviations from the plan's text

- Task 2: `crates/jetty-ui/src/help.rs` asserted "Protocol 15"; it now says 16 (outside the Files row).
- Task 3: the dialog is built in `app/workspaces.rs` (`ask_end_workspace`), since `Dialog` and `Confirmed` are private
  to `app`. The Overview's OK label comes from `ok_label(&ClientMsg)` ("End Workspace" for `EndWorkspace`, else
  "End"). The menu entry is disabled until the switcher's list has named this window's workspace.
- Task 4: an invalid non-`Attach` message after `Hello` logs at `warn` ("invalid message") before the not-`Attach`
  check; both close the connection.
- Task 5: the v1.1 banner fills D7's "(X)" with "protocol N" (see Questions). The Restart confirmation's OK label
  stays "Restart server". `ClientApp` gained `#[allow(clippy::struct_excessive_bools)]`.
- Task 6: an extra `Wake::LiveGone` (the watcher's sender gone: the router stops listening). Test servers send
  through a `bounded(0)` channel, so a send returns once the router took the value; production stays unbounded.
  The kitty and spawner helpers moved to `tests/common/helpers.rs`. `jetty-drainbench` gained a `crossbeam-channel`
  edge (already a workspace dependency) for its `ServerConfig` literal.
- Task 7: `ServerConfig::helper_wanted` (the file's value at start) seeds the transition rule; `Helper::wanted`
  takes `window_open` (`!clients.is_empty()`) as a third argument; the service logic is in a new
  `service/follow.rs` behind `TrayService::with_starters`. `Helper` and `ServerConfig` gained
  `#[allow(clippy::struct_excessive_bools)]`. The relaunch flag also arms on an off → on with a helper still running.
- Task 8: the Area id uses `Id::unique` (`Id::new` is denied by clippy; `Id::unique` hashes deterministically in egui
  0.38).
- Task 9: `row_actions` takes the window's workspace list (`homes`), kept in the Overview state and refreshed on each
  `Workspaces`; `app/overview.rs` and `app/workspaces.rs` changed for it.
- Task 10: a `unshown_polls` counter on `Router`.
- Task 11: `docs/user/shell-integration.md` said the server reads `shell_integration` once at start; corrected, as
  that became false in Task 6 (outside this task's Files row).

### NOT RUN / NOT MEASURED

- Every performance cost this plan added: the D14 poll, the watcher thread at idle, the router's live-settings arm,
  always-transparent windows (issue drafts 9 and 10). Features first: no gate was run.
- Whether `Response::context_menu` works inside a `ComboBox` popup (D4's alternative only; not taken).
- The GUI paths in the by-hand checks above, and the real D-Bus starters.
- `[status]` live with a real `config.toml` edit end to end: the mapping (`apps/server`) and the router side
  (`tests/live_settings.rs`) are tested apart; the watcher itself is `jetty_config::watch`, as the tray uses it.

### Questions for the owner

1. **W1 order (D16).** The perf wave's W1 had not landed, so this plan used the one-arm fallback. A local, unlanded
   branch `plan/v1-perf-w1` exists from another session; whichever lands second rebases. Land this first, or W1?
2. **The v1.1 banner's "(X)".** It says "protocol N" because the client keeps no server version once `Ready`.
   `Welcome.server_version` does arrive and `conn.rs` drops it; storing it is a client-only change, no wire change.
   Do it now, or in v1.1 (issue draft 8 carries it)?
3. **Five accepted ADRs say what the live settings made false:** ADR-0026 ("a goodbye still means never again for this
   server's life"; D10), ADR-0019 (`[status]` read once at start), ADR-0025 (`kitty_protocol` read at start),
   ADR-0016 and ADR-0028 ("the server reads `config.toml` once at start"; D9). The final-review fix wave amended
   all five status lines (their bodies are untouched, as the docs rule requires). Keep that, or supersede with a
   short ADR instead?
4. **Reloads re-apply everything** (issue draft 11): skip unchanged values, or keep re-applying and document it?
5. **The busy-flag gaps** (issue draft 7): file and fix, or keep them as a documented limit?
