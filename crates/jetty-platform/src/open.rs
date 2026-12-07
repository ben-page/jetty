//! Opening a web address with the desktop's handler.

use std::io;
use std::process::{Command, Stdio};

/// Opens `url` with the desktop's handler (`xdg-open`), detached (stdin,
/// stdout and stderr null), reaping it on a thread so it never lingers as a
/// zombie. Only `https://` URLs are accepted.
///
/// # Errors
/// `InvalidInput` for any other scheme; the spawn error if `xdg-open` cannot
/// start.
pub fn open_url(url: &str) -> io::Result<()> {
    check_https(url)?;
    let mut child = Command::new("xdg-open")
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    std::thread::Builder::new()
        .name("open-url-reaper".to_owned())
        .spawn(move || {
            // Only reaping: the handler's exit status means nothing to us.
            let _ = child.wait();
        })?;
    Ok(())
}

/// Refuses anything but an `https://` URL with something after the scheme.
fn check_https(url: &str) -> io::Result<()> {
    match url.strip_prefix("https://") {
        Some(rest) if !rest.is_empty() => Ok(()),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("only https:// addresses can be opened, not {url:?}"),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_url_refuses_non_https() {
        for url in [
            "file:///etc/passwd",
            "javascript:x",
            "http://example.org",
            "https://",
            "",
        ] {
            let err = open_url(url).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::InvalidInput, "{url}");
        }
        assert!(check_https("https://example.org/a").is_ok());
    }
}
