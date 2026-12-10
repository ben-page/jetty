//! `[tray] enabled` and `[notifications] enabled` followed live: the icon and the notification client are
//! dropped (dropping the icon unregisters it) or started through the injected [`Starter`](crate::ports::Starter)s.

use std::time::Instant;

use jetty_protocol::ClientMsg;

use super::worker::{Early, NoteWorker};
use super::{Ended, Loop, Next};
use crate::launch::Launcher;
use crate::ports::ConfigWriter;

impl<L: Launcher, W: ConfigWriter> Loop<'_, L, W> {
    /// Makes the notification client and the tray icon match `(notifications, tray)`. With neither left, says
    /// goodbye (`Detach`) as at start, so the server restarts the helper only when the file turns one back on.
    pub(super) fn follow(&mut self, (notes, tray): (bool, bool), now: Instant) -> Next {
        if !notes && self.notes.is_some() {
            // Closes what is on screen first: the worker ends after the calls already queued. What it has
            // already reported is taken before it goes (an id it answered late is closed now); a show still
            // with the server is closed by the worker when it answers. Nothing is left in flight, so the next
            // notification after switching on is not taken for one of these.
            let actions = self.policy.clear_all();
            self.apply(actions);
            let results = self.notes.as_ref().map(NoteWorker::retire);
            for d in results.into_iter().flatten() {
                self.worker_done(d, now);
            }
            self.notes = None;
            self.policy.abandon_in_flight();
            self.early = Early::default();
        } else if notes && self.notes.is_none() {
            self.notes = self.start_notes.as_ref().and_then(|start| start());
        }
        if !tray && self.icon.is_some() {
            self.icon = None;
            self.model = None;
        } else if tray && self.icon.is_none() {
            self.icon = self.start_icon.as_ref().and_then(|start| start());
            self.refresh_tray(now);
        }
        if self.notes.is_none() && self.icon.is_none() {
            tracing::info!("neither notifications nor a tray icon any more: saying goodbye");
            let _ = self.out.send(ClientMsg::Detach);
            return Next::Stop(Ended::Goodbye);
        }
        Next::Continue
    }
}
