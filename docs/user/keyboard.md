# Keyboard

Everything in Jetty can be done from the keyboard. There are three ways in: shortcuts, menu mode, and the command
palette (Ctrl+Shift+P). Every command in the menus is also in the palette.

## Menu mode

Menu mode drives the menu bar with letters, with no mouse.

1. Enter it with **Ctrl+Shift+Space**, or tap and release **Alt** on its own. (Alt together with another key, or
   with Ctrl or Shift, is not a tap.)
2. Each menu title now shows its letter in a box. Press a letter to open that menu: **f**ile, **e**dit, **p**ane,
   **t**ab, **w**orkspace, wi**n**dow, **h**elp.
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

If your input method switcher (fcitx5 or IBus) uses Ctrl+Shift+Space, it takes the chord before Jetty sees it. Tap
Alt instead, or bind `menu_mode` to another chord.

## Search

**Ctrl+Shift+F** (`find`, Edit > Find...) opens the search bar at the top-right corner of the focused pane. It
searches the screen and the scrollback of that terminal.

- Type to search; every match on screen is tinted, and the current match more strongly. Nothing you type reaches the
  shell while the bar is open.
- **Enter** (Find Next) goes to the next match toward older text, **Shift+Enter** (Find Previous) back toward newer
  text; the view scrolls to it. At either end the search wraps once and the bar shows "Wrapped".
- **Alt+R** turns regular expressions on or off (the bar shows `.*` when on). An invalid pattern shows "Invalid
  pattern". Without regex the query is literal. A query with no capital letters ignores case; one with a capital
  letter matches case.
- **Ctrl+Shift+V** (the `paste` chord) puts the clipboard into the query, **Ctrl+Shift+C** (the `copy` chord) copies
  the window's selection.
- **Esc**, or the Find chord again, closes the bar. It also closes when you click another pane, switch tab, open a
  dialog or the Overview, or the window loses focus.

## Select mode

**Ctrl+Shift+M** (`select_mode`, Edit > Select Mode) selects and copies text with the keyboard. A block cursor
starts on the terminal's cursor; every key belongs to the mode and nothing reaches the shell.

| Key | Does |
|---|---|
| Arrows | Move the cursor one cell or row; past the top or bottom of the screen the view scrolls |
| Ctrl+Left / Ctrl+Right | Move by word |
| PageUp / PageDown | Move a page |
| Home / End | Go to the start or end of the row |
| Shift + any of these | Extend the selection from where it began |
| Enter, or Ctrl+Shift+C | Copy the selection and leave the mode |
| Esc, or Ctrl+Shift+M | Leave the mode |

The mode also ends when you click in a pane (mouse selection takes over), the window loses focus, a dialog or the
Overview opens, you switch terminal, or the program switches screen (for example starting `vim`). Scrolling the
wheel keeps the mode on.

A selection larger than 63 MiB, made with the keyboard or the mouse, is not copied; a notice says so.

## Mouse

- **Click** a pane to give it the keyboard. With panes split, the others are dimmed slightly and show a hollow cursor
  ([`[panes] unfocused_dim`](settings.md#panes)).
- **Drag** to select text. **Double-click** selects a word (a whole URL, path or `--flag=value`; the characters that
  count are [`[selection] word_chars`](settings.md#selection)), **triple-click** a whole line.
- **Ctrl+Alt+drag** selects a block: the rectangle between where you press and where you let go. It copies one line
  per row, cut at the block's columns; a wide character cut by an edge is copied whole.
- **A finished mouse selection** becomes the primary selection, and a **middle click** pastes the primary selection.
- **Programs that use the mouse** (vim with `mouse=a`, htop, tmux) get your clicks, drags and the wheel. Hold
  **Shift** to select or middle-click paste yourself.
- **Ctrl+C and Ctrl+V** go to the program, as in any terminal. Copy is **Ctrl+Shift+C**; paste is **Ctrl+Shift+V** or
  **Shift+Insert**.

## Scrolling

- **The wheel** scrolls the scrollback, three lines a notch. On the alternate screen (`less`, `man`, an editor) it
  sends arrow keys to the program instead. A program that asked for the mouse gets the wheel itself; outside the
  alternate screen, Shift+wheel still scrolls the scrollback. **Shift+PageUp** and **Shift+PageDown** scroll a page.
- **The scrollbar** sits in a thin lane at the right edge of each pane. It shows while you are scrolled back, while
  you scroll, and when the pointer is near the right edge, then fades out about a second later. A terminal on the
  alternate screen, or with no scrollback yet, has none.
- **Drag the thumb** to scroll; **click the lane** above or below it to move a page. Only presses in the lane go to
  the scrollbar; everywhere else the pane takes them.

## The menus

The menus are by noun.

- **File**: Command Palette, Settings (the [Settings dialog](settings.md#the-settings-dialog)), Close Window, Quit and
  End Everything.
- **Edit**: Copy, Paste, Select All, Find, Select Mode, Font Bigger, Font Smaller, Font Reset, Save Font Size as
  Default.
- **Pane**: Split Right, Split Down, Split with Profile, Resize Panes, Promote Pane to Tab (moves the pane out of its split into a new
  tab after its own), Move Pane to Workspace, Activity panel, Close Pane.
- **Tab**: New Tab, New Tab with Profile, Rename Tab, Close Tab, Close Other Tabs, Move Tab Left, Move Tab Right, Move
  Tab to New Window, Go to Tab, Reopen Last Closed, Recently Closed, Tab Style, Tab Position.
- **Workspace**: New Workspace, Rename Workspace, End Workspace, Switch to Workspace, Move Tab to Workspace, Scratch
  Terminal, Promote Scratch to Tab.
- **Window**: New Window, Open Overview.
- **Help**: Keyboard Shortcuts (a dialog listing the shortcuts), User Guides (opens these guides), About Jetty.

Font Bigger and Font Smaller change the size in this window only. Save Font Size as Default writes it to
`font.size_px` in `config.toml`, and every window picks it up.

## Dialogs

- **Tab** moves between a dialog's buttons and fields, and **Space** or **Enter** presses the highlighted button.
  **Esc** cancels.
- **The close and end confirmations, Re-run and the Claude Code hooks question have no default button.** Until you
  Tab to a button, Enter presses nothing in them, so a stray Enter never ends a program, runs a command or changes
  your agent settings. The first Tab (or Shift+Tab) lands on the safe button (Cancel, Not now, Just Reopen; Cancel
  in a restored terminal's held-command question), so Tab then Enter is harmless; Tab again to reach the others.
- **The Claude Code hooks question and a restored terminal's held-command question ignore keys and clicks for half a
  second after they appear**, and until the keys held then are released, since they can open while you are typing.
- In a **Rename** dialog, Enter in the name field renames.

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
| `find` | Ctrl+Shift+F |
| `select_mode` | Ctrl+Shift+M |
| `command_palette` | Ctrl+Shift+P |
| `open_settings` | Ctrl+Comma |
| `toggle_scratch` | F12 |
| `resize_mode` | Ctrl+Shift+R |
| `menu_mode` | Ctrl+Shift+Space |
| `go_to_tab_1` ... `go_to_tab_8` | Ctrl+Alt+1 ... Ctrl+Alt+8 |
| `go_to_last_tab` | Ctrl+Alt+9 |
| `move_tab_left` | Ctrl+Shift+Left |
| `move_tab_right` | Ctrl+Shift+Right |
| `toggle_activity_panel` | Ctrl+Shift+Y |

`move_tab_left` and `move_tab_right` take Ctrl+Shift+Left and Right from programs: nano and micro use them to select by
word. Bind the two actions to other chords under `[keys]` to give them back.

**Ctrl+Shift+1 ... Ctrl+Shift+9** open the first nine profiles in a new tab, in the order of the New Tab with Profile
list (with the built-in profiles, Ctrl+Shift+1 is Shell and Ctrl+Shift+2 is Claude Code here). A profile can have its
own shortcut instead (`shortcut` in `[[profiles]]`, see [settings](settings.md)); its place's chord is then free. A
place whose chord another profile's shortcut or an action uses has none.

Ctrl+Shift+2 and Ctrl+Shift+6 are how a US keyboard types Ctrl+@ (NUL; Emacs's set-mark) and Ctrl+^ (Vim's
alternate file) in some terminals. While the second or sixth profile exists, Jetty takes the chord; Ctrl+2 and Ctrl+6
still send those keys. To give a chord back to programs, give the profile in that place its own `shortcut`.

These actions have no shortcut until you bind one: `promote_scratch`, `promote_pane`,
`move_tab_to_new_window`, `close_window`, `quit_all`, `resize_left`, `resize_right`, `resize_up`, `resize_down`,
`close_tab`, `rename_tab`, `reopen_closed`, `new_workspace`, `rename_workspace`, `end_workspace` (ends this window's
workspace, after asking; see [ending a workspace](workspaces.md#ending-a-workspace)).
(`resize_left` and the other three move the focused pane's edge; resize mode uses the arrows, Enter and Esc.)

## Input methods

Jetty works with input methods such as fcitx5 and IBus, for Chinese, Japanese, Korean and other languages.

- While you compose, the text being composed (the preedit) shows in the terminal at the cursor, underlined. The part
  the input method is converting is shown inverted. The candidate window opens by the cursor.
- Only committed text is typed. Committing (usually Space or Enter) types the text into the terminal; Esc cancels and
  types nothing. The preedit is never part of a selection or the clipboard.
- While a preedit shows, key presses (Jetty's shortcuts included, except menu mode's) go to the input method, not to Jetty or the program.
- Clicking in a terminal, or anything else that moves the keyboard to another terminal, cancels the composition.
- Input methods are off in terminals while a dialog, menu mode, resize mode, select mode, the search bar or the Overview
  is open, and while the window does not have focus. Text fields in dialogs and the palette take input methods as usual.

Set `ime = false` in the `[keyboard]` table of `config.toml` to turn input methods off in terminals (see
[settings](settings.md)). The setting applies at once.

## Programs that read keys precisely

A program can ask the terminal for exact key reports with the kitty keyboard protocol. With it, a program can tell
Shift+Enter from Enter, Ctrl+I from Tab, and a lone Esc from the start of an escape sequence, and it can see key
releases.

- Claude Code uses it so that Shift+Enter inserts a newline. Neovim and Helix use it for Esc, Ctrl+I and chords the
  old encoding cannot tell apart. Programs that do not ask see the same keys as before.
- It is on by default. A program turns it on itself; a well-behaved one turns it off when it exits. Jetty's own
  shortcuts are matched first and never reach the program (except while a preedit shows: then the input method takes
  the key presses).
- Set `kitty_protocol = false` in the `[keyboard]` table to turn it off. Programs then see no support and use the old
  encoding. A change applies to terminals started after it; a running terminal keeps what it started with.

## Keypad and modifier keys

- On Wayland, keypad keys reach programs as keypad keys. Super, Hyper, Meta, Caps Lock and Num Lock reach programs
  that use the kitty keyboard protocol as modifier bits. Super and Hyper chords arrive only where the desktop passes
  them to the window. Hyper is reported only when the layout puts it on a different modifier than Super, and Meta
  only when it is on a different modifier than Alt.
- In application keypad mode (a program sends `ESC =`) with Num Lock off, the keypad's operators and Enter send their
  application sequences: `+` sends `ESC O k`, Enter `ESC O M`, `*` `ESC O j`. The digit keys act as their Num Lock-off
  keys: arrows, Home, End, Page Up/Down, Insert, Delete, and keypad 5 as Begin (`ESC [ E`), as in xterm. Shift with
  Num Lock off turns them back into digits, which send their application sequences (keypad 5: `ESC O 2 u`). With
  Num Lock on, every keypad key types plain text.
- With the kitty protocol's "report all keys" mode, every keypad key has its own code. Keypad 5 with Num Lock on sends
  `ESC [ 57404 ; 129 u`, where 129 is Num Lock's bit plus one.
- Mouse reports carry only Shift, Alt and Ctrl.
- Shortcuts match keypad keys as their main keys: Keypad Enter fires a binding on `enter`. Keypad keys cannot be bound
  on their own.
- On X11, Windows and macOS, keypad keys still arrive as the main keys and the extra modifiers are not reported yet.
  X11 is tracked in issue #361.

## Remapping

```toml
[keys]
new_tab = "ctrl+shift+n"
close_tab = "ctrl+shift+q"
```

- A chord is modifiers and one key joined by `+`: `ctrl`, `shift`, `alt`, then a key. Case and modifier order do
  not matter.
- Keys: `a` to `z`, `0` to `9`, `f1` to `f12`, `plus`, `minus`, `comma`, `equals`, `tab`, `pageup`, `pagedown`, `home`, `end`,
  `insert`, `delete`, `left`, `right`, `up`, `down`, `space`, `enter`, `escape`, `backspace`. Write the plus key as
  `ctrl+plus`.
- `0` to `9` name a key by its place: the digit row (or keypad) key that types that digit on a US keyboard, whatever
  your layout prints on it. So `ctrl+shift+1` works where Shift+1 types `!`, and `ctrl+alt+6` where the key types `-`
  (AZERTY). A digit typed from another key still matches too. Letters follow your layout.
- A bare Ctrl+letter (such as `ctrl+c`) is refused: it belongs to the program in the terminal.
- A chord that would type needs Ctrl or Alt: letters, digits, `plus`, `minus`, `comma`, `equals`, `space`, `enter`,
  `tab`, `backspace`, `escape` and `delete` are refused alone or with Shift (`t`, `shift+a`, `shift+enter`). Function
  keys work alone (`f5`); with Shift, so do `pageup`, `pagedown`, `home`, `end`, `insert` and the arrows. This covers
  profile shortcuts too.
- `new_tab = "none"` removes that action's default chord (any case); the chord is then free for another action in the
  same file. A profile `shortcut` cannot be `"none"`: leave it out.
- Two actions, or an action and a profile shortcut, cannot share a chord. An unknown action is an error.
- Every problem in `[keys]` is reported, each at its own line: an unknown action, a bad or refused chord and every
  clash. `[keys]` with an error keeps its earlier bindings (the defaults at start) and the rest of the file loads; the
  message names the file, line and column when it can.
