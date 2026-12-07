//! Windows and moving tabs between them: opening a window the server asks
//! for (as a new client process, with an activation token so it gets
//! focus), reporting a tab dragged out and released outside this window,
//! and claiming a tab another window dropped when the pointer has just
//! entered this one (see [`crate::tab_drag`]).

use std::time::{Duration, Instant};

use egui::{DragAndDrop, Rect};
use jetty_protocol::{ClientMsg, TabId, TerminalId, WorkspaceId};

use super::commands::wire_index;
use super::{ClientApp, OpenWindow, WindowLaunch, WindowTarget};
use crate::tab_drag::{DropOffers, Release, classify_release, insert_index};
use crate::tabs::TabDrag;

/// How long a launch waits for its activation token before going without
/// one (some platforms never deliver one).
const TOKEN_WAIT: Duration = Duration::from_millis(300);
/// How often `logic` runs while a launch waits for its token.
const TOKEN_POLL: Duration = Duration::from_millis(50);

/// The window's side of opening windows and moving tabs between them.
#[derive(Default)]
pub(super) struct WindowsUi {
    launches: PendingLaunches,
    /// Activation tokens to ask for at the next `logic` pass (which has the
    /// frame).
    token_requests: usize,
    drops: DropOffers,
    /// Where each tab was drawn in the last frame, in index order; filled
    /// by the tab bar, which keeps its capacity (no allocation per frame).
    pub(super) tab_rects: Vec<Rect>,
    /// The tab bar's titles, widths and rows, reused across frames.
    pub(super) tab_bar_cache: crate::tabs::TabBarCache,
}

impl WindowsUi {
    /// Queues a launch; the next `logic` pass asks for its activation token.
    fn queue(&mut self, target: WindowTarget, now: Instant) {
        self.launches.push(target, now);
        self.token_requests += 1;
    }

    /// New Window: queues a window on a new workspace whose tab starts in
    /// `cwd_from`'s folder.
    pub(super) fn new_window(&mut self, cwd_from: Option<TerminalId>, now: Instant) {
        self.queue(WindowTarget::NewWorkspace { cwd_from }, now);
    }
}

/// Window launches waiting for an activation token, oldest first.
#[derive(Default)]
struct PendingLaunches {
    /// `(target, queued at)`.
    waiting: Vec<(WindowTarget, Instant)>,
}

impl PendingLaunches {
    fn push(&mut self, target: WindowTarget, now: Instant) {
        self.waiting.push((target, now));
    }

    /// The next launch to run: the oldest, with `token` if one arrived, or
    /// without one once it has waited [`TOKEN_WAIT`]. A token with no launch
    /// waiting is dropped (tokens are single-use and expire).
    fn next(&mut self, token: Option<String>, now: Instant) -> Option<WindowLaunch> {
        let &(target, queued) = self.waiting.first()?;
        if token.is_none() && now.saturating_duration_since(queued) < TOKEN_WAIT {
            return None;
        }
        self.waiting.remove(0);
        Some(WindowLaunch {
            target,
            activation_token: token,
        })
    }

    fn is_empty(&self) -> bool {
        self.waiting.is_empty()
    }
}

/// Runs `open`; on failure returns the notice to show.
fn launch(open: &OpenWindow, l: WindowLaunch) -> Option<String> {
    let shows = l.target;
    match open(l) {
        Ok(()) => None,
        Err(e) => {
            tracing::warn!(error = %e, ?shows, "could not open a new window");
            Some(match shows {
                WindowTarget::Workspace(_) => format!(
                    "Could not open a new window: {e}. The tab is in a detached workspace; \
                     launching Jetty opens it."
                ),
                WindowTarget::NewWorkspace { .. } => {
                    format!("Could not open a new window: {e}.")
                }
            })
        }
    }
}

impl ClientApp {
    /// The server asked for a window on `workspace`: queue its launch; the
    /// next `logic` pass asks for an activation token.
    pub(super) fn queue_window(&mut self, workspace: WorkspaceId) {
        self.windows
            .queue(WindowTarget::Workspace(workspace), Instant::now());
    }

    /// Another window dropped `tab` outside itself.
    pub(super) fn tab_drop_offered(&mut self, tab: TabId) {
        tracing::debug!(?tab, "tab drop offered");
        self.windows.drops.on_offer(tab, Instant::now());
    }

    /// From `logic`: asks for the activation tokens of newly queued
    /// launches, and runs each launch when its token arrives or after
    /// [`TOKEN_WAIT`] without one, repainting every [`TOKEN_POLL`] while one
    /// waits.
    pub(super) fn launch_windows(&mut self, frame: &mut eframe::Frame) {
        for _ in 0..std::mem::take(&mut self.windows.token_requests) {
            frame.request_activation_token();
        }
        let mut token = frame.take_activation_token();
        let now = Instant::now();
        while let Some(l) = self.windows.launches.next(token.take(), now) {
            tracing::debug!(
                shows = ?l.target,
                token = l.activation_token.is_some(),
                "opening a window"
            );
            if let Some(notice) = launch(&self.open_window, l) {
                self.show_notice(notice);
            }
        }
        if !self.windows.launches.is_empty() {
            self.ctx.request_repaint_after(TOKEN_POLL);
        }
    }

    /// From `logic`: follows the pointer, and claims a tab another window
    /// dropped if the pointer has just entered this window, at the place in
    /// the tab bar under the pointer. The window then asks for focus
    /// (compositors may refuse).
    pub(super) fn claim_dropped_tab(&mut self) {
        let now = Instant::now();
        let (pos, down) = self
            .ctx
            .input(|i| (i.pointer.latest_pos(), i.pointer.any_down()));
        let inside = pos.is_some_and(|p| self.ctx.content_rect().contains(p));
        self.windows.drops.on_pointer(inside, down, now);
        let Some(tab) = self.windows.drops.claim(now) else {
            return;
        };
        let index = pos.and_then(|p| insert_index(&self.windows.tab_rects, p));
        tracing::debug!(?tab, ?pos, ?index, "claiming a dropped tab");
        self.send(ClientMsg::ClaimDroppedTab {
            tab,
            index: index.map(wire_index),
        });
        self.ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }

    /// From `chrome`, after the tab bar (whose reorder has taken the drag
    /// payload if the tab was dropped on another tab): in the frame a
    /// dragged tab is released, a release outside the window offers it to
    /// the other windows. `tab_bar` is where the bar was drawn.
    pub(super) fn tab_bar_drawn(&self, tab_bar: Rect) {
        let Some(drag) = DragAndDrop::payload::<TabDrag>(&self.ctx) else {
            return;
        };
        let (released, pos) = self
            .ctx
            .input(|i| (i.pointer.any_released(), i.pointer.latest_pos()));
        if !released {
            return;
        }
        let release = classify_release(pos, self.ctx.content_rect(), tab_bar);
        tracing::debug!(tab = ?drag.tab, ?pos, ?release, "dragged tab released");
        if release == Release::Outside {
            self.send(ClientMsg::DropTabOutside { tab: drag.tab });
        }
    }

    /// Forgets offers and launches from a server that is gone (its ids mean
    /// nothing to the next one).
    pub(super) fn reset_windows(&mut self) {
        self.windows.launches = PendingLaunches::default();
        self.windows.token_requests = 0;
        self.windows.drops = DropOffers::default();
    }
}

#[cfg(test)]
mod tests {
    use std::io;
    use std::sync::Arc;

    use super::*;

    fn launch_of(workspace: u64) -> WindowLaunch {
        WindowLaunch {
            target: WindowTarget::Workspace(WorkspaceId::from(workspace)),
            activation_token: None,
        }
    }

    #[test]
    fn open_window_failure_shows_a_notice() {
        let failing: OpenWindow = Arc::new(|_| Err(io::Error::other("no display")));
        assert_eq!(
            launch(&failing, launch_of(3)).as_deref(),
            Some(
                "Could not open a new window: no display. The tab is in a detached \
                 workspace; launching Jetty opens it."
            )
        );
        let working: OpenWindow = Arc::new(|_| Ok(()));
        assert_eq!(launch(&working, launch_of(3)), None);
        // New Window moved no tab: the notice says only that it failed.
        let fresh = WindowLaunch {
            target: WindowTarget::NewWorkspace { cwd_from: None },
            activation_token: None,
        };
        assert_eq!(
            launch(&failing, fresh).as_deref(),
            Some("Could not open a new window: no display.")
        );
    }

    #[test]
    fn new_window_queues_a_launch_on_a_new_workspace() {
        let t = Instant::now();
        let mut w = WindowsUi::default();
        w.new_window(Some(TerminalId::from(4)), t);
        assert_eq!(w.token_requests, 1, "asks for an activation token");
        let l = w.launches.next(None, t + TOKEN_WAIT).expect("a launch");
        assert_eq!(
            l.target,
            WindowTarget::NewWorkspace {
                cwd_from: Some(TerminalId::from(4))
            }
        );
        assert!(w.launches.is_empty());
    }

    #[test]
    fn a_launch_waits_for_its_token_then_goes_without() {
        let t = Instant::now();
        let ms = Duration::from_millis;
        let mut q = PendingLaunches::default();
        let ws = |n: u64| WindowTarget::Workspace(WorkspaceId::from(n));
        q.push(ws(1), t);
        q.push(ws(2), t);
        let as_pair = |l: WindowLaunch| (l.target, l.activation_token);
        assert!(q.next(None, t + ms(100)).is_none(), "still waiting");
        assert_eq!(
            q.next(Some("tok".into()), t + ms(120)).map(as_pair),
            Some((ws(1), Some("tok".to_owned())))
        );
        assert_eq!(
            q.next(None, t + TOKEN_WAIT).map(as_pair),
            Some((ws(2), None))
        );
        assert!(q.is_empty());
        assert!(q.next(Some("late".into()), t + TOKEN_WAIT).is_none());
    }
}
