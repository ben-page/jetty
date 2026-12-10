//! Whether a file may go to the desktop opener. A script, a `.desktop` file or an executable is never
//! handed to it: the opener could run it. An editor may still open a text one.

use crate::FileKind;

/// Why a file is not handed to the desktop opener.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DesktopRefusal {
    /// An execute bit (user, group or other) is set.
    Executable,
    /// It starts with `#!`.
    Shebang,
    /// Its name ends in `.desktop`, or its head has a `[Desktop Entry]` line.
    DesktopEntry,
    /// The desktop's own type for it is not one the opener may get: for text, not `text/…`, or
    /// `text/html`, or a script or desktop type; for media, not of the sniffed kind's top type, or
    /// `image/svg+xml`.
    FileType,
    /// The desktop's type for it is unknown (`xdg-mime` missing, failed or too slow): refused, as the
    /// opener goes by that type.
    UnknownType,
}

/// Why a text file with permission bits `mode`, first bytes `head` and file name `file_name` may not go to
/// the desktop opener; `None` when it may. `filetype` is the desktop's type for it (`xdg-mime query
/// filetype`); `None`, unknown, refuses: the opener goes by that type, and `xdg-mime` ships with
/// `xdg-open`.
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
    let Some(t) = filetype.map(|t| t.trim().to_ascii_lowercase()) else {
        return Some(DesktopRefusal::UnknownType);
    };
    let plain = t.starts_with("text/")
        && t != "text/html"
        && !t.contains("script")
        && !t.contains("desktop");
    (!plain).then_some(DesktopRefusal::FileType)
}

/// Why a file whose bytes were sniffed as `kind` (an image, audio or video) and named `file_name` may not go
/// to the desktop opener; `None` when it may. The opener goes by the desktop's own type (`filetype`, from
/// `xdg-mime query filetype`), which can follow the name, so that type must be the sniffed kind's
/// (`image/`, `audio/`, `video/`), and not `image/svg+xml` (it can carry script). An unknown type
/// (`None`) refuses, as does a `.desktop` name. Any other `kind` refuses. No execute-bit check: some file
/// systems (FAT, NTFS) mark every file executable.
#[must_use]
pub fn media_desktop_refusal(
    kind: FileKind,
    file_name: &str,
    filetype: Option<&str>,
) -> Option<DesktopRefusal> {
    if desktop_name(file_name) {
        return Some(DesktopRefusal::DesktopEntry);
    }
    let Some(t) = filetype.map(|t| t.trim().to_ascii_lowercase()) else {
        return Some(DesktopRefusal::UnknownType);
    };
    let top = match kind {
        FileKind::Image => "image/",
        FileKind::Audio => "audio/",
        FileKind::Video => "video/",
        FileKind::Text | FileKind::Folder | FileKind::Other => {
            return Some(DesktopRefusal::FileType);
        }
    };
    let own = t.starts_with(top) && t.len() > top.len() && t != "image/svg+xml";
    (!own).then_some(DesktopRefusal::FileType)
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
            desktop_refusal(0o644, b"", "empty", Some("text/plain")),
            None,
            "empty"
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
    fn an_unknown_type_refuses_text_and_media() {
        assert_eq!(
            desktop_refusal(0o644, PLAIN, "notes.txt", None),
            Some(DesktopRefusal::UnknownType)
        );
        for kind in [FileKind::Image, FileKind::Audio, FileKind::Video] {
            assert_eq!(
                media_desktop_refusal(kind, "a.png", None),
                Some(DesktopRefusal::UnknownType),
                "{kind:?}"
            );
        }
    }

    #[test]
    fn a_media_file_of_its_own_type_may_go_to_the_desktop() {
        for (kind, name, filetype) in [
            (FileKind::Image, "a.png", "image/png"),
            (FileKind::Image, "a.jpg", " IMAGE/JPEG\n"),
            (FileKind::Audio, "song.mp3", "audio/mpeg"),
            (FileKind::Video, "clip.mp4", "video/mp4"),
        ] {
            assert_eq!(
                media_desktop_refusal(kind, name, Some(filetype)),
                None,
                "{name}"
            );
        }
    }

    #[test]
    fn a_media_file_of_another_type_is_refused() {
        for (kind, name, filetype) in [
            // A polyglot: PNG bytes, but the opener would go by the name.
            (FileKind::Image, "x.jar", "application/x-java-archive"),
            (FileKind::Audio, "a.mp4", "video/mp4"),
            (FileKind::Video, "a.png", "image/png"),
            (FileKind::Image, "a.svg", "image/svg+xml"),
            (FileKind::Image, "a.png", "text/html"),
            (FileKind::Image, "a.png", "imagex/png"),
            // Not media at all.
            (FileKind::Text, "a.png", "image/png"),
            (FileKind::Folder, "a.png", "image/png"),
            (FileKind::Other, "a.png", "image/png"),
        ] {
            assert_eq!(
                media_desktop_refusal(kind, name, Some(filetype)),
                Some(DesktopRefusal::FileType),
                "{kind:?} {name} {filetype}"
            );
        }
    }

    #[test]
    fn a_desktop_name_refuses_media() {
        for name in ["x.desktop", "X.DESKTOP"] {
            assert_eq!(
                media_desktop_refusal(FileKind::Image, name, Some("image/png")),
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
                media_desktop_refusal(FileKind::Image, "a.png", Some(filetype)),
                Some(DesktopRefusal::FileType),
                "{filetype}"
            );
        }
    }
}
