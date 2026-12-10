//! `[tray] enabled` and `[notifications] enabled` followed live: the icon and the notification client are
//! dropped (dropping the icon unregisters it) or started through the injected [`Starter`](crate::ports::Starter)s.

use std::time::Instant;

use jetty_protocol::ClientMsg;

use super::servers::Answer;
use super::worker::{Early, NoteWorker};
use super::{Ended, Loop, Next};
use crate::launch::Launcher;
use crate::ports::ConfigWriter;

impl<L: Launcher, W: ConfigWriter> Loop<'_, L, W> {
    /// Closes every notification on screen and retires the notification worker, if there is one: it joins
    /// [`Loop::retired`], to be waited for at the end of the loop. The worker ends after the calls already
    /// queued, the closes among them, and its client's events stop reaching the loop at once. What it has
    /// already reported is taken before it goes (an id it answered late is closed now, and so is one waiting
    /// for its server's takeover, at that server); so are the notifications of servers no longer current, each at
    /// its own server; a show still with the server is closed by the worker when it answers. Nothing is left in
    /// flight, so the next notification after switching on is not taken for one of these.
    pub(super) fn withdraw_notes(&mut self, now: Instant) {
        if self.notes.is_none() {
            return;
        }
        let actions = self.policy.clear_all();
        self.apply(actions);
        if let Some(id) = self.notice.withdraw() {
            self.close_current(id);
        }
        let results = self.notes.as_ref().map(NoteWorker::retire);
        for d in results.into_iter().flatten() {
            self.worker_done(d, now);
        }
        let held = self.notes.as_mut().map(|w| w.servers.drain());
        for a in held.into_iter().flatten() {
            match a {
                Answer::Shown {
                    subject,
                    id,
                    server,
                } => {
                    // That server gave the id, so closing it there closes only this notification.
                    if let Some(notes) = &self.notes {
                        notes.close(id, &server);
                    }
                    self.settle_failed(subject);
                }
                Answer::Failed { subject } => self.settle_failed(subject),
            }
        }
        // Notifications of servers no longer current: closed where they were shown, where nothing else has their id.
        let leftovers = self.notes.as_mut().map(|w| w.servers.leftovers());
        if let Some(notes) = &self.notes {
            for (id, server) in leftovers.into_iter().flatten() {
                notes.close(id, &server);
            }
        }
        self.policy.abandon_in_flight();
        self.notice.forget_on_screen();
        self.early = Early::default();
        if let Some(worker) = self.notes.take() {
            // Those that have made their last calls need no wait.
            self.retired.retain(|r| !r.has_ended());
            self.retired.push(worker.into_retired());
        }
    }

    /// Makes the notification client and the tray icon match `(notifications, tray)`. With neither left, says
    /// goodbye (`Detach`) as at start, so the server restarts the helper only when the file turns one back on.
    pub(super) fn follow(&mut self, (notes, tray): (bool, bool), now: Instant) -> Next {
        if !notes && self.notes.is_some() {
            // The worker ends after the calls already queued; the end of the loop waits for it.
            self.withdraw_notes(now);
        } else if notes && self.notes.is_none() {
            let generation = self.generation;
            self.notes = self
                .start_notes
                .as_ref()
                .and_then(|start| start(generation));
            // As at start: a new client's server is assumed to render markup until it answers.
            self.policy.set_markup(true);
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
