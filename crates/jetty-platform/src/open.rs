//! Opening things with the desktop: web addresses, files and folders through `xdg-open`, detached programs, and
//! the desktop's default app for a file type.
//!
//! Nothing here goes through a shell: every program is spawned with its arguments as separate argv elements.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::paths::home_dir;

/// What the UI asks of the desktop. A trait so the UI spawns no process itself and tests record calls.
pub trait Desktop: Send + Sync {
    /// Opens an `http://` or `https://` address in the desktop's browser.
    ///
    /// # Errors
    /// `InvalidInput` for any other scheme; the spawn error if the opener cannot start.
    fn open_url(&self, url: &str) -> io::Result<()>;

    /// Opens a file or folder with the desktop's handler for it (`xdg-open`, the path as one argument).
    ///
    /// # Errors
    /// `InvalidInput` for a path that is not absolute; the spawn error if the opener cannot start.
    fn open_path(&self, path: &Path) -> io::Result<()>;

    /// Spawns `argv` (program first) detached, with no shell, and reaps it on a thread.
    ///
    /// # Errors
    /// `InvalidInput` for an empty `argv`; the spawn error if the program cannot start.
    fn spawn_detached(&self, argv: &[String]) -> io::Result<()>;

    /// The desktop's default app for `mime` (`xdg-mime query default`), with its desktop file's `Name`; `None`
    /// when there is none, the tools are missing or take over 2 s, or `mime` is not a plain `type/subtype`.
    fn default_app(&self, mime: &str) -> Option<DesktopApp>;

    /// The desktop's MIME type for the file at `path` (`xdg-mime query filetype`, the path as one argument),
    /// lowercased; `None` for a path that is not absolute, when the tools are missing, fail or take over
    /// 2 s, or when the answer is not a plain `type/subtype`.
    fn file_type(&self, path: &Path) -> Option<String>;
}

/// A desktop application.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopApp {
    /// The desktop file's id, `org.kde.kate.desktop`.
    pub id: String,
    /// Its `Name`, `Kate`.
    pub name: String,
}

/// The freedesktop implementation of [`Desktop`].
#[derive(Debug, Clone, Copy, Default)]
pub struct XdgDesktop;

impl Desktop for XdgDesktop {
    fn open_url(&self, url: &str) -> io::Result<()> {
        check_web_url(url)?;
        spawn_reaped(Command::new("xdg-open").arg(url), "open-url-reaper")
    }

    fn open_path(&self, path: &Path) -> io::Result<()> {
        // An absolute path cannot be read as an option by the opener.
        if !path.is_absolute() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "only an absolute path can be opened",
            ));
        }
        spawn_reaped(Command::new("xdg-open").arg(path), "open-path-reaper")
    }

    fn spawn_detached(&self, argv: &[String]) -> io::Result<()> {
        let Some((exe, rest)) = argv.split_first() else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "no program to run",
            ));
        };
        spawn_reaped(Command::new(exe).args(rest), "spawn-reaper")
    }

    fn default_app(&self, mime: &str) -> Option<DesktopApp> {
        if !is_plain_mime(mime) {
            return None;
        }
        let out = bounded_stdout(
            Command::new("xdg-mime").args(["query", "default", mime]),
            XDG_MIME_TIMEOUT,
        )?;
        let id = String::from_utf8(out).ok()?.trim().to_owned();
        if !is_desktop_id(&id) {
            return None;
        }
        let name = applications_dirs(
            std::env::var_os("XDG_DATA_HOME"),
            std::env::var_os("XDG_DATA_DIRS"),
            home_dir(),
        )
        .into_iter()
        .find_map(|dir| {
            let text = std::fs::read_to_string(dir.join(&id)).ok()?;
            desktop_entry_name(&text)
        })?;
        Some(DesktopApp { id, name })
    }

    fn file_type(&self, path: &Path) -> Option<String> {
        // An absolute path cannot be read as an option by xdg-mime.
        if !path.is_absolute() {
            return None;
        }
        let out = bounded_stdout(
            Command::new("xdg-mime")
                .args(["query", "filetype"])
                .arg(path),
            XDG_MIME_TIMEOUT,
        )?;
        filetype_answer(&out)
    }
}

/// How long an `xdg-mime` query may take before it is killed and counts as no answer: a hung one must not
/// hold up the link worker and every job behind it.
const XDG_MIME_TIMEOUT: Duration = Duration::from_secs(2);

/// `command`'s standard output when it exits successfully within `deadline`; `None` when it cannot start,
/// fails, or is still running at the deadline (then it is killed and reaped).
///
/// The output is read once the child exits: the answers asked for are one short line, far below a pipe's
/// buffer. A child that writes more blocks on the full pipe and is killed at the deadline.
fn bounded_stdout(command: &mut Command, deadline: Duration) -> Option<Vec<u8>> {
    use std::io::Read;
    /// How often the child is checked on.
    const POLL: Duration = Duration::from_millis(5);
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() < deadline => std::thread::sleep(POLL),
            // Still running at the deadline, or it cannot be waited on: stop it and reap it.
            Ok(None) | Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    if !status.success() {
        return None;
    }
    let mut out = Vec::new();
    child.stdout.take()?.read_to_end(&mut out).ok()?;
    Some(out)
}

/// Spawns `command` with stdio null and reaps it on a named thread so it never lingers as a zombie.
fn spawn_reaped(command: &mut Command, thread: &str) -> io::Result<()> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    std::thread::Builder::new()
        .name(thread.to_owned())
        .spawn(move || {
            // Only reaping: the handler's exit status means nothing to us.
            let _ = child.wait();
        })?;
    Ok(())
}

/// Refuses anything but an `http://` or `https://` URL with something after the scheme.
fn check_web_url(url: &str) -> io::Result<()> {
    // URI schemes are case-insensitive (RFC 3986 section 3.1).
    let rest = [("https://", 8), ("http://", 7)]
        .iter()
        .find_map(|&(prefix, n)| {
            url.get(..n)
                .filter(|head| head.eq_ignore_ascii_case(prefix))
                .map(|_| &url[n..])
        });
    match rest {
        Some(rest) if !rest.is_empty() => Ok(()),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("only http:// and https:// addresses can be opened, not {url:?}"),
        )),
    }
}

/// `xdg-mime query filetype`'s output as a MIME type: trimmed and lowercased, `None` unless plain.
fn filetype_answer(stdout: &[u8]) -> Option<String> {
    let answer = std::str::from_utf8(stdout)
        .ok()?
        .trim()
        .to_ascii_lowercase();
    is_plain_mime(&answer).then_some(answer)
}

/// `type/subtype` of letters, digits and `. + -` (no leading `-`), nothing else.
fn is_plain_mime(mime: &str) -> bool {
    let part = |p: &str| {
        !p.is_empty()
            && !p.starts_with('-')
            && p.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '+' | '-'))
    };
    mime.split_once('/')
        .is_some_and(|(t, s)| part(t) && part(s))
}

/// A desktop file id is one file name: no separators, no `..`.
fn is_desktop_id(id: &str) -> bool {
    id.ends_with(".desktop")
        && !id.contains('/')
        && !id.starts_with('.')
        && id.chars().all(|c| !c.is_control())
}

/// The `applications` directories to search, in order: `$XDG_DATA_HOME` (default `~/.local/share`), then each of
/// `$XDG_DATA_DIRS` (default `/usr/local/share:/usr/share`).
fn applications_dirs(
    data_home: Option<OsString>,
    data_dirs: Option<OsString>,
    home: Option<PathBuf>,
) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    match data_home.filter(|d| !d.is_empty()) {
        Some(d) => dirs.push(PathBuf::from(d)),
        None => dirs.extend(home.map(|h| h.join(".local/share"))),
    }
    let data_dirs = data_dirs
        .filter(|d| !d.is_empty())
        .unwrap_or_else(|| OsString::from("/usr/local/share:/usr/share"));
    dirs.extend(std::env::split_paths(&data_dirs));
    dirs.into_iter()
        .filter(|d| d.is_absolute())
        .map(|d| d.join("applications"))
        .collect()
}

/// The unlocalised `Name=` of the `[Desktop Entry]` group in a desktop file's text; the first one wins.
fn desktop_entry_name(text: &str) -> Option<String> {
    let mut in_entry = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
        } else if in_entry && let Some(name) = line.strip_prefix("Name=") {
            let name = name.trim();
            return (!name.is_empty()).then(|| name.to_owned());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_url_refuses_other_schemes() {
        let desktop = XdgDesktop;
        for url in [
            "file:///etc/passwd",
            "javascript:x",
            "ftp://example.org",
            " https://example.org",
            "Javascript:x",
            "https://",
            "http://",
            "",
        ] {
            let err = desktop.open_url(url).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::InvalidInput, "{url}");
        }
        assert!(check_web_url("https://example.org/a").is_ok());
        assert!(check_web_url("http://example.org/a").is_ok());
        for url in ["HTTPS://example.org", "Http://x", "hTtPs://x/y"] {
            assert!(check_web_url(url).is_ok(), "{url}");
        }
    }

    #[test]
    fn open_path_refuses_a_relative_path() {
        let err = XdgDesktop.open_path(Path::new("-x")).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    }

    #[test]
    fn file_type_refuses_a_relative_path() {
        // `-x` would be an option to xdg-mime: refused before anything runs.
        assert_eq!(XdgDesktop.file_type(Path::new("-x")), None);
        // The crate's own manifest is there (tests run in the crate's folder), yet relative.
        assert_eq!(XdgDesktop.file_type(Path::new("Cargo.toml")), None);
    }

    #[test]
    fn file_type_answers_are_plain_mime_types() {
        assert_eq!(
            filetype_answer(b"text/plain\n").as_deref(),
            Some("text/plain")
        );
        assert_eq!(
            filetype_answer(b"Text/X-ShellScript\n").as_deref(),
            Some("text/x-shellscript")
        );
        for bad in [&b""[..], b"text/plain; charset=x\n", b"\xff/x", b"a/b c"] {
            assert_eq!(filetype_answer(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn a_slow_command_is_cut_off_at_the_deadline() {
        let started = Instant::now();
        assert_eq!(
            bounded_stdout(Command::new("sleep").arg("5"), XDG_MIME_TIMEOUT),
            None
        );
        assert!(
            started.elapsed() < XDG_MIME_TIMEOUT + Duration::from_millis(1500),
            "{:?}",
            started.elapsed()
        );
    }

    #[test]
    fn a_quick_command_answers() {
        assert_eq!(
            bounded_stdout(
                Command::new("printf").arg("text/plain\\n"),
                XDG_MIME_TIMEOUT
            )
            .as_deref(),
            Some(&b"text/plain\n"[..])
        );
        assert_eq!(
            bounded_stdout(&mut Command::new("false"), XDG_MIME_TIMEOUT),
            None
        );
        assert_eq!(
            bounded_stdout(&mut Command::new("/nonexistent/jetty-x"), XDG_MIME_TIMEOUT),
            None
        );
    }

    #[test]
    fn spawn_detached_refuses_no_program() {
        let err = XdgDesktop.spawn_detached(&[]).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    }

    #[test]
    fn default_app_refuses_a_bad_mime_type() {
        for mime in [
            "",
            "text",
            "text/",
            "/plain",
            "-h/x",
            "a/b c",
            "a/b\n",
            "a/b/c",
            "text/plain; rm",
        ] {
            assert_eq!(XdgDesktop.default_app(mime), None, "{mime:?}");
        }
        assert!(is_plain_mime("text/plain"));
        assert!(is_plain_mime("image/svg+xml"));
        assert!(is_plain_mime("application/vnd.ms-excel"));
    }

    #[test]
    fn desktop_ids_are_one_file_name() {
        assert!(is_desktop_id("org.kde.kate.desktop"));
        for id in ["", "kate", "../x.desktop", "a/b.desktop", ".hidden.desktop"] {
            assert!(!is_desktop_id(id), "{id:?}");
        }
    }

    #[test]
    fn the_name_comes_from_the_desktop_entry_group() {
        let text = "[Desktop Entry]\nType=Application\nName[de]=Kate DE\nName=Kate\nName=Other\n\
                    \n[Desktop Action new]\nName=New Window\n";
        assert_eq!(desktop_entry_name(text).as_deref(), Some("Kate"));
    }

    #[test]
    fn a_name_in_another_group_does_not_count() {
        let text = "[Desktop Action x]\nName=Nope\n[Desktop Entry]\nExec=x\n";
        assert_eq!(desktop_entry_name(text), None);
        assert_eq!(desktop_entry_name(""), None);
        assert_eq!(desktop_entry_name("[Desktop Entry]\nName=\n"), None);
    }

    #[test]
    fn name_values_keep_inner_spaces() {
        let text = "# c\n[Desktop Entry]\nName = Text Editor \n";
        // `Name =` with spaces around the equals is not the key `Name=`; the strict form is what desktops write.
        assert_eq!(desktop_entry_name(text), None);
        assert_eq!(
            desktop_entry_name("[Desktop Entry]\nName= Text Editor \n").as_deref(),
            Some("Text Editor")
        );
    }

    #[test]
    fn applications_dirs_follow_the_xdg_defaults() {
        let home = Some(PathBuf::from("/home/u"));
        assert_eq!(
            applications_dirs(None, None, home.clone()),
            [
                "/home/u/.local/share/applications",
                "/usr/local/share/applications",
                "/usr/share/applications"
            ]
            .map(PathBuf::from)
        );
        assert_eq!(
            applications_dirs(Some("/d".into()), Some("/a:rel:/b".into()), home),
            ["/d/applications", "/a/applications", "/b/applications"].map(PathBuf::from)
        );
    }
}
