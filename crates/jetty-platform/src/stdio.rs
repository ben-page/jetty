//! The process's standard output and error streams.

use std::io;
use std::os::fd::AsFd;

/// Points the process's stdout and stderr (file descriptors 1 and 2) at `file`, so later
/// writes to either, including the panic hook's and inherited by children spawned afterwards,
/// go there. Each is replaced atomically; writes already under way finish where they began.
///
/// # Errors
/// `dup2` fails for either stream. Stdout is moved first: if only stderr fails, stdout stays
/// moved.
pub fn redirect_stdout_stderr(file: impl AsFd) -> io::Result<()> {
    rustix::stdio::dup2_stdout(&file)?;
    rustix::stdio::dup2_stderr(&file)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;
    use std::process::{Command, Stdio};

    /// Set in the child run of [`both_streams_go_to_the_file`] to the file it redirects to.
    const CHILD: &str = "JETTY_PLATFORM_REDIRECT_CHILD";

    #[test]
    fn both_streams_go_to_the_file() {
        if let Some(path) = std::env::var_os(CHILD) {
            // The child: redirect, then write to each stream's descriptor (not through the
            // test harness's captured `println!`).
            let file = std::fs::OpenOptions::new().append(true).open(path).unwrap();
            redirect_stdout_stderr(&file).unwrap();
            io::stdout().write_all(b"to stdout\n").unwrap();
            io::stdout().flush().unwrap();
            io::stderr().write_all(b"to stderr\n").unwrap();
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.log");
        std::fs::write(&path, b"").unwrap();
        let out = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "stdio::tests::both_streams_go_to_the_file",
                "--nocapture",
            ])
            .env(CHILD, &path)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        // Read first: a child that panics after the redirect leaves its message in the file.
        let written = std::fs::read_to_string(&path).unwrap();
        assert!(out.status.success(), "child failed: {written:?} / {out:?}");
        assert!(written.contains("to stdout\n"), "{written:?} / {out:?}");
        assert!(written.contains("to stderr\n"), "{written:?} / {out:?}");
        let leaked = String::from_utf8_lossy(&out.stderr);
        assert!(!leaked.contains("to stderr"), "{leaked:?}");
    }
}
