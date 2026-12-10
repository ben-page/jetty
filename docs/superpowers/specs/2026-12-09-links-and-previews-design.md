# Links and previews (v2): OSC 8 hyperlinks, Ctrl+click paths and URLs, media previews

**Status:** design, approved by the owner on 2026-12-09. **Next:** the links plan
(`docs/superpowers/plans/2026-12-09-links.md`), then a previews plan. **Issues:** #61 (OSC 8), #155 (media
previews); spec §8 "Ctrl/Cmd+click file paths … URLs are clickable too".

**As of 2026-12-09 the links plan changed this design in these places** (reasons in
[ADR-0036](../../adr/0036-links-window-asks-server.md)):

- §1: the link lives in the cell's interned style, not the extras; the link table is collected and capped in bytes.
- §4: a `file://` URL with an empty or `localhost` host is not a link when the terminal is remote (there the empty
  host means the other machine).
- §4: an OSC 7 over 4096 bytes makes the folder unknown. A relative path uses the nearest prompt mark at or above its
  line; if that mark stored no folder, the terminal's current folder is used, never an older mark's folder.
- §5: a template whose first word holds a placeholder, or that is a shell running a command string (`sh -c`), is
  refused when the config loads and never runs the file.
- §5 and §6: when the desktop opener opens a text file, the pill reads "Open · {path}" with no line.
- §5: the desktop opener gets a text file only with no execute bit, no `#!`, no `.desktop` name or `[Desktop Entry]`
  line, and an `xdg-mime` type whose default app is the default `text/plain` app (not `text/html` or a desktop
  type; R38); a media file only when `xdg-mime`'s type matches its sniffed kind and isn't `image/svg+xml`; an
  unknown type or default app refuses.
- §4: a detected token that runs to an end where the 16-row / 4 KiB window cut the line is not a link.
- §2: `TERM_PROGRAM` is `jetty`, lowercase, and comes with `TERM_PROGRAM_VERSION` from the terminal child
  environment ([ADR-0030](../../adr/0030-terminal-child-environment.md)), not from this plan.
- Constraints: `PROTO_VERSION` is 22.

## Intent

The owner uses Jetty daily and wants links in terminal output to be clickable, and media files to preview. Most of
the output they read comes from coding agents (Claude Code) and developer tools (compilers, `ls`, `grep`, `delta`),
which print file paths, `path:line` locations and URLs. Today Jetty draws all of it as plain text:

- the VT engine ignores OSC 8, so links a program sends are dropped (`crates/jetty-vt/src/dispatch/osc.rs:14-25`
  has no arm for 8), and the wire row format has no place for them (`crates/jetty-protocol/src/row.rs`);
- the only opener is `jetty_platform::open_url`, which accepts `https://` only and is used for the Help menu
  (`crates/jetty-platform/src/open.rs`, `crates/jetty-ui/src/app/help.rs:30`);
- Claude Code underlines paths, but in Jetty that underline is only styling. Claude Code 2.1.341 reads
  `FORCE_HYPERLINK` and recognises terminals by environment variables; Jetty sets only `TERM` and `COLORTERM`
  (`crates/jetty-pty/src/io.rs:119-120`). Whether Claude Code then sends OSC 8: NOT MEASURED (Task 0).
- The owner reports that Shift+click on a link in Claude Code opens it today. Jetty does not open it: Shift turns off
  mouse reporting and starts a selection (`crates/jetty-ui/src/app/pointer.rs:150`), and no Jetty code opens links
  from output (`grep -rn open_url crates/jetty-ui/src apps/client/src`). How Claude Code gets that click: NOT
  MEASURED (Task 0). Whatever it is must keep working.

Success: Ctrl+click on `src/pty.rs:42` in any program's output opens the file in the owner's editor at line 42;
Ctrl+click on a URL opens the browser; holding Ctrl over a screenshot's path shows a card with its thumbnail; and
leaving the mouse over output while reading changes nothing but a quiet underline.

## Goals

1. **OSC 8 hyperlinks** are stored by the engine, survive scrollback, reflow and DECSC/DECRC as the inventory
   requires (`docs/superpowers/specs/2026-12-07-vt-engine-inventory.md` rows "OSC 8", "Hyperlink storage",
   "DECSC contents"), and are clickable.
2. **Jetty advertises hyperlink support** to programs it starts, so tools that check send OSC 8.
3. **Plain-text URLs and file paths** in output are links too: `https://…`, `http://…`, and paths with an optional
   `:line`, `:line:col`, `(line)` or `(line,col)` suffix.
4. **Ctrl+click opens** a link: URLs in the browser, text files in the editor at the line, image/audio/video files
   in the desktop's default app, folders in the file manager.
5. **A configurable editor** with an automatic default (below).
6. **Hover and arm visuals** as the owner picked in the mockups.
7. **Media preview card** for image, audio and video files, as the owner picked in the mockups.

## Non-goals

- Quick-select hints (#65). The detector is built so #65 can reuse it, but no keyboard picking now.
- Playing audio or video, or decoding video frames (MPL-2.0 decoders or GStreamer would be needed).
- Details for MKV and WebM (any-file row only until a container parser is added; #155).
- Fetching remote `http(s)://` media on hover (it would tell a server when you looked).
- Openers for Windows and macOS. The opener and editor lookup sit behind a `jetty-platform` trait with a Linux
  implementation only.
- Scanning the whole screen for links. Jetty looks only under the pointer.
- A settings screen. The settings catalogue has landed (58b1401) but has no free-text kind
  (`crates/jetty-config/src/catalogue.rs:86-121`); the builder either adds a text kind and a Links category or lists
  `links.editor` as an exclusion, so `every_documented_key_has_an_entry`
  (`crates/jetty-config/src/catalogue/tests.rs:338`) passes. The settings dialog work (another branch) is checked first.

## Anti-goals

- **Nothing from output is ever executed.** Text from output is never put into a shell command line. (The terminal
  editor tab goes through the existing launch path, which wraps argv in the login shell as positional parameters,
  `exec "$@"`, never interpolated, `crates/jetty-pty/src/integration.rs:246-258`; that is allowed, and it gives the
  editor the user's `PATH`.) Scripts, executables and `.desktop` files are never handed to the desktop opener; only
  `http`, `https` and `file` links open.
- **No wrong file opens silently.** Where Jetty cannot know which machine or folder a path belongs to, the path is not
  a link (§4); the pill always shows the full resolved path.
- **No cost when nobody points at text.** Nothing is added to the frame stream; no request is sent while the pointer
  is still or off the terminal.
- **Nothing blocks** the render loop, the router (ADR-0011) or a PTY read loop. File reads, `stat`, sniffing,
  decoding and `xdg-mime` run on worker threads.
- **No pop-ups on plain hover.** Plain hover only underlines.
- **No link text may disguise its target.** What opens is always shown first, in the pill.

## Constraints

- `docs/engineering/standards.md` and the ADRs bind. `jetty-core` stays pure: the detector takes text and returns
  matches, no filesystem. Libraries use `thiserror`. The vocabulary is ADR-0006's.
- Wire changes are appended variants only, in one `PROTO_VERSION` bump, gated on the negotiated version (ADR-0012,
  ADR-0029). `PROTO_VERSION` is 16 on `main`; the UI feedback round takes 17; this work takes the next number free when
  its plan lands. **No v1.0 has been tagged or released** (the owner treats today's build as a private release
  candidate, 2026-12-09), so, as in the UI feedback round, `SUPPORTED_PROTOS` stays a single version and nothing needs
  ADR-0029's two-version client or a fallback for an older server. If a v1.0 tag lands first, the plan adds that
  machinery.
- One client process per window (ADR-0014): a file that crashes a decoder may take down one window, never the server.
  The server never reads or decodes files for previews.
- Hyperlink storage has no 16-bit cap on the number of distinct links (inventory constraint).
- Linux first.

## Approaches

Where link detection happens was the one structural fork.

- **A. The window asks the server what is under the pointer (picked by the owner).** When the pointer enters a new
  cell, the client sends one request; the server answers with the link's cells and target. The server already holds
  everything the answer needs: the grid with soft-wrap flags, OSC 8 links on the cells, the terminal's working
  directory, and the scrollback. Double-click word selection already works this way (`ClientMsg::Span` and
  `ServerMsg::Span`, `crates/jetty-protocol/src/messages.rs:1194` and `:1379`). Cost: one local round trip per new
  cell under the pointer; nothing otherwise.
- **B. Links travel with every frame.** OSC 8 ranges and soft-wrap flags go out with each row; the client detects
  plain paths itself. No round trip, but bytes and encode work on every frame of every terminal even when nobody
  hovers (the hot path the performance wave measures), a second copy of the line-joining logic in the client, and no
  view of scrollback the client was not sent. Rejected.
- **C. Client-only detection from visible text.** Cannot see OSC 8 targets at all. Rejected.

## Decided by the owner

- **Editor resolution, `[links] editor = "auto"`** (default) or a command template such as `"nvim +{line} {file}"`
  or `"code -g {file}:{line}:{col}"`. `auto` tries, in order:
  1. `$VISUAL`, then `$EDITOR`;
  2. the desktop's default text app (`xdg-mime query default text/plain`; on the owner's machine
     `org.kde.kate.desktop`), mapped through a table of known editors and their open-at-line syntax;
  3. the OS opener with the file only (the line is lost).
  No fallback to vim: an unset editor never drops someone into vi.
- **A terminal editor opens in a new tab** in the same workspace, starting in the clicked terminal's working
  directory. A GUI editor starts detached.
- **Hover:** a resting pointer draws a quiet underline under the link and nothing else (mockup "A").
- **Arm:** with Ctrl held over a link, it turns the chrome's accent colour, the pointer becomes a hand, and a quiet
  pill just under the link says what will open: "Open in **Kate** · ~/Solutions/jetty/src/pty.rs, line 42", or
  "Open **https://docs.rs/portable-pty/latest/**" (mockup "1"). Ctrl+click opens it.
- **Media card:** for an image, audio or video file, the armed pill grows into a card (trigger "A"). The card stays up
  while the pointer is on the link or the card, even after Ctrl is released, so its button can be clicked. Layout:
  **large** (thumbnail on top, then name and details, then an "Open in <App>" button; mockup layout "2").
- **Detection approach A** (above).
- **Ordering:** links first, then previews; both before the rest of the v2 list.

The mockups are in `.superpowers/brainstorm/549095-1796851380/content/` (`link-hover.html`, `media-preview.html`;
gitignored, local to the owner's machine).

## Design

### 1. The engine stores OSC 8 links (`jetty-vt`)

- Parse `OSC 8 ; params ; URI ST`. An empty URI ends the link. The `id=` parameter is kept; other parameters are
  ignored.
- The current link is part of the pen: written cells carry it, `SGR 0` does not end it, DECSC/DECRC save and restore
  it, RIS clears it.
- Storage goes through the cell's extras (`Cell::has_extras`, `crates/jetty-vt/src/grid/cell.rs`), as the engine
  design planned ("Zero-width characters and (v2) hyperlinks come through the cell's extras",
  `docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md` §5.4). Links are interned (same id and URI share one
  entry) and released when no cell refers to them, with no 16-bit cap.
- *My call:* a URI longer than 4096 bytes is dropped (the text prints, unlinked). OSC 8's own guidance is that
  terminals accept at least 2083 bytes; rio-vt drops above 2047.
- vt-diff cases come from the inventory rows; conformance tests in `crates/jetty-vt/tests/sequences/osc.rs`.

### 2. Jetty advertises hyperlinks (`jetty-pty`)

- Every program Jetty starts gets `TERM_PROGRAM=jetty` and `TERM_PROGRAM_VERSION=<version>`, beside `TERM` and
  `COLORTERM` (`crates/jetty-pty/src/io.rs:119-120`), set where those are so a profile cannot override them
  (`crates/jetty-server/src/router/launch.rs:203`).
- *My call:* **not** `FORCE_HYPERLINK=1`. Every child would inherit it, and libraries such as `supports-hyperlinks`
  test it before checking for a TTY, so tools would write OSC 8 escapes into pipes and files (`tool > out.txt`,
  including the commands an agent runs and reads back). Claude Code's paths still become links through the
  plain-text detector (§3). Asking Claude Code and `supports-hyperlinks` to recognise `TERM_PROGRAM=jetty` is an
  upstream issue, previewed with the owner before posting.
- Task 0 measures what Claude Code sends in Jetty with and without these variables.

### 3. The detector (`jetty-core`, pure)

- Input: one logical line (the rows joined across soft wraps) and a column in it. Output: the link covering that
  column, if any, as a column range plus a target: a URL, or a path with optional line and column.
- Recognises:
  - `http://` and `https://` URLs;
  - `file://` URLs in plain text;
  - paths: absolute, `~/…`, `./…`, `../…`, relative with a `/`, and bare file names with an extension
    (`README.md`), since Claude Code prints those;
  - suffixes `:line`, `:line:col`, `:line:col:`, `(line)`, `(line,col)`.
- Strips enclosing quotes, backticks and brackets, and trailing `.,;:!?)'"`.
- Bounded: *my call*, a logical line longer than 16 rows or 4 KiB is looked at only within those bounds around the
  pointer.
- Built so #65 can later ask for every match in a line.
- Adversarial tests the plan must include: a URL wrapped across two rows; a path followed by `:` at sentence end;
  `foo.rs:12:5:` from rustc; `and/or` (detected, then rejected by the existence check); a URL inside parentheses with
  its own parentheses (`https://en.wikipedia.org/wiki/Rust_(programming_language)`); wide characters before the
  match (column mapping); a line of 10 000 characters.

### 4. The link query (wire, server)

- One appended request/answer pair, shaped like `Span`: the client sends the terminal, a request id and a `Pos`
  (`crates/jetty-protocol/src/positions.rs`); the server answers with exactly one reply carrying the same id and
  either nothing or a link: its cell ranges and its target.
- The server answers from the cell's OSC 8 link first; otherwise it runs the detector on the logical line.
- The target names what kind it is: a URL, a local file (absolute path, optional line and column), or a link Jetty
  will not open (another scheme, or a `file://` URL naming another host: accepted hosts are empty, `localhost` and
  this machine's hostname).
- **Relative paths resolve against the folder that was current when the line was printed** (owner, 2026-12-09).
  The server records the working directory in effect at each prompt mark (shell integration's OSC 133/633 marks,
  which the engine already keeps per row, `crates/jetty-vt/src/grid/row.rs:89`), keyed by the mark's stable line, and
  drops records as their lines leave the scrollback. A path resolves against the record of the nearest prompt mark at
  or above its line. With no mark above it (shell integration off, or the line predates the first prompt), it uses
  the terminal's current working directory as the server knows it (OSC 7, else the source context already uses);
  with none, a relative path is not a link. Tests: `cd` between two prompts, then a path printed under each resolves
  to its own folder; a record is dropped when its line scrolls out of the scrollback.
- *My call:* the ranges cover every cell of the link on the visible screen that shares its OSC 8 `id` and URI, so a
  link split by an editor's redraw lights up whole; for plain-text matches, the one match.
- **Paths from another machine are not links** (*my call*). OSC 7's host is kept (today `cwd()` drops it,
  `crates/jetty-term/src/events.rs:80-82`). When the terminal's OSC 7 names a host other than this machine, or its
  foreground program is `ssh`, `mosh` or `et`, plain-text file paths are not links; URLs still are.
- The router does no new filesystem work: resolving a path is string work on the stored directory. Where the stored
  directory is missing, it may use the existing `known_cwd` fallback (a `/proc/<pid>/cwd` read,
  `crates/jetty-server/src/router.rs:840-848`), as it already does today.
- **Client side:** one request in flight per window; a new cell under the pointer supersedes it; a reply is dropped
  when its id is stale or the pointer has left its range. No request while a selection is being dragged, while the
  pointer is off the terminal, or while it is still.

### 5. Checking files and opening (`jetty-ui`, `jetty-platform`)

- For a file target, a client worker thread `stat`s it before the underline shows (cached by path; *my call:* entries
  expire after 2 s so a newly written file becomes a link). Only an existing regular file or folder is a link. The
  worker sniffs the type from the first bytes (text, image, audio, video, other).
- What Ctrl+click does:

  | Target | Opens with |
  |---|---|
  | `http`/`https` URL | the browser, through the desktop opener (`open_url` grows to accept `http://` for clicked links) |
  | text file | the editor, by the resolution order above |
  | image, audio, video file | the desktop's default app for that type |
  | folder | the file manager, through the desktop opener |
  | other file type | nothing; the pill says Jetty opens text and media files only (*my call*) |
  | another scheme, or a remote `file://` host | nothing; the pill names what it is |

- **Ctrl+click is Jetty's only over an armed link.** Over anything else a Ctrl+click goes to the program as today
  when it has mouse reporting on. Shift+click is unchanged.
- **The editor table** (in `jetty-platform`) maps both command names and desktop ids to an open-at-line form and to
  "runs in a terminal" or "GUI": at least vi/vim/nvim (`+{line} {file}`), helix/hx (`{file}:{line}:{col}`), nano
  (`+{line} {file}`), micro (`{file} +{line}:{col}`), emacs (`+{line}:{col} {file}`), kak (`+{line} {file}`), kate
  (`--line {line} --column {col} {file}`), code/codium (`-g {file}:{line}:{col}`), zed and subl (`{file}:{line}`),
  gedit and gnome-text-editor (`+{line} {file}`). The plan verifies each form against the editor's documentation.
- `$VISUAL`/`$EDITOR` may carry arguments (`code --wait`): split shell-style without invoking a shell; the table
  keys on the program's file name. An editor not in the table opens with the file only. *My call:* an unknown
  `$VISUAL`/`$EDITOR` runs **in a tab**, since by convention those name terminal editors and one started detached
  would have no terminal.
- A template in `[links] editor` replaces `{file}`, `{line}` and `{col}`; with no line, `{line}` is 1 and `{col}` is 1.
  *My call:* a template whose program is not in the table runs detached as a GUI editor (an issue covers forcing
  "in a tab").
- The terminal editor tab goes through the existing launch path (`LaunchSpec` with `command` and
  `LaunchCwd::FromTerminal`, `crates/jetty-protocol/src/messages.rs:795-825`), so no new message is needed for it.
- The pill names the app: the editor's name, or for media the desktop file's `Name` for that MIME type's default
  (`xdg-mime query default <type>`), looked up on the worker and cached; "Open" when unknown.
- The pill escapes control characters and bidirectional overrides in what it shows.
- Environment: `$VISUAL`/`$EDITOR` are read from the client's environment. On the owner's machine neither is set
  (desktop sessions often lack shell variables), which is why the setting and the desktop default matter.

### 6. Hover and arm visuals (`jetty-ui`)

- Hover: a 1 px underline in a quiet chrome colour across the link's ranges.
- Armed (Ctrl held, link under the pointer): text and underline in the chrome accent, `CursorIcon::PointingHand`,
  and the pill as a non-interactive `egui::Area` anchored just under the link's first cell, flipped above when there
  is no room below. Pill style matches the existing quiet pills (toast, notices). Pressing or releasing Ctrl while
  the pointer is still updates the state without a new request.
- Works over scrollback and in select mode's view; not while a selection drag is active.

### 7. Media preview card (`jetty-ui` plus a new reading crate)

- Shown in place of the pill when the armed link is a regular file sniffed as image, audio or video. Large layout:
  thumbnail on top (*my call:* at most 240 px wide and 180 px tall, aspect kept), name, details, then an
  "Open in <App>" button. The card is interactive and stays while the pointer is on the link or the card; Esc or
  leaving both closes it.
- Details:
  - any file: name, size, modified time, sniffed type;
  - image: format and pixel size from the header, downscaled thumbnail;
  - audio: duration, codec, sample rate, bitrate, title and artist; embedded cover art as the thumbnail;
  - video: duration, resolution, codec (MP4/MOV), on a plain tile with ▶ (no frame).
- **Reading and decoding live in a new library crate, `jetty-preview`** (*my call, for the owner's approval*: it
  keeps the decoder dependencies out of `jetty-ui`'s compile and makes the reader swappable behind a trait for a
  remote client, #137; `jetty-platform` is OS integration and should not carry image and audio decoders). It exposes
  a `FileFacts`-style trait (stat, sniff, metadata, thumbnail) and a local implementation. **The links plan creates
  the crate** with stat and sniff, which it needs to choose between the editor and the default app; the previews plan
  adds metadata and thumbnails. Candidate crates from #155, all permissive: `image`, `lofty`, `mp4`, `infer`; the plan checks
  versions, APIs and `cargo deny`.
- Guards: regular files only (a FIFO or `/dev` path never blocks a read); header-only reads for metadata; *my call:*
  no thumbnail for files over 64 MiB or images over 50 megapixels (the card shows details only); a cache keyed by
  path, modified time and size, bounded in entries and bytes; one decode at a time per window; a decode slower than
  2 s shows the card without a thumbnail.

### 8. Settings and docs

- `[links] editor = "auto"` in `jetty-config`, read live like every other setting, documented in
  `docs/user/settings.md`. A short user guide section on links goes in `docs/user/`.

## Task 0 (facts to check before building)

1. Capture Claude Code's raw output in a sandboxed Jetty with and without `TERM_PROGRAM=jetty` (and, for the
   record only, `FORCE_HYPERLINK=1`): does it send OSC 8 for paths, and with what URI form (`file://host/path`? line
   numbers?). Confirm the plain-text detector catches the forms it prints.
2. Find how Claude Code's Shift+click opens links in Jetty today, and confirm the design leaves it working.
3. Check `xdg-mime` availability and the desktop-file `Name` lookup on KDE and GNOME.
4. Check the candidate crates' current versions, licences and APIs.

## Left to the builder

- Exact message, type and field names; the `Pos`-to-logical-line mapping; how extras store the link id.
- The table's data layout, and the shell-style splitter (an existing crate or a small parser).
- Thumbnail scaling filter, cache sizes, worker structure.
- Whether links and previews are one plan or two (recommended: two, links first).
- A new ADR at landing if the reading crate or the query pattern warrants one (numbered at merge time).
