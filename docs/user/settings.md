# Settings

Jetty reads `~/.config/jetty/config.toml` (or `$XDG_CONFIG_HOME/jetty/config.toml`) and reloads it when it changes.
Every setting follows the file while Jetty runs, with no restart. A few apply only to terminals started (or windows
opened) after the change, and opacity has a limit; each says so below.

Every setting is optional: a missing one takes its default. A missing file means all defaults. A wrong type or an
out-of-range value is an error that costs only its top-level key: a top-level setting, or a whole table such as
`[font]` or `[[profiles]]`. That key keeps the value in use (its default when Jetty starts), and every other key
loads. An unknown key inside a table is an error that costs that table; an unknown top-level key is an error and
changes nothing. A file that is not TOML changes nothing at all: at start that means all defaults, and on a reload the
values in use stay.

Every error is reported with its line and column. Within one table, a value that does not parse shows only the first
such error, and it hides that table's range errors; when every value parses, the out-of-range values all show. `[keys]`
and `[[profiles]]` are checked together for a shortcut that clashes: while `[[profiles]]` has an error that leaves a
clashing shortcut, a valid `[keys]` is not applied either; while `[keys]` has an error, a profile shortcut that clashes
with the chord it keeps is the error. `default_profile` and `[[profiles]]` are tied the same way: while `[[profiles]]`
has an error, a `default_profile` that names a profile only the file's list had is the error, and it falls back too.
Each window shows a notice with the number of errors and the first one, and the settings dialog lists them all. The
server and the tray log each error; with no window showing a workspace the tray also notifies
([notifications](notifications-and-tray.md#when-configtoml-has-an-error)).

`config.toml` may be a symlink, for example into a dotfiles repository: Jetty follows it and reloads when the file it
points to changes. When Jetty writes the file itself (the Settings dialog's Save, Save Font Size as Default, Tab Style
and the other menu entries that save), it changes only those values and keeps the rest of the file as you wrote it,
comments included. A symlink stays a symlink, and the file it points to is written. A hard link does not survive:
the file is replaced by a new one. Jetty never writes over a file that has an error; it leaves it as it is.

## The Settings dialog

Open it with File > Settings..., Ctrl+, or Open Settings in the command palette. Look-related changes preview in this
window as you make them: colours, fonts, cursor, opacity, pane dimming, tabs, Overview rows and the activity panel. Everything else
(workspace preferences, keyboard, notifications, tray and server settings) applies at Save. Save writes the file and
every window follows. The GPU applies at Save too, but only to windows opened after it. Cancel or Escape puts this window back; with edits made, it asks "Discard changes?" first.

While it saves, Jetty holds a hidden `.config.toml.jetty-lock` beside the file so that two windows (or a window and the
tray) saving at once both land; the file stays afterwards and is safe to leave in place.

A dot marks a row you changed. A pill on a row says when it applies: "new terminals", "new windows" or "after
restart".

If `config.toml` changes while the dialog is open (you edit it by hand, or another window saves), the rows you have not
changed show the new values; your changed rows keep your edits. Save writes only the rows you changed, so it never
undoes another change to the file. Each window's dialog keeps its own edits.

The dialog edits every single-value setting but `links.editor`. `[keys]`, `[[profiles]]`, `font.fallbacks`, `shell`
and `links.editor` stay in the file.
When the file has errors, a banner at the top of the dialog lists the first ten, then "and N more", until a reload has
none. Save still works beside an error elsewhere in the file, and that text is kept as it is. It is refused only when
the file is not TOML, or when a table (or top-level setting) that the Save changes still has an error afterwards: fix that one in the file.

Open config.toml opens the file in a new tab that runs `$VISUAL`, else `$EDITOR`, through your login shell. With
neither set, the tab prints the path and stays at a shell. Limits: a non-interactive login shell reads `.zprofile` but
not `.zshrc`, so an `EDITOR` set only in `.zshrc` isn't seen; and only bash, zsh, sh and fish run as login shells, so
other shells don't read their login files. The dialog stays open, so close it (Cancel or Save) to type in a terminal
editor in the new tab.

Settings are in tables. Top-level keys come first in the file, before any `[table]`.

## Top level

| Setting | Default | Range |
|---|---|---|
| `scrollback_lines` | `10000` | 0 to 1,000,000; lines of history per terminal; applies to terminals started after a change |
| `emoji_font` | `"Noto Color Emoji"` | a font family name, at most 128 bytes with no NUL; empty is the default |
| `shell` | none (your login shell) | a list: the program, then its arguments; the program must not be empty; up to 256 entries, each up to 4096 bytes with no NUL; applies to terminals started after a change |
| `default_profile` | none (the first profile) | the `name` of a profile in `[[profiles]]` |
| `new_terminal` | `"tab"` | `tab` or `window`; where New Tab opens a terminal ([workspaces](workspaces.md#settings)) |

Scrollback keeps what scrolls off the top of the screen. Text scrolled inside a region smaller than the screen
(a program that pins a status row, such as a status line under a pager) is not kept in scrollback.

## `[workspaces]`

| Setting | Default | Range |
|---|---|---|
| `window_mode` | `"window"` | `window` (one workspace per window), `switcher` (a window switches between workspaces) or `single` (as `switcher`, and nothing opens a second window) ([window modes](workspaces.md#window-modes)) |
| `auto_per_repo` | `false` | `true` or `false`; new tabs go to their repository's workspace ([auto workspace per repo](workspaces.md#auto-workspace-per-repo)) |

## `[font]`

| Setting | Default | Range |
|---|---|---|
| `family` | none (asks for the desktop's monospace font, then fontconfig's, else "Noto Sans Mono"; if it is not installed, an installed monospaced font nearest regular weight is used; a proportional font only if no monospaced font is installed) | a font family name, at most 128 bytes with no NUL; empty is the same as none |
| `size_px` | `14.0` | 4.0 to 200.0 |
| `fallbacks` | `[]` | up to 16 family names, each 1 to 128 bytes with no NUL |
| `ligatures` | `false` | `true` or `false` |

With no `family`, a window uses the system's monospace font. On Linux it tries, in order:

1. The desktop's monospace font, as the XDG settings portal reports it (`org.gnome.desktop.interface`
   `monospace-font-name`; GNOME's setting, and on KDE Plasma the fixed-width font of System Settings). The size and
   then any style words (such as Bold, Italic, Medium or Condensed) are dropped from its name until it names an
   installed font. The generic name "Monospace" counts as no answer.
2. The font `fc-match monospace` names (fontconfig).
3. "Noto Sans Mono".

A name that is not installed, or that Jetty cannot read, falls through to the next. Each window asks once, when it
opens, whether or not `family` is set, so clearing `family` while it is open gives the same font. Both questions are
asked at once and take at most 2 seconds together: the portal gets 1 second (no session bus, no portal or no answer in
time is no answer) and `fc-match` 2 seconds.

`fallbacks` are tried in order for a character the main family cannot draw, before the platform's own fallback. A
family that is not installed is skipped, with a warning in the log.

`ligatures` joins runs of 2 to 16 punctuation characters with one style (`->`, `=>`, `!=`, `===`) into the font's
ligature glyph, if the font has one (JetBrains Mono, Fira Code). Letters and digits never join (`fi`, `www`, `0x`),
and a run with a wide character in it is drawn cell by cell. Selection, search tint and the cursor still work per
cell. With `false`, or a font without ligatures, text is drawn as before. It follows the file live, with no restart.

Font Bigger, Font Smaller and Font Reset change one window only. Edit > Save Font Size as Default writes
`font.size_px` and all windows follow.

## `[colors]`

| Setting | Default | Range |
|---|---|---|
| `scheme` | `"crisp-dark"` | `crisp-dark`, `crisp-light`, `jetty-dark`, `solarized-dark`, `solarized-light`, `gruvbox-dark` |

Colour overrides were removed: a file that still sets `foreground`, `background`, `cursor`, `selection` or `palette` is rejected with a message naming the key.

## `[tabs]`

| Setting | Default | Range |
|---|---|---|
| `style` | `"wrap"` | `wrap` (tabs wrap onto more rows) or `scroll` |
| `position` | `"top"` | `top` or `bottom` (no vertical tabs yet) |

The Tab menu has Tab Style and Tab Position entries that write these.

## `[cursor]`

| Setting | Default | Range |
|---|---|---|
| `style` | `"block"` | `block`, `beam` or `underline` |

This is the shape until the program in the terminal chooses its own (vim's beam in insert mode wins). There is no
blinking cursor: blinking would wake every window twice a second, and Jetty keeps an idle window from using the CPU.

## `[window]`

| Setting | Default | Range |
|---|---|---|
| `opacity` | `1.0` | 0.1 to 1.0 |

`opacity` applies to the terminal's default background only. A cell with a background of its own, and the chrome,
stay opaque. A window opened with opacity 1.0 stays opaque until it is reopened; a window opened below 1.0 follows
later changes. Below 1.0 needs a compositor that supports transparency. A cell whose explicit background has the same
color as the scheme's background also turns translucent (a known limit).

## `[gpu]`

| Setting | Default | Range |
|---|---|---|
| `power_preference` | `"low"` | `low` (the low-power GPU, usually the integrated one), `high` (the high-performance GPU, usually the discrete one) or `none` (no preference: the first GPU wgpu finds, which can be a software renderer); applies to windows opened after a change |

On a machine with more than one GPU, this picks the one a window renders on. Each window chooses when it opens, so an
open window keeps its GPU. `low` saves power on a laptop. Choose `high` when the monitor is plugged into the discrete
card, as on many desktops, where drawing on the integrated GPU costs a copy between cards. On a machine with one GPU,
`low` and `high` make no difference. `none` does not rank the GPUs at all: the window takes the first one wgpu finds,
which can be a software renderer (such as lavapipe) and much slower.

Each window also reads the environment variable `WGPU_POWER_PREF` (`low`, `high` or `none`) from its own environment,
and when it is set it overrides the setting, for example `WGPU_POWER_PREF=high jetty`. Windows the tray opens (the
Overview, or a workspace opened from the tray) inherit the environment of the launch that started the server, so a
`WGPU_POWER_PREF` on that launch reaches them too, for as long as that server runs. Any other value is ignored, with a
warning in the log, and the setting applies. With `JETTY_LOG=info`, each window logs the GPU it got, the preference
and where the preference came from.

## `[panes]`

| Setting | Default | Range |
|---|---|---|
| `unfocused_dim` | `0.2` | 0.0 to 0.75; how far panes without the keyboard fade toward the background, 0.0 is off |

With more than one pane shown (a split, or the scratch terminal over a tab), the panes that do not have the keyboard
are dimmed and their cursor is drawn as a hollow box; the pane you type in is drawn as is. The background itself does
not change, so only text and coloured cells fade. The lines between split panes stay: they are the handles you drag
to resize.

## `[menus]`

| Setting | Default | Range |
|---|---|---|
| `alt_tap` | `true` | `true` or `false`; a lone Alt tap enters menu mode |
| `alt_letters` | `false` | `true` or `false`; Alt plus a menu letter opens that menu |

See [keyboard](keyboard.md).

## `[keyboard]`

| Setting | Default | Range |
|---|---|---|
| `kitty_protocol` | `true` | `true` or `false`; programs may use the kitty keyboard protocol. Applies to terminals started after a change. Off: programs see a terminal without the protocol and get the old key encoding |
| `ime` | `true` | `true` or `false`; applied at once. Off: no input method composes in terminals (text fields in dialogs and the palette still do) |

A running terminal keeps the `kitty_protocol` it started with. See [keyboard](keyboard.md).

## `[selection]`

| Setting | Default | Range |
|---|---|---|
| `word_chars` | `":@-./_~?&=%+#"` | up to 256 bytes; the characters besides letters and digits that belong to a word |

A double click selects the run of word characters under the pointer, so with the default it takes a whole URL with
its query string, a path, `user@host:path` or `--flag=value`. One trailing `.`, `:` or `,` is left out (the end of a
sentence), unless you double-clicked on it. Select mode's word moves (Ctrl+Left and Ctrl+Right) use the same set.
An empty string makes words letters and digits only.

## `[shell_integration]`

| Setting | Default | Range |
|---|---|---|
| `enabled` | `true` | `true` or `false`; applies to shells started after a change |

See [shell integration](shell-integration.md).

## `[status]`

| Setting | Default | Range |
|---|---|---|
| `long_running_secs` | `10` | 1 to 86,400; a foreground command running this long counts as Working |
| `quiet_after_secs` | `30` | 1 to 86,400; silence this long after busy output is Gone quiet |
| `busy_min_secs` | `2` | 1 to 86,400; output must have flowed this long before silence counts |

A change to `[status]` applies at once, to every terminal, including a command already running.

## `[activity_panel]`

| Setting | Default | Range |
|---|---|---|
| `side` | `"right"` | `left` or `right` of the terminal |
| `width_px` | `360.0` | 160.0 to 1200.0, or drag the panel's edge |
| `open_for_agents` | `false` | `true` or `false`; agents' panels are open, from a detected agent's first command |

Opening or closing a detected agent's panel (its "N commands" pill, Pane > Activity panel, Ctrl+Shift+Y, or the
right-click menu of a tab or a pane) sets `open_for_agents` for every agent terminal, in every window. For a terminal
without an agent they show or hide that terminal's panel in this window only.

## `[overview]`

| Setting | Default | Range |
|---|---|---|
| `rows` | `"auto"` | `auto`, `one-line` or `two-line`; auto gives each row one line when the list is about 520 pt wide or more, else two |

## `[links]`

| Setting | Default | Range |
|---|---|---|
| `editor` | `"auto"` | `auto`, or a command template; how a Ctrl+clicked text file opens; applies at once |

With `auto`, Jetty tries these in order: `$VISUAL`, then `$EDITOR`, then the desktop's default text editor (found
with `xdg-mime`, and used only if Jetty knows how to open that editor at a line), then the desktop opener with the
file only, which loses the line. It never falls back to vi. Jetty reads `$VISUAL` and `$EDITOR` from its own
environment, which in a desktop session often lacks the variables your shell sets; this differs from Open config.toml
above, which asks your login shell.

A template is a command line such as `"nvim +{line} {file}"` or `"code -g {file}:{line}:{col}"`. `{file}` is the
path, `{line}` the line number and `{col}` the column; each is 1 when the link gives none. The template must hold
`{file}`, and the program (the first word) can't be a placeholder. A shell running a command string (`sh -c "nvim
{file}"`, `bash -lc …`) is refused, since the path would be read as shell code. A terminal editor opens in a new tab, in the
folder of the terminal you clicked. A GUI editor starts on its own. A template whose program Jetty doesn't know runs
as a GUI editor (#254 tracks forcing a tab).

With `auto`, a `$VISUAL` or `$EDITOR` whose program Jetty doesn't know opens in a tab with the file only (no line),
since those variables usually name terminal editors. emacs starts as a GUI editor, but with `-nw`, `-t`,
`--no-window-system` or `--tty` among its arguments it opens in a tab. The settings dialog has no entry for `editor`
yet (#253); set it in the file. See [Links](links.md) for what opens where.

## `[notifications]` and `[tray]`

| Setting | Default | Range |
|---|---|---|
| `notifications.enabled` | `true` | master switch |
| `notifications.when` | `"unfocused"` | `unfocused` (no Jetty window has focus) or `always` |
| `notifications.needs_you`, `failed`, `done`, `program` | `true` | `true` or `false` |
| `notifications.gone_quiet`, `working`, `new_output` | `false` | `true` or `false` |
| `tray.enabled` | `true` | `true` or `false`; applies at once |

See [The Overview, notifications and the tray](notifications-and-tray.md).

## `[keys]`

Maps an action name to a chord, such as `new_tab = "ctrl+shift+t"`. Defaults, actions and chord syntax are in
[keyboard](keyboard.md). Empty by default.

## `[[profiles]]`

A list of launchable profiles. If you write any, they replace the built-in ones (`Shell` and `Claude Code here`),
and the list must not be empty. Each profile:

| Key | Default | Range |
|---|---|---|
| `name` | required | 1 to 64 characters, unique |
| `command` | none (your shell) | program then arguments; the program must not be empty; up to 256 arguments, each up to 4096 bytes |
| `cwd` | `"current"` | `"current"` (the focused terminal's folder), `"~"`, `"~/..."` or an absolute path |
| `env` | `{}` | up to 256 variables; names non-empty with no `=` |
| `icon` | none | at most 4 characters |
| `shortcut` | Ctrl+Shift+N for the Nth of the first nine profiles | a chord; must not clash with another profile or an action |
| `agent` | none | `[a-z0-9_-]`, 1 to 64 characters |
| `split` | none: `"duplicate"` for a shell profile (no `command`, no `agent`), else `"default"` | `"duplicate"` (this profile again) or `"default"` (the default profile); not `"duplicate"` with an `agent` |

```toml
[[profiles]]
name = "Shell"
icon = ">_"

[[profiles]]
name = "Notes"
command = ["nvim", "notes.md"]
cwd = "~/notes"
shortcut = "ctrl+shift+l"
```
