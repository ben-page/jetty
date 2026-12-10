//! Whether a file may go to the desktop opener. A script, a `.desktop` file or an executable is never
//! handed to it: the opener could run it. An editor may still open a text one.

/// Why a text file is not handed to the desktop opener.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DesktopRefusal {
    /// An execute bit (user, group or other) is set.
    Executable,
    /// It starts with `#!`.
    Shebang,
    /// Its name ends in `.desktop`, or its head has a `[Desktop Entry]` line.
    DesktopEntry,
    /// The desktop's own type for it is not plain text: not `text/…`, or `text/html`, or a script or
    /// desktop type.
    FileType,
}

/// Why a text file with permission bits `mode`, first bytes `head` and file name `file_name` may not go to
/// the desktop opener; `None` when it may. `filetype` is the desktop's type for it (`xdg-mime query
/// filetype`), `None` when that is unknown; the other checks then decide.
#[must_use]
pub fn desktop_refusal(
    mode: u32,
    head: &[u8],
    file_name: &str,
    filetype: Option<&str>,
) -> Option<DesktopRefusal> {
    if mode & 0o111 != 0 {
        return Some(DesktopRefusal::Executable);
    }
    if head.starts_with(b"#!") {
        return Some(DesktopRefusal::Shebang);
    }
    let desktop_name = desktop_name(file_name);
    let entry_line = head
        .split(|&b| b == b'\n')
        .any(|line| line.trim_ascii() == b"[Desktop Entry]");
    if desktop_name || entry_line {
        return Some(DesktopRefusal::DesktopEntry);
    }
    match filetype.map(|t| t.trim().to_ascii_lowercase()) {
        Some(t)
            if !t.starts_with("text/")
                || t == "text/html"
                || t.contains("script")
                || t.contains("desktop") =>
        {
            Some(DesktopRefusal::FileType)
        }
        _ => None,
    }
}

/// Why an image, audio or video file named `file_name` may not go to the desktop opener; `None` when it
/// may. Its bytes were sniffed as media, but the opener goes by the desktop's own type (`filetype`, from
/// `xdg-mime query filetype`, `None` when unknown), which can follow the name. No execute-bit check: some
/// file systems (FAT, NTFS) mark every file executable.
#[must_use]
pub fn media_desktop_refusal(file_name: &str, filetype: Option<&str>) -> Option<DesktopRefusal> {
    if desktop_name(file_name) {
        return Some(DesktopRefusal::DesktopEntry);
    }
    let runnable = |t: &str| {
        ["desktop", "script", "executable", "x-sharedlib"]
            .iter()
            .any(|word| t.contains(word))
    };
    filetype
        .map(|t| t.trim().to_ascii_lowercase())
        .filter(|t| runnable(t))
        .map(|_| DesktopRefusal::FileType)
}

/// Whether `file_name` ends in `.desktop`, in any case.
fn desktop_name(file_name: &str) -> bool {
    file_name
        .len()
        .checked_sub(".desktop".len())
        .and_then(|at| file_name.get(at..))
        .is_some_and(|end| end.eq_ignore_ascii_case(".desktop"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAIN: &[u8] = b"hello\n";

    #[test]
    fn plain_text_may_go_to_the_desktop() {
        assert_eq!(
            desktop_refusal(0o644, PLAIN, "notes.txt", Some("text/plain")),
            None
        );
        assert_eq!(
            desktop_refusal(0o600, PLAIN, "a.rs", Some("text/rust")),
            None
        );
        assert_eq!(
            desktop_refusal(0o644, b"", "empty", None),
            None,
            "no xdg-mime"
        );
        assert_eq!(
            desktop_refusal(0o644, b"a #! later\n", "a.md", Some("text/markdown")),
            None
        );
    }

    #[test]
    fn any_execute_bit_refuses() {
        for mode in [0o744, 0o654, 0o645, 0o100_755] {
            assert_eq!(
                desktop_refusal(mode, PLAIN, "notes.txt", Some("text/plain")),
                Some(DesktopRefusal::Executable),
                "{mode:o}"
            );
        }
    }

    #[test]
    fn a_shebang_refuses() {
        assert_eq!(
            desktop_refusal(
                0o644,
                b"#!/bin/sh\necho hi\n",
                "notes.txt",
                Some("text/plain")
            ),
            Some(DesktopRefusal::Shebang)
        );
    }

    #[test]
    fn a_desktop_entry_refuses() {
        for name in ["x.desktop", "X.DESKTOP", "a.Desktop"] {
            assert_eq!(
                desktop_refusal(0o644, PLAIN, name, None),
                Some(DesktopRefusal::DesktopEntry),
                "{name}"
            );
        }
        for head in [
            &b"[Desktop Entry]\nExec=x\n"[..],
            b"# c\r\n  [Desktop Entry] \r\nExec=x\r\n",
        ] {
            assert_eq!(
                desktop_refusal(0o644, head, "a.txt", Some("text/plain")),
                Some(DesktopRefusal::DesktopEntry)
            );
        }
        assert_eq!(
            desktop_refusal(
                0o644,
                b"see [Desktop Entry] docs\n",
                "a.txt",
                Some("text/plain")
            ),
            None,
            "only a line of its own"
        );
    }

    #[test]
    fn the_desktops_type_must_be_plain_text() {
        for filetype in [
            "text/html",
            "text/x-shellscript",
            "TEXT/X-PYTHON-SCRIPT",
            "application/x-desktop",
            "text/x-desktop",
            "application/javascript",
            "application/octet-stream",
            "",
        ] {
            assert_eq!(
                desktop_refusal(0o644, PLAIN, "notes.txt", Some(filetype)),
                Some(DesktopRefusal::FileType),
                "{filetype:?}"
            );
        }
        assert_eq!(
            desktop_refusal(0o644, PLAIN, "notes.txt", Some(" text/plain\n")),
            None,
            "trimmed"
        );
    }

    #[test]
    fn a_media_file_may_go_to_the_desktop() {
        assert_eq!(media_desktop_refusal("a.png", Some("image/png")), None);
        assert_eq!(media_desktop_refusal("a.ogg", None), None, "no xdg-mime");
        assert_eq!(
            media_desktop_refusal("song.mp3", Some("audio/mpeg")),
            None,
            "an execute bit is no reason"
        );
    }

    #[test]
    fn a_desktop_name_refuses_media() {
        for name in ["x.desktop", "X.DESKTOP"] {
            assert_eq!(
                media_desktop_refusal(name, Some("image/png")),
                Some(DesktopRefusal::DesktopEntry),
                "{name}"
            );
        }
    }

    #[test]
    fn a_runnable_type_refuses_media() {
        for filetype in [
            "application/x-desktop",
            "application/x-shellscript",
            "text/x-python-script",
            "application/x-executable",
            "application/x-pie-executable",
            "application/x-sharedlib",
            "Application/X-SharedLib",
        ] {
            assert_eq!(
                media_desktop_refusal("a.png", Some(filetype)),
                Some(DesktopRefusal::FileType),
                "{filetype}"
            );
        }
    }
}
