//! Saving the client state (`client-state.json`: the scratch terminal's
//! height, the Overview's layout) off the UI thread. Every window process
//! shares the file, so a save applies its one change to what the file holds
//! then, never this window's whole copy: another window's change survives.

use std::sync::Arc;
use std::thread;

use jetty_core::{ClientState, StoreError};

use super::ClientApp;
use super::scratch::save_logged;

/// `change` applied to the `stored` state (the default when it could not be
/// read: the store has moved a corrupt file aside, or the file is a newer
/// version's, which then refuses the save).
pub(super) fn merged(
    stored: Result<ClientState, StoreError>,
    change: impl FnOnce(&mut ClientState),
) -> ClientState {
    let mut state = stored.unwrap_or_default();
    change(&mut state);
    state
}

impl ClientApp {
    /// Saves the client state on a short-lived thread (the UI never touches
    /// the filesystem or waits on it): `change` applied to what the file
    /// holds now, so another window's remembered values survive (see
    /// [`merged`]).
    pub(super) fn save_client_state(&self, change: impl FnOnce(&mut ClientState) + Send + 'static) {
        let store = Arc::clone(&self.client_state_store);
        let newer = Arc::clone(&self.client_state_newer);
        let spawned = thread::Builder::new()
            .name("jetty-save-state".into())
            .spawn(move || {
                // A newer file refuses the save too (logged once).
                let state = merged(store.load(), change);
                save_logged(&*store, &newer, state);
            });
        if let Err(e) = spawned {
            tracing::warn!(error = %e, "could not save the client state");
        }
    }
}

#[cfg(test)]
mod tests {
    use jetty_core::{OverviewGrouping, OverviewLayout};

    use super::*;

    #[test]
    fn a_save_changes_only_its_own_value() {
        // Another window saved a height; this one changes the grouping.
        let stored = ClientState::default().with_scratch_height(0.6);
        let saved = merged(Ok(stored), |s| {
            s.overview.group = OverviewGrouping::Workspace;
        });
        assert!((saved.scratch_height - 0.6).abs() < f32::EPSILON);
        assert_eq!(saved.overview.group, OverviewGrouping::Workspace);
        // An unreadable file: the change on the defaults.
        let saved = merged(Err(StoreError::Corrupt("x".into())), |s| {
            *s = s.with_scratch_height(0.5);
        });
        assert!((saved.scratch_height - 0.5).abs() < f32::EPSILON);
        assert_eq!(saved.overview, OverviewLayout::default());
    }
}
