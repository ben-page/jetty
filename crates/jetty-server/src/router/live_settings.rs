//! Settings that change while the server runs (D9): the router's side of `ServerConfig::live`.
//!
//! The router applies only the newest pending value. `status` replaces every engine's thresholds
//! (deadlines are computed from them on each tick, so running timers follow at once); the rest is
//! what terminals started later get, so a running terminal keeps what it started with.

use std::time::Instant;

use super::Router;
use crate::LiveSettings;

impl Router {
    /// Applies `first`, or a newer value already pending behind it.
    pub(super) fn apply_live(&mut self, first: LiveSettings) {
        let s = self.live.try_iter().last().unwrap_or(first);
        tracing::info!(
            shell = ?s.shell,
            scrollback = s.scrollback,
            kitty_keyboard = s.kitty_keyboard,
            shell_integration = s.shell_integration,
            "settings changed"
        );
        self.shell = s.shell;
        self.fallback_shells = s.fallback_shells.into();
        self.scrollback = s.scrollback;
        self.kitty_keyboard = s.kitty_keyboard;
        self.shell_integration = s.shell_integration;
        self.status.set_thresholds(s.status);
        self.helper
            .file_wants_changed(s.helper_wanted, !self.clients.is_empty(), Instant::now());
    }
}
