//! Windows and moving tabs between them: opening a window the server asks
//! for (as a new client process, with an activation token so it gets
//! focus), reporting a tab dragged out and released outside this window,
//! and claiming a tab another window dropped when the pointer has just
//! entered this one (see [`crate::tab_drag`]). Every window this one asks
//! for goes through [`ClientApp::queue_launch`], which in single window mode
//! shows the target here instead.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use egui::{DragAndDrop, Rect};
use jetty_config::WindowMode;
use jetty_protocol::{AttachTo, ClientMsg, TabId, TerminalId, WorkspaceId};

use super::commands::wire_index;
use super::{ClientApp, OpenWindow, WindowLaunch, WindowTarget};
use crate::ConnState;
use crate::tab_drag::{DropOffers, Release, classify_release, insert_index};
use crate::tabs::TabDrag;
use crate::workspaces::{WorkspaceOutcome, new_workspace};

/// How long a launch waits for its activation token before going without
/// one (some platforms never deliver one).
pub(super) const TOKEN_WAIT: Duration = Duration::from_millis(300);
/// How often `logic` runs while a launch (or a `Reveal`) waits for its token.
pub(super) const TOKEN_POLL: Duration = Duration::from_millis(50);

/// The window's side of opening windows and moving tabs between them.
#[derive(Default)]
pub(super) struct WindowsUi {
    launches: LaunchQueue,
    drops: DropOffers,
    /// Where each tab was drawn in the last frame, in index order; filled
    /// by the tab bar, which keeps its capacity (no allocation per frame).
    pub(super) tab_rects: Vec<Rect>,
    /// The tab bar's titles, widths and rows, reused across frames.
    pub(super) tab_bar_cache: crate::tabs::TabBarCache,
}

impl WindowsUi {
    /// Queues a launch; it asks for its activation token once it is the
    /// oldest queued. Only [`ClientApp::queue_launch`] calls it.
    fn queue(&mut self, target: WindowTarget) {
        self.launches.push(target);
    }

    /// The oldest launch as it runs with `token` (it asks for one first).
    #[cfg(test)]
    pub(super) fn next_launch_for_test(&mut self, token: Option<String>) -> Option<WindowLaunch> {
        let now = Instant::now();
        self.launches.token_request(now);
        self.launches.next(token, now)
    }
}

/// Window launches, oldest first, run one at a time with an activation token
/// each. eframe holds one token at a time (a second reply overwrites the
/// first), so only the oldest launch asks for one: the next asks once it
/// has run.
#[derive(Default)]
struct LaunchQueue {
    /// `(target, when its token was asked for)`; only the oldest has asked.
    waiting: VecDeque<(WindowTarget, Option<Instant>)>,
}

impl LaunchQueue {
    fn push(&mut self, target: WindowTarget) {
        self.waiting.push_back((target, None));
    }

    /// Whether to ask for an activation token now: the oldest launch has
    /// not asked yet (marked asked at `now`). Keeps one request in flight.
    fn token_request(&mut self, now: Instant) -> bool {
        match self.waiting.front_mut() {
            Some((_, at @ None)) => {
                *at = Some(now);
                true
            }
            _ => false,
        }
    }

    /// The next launch to run: the oldest, with `token` if one arrived, or
    /// without one once [`TOKEN_WAIT`] has passed since it asked. A token
    /// with no launch waiting is dropped (tokens are single-use and expire);
    /// one that arrives after its launch went without goes to the next.
    fn next(&mut self, token: Option<String>, now: Instant) -> Option<WindowLaunch> {
        let asked = self.waiting.front()?.1;
        if token.is_none() {
            let at = asked?;
            if now.saturating_duration_since(at) < TOKEN_WAIT {
                return None;
            }
        }
        let (target, _) = self.waiting.pop_front()?;
        Some(WindowLaunch {
            target,
            activation_token: token,
        })
    }

    /// Every queued launch, oldest first, token or not: the window is
    /// closing, so none can wait for one.
    fn drain_all(&mut self) -> Vec<WindowLaunch> {
        self.waiting
            .drain(..)
            .map(|(target, _)| WindowLaunch {
                target,
                activation_token: None,
            })
            .collect()
    }

    fn is_empty(&self) -> bool {
        self.waiting.is_empty()
    }
}

/// Whether the launches still queued run when the window exits. Not after
/// Quit and End Everything from this window (`quitting`): the server is
/// ending, and a launch would start a fresh one for a workspace that no longer
/// exists. Not when the server is gone or never answered: its ids mean nothing
/// to the next one. A window the server closed on purpose (`Closed`: its last
/// terminal ended) still opens them: a tab moved out just before is waiting
/// for its window.
fn flush_on_exit(quitting: bool, conn: Option<&ConnState>) -> bool {
    !quitting && matches!(conn, Some(ConnState::Ready | ConnState::Closed))
}

/// Runs every queued launch through `open` (on exit, when no notice can be
/// shown: `launch` logs a failure).
fn flush_launches(open: &OpenWindow, queue: &mut LaunchQueue) {
    for l in queue.drain_all() {
        let _ = launch(open, l);
    }
}

/// Runs `open`; on failure returns the notice to show.
fn launch(open: &OpenWindow, l: WindowLaunch) -> Option<String> {
    let shows = l.target.clone();
    match open(l) {
        Ok(()) => None,
        Err(e) => {
            tracing::warn!(error = %e, ?shows, "could not open a new window");
            Some(match shows {
                WindowTarget::Workspace(_) => format!(
                    "Could not open a new window: {e}. The tab is in a detached workspace; \
                     launching Jetty opens it."
                ),
                WindowTarget::NewWorkspace { .. } | WindowTarget::Overview { .. } => {
                    format!("Could not open a new window: {e}.")
                }
            })
        }
    }
}

impl ClientApp {
    /// The one way this window asks for another: New Window, New Workspace
    /// and opening a detached workspace in window mode, Move to New Window,
    /// the server's `OpenWindow` and `OpenOverview`. Queues the launch, which
    /// asks for an activation token once it is the oldest queued.
    ///
    /// In single window mode nothing opens a second window (ADR-0031): this
    /// window shows the target instead. A workspace is switched to
    /// (`SwitchWorkspace`), a new workspace starts here as switcher mode's
    /// New Workspace does (its tab in `cwd_from`'s folder, running the named
    /// profile or the default), and the Overview opens here.
    pub(super) fn queue_launch(&mut self, target: WindowTarget) {
        if !self.single_window() {
            self.windows.queue(target);
            self.ctx.request_repaint();
            return;
        }
        tracing::debug!(shows = ?target, "single window mode: shown here instead of a new window");
        match target {
            WindowTarget::Workspace(id) => self.send(ClientMsg::SwitchWorkspace {
                to: AttachTo::Workspace(id),
                launch: None,
            }),
            WindowTarget::NewWorkspace {
                cwd_from,
                profile,
                name,
            } => {
                let launch = self
                    .profiles
                    .first_launch(&self.settings, profile.as_deref());
                if let WorkspaceOutcome::Send(msg) =
                    new_workspace(WindowMode::Single, cwd_from, launch, name)
                {
                    self.send(msg);
                }
            }
            WindowTarget::Overview { request } => self.open_overview(request),
        }
    }

    /// Whether this window is in single window mode (ADR-0031): nothing opens
    /// a second window.
    pub(super) fn single_window(&self) -> bool {
        self.settings.workspaces.window_mode == WindowMode::Single
    }

    /// New Window: a window on a new workspace whose tab starts in
    /// `cwd_from`'s folder and runs `profile` (`None`: the default).
    pub(super) fn new_window(&mut self, cwd_from: Option<TerminalId>, profile: Option<String>) {
        self.queue_launch(WindowTarget::NewWorkspace {
            cwd_from,
            profile,
            name: None,
        });
    }

    /// The server asked for a window on `workspace`.
    pub(super) fn queue_window(&mut self, workspace: WorkspaceId) {
        self.queue_launch(WindowTarget::Workspace(workspace));
    }

    /// Another window dropped `tab` outside itself.
    pub(super) fn tab_drop_offered(&mut self, tab: TabId) {
        tracing::debug!(?tab, "tab drop offered");
        self.windows.drops.on_offer(tab, Instant::now());
    }

    /// From `logic`: runs the oldest launch when its token arrives or after
    /// [`TOKEN_WAIT`] without one, then asks for the next launch's token
    /// (one request at a time), repainting every [`TOKEN_POLL`] while one
    /// waits.
    pub(super) fn launch_windows(&mut self, frame: &mut eframe::Frame) {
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
        if self.windows.launches.token_request(now) {
            frame.request_activation_token();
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

    /// From `chrome`, after the tab bar (which has taken the drag payload if
    /// the tab was dropped on it, and placed the tab by
    /// [`insert_index`], as [`Self::claim_dropped_tab`] places a tab from
    /// another window): in the frame a dragged tab is released, a release
    /// outside the window offers it to the other windows. `tab_bar` is where
    /// the bar was drawn.
    pub(super) fn tab_bar_drawn(&self, tab_bar: Rect) {
        let Some(drag) = DragAndDrop::payload::<TabDrag>(&self.ctx) else {
            return;
        };
        let (released, pos) = self
            .ctx
            .input(|i| (i.pointer.primary_released(), i.pointer.latest_pos()));
        if !released {
            return;
        }
        let release = classify_release(pos, self.ctx.content_rect(), tab_bar);
        tracing::debug!(tab = ?drag.tab, ?pos, ?release, "dragged tab released");
        if release == Release::Outside {
            self.send(ClientMsg::DropTabOutside { tab: drag.tab });
        }
    }

    /// From `on_exit`: opens every window still waiting for its token, so
    /// a tab moved to a new window is not left in a detached workspace
    /// (unless [`flush_on_exit`] says otherwise).
    pub(super) fn flush_launches(&mut self) {
        if flush_on_exit(self.quitting, self.conn_state().as_ref()) {
            flush_launches(&self.open_window, &mut self.windows.launches);
        }
    }

    /// Forgets offers and launches from a server that is gone (its ids mean
    /// nothing to the next one).
    pub(super) fn reset_windows(&mut self) {
        self.windows.launches = LaunchQueue::default();
        self.windows.drops = DropOffers::default();
    }
}

#[cfg(test)]
mod tests {
    use std::io;
    use std::sync::{Arc, Mutex};

    use jetty_config::{Action, WindowMode};
    use jetty_protocol::{AttachTo, LaunchPlace, OverviewRequest, SplitDir};

    use super::super::test_support::split;
    use super::*;
    use crate::menus::Command;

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
            target: WindowTarget::NewWorkspace {
                cwd_from: None,
                profile: None,
                name: None,
            },
            activation_token: None,
        };
        assert_eq!(
            launch(&failing, fresh).as_deref(),
            Some("Could not open a new window: no display.")
        );
    }

    fn ws(n: u64) -> WindowTarget {
        WindowTarget::Workspace(WorkspaceId::from(n))
    }

    fn as_pair(l: WindowLaunch) -> (WindowTarget, Option<String>) {
        (l.target, l.activation_token)
    }

    #[test]
    fn new_window_queues_a_launch_on_a_new_workspace() {
        let t = Instant::now();
        let mut w = WindowsUi::default();
        w.queue(WindowTarget::NewWorkspace {
            cwd_from: Some(TerminalId::from(4)),
            profile: None,
            name: None,
        });
        assert!(w.launches.token_request(t), "asks for an activation token");
        let l = w.launches.next(None, t + TOKEN_WAIT).expect("a launch");
        assert_eq!(
            l.target,
            WindowTarget::NewWorkspace {
                cwd_from: Some(TerminalId::from(4)),
                profile: None,
                name: None,
            }
        );
        assert!(w.launches.is_empty());
    }

    #[test]
    fn new_window_carries_the_profile() {
        let t = Instant::now();
        let mut w = WindowsUi::default();
        w.queue(WindowTarget::NewWorkspace {
            cwd_from: None,
            profile: Some("Claude Code here".into()),
            name: None,
        });
        assert!(w.launches.token_request(t));
        let l = w.launches.next(None, t + TOKEN_WAIT).expect("a launch");
        assert_eq!(
            l.target,
            WindowTarget::NewWorkspace {
                cwd_from: None,
                profile: Some("Claude Code here".into()),
                name: None,
            }
        );
    }

    #[test]
    fn a_launch_waits_for_its_token_then_goes_without() {
        let t = Instant::now();
        let ms = Duration::from_millis;
        let mut q = LaunchQueue::default();
        q.push(ws(1));
        assert!(q.next(None, t + TOKEN_WAIT).is_none(), "has not asked yet");
        assert!(q.token_request(t));
        assert!(q.next(None, t + ms(100)).is_none(), "still waiting");
        assert_eq!(
            q.next(Some("tok".into()), t + ms(120)).map(as_pair),
            Some((ws(1), Some("tok".to_owned())))
        );
        q.push(ws(2));
        assert!(q.token_request(t + ms(120)));
        assert!(
            q.next(None, t + ms(400)).is_none(),
            "waits from its own request"
        );
        assert_eq!(
            q.next(None, t + ms(120) + TOKEN_WAIT).map(as_pair),
            Some((ws(2), None))
        );
        assert!(q.is_empty());
        assert!(q.next(Some("late".into()), t + TOKEN_WAIT).is_none());
        assert!(!q.token_request(t + TOKEN_WAIT), "nothing to ask for");
    }

    #[test]
    fn second_launch_waits_for_the_first_token() {
        let t = Instant::now();
        let ms = Duration::from_millis;
        let mut w = WindowsUi::default();
        // Two New Window commands in one frame.
        w.queue(WindowTarget::NewWorkspace {
            cwd_from: Some(TerminalId::from(4)),
            profile: None,
            name: None,
        });
        w.queue(WindowTarget::NewWorkspace {
            cwd_from: None,
            profile: None,
            name: None,
        });
        assert!(w.launches.token_request(t), "the first launch asks");
        assert!(
            !w.launches.token_request(t + ms(50)),
            "one request in flight: the second waits"
        );
        assert_eq!(
            w.launches
                .next(Some("tok-1".into()), t + ms(60))
                .map(as_pair),
            Some((
                WindowTarget::NewWorkspace {
                    cwd_from: Some(TerminalId::from(4)),
                    profile: None,
                    name: None,
                },
                Some("tok-1".to_owned())
            ))
        );
        assert!(w.launches.next(None, t + ms(60)).is_none());
        assert!(w.launches.token_request(t + ms(60)), "then the second asks");
        assert_eq!(
            w.launches
                .next(Some("tok-2".into()), t + ms(90))
                .map(as_pair),
            Some((
                WindowTarget::NewWorkspace {
                    cwd_from: None,
                    profile: None,
                    name: None,
                },
                Some("tok-2".to_owned())
            ))
        );
        assert!(w.launches.is_empty());
    }

    #[test]
    fn pending_launches_flush_on_exit() {
        let t = Instant::now();
        let mut q = LaunchQueue::default();
        q.push(ws(1));
        q.push(WindowTarget::NewWorkspace {
            cwd_from: None,
            profile: None,
            name: None,
        });
        q.push(ws(2));
        assert!(q.token_request(t), "the first is waiting for its token");
        let opened = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&opened);
        let open: OpenWindow = Arc::new(move |l: WindowLaunch| {
            seen.lock().expect("lock").push(as_pair(l));
            Ok(())
        });
        flush_launches(&open, &mut q);
        assert_eq!(
            *opened.lock().expect("lock"),
            vec![
                (ws(1), None),
                (
                    WindowTarget::NewWorkspace {
                        cwd_from: None,
                        profile: None,
                        name: None,
                    },
                    None
                ),
                (ws(2), None),
            ],
            "every launch, oldest first, token or not"
        );
        assert!(q.is_empty());
        assert!(q.drain_all().is_empty());
    }

    /// A test app in `mode`.
    fn app_in(mode: WindowMode) -> ClientApp {
        let mut app = ClientApp::for_test();
        app.settings.workspaces.window_mode = mode;
        app
    }

    #[test]
    fn single_mode_launch_queue_switches_instead_of_opening() {
        let mut app = app_in(WindowMode::Single);
        app.new_window(None, None);
        app.queue_window(WorkspaceId::from(7));
        assert!(
            app.windows
                .next_launch_for_test(Some("tok".into()))
                .is_none(),
            "no window opens"
        );
        let launch = app.profiles.default_launch(&app.settings);
        assert!(launch.is_some());
        assert_eq!(
            app.take_sent(),
            vec![
                ClientMsg::SwitchWorkspace {
                    to: AttachTo::NewWorkspace {
                        cwd_from: None,
                        name: None
                    },
                    launch,
                },
                ClientMsg::SwitchWorkspace {
                    to: AttachTo::Workspace(WorkspaceId::from(7)),
                    launch: None,
                },
            ]
        );
    }

    #[test]
    fn single_mode_new_window_keeps_its_folder_and_profile() {
        let mut app = app_in(WindowMode::Single);
        let name = app.settings.profiles[0].name.clone();
        app.queue_launch(WindowTarget::NewWorkspace {
            cwd_from: Some(TerminalId::from(4)),
            profile: Some(name.clone()),
            name: None,
        });
        let launch = app.profiles.first_launch(&app.settings, Some(&name));
        assert_eq!(
            app.take_sent(),
            vec![ClientMsg::SwitchWorkspace {
                to: AttachTo::NewWorkspace {
                    cwd_from: Some(TerminalId::from(4)),
                    name: None,
                },
                launch,
            }]
        );
    }

    #[test]
    fn single_mode_opens_the_overview_here() {
        let mut app = app_in(WindowMode::Single);
        app.queue_launch(WindowTarget::Overview {
            request: OverviewRequest::ConfirmQuitAll,
        });
        assert!(
            app.windows
                .next_launch_for_test(Some("tok".into()))
                .is_none()
        );
        assert!(app.overview.is_some(), "the overlay opens in this window");
    }

    #[test]
    fn other_modes_queue_launches() {
        for mode in [WindowMode::Window, WindowMode::Switcher] {
            let mut app = app_in(mode);
            app.new_window(None, None);
            app.queue_window(WorkspaceId::from(7));
            let first = app.windows.next_launch_for_test(Some("a".into()));
            let second = app.windows.next_launch_for_test(Some("b".into()));
            assert_eq!(
                [first, second].map(|l| l.map(|l| l.target)),
                [
                    Some(WindowTarget::NewWorkspace {
                        cwd_from: None,
                        profile: None,
                        name: None,
                    }),
                    Some(ws(7))
                ],
                "{mode:?}"
            );
            assert_eq!(app.take_sent(), vec![]);
        }
    }

    #[test]
    fn single_mode_new_terminal_window_opens_a_tab() {
        let mut app = app_in(WindowMode::Single);
        app.settings.new_terminal = jetty_config::NewTerminal::Window;
        let t = TerminalId::from(1);
        app.show(split(SplitDir::Right, t, TerminalId::from(2)));
        app.run(Command::NewTab);
        assert!(
            app.windows
                .next_launch_for_test(Some("tok".into()))
                .is_none()
        );
        let sent = app.take_sent();
        assert!(
            matches!(
                sent.as_slice(),
                [ClientMsg::Launch {
                    place: LaunchPlace::NewTab,
                    ..
                }]
            ),
            "a tab, as with new_terminal = \"tab\": {sent:?}"
        );
    }

    #[test]
    fn single_mode_shortcuts_switch_or_do_nothing() {
        let t = TerminalId::from(1);
        let mut app = app_in(WindowMode::Single);
        app.show(split(SplitDir::Right, t, TerminalId::from(2)));
        app.focused = Some(t);
        // New Window's shortcut acts as New Workspace.
        app.run_action(Action::NewWindow);
        let launch = app.profiles.default_launch(&app.settings);
        assert_eq!(
            app.take_sent(),
            vec![ClientMsg::SwitchWorkspace {
                to: AttachTo::NewWorkspace {
                    cwd_from: Some(t),
                    name: None,
                },
                launch,
            }]
        );
        // Move Tab to New Window's does nothing.
        app.run_action(Action::MoveTabToNewWindow);
        assert_eq!(app.take_sent(), vec![]);
        assert!(
            app.windows
                .next_launch_for_test(Some("tok".into()))
                .is_none()
        );
    }

    #[test]
    fn quitting_or_a_gone_server_skips_the_flush() {
        assert!(flush_on_exit(false, Some(&ConnState::Ready)));
        assert!(
            flush_on_exit(false, Some(&ConnState::Closed)),
            "closed by its server: the moved tab still gets its window"
        );
        assert!(!flush_on_exit(true, Some(&ConnState::Ready)), "Quit All");
        assert!(!flush_on_exit(true, Some(&ConnState::Closed)), "Quit All");
        assert!(!flush_on_exit(false, Some(&ConnState::ServerGone)));
        assert!(!flush_on_exit(false, Some(&ConnState::Connecting)));
        assert!(!flush_on_exit(false, None));
    }
}
