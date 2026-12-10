//! Moving tabs between windows: "Move Tab to New Window", "Move to New
//! Window" for one terminal, and a tab dragged out of one window and dropped
//! on another.
//!
//! Wayland gives no global pointer position, so the source window cannot
//! tell where a tab was dropped. It reports the drop; the router offers the
//! tab to every other window, and the first valid claim within
//! [`DROP_CLAIM_WINDOW`] takes it. With no claim the tab opens in a new
//! window, as "Move Tab to New Window" does.

use std::time::{Duration, Instant};

use jetty_core::{Effect, TabId, TerminalId, WindowId, WorkspaceDest, WorkspaceId};
use jetty_protocol::ServerMsg;

use super::commands::index_of;
use super::{Router, now_unix};

/// How long the other windows have to claim a tab dropped outside its window.
const DROP_CLAIM_WINDOW: Duration = Duration::from_millis(300);

/// Told to the source window when a claim of its only tab is refused because
/// the move would end its busy scratch terminal.
const SCRATCH_BUSY_REFUSAL: &str =
    "The scratch terminal is running a program; close it or promote it to a tab first.";

/// A tab dropped outside window `from`, offered to the other windows until
/// `deadline`.
pub(super) struct PendingDrop {
    tab: TabId,
    from: WindowId,
    deadline: Instant,
}

#[cfg(test)]
impl PendingDrop {
    /// Ends the claim window now, so the next loop turn opens the tab in a
    /// new window.
    pub(super) fn expire(&mut self) {
        self.deadline = Instant::now();
    }
}

impl Router {
    /// Quit All from window `w`: ends every terminal (sessions go to Recently
    /// closed) and closes every window.
    pub(super) fn quit_all(&mut self, w: WindowId) -> Vec<Effect> {
        tracing::info!(window = w.get(), "quit all requested");
        self.quit_all_clearing()
    }

    /// Moves `tab` out of whichever workspace holds it (the requester's own,
    /// or any from the Overview) into a new detached workspace and tells
    /// requester `w` to open a window for it ([`open_window`](Self::open_window));
    /// in single window mode nothing opens a second window, so the tab stays
    /// there and `w` stays where it is (ADR-0031). Nothing happens when `tab`
    /// is unknown or its workspace's only tab.
    pub(super) fn move_tab_to_new_window(&mut self, w: WindowId, tab: TabId) {
        let Some(ws) = self.model.workspace_of_tab(tab) else {
            return;
        };
        let Some((new, fx)) = self
            .model
            .move_tab_to(ws, tab, WorkspaceDest::New, now_unix())
        else {
            return;
        };
        self.apply(fx);
        self.open_window(w, new, None);
    }

    /// Moves live terminal `t`, in whichever workspace holds it, into a new
    /// detached workspace (alone in its tab, the tab goes; from a split, it
    /// becomes the new workspace's only tab) and tells requester `w` to open
    /// a window for it ([`open_window`](Self::open_window)), in every window
    /// mode but single, where it stays detached (ADR-0031). The scratch
    /// terminal or its workspace's only terminal changes nothing.
    pub(super) fn move_terminal_to_new_window(&mut self, w: WindowId, t: TerminalId) {
        if !self.terms.contains_key(&t) {
            return;
        }
        let Some((new, fx)) =
            self.model
                .move_terminal_to_workspace(t, WorkspaceDest::New, now_unix())
        else {
            return;
        };
        // It goes out of view: note its folder now.
        self.observe_cwds(&[t]);
        self.apply(fx);
        self.open_window(w, new, None);
    }

    /// Window `w` released `tab` outside itself: offers it to every other
    /// window, replacing any drop still pending. With no other window it
    /// resolves at once. Ignored unless `tab` is in `w`'s workspace.
    pub(super) fn drop_tab_outside(&mut self, w: WindowId, tab: TabId) {
        let owned = self
            .clients
            .get(&w)
            .and_then(|c| self.model.workspace(c.workspace))
            .is_some_and(|wk| wk.tabs.iter().any(|t| t.id == tab));
        if !owned {
            return;
        }
        self.pending_drop = None;
        let others: Vec<WindowId> = self.clients.keys().copied().filter(|o| *o != w).collect();
        if others.is_empty() {
            self.move_tab_to_new_window(w, tab);
            return;
        }
        self.pending_drop = Some(PendingDrop {
            tab,
            from: w,
            deadline: Instant::now() + DROP_CLAIM_WINDOW,
        });
        for o in others {
            self.send(o, ServerMsg::TabDropOffered { tab: tab.into() });
        }
    }

    /// Window `w` takes the pending dropped `tab` at `index` (`None`
    /// appends). Counts only for the pending tab, from a window other than
    /// its source, before the deadline, while the source is attached.
    ///
    /// Refused when the move would retire the source's workspace (`tab` is
    /// its only tab) while its scratch terminal runs a program: the source
    /// keeps the tab and is told [`SCRATCH_BUSY_REFUSAL`].
    pub(super) fn claim_dropped_tab(&mut self, w: WindowId, tab: TabId, index: Option<u32>) {
        let Some(pending) = &self.pending_drop else {
            return;
        };
        if pending.tab != tab || pending.from == w || Instant::now() >= pending.deadline {
            return;
        }
        let (Some(src), Some(dst)) = (
            self.clients.get(&pending.from).map(|c| c.workspace),
            self.clients.get(&w).map(|c| c.workspace),
        ) else {
            return;
        };
        let from = pending.from;
        self.pending_drop = None;
        if self.retires_busy_scratch(src, tab) {
            self.send(
                from,
                ServerMsg::Notice {
                    text: SCRATCH_BUSY_REFUSAL.to_owned(),
                },
            );
            return;
        }
        self.record_scratch_cwd_if_emptied(src, |t| t.id == tab);
        let index = index.map(index_of);
        let fx = self
            .model
            .move_tab_to_workspace(src, tab, dst, index, now_unix());
        self.apply(fx);
    }

    /// Whether moving `tab` out of `ws` retires the workspace (it is the only
    /// tab) and so ends a scratch terminal that is running a program (the
    /// `ForegroundBusy` check: the shell is not in the foreground).
    fn retires_busy_scratch(&self, ws: WorkspaceId, tab: TabId) -> bool {
        self.model
            .workspace(ws)
            .filter(|wk| wk.tabs.iter().all(|t| t.id == tab))
            .and_then(|wk| wk.scratch)
            .and_then(|s| self.terms.get(&s.terminal))
            .is_some_and(|io| !io.foreground_is_shell())
    }

    /// When the router must next wake: at `next_poll`, or sooner when a
    /// pending drop, a re-run, a tab's placement wait or a status timer
    /// expires.
    pub(super) fn next_wake(&self, next_poll: Instant) -> Instant {
        let wake = self
            .pending_drop
            .as_ref()
            .map_or(next_poll, |d| d.deadline.min(next_poll));
        let wake = self.next_rerun_wake().map_or(wake, |d| d.min(wake));
        let wake = self.next_placement().map_or(wake, |d| d.min(wake));
        let wake = self.layouts.deadline().map_or(wake, |d| d.min(wake));
        self.status_wake().map_or(wake, |d| d.min(wake))
    }

    /// Resolves a pending drop whose deadline passed unclaimed: the tab
    /// opens in a new window if its source keeps a tab; otherwise nothing.
    pub(super) fn expire_drop(&mut self) {
        let due = self
            .pending_drop
            .as_ref()
            .is_some_and(|d| Instant::now() >= d.deadline);
        if !due {
            return;
        }
        if let Some(pending) = self.pending_drop.take() {
            self.move_tab_to_new_window(pending.from, pending.tab);
        }
    }

    /// Window `w` left: a drop from it is cancelled.
    pub(super) fn cancel_drop_from(&mut self, w: WindowId) {
        if self.pending_drop.as_ref().is_some_and(|d| d.from == w) {
            self.pending_drop = None;
        }
    }
}
