# Keyboard

Everything in Jetty can be done from the keyboard. There are three ways in: shortcuts, menu mode, and the command
palette (Ctrl+Shift+P). Every command in the menus is also in the palette.

## Menu mode

Menu mode drives the menu bar with letters, with no mouse.

1. Enter it with **Ctrl+Shift+Space**, or tap and release **Alt** on its own. (Alt together with another key, or
   with Ctrl or Shift, is not a tap.)
2. Each menu title now shows its letter in a box. Press a letter to open that menu: **t**erminal, **a** for Tab,
   **w**orkspace, **n** for Window, **v**iew, **h**elp.
3. Each entry shows its letter too. Press it to run the entry, or to open its submenu.
4. A breadcrumb after the titles shows where you are. The arrow keys move the highlight and Enter runs it.
5. **Esc** backs out one level; from the bar it leaves menu mode.

While menu mode is on, every key belongs to it and nothing reaches the terminal. A held letter, digit, Enter or Esc
does not repeat; held arrows keep moving the highlight.

Menu mode also ends when you tap Alt again, press the menu-mode chord again, the window loses focus, a dialog opens,
or you click outside the menus.

Letters come from the labels and are the same every time you open a menu: an entry that cannot run now is shown
greyed, not removed, so its letter stays. The built-in letters are pinned by a test.

Settings, in the `[menus]` table of `config.toml` (see [settings](settings.md)):

- `alt_tap` (default `true`): an Alt tap enters menu mode. Set `false` to turn the tap off; Ctrl+Shift+Space still
  works.
- `alt_letters` (default `false`): Alt plus a menu's letter opens that menu, as in desktop apps. Off by default,
  because the shell uses Alt+letter.

To enter menu mode with F10 as well, bind it by hand:

```toml
[keys]
menu_mode = "f10"
```

This replaces Ctrl+Shift+Space: an action has one chord.

## The menus

The menus are by noun.

- **Terminal**: Copy, Paste, Select All, Split Right, Split Down, Resize Panes, Close Pane.
- **Tab**: New Tab, New Tab with Profile, Rename Tab, Close Tab, Close Other Tabs, Move Tab Left, Move Tab Right, Move
  Tab to New Window, Go to Tab, Reopen Last Closed, Recently Closed.
- **Workspace**: Scratch Terminal, Promote Scratch to Tab.
- **Window**: New Window, Open Overview, Close Window, Quit and End Everything.
- **View**: Command Palette, Activity panel, Font Bigger, Font Smaller, Font Reset, Save Font Size as Default, Tab
  Style, Tab Position.
- **Help**: Keyboard Shortcuts (a dialog listing the shortcuts), User Guides (opens these guides), About Jetty.

Font Bigger and Font Smaller change the size in this window only. Save Font Size as Default writes it to
`font.size_px` in `config.toml`, and every window picks it up.

## Default shortcuts

Every shortcut can be remapped with `[keys]` in `config.toml`; see below.

| Action | Shortcut |
|---|---|
| `new_tab` | Ctrl+Shift+T |
| `new_window` | Ctrl+Shift+N |
| `close_pane` | Ctrl+Shift+W |
| `split_right` | Alt+Shift+Right |
| `split_down` | Alt+Shift+Down |
| `focus_left` / `focus_right` / `focus_up` / `focus_down` | Alt+Left / Right / Up / Down |
| `next_tab` | Ctrl+Tab |
| `prev_tab` | Ctrl+Shift+Tab |
| `copy` | Ctrl+Shift+C |
| `paste` | Ctrl+Shift+V |
| `scroll_page_up` | Shift+PageUp |
| `scroll_page_down` | Shift+PageDown |
| `font_bigger` | Ctrl+Plus |
| `font_smaller` | Ctrl+Minus |
| `font_reset` | Ctrl+0 |
| `select_all` | Ctrl+Shift+A |
| `command_palette` | Ctrl+Shift+P |
| `toggle_scratch` | F12 |
| `resize_mode` | Ctrl+Shift+R |
| `menu_mode` | Ctrl+Shift+Space |
| `go_to_tab_1` ... `go_to_tab_8` | Ctrl+Alt+1 ... Ctrl+Alt+8 |
| `go_to_last_tab` | Ctrl+Alt+9 |
| `move_tab_left` | Ctrl+Shift+Left |
| `move_tab_right` | Ctrl+Shift+Right |
| `toggle_activity_panel` | Ctrl+Shift+Y |

A profile can have its own shortcut (`shortcut` in `[[profiles]]`, see [settings](settings.md)). None of the built-in
profiles has one.

These actions have no shortcut until you bind one: `promote_scratch`, `move_tab_to_new_window`, `close_window`,
`quit_all`, `resize_left`, `resize_right`, `resize_up`, `resize_down`, `close_tab`, `rename_tab`, `reopen_closed`.
(`resize_left` and the other three move the focused pane's edge; resize mode uses the arrows, Enter and Esc.)

## Remapping

```toml
[keys]
new_tab = "ctrl+shift+n"
close_tab = "ctrl+shift+q"
```

- A chord is modifiers and one key joined by `+`: `ctrl`, `shift`, `alt`, then a key. Case and modifier order do
  not matter.
- Keys: `a` to `z`, `0` to `9`, `f1` to `f12`, `plus`, `minus`, `equals`, `tab`, `pageup`, `pagedown`, `home`, `end`,
  `insert`, `delete`, `left`, `right`, `up`, `down`, `space`, `enter`, `escape`, `backspace`. Write the plus key as
  `ctrl+plus`.
- A bare Ctrl+letter (such as `ctrl+c`) is refused: it belongs to the program in the terminal.
- Two actions, or an action and a profile shortcut, cannot share a chord. An unknown action is an error.
- A file with an error is rejected as a whole; the message names the file, line and column when it can.
