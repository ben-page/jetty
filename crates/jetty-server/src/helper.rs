//! The tray helper: a headless process (`jetty-tray`) the server starts once
//! the first window with a workspace attaches, and starts again when it
//! disconnects without saying goodbye, a bounded number of times.

use std::collections::VecDeque;
use std::io;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Launches the tray helper.
///
/// Contract: returns once the helper is spawned and never waits for it; it is
/// called on the router thread.
pub trait HelperLauncher: Send + Sync {
    /// Starts the helper.
    ///
    /// # Errors
    /// The I/O error from spawning it (a missing binary, say).
    fn launch(&self) -> io::Result<()>;
}

/// Most launches allowed within [`HELPER_WINDOW`].
pub(crate) const HELPER_RESPAWNS: usize = 3;
/// The span [`HELPER_RESPAWNS`] launches are counted over.
pub(crate) const HELPER_WINDOW: Duration = Duration::from_secs(600);

/// Bounds how often the helper is launched: at most [`HELPER_RESPAWNS`]
/// within [`HELPER_WINDOW`], so a helper that dies at once is not started
/// forever.
#[derive(Debug, Default)]
pub(crate) struct RespawnBudget {
    taken: VecDeque<Instant>,
}

impl RespawnBudget {
    /// Takes one launch at `now` if the window has room; `false` when it is
    /// full.
    pub(crate) fn try_take(&mut self, now: Instant) -> bool {
        while let Some(&first) = self.taken.front() {
            if now.saturating_duration_since(first) >= HELPER_WINDOW {
                self.taken.pop_front();
            } else {
                break;
            }
        }
        if self.taken.len() >= HELPER_RESPAWNS {
            return false;
        }
        self.taken.push_back(now);
        true
    }
}

/// The router's view of the helper: whom to launch, whether it was started,
/// and the launch budget.
pub(crate) struct Helper {
    launcher: Option<Arc<dyn HelperLauncher>>,
    started: bool,
    budget: RespawnBudget,
}

impl Helper {
    pub(crate) fn new(launcher: Option<Arc<dyn HelperLauncher>>) -> Self {
        Self {
            launcher,
            started: false,
            budget: RespawnBudget::default(),
        }
    }

    /// The first window with a workspace attached: launches once per server
    /// lifetime.
    pub(crate) fn start_once(&mut self, now: Instant) {
        if self.started || self.launcher.is_none() {
            return;
        }
        self.started = true;
        self.launch(now);
    }

    /// The helper left without saying goodbye: launches it again if it was
    /// started and the budget allows.
    pub(crate) fn restart(&mut self, now: Instant) {
        if self.started {
            self.launch(now);
        }
    }

    /// Launches if the budget allows (a refusal is logged); a launch error
    /// counts against the budget too.
    fn launch(&mut self, now: Instant) {
        let Some(launcher) = &self.launcher else {
            return;
        };
        if !self.budget.try_take(now) {
            tracing::warn!("tray helper keeps leaving; not starting it again for now");
        } else if let Err(e) = launcher.launch() {
            tracing::warn!(error = %e, "could not start the tray helper");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn respawn_budget_allows_three_per_window() {
        let mut b = RespawnBudget::default();
        let t0 = Instant::now();
        assert!(b.try_take(t0));
        assert!(b.try_take(t0 + Duration::from_secs(10)));
        assert!(b.try_take(t0 + Duration::from_secs(20)));
        assert!(
            !b.try_take(t0 + Duration::from_secs(30)),
            "a fourth within the window"
        );
        assert!(!b.try_take(t0 + Duration::from_secs(599)));
        // The first launch has left the window.
        assert!(b.try_take(t0 + Duration::from_secs(600)));
        assert!(!b.try_take(t0 + Duration::from_secs(601)));
    }
}
