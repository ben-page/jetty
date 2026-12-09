//! Settings that change while the server runs (D9): the router's side of `ServerConfig::live`.
//!
//! The router applies only the newest pending value. `status` replaces every engine's thresholds
//! (deadlines are computed from them on each tick, so running timers follow at once); the rest is
//! what terminals started later get, so a running terminal keeps what it started with.

use super::Router;
use crate::LiveSettings;

impl Router {
    /// Applies the newest settings pending on the channel, if any. Run before each client message,
    /// so a message sent after a change is handled under it; an empty channel costs one load.
    pub(super) fn apply_pending_live(&mut self) {
        if let Some(newest) = self.live.try_iter().last() {
            self.apply_live(newest);
        }
    }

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
        // `helper_wanted` is consumed by the helper restart rule (Task 7).
        let _ = s.helper_wanted;
    }
}
