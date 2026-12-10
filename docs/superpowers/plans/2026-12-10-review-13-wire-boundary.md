# Wire Boundary Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** One module decides how core types become wire types, the compiler checks every match on a wire enum, and
every cap is enforced by the type that carries the value, where it is built and where it is decoded. The wire changes
once (protocol 19) for everything the later plans need.

**Architecture:**
- **Exhaustive wire types (D1).** `jetty-protocol` carries no `#[non_exhaustive]`. Every place a whole message
  passes through (the router, the validators, the converters, each client's dispatch) matches without a catch-all.
  A lint keeps catch-alls out of those modules.
- **`jetty_protocol::convert`.** Every core-to-wire and wire-to-core value conversion lives there, as `From` or
  `TryFrom` impls, both directions exhaustive. `jetty-server` keeps only view assembly (which title a tab shows,
  how status rolls up). `jetty-term/src/wire.rs` keeps the wire-to-engine conversions, because `jetty-protocol`
  must not depend on `jetty-vt`; they become total.
- **Capped types.** A wire field that holds text or a list is a type that cannot hold more than its cap:
  `WireName`, `WirePath`, `WireText<MAX>`, `WireVec<T, MAX>`. Building one cuts or refuses; decoding one refuses
  before it allocates past the cap. They encode exactly as `String` and `Vec<T>` do, so they move no golden byte.
  The two validators shrink to the rules that span fields (row counts, totals, finite numbers) and stay exhaustive.
- **One definition per cap.** A cap two crates share is a `jetty-core` constant; the others alias it.
- **Frame caps per direction:** handshake, client to server, server to client.
- **`jetty_protocol::handshake::client_handshake`.** One function writes `Hello` and `Attach` and reads the answer.
  `jetty-ui` and `jetty-tray` call it. The peer-uid check stays with the callers (it needs `jetty-platform`).
- **Protocol 19.** Members with no production sender go; `SelectTab` and `MoveTab` carry a `TabId`; `Sync` and
  `Synced` arrive; `OverviewView` and `ConsentView` gain one field each.
- **File shape.** `messages.rs` and `caps.rs` are cut along #203's lines. Modules are private; each item has one
  path (the crate root, or `convert::` and `handshake::` for those two modules).
- **Not changed:** the frozen handshake bytes (ADR-0029), `SUPPORTED_PROTOS` (one version), the row encoding
  (`row.rs`: `Style`, `Run`, `EncodedRow`), the server half of the handshake, `jetty-ui`'s `Command` enum.

**Tech Stack:** Rust 1.100, edition 2024; serde and postcard 1 (already used). No new dependency, no new
dependency edge between crates.

**Spec:** issues #198, #199, #200, #203 (jetty-protocol bullets), #196 ("Protocol clients"), #216 (wire half, closed),
#125, #123, #285, and one bullet each of #229, #240, #250. Read each with `gh issue view <n> --comments`; the issue
wins where this plan is silent. Roadmap: `docs/superpowers/plans/2026-12-09-review-00-roadmap.md`. **Binding:**
`docs/engineering/standards.md` (§1.1, §1.5, §2, §3), ADR-0012 (bump and golden bytes), ADR-0029 (frozen handshake).

## Owner decisions taken by this plan

| Decision | Today | This plan's choice, and why | Cost of choosing otherwise |
|---|---|---|---|
| D1: `#[non_exhaustive]` on wire types | 67 attributes; consumers need `_` arms, which hid #104. | Remove all 67. Standards §2's line becomes: on `config` only; `protocol`'s types carry none because both peers are built from this workspace and another version is refused at the handshake. `clippy::wildcard_enum_match_arm` is denied in `jetty-protocol`, `jetty-term/src/wire.rs` and each dispatch module, so a catch-all cannot come back. | Keep it: a new variant with no handler compiles. Deny the lint everywhere: about 275 `_ =>` arms in the consumers, most over other enums. |
| Where conversions live | Three crates; wire-to-core has `_` arms. | Core and wire values: `jetty_protocol::convert`. Wire and engine values: `jetty-term/src/wire.rs`. View assembly from the `Model`: `jetty-server`. | All in protocol: a `jetty-protocol` to `jetty-vt` edge, and the UI would link the engine. All in the server: protocol still needs core for ids and `Layout`. |
| Cut or refuse | `wire_name` cuts; `wire_path` drops an over-long path; client payloads are refused. | Kept, per type. Display text (`WireName`, status text) cuts on a character boundary. A path is never cut (a cut path names another folder): over the cap it is absent. A payload a peer means literally (paste, text, command, argument, pattern, token) is refused. | Cut everything: a cut paste or argument runs something the user did not type. |
| A client frame a cap refuses | The server ignores the message, answers `Notice` naming the field, keeps the connection. A malformed frame drops the client. | The same, although the refusal now happens while decoding: the reader reports a cap refusal apart from a malformed body. | Drop the client: simpler, but one over-long message from a window costs it the connection. Keep a second pass: a new field's cap can be forgotten again. |
| A server frame a cap refuses | The client ends the connection (`ServerGone`). | The same. The server can no longer build one: the types cut or drop. | Skipping it: the window would show a state the server did not send. |
| Frame caps | 64 MiB for everything. | Handshake frames 4 MiB (the largest valid `Attach` is about 3 MiB); client to server 16 MiB (`MAX_PASTE` is 10 MiB); server to client 64 MiB. A test pins that the largest valid message of each kind fits. | One cap: a peer may claim 64 MiB before `Hello` is read. |
| An empty activation token (#125) | The protocol accepts `Some("")`; `jetty-dbus` and `jetty-platform` refuse it. | The protocol refuses it: 1 to 256 printable ASCII bytes, or no token. Every Jetty sender already filters empties. | Accept: three rules for one value. |
| Caps shared with crates that cannot name core | `jetty-config`, `jetty-dbus` and `jetty-platform` copy a number; a test in `jetty-ui` ties two of them. | No new edge. `jetty-platform` re-exports `jetty-dbus`'s token cap (the edge exists); one test in `jetty-ui`, which sees all of them, ties config's and platform's to core's. | A core dependency for config, dbus or platform: three new edges into leaf and OS crates. |
| Agent ids on the wire (plan 03's note) | Text capped at 64; the server turns it into an `AdapterId` twice. | The wire keeps text, capped by core's constant. `convert` is the one place it becomes an `AdapterId`. A launch naming an id core rejects still starts, with no agent. | A wire type that refuses the id at decode: the whole launch is refused and the profile's terminal never starts. |
| Members with no production sender | `Input`, `SelectText`, `SelectTextAbs`, `TermUpdate::{epoch, scrolled}` exist for tests and the bench. | Delete them. Tests and the drain bench type through `Text` and `Key`, and select through `SelectRange`: the paths a window uses. | Keep `Input`: a raw-bytes path into every PTY that no shipped client uses, frozen in at 1.0. |
| D11: tab ids | `SelectTab { index }`, `MoveTab { from, to }`. | `SelectTab { tab: TabId }`, `MoveTab { tab: TabId, to: u32 }`. `to` stays a position, clamped, as `ClaimDroppedTab.index` is. A tab the window's workspace does not hold is ignored. | `before: Option<TabId>`: also race-free for the target, but it changes the drop arithmetic plan 11 just landed. |
| `Sync` | Tests use a refused `Span` or a re-subscribe as a barrier. | In every build, for every kind of window, counted against the queue budget like a query. | Behind a feature: the end-to-end tests would run a server no user runs. |
| The client handshake | The tray writes and reads in one function; the UI queues `Hello` and `Attach` and treats `Welcome` in its read loop. | One function at message level (two callbacks), because the UI's `Transport` and its tests carry messages, not bytes. It writes `Hello`, `Attach`, then reads (ADR-0029's one-version order). The UI's writer starts after it returns. | Byte level: the UI's scripted transports could not drive it. Two functions: #196 stays. |
| #123 in | Nothing stops an Overview or workspace list over its cap. | In: the builders stop at the cap, the server logs it, `OverviewView.truncated` says so. The UI's line for it is a follow-up issue. | Out: the cap would be enforced on decode only, which ends every window. |
| #285 in | The UI's sentence assumes a hooks file. | In, as Task 14: `GlobalIntegration.summary`, `ConsentView.summary`, one UI string site. Claude's text does not change. | Out: one more wire change after the last free bump. |
| #171 and #294 out | | #171: no v1.0 tag exists; `SUPPORTED_PROTOS` stays one version. #294: its wire half is protocol 18 (`8b257a12`); what is left needs no wire change. | |

## Global Constraints

- Execute in its own worktree: `scripts/new-worktree.sh wire-boundary`. Never commit on `main`. This session does
  not land: the owner lands with `scripts/land.sh`.
- TDD: every new check is shown failing once before it is trusted. The gate is `scripts/check.sh`. Report counts
  ("Passed: N, Failed: 0"), never "tests pass". No measurement steps: a cost you cannot argue away is a line for
  plan 19.
- Conventional Commits scoped by crate. Stage by path. `Fixes #<n>` on the commit that finishes #198, #199, #200,
  #125, #123 and #285; `Refs #<n>` for #203, #196, #216, #229, #240 and #250.
- Keep a ledger of rulings (each deviation, the reason, the cost if wrong). Report it at the end.
- One cut per task. Every task leaves the whole workspace building and the suite green. A user-visible difference
  found on the way is a ruling in the ledger, not a silent fix.
- **The wire.** Tasks 1 to 9 change no encoded byte: `cargo test -p jetty-protocol --test golden` passes with
  `golden.rs` untouched (Task 1 only adds to it). Task 10 sets `PROTO_VERSION` to 19, the one bump. Tasks 11 to 14
  change bytes under 19 and add to its line in the version list. Golden bytes move in the task that changes them.
  `handshake_messages_are_frozen` never changes. `SUPPORTED_PROTOS` stays `&[PROTO_VERSION]`. New variants and
  fields go at the end.
- Standards: `jetty-core` stays pure (no serde); `thiserror` in libraries; no `unwrap`/`expect` outside tests;
  nothing new blocks the router or a PTY read loop; a size from the peer is capped before it sizes an allocation
  (§1.5); domain vocabulary; a file over about 400 lines is reviewed for a split.
- Tests may keep `Default` plus assignment and `_` arms; Tasks 3 and 4 bind production code. Plan 12 owns the
  standards text: this plan edits one line of §2 (Task 3) and nothing else there.

## Review Focus

1. **A view at and one over each cap, built by the server from a real model.** Expected: the client decodes every
   frame the server builds. *Pinned in Task 7.*
2. **A frame that claims a huge count.** Expected: refused without an allocation the size of the claim. *Task 8.*
3. **A client message over a cap.** Expected: a `Notice` naming the field; the connection and later messages
   survive. *Task 8.*
4. **Messages a window queues before `Welcome`, and a refusal behind a failed write.** Expected: delivered in order
   after `Attach`; `Incompatible` is reported, not the hang-up. *Task 9.*
5. **`Synced` behind a query still running.** Expected: after that query's answer. *Task 12.*

## Out of scope

- **Plan 12 (`review-docs`):** §1.1's "leaf crate", #203's "Standards text against code", every other standards edit.
- **Plan 14 (`platform-seam`):** the launcher and its token environment. **Plan 15 (`server-structure`):** the test
  harness on `Sync` (`TestClient::sync`, `flush`, `round_trip`, the quiet-window waits) and the scripted spawner.
- **Plan 16 (`ui-commands`):** `Command::SelectTab(usize)` and `Command::MoveTab { from, to }` keep their index
  payloads; this plan resolves the `TabId` where the command is sent.
- **Plan 17 (`ui-app-split`):** the `Transport` split and `conn.rs`'s test sleeps. **Plan 18:** `overview/`.
- **Plan 19 (`perf-review`):** #203's performance bullet; a render-owned cell or style type (plan 10's note): this
  plan leaves `row.rs`'s types alone until plan 19 has measured the grid-apply path.
- **#171** (negotiation) and **#294** (session variables for shells): see the table. The server half of the
  handshake stays in `jetty-server/src/listener.rs`. `ConsentChoiceCore` keeps its name.

---

### Task 0: Pre-flight

- [ ] Create the worktree. Confirm the predecessors landed: `git merge-base --is-ancestor <sha> main` for plan 03
  (`b89a8abe`), plan 08 (`7dbcdec`) and plan 11 (`64ba698`); stop if one fails. Confirm no plan of 14 to 18 has
  landed: `git grep -n 'fn replace_file\|fn for_tests\|struct WindowFacts\|fn client_handshake' -- crates apps` is empty.
- [ ] Read the plan files of 03, 07, 08, 09, 10 and 11 (`git grep -n -i 'plan 13' -- docs/superpowers/plans`) and
  their hand-over comments on #203, #196, #216, #229, #240 and #250. Record anything already done.
- [ ] Re-locate what the tasks name, and record each result:
  - `grep -n 'PROTO_VERSION: u32' crates/jetty-protocol/src/lib.rs` (expect 18); `wc -l crates/jetty-protocol/src/*.rs`;
    `git grep -c non_exhaustive -- crates/jetty-protocol/src` (expect 67 in six files).
  - `git grep -n '_ =>' -- crates/jetty-protocol/src crates/jetty-term/src/wire.rs` (expect 4 and 10).
  - Dispatchers: `git grep -n 'match msg {\|match m {' -- crates/jetty-server/src crates/jetty-ui/src crates/jetty-tray/src tools`.
  - Conversions outside protocol: `git grep -n 'fn [a-z_]*_view\b\|fn session_views\|fn launch_of\|ConsentChoiceCore' -- crates`.
  - Cuts and checks: `git grep -n 'fn wire_name\|fn wire_path\|validate_client_msg\|validate_server_msg' -- crates apps tools`.
  - Handshakes: `git grep -n 'ClientMsg::Hello {' -- crates apps tools`. Typing: `git grep -n 'fn type_str' -- crates`.
- [ ] Findings the tasks depend on (write the answer in the ledger):
  - What `clippy::wildcard_enum_match_arm` flags: run it as a finder over the workspace, not in the gate. Keep the
    list of arms whose scrutinee is a `jetty_protocol` type, per crate. Does it flag a binding catch-all (`other =>`)?
  - What postcard keeps of a serde custom error, and whether an unknown variant index arrives as the same error
    (a three-line test). Task 8 needs the `CapError` out of a failed decode.
  - Whether `encode_text` (`crates/jetty-vt/src/input/`) writes C0 controls (`\r`, `\x03`) unchanged outside the
    kitty modes. Task 10 moves `type_str` onto `Text`.
  - Whether core bounds the terminals of one workspace (#199: the count borrows `MAX_LAYOUT_NODES`). If not, the
    closing task files an issue; this plan does not add the bound.
  - Which pushes the router sends from a timer rather than from the turn that handled a message (`router.rs`,
    `fn turn`). Task 12's doc names them.
- [ ] Check each issue's claim still holds; where it does not, record a ruling and drop that part.
  #198: the wildcard list above. #199: `check_terminal_view` in `caps.rs` checks only `agent.adapter`; `ClosedSessions`
  has no count check. #200: the conversion grep. #125: `check_token` accepts `Some("")`. #123: no cut in
  `overview_view.rs`. #285: `intro` in `crates/jetty-ui/src/consent.rs`.
- [ ] `scripts/check.sh`: record "Passed: N, Failed: 0".

### Task 1: One sample set per wire enum

**Issue:** #203 (jetty-protocol bullet 3; the `golden.rs` half of bullet 2), #125 (bullet 1).

**Files:** Create `crates/jetty-protocol/tests/samples/mod.rs`, `tests/roundtrip.rs`. Modify `tests/golden.rs`,
`src/messages.rs` (its `client_msgs*` and `server_msgs*` lists and `roundtrip_every_message_variant` move out).

**Requirement:** Every wire enum has one function that yields a sample of each variant. Adding a variant without a
sample fails to compile or fails a named test. One test round-trips every sample through `write_msg` and
`FrameReader`. One test pins every variant's index against a literal table. `golden.rs`'s header states ADR-0029's
rule (new variants only; nothing is appended to a message).

**Tests:** `every_variant_round_trips` and `every_variant_index_is_pinned` (`ClientMsg`, `ServerMsg` and every
nested wire enum). State: the lists in `messages.rs`'s tests. Adversarial: a variant without a payload; an enum
nested two levels down (`AttachTo::Handoff`); two variants swapped in a scratch edit fail the pin (show it once).

- [ ] Write both tests against an incomplete sample set; run `cargo test -p jetty-protocol --test roundtrip` and
  see the missing variant named.
- [ ] Complete the samples; delete the hand-kept lists. Run `cargo test -p jetty-protocol` (golden tests unchanged).
- [ ] Commit: `test(jetty-protocol): one sample per wire variant; round trip and index pins (Refs #203, #125)`.

### Task 2: Cut `messages.rs` and `caps.rs`; private modules

**Issue:** #203 (jetty-protocol bullets 2 and 4; private protocol modules).

**Files:** Create `crates/jetty-protocol/src/messages/{ids,term,layout,views,launch,client,server}.rs` and
`src/caps/{limits,client,server,tests}.rs`. Modify `src/lib.rs`, `src/messages.rs`, `src/caps.rs`.

**Requirement:** A pure move. Every module of the crate is private and `lib.rs` re-exports each item once. The
history lines ("Appended in `PROTO_VERSION` 9") leave the rustdoc; the version list on `PROTO_VERSION` is the one
history. No file under `src/` is over about 500 lines except `messages/client.rs`, a flat catalogue.

**Tests:** existing tests pass unchanged. Structural: `git grep -n '^pub mod' crates/jetty-protocol/src/lib.rs`
prints nothing; `git grep -n -i 'appended in' crates/jetty-protocol/src` prints nothing;
`git grep -n -E 'jetty_protocol::(messages|caps|framing|keys|positions|row|search|version)::'` prints nothing.

- [ ] Move, build, run `cargo test -p jetty-protocol` and `cargo build --workspace --all-targets`.
- [ ] Commit: `refactor(jetty-protocol): messages and caps split by kind; modules private (Refs #203)`.

### Task 3: Exhaustive wire enums (D1)

**Issue:** #198; #250 (the "newer protocol" comments).

**Files:** Modify every file of `crates/jetty-protocol/src`; `crates/jetty-term/src/wire.rs`; the dispatchers and
classifiers Task 0 listed (at `0d7ac49b`: `jetty-server/src/router/{commands,panics,observers,overview_actions}.rs`,
`client.rs`; `jetty-ui/src/conn.rs`, `app/session.rs`; `jetty-tray/src/service.rs`, `conn.rs`, `policy.rs`;
`jetty-ui/src/overview/list.rs`; `jetty-render/src/grid.rs`; `tools/jetty-drainbench/src/client.rs`);
`docs/engineering/standards.md` (one line of §2); `crates/jetty-protocol/tests/external_construction.rs`.

**Requirement:**
- `git grep -c non_exhaustive -- crates/jetty-protocol` prints nothing.
- Each crate has one place every received message passes through. That match has no catch-all: a variant it does
  nothing with is named in an arm that says who handles it. The same holds for both validators, `queued_size`,
  the panic classifiers, the label tables over `StatusView` and `AttentionView`, and every match on a small wire enum.
- A function that only picks out its own variants takes the payload, or uses `if let`. Where neither is a small
  change it keeps its catch-all and the ledger names the exhaustive arm that guards it.
- `jetty-term/src/wire.rs` maps no wire value to a default. A key name outside `F1` to `F35` and a mouse button
  above 2 are still refused; the `_` over the `u8` button stays.
- The lint from the decisions table is denied in `jetty-protocol/src/lib.rs`, `jetty-term/src/wire.rs` and each
  dispatch module (`#[cfg(test)]` code may allow it).
- `git grep -n -i 'newer protocol' -- crates apps tools` prints nothing.

**Tests:** existing tests pass; `jetty-term/src/wire/tests.rs` loses the cases that fed an unknown variant.
**The ledger entry the roadmap asks for:** add a scratch variant to `ClientMsg`, run `cargo check -p jetty-server`,
record the E0004 lines (the router, the classifiers) and the ones from `cargo check -p jetty-protocol` (the
validator, the samples), then `git restore` the file.

- [ ] Remove the attributes and the module doc's advice; fix what breaks; rewrite `external_construction.rs` as a
  test that another crate builds each wire struct with a literal.
- [ ] Remove catch-alls dispatcher by dispatcher, building after each. Add the lint attributes. Edit the standards
  line in the same commit. Run `cargo test --workspace`; record counts. Do the scratch-variant check; record it.
- [ ] Commit: `refactor(jetty-protocol)!: wire types are exhaustive; no catch-all over a wire enum (Refs #198, #250)`.

### Task 4: View structs are built with every field named

**Issue:** #198 (last bullet).

**Files:** Modify the production builders: `crates/jetty-server/src/{view,overview_view}.rs`,
`router/{agents,workspaces}.rs`, `session.rs`; `crates/jetty-term/src/` (where `TermUpdate`, `Modes` and
`CursorView` are built); `crates/jetty-ui/src` and `crates/jetty-tray/src` where a `ClientMsg` payload struct is built.

**Requirement:** Outside `#[cfg(test)]`, no wire struct is built with `Default` plus assignment or with
`..Default::default()`. A new field then fails to compile at every builder. Finder:
`git grep -n -E '= (jetty_protocol::)?[A-Z][A-Za-z]+::default\(\);'` per crate, filtered to wire structs.
**Tests:** existing tests pass unchanged (a pure rewrite). Show the property once: a scratch field on `TabView`
fails `cargo check -p jetty-server` at `tab_view`; restore.

- [ ] Rewrite crate by crate; build and test each. Commit:
  `refactor(jetty-server,jetty-term,jetty-ui,jetty-tray): wire structs built with every field named (Fixes #198)`.

### Task 5: `jetty_protocol::convert`

**Issue:** #200; plan 03's `AdapterId` note.

**Files:** Create `crates/jetty-protocol/src/convert.rs` (a folder if over the size mark) and its tests. Modify
`src/messages/{ids,layout}.rs` (their `From` impls move), `crates/jetty-server/src/{view,overview_view}.rs`,
`router/{agents,workspaces,launch}.rs`.

**Requirement:** Every pair #200 lists converts in `convert` and nowhere else: ids, `SplitDir`, `Layout`, `Status`,
`Attention`, `EntryState`, `Branch` and the git context, `NotifySource`, `Urgency`, `Occasion`,
`TerminalNotification`, `ConsentChoice`, `WorkspaceTarget` and `WorkspaceDest`, `LaunchSpec` and `Launch`,
`SessionRecord`, `ActivityEntry`, `AgentInfo`. Both directions are exhaustive matches. An agent id becomes an
`AdapterId` only here. The server keeps the debug log for a rejected id and keeps every function that reads the
`Model` or the `StatusBoard`. Structural: the conversion grep from Task 0 finds only `convert` and callers.

**Tests:** the server's conversion tests move with their functions and keep passing: `context_view_maps_every_branch`,
`context_view_cuts_long_names_to_the_wire_cap`, `context_view_drops_an_over_long_repo_or_worktree`,
`session_views_keep_order_and_fields`, `launch_of_maps_the_spec`, `launch_of_drops_an_agent_id_core_rejects`,
`layout_view_roundtrips_through_core_layout`, `ids_convert_both_ways`. New: `every_core_enum_round_trips`, over each
enum pair. Adversarial: a core enum with a payload (`Branch::Detached`); `WorkspaceTarget` naming an id.

**Interfaces:** `pub mod convert` in `jetty-protocol`, not re-exported flat. Wire from core:
`impl From<&Core> for Wire` (by value for `Copy` types). Core from wire: `impl From<Wire> for Core` when total,
`impl TryFrom<Wire> for Core` when the wire value can be refused (`LayoutView` keeps `LayoutError`). A conversion
that can drop its value is a named function returning `Option` (`convert::context_view`). Its doc lists every pair.

- [ ] Write `every_core_enum_round_trips`; see it fail to compile for a pair not yet moved. Move pair by pair,
  building after each. Run `cargo test -p jetty-protocol -p jetty-server`.
- [ ] Commit: `refactor(jetty-protocol,jetty-server): core and wire convert in one module (Fixes #200)`.

### Task 6: Each shared cap is defined once

**Issue:** #199 (the second list), #229 (split-ratio limits), #125 (bullets 3 and 4).

**Files:** Modify `crates/jetty-core/src/{layout,agent}.rs`, `lib.rs`; `crates/jetty-protocol/src/caps/limits.rs`,
`messages/layout.rs`; `crates/jetty-persist/src/store.rs`; `crates/jetty-ui/src/panes.rs`;
`crates/jetty-dbus/src/token.rs`, `crates/jetty-platform/src/activation.rs`; `crates/jetty-server/src/lib.rs`.

**Requirement:**
- Core owns and exports: the agent id length, the display-name length (today `MAX_TITLE`), the notification caps,
  the command length, `MIN_SPLIT_RATIO` and `MAX_SPLIT_RATIO`. Protocol, persist, the server and the UI alias them.
  `git grep -n '0\.05\|0\.95' -- crates/jetty-protocol/src crates/jetty-ui/src/panes.rs` prints nothing.
- A const assert ties `MAX_SPLIT_DEPTH <= MAX_LAYOUT_DEPTH`. The workspace's terminal count has its own named cap.
- `jetty-platform` re-exports `jetty-dbus`'s token cap. One test in `jetty-ui` ties config's `MAX_PROFILE_AGENT`
  and platform's token cap to the protocol's. The tests that only compared two copies of an alias are deleted.
- `MAX_DESKTOP_HINT`'s doc says what bounds it (the tray's own two sentences, pinned in `services_check.rs`).

**Tests:** existing cap tests pass; `the_token_cap_is_the_protocols` (`jetty-ui/src/app/raise.rs`) also covers config's agent cap.

- [ ] Grow the pin test; see it fail with one copy changed. Move the constants; run `cargo test --workspace`.
  Commit: `refactor(jetty-core,jetty-protocol): each shared cap has one definition (Refs #199, #229, #125)`.

### Task 7: Capped types for what the server builds

**Issue:** #199, #123.

**Files:** Create `crates/jetty-protocol/src/capped.rs` and its tests. Modify `messages/{views,server,term}.rs`,
`caps/server.rs`, `convert.rs`; `crates/jetty-server/src/{view,overview_view}.rs`, `router/` builders;
`crates/jetty-ui/src`, `crates/jetty-tray/src`, `crates/jetty-render/src` where a field's type changed.

**Requirement:**
- No field of a server-to-client type is a bare `String` or `Vec`. The exceptions are counted against other fields
  (`TermUpdate.changed`, `row_starts`, a row's runs) and are listed once in `caps`'s module doc.
- Every text #199 lists as unchecked has a cap: `TabView.title`, `AgentView.{name, title, session_id}`,
  `ClosedSessions` (a count cap, `title`, `cwd`), `Welcome.server_version`.
- `wire_name` and `wire_path` are gone; the types' constructors are the only cut.
- `validate_server_msg` keeps only cross-field rules (update row counts, Overview totals) and is exhaustive.
- The Overview and the workspace list stop at their caps in build order, and the server logs once at `warn` (#123).
  The tab count needs no cap of its own in what the server builds (a tab holds a terminal); the decode check stays.

**Tests:** in `capped`'s tests: `a_name_cuts_on_a_character_boundary`, `a_path_over_the_cap_is_absent`,
`decoding_over_the_cap_is_refused`, `a_capped_value_encodes_as_the_plain_one`. In the server:
`every_built_view_decodes` (state: `view.rs`'s `long_git` and `in_workspace_msg`, and `overview_view.rs`'s `view`
and `board_for`), driving each builder with text at, and one over, each cap and reading the frame back;
`an_overview_over_the_cap_is_cut` (state: `view_lists_shown_and_detached_workspaces`). Adversarial: multi-byte text
whose cut falls inside a character; an agent title of `jetty_agents::MAX_TITLE_CHARS`; a closed session with an
over-long folder; a model one terminal over `MAX_OVERVIEW_TERMINALS`.

**Interfaces:** `WireName` (`cut(&str) -> Self`), `WirePath` (`new(&str) -> Option<Self>`),
`WireText<const MAX: usize>` and `WireVec<T, const MAX: usize>` (`cut(..) -> Self`,
`try_new(..) -> Result<Self, CapError>`). All deref to `str` or `[T]`, re-exported at the crate root.

- [ ] Write the `capped` tests; see them fail. Implement the types. Write `every_built_view_decodes`; see it fail
  for a text the server does not cut today (if every one is cut, remove one cut to see it fail). Change the fields.
- [ ] Run `cargo test --workspace`; golden bytes unchanged. Commit:
  `feat(jetty-protocol,jetty-server)!: server-built text and lists cannot exceed their caps (Refs #199, #123)`.

### Task 8: Capped types for what a client sends; frame caps

**Issue:** #199 (client side, frame caps), #125 (the empty token).

**Files:** Modify `crates/jetty-protocol/src/messages/{client,launch}.rs`, `keys.rs`, `search.rs`, `framing.rs`,
`caps/{limits,client}.rs`; `crates/jetty-server/src/{client,listener}.rs`; `crates/jetty-ui/src` (where client
messages are built: `input.rs`, `input_router.rs`, `search.rs`, `menus.rs`, `workspaces.rs`, `profiles.rs`,
`app/raise.rs`, `conn.rs`); `crates/jetty-tray/src/{service,conn}.rs`; `apps/client/src/main.rs`, `apps/tray/src/main.rs`.

**Requirement:**
- No field of a client-to-server type is a bare `String` or `Vec`; payloads refuse, they never cut.
- `validate_client_msg` keeps only number and dimension rules and is exhaustive.
- A cap refusal reaches the server's read loop with its `CapError`, and gets today's `Notice`; the connection
  stays. A malformed body still drops the client.
- Decoding a list or text stops at the cap; no allocation is sized by the claimed length.
- The server reads handshake frames under `MAX_HANDSHAKE_FRAME` and later frames under `MAX_CLIENT_FRAME`. Clients
  read handshake answers under `MAX_HANDSHAKE_FRAME` and refuse to write a frame over `MAX_CLIENT_FRAME`.
- An activation token is 1 to 256 printable ASCII bytes; `valid_activation_token("")` is false.

**Tests:** `a_claimed_count_over_the_cap_is_refused_early` (a hand-built frame claiming `u32::MAX` arguments);
`the_largest_valid_message_fits_its_frame_cap` (a `Paste` of `MAX_PASTE`, an `Attach` with a full `LaunchSpec`);
`an_empty_activation_token_is_refused`. In `jetty-server/tests/security.rs` (state:
`oversized_resize_rejected_not_applied`, which keeps passing; `raw_stream` and `send_hello` in `tests/common/mod.rs`):
`an_over_cap_text_gets_a_notice_and_the_next_message_works`, `a_frame_over_the_client_cap_drops_the_client`.
`pacing.rs`'s `MAX_PASTE` paste still passes. Adversarial: text exactly at the cap; a NUL in an argument; an
over-cap `Hello` (dropped, no `Notice`).

**Interfaces:** `FrameReader::with_limit(inner: R, limit: usize) -> Self`, `FrameReader::set_limit(&mut self, usize)`;
`MAX_HANDSHAKE_FRAME`, `MAX_CLIENT_FRAME`; `cap_refusal(&io::Error) -> Option<&CapError>`. `read_msg` is unchanged.

- [ ] Write the tests; see each fail. Implement. If Task 0 found the `CapError` cannot leave the decode, record a
  ruling: the `Notice` then names no field.
- [ ] Run `cargo test --workspace`; golden bytes unchanged. Commit:
  `feat(jetty-protocol,jetty-server)!: client payloads are capped by type; frame caps per direction (Fixes #199, #125)`.

### Task 9: One client handshake

**Issue:** #196 ("Protocol clients").

**Files:** Create `crates/jetty-protocol/src/handshake.rs`. Modify `crates/jetty-ui/src/conn.rs`,
`crates/jetty-tray/src/conn.rs`, and `tools/jetty-drainbench/src/client.rs` if it hand-rolls one.

**Requirement:** `git grep -n 'ClientMsg::Hello {' -- crates apps tools` finds `handshake.rs` and tests only. The
function writes `Hello` then `Attach`, then reads one message. A refusal already received outranks a failed write.
`jetty-ui`'s reader thread runs it before its loop, and the writer drains its queue only after it succeeds.

**Tests:** in `handshake.rs`, with two closures over a script: `hello_then_attach_then_welcome`,
`a_refusal_outranks_a_failed_write`, `a_welcome_at_an_unsupported_version_is_incompatible`,
`anything_but_welcome_is_refused`, `a_hang_up_is_reported`. `jetty-ui`'s `attach_follows_hello`,
`attach_carries_the_launch`, `welcome_at_an_unsupported_version_is_incompatible` and the tray's `conn/tests.rs`
keep passing. New in `conn.rs` (state: its scripted transport and `wait_for`):
`messages_queued_before_welcome_follow_attach_in_order`. Adversarial: stop requested while waiting for `Welcome`.

**Interfaces:**
```rust
pub struct ClientHello { pub client_version: String, pub attach: AttachTo, pub launch: Option<LaunchSpec>, pub env: ClientEnv }
pub struct Welcomed { pub proto: u32, pub server_version: String }
pub enum HandshakeError { Incompatible { server_proto: u32, server_version: String }, NotWelcome, HungUp, Io(io::Error) }
pub fn client_handshake<S, R>(send: S, recv: R, hello: ClientHello, supported: &[u32]) -> Result<Welcomed, HandshakeError>
where S: FnMut(&ClientMsg) -> io::Result<()>, R: FnMut() -> io::Result<Option<ServerMsg>>; // Ok(None): the peer closed
```

- [ ] Write the tests; see them fail. Implement; move both callers. Run `cargo test -p jetty-protocol -p jetty-ui -p jetty-tray`.
- [ ] Commit: `refactor(jetty-protocol,jetty-ui,jetty-tray): one client handshake (Refs #196)`.

### Task 10: Protocol 19: members with no production sender go

**Issue:** #203 (jetty-protocol bullet 1), #240 (`display_offset`).

**Files:** Modify `crates/jetty-protocol/src/lib.rs`, `messages/{client,term}.rs`, `tests/golden.rs`,
`tests/samples/mod.rs`; `crates/jetty-server/src/router/{commands,panics,observers,queries}.rs`, `query.rs`;
`crates/jetty-server/tests/` (`common/mod.rs`, `session.rs`, `isolation.rs`, `queries.rs`, `security.rs`,
`overview.rs`, `scratch.rs`); `tools/jetty-drainbench/src/run.rs`; every user of `display_offset`.

**Requirement:** `ClientMsg::{Input, SelectText, SelectTextAbs}` and `TermUpdate::{epoch, scrolled}` are gone, with
the router code only they reached. `PROTO_VERSION` is 19. Tests type through `Text` (or the `Key` a window would
send) and select through `SelectRange`. `TermUpdate.display_offset` is `viewport_offset` everywhere, in its own commit.

**Tests:** every server test that typed or selected keeps its assertion. `pos` and `select_range` move from
`tests/queries.rs` to `tests/common/mod.rs`. `select_text_abs_answers_empty` is deleted with its message. The index
pin of Task 1 and the golden bytes change here.

- [ ] Delete the members; fix what breaks; move the pinned bytes; rename `proto_version_is_18`. Commit:
  `feat(jetty-protocol)!: protocol 19 drops Input, SelectText, SelectTextAbs, epoch and scrolled (Refs #203)`.
- [ ] Rename `display_offset` (no byte moves). Commit: `refactor: display_offset is viewport_offset (Refs #240)`.

### Task 11: Protocol 19: `SelectTab` and `MoveTab` carry a `TabId`

**Issue:** #216 (wire half, D11).

**Files:** Modify `crates/jetty-protocol/src/messages/client.rs`, `tests/golden.rs`, `tests/samples/mod.rs`;
`crates/jetty-server/src/router/commands.rs`, `tests/windows.rs`; `crates/jetty-ui/src/app/commands.rs`; every `SelectTab` sender.

**Requirement:** as the decisions table. The UI resolves the id from the workspace view it holds when it sends.

**Tests:** in `crates/jetty-server/tests/windows.rs` (state: `attach_with_two_tabs` and `tab_ids`, plus one more
`NewTab`): `a_tab_moves_by_id_after_an_earlier_tab_closed`, `selecting_a_tab_of_another_workspace_is_ignored`.
Adversarial: an id that never existed; `to` past the end.

**Interfaces:** `ClientMsg::SelectTab { tab: TabId }`, `ClientMsg::MoveTab { tab: TabId, to: u32 }`.

- [ ] Write the tests; see them fail to compile. Implement. Commit:
  `feat(jetty-protocol,jetty-server,jetty-ui)!: SelectTab and MoveTab name the tab by id (Refs #216)`.

### Task 12: Protocol 19: `Sync` and `Synced`

**Issue:** the roadmap brief (plans 15 and 17 need it).

**Files:** Modify `crates/jetty-protocol/src/messages/{client,server}.rs`, `tests/golden.rs`, `tests/samples/mod.rs`;
`crates/jetty-server/src/client.rs`, `session.rs`, `session/queries.rs`, `router/commands.rs`, `tests/{queries,tray_attach}.rs`.

**Requirement (the guarantee, stated in both variants' rustdoc):** the server sends `Synced { id }` on the same
connection after the router has handled every message that connection sent before the `Sync`, and has queued every
reply and push those messages caused. It is written after every such reply on that connection, including the
answer to a query still running. It promises nothing about PTY output, the agent host or the context host, nor
about `Pace` and `FrameDone` (they never reach the router), nor about the timer pushes Task 0 listed. A push to
another window is queued there, not yet read. `Sync` counts against the queue budget like a query.

**Tests:**
- `synced_waits_for_a_running_query` in `session/queries/tests.rs` (state: its `fixture`, `terminal` and `search`,
  as `every_ready_message_is_written_before_the_next_chunk` builds them): a multi-chunk search, then the sync
  entry. `Synced` is read after the `SearchResult`. This fails if `Synced` is queued as an ordinary message.
- `synced_follows_every_earlier_reply` in `tests/queries.rs` (state: `a_query_waiting_for_a_terminal_does_not_stall_the_router`,
  which holds a terminal's lock): `Search`, `SelectRange`, `Sync`, then release; the arrival order ends with `Synced`.
- `a_tray_connection_can_sync` in `tests/tray_attach.rs`. Adversarial: two `Sync`s with one id; a `Sync` flood from
  a window that does not read (dropped at its budget, as `a_window_flooding_queries_without_reading_is_dropped`).

**Interfaces:** `ClientMsg::Sync { id: u64 }`, `ServerMsg::Synced { id: u64 }`, each the last variant of its enum.
The tests here send and read them directly; `tests/common/mod.rs` is left to plan 15.

- [ ] Add the two variants and see `cargo check -p jetty-server` fail on the router's match (the roadmap's check, a
  second time). Write the tests; see them fail.
- [ ] Implement. Run `cargo test -p jetty-protocol -p jetty-server`; record counts. Commit:
  `feat(jetty-protocol,jetty-server): Sync and Synced, a barrier for tests and tools`.

### Task 13: Protocol 19: the Overview says it was cut

**Issue:** #123.

**Files:** Modify `crates/jetty-protocol/src/messages/views.rs`, `tests/golden.rs`;
`crates/jetty-server/src/overview_view.rs`; the UI and tray sites that build an `OverviewView` in tests.

**Requirement:** `OverviewView.truncated: bool`, last field, true when Task 7's cut dropped anything.
**Tests:** extend `an_overview_over_the_cap_is_cut` (false at the cap, true one over); `overview_messages_are_pinned` moves.

- [ ] Extend the test; see it fail. Implement. Commit:
  `feat(jetty-protocol,jetty-server): an Overview cut at its cap says so (Fixes #123)`.

### Task 14: Protocol 19: the adapter supplies the consent sentence

**Issue:** #285.

**Files:** Modify `crates/jetty-core/src/agent.rs` (`GlobalIntegration`), `agent/conformance.rs`;
`crates/jetty-agents/src/claude/mod.rs`, `tests/host.rs`; `crates/jetty-protocol/src/messages/views.rs`,
`tests/golden.rs`; `crates/jetty-server/src/router/agents.rs` (`consent_view`); `crates/jetty-ui/src/consent.rs`.

**Requirement:** `GlobalIntegration.summary` and `ConsentView.summary` (capped text, cut by the server) hold the
sentence that says what is added and why. `intro` shows it, then the path. For Claude Code the dialog's text is
byte for byte what it is today. The conformance suite requires a non-empty summary.

**Tests:** `consent.rs`'s existing `intro` test keeps its expected string; new `the_intro_is_the_adapters_sentence`
with a second adapter's wording. Adversarial: a summary over its cap; an empty one.

- [ ] Write the tests; see them fail (`cargo test -p jetty-ui the_intro_is`). Implement. Commit:
  `feat(jetty-core,jetty-agents,jetty-protocol,jetty-ui): the adapter words its consent question (Fixes #285)`.

### Task 15: Closing

- [ ] Tag a backup (`git tag -f pre-rebase-wire-boundary HEAD`), then `git -c rerere.enabled=false rebase main`.
  Re-read every file both sides changed. Rebuild. **From this rebase until the owner lands, no other roadmap branch
  is rebased or landed; say so in the report.** Then `scripts/check.sh`: record "Passed: N, Failed: 0".
- [ ] Record the output of the roadmap's checks: `git grep -n '_ =>' crates/jetty-protocol/src crates/jetty-term/src/wire.rs`
  (each remaining line annotated with the type it matches on; none a wire enum); the E0004 lines from Task 3; the
  structural greps of Tasks 2, 3, 6 and 9; `grep -n 'PROTO_VERSION: u32'` (19).
- [ ] File follow-up issues: the UI's line for a cut Overview; a bound on one workspace's terminals if Task 0
  found none; anything the ledger deferred.
- [ ] Comment on the shared issues: #203 (left: the perf bullet for plan 19, the standards notes for plan 12);
  #196 (left: the sleep census for plans 15 and 17, docs for plan 12); #229 (the split-ratio bullet is done); #240
  and #250, both closed (their wire bullets are done); #294 (no wire change is left); #215 (tab indexes in `Command`).
- [ ] Report the ledger. Do not land. After the owner lands, close #198, #199, #200, #125, #123 and #285 by hand:
  `gh issue close <n> --comment "landed in <sha>"`.
