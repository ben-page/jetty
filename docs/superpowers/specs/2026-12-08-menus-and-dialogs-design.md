# Menus and dialogs: a standard menu bar, Promote Pane to Tab, and one dialog frame

Status: implemented; both plans landed on `main` (2026-12-09). The agent terminal design's menu note points here.

## Why

Owner's feedback from daily use. The menu bar doesn't follow the layout desktop users expect: copy, paste and find sit
in a Terminal menu, there is no File or Edit menu, and View is a grab bag. A split pane can't become its own tab. The
dialogs look unfinished: the close confirmation is far too wide and too short, About has no padding and no icon, and
the shortcuts list spells keys out as text, while menu mode draws them as boxed keys.

The goal is a menu bar that reads like a standard desktop app's, and dialogs that look finished and match each other.

## Goals

1. **Menu bar:** File · Edit · Pane · Tab · Workspace · Window · Help. The Terminal and View menus go away.
2. **Promote Pane to Tab:** a pane leaves its split and becomes a new tab, still running.
3. **One dialog frame** for every modal dialog: padding, sized to its content up to a width cap, the buttons on the
   right.
4. **About** shows the Jetty icon, in the new frame.
5. **Keyboard Shortcuts** draws each key combination as boxed keys, as menu mode does.

## Non-goals

- **A settings dialog.** The owner will build one (#134). Until then File › Settings… is a stub (see 1). #134 replaces
  what the entry does; the entry and its place stay.
- **New shortcuts.** Every action keeps its default chord. Promote Pane to Tab gets none (it can be bound under
  `[keys]`).
- **Changing the menu-bar shortcut column.** Menu entries keep their "Ctrl+Shift+T" text on the right. Only the
  Keyboard Shortcuts dialog gets boxed keys.
- **The command palette's own look.** It is a `Modal` too (`palette.rs`), but has its own layout. It keeps it.
- **Changing what any existing command does.** Entries move between menus; behaviour is unchanged.

## Anti-goals

- A dialog that stretches to the window's width, or whose text runs on one line across the screen.
- A menu letter that changes with the window's state (D3's rule: every built-in entry is always present, disabled when
  it can't run).
- Promote Pane to Tab that restarts, kills or re-records the terminal. The process, its scrollback and its session
  continue as they are.
- Two meanings for one word in the UI. The menu is **Pane** (ADR-0006's word for one region of a tab's split); "panel"
  stays the activity panel.

## Constraints

- Standards, TDD and `scripts/check.sh` as usual. `jetty-core` stays pure.
- **Code touched:** `jetty-ui` (menus, dialogs, help, palette); `jetty-config` (two new `Action`s); `jetty-protocol`,
  `jetty-core` and `jetty-server` for Promote Pane to Tab only.
- **Protocol:** a new `ClientMsg` is a wire change. It follows the existing rules for appending a message (the
  `PROTO_VERSION` bump, `caps.rs` and golden bytes) as `PromoteScratch` did.
- **The UI opens nothing itself.** The injected `OpenUrl` port (`app.rs`) accepts only `https://`
  (`jetty-platform/src/open.rs`), so nothing here opens files.
- **egui 0.38** `Modal`; sizes are logical points.

## Approaches (decided in the brainstorm)

| Question | Options considered | Decision |
|---|---|---|
| Name of the split's menu | "Panel" (the owner's word). "Pane". | **Pane**, my call, not objected to: "panel" already means the activity panel in code, UI and docs. |
| Where View's items go | Keep a slim View. Spread them out. | **Drop View**, owner: font sizes → Edit, Command Palette → File, Activity Panel → Pane, Tab Style and Tab Position → Tab (the last two my call). |
| What Terminal's items become | Keep a slim Terminal menu. Split them between Edit and Pane. | **Split**, owner: nothing is left for Terminal, so it goes. |
| Promote Pane to Tab | A: a new `ClientMsg::PromotePane`, done by the server. B: the client chains existing moves (to a new workspace, then back). | **A**: B flickers through a second workspace and can fail halfway, leaving the pane in the wrong place. A costs a protocol message and its tests. |
| File › Settings… | Open `config.toml` in `$EDITOR` in a new tab. Open it with the desktop's handler through a narrow new port. Both. A stub. | **A stub**, owner: a settings dialog will be built (#134). |
| Fixing the dialogs | Fix each dialog's sizes. One shared frame. | **One shared frame**, my call, not objected to: the close confirmation and About have the same cause. |

## Design

### 1. The menu bar

Bar order and menu-mode letters:

| Menu | Letter | Entries, in order (`──` is a separator) |
|---|---|---|
| File | `f` | Command Palette… · Settings… · ── · Close Window · Quit and End Everything |
| Edit | `e` | Copy · Paste · Select All · ── · Find… · Select Mode · ── · Font Bigger · Font Smaller · Font Reset · Save Font Size as Default |
| Pane | `p` | Split Right · Split Down · Resize Panes · ── · Promote Pane to Tab · Move Pane to Workspace › · Activity Panel · ── · Close Pane |
| Tab | `t` | today's entries, then ── · Tab Style › · Tab Position › |
| Workspace | `w` | unchanged, minus Move Pane to Workspace (now in Pane) |
| Window | `n` | New Window · Open Overview |
| Help | `h` | unchanged |

- Tab's letter moves from `a` to `t` (Terminal had `t`). This breaks the habit of anyone who used `a`; the owner saw
  this and did not object.
- Each entry keeps today's command, shortcut and enabled rule. Activity Panel keeps its check mark and its dynamic
  label (`panel_item_label`). Move Pane to Workspace keeps its submenu and its "The only terminal cannot move" note.
- Workspace keeps Move Tab to Workspace. Move Pane to Workspace leaves Workspace (my call: one place per command in
  the bar; the right-click menus are separate).
- Entry letters are re-derived by `assign_letters`. Explicit `.key(..)` overrides from today's builders are kept where
  they still make sense (Activity Panel `a`, Move Tab Left/Right `h`/`l`, Save Font Size `d`, Tab Position `o`).
  Builder's call where a move creates a clash. The letter snapshot test in `menus` is updated to the new tree.
- `MenuId` loses `Terminal` and `View` and gains `File`, `Edit` and `Pane`, so building entries stays an exhaustive
  match.
- `alt_letters`: Alt+F, Alt+E and Alt+P now open menus. The default stays off, as today.

Replaced by the settings dialog (`2026-12-09-settings-dialog-design.md`). **File › Settings…** is a stub (owner). The entry is enabled and runs `Command::OpenSettings`, which shows the existing
notice: "Settings aren't built yet. Edit `<path>`.", with the path from `jetty_platform::paths::config_path()` passed in
by the composition root (my call: an enabled stub keeps the letter and tells the user where settings live today). No
`Action` yet: the palette entry and the binding come with the dialog ([settings dialog design](2026-12-09-settings-dialog-design.md)).

### 2. Promote Pane to Tab

- **Message:** `ClientMsg::PromotePane { term: TerminalId }` (`term`, as `MoveTerminalToWorkspace` names it).
- **Core:** `Model::promote_pane(t)` in `jetty-core`. The terminal leaves its tab's layout (as
  `move_terminal_to_workspace` already does with `remove_from_layout`) and becomes a new tab, in the same workspace,
  **directly after its old tab**. The new tab is active and focused on it. The old tab's focus moves the way closing a
  pane moves it (`remove_from_layout` already does this). Returns `WorkspaceChanged` only: nothing is spawned, killed or recorded.
- **No-op** (no change, no effects) for an unknown terminal, the scratch terminal (it has Promote Scratch), or a
  terminal alone in its tab.
- **Client:** `Command::PromotePane(TerminalId)` and `Action::PromotePane`. It appears in the Pane menu, in the pane's
  right-click menu (after Split Down) and in the palette. It is disabled when the focused pane is alone in its tab
  (`focused_alone` is close: it means alone in the *workspace*; the builder adds or derives "alone in its tab").
- An older server: client and server must have equal `PROTO_VERSION`, so a mismatch gets the existing
  incompatible-server banner. Nothing new is needed.

### 3. One dialog frame

One function in `app/dialogs.rs` (or a small module beside it) wraps every `Modal` dialog's contents:

- **Padding:** about 20 pt inner margin; about 12 pt between the body and the button row.
- **Width:** sized to the content, never wider than about 440 pt or 90% of the window, whichever is smaller. Text
  wraps at that width. Dialogs that need more room pass their own cap: Keyboard Shortcuts and Re-run keep about
  560 pt.
- **Height:** grows with the content. A body taller than about 60% of the window scrolls, keeping the buttons on screen
  (today's Confirm behaviour). The scroll area shrinks in both directions, which fixes today's
  `auto_shrink([false, true])` that makes Confirm fill the width.
- **Buttons:** right-aligned, in each dialog's current order. Escape is Cancel or Close, as today. **No new Enter
  shortcut** (my call): Enter keeps today's behaviour (it confirms the Rename dialogs' text field) and does nothing
  else. Consent writes global hook settings and opens by itself from the consent queue while the user may be typing
  (ADR-0019), Re-run types a recorded command into a shell (ADR-0016, ADR-0007), and Confirm ends processes, so a stray
  Enter must not pick any of them. A test shows Enter changes nothing in Confirm, Consent and Re-run.
- **Users:** Confirm, About, Keyboard Shortcuts, Re-run, Rename Tab, Rename Workspace, and Consent. Consent and Re-run
  have their own layouts. They take the frame's padding and buttons; the builder decides whether their bodies need
  more.

The sizes are starting points; the owner tunes them by eye.

### 4. About

Centred: the Jetty icon (`assets/icons/jetty.svg`, about 64 pt), then "Jetty 0.x.y" as the heading, then the protocol
version, the licence and the repository address in the weaker text colour, then Close. The repository stays a plain
label (the UI opens no links itself). `crates/jetty-ui/src/icon.rs` already embeds the 128 px PNG export of
`jetty.svg` for the window icon; About reuses those bytes as an egui texture, so no new dependency.

### 5. Keyboard Shortcuts with boxed keys

- Each chord is drawn as one box per key, the same box menu mode draws (`badged` in `menus/keyboard.rs`: fill,
  stroke, rounding), with a small gap between boxes: `[Ctrl] [Shift] [T]`. The box style is shared between the two, not
  copied.
- `shortcut_rows` returns structured keys for chord rows (for example `Vec<String>`, one per key), so the dialog doesn't
  parse "Ctrl+Shift+T" back apart. Rows that are prose (resize mode, the search bar, select mode) stay plain text.
- Fixed single-key rows (Find Next "Enter", Find Previous "Shift+Enter", "Tap Alt") are chords too and get boxes.

### Docs

`docs/user/keyboard.md` (The menus; the menu-mode letters), `docs/user/settings.md` (the View › mentions at the Tab
Style and Activity panel lines), and anything else `grep -rn "View ›\|View >\|Terminal menu\|View menu"` finds outside
`docs/superpowers/plans/`.

## Plans

Two plans, run in order:

1. **Menus and dialogs:** pieces 1, 3, 4 and 5 (client only). The Pane menu is built
   without Promote Pane to Tab.
2. **Promote Pane to Tab:** piece 2, from the message to the menu entries. It starts from `main` after plan 1 lands,
   because it adds its entry to plan 1's Pane menu.

## Left to the builder

- The letters where moving entries creates a clash.
- Exact spacing values within the ranges above.
- Whether Consent's and Re-run's bodies need more than the shared frame.
