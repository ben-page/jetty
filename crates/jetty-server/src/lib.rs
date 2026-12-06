//! Jetty server orchestration: wires the model (`jetty-core`), terminals
//! (`jetty-pty`, `jetty-term`), the wire protocol and the platform socket
//! into a running server.
//!
//! Threads (ADR "server threading: no async runtime"):
//! - **accept**: accepts connections; one short-lived **handshake** thread
//!   per connection (peer check, 2 s `Hello` timeout).
//! - per client, a **reader** (decode, validate, forward) and a **session**
//!   thread (feedback-paced pushes and every socket write for that client).
//! - one **router** thread that owns the [`jetty_core::Model`] and the
//!   terminal handles.
//!
//! This crate holds no OS-specific code (that is `jetty-platform`) and does no
//! construction of concrete adapters: [`ServerConfig`] receives them from the
//! composition root (`apps/server`).
#![forbid(unsafe_code)]

mod client;
mod damage;
mod error;
mod listener;
mod router;
mod session;
mod view;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Instant;

use crossbeam_channel::unbounded;
use jetty_core::SessionStore;
use jetty_platform::{Listener, shutdown_listener};
use jetty_pty::TerminalSpawner;

pub use error::ServerError;

use crate::damage::DamageMap;
use crate::router::Router;

/// What the server needs from its composition root.
pub struct ServerConfig {
    /// Program and arguments started in every new terminal (see
    /// [`shell_choice`]).
    pub shell: Vec<String>,
    /// Tried in order when `shell` cannot be started; the first that starts
    /// replaces `shell` for the rest of the server's life, and every client is
    /// told (a `Notice` naming the `shell` setting).
    pub fallback_shells: Vec<Vec<String>>,
    /// Scrollback lines kept per terminal.
    pub scrollback: usize,
    /// Where Recently closed is persisted.
    pub store: Box<dyn SessionStore + Send>,
    /// Starts terminals.
    pub spawner: Arc<dyn TerminalSpawner>,
}

/// The shell to start and its fallbacks: the `shell` setting if set (and not
/// empty), then `$SHELL` (`env_shell`), then `/bin/sh`, without repeats.
/// Returns `(shell, fallback_shells)` for [`ServerConfig`].
#[must_use]
pub fn shell_choice(
    configured: Option<Vec<String>>,
    env_shell: Option<String>,
) -> (Vec<String>, Vec<Vec<String>>) {
    let mut all: Vec<Vec<String>> = Vec::new();
    let candidates = [
        configured.filter(|s| !s.is_empty()),
        env_shell.filter(|s| !s.is_empty()).map(|s| vec![s]),
        Some(vec!["/bin/sh".to_owned()]),
    ];
    for c in candidates.into_iter().flatten() {
        if !all.contains(&c) {
            all.push(c);
        }
    }
    let mut all = all.into_iter();
    let shell = all.next().unwrap_or_else(|| vec!["/bin/sh".to_owned()]);
    (shell, all.collect())
}

/// Serves clients on `listener` until the model says the server may exit (no
/// live terminals and no clients, after at least one client attached). On
/// return the accept loop has stopped and the listener is dropped (removing
/// its socket file); remaining terminals have been told to end.
///
/// # Errors
/// [`ServerError::Thread`] if the accept or router thread cannot start;
/// [`ServerError::RouterPanicked`] if the router panics.
pub fn run(listener: Listener, cfg: ServerConfig) -> Result<(), ServerError> {
    let epoch = Instant::now();
    let (tx, rx) = unbounded();
    let listener = Arc::new(listener);
    let stop = Arc::new(AtomicBool::new(false));
    let accept_thread = thread::Builder::new()
        .name("jetty-accept".into())
        .spawn({
            let listener = Arc::clone(&listener);
            let stop = Arc::clone(&stop);
            let tx = tx.clone();
            move || listener::accept_loop(&listener, &tx, &stop, epoch)
        })
        .map_err(|source| ServerError::Thread {
            what: "accept",
            source,
        })?;
    let state = Router::new(cfg, rx, tx, Arc::new(DamageMap::default()));
    let outcome = thread::Builder::new()
        .name("jetty-router".into())
        .spawn(move || state.run())
        .map_err(|source| ServerError::Thread {
            what: "router",
            source,
        })
        .and_then(|h| h.join().map_err(|_| ServerError::RouterPanicked));

    stop.store(true, Ordering::Release);
    if let Err(e) = shutdown_listener(&listener) {
        tracing::warn!(error = %e, "could not stop the accept loop");
    }
    if accept_thread.join().is_err() {
        tracing::error!("the accept thread panicked");
    }
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &[&str]) -> Vec<String> {
        s.iter().map(|x| (*x).to_owned()).collect()
    }

    #[test]
    fn shell_choice_prefers_the_setting_then_env_then_sh() {
        let (shell, rest) = shell_choice(Some(v(&["fish", "-l"])), Some("/bin/bash".into()));
        assert_eq!(shell, v(&["fish", "-l"]));
        assert_eq!(rest, vec![v(&["/bin/bash"]), v(&["/bin/sh"])]);

        let (shell, rest) = shell_choice(None, Some("/bin/bash".into()));
        assert_eq!(shell, v(&["/bin/bash"]));
        assert_eq!(rest, vec![v(&["/bin/sh"])]);

        let (shell, rest) = shell_choice(Some(Vec::new()), Some(String::new()));
        assert_eq!(shell, v(&["/bin/sh"]));
        assert_eq!(rest, Vec::<Vec<String>>::new());

        // No repeats.
        let (shell, rest) = shell_choice(Some(v(&["/bin/sh"])), Some("/bin/sh".into()));
        assert_eq!(shell, v(&["/bin/sh"]));
        assert_eq!(rest, Vec::<Vec<String>>::new());
    }
}
