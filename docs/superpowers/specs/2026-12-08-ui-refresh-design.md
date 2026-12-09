# UI refresh: a modern, simple chrome, the Overview as a panel, and small fixes

Status: draft for the owner's review (2026-12-08).

## Why

The owner's feedback after using Jetty day to day: the tabs are squished and busy, with an accent line on the bottom,
a stripe on the left and panel lines between bars. The `+` and `▾` buttons are confusing. The Overview covers only the
pane area while the tab bar stays live above it, so it reads as one tab's content. A few basics are also missing: the
activity panel can't be resized, terminals have no scrollbar, and windows open small. The goal is **a modern, simple
UI**. Where Jetty has a choice to make, it should look calm and roomy and not get in the way.

## Goals

1. **Chrome:** Inter at about 10 pt in all of Jetty's own UI, more padding, quiet pill tabs with no lines, a split
   `[+ New | ▾]` button, an Overview button at the right of the menu bar, and `crisp-dark` as the default colour scheme.
2. **Overview:** a centred panel over a dimmed window. **Group by: Status | Workspace**: Status is one list across every
   workspace under status headings, and Workspace is today's arrangement in tab order with a status word on every row
   and a status filter. Plus a search box, and Clear all in a footer.
3. **Small pieces:** a resizable activity panel, a scrollbar on terminals, and a larger default window size.

## Non-goals

- **Remembering window size or position.** Owner's decision: Jetty opens at a larger default size and waits for winit
  to support `xdg-session-management-v1` (see Approaches). There is no Jetty-side size or position memory on any
  platform.
- **A preferences UI.** The font, size and theme stay in the config file until a preferences window exists (a
  follow-up issue).
- **The popular themes.** Only Crisp is added now. The rest come with preferences (a follow-up issue).
- **How long a row has been in its status.** The protocol carries no status-since time (`OverviewTerminal`), so it is
  a follow-up issue, not part of this work.
- **Changing what the statuses mean or when they clear.** `jetty-core/src/status.rs` is untouched.
- **Renaming the Overview to "Inbox".** Owner: it is not an inbox; it stays the Overview.

## Anti-goals

- Any line in the chrome drawn just to separate things: accent bars, stripes, panel separators or borders between the
  menu bar, tab bar and panes. Space and fill separate things there. The tab-drag outline stays, because it shows
  where the tab will drop. The lines inside the pane area are out of scope and unchanged (my call): the split-pane
  separators (also the drag handles), the focused-pane border and the activity panel's edge.
- Anything that changes a tab's width when its state changes (hover, status, close button). A width change reflows
  wrapped rows and resizes every terminal (R25).
- Rows in the Overview jumping around while their status stays the same.

## Constraints

- **Code:** standards, TDD and `scripts/check.sh` as usual. `jetty-core` stays pure. All of this is in `jetty-ui`,
  `jetty-config` and `assets/`, except the Overview badge's message (piece 1), and the #128 fix and Clear all's message (piece 2).
- **egui 0.38:** its sizes are logical points, so 10 pt at 96 dpi is about 13.3 egui points. The default chrome today
  is Ubuntu-Light at 13 points (`TextStyle::Button` and `Body`), with button padding 8×2.
- **Public repo:** Inter is under the SIL OFL 1.1, and Crisp (`github.com/ben-page/zellij-theme-crisp`, the owner's
  own) is CC0. Both can be shipped.
- **Wayland:** a client can neither read nor set its own window position; winit reports (0, 0).

## Approaches (decided in the brainstorm)

| Question | Options considered | Decision |
|---|---|---|
| Tab style | A: quiet pills (only the active tab has a fill). B: a connected tab joining the terminal, Chrome-style. C: text only, the active tab brighter. | **A**, owner. |
| New tab buttons | Split `[+ New \| ▾]`. Keep `+` and `▾`. Only `+`, with the profiles moved into a menu. | **Split button**, owner's proposal. |
| Where the Overview shows | Over the pane area, as today. As a tab of its own. A centred panel over a dimmed window. | **Centred panel**, owner's proposal. |
| Overview list controls | Status filter chips, as today. Sort by Status / Name. Group by Status / Workspace (tab order, never name order), a filter in the workspace view, and search. | **Group by, filter in the workspace view, search**, owner (the owner moved from sorting to grouping during the brainstorm). |
| The status view's arrangement | Sort by status inside each workspace, keeping worktree sub-groups. Sort inside each workspace with sub-groups flattened. One list across workspaces under status headings. | **One list under status headings**, owner. |
| How a status-view row names its place | A: two-line rows (title, then workspace and branch). B: a workspace tag on the right. C: a `workspace ›` prefix. | **C with folder and branch columns when the list is wide, A when narrow**, owner. The user can force either; automatic is the default. |
| Clear all | Leave it out (each row's Clear and looking at a terminal already clear). A button in the toolbar. A button in the footer. | **Footer**, owner. |
| Inter | Bundle it in the binary. Load it from the system (Linux only, when installed). | **Bundle**, owner. |
| Window size and position | Jetty remembers the last size. Per workspace through the server. Run under XWayland to get X11 positioning. `xdg-session-management-v1`, where the compositor restores each named window. | **A larger default only, and wait for winit**, owner. The protocol is the right end state. KWin 6.8.4 implements it, and `wayland-protocols` 0.32.13 (already in `Cargo.lock`) has it under `staging`. But its `restore_toplevel` must come before the toplevel's first commit, and winit makes that commit itself, so Jetty can't add it from outside as it does `xdg_activation_v1`. XWayland was rejected because it would break Wayland activation (raising windows from notifications, the tray and the Overview), and fractional scaling would depend on a KWin setting. |

## Design

### Piece 1: the chrome

**Font.**
- Bundle Inter (Regular, plus Medium for the active tab and headings) under `assets/fonts/` with its `OFL.txt`, and
  load it with `include_bytes!` into egui's `FontDefinitions` as the first proportional family.
- Keep egui's bundled fonts behind it as fallbacks for the glyphs Inter lacks.
- Set `Body` and `Button` to about 13.5 points (10 pt), and scale `Small` and `Heading` by the same ratio.
- This covers all of Jetty's own UI: menus, tabs, Overview, dialogs, palette and activity panel. The terminal grid's
  font is untouched (`jetty-render`).

**Spacing.**
- Menu bar: button padding about 10×5, and an inner margin of about 6 vertical and 10 horizontal. Drop-down entries
  get matching vertical padding.
- Tabs: `TAB_H` goes from 24 to about 32, `PAD` from 10 to 14 and `GAP` from 2 to 4.
- Turn off the separator lines on the menu bar and tab bar panels.

**Chrome colours (my call).**
- The chrome takes its colours from the colour scheme:
  - Chrome background: the scheme background moved about 3% toward its foreground. For crisp-dark that is about
    `#202125` beside the terminal's `#1b1c1f`.
  - The active tab and hover fills sit further along the same line.
  - Strong text uses the scheme foreground, and dim text the scheme's bright black.
- A light scheme then gets a light chrome without separate theme work (#68, following the system theme, stays open).

**Tabs, style A.**
- Inactive tab: no fill, dim text. Hovered: a faint fill. Active: one rounded fill (corner radius about 7) and strong
  text.
- No bottom accent bar and no left stripe.
- **Repo tint:** a small dot (about 6 pt) before the title in the tint colour. This replaces the 12% fill blend and
  the stripe.
- **Branch:** dim text after the title, as today.
- **Status marker:** unchanged, in the slot every tab keeps free on the right.
- **Close (my call):** a `×` appears in the marker slot while the tab is hovered, and the marker is hidden meanwhile,
  so the width never changes. Middle-click still closes.
- **Titles:** cut at 32 characters with the tooltip as today. Widths still fit the title.

**New button.**
- Placement: `[+ New | ▾]` right after the last tab, where `+` and `▾` are today.
- Look: no frame until hovered. On hover both halves share one rounded fill with a faint divider between them.
- `+ New` gives `Command::NewTab` (the default profile).
- `▾` opens a list: the profiles (icon, name, shortcut, as today), a separator, then New Window (`Command::NewWindow`),
  Split Right and Split Down (`Command::Split` on the focused terminal).

**Overview button.**
- Placement: right-aligned in the menu bar. It toggles the Overview, like Ctrl+Shift+O.
- **Badge (my call):** an orange count of terminals in Needs you across every workspace, hidden at zero.
- A window today receives statuses only for its own workspace, so the count needs one small server message appended
  to the protocol: the count, sent on change, the same count the tray shows.
- **In scope (owner).** The server computes the count, the way the tray does today (`jetty-tray/src/menu.rs::needs_you_count`,
  with muted terminals left out), and pushes it to every window when it changes: a new `ServerMsg`, a `PROTO_VERSION`
  bump, golden bytes and server tests.

**Crisp.**
- Add `crisp-dark` and `crisp-light` to `jetty-config/src/schemes.rs` (`SCHEME_NAMES`, `scheme`). The values come
  from the theme files' `terminal_colors` and `text_unselected` / `text_selected` blocks.
  - crisp-dark: foreground `#dadada`, background `#1b1c1f`, selection `#213546`.
  - crisp-light: foreground `#1c1e22`, background `#eeeeeb`.
- Make `crisp-dark` the default (`ColorScheme::default` and the `[colors]` doc). `jetty-dark` stays selectable.
- Credit the source in the module doc, as for Solarized and gruvbox.

### Piece 2: the Overview

**Panel.**
- In a window with a workspace, the Overview is an `egui::Area` over the **whole window**, menu and tab bar included.
- A black scrim at about 50% covers everything. The panel sits centred at about 80% of the window's width and height,
  with corner radius about 12 and a soft shadow.
- A small window (my call: under about 640×420) gets a panel that fills the window minus a 12 pt margin.
- **Closing:** clicking the scrim or pressing Esc closes it. The shortcut, the Window menu entry and the Overview
  button toggle it.
- **A window with no workspace** (`jetty --overview`, or the tray with no window) keeps today's full-window Overview
  with no scrim, since there is nothing behind it.
- **#128 (my call, fixed here):** the panes behind the scrim no longer count as looked at while the panel is open. The
  scrim makes that bug visible.

**Toolbar** (replaces the chips): `[ ⌕ Search sessions ] Group by [Status | Workspace] [Show: All ▾]`. Show
appears only in the workspace view.

**List width.** The list takes 50% of the panel, from 280 to 640 pt (today 40%, 200 to 420), and the preview takes the
rest. At the default 1280×800 window the list is about 410 pt; in a maximized window on a 2560-pt-wide screen it is
about 640.

**Group by Status** (the default, my call: it puts what needs you first):
- One list across every workspace, under status headings with a count: Needs you, Failed, Done, Working, Gone quiet,
  New output. Headings with no rows are hidden. Idle sessions follow under a **Quiet** heading, folded by default
  (my call).
- Within a heading, rows follow workspace order (as today: this window's first, then the others, then detached ones,
  newest first), then tab order, then pane order. Never title order: titles change all the time, so rows would move
  while their status stays the same.
- The heading carries the status, so rows have no status word.
- **Rows when the list is wide** (about 520 pt or more): one line. On the left, the marker, a dim `workspace ›` prefix
  and the session title. On the right, two aligned columns: the folder (the terminal's working folder, `~` for home,
  cut from the left with `…` when long) and the branch (empty without git context).
- **Rows when the list is narrow:** two lines. The title on top; underneath, in dim text, `workspace · folder · branch`
  (leaving out what is missing).
- **The user can force either.** A setting `[overview] rows = "auto" | "one-line" | "two-line"`, default `auto` (my
  call: in the config file until the preferences window exists, then there too).
- Recently closed and the scratch terminal are not listed in this view (my call); they stay in the workspace view.

**Group by Workspace:**
- Today's arrangement: workspace sections, worktree sub-groups, sessions in tab order then pane order, the scratch
  terminal last and Recently closed at the end.
- Each row shows a status word on the right in the status's colour ("Needs you", "Failed" …); idle rows show none.
  Otherwise rows are as today: marker, title, branch, here and busy hints.
- **Show: All ▾**: All, then the six statuses with their markers, one choice at a time, as the chips are today. A
  workspace or sub-group with no row left is hidden. Switching to Status hides it and stops applying it; switching
  back restores the last choice.

**In both views, the selected row holds its place (my call).** When its status changes, for example because
previewing it marks it seen, it stays where it is until the selection moves or the Overview reopens. This extends
`rows()`'s existing `keep`, which today pins the selected row against the filter, to pin its position as well.

**Search.**
- Matches the session title, the workspace name, the folder and the branch, as a substring with case ignored. Recently
  closed titles match too (workspace view).
- A non-empty search shows matches inside folded workspaces and the folded Quiet heading.
- Ctrl+F or a click focuses the box. Esc clears a non-empty search first, then closes the panel.
- The Ctrl+Tab focus cycle becomes List, Toolbar, Preview.

**Footer: Clear all.**
- Bottom left, shown only when some terminal in any workspace is Done, Failed or New output.
- It sends a new `ClientMsg::MarkAllSeen`. The existing `MarkSeen` can't be used: the server applies it only to
  terminals shown to the sending window (`router/commands.rs`, `shown_to`), so other workspaces would not clear. It
  shares one `PROTO_VERSION` bump with the #128 fix.

**State.** The grouping, the filter and the search live for the window's life (my call); they are not saved to disk.
Status is the default grouping. The `[overview] rows` setting is the only new config key.

**The model.** `overview/model.rs::rows` takes the grouping, the workspace view's filter and the search text in place of
`StateFilter`, and gains the status view's rows (status headings, rows carrying their workspace, folder and branch).
The folder comes from `OverviewTerminal::cwd`, so no protocol change. `overlay.rs` holds the state; `list.rs` draws the
toolbar, rows and footer; `frame.rs` lays out the panel, scrim and the wider list.

### Piece 3: the small pieces

**Activity panel resize.**
- The panel's inner edge is a drag handle (the pane separators' grab width, with a resize cursor).
- The width is clamped to 160..=1200 and to `min_grid_width`, so the terminal keeps its minimum columns.
- On release, the width is written to `[activity_panel] width_px` through the existing `SettingsWriter`. All panels
  share it, as now.

**Scrollbar.**
- **Its own lane (owner).** The pane's right padding widens by the lane's width (about 8 pt), and the bar is drawn
  there, so it never covers text. Every terminal loses about one column, once; `min_grid_width` and the pane
  geometry take the lane into account. A thin thumb (about 6 pt) with no track until hovered.
- It shows while scrolled away from the bottom, while scrolling, and while the pointer is near the right edge. It
  fades about 1 s after the last of those.
- Hidden when there is no scrollback: the alternate screen, or an empty history.
- Dragging the thumb scrolls to that position (`ScrollToOffset`, an absolute offset); clicking the track pages
  (`Scroll`). It takes the pointer only on its own rect, so mouse reporting to programs is unchanged.

**Default window size.** 1280×800 logical points (from 960×600) in `native_options`. `--grid` still overrides it.

## Left to the builder

- Exact sizes and colour steps (padding, radii, fill offsets, scrim alpha), tuned by eye against the mockups. The
  brainstorm mockups used the values above.
- Which Inter files to bundle (static Regular and Medium, or the variable font if egui renders it correctly), keeping
  the binary growth under about 1 MB.
- How the scrollbar maps a drag onto the existing scroll messages, if they are relative only.
- Tests: the pure parts (row ordering, search matching, filter visibility, tab width with hover and markers, scheme
  values, panel geometry) get unit tests first.
- Measure every tab's width with the active tab's heavier weight, so selecting a tab never changes widths. Reserve the
  tint dot's width on every tab, for the same reason.
- If the #128 fix and the badge both need wire changes, they share one `PROTO_VERSION` bump.

## Follow-up issues to file

1. Adopt `xdg-session-management-v1` once winit can restore before its first commit: name each window after its
   workspace, and the compositor restores its size and position.
2. Preferences window: font, size, colour scheme picker with the popular schemes (most are MIT).
3. Status age on Overview rows (needs a status-since time in the protocol).
