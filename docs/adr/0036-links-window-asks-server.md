# 0036. Links: the window asks the server; the engine keeps the folder per mark; file checks and opens run in the window's worker

- Status: Proposed
- Date: 2026-12-09
- Deciders: owner, Claude session

## Context
Terminal output is full of URLs, file paths with `:line` suffixes, and OSC 8 links that programs send. Jetty should
underline a link under a resting pointer, arm it with Ctrl, and open it on Ctrl+click: URLs in the browser, text files
in the editor at the line, media in the desktop's app, folders in the file manager. Design:
`docs/superpowers/specs/2026-12-09-links-and-previews-design.md` (§1 to §6); user guide: `docs/user/links.md`.

The forces:
- the server owns the grid, the soft-wrap flags, the OSC 8 links, the scrollback and the shell marks; the window sees
  only the rows it was sent (ADR-0001, ADR-0012);
- nothing may block the render loop, the router (ADR-0011) or a PTY read loop, and nothing may cost anything while no
  one points at text;
- a relative path means the folder that was current when its line was printed, not the folder now;
- the desktop opener (`xdg-open`) may run what it is given, and no text from output may ever be executed;
- a remote client (#137) will run windows away from the server, so the files a window checks are the window's.

## Decision
- **The window asks the server what is under the pointer.** When the pointer enters a new cell outside the current
  link, the window sends one `LinkAt` (terminal, request id, position); the server answers with exactly one `Link`
  carrying the same id: nothing, or the link's cell ranges and its target. One request is in flight per window; a
  newer one supersedes it; a stale answer is dropped. Nothing is sent while the pointer is still, off the grid, or
  dragging. The server answers from the cell's OSC 8 link first, else runs the pure detector (`jetty-core`) on at
  most 16 rows or 4 KiB of the logical line around the pointer; a detected token that runs to an end where that
  window cut the line is not a link, since its cut part could name another target. `PROTO_VERSION` is 22; the pair
  is appended.
- **OSC 8 links live in the engine's interned style.** The link is part of the pen. Interned links are collected as
  rows leave the scrollback, with no count cap and a byte ceiling on held link text; past it a new link prints
  unlinked. Wire runs group by the wire style, so links add nothing to the frame stream.
- **The engine keeps the folder per prompt mark.** Each mark stores the folder current when it was written (the
  latest OSC 7). A relative path resolves against the nearest mark at or above its line, looked for at most
  10 000 rows up and only for a plain-text path or a `file:` URL (a web URL needs no folder); if that mark stored no
  folder, or there is no mark, the server uses the terminal's current folder (OSC 7, else `/proc`). An OSC 7 over
  4096 bytes makes the folder unknown.
- **Paths from another machine are not links.** When the terminal's OSC 7 names another host, or its foreground
  program is `ssh`, `mosh`, `mosh-client` or `et`, plain-text paths and `file://` URLs with an empty or local host
  are not links; URLs still are. A `file://` URL naming another host is a link that does not open.
- **File checks and opens run on one worker thread per window.** The worker `stat`s and sniffs a file target before
  the underline shows (cached 2 s; only an existing regular file or folder is a link; a FIFO or device is never
  opened for reading), checks the file again before opening, runs `xdg-mime` with a 2 s deadline, and makes every
  spawn. The render loop only sends jobs and reads replies.
- **What opens is decided by `plan_open` in `jetty-platform`:** `[links] editor` (`auto` or a template); `auto` tries
  `$VISUAL`, `$EDITOR`, the desktop's text app when the editor table knows it, then the desktop opener. A template's
  program word is never filled from output, and the config refuses a template whose program is a placeholder or
  that is a shell running a command string (`sh -c`, `bash -lc`, …); `plan_open` plans the desktop opener for one.
- **The desktop opener is guarded in layers.** A text file goes to it only with no execute bit, no `#!` start, no
  `.desktop` name, no `[Desktop Entry]` line, and an `xdg-mime query filetype` answer whose default app
  (`xdg-mime query default`, asked afresh) is the default `text/plain` app, whatever its top type: the desktop
  would open it as text anyway. `text/html` and desktop types refuse even then. A media file goes to it only when `xdg-mime`'s type has the
  sniffed kind's top type (`image/`, `audio/`, `video/`), isn't `image/svg+xml`, and the name isn't `.desktop`. An
  unknown type or default app (no `xdg-mime`, a failure, a timeout) refuses. Only `http`, `https` and `file` links open; editors
  still open scripts, as text.
- **Ctrl+click is Jetty's only over an armed link.** Over one, neither the press nor the release reaches a program
  with mouse reporting on; elsewhere the click is reported as before. Shift wins over Ctrl.

## Alternatives considered
- **Links travel with every frame (spec Approach B).** OSC 8 ranges and soft-wrap flags go out with each row and the
  window detects plain paths itself. Lost: bytes and encode work on every frame of every terminal even when no one
  points, a second copy of the line-joining logic, and no view of scrollback the window was not sent.
- **Detection in the window from visible text only (spec Approach C).** Lost: it can't see OSC 8 targets, the
  folder per mark, or the foreground program.
- **OSC 8 links in the cell extras,** as the engine design first planned. Lost: a link covers runs of cells that share
  the pen, which the interned style already deduplicates; extras per cell would repeat the link per cell and need
  their own collection.
- **Resolving relative paths against the current folder only.** Lost: after a `cd`, every path printed earlier would
  resolve to the wrong file, silently.
- **`stat` and sniff on the server.** Lost: the router must not touch the filesystem for this, and a remote window
  must check its own machine's files.
- **A deny-list for the desktop opener** (refuse script and executable types). Lost: a file whose name gives it
  another type (a polyglot named `.jar`) passed; the allow-list fails closed. A `text/` allow-list let
  `text/x-python` and `text/tcl` through to an interpreter on some desktops, and refused TOML and JSON files the
  desktop opens as text; comparing the type's default app with the text app's does neither.
- **Setting `FORCE_HYPERLINK=1` for children.** Lost: children inherit it and write link escapes into pipes and
  files. Programs get `TERM_PROGRAM=jetty` instead (ADR-0030).

## Consequences
- Easier: quick-select hints (#65) can reuse the detector; previews (#155) reuse the worker, the file check and the
  arm state.
- Easier: a remote client (#137) gets links unchanged: the server answers positions, the window checks its own files.
- Harder: one local round trip per new cell under the pointer; the window's link state must drop a hover when its rows
  are redrawn or scrolled.
- Harder: without `xdg-mime`, media never opens from a link, and text opens only through an editor. Text files on
  FAT or NTFS mounts (every execute bit set) need an editor.
- Must do: the follow-ups filed from the plan (#253 to #261), and the upstream request for tools to recognise
  `TERM_PROGRAM=jetty`.
