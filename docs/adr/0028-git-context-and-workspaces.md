# 0028. Git context from the git CLI on a context thread; free-form workspaces placed by repo

- Status: Accepted; amended 2026-12-09: the server now follows `config.toml` live, so the Context's "reads `config.toml` once at start" no longer holds; amended 2026-12-09: a new workspace is named with a generated adjective-noun pair (`brave-otter`) in place of `workspace-N`; repo-adopted and per-repo workspaces still take the repo's name, and a renamed workspace keeps its name; amended 2026-12-10 (#370): a workspace with a repo re-adopts when its lone terminal enters another repo, so adoption is no longer once only
- Date: 2026-12-07
- Deciders: owner, Claude session

## Context
Spec §5.1 (context, workspace), §5.2 (tab tint and branch from the focused terminal), §7.1, §7.7 and §7.9; plan
`docs/superpowers/plans/2026-12-06-v1-git-context-and-workspaces.md`, issues #14 and #48. The owner approved D1 to D7
on 2026-12-07.

- **Every terminal needs its git context:** the repo (one per repo, shared by all its worktrees), the worktree, and
  the branch. Tabs show a branch label and a per-repo tint; workspaces can follow repos.
- **Repos come in odd shapes:** linked worktrees, submodules, bare repos, the inside of `.git`, detached and unborn
  `HEAD`s, reftable repos, `safe.directory` refusals, discovery ceilings. Git's plans make reftable the default for
  new repos in a future major release (from memory of git's BreakingChanges document; NOT CHECKED against its
  current text).
- **A terminal must never wait on git.** Nothing may block a PTY read loop, the router or the render loop
  (standards §1.4); context "runs off the hot path … reaches the server event loop as messages".
- **The client owns live-reloaded settings** and the server reads `config.toml` once at start (ADR-0016).

## Decision
- **Discovery through the installed `git`, the branch from a direct `HEAD` read (D1).** One call per lookup,
  `git -C <cwd> rev-parse --path-format=absolute --git-dir --git-common-dir --is-bare-repository
  --is-inside-work-tree --show-toplevel`, gives the git dir, the common dir and the worktree root. The repo id is the
  absolute common dir. The branch comes from `<git-dir>/HEAD` (`ref: refs/heads/X`, or a hex object id when
  detached). For reftable's placeholder `ref: refs/heads/.invalid`, the branch comes from
  `git rev-parse --abbrev-ref HEAD` (`HEAD` means detached; then `git rev-parse --short=7 HEAD`; exit 128 means an
  unborn branch, shown as unknown). Discovery is cached per folder (256 entries, cleared when full) and an entry is
  revalidated by reading `HEAD`, so a refresh in a known repo is one small file read and no process.
  - Evidence (git 2.56.1, 2026-12-07): 50 runs of the discovery call took 47 ms in all, about 0.94 ms each (warm
    cache, load average 1.1). In a bare repo and inside `.git`, rev-parse prints the first four lines and then exits
    128 at `--show-toplevel`, so one call covers every case. A `git init --ref-format=reftable` repo has the
    placeholder `HEAD`, and `--abbrev-ref HEAD` printed the branch on a branch, `HEAD` when detached, and exited 128
    on an unborn branch.
- **The defensive wrapper (binding; each rule has a test in `jetty-context`).** A broken or slow `git` never affects
  a terminal:
  - **Only `git rev-parse`.** Every call is `git --no-pager -c core.fsmonitor=false -c color.ui=false -C <cwd>
    rev-parse …`: nothing that runs hooks or fsmonitor, takes locks, reads the index or touches the network.
  - **No interaction, stable output.** stdin is `/dev/null`, stderr is discarded, stdout is read up to 64 KiB. The
    environment is the server's minus every `GIT_*` variable, plus `GIT_TERMINAL_PROMPT=0`, `GIT_OPTIONAL_LOCKS=0`,
    `GIT_PAGER=cat` and `LC_ALL=C`. `HOME` and `XDG_CONFIG_HOME` are kept, so the user's git config applies.
  - **Lower priority.** The context thread sets its nice value to 10 when it starts
    (`jetty_platform::lower_thread_priority`); on Linux the nice value is per thread and `git` inherits it.
  - **Hard timeout.** After 2 s the child gets `SIGKILL` and is reaped: no zombie, no thread left waiting.
  - **One child at a time.** The single context thread runs providers one after another, with no pool.
  - **Back-off.** A timeout, a death by signal, an exit code other than 0 or 128, or unparsable output suspends
    spawning for the folder's last known common dir (else the folder) for 5 s, doubling per consecutive failure up to
    300 s; a success resets it. A cached discovery is still used meanwhile. "Not a repository" (exit 128 with fewer
    than four lines) is an answer, not a failure.
  - **`git` missing.** A spawn error `NotFound` or `PermissionDenied` turns spawning off for 60 s and logs one `info`
    line per server life. There is no context and no user notice.
- **One context thread (D2).** The adapter crate `jetty-context` holds `GitProvider` and the context host: one thread,
  `jetty-context`, behind the message-shaped ports in `jetty-core` (`ContextProvider`, `ContextService`,
  `ContextSink`, `ContextSpawner`; ADR-0004). The router sends `locate`, `refresh` and `forget` over an unbounded
  channel and never waits; answers return as `RouterMsg::Context`. The host drains its queue before resolving and
  resolves each distinct folder once per drain. A provider panic is caught on the thread and the terminal gets no
  context.
- **Refresh triggers (D3).** (1) A terminal's folder changes: OSC 7, or the `/proc` observation the router already
  makes every 500 ms for terminals shown in a window. (2) Each prompt (`CommandEvent::Prompt`), coalesced to one
  resolve per terminal per second, with a trailing resolve for a request inside the second. (3) Every 2 s, while
  some terminal is in a repo, a `stat` of each distinct watched file: `<git-dir>/HEAD`, plus
  `<git-dir>/reftable/tables.list` and `<common-dir>/reftable/tables.list` when they exist. A changed mtime, or a file
  appearing or vanishing, re-resolves every terminal that watches it. A linked reftable worktree keeps its own `HEAD`
  in its git dir's reftable stack and its `HEAD` file never changes, so watching only the common dir's stack would
  miss a branch switch there.
- **A swap when switching to a workspace another window shows (D5).** In switcher mode this window shows the chosen
  workspace and the other window shows the one this window was showing. Nothing is created or closed.
- **Where a moved or newly placed terminal goes (D6).**

  | Destination | Window mode `window` | Window mode `switcher` |
  |---|---|---|
  | shown in this window | stays here | stays here |
  | shown in another window | goes there; this window shows "Moved to *name*, open in another window." | same |
  | detached or new | the server sends `OpenWindow` | auto placement and the toast's move switch this window to it; a move picked from a menu leaves it detached |

- **Auto placement waits for the repo (D7).** With auto workspace per repo on, a new tab or reopened session whose
  folder's repo is not known is created when the lookup answers, or after `PLACEMENT_WAIT` (250 ms) in the current
  workspace. A folder taken from a terminal whose context is known places at once. A fallback placement never pulls
  a window back to a workspace it has switched away from. Splits and the scratch terminal are never placed.
- **Client prefs on the wire.** The client keeps `new_terminal` and `[workspaces]` (`window_mode`, `auto_per_repo`)
  and tells the server what it needs with `ClientMsg::SetPrefs(ClientPrefs)`, sent once the handshake completes and
  again when the settings change (ADR-0016 precedent). The server applies placement, adoption, offers and D6
  delivery per window, from that window's prefs. `new_terminal` never reaches the server: the client turns New Tab
  into a new window itself.
- **Offers and adoption.** The server offers a move (`ServerMsg::RepoOffer`, shown as an 8 s toast) when a terminal's
  repo changes to a repo `R` that is not its workspace's own, and only to a client whose prefs have auto on. No offer
  for a branch change, a move between worktrees of one repo, leaving a repo, or the scratch terminal. A workspace
  *adopts* its only terminal's repo (takes it as its own, replacing any repo it had, and, unless the user renamed it,
  the repo's name, `-2`, `-3`, … when taken) when no other workspace has that repo. A terminal outside every repo
  leaves the workspace's repo as it is.
  - **Lone terminal (Ruling R7, confirmed by the owner 2026-12-07):** no offer for a terminal alone in its workspace (one tab
    holding only it; the scratch terminal does not count), because the move it offers would be refused. Adoption runs
    on a lone terminal's every repo change, not only its first context, so a window opened in `~` that `cd`s into a
    project adopts it. A lone terminal adopts or gets nothing; spec §7.7 states this exception.
- **Repo names and tints.** The repo name is the common dir's parent folder name when the common dir is `.git`, else
  the common dir's name without a `.git` suffix (`proj.git` → `proj`, a submodule's `.git/modules/sub` → `sub`). The
  client picks a tab's tint by hashing the repo id (FNV-1a 32) into 12 ANSI palette slots of the colour scheme (D4),
  so worktrees of one repo share a tint in every window and across restarts.
- **One protocol bump.** `PROTO_VERSION` 7 (6 is `CursorShape::Unset`, from the polish plan): `ClientMsg` `SetPrefs` 30, `SwitchWorkspace` 31, `RenameWorkspace` 32,
  `MoveTabToWorkspace` 33, `MoveTerminalToWorkspace` 34; `ServerMsg` `Workspaces` 11, `RepoOffer` 12;
  `WorkspaceView.terminals: Vec<TerminalView { id, context }>` and `WorkspaceView.repo`, all appended (ADR-0012).
  Git-derived names are cut to the wire caps (`jetty_core::MAX_WORKSPACE_NAME`, pinned at compile time to be at most
  `MAX_TITLE`); a repo id or worktree path over `MAX_ARG` gives no context rather than a cut path.

## Alternatives considered
- **Read `.git` files only (D1 a).** No process, microseconds, about 150 lines. It must re-implement discovery
  (`.git` files, `commondir`, bare detection, ceilings, `safe.directory`) and cannot read a branch from a reftable
  repo. Right instead if the performance wave shows git spawns mattering in profiles and reftable stays rare, or if
  git can be read without its placeholder `HEAD`.
- **`gix` (D1 b).** Correct and in-process, with no child process to time out. Its dependency tree is large (crate
  count NOT MEASURED; the lockfile has 515 packages and `gix` is not among them) and its reftable support is NOT
  CHECKED. Right instead if its reftable support is confirmed, its crates pass `cargo deny` at an acceptable build
  cost, and process spawning proves costly on Windows or macOS.
- **`git2` (D1 c).** Links C libgit2 (vendored or system) and has no reftable support. Right instead only if libgit2
  gains reftable support and a C dependency becomes acceptable.
- **Resolve on the router thread with a time budget (D2).** No thread, but each `cd` holds every client's commands for
  about 1 ms, and far longer on a slow or hung filesystem; it breaks standards §1.4. Right instead only if that rule
  changed to allow bounded I/O on the router.
- **inotify watches through `notify` (D3).** Instant, no polling, already a dependency. Each git dir must be watched as
  a directory (git replaces `HEAD` by rename), every `index.lock` churn wakes the thread and must be filtered, and
  watch limits apply. Right instead if the 2 s lag after an external branch switch annoys users, or the poll shows in
  the idle-CPU gate.
- **Close the other window, or refuse with a notice (D5).** Right instead if users find their other window changing
  under them more confusing than losing it, or than a refusal.
- **Never follow a moved terminal (D6).** A detached destination stays detached, with a notice. Cheaper, but in window
  mode a workspace is reachable only through a window, so the moved tab vanishes from view. Right instead if users
  find windows opening on a move intrusive.
- **Create the tab at once and move it when its context arrives (D7).** Simpler, but the tab flickers in one workspace
  and then jumps. Right instead if the wait is noticed, for example with a slow `git` making new tabs take 250 ms.
- **The server reads the workspace settings from `config.toml`.** It costs a second watcher and lets the two sides
  disagree mid-reload. Right instead if a server-side behaviour needs the prefs with no client attached, such as
  placement during a restore with no window open.
- **The server assigns tints, lowest free slot per live repo (D4).** No collision up to 12 repos, but colours change
  after a restart. Right instead if users find two repos sharing a colour (1 in 12) confusing.

## Consequences
- **Context needs `git` on the server's `PATH`.** Without it there is no context, no repo placement and no notice
  (documented in `docs/user/workspaces.md`). The cost is about 1 ms of the context thread per folder change, about
  30–60 ms at a start or restore with 30 terminals, deduplicated by folder (estimated, NOT MEASURED; a performance-wave
  issue).
- **No new crate dependency;** `cargo deny` is unaffected by this change.
- **A folder that is not a repo spawns `git` on every lookup.** A negative-result cache waits for profiles to show the
  need.
- **Terminals of detached workspaces without OSC 7 keep a stale context** until shown: the `/proc` observation runs
  only for shown terminals.
- **New context sources are `ContextProvider` impls** registered at the composition root (`apps/server`); the router
  and UI read only `TerminalContext` and `ContextView`.
- **The UI never touches git or the filesystem;** it reads context only from `WorkspaceView.terminals` and computes tab
  decorations when a view or the colour scheme arrives, never per frame.
- **The router locates a terminal after its `SpawnTerminal` effect succeeds and forgets it on `KillTerminal` and
  `TermExited`.** A new path that starts or ends a terminal outside those effects must do the same, or its context
  stays empty or its host entry leaks.
