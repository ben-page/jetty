# Links

Jetty makes links of the URLs and file paths in terminal output, and of the links programs send (OSC 8, as
`ls --hyperlink=auto`, `rg --hyperlink-format=default` and many other tools write). Ctrl+click opens one.

## Pointing, arming and opening

- **Point at a link** and it gets a quiet underline. Nothing else happens: no pop-up, no pointer change.
- **Hold Ctrl** over a link to arm it. It turns the accent colour, the pointer becomes a hand, and a pill under the link
  says what a click will do, for example "Open in **Kate** · ~/src/main.rs, line 42" or
  "Open **https://example.org**". The pill always shows the full target, so link text can't hide where it goes.
- **Ctrl+click** an armed link to open it.

Ctrl+click belongs to Jetty only over an armed link. Anywhere else a Ctrl+click goes to the program, as before, when
the program has mouse reporting on (vim, htop, a full-screen agent). Shift+click is unchanged: it selects, even over
a link, and so does Ctrl+Shift+click. Links work in the scrollback too, but not while you drag a selection or while a
program holds a mouse button.

## What opens where

| Link | Ctrl+click opens it in |
|---|---|
| `http://` or `https://` URL | the browser, through the desktop opener (`xdg-open`) |
| text file | your editor, at the link's line and column when it has them ([`[links] editor`](settings.md#links)) |
| image, audio or video file | the desktop's default app for its type |
| folder | the file manager, through the desktop opener |
| any other file (a binary, an archive) | nothing; the pill says Jetty opens text and media files only |
| another scheme (`ssh:`, `mailto:`, ...) | nothing; the pill names the scheme |
| a `file://` URL naming another machine | nothing; the pill names the machine |

A file path is a link only if it names an existing file or folder when you point at it. A FIFO, a socket or a device
is not a link. Jetty checks again when you click; a file deleted in between shows a notice instead of opening.

Paths may carry a line and column: `src/main.rs:42`, `src/main.rs:42:7`, `src/main.rs(42)` and
`src/main.rs(42,7)` all work, as do `~/…`, `./…`, `../…` and bare names such as `README.md`. Jetty reads at most
16 rows or 4 KiB of a line around the pointer, so a plain-text URL or path longer than that is not a link (an OSC 8
link is, however long its text).

If the opener fails to start, a notice says "Couldn't open …" with the reason.

## Which folder a relative path means

A relative path resolves against the folder that was current when its line was printed, not the folder you are in
now. Jetty learns that folder at each prompt from [shell integration](shell-integration.md). Without shell
integration, or for lines printed before the first prompt, it uses the terminal's current folder.

## Remote sessions

Jetty can't see another machine's files, so when a terminal is on another machine, file paths in its output are not
links. URLs still are. A terminal counts as remote when its foreground program is `ssh`, `mosh`, `mosh-client` or
`et`, or when its shell reports a folder on another host (OSC 7). A `file://` link from a remote terminal is not a
link either, even with an empty host, since there the empty host means the other machine.

## What the desktop opener never gets

The desktop opener (`xdg-open`) may run what it's given, so Jetty hands it a file only when the file is plainly a
document:

- a text file goes to it only when it has no execute bit (user, group or other), doesn't start with `#!`, isn't named
  `….desktop`, has no `[Desktop Entry]` line, and the desktop's default app for its type (`xdg-mime query
  filetype`, then `xdg-mime query default`) is the desktop's default app for plain text, so the desktop would open
  it in the text editor anyway. A Python file whose type opens in an interpreter or an IDE is refused; a TOML or
  JSON file whose type opens in the text editor goes. HTML and desktop types are always refused;
- an image, audio or video file goes to it only when the desktop's type for it matches what its bytes are (an
  `image/` type for an image, and so on) and isn't `image/svg+xml`, and it isn't named `….desktop`;
- when `xdg-mime` is missing, fails or takes over 2 seconds, or a type has no default app, nothing goes to the
  desktop opener.

A text file refused this way shows "Jetty won't hand … to the desktop; set [links] editor to open it": an editor
still opens scripts and other text files. Text files on FAT or NTFS mounts have every execute bit set, so they open
only through an editor. Set `[links] editor` (or `$VISUAL`) if your desktop has no text editor Jetty knows.

## Programs see Jetty

Every program Jetty starts gets `TERM_PROGRAM=jetty` and `TERM_PROGRAM_VERSION`, so tools that check can send links.
Jetty doesn't set `FORCE_HYPERLINK`: children inherit it, and tools would then write link escapes into pipes and
files.
