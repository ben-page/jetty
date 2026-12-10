//! Whether a file may go to the desktop opener. A script, a `.desktop` file or an executable is never
//! handed to it: the opener could run it. A text file goes only when the desktop would open it in its
//! text app anyway. An editor may still open a text one.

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
    /// The desktop's own type for it is not one the opener may get: for text, a type whose default
    /// app is not the default `text/plain` app, or `text/html`, or a desktop type; for media, not of the
    /// sniffed kind's top type, or `image/svg+xml`.
    FileType,
    /// The desktop's type for it, or for text that type's or `text/plain`'s default app, is unknown
    /// (`xdg-mime` missing, failed or too slow): refused, as the opener goes by them.
    UnknownType,
}

/// Why a text file with permission bits `mode`, first bytes `head` and file name `file_name` may not go to
/// the desktop opener; `None` when it may.
///
/// `filetype` is the desktop's type for it (`xdg-mime query filetype`), `filetype_app` that type's default
/// app's id and `text_app` the default `text/plain` app's id (`xdg-mime query default`). The opener goes by
/// the type's default app, so the file may go only when that app is the text app: the desktop would open it
/// as text anyway, whatever the type's top type. `text/html` (a browser) and desktop types refuse even then.
/// Any of the three unknown refuses (fail closed; `xdg-mime` ships with `xdg-open`).
#[must_use]
pub fn desktop_refusal(
    mode: u32,
    head: &[u8],
    file_name: &str,
    filetype: Option<&str>,
    filetype_app: Option<&str>,
    text_app: Option<&str>,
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
    if t.is_empty() || t == "text/html" || t.contains("desktop") {
        return Some(DesktopRefusal::FileType);
    }
    let (Some(own), Some(text)) = (filetype_app, text_app) else {
        return Some(DesktopRefusal::UnknownType);
    };
    (own != text).then_some(DesktopRefusal::FileType)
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
    /// The desktop's default `text/plain` app, also the default for the file's own type.
    const TEXT_APP: Option<&str> = Some("org.kde.kate.desktop");

    #[test]
    fn plain_text_may_go_to_the_desktop() {
        assert_eq!(
            desktop_refusal(
                0o644,
                PLAIN,
                "notes.txt",
                Some("text/plain"),
                TEXT_APP,
                TEXT_APP
            ),
            None
        );
        assert_eq!(
            desktop_refusal(0o600, PLAIN, "a.rs", Some("text/rust"), TEXT_APP, TEXT_APP),
            None
        );
        assert_eq!(
            desktop_refusal(0o644, b"", "empty", Some("text/plain"), TEXT_APP, TEXT_APP),
            None,
            "empty"
        );
        assert_eq!(
            desktop_refusal(
                0o644,
                b"a #! later\n",
                "a.md",
                Some("text/markdown"),
                TEXT_APP,
                TEXT_APP
            ),
            None
        );
    }

    #[test]
    fn any_execute_bit_refuses() {
        for mode in [0o744, 0o654, 0o645, 0o100_755] {
            assert_eq!(
                desktop_refusal(
                    mode,
                    PLAIN,
                    "notes.txt",
                    Some("text/plain"),
                    TEXT_APP,
                    TEXT_APP
                ),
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
                Some("text/plain"),
                TEXT_APP,
                TEXT_APP
            ),
            Some(DesktopRefusal::Shebang)
        );
    }

    #[test]
    fn a_desktop_entry_refuses() {
        for name in ["x.desktop", "X.DESKTOP", "a.Desktop"] {
            assert_eq!(
                desktop_refusal(0o644, PLAIN, name, None, TEXT_APP, TEXT_APP),
                Some(DesktopRefusal::DesktopEntry),
                "{name}"
            );
        }
        for head in [
            &b"[Desktop Entry]\nExec=x\n"[..],
            b"# c\r\n  [Desktop Entry] \r\nExec=x\r\n",
        ] {
            assert_eq!(
                desktop_refusal(0o644, head, "a.txt", Some("text/plain"), TEXT_APP, TEXT_APP),
                Some(DesktopRefusal::DesktopEntry)
            );
        }
        assert_eq!(
            desktop_refusal(
                0o644,
                b"see [Desktop Entry] docs\n",
                "a.txt",
                Some("text/plain"),
                TEXT_APP,
                TEXT_APP
            ),
            None,
            "only a line of its own"
        );
    }

    #[test]
    fn html_and_desktop_types_refuse_even_in_the_text_app() {
        for filetype in ["text/html", "application/x-desktop", "text/x-desktop", ""] {
            assert_eq!(
                desktop_refusal(
                    0o644,
                    PLAIN,
                    "notes.txt",
                    Some(filetype),
                    TEXT_APP,
                    TEXT_APP
                ),
                Some(DesktopRefusal::FileType),
                "{filetype:?}"
            );
        }
        assert_eq!(
            desktop_refusal(
                0o644,
                PLAIN,
                "notes.txt",
                Some(" text/plain\n"),
                TEXT_APP,
                TEXT_APP
            ),
            None,
            "trimmed"
        );
    }

    #[test]
    fn a_text_file_goes_to_the_desktop_only_when_its_type_opens_in_the_text_app() {
        let python = Some("org.python.idle.desktop");
        for (filetype, filetype_app, text_app, want) in [
            // Its type's default is another app (an interpreter, an IDE): the desktop could run it.
            (
                "text/x-python",
                python,
                TEXT_APP,
                Some(DesktopRefusal::FileType),
            ),
            (
                "text/tcl",
                Some("wish.desktop"),
                TEXT_APP,
                Some(DesktopRefusal::FileType),
            ),
            // Its type's default is the text app, whatever the top type.
            ("application/toml", TEXT_APP, TEXT_APP, None),
            ("application/json", TEXT_APP, TEXT_APP, None),
            ("text/x-python", TEXT_APP, TEXT_APP, None),
            // Either default unknown: refused.
            (
                "text/plain",
                None,
                TEXT_APP,
                Some(DesktopRefusal::UnknownType),
            ),
            (
                "text/plain",
                TEXT_APP,
                None,
                Some(DesktopRefusal::UnknownType),
            ),
            ("text/plain", None, None, Some(DesktopRefusal::UnknownType)),
            // HTML opens in a browser even when its default is the text app.
            (
                "text/html",
                TEXT_APP,
                TEXT_APP,
                Some(DesktopRefusal::FileType),
            ),
        ] {
            assert_eq!(
                desktop_refusal(0o644, PLAIN, "a", Some(filetype), filetype_app, text_app),
                want,
                "{filetype} {filetype_app:?} {text_app:?}"
            );
        }
    }

    #[test]
    fn an_unknown_type_refuses_text_and_media() {
        assert_eq!(
            desktop_refusal(0o644, PLAIN, "notes.txt", None, TEXT_APP, TEXT_APP),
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
