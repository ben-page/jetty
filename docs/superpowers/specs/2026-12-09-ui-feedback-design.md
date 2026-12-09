# UI feedback round (2026-12-09): workspace names, Overview cards, tab contrast, typing in the preview, single window mode

**Status:** design, approved in conversation with the owner on 2026-12-09. **Next:** an implementation plan.

## Intent

The owner used Jetty day to day and sent a list of problems. Most of them are about workspaces being hard to see or
to move between: windows don't say which workspace they show, new workspaces get numbered names, the Overview doesn't
read as one block per workspace, double-clicking in the Overview doesn't do what it should, and typing into the
Overview's preview runs off its edge. The tabs are also too low-contrast. The owner also wants one window that
switches between workspaces and never opens a second window.

Success: each window says which workspace it shows, each workspace has a name a person can say aloud, the Overview
reads as one card per workspace, typing in a preview wraps inside it, and with single window mode on Jetty never opens
a second window.

## Goals

1. The window title shows its workspace's name (shipped in 486bca8; this round only checks it).
2. A new workspace gets a readable two-word name (adjective-noun, like `brave-otter`).
3. In the Overview's Group by Workspace view, each workspace is a card (mockup option B, picked by the owner). The repo
   is on the header's line, and the header wraps to two lines on a narrow Overview without breaking the card apart.
4. Higher-contrast tabs (mockup option B, picked by the owner).
5. Typing into the Overview's preview resizes the terminal to fit the preview, and the terminal goes back to its own
   window's size when the preview lets go.
6. The Overview's double-click and single-click behave as specified below. The owner reported they don't, so first
   reproduce what is wrong.
7. Single window mode: `[workspaces] window_mode = "single"`.

## Non-goals

- **Anything that is only a settings change.** The owner will add a settings menu soon and decides those there.
  This round leaves two such items alone:
  - picking a window's workspace (`window_mode = "switcher"` already does it);
  - the activity panel opening by itself (`[activity_panel] open_for_agents` defaults to `true`, so it opens the
    first time an agent terminal logs an entry, `crates/jetty-ui/src/activity.rs:377-389`; not a bug).
  Single window mode adds a new value to an existing setting, but its default does not change.
- Cards in the Overview's Group by Status view. Its headings are statuses, not workspaces.
- A settings screen.

## Anti-goals

- **The server must not keep a copy of the windows' terminal sizes** to restore them after a preview resize (owner's
  ruling). The window that owns a terminal decides its size and sends it again.
- **Selecting a row in the Overview must never switch the window's tab.** A single click shows the preview; only
  opening (double-click or Enter) switches. This also keeps the visible tab from being resized behind the Overview.
- No separator lines, accent bars or stripes in the new chrome (the owner's taste: fills and space, not lines).

## Constraints

- `docs/engineering/standards.md` and the ADRs bind. In particular:
  - `jetty-core` stays pure: no randomness from the OS and no clock, so a random seed is passed in;
  - the wire is append-only (ADR-0012), and every wire change follows ADR-0029, the protocol version rules from 1.0:
    append variants only, bump `PROTO_VERSION`, and gate new variants on the negotiated version;
  - the vocabulary is window, workspace, tab, terminal, session (ADR-0006).
- The v1 completion work has landed (`EndWorkspace`, version negotiation; `PROTO_VERSION` is 16, no release
  tagged yet). **This round ships before v1.0 is tagged (owner, 2026-12-09):** all its wire changes go into one bump to
  version 17. `SUPPORTED_PROTOS` stays a single version, and nothing needs a fallback for a version-16 server.
- Linux first. The window title uses egui's viewport title, which every platform has.

## Approaches

### Restoring a terminal's size after a preview resize

1. **The owning window sends its size again (picked by the owner).**
   - For a terminal in the same window, which is the common case, everything stays on the client.
   - For a terminal shown in another window, the server forwards one "released" message to that window, which then
     sends its size again.
   - The server tracks only which window holds a preview resize on which terminal.
2. **The server remembers each window's last size and puts it back when the preview lets go** (what I first
   proposed). Rejected by the owner: sizes are the owning window's business, and the window may have changed size
   meanwhile.
3. **Never resize from a preview; keep cropping** (today's behaviour). Rejected: it is the bug.
4. **For a terminal shown in another window, crop as today and resize only same-window and detached terminals.** The
   cheaper option. Not picked: previewing other windows' terminals is much of what the Overview is for.

### Single window mode

1. **A third `window_mode` value, `"single"` (picked).** The three modes are mutually exclusive, so they are one
   setting.
2. A separate `single_window = true` flag next to `window_mode`. Rejected: it allows the meaningless combination
   `window_mode = "window"` with `single_window = true`.

### Workspace names

1. **A fixed word list in `jetty-core`, with a seed passed in by the server (picked).** Core stays pure, and tests
   are deterministic.
2. A name-generator crate. Rejected: a new dependency for about 50 lines of code and two word lists.

## The design

### 1. Window title

Already shipped in 486bca8 (`crates/jetty-ui/src/window_title.rs`, ADR-0010): `<workspace name> | Jetty`, or `Jetty`
for a window with no workspace, sent only when the name changes. All that's left is to check that the title follows
renames, workspace switches and repo adoption (ADR-0028 R7). Add a test for any of those it misses.

### 2. Readable workspace names

- Replace `free_workspace_name` (`crates/jetty-core/src/lifecycle.rs:198`, today `workspace-<n>`) with
  adjective-noun names: lowercase ASCII words joined by `-`.
- The words are short, common, neutral and inoffensive, and none of them is a domain word (not `tab`, `window`,
  `terminal`, `session`).
- The name avoids every name in use. When a pick is taken, try the next one. After many failed tries, fall back to a
  numbered suffix (`brave-otter-2`), so the function always returns.
- The seed comes from the caller: the server derives it from its clock and a counter. Tests pass a fixed seed.
- Names still obey the existing name cap (the `workspace_names_never_exceed_the_cap` test).
- Repo naming is unchanged: a repo-adopted or per-repo workspace takes the repo's name, and a renamed workspace keeps
  its name (ADR-0028).
- Saved workspaces keep their names. Only new workspaces get the new style.

### 3. Overview: workspace cards (Group by Workspace)

Mockup option B, in the default Crisp dark values the owner saw (derive them from the scheme like the other
`ChromeColors`, so every scheme gets them):

- Each workspace is one rounded card: its header row and all of its rows, including worktree sub-headings and the
  scratch terminal. The card's fill is a step past the Overview panel's (`#2e2f32` on `#26272a`).
- The header is a stronger band across the card's top (`#3a3b3e`). Below it, rows sit inset on the card. The selected
  row's fill is the header band's shade. The gap between cards is about 8 px.
- **The header line:** the chevron, then the workspace name (strong), then the repo and branch in dim text, with
  where it is shown (`this window`, `window 2`, `detached`) on the right.
  - One worktree: show `repo · branch`, and drop the worktree sub-heading. Today it repeats the name: the workspace
    "jetty" lists a sub-heading "jetty", which is what the owner saw as the name listed twice.
  - A repo with the workspace's own name (a repo-adopted or per-repo workspace) is not repeated: only `· branch`
    shows. *Builder-check call, not the owner's.*
  - Several worktrees of one repo: show the repo only, and keep the worktree sub-headings.
  - Several repos: show the repos, comma-separated and elided.
  - No repo: nothing between the name and the place.
- **Narrow:** when the header line doesn't fit, it becomes two lines inside the same band. Line 1 has the chevron
  and the name. Line 2, indented, has `repo · branch · place`. The card still holds everything. The builder picks the
  width at which it wraps.
- A collapsed workspace is the header band alone, with rounded corners all round.
- Painting and hit-testing stay as they are today: one virtualised list of rows, each with its own height
  (`overview/list.rs`). A card is painted per row: rounded top on the header, rounded bottom on the last row, a plain
  fill between. It must not cost an allocation per frame.
- Folding, keyboard navigation and the context menu are unchanged. Update the Overview snapshot tests for the dropped
  single-worktree sub-heading, and add one for the two-line header.

### 4. Tab contrast

Mockup option B, in Crisp dark values (derive them from the scheme like the other chrome colours, and keep text
readable on the fills with `ensure_contrast`):

- Unselected tab: a quiet pill fill (`#2b2c2f` on the bar's `#212225`), title in near-white (`#c4c6cb`) where it is
  `dim` today.
- Hovered unselected tab: a step brighter than its rest fill.
- Selected tab: a clearly brighter pill (`#46474a`), title strong in Inter Medium as today, branch in `text`.
- The tab bar's layout, sizes and gaps are unchanged. This is a colour change only (`crates/jetty-ui/src/tabs.rs`,
  `paint_tab_face`, and `ChromeColors` in `crates/jetty-ui/src/chrome.rs`).

### 5. Typing into the preview resizes the terminal

How it works today: the preview never resizes. It shows the part of the terminal's full-size grid that fits, starting
from the left (`crates/jetty-ui/src/overview/preview.rs:4-8`). So a long input line runs off the right edge, and the
same terminal is still drawn at full size behind the Overview.

New behaviour:

- **Start.** When the preview takes the keyboard (a click into it, or the key that moves focus there), the previewing
  window sends a resize at the preview's grid size. The text then wraps inside the preview. The previewing window
  sends it again if the preview's size changes while it holds the keyboard.
- **End.** The preview lets go when:
  - the keyboard leaves the preview;
  - the selection moves to another row;
  - the Overview closes;
  - the window closes or disconnects.
- **Restore** depends on where the terminal is:
  - **In the previewing window** (behind the Overview): the window forgets the size it last sent for that terminal,
    so its normal pass (`app/view.rs`, `resizes.changed`) sends the pane's real size on the next frame. No server
    involvement.
  - **Detached:** nothing to restore. When its workspace opens, that window sends its size as it does today.
  - **In another window:** the server sends the owning window one message saying the preview let go of that terminal.
    The owning window forgets its last-sent size for it and sends its real size again.
- **What the server stores:** for each terminal, at most which window holds a preview resize on it, and no sizes.
  - Accept a resize from a window whose preview shows the terminal (today a resize needs `Reach::Workspace`,
    `crates/jetty-server/src/router/commands.rs:16-23`; typing already uses `Reach::Shown`).
  - When the holder lets go or disconnects, tell the owning window, if there is one and it is another window.
- A resize from the owning window while a preview holds the terminal: the server applies the latest resize it gets,
  whoever sent it. The owning window doesn't fight the preview, because it only sends a resize when its own pane
  changes size. The builder decides whether the owner's resize should be held back until the release instead, and
  says why.
- **Wire:** at most one appended client message (the preview's resize, or the release, if the existing `Resize` and
  `Preview` messages can't carry them) and one appended server message (the release notice to the owner). The builder
  picks the exact shapes, under ADR-0012 and ADR-0029.

### 6. Overview clicks: reproduce first, then fix

Intended behaviour (the owner's words; the code already intends it, `crates/jetty-ui/src/overview/actions.rs:160-288`
and `list.rs:597-646`):

- **Single click on a row:** select it and show its preview. It never switches a tab or raises a window.
- **Double-click on a workspace:** raise its window. If its window was closed (the workspace is detached), open it in
  a new window, or switch this window in single window mode.
- **Double-click on a terminal (tab):** switch to its tab in its window and raise that window. If its workspace isn't
  open, open the workspace in a new window (single window mode: switch this window) and switch to the tab.

The owner reports these don't happen. The plan's first task reproduces each case in a sandboxed build (the owner's
live Jetty must not be touched) for:
- a workspace and a terminal in this window;
- another open window;
- a detached workspace;
- a window with no workspace;
- a single click that switches the tab behind.

Each reproduced bug is filed as an issue before it is fixed. A case that can't be reproduced is reported as such.
Don't assume the code is right.

### 7. Single window mode

`[workspaces] window_mode = "single"`, a third value next to `window` and `switcher`. The default stays `window`. The
config docs (`docs/user/settings.md`) list the new value.

- The window has the workspace switcher, as in `switcher` mode.
- **Nothing opens a second window.** Every path that would open a window switches the current one instead:
  - New Window and New Workspace;
  - opening a detached workspace, from the Overview, the switcher or a notification;
  - Reveal of a terminal in a detached workspace;
  - Move Tab to New Window, and a tab dropped outside the window: the tab moves to a new workspace, and the window
    stays where it is;
  - `new_terminal = "window"`: treated as `tab`;
  - the server's `OpenWindow` deliveries (`router/workspaces.rs:425-455`).
- **Hidden in this mode:** New Window, Open in New Window and Move Tab to New Window, in the menus, the pane and tab
  menus, the Overview's row menus and the command palette. Where a shortcut is bound to one of them, it acts as the
  matching "switch here" action, or does nothing; the builder picks per action and lists the choices.
- **Already several windows open** (the mode was turned on live, or windows existed before): they stay open, and
  nothing closes them. New opens go to the window used most recently. The builder decides how the server knows which
  window that is, without per-frame traffic.
- **The tray:** its open actions also go to the window used most recently. When no window is open, it opens one.
- **Launching Jetty again** (`jetty` from the desktop launcher, the taskbar or a shell; `jetty --new-workspace`;
  `jetty --attach-workspace`) while a window is open: the new client process asks the server to carry out its request
  in the window used most recently, raises that window, and exits without showing a window of its own (owner,
  2026-12-09). Each request maps as follows:
  - a plain launch only raises;
  - `--new-workspace` switches that window to a new workspace;
  - `--attach-workspace` switches it to that workspace.
  With no window open, the launch opens one as today. The client reads the mode from its own config before it shows
  anything. `--overview` is unchanged: it opens the Overview window as today. The builder picks the wire shape (an
  appended attach kind or client message, under ADR-0012 and ADR-0029) and how the raise gets its activation token.
- On the wire, `WindowModeView` gains an appended `Single` variant, sent in `ClientPrefs`. Single acts as Switcher
  plus the rules above.

## Order of work

1. Reproduce the Overview click problems (§6) and file what's found.
2. The window title check (§1) and workspace names (§2).
3. Overview cards (§3) and tab contrast (§4). Show the owner a screenshot of each before calling it done.
4. Typing into the preview (§5).
5. Single window mode (§7).
6. Fix whatever §6 found. Some fixes may fall out of §5 and §7.

Each step leaves `scripts/check.sh` passing.

## Left to the builder

- The word lists and their size: enough that collisions are rare across a few dozen workspaces.
- The exact narrow-width threshold, paddings and radii, within the mockup's look.
- The exact wire shapes in §5 and §7, under ADR-0012 and ADR-0029.
- How "the window used most recently" is known (§7).
- Whether an owning window's resize is held back while a preview holds its terminal (§5).
- Which tests prove each part. Name the state each needs and the existing test that builds it.
