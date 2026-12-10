//! A missing `git`: no context, a recheck after `GIT_RECHECK`, and one `info`
//! line per provider. Alone in its test binary because it captures `tracing`
//! output, and tracing caches callsite interest process-wide: another test
//! hitting the same callsite at the same time without a subscriber can hide
//! the line.
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

mod common;

use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::{FakeClock, canon, config, install_script, line_count};
use jetty_context::GitProvider;
use jetty_core::{ContextProvider, ContextRetry};

/// A `tracing` writer that appends to a shared buffer.
#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl Write for Captured {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn missing_git_gives_no_context_and_is_rechecked_later() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("r");
    std::fs::create_dir_all(&root).unwrap();
    let root = canon(&root);
    let program = tmp.path().join("no-such-git");
    let count = tmp.path().join("count");
    let clock = FakeClock::new();
    let logs = Captured::default();
    let writer = logs.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::INFO)
        .with_writer(move || writer.clone())
        .finish();
    tracing::subscriber::with_default(subscriber, || {
        let mut p = GitProvider::with_config(config(&program, &clock));
        let unknown = |ms| {
            Err(ContextRetry {
                after: Duration::from_millis(ms),
            })
        };
        assert_eq!(p.resolve(&root), unknown(60_000));
        // Still missing when rechecked: still unknown, and no second log line.
        clock.set_ms(60_000);
        assert_eq!(p.resolve(&root), unknown(60_000));
        // Installed now, but not tried again until the next recheck.
        install_script(
            &program,
            &format!("echo x >> '{}'\nexit 128", count.display()),
        );
        clock.set_ms(119_999);
        assert_eq!(p.resolve(&root), unknown(1));
        assert_eq!(line_count(&count), 0);
        clock.set_ms(120_000);
        assert_eq!(p.resolve(&root), Ok(None));
        assert_eq!(line_count(&count), 1);
    });
    let text = String::from_utf8(logs.0.lock().unwrap().clone()).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 1, "{text}");
    assert!(lines[0].contains("INFO"), "{text}");
}
