# Platform Seam Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** OS code in `jetty-platform` sits behind named capabilities that a port can implement, the temp-file-and-rename
writer and the client's command line each exist once, and the client and the tray stop linking a PTY library.

**Architecture:**
- **One physical seam.** Every file of `jetty-platform` that names `std::os::unix`, `rustix` or `nix` moves under
  `src/unix/` (one file per capability: `child`, `process`, `ipc`, `files`, `replace`, `paths`, `time`, `random`,
  `pty`) or stays in the desktop modules. `lib.rs` selects them with `cfg` and re-exports the same root names, so
  other crates' imports do not change except for the renames Task 1 lists.
- **Capabilities are `cfg`-selected modules; activation is the one trait.** A capability with one implementation
  per target is a module with one public API. Raising a window is chosen at run time (Wayland, X11, none) and
  needs a fake, so it is a trait, `Activator` (#126).
- **PTY plumbing behind a feature.** `portable-pty` becomes optional; feature `pty` (enabled only by `jetty-pty`)
  holds `dup_master_fd`, `set_nonblocking`, `Waker` and the writable wait.
- **One writer.** `jetty_platform::replace_file(path, bytes, &ReplaceOptions)` replaces five copies
  (`jetty-persist`, `jetty-config`, `jetty-agents`, `jetty-tray`'s hints, `jetty-pty`'s script install) and the
  latency probe's token writer. `ReplaceOptions` has no `Default`: each caller writes all four choices.
- **The settings lock moves down.** `jetty-config`'s I/O half takes its lock and its stamp check from
  `jetty-platform` and loses its own `#[cfg(unix)]` lines. Its schema half still names no I/O.
- **One `launch` module**, in `jetty-platform`: target to argv, the token environment, the binary lookup and the
  reaped spawn. `apps/client` and `apps/tray` map their own target types onto it; the flag names exist once.
- **Not changed:** `jetty-pty`'s ports and `SpawnSpec` (plan 15); the wire; the Wayland session file's place and
  internals (the keypad plan moves it); the server's composition (already in `apps/server/src/lib.rs`, see Task 0);
  every security check's behaviour (`peer_is_us`, private folders and files), which moves with its tests.

**Tech Stack:** Rust 1.100, edition 2024; `rustix`, `nix`, `interprocess`, `thiserror` (all present). No new
dependency. The gate needs the `x86_64-pc-windows-gnu` target (owner decision 2).

**Spec:** issues #239 (the `jetty-platform` half and its comment), #189, #225, #349, #126 (bullets 1 and 4), #211
(jetty-context bullet 3), #219 (the activation token bullet), #306 (the `jetty-platform` bullet and the EINTR bullet),
#295, #186. Read each with `gh issue view <n> --comments`; the issue wins where this plan is silent.
Roadmap: `docs/superpowers/plans/2026-12-09-review-00-roadmap.md`. **Binding:** `docs/engineering/standards.md`
(§1.1, §1.2, §1.5, §2, §3), ADR-0021 (activation, the tray), ADR-0014 (one client process per window).

## Owner decisions taken by this plan

| # | Decision | Today | This plan's choice, and why it is the more robust one | Cost of choosing otherwise |
|---|---|---|---|---|
| 1 | May `jetty-config`'s I/O half depend on `jetty-platform`? | No workspace dependency. It carries its own temp-file writer, two `#[cfg(unix)]` lines and `File::try_lock`. Plan 05 split it into `schema` (pure, held by the test `the_schema_half_names_no_io`) and `io`. | **Yes, the I/O half only.** The layering test gains `jetty_platform` in the names the schema half may not use. Every crate that depends on `jetty-config` already links `jetty-platform`, so no binary gains a crate. The stamp check of #349 and the lock then exist once, under the same security rules as the other writers. | The roadmap's fallback (pass the file mode in, stay free of `cfg`) leaves a second writer: the stamp check is written twice, a fix to one copy misses the other again, and the "Done when" grep cannot pass. Injecting a writer port instead changes `write_setting`'s public shape for three callers. |
| 2 | Does the gate check a Windows build? | No. `jetty-platform` fails `cargo check --target x86_64-pc-windows-gnu` with 30 errors (#239's comment). Windows support (#21) is not started. | **Yes, narrowly:** `cargo check` of `jetty-platform` and of the pure crates that pass in Task 11. It proves one thing: no Unix code outside `src/unix/` and the desktop modules. Unix-only capabilities are absent on Windows, not stubbed, so a missing port is a compile error and never a weaker guarantee at run time. The gate also checks that the client and the tray do not link `portable-pty`. | No check: the split holds only until the next `use std::os::unix` in a shared file, and #21 starts by untangling again. Cost of the check: the target must be installed (`rust-toolchain.toml` lists it; one download), the gate fails offline on a fresh machine until then, and gate time grows (NOT MEASURED). |
| 3 | Which crate holds `launch`? | `apps/client` and `apps/tray` each build the command; the copies drifted (#225). | **`jetty-platform`**, with a neutral `LaunchTarget` (ids as `u64`) and an `ActivationToken` type that only a valid token can construct. Which variables carry a token, how to find a binary whose file was replaced, and the reaped spawn are OS matters that differ per port. One function builds the whole `Command`, so no caller can forget the token step. | `jetty-protocol`: the wire crate gains process spawning, environment and file checks, and the server links them. A new crate: a 16th crate for about 150 lines (standards §1.2 prefers a module). Cost of this choice: `jetty-platform` knows six flag names of `jetty`, and the round-trip test lives in `apps/client`, beside the parser. |
| 4 | Trait or `cfg`-selected module, per capability | No trait; free functions. Standards §1.1 says "each behind a trait". | **Module** for child watch, process facts, IPC endpoint, private files, paths, time: one implementation per target, chosen at compile time. The ports that need fakes already exist above them (`Source` in `jetty-pty`, core's ports). For IPC and private files a trait would also let a caller supply an implementation that skips the peer check or the mode. **Trait** for activation only (`Activator`). **Feature module** for PTY plumbing (Unix-only by nature; standards allow `#[cfg]` inside `pty`). §1.1's sentence is edited to say this; a new ADR records it. | A trait per capability: a `dyn` or a generic through `PtySpawner`, the git runner and every store, with no second implementation to check it against, and replaceable security checks. |
| 5 | What each caller of `replace_file` asks for (#189) | Five copies, five sets of guarantees. | The table below. Always: an exclusive temp file (never follows a link at the temp name), mode set before the first byte, `fsync` before the rename, the temp removed on failure. | Per-copy rules stay unstated, as #189 found them. |
| 6 | A settings lock that cannot be taken (#349) | The write goes on unlocked and says nothing. | **Go on, and say so:** `write_settings` returns `Saved::Unlocked`, and the window and the tray log it at `warn`. The stamp check inside `replace_file` narrows the unguarded gap from the temp write and its `fsync` to two system calls. | Refuse to save: a user on a file system without locks can never save from the UI. Stay silent: a lost edit has no trace. |
| 7 | `nix` (the roadmap says "dropped or reduced to one use") | One user lookup (`getpwuid`) and the route to `localtime_r`/`mktime`. | **Keep both uses, Unix-only**, in `unix/process.rs` and `unix/time.rs`. Task 2 records which of `Cargo.lock`'s three `nix` majors leave the client's tree with `portable-pty`. | Dropping it needs `libc` as a direct dependency and a new `unsafe` `getpwuid_r` with its buffer loop: more `unsafe` to audit for one crate fewer. |
| 8 | New Window after the running binary was replaced (#225, suspected) | `open_window` uses `current_exe()`; after an upgrade that path ends in ` (deleted)` and New Window fails in every open window. | **Fall back:** the running binary if its file exists, else `jetty` beside it, else `jetty` from `PATH`. A newer client meets the old server through the version check (ADR-0015). | Keep failing: every window opened before an upgrade loses New Window until it is closed. |
| 9 | Where New Window's activation token comes from (#219) | eframe/winit. ADR-0021 found that compositors with focus-stealing prevention ignore such tokens, which is why Reveal moved to `Activator`. | **The window's `Activator` when it has one, else eframe's as today.** One token request is in flight per window: a launch and a reveal never share or replace each other's. The owner checks GNOME and KWin before landing (Task 12). | Leave it: a new window may open behind the others on those desktops. Plan 17 merges the two wait machines; this plan only adds the rule that keeps them apart. |
| 10 | No home folder (#295; the owner said yes on the issue) | `state_dir()` and `config_path()` root the path at `/`. | **In this plan.** Both return `PlatformError::NoHome`; each binary prints it and exits non-zero before it opens anything. The window shows the server's line through the existing start-error path. | A later plan: the same call sites are edited twice. |
| 11 | The client's trust check written twice (#186) | `connect_at` then `peer_is_us` in `conn.rs` and `handoff.rs`. | **In this plan:** `connect_trusted_at` does both, so a client path cannot connect without the check. | Plan 17 inherits two copies while it rewrites `conn.rs`. |

### What each caller asks of `replace_file` (decision 5)

| Caller | `mode` | `symlink` | `sync_dir` | `unless_changed` | Differs from today |
|---|---|---|---|---|---|
| `jetty-persist` stores | `Private` | `ReplaceLink` | `false` | `None` | The temp file no longer follows a link at its name. Stale temps are still swept. |
| `jetty-config` settings | `KeepExisting` | `WriteThrough` | `true` | the stamp read | Directory sync and the stamp check are new (#349). |
| `jetty-agents` consented write | `KeepExisting` | `ReplaceLink` (it resolves the link itself, then refuses one swapped in) | `true` | the stamp read | The second `still_the_one_read` moves inside the writer, after the temp write. |
| `jetty-tray` hints | `Private` | `ReplaceLink` | `false` | `None` | Mode 0600 (was the umask's), a unique temp name, `fsync`. |
| `jetty-pty` integration scripts | `Private` | `ReplaceLink` | `false` | `None` | None seen by a shell. |
| latency probe token (`tools/`) | `Private` | `ReplaceLink` | `false` | `None` | The temp file no longer follows a link at its name. |

`sync_dir` is `true` where a person was told "saved" (settings, consent) and `false` for state Jetty rewrites often.

## Global Constraints

- Execute in its own worktree: `scripts/new-worktree.sh platform-seam`. Never commit on `main`. This session does
  not land: the owner lands with `scripts/land.sh`.
- TDD: every new check is shown failing once before it is trusted. The gate is `scripts/check.sh`. Report counts
  ("Passed: N, Failed: 0"), never "tests pass".
- Conventional Commits scoped by crate (`refactor(jetty-platform): …`, `fix(jetty-config): …`,
  `refactor(jetty-client-app): …`). Stage by path. `Fixes #189`, `#225`, `#349`, `#295` and `#186` go on the commit
  that finishes each. #239, #126, #219, #306 and #211 are shared: `Refs #<n>`, never `Fixes` (Task 0 checks #211).
- Keep a ledger of rulings (each deviation from this plan, the reason, the cost if wrong). Report it at the end.
- A restructuring: one cut per task; every task leaves the whole suite green. No behaviour changes except the rows
  of the two tables above. Any other user-visible difference found on the way is a ruling, not a silent fix.
- Security (standards §1.5) does not weaken: private folders stay 0700 and files 0600 with the owner check through
  the open handle; `peer_is_us` keeps its meaning; each moved check keeps its existing tests, unchanged.
- Standards: `thiserror` in `jetty-platform` and `jetty-config`; no `unwrap`/`expect` outside tests; `unsafe` only
  in `jetty-platform`, each block with a `// SAFETY:` comment; nothing blocks a PTY read loop (the renamed waits
  cost what they cost today: no allocation, no lock); no file or process I/O is added to the UI thread.
- Features unify in a workspace build, so `cargo test --workspace` always compiles `jetty-platform` with `pty`.
  Only `cargo tree -p <app>` and the gate's per-app clippy show a missing gate. Use them, not the workspace build.
- Plans 15 (`jetty-server`, `jetty-pty`'s ports) and 16 (`jetty-ui` commands) run in parallel. Outside
  `jetty-platform`, `jetty-config/src/io` and the two launch call sites, edit only the lines a rename or a call
  site forces. In `jetty-pty`: the feature line, renamed imports and calls, and `integration.rs`'s writer.
- No wire change. No measurement steps: `scripts/check.sh` only; a cost that cannot be argued away goes to plan 19.
- The keypad plan (`docs/superpowers/plans/2026-12-10-keypad-and-modifiers.md`) renames `Activator` to
  `WaylandSession` and moves its file. It may land first; Task 0 finds out and Task 7 adapts.

## Review Focus

1. **A settings file that is a symlink** (a dotfile manager). After a write the link is still a link and its target
   holds the new text, for `jetty-config` and for the consented write; a state file's link is replaced. *Tasks 3, 5.*
2. **Another program saves while the temp file is being written.** Nothing of theirs is lost: the write is refused
   or retried on the new text, and no temp file stays. *Tasks 3, 5.*
3. **Something planted where Jetty writes:** a symlink at the temp name, a FIFO at a private path. No write through
   the link, no wait on the FIFO. *Task 3.*
4. **A renamed client flag, and a token that is invalid or inherited.** The tray's launch still parses; an invalid
   token cannot reach a child's environment; with no token both variables are removed. *Task 6.*
5. **A New Window and an Overview "Open" in the same 300 ms.** Each gets its own token or goes without after the
   wait; neither takes the other's. *Task 8.*

## Out of scope

- **Plan 15 (`server-structure`):** #239's `jetty-pty` half (the emulator's mutex in `TerminalSink`/`TerminalIo`,
  `SpawnSpec`, an in-memory `TerminalIo`).
- **Plan 17 (`ui-app-split`):** merging `LaunchQueue` and `RevealWait` into one machine, and carrying
  `ActivationToken` through `WindowLaunch` (#219's structural half).
- **Plan 19 (`perf-review`):** `open_window` and `xdg-open` spawned on the UI thread (#219).
- **Plan 12 (`review-docs`):** the standards text beyond the two sentences Task 11 edits.
- **#126 stays open:** bullet 2 (raising properly on X11, an owner decision; with the trait it is one contained
  impl) and bullet 3 (the `wl_proxy_get_display` soundness check, in a file the keypad plan is moving).
- **#306 stays open:** its `jetty-vt`/`jetty-server` bullets, and the `jetty-pty` bullets that need a seam in
  `jetty-pty`, not in the platform (the `env_clear` wiring test, the scripted source's missing answer, `wait_code`'s
  log level, `start_folder`'s home seam).
- **#258** (`xdg-mime`'s hung child): no `xdg-mime` call exists in `crates` or `apps` at `0d7ac49b`. It stays with
  the links work.
- **#225's "thin main" note:** the launch code leaves both mains here; the rest is a follow-up issue (Task 12).
- **#21, #22:** the Windows and macOS implementations. This plan makes their absence a compile error.

---

### Task 0: Pre-flight

- [ ] Predecessors. Plans 04, 05, 07: `git grep -n 'fn still_the_one_read' crates/jetty-agents/src`,
  `git grep -n 'fn write_settings_with' crates/jetty-config/src/io`, `git grep -n 'pub fn home_dir_from'
  crates/jetty-platform/src` each print a line. Plan 13: `git grep -n 'pub fn client_handshake'
  crates/jetty-protocol/src` and `git grep -n 'Synced' crates/jetty-protocol/src` each print a line. If plan 13's
  names are missing, stop: this plan lands after it.
- [ ] Read `docs/superpowers/plans/2026-12-10-review-13-wire-boundary.md` and its execution record. Record what it
  changed in `crates/jetty-ui/src/conn.rs`, `crates/jetty-ui/src/handoff.rs` and `crates/jetty-tray/src/conn.rs`
  (Task 9 edits the same functions), and where `valid_activation_token` now lives
  (`git grep -n 'pub fn valid_activation_token' crates/jetty-protocol/src`).
- [ ] The keypad plan: `git grep -n 'WaylandSession' crates/jetty-platform/src | head -1`. A hit means it landed:
  read its record, and in Task 7 read "the Wayland session type" for `Activator`. Record a ruling.
- [ ] The roadmap brief's last bullet (the server's composition shared with the drain bench) is already done by
  plan 02. Confirm with `git grep -n 'pub fn compose' apps/server/src/lib.rs` and
  `git grep -n 'compose' tools/jetty-drainbench/src`; record it and plan nothing for it.
- [ ] Re-locate what the tasks name:

  | Role | Command |
  |---|---|
  | The platform's source files and sizes | `wc -l crates/jetty-platform/src/*.rs` (15 files, 4329 lines at `0d7ac49b`) |
  | Every temp-file-and-rename | `git grep -n 'fs::rename' -- crates tools` (production lines at `0d7ac49b`: `jetty-persist/src/atomic.rs` twice, one the quarantine; `jetty-config/src/io/write.rs`; `jetty-agents/src/settings_write.rs`; `jetty-tray/src/hints.rs`; `jetty-pty/src/integration.rs`; `tools/jetty-latency-probe/src/token.rs`) |
  | Users of the fd-level helpers | `git grep -n -E 'PidFd\|poll_pty_and_child\|poll_readable\|dup_master_fd\|set_nonblocking\|Waker\|poll_writable_or_woken' -- crates apps tools ':!crates/jetty-platform'` |
  | The two command builders and lookups | `git grep -n -E 'TOKEN_VARS\|fn (window\|launch)_command\|fn (server\|client)_binary\|current_exe' -- apps` |
  | The client's parser and its test helper | `git grep -n -E 'fn parse_args\|fn parse\(' apps/client/src` |
  | The settings writer, its lock and its tests | `git grep -n 'fn ' crates/jetty-config/src/io/write.rs` |
  | The activation file and its users | `git grep -l 'xdg_activation' crates/jetty-platform/src`; `git grep -n -E 'Activator\|take_activation_token\|request_activation_token' crates/jetty-ui/src` |
  | The client trust checks | `git grep -n 'peer_is_us' -- crates apps` |
  | Callers of `state_dir` and `config_path` | `git grep -n -E '(state_dir\|config_path)\(\)' -- apps crates tools` (eight at `0d7ac49b`) |

- [ ] Check each issue's claim. #239: `git grep -c 'pub trait' crates/jetty-platform/src` prints nothing (or only
  the keypad plan's `KeyTap`); `cargo tree -p jetty-client-app -e normal | grep -c portable-pty` is above 0. #189:
  the rename list above. #225: both builders exist. #349: `git grep -n 'try_lock' crates/jetty-config/src/io`
  prints a line. #126 bullet 4: `git grep -n 'request_repaint_after(TOKEN_POLL)' crates/jetty-ui/src/app` prints
  two lines (launches, reveals); if so it is done, and Task 12 says so on the issue. #211: read its comments; if
  Task 1's rename is its last open bullet, that commit says `Fixes #211`. A claim that no longer holds is a ruling,
  and its task is dropped.
- [ ] `rustup target list --installed | grep x86_64-pc-windows-gnu`. If absent, ask the owner (decision 2) before
  installing. Record `cargo check -p jetty-platform --target x86_64-pc-windows-gnu 2>&1 | grep -c '^error'`.
- [ ] Ask the owner whether New Window takes focus today on KWin (focus stealing prevention High) and on GNOME.
  If it does on both, drop Task 8 and record it on #219. With no answer, go on: ADR-0021 is the evidence.
- [ ] Run `scripts/check.sh`; record the counts, and separately the count of
  `cargo test -p jetty-platform --features desktop-settings,wayland-activation`.

### Task 1: `jetty-platform` regrouped by capability

- **Issue:** #239 (regrouping, fd-level exports), #211 (jetty-context bullet 3), #306 (the EINTR bullet).
- **Files:** Create `crates/jetty-platform/src/unix.rs`, `src/unix/{child,process,ipc,files,paths,time,random,pty}.rs`
  and `src/error.rs`. Delete (moved) `src/{proc,socket,lock,paths,user,clock,localtime,random,stdio}.rs`. Modify
  `src/lib.rs`, `Cargo.toml`, and the rename call sites: `crates/jetty-pty/src/io.rs`, `crates/jetty-pty/tests/pty.rs`,
  `crates/jetty-context/src/git/runner.rs`, `crates/jetty-ui/src/conn.rs`, `apps/server/tests/sigterm.rs`,
  `apps/server/src/main.rs`.
- **Requirement:** A pure move plus the renames below. `proc.rs` splits into `child`, `process`, `files` and `pty`;
  `socket.rs` becomes `ipc`; `lock.rs` joins `files`; `user.rs` and `stdio.rs` join `process`; `clock.rs` and
  `localtime.rs` become `time`. `git grep -l -E 'std::os::(unix|fd)|rustix::|\bnix::' crates/jetty-platform/src`
  lists only files under `src/unix/` and the desktop modules (the activation file, `desktop.rs`, `font.rs`,
  `open.rs`); a match in a doc comment does not count. `rustix`, `nix` and `interprocess` are declared under
  `[target.'cfg(unix)'.dependencies]`. Linux-only code (`pidfd`, `/proc`, `eventfd`) is under
  `cfg(target_os = "linux")` inside `src/unix/`. No public signature outside `unix/pty.rs` names `AsFd`, `OwnedFd`,
  `BorrowedFd` or `RawFd`. The crate doc lists each capability, trait or module, and why (decision 4).
- **Interfaces** (renames; every other root name is unchanged):
  - `PidFd` becomes `ProcessHandle` (`open`, `send_signal`, `wait_exit`, `has_exited`); its public `AsFd` goes.
  - `poll_pty_and_child` becomes `wait_readable_or_exit(reader: impl Pollable, child: &ProcessHandle, timeout:
    Option<Duration>) -> io::Result<Ready>`; `Ready { readable: bool, exited: bool }` (was `pty`, `child`).
  - `poll_readable` becomes `wait_readable(reader: impl Pollable, timeout: Option<Duration>) -> io::Result<bool>`.
  - `pub trait Pollable` (sealed; on Unix implemented for every `AsFd`), so callers name no fd type.
  - `redirect_stdout_stderr(file: &std::fs::File)`.
- **Tests:**
  - Every existing test of `jetty-platform` moves with its function and passes unchanged except for the renames;
    the count recorded in Task 0 is the same afterwards. The tests of `jetty-pty`, `jetty-context` and `apps/server`
    pass with only the renamed names edited.
  - New, `an_interrupted_wait_is_retried_with_the_time_left` (`unix/child.rs`). It needs a wait that fails with
    `EINTR`; no test builds one, so the task adds a private seam (the retry takes the poll call as an argument) and
    a scripted call. Adversarial: two interrupts then ready; a `None` timeout stays `None` on every retry;
    interrupts until the deadline end as a timeout after a bounded number of calls, never a spin.
- [ ] Write the EINTR test; run `cargo test -p jetty-platform an_interrupted_wait`; it fails to compile (no seam).
- [ ] Move the files, add the seam, rename, fix the call sites. No behaviour edits in moved bodies.
- [ ] Run the structural grep above and `git grep -n -E 'poll_pty_and_child|PidFd|ready\.pty' -- crates apps tools`
  (expected: no line). Run `cargo test -p jetty-platform --features desktop-settings,wayland-activation`, then
  `-p jetty-pty`, `-p jetty-context`, `-p jetty-server-app`; record counts.
- [ ] Commit: `refactor(jetty-platform): OS code sits under unix/, one file per capability` (`Refs #239, #306`;
  `Refs` or `Fixes #211` as Task 0 found).

### Task 2: PTY plumbing behind feature `pty`

- **Issue:** #239 (`portable-pty`, `dup_master_fd`).
- **Files:** Modify `crates/jetty-platform/Cargo.toml`, `src/lib.rs`, `src/unix/pty.rs`; `crates/jetty-pty/Cargo.toml`;
  `scripts/check.sh`. Test: `scripts/tests/check.test.sh`.
- **Requirement:** `portable-pty` is optional; feature `pty` turns on `dup_master_fd`, `set_nonblocking`, `Waker`,
  `Writable` and `poll_writable_or_woken`; only `jetty-pty` enables it. `dup_master_fd` returns an error for a
  negative fd before it borrows it. `cargo tree -p jetty-client-app -e normal | grep -c portable-pty` prints 0, and
  the same for `jetty-tray-app`. The gate fails when either names `portable-pty` (every cargo call stays `--locked`).
- **Tests:**
  - `a_negative_master_fd_is_refused`: a `MasterPty` whose `as_raw_fd` gives `Some(-1)`.
    `dup_master_fd_is_independent` builds a real master; the task adds a small fake beside it. Adversarial: `None`
    still gives its own error.
  - In `check.test.sh`, `t_an_app_that_links_a_pty_library_fails`: the stand-in `cargo` (`sandbox`, `run`) prints
    `portable-pty` for a `tree` call. Adversarial: the gate passes when `tree` prints other crates.
- [ ] Write both tests; run `cargo test -p jetty-platform --features pty a_negative_master_fd` (fails: the fd is
  borrowed) and `bash scripts/tests/check.test.sh` (fails: no such gate line).
- [ ] Make the dependency optional, gate the module, add the gate lines. Run both tests again, the two `cargo tree`
  commands (expected `0`), and `cargo clippy --locked -p <pkg> -- -D warnings` for each of the two apps. Record
  `cargo tree -p jetty-client-app -e normal | grep -c ' nix v'` before and after (decision 7).
- [ ] Commit: `refactor(jetty-platform): the PTY plumbing sits behind feature pty` (`Refs #239`).

### Task 3: `replace_file`, `FileStamp`, the stale sweep and the FIFO refusal

- **Issue:** #189, #349 (the gap), #306 (`jetty-platform` bullet).
- **Files:** Create `crates/jetty-platform/src/unix/replace.rs`. Modify `src/unix/files.rs`, `src/lib.rs`.
- **Requirement:** One writer with the fixed guarantees of decision 5 and the four options. The temp file is in the
  target's directory, named `.<file name>.<pid>.<n>.jetty-tmp`: hidden, unique per process and save, and ending in
  neither the target's name nor its extension (the config watcher's name filter and fish's `*.fish` glob must not
  take it for the real file). `WriteThrough` resolves a link at `path` and replaces its target; `ReplaceLink`
  renames over whatever is at `path`. `unless_changed` is checked after the temp file is written and synced,
  immediately before the rename, without following a link at the final path; on a mismatch nothing is renamed and
  the temp file is removed. `remove_stale_temps` keeps `jetty-persist`'s rules, for the new name. Opening a private
  path for writing never waits on a FIFO and refuses anything that is not a regular file.
- **Interfaces:**
  - `pub fn replace_file(path: &Path, bytes: &[u8], options: &ReplaceOptions) -> Result<(), ReplaceError>`
  - `pub struct ReplaceOptions { pub mode: FileMode, pub symlink: OnSymlink, pub sync_dir: bool,
    pub unless_changed: Option<FileStamp> }` (no `Default`)
  - `pub enum FileMode { Private, KeepExisting }` (`KeepExisting`: the replaced file's bits, 0600 for a new file)
  - `pub enum OnSymlink { ReplaceLink, WriteThrough }`
  - `pub struct FileStamp` (`PartialEq`, `Clone`, `Copy`, `Debug`): `FileStamp::of(&std::fs::Metadata) -> Self`
    (identity, size, modification and change time) and `FileStamp::absent() -> Self`
  - `pub enum ReplaceError { Changed, Io(std::io::Error) }` (`thiserror`)
  - `pub fn remove_stale_temps(path: &Path, now: SystemTime) -> usize`
- **Tests** (state: a `tempfile::tempdir()`; `mode_of` in the private-file tests reads a mode; `mkfifo` in
  `crates/jetty-agents/src/files.rs` shows how a FIFO is made, and the task adds the same helper here):
  - `each_option_does_what_it_names`. Adversarial: `KeepExisting` on a 0644 file and on a missing file; `Private`
    over a 0644 file; `WriteThrough` on a link to a link and on a dangling link; `ReplaceLink` leaves the link's
    old target untouched.
  - `a_link_at_the_temp_name_is_never_written_through`. Adversarial: the planted link points at a file of ours.
  - `a_target_changed_since_the_stamp_is_refused`: rewritten in place with the same length and a restored
    modification time; replaced by rename; deleted; created when the stamp was `absent`; swapped for a symlink.
    Each gives `Changed`, keeps the other program's bytes and leaves no temp file.
  - `a_failed_write_leaves_no_temp_file`: the target's directory is missing; the target is a directory.
  - `overlapping_saves_each_leave_a_whole_file` and the four stale-temp tests of
    `crates/jetty-persist/src/atomic.rs` move here with the sweep, adapted to the new name only.
  - `a_fifo_at_a_private_path_is_refused_without_waiting`: run on a thread with a deadline, so a regression fails
    and does not hang. Adversarial: with a reader on the FIFO and without one.
- [ ] Write the tests; run `cargo test -p jetty-platform replace` and `… a_fifo_at`; they fail (no such function;
  the FIFO open times out).
- [ ] Implement. Decisions: the stamp compare uses the link's own metadata; a directory sync that fails after a
  good rename returns `Ok` (the file is correct), as `jetty-agents` does today. Run the crate's tests; record counts.
- [ ] Commit: `feat(jetty-platform): one replace_file, with its guarantees named by the caller` (`Refs #189, #306`).

### Task 4: The callers outside `jetty-config`

- **Issue:** #189.
- **Files:** Modify `crates/jetty-persist/src/atomic.rs`, `crates/jetty-persist/src/versioned.rs`,
  `crates/jetty-agents/src/settings_write.rs`, `crates/jetty-tray/src/hints.rs`,
  `crates/jetty-pty/src/integration.rs`, `tools/jetty-latency-probe/src/token.rs`.
- **Requirement:** Each caller passes its row of the per-caller table, with a comment at the call site giving the
  reason for each of the four values. `write_atomic`, `temp_path` and the sweep leave `jetty-persist` (the
  quarantine stays); `replace` and `Stamp` leave `jetty-agents` (it uses `FileStamp`); `write_private` leaves
  `jetty-pty`. `create_private_file` and `file_change_time` stop being exported if no caller is left
  (`git grep -n -E 'create_private_file|file_change_time' -- crates apps tools`).
- **Tests:**
  - Must pass unchanged: in `crates/jetty-agents/tests/host.rs`, `settings_write_keeps_symlink_and_mode`,
    `a_file_changed_since_it_was_read_is_not_overwritten`, `a_symlink_swapped_in_since_it_was_read_is_not_followed`,
    `a_symlinked_settings_file_changed_since_it_was_read_is_not_overwritten` and the backup tests; in `jetty-pty`,
    `install_writes_every_script_privately` and `a_linked_stale_temp_file_is_replaced_not_followed` (the second
    adapted to the new temp name); `round_trip` in `hints.rs`; the store tests of `jetty-persist`.
  - New, `the_hints_file_is_private` (`hints.rs`; `round_trip` builds the state). Adversarial: an existing 0644 file.
  - Structural: `git grep -n 'fs::rename' -- crates tools` lists `unix/replace.rs`, the quarantine in
    `jetty-persist/src/atomic.rs`, `jetty-config/src/io/write.rs` (until Task 5) and test code only.
- [ ] Write the hints test; run `cargo test -p jetty-tray the_hints_file_is_private`; it fails (mode 0644).
- [ ] Convert the callers one crate at a time, running that crate's tests after each. Run the structural grep.
- [ ] Commit per crate, for example `refactor(jetty-persist): stores write through replace_file` (`Refs #189`).

### Task 5: The settings writer on `replace_file` and the platform's lock

- **Issue:** #189 (last caller), #349 (all four bullets).
- **Files:** Modify `crates/jetty-config/Cargo.toml`, `src/io/write.rs`, `src/io.rs`, `src/lib.rs` (crate doc and
  exports), `src/layering.rs`; `crates/jetty-platform/src/unix/files.rs`, `src/lib.rs`;
  `crates/jetty-ui/src/app/persist.rs` and `apps/tray/src/main.rs` (the callers).
- **Requirement:** `jetty-config`'s I/O half has no `#[cfg]`, no `fs::rename` and no `try_lock` outside tests. The
  lock is `jetty_platform::lock_file`: Unix `flock`, shared with macOS; absent on Windows (#349 bullet 1). The stamp
  is taken from the file that was read, and a `Changed` from `replace_file` counts as one of the three attempts
  (bullet 3). A write that changes nothing takes no lock and creates neither the folder nor the lock file
  (bullet 4). A lock that cannot be taken for a reason other than another writer gives `Saved::Unlocked`, and both
  callers log it at `warn` (bullet 2). The schema half names no `jetty_platform` item.
- **Interfaces:**
  - `jetty_platform::lock_file(path: &Path, wait: Duration) -> Result<FileLock, LockError>`;
    `LockError::{ Busy, Unavailable(std::io::Error) }`; `FileLock` releases on drop.
  - `jetty_config::write_settings(path, edits) -> Result<Saved, ConfigError>`, and the same for `write_setting`;
    `#[must_use] pub enum Saved { Unchanged, Locked, Unlocked }`.
- **Tests** (helpers in `write.rs`'s test module: `file`, `names`, `LEFT`, `write_between`, `once`):
  - Must pass with only the return type adapted: `write_follows_symlink_and_keeps_it`,
    `write_keeps_permission_bits_of_an_existing_file`, `a_save_landing_mid_write_is_kept`,
    `two_writers_keep_both_edits`, `a_held_lock_ends_in_an_error`, `the_write_settings_doc_states_the_constants`.
  - `a_lock_that_cannot_be_taken_still_saves` also asserts `Saved::Unlocked`;
    `removing_a_missing_key_does_not_rewrite_the_file` also asserts that no lock file exists.
  - New, `a_write_that_changes_nothing_creates_nothing`: a path in a folder that does not exist. Adversarial: the
    folder is still absent afterwards.
  - New, `a_save_landing_during_the_temp_write_is_kept`. `write_between` runs its step before the re-read; this
    needs a step after it, so the task extends the seam. Adversarial: the other save has the old text's length.
  - `the_matcher_finds_io_in_every_form` (`layering.rs`) gains `jetty_platform::…` and `use jetty_platform`.
- [ ] Write the new tests and assertions; run `cargo test -p jetty-config`; they fail (no `Saved`; the lock file
  exists; the late save is lost).
- [ ] Add the dependency (decision 1) and `lock_file`; convert the writer; edit the doc of `write_settings`.
- [ ] `git grep -n -E 'cfg\(|fs::rename|try_lock' crates/jetty-config/src/io` (expected: test lines only). Run
  `cargo test -p jetty-config`, `-p jetty-ui persist`, `-p jetty-tray-app`; record counts.
- [ ] Commit: `fix(jetty-config): the settings writer uses the platform's writer and lock` (`Fixes #189`,
  `Fixes #349`).

### Task 6: The `launch` module

- **Issue:** #225.
- **Files:** Create `crates/jetty-platform/src/launch.rs`, `src/token.rs`. Modify `src/lib.rs`, the activation file
  (it uses `ActivationToken`'s rule in place of its own `check_token`), `apps/client/src/main.rs`,
  `apps/tray/src/main.rs`.
- **Requirement:** `TOKEN_VARS`, each flag name, the two binary lookups and the spawn-then-reap exist once:
  `git grep -n -E 'TOKEN_VARS|"--(attach-workspace|new-workspace|cwd-from|profile|overview|confirm-quit-all)"' --
  apps crates` lists only `launch.rs` and tests. The client's `parse_args` matches on the constants. An invalid
  token cannot be passed to `command`. The lookup follows decision 8. `launch.rs` and `token.rs` compile off Unix.
- **Interfaces** (plan 17 consumes `ActivationToken` and `launch::command`):
  - `pub struct ActivationToken`: `ActivationToken::new(&str) -> Option<Self>` (1 to `MAX_ACTIVATION_TOKEN` bytes
    of printable, non-space ASCII), `as_str(&self) -> &str`; `pub const MAX_ACTIVATION_TOKEN: usize = 256` (now
    exported without a feature).
  - `pub mod launch`: `CLIENT_PROGRAM`, `SERVER_PROGRAM`, `FLAG_ATTACH_WORKSPACE`, `FLAG_NEW_WORKSPACE`,
    `FLAG_CWD_FROM`, `FLAG_PROFILE`, `FLAG_OVERVIEW`, `FLAG_CONFIRM_QUIT_ALL`, `TOKEN_VARS: [&str; 2]`;
    `pub enum LaunchTarget { Workspace(u64), NewWorkspace { cwd_from: Option<u64>, profile: Option<String> },
    Overview { confirm_quit_all: bool } }`; `pub fn args(&LaunchTarget) -> Vec<String>`;
    `pub fn command(exe: &Path, target: &LaunchTarget, token: Option<&ActivationToken>) -> Command` (stdin closed;
    the token in both variables, or both removed); `pub fn sibling_binary(name: &str) -> PathBuf`;
    `pub fn own_binary(name: &str) -> PathBuf`; `pub fn spawn_reaped(cmd: Command, thread_name: &str) ->
    io::Result<()>`.
- **Tests:**
  - `every_launch_target_round_trips_through_the_parser` (`apps/client`; `parse` in its test module runs the
    parser). A helper with an exhaustive `match` on `LaunchTarget` lists the samples, so a new variant does not
    compile until it is sampled. Adversarial: a profile named `--overview`, an empty one, one with spaces and
    non-ASCII; id `u64::MAX`; id 0 is refused by the parser and never produced by the two mappings.
  - `command_sets_or_removes_both_token_variables` (`launch.rs`) replaces
    `window_command_without_a_token_removes_inherited_ones` and the tray's `window_launch_args_and_token`.
    `only_a_valid_token_can_be_built` (`token.rs`) replaces `an_invalid_token_never_reaches_a_window`; the cases of
    `check_token_applies_the_protocol_rule` move there.
  - `the_binary_lookup_survives_a_replaced_file` (a pure form taking the `current_exe` result and an `exists`
    function): a path ending in ` (deleted)`; a missing sibling; a `current_exe` error; a folder named
    `x (deleted)` that exists.
  - The mappings (`WindowTarget` and `Launch` to `LaunchTarget`) each keep one test in their app (the
    `window_command_*` tests and `overview_launch_args`, adapted). The `jetty-ui` test that pins the token cap to
    the protocol's stays.
- [ ] Write the tests; run `cargo test -p jetty-platform launch` and `-p jetty-client-app every_launch_target`;
  they fail to compile.
- [ ] Implement; convert both apps (`open_window`, `server_binary`, `client_binary`, `ProcessLauncher`). Run the
  structural grep and the tests of `jetty-platform`, `jetty-client-app` and `jetty-tray-app`; record counts.
- [ ] Commit: `refactor(jetty-platform): one launch module for the client and the tray` (`Fixes #225`).

### Task 7: The `Activator` trait, and Wayland only where it exists

- **Issue:** #126 (bullet 1).
- **Files:** Modify the activation file, `crates/jetty-platform/Cargo.toml`, `src/lib.rs`;
  `crates/jetty-ui/Cargo.toml`, `crates/jetty-ui/src/app/raise.rs`.
- **Requirement:** `raise.rs` names no Wayland type and no `cfg`: it holds `Option<Box<dyn Activator>>` from
  `window_activator`. `None` still means "ask for attention" through egui, as today (no X11 impl is added: a ruling
  against the issue's wording). `jetty-ui` turns the Wayland feature on only under
  `[target.'cfg(all(unix, not(target_os = "macos")))'.dependencies]`. The concrete type stays `!Send` and `!Sync`
  and keeps its two `compile_fail` doc tests.
- **Interfaces:**
  - Feature `activation` (`raw-window-handle` only): `pub trait Activator { fn pump(&mut self, window: &dyn
    HasDisplayHandle); fn request_token(&mut self, window: &dyn HasDisplayHandle); fn poll_token(&mut self, window:
    &dyn HasDisplayHandle) -> Option<ActivationToken>; fn activate(&mut self, window: &dyn HasDisplayHandle, token:
    &ActivationToken) -> Result<(), PlatformError>; fn close(self: Box<Self>, window: &dyn HasDisplayHandle); }`
    and `pub fn window_activator(window: &(impl HasDisplayHandle + HasWindowHandle)) -> Result<Option<Box<dyn
    Activator>>, PlatformError>` (`Ok(None)` where no implementation applies).
  - Feature `wayland-activation` implies `activation`; the concrete type is `WaylandActivator`, or the keypad
    plan's `WaylandSession` if Task 0 found it.
- **Tests:** The activation file's remaining tests and `raise.rs`'s tests (`raise_plan`, `RevealWait`) pass
  unchanged. New, in `raise.rs`: `a_scripted_activator_serves_a_reveal`, with a fake `Activator` the task adds
  (tokens on request, a failing `activate`). Adversarial: `activate` fails (the window asks for attention); the
  token arrives after `TOKEN_WAIT` (it is taken and dropped, never used by a later reveal).
- [ ] Write the test; `cargo test -p jetty-ui a_scripted_activator` fails to compile (no trait).
- [ ] Add the trait, the factory and the target table; convert `raise.rs`. `git grep -n -E 'Wayland|cfg\('
  crates/jetty-ui/src/app/raise.rs` shows comments only. Run the tests of both crates; record counts.
- [ ] Commit: `refactor(jetty-platform): raising a window sits behind the Activator trait` (`Refs #126`).

### Task 8: New Window's token comes from the window's activator

- **Issue:** #219 (the activation token bullet). Dropped if Task 0's owner check says today's tokens work.
- **Files:** Modify `crates/jetty-ui/src/app/windows.rs`, `crates/jetty-ui/src/app/raise.rs`.
- **Requirement:** Decision 9. With an activator, the oldest queued launch asks it for its token and takes only a
  token it asked for; without one, eframe's request is used as today. While a reveal waits for its token no launch
  asks, and the other way round; each still goes without a token after `TOKEN_WAIT`. Frames keep coming while
  either waits.
- **Interfaces:** `pub(super) enum TokenClaim { Launch, Reveal }` in `raise.rs`, held by `RaiseUi` as the one
  request in flight. Plan 17 may fold it into its merged machine.
- **Tests** (pure; `a_launch_waits_for_its_token_then_goes_without` and `second_launch_waits_for_the_first_token`
  in `windows.rs` build a `LaunchQueue`, and `RevealWait`'s tests in `raise.rs` build a reveal):
  `a_launch_and_a_reveal_never_share_a_token`: a reveal starts, a launch is queued, one token arrives.
  Adversarial: the token arrives after the reveal's wait ended (the launch takes it only if it asked after that);
  both time out; the window closes mid-wait (`pending_launches_flush_on_exit` still holds).
- [ ] Write the test; run `cargo test -p jetty-ui a_launch_and_a_reveal`; it fails (no claim).
- [ ] Implement; run `cargo test -p jetty-ui windows` and `cargo test -p jetty-ui raise`; record counts.
- [ ] Commit: `fix(jetty-ui): a new window's activation token comes from the window's activator` (`Refs #219`).

### Task 9: A client connects and checks the server in one call

- **Issue:** #186; #196 (the socket tests' two sleeps, handed over by plan 15's sleep census).
- **Files:** Modify `crates/jetty-platform/src/unix/ipc.rs`, `src/lib.rs`; `crates/jetty-ui/src/conn.rs`,
  `crates/jetty-ui/src/handoff.rs`.
- **Requirement:** `git grep -n 'peer_is_us' crates/jetty-ui/src` prints no production line. Errors map as today:
  no server is still "start one" (or `Handoff::NoServer`), another user's server is still
  `UiError::UntrustedPeer`. `connect_tray` keeps its own `peer_is_us`: it is handed a stream and cannot know who
  connected it.
- **Interfaces:** `pub fn connect_trusted_at(path: &Path) -> Result<Stream, ConnectError>`;
  `pub enum ConnectError { Unreachable(PlatformError), UntrustedPeer }`.
- **Tests:** `listen_connect_roundtrip_and_peer_is_us` (`ipc.rs`) builds a listener and a client; new
  `a_trusted_connect_reaches_our_own_listener` and `no_listener_is_unreachable` beside it. A peer of another user
  cannot be built in a test: the test's comment says so (NOT MEASURED), and the mapping stays one `match`.
  `conn.rs`'s and `handoff.rs`'s existing connection tests pass unchanged. The two socket tests that sleep 50 ms
  wait on the state the sleep stood for instead; afterwards `git grep -n 'thread::sleep' crates/jetty-platform/src`
  lists no line in the IPC module.
- [ ] Write the tests (they fail to compile), implement, convert the two sites; run `cargo test -p jetty-platform
  ipc`, `cargo test -p jetty-ui conn` and `cargo test -p jetty-ui handoff`; record counts.
- [ ] Commit: `refactor(jetty-ui): the launch handoff and the connection share one trusted connect` (`Fixes #186`).

### Task 10: No home folder is an error

- **Issue:** #295.
- **Files:** Modify `crates/jetty-platform/src/unix/paths.rs`, `src/error.rs`; `apps/client/src/main.rs`,
  `apps/server/src/main.rs`, `apps/tray/src/main.rs`.
- **Requirement:** Decision 10. `state_dir()` and `config_path()` return `Result<PathBuf, PlatformError>`;
  `PlatformError::NoHome` names the variables that would fix it (`HOME`, or `XDG_STATE_HOME` and
  `XDG_CONFIG_HOME`). An absolute XDG variable still works with no home. Each binary reports the error once, before
  any file is opened.
- **Tests:** `no_home_anywhere_gives_absolute_paths` (`paths.rs`) builds the no-home state through the pure forms;
  it becomes `no_home_anywhere_is_an_error`. Adversarial: a relative `HOME` with an empty passwd home;
  `XDG_STATE_HOME` absolute with no home (still `Ok`); only one of the two XDG variables set.
- [ ] Change the test; run `cargo test -p jetty-platform no_home_anywhere`; it fails.
- [ ] Implement; convert the call sites Task 0 listed; run the tests of the platform and the three apps.
- [ ] Commit: `fix(jetty-platform): no home folder is an error at startup, not a path under /` (`Fixes #295`).

### Task 11: The Windows check, the standards sentence and the ADR

- **Issue:** #239 (its comment). Skipped, with a ruling, if the owner refused decision 2.
- **Files:** Modify `scripts/check.sh`, `scripts/tests/check.test.sh`, `rust-toolchain.toml`,
  `docs/engineering/standards.md` (§1.1's "each behind a trait" sentence and §1.2's `platform/` line only). Create
  `docs/adr/NNNN-platform-capabilities.md` (the number is taken when the branch lands).
- **Requirement:** `cargo check --locked --target x86_64-pc-windows-gnu -p jetty-platform` passes and runs in the
  gate, with each of `jetty-core`, `jetty-protocol`, `jetty-vt`, `jetty-term` and `jetty-dbus` that passes today
  (run each; one that fails is left out and named on #21). On Windows `jetty-platform` holds `PlatformError`,
  `ActivationToken` and `launch`; nothing is stubbed. The ADR states decisions 2 and 4 and what a port must supply
  (the names `src/unix.rs` re-exports).
- **Tests:** In `check.test.sh`, `t_a_windows_build_break_fails_the_gate` (`sandbox` with `CARGO_FAILS=--target`).
  Show the real check failing once: add `use std::os::unix::fs::MetadataExt;` to `launch.rs`, run the check, see
  the error, remove the line; record that in the ledger.
- [ ] Write the script test; `bash scripts/tests/check.test.sh` fails. Add the gate line and the target; it passes.
- [ ] Fix what the Windows check still reports in `jetty-platform`. Edit the two standards lines; write the ADR.
- [ ] Commit: `build(scripts): the gate checks jetty-platform for Windows` (`Refs #239`).

### Task 12: Closing

- [ ] Rebase onto `main` first: `git config rerere.enabled` prints `false` or nothing; `git tag
  backup/platform-seam-pre-rebase`; `git rebase main`. Re-read every file both sides changed, above all
  `crates/jetty-pty/src/io.rs` (plan 15), `crates/jetty-ui/src/app/raise.rs` and the activation file (the keypad
  plan), `apps/*/src/main.rs` and `scripts/check.sh`.
- [ ] Run `scripts/check.sh`; record the counts. Then the roadmap's "Done when", recording both outputs:
  `cargo tree -p jetty-client-app -e normal | grep -c portable-pty` prints 0 (and for `jetty-tray-app`);
  `git grep -n 'fs::rename' crates` lists only `unix/replace.rs`, the quarantine in `jetty-persist/src/atomic.rs`,
  and test code (the roadmap's wording did not except tests: a ruling).
- [ ] Hand the owner the check for decision 9, to run on KWin (focus stealing prevention High) and on GNOME before
  landing: with another application's window on top, use New Window, Move Tab to New Window and a tab dragged
  outside from a Jetty window; each new window must open focused and on top. Record the result on #219, or
  NOT MEASURED.
- [ ] This branch closes #189, #225, #349, #295, #186 (and #211 if Task 0 found its last bullet here).
- [ ] File follow-ups: the `main.rs` files are not thin (#225's note, with the three line counts); a macOS
  `cargo check` line for #22; anything the ledger deferred.
- [ ] Comment on the shared issues: #239 (the `jetty-pty` half is plan 15's), #126 (bullets 2 and 3 left; bullet 4
  as Task 0 found it), #219 (plans 17 and 19), #306 (the bullets listed under Out of scope), #21 (what a Windows
  port must supply, and any crate left out of the check). Tell plan 12 that `jetty-config` now depends on
  `jetty-platform` (§1.1's caption calls it a leaf).
- [ ] Report the ledger. Do not land. After the owner lands, close each issue by hand:
  `gh issue close <n> --comment "landed in <sha>"`.
