//! Connections without a workspace (an empty window showing only the
//! Overview, and the tray helper), the Overview subscription, and who is
//! looking at a terminal.
//!
//! The Overview is built once per router iteration, when something it shows
//! may have changed (`overview_dirty`) and someone receives it: windows that
//! subscribed, and every observer (they are always subscribed). A view equal
//! to the last one published is not sent again.

use std::time::Instant;

use jetty_core::{TerminalId, WindowId};
use jetty_protocol::{AttachTo, ClientMsg, OverviewView, ServerMsg};

use super::Router;
use crate::client::ClientLink;
use crate::overview_view::overview_view;
use crate::view::{ViewInputs, session_views};

/// What a connection without a workspace is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Role {
    /// A window showing only the Overview until it picks a workspace.
    EmptyWindow,
    /// The tray helper: no window at all.
    Tray,
}

/// What the router knows about a connection without a workspace.
pub(super) struct Observer {
    pub(super) link: ClientLink,
    pub(super) role: Role,
    /// The terminal its Overview previews, if any.
    pub(super) preview: Option<TerminalId>,
    /// Whether the window has focus (`ClientMsg::WindowFocused`).
    pub(super) focused: bool,
    /// When the window last gained focus.
    pub(super) focused_at: Option<Instant>,
    /// It said goodbye (`Detach`) before leaving, so it is not restarted.
    #[expect(
        dead_code,
        reason = "set by an observer's Detach and read when the tray helper leaves, neither handled yet"
    )]
    pub(super) goodbye: bool,
}

impl Router {
    /// A connection without a workspace attached: no model change. It gets
    /// the Recently closed list and a first Overview, and is subscribed from
    /// now on. It counts as a client for the server's start (an observer
    /// alone does not keep a server without terminals alive).
    pub(super) fn attach_observer(&mut self, link: ClientLink) {
        let w = link.window;
        let role = if link.attach == AttachTo::Tray {
            Role::Tray
        } else {
            Role::EmptyWindow
        };
        self.had_client = true;
        let closed = session_views(self.model.recently_closed());
        let ok = link.out.msg(ServerMsg::ClosedSessions(closed))
            && link.out.overview(self.overview_now());
        self.observers.insert(
            w,
            Observer {
                link,
                role,
                preview: None,
                focused: false,
                focused_at: None,
                goodbye: false,
            },
        );
        tracing::info!(window = w.get(), ?role, "observer attached");
        if !ok {
            self.remove_observer(w);
        }
    }

    /// Forgets observer `w` and ends its connection. Returns whether it was
    /// one.
    pub(super) fn remove_observer(&mut self, w: WindowId) -> bool {
        let Some(o) = self.observers.remove(&w) else {
            return false;
        };
        o.link.stream.shutdown();
        // A focused empty window may have been looking at its preview.
        self.overview_dirty = true;
        tracing::info!(window = w.get(), "observer removed");
        true
    }

    /// The server is exiting: every observer is told its window is closed.
    pub(super) fn close_observers(&mut self) {
        let observers = std::mem::take(&mut self.observers);
        for (w, o) in observers {
            self.close_link(w, o.link);
        }
    }

    /// A command from observer `w`. Commands that act on a workspace are
    /// ignored: it has none.
    pub(super) fn observer_command(&mut self, w: WindowId, msg: &ClientMsg) {
        match *msg {
            // Always subscribed: `on` asks for a fresh view, `off` is ignored.
            ClientMsg::SubscribeOverview { on: true } => self.send_fresh_overview(w),
            ClientMsg::WindowFocused { focused } => self.window_focused(w, focused),
            _ => {}
        }
    }

    /// Window `w` starts or stops receiving the Overview; starting sends a
    /// fresh view at once.
    pub(super) fn subscribe_overview(&mut self, w: WindowId, on: bool) {
        let Some(c) = self.clients.get_mut(&w) else {
            return;
        };
        c.subscribed = on;
        if on {
            self.send_fresh_overview(w);
        }
    }

    /// Window `w` (with or without a workspace) gained or lost focus.
    pub(super) fn window_focused(&mut self, w: WindowId, focused: bool) {
        let at = focused.then(Instant::now);
        if let Some(c) = self.clients.get_mut(&w) {
            c.focused = focused;
            c.focused_at = at.or(c.focused_at);
        } else if let Some(o) = self.observers.get_mut(&w) {
            o.focused = focused;
            o.focused_at = at.or(o.focused_at);
        } else {
            return;
        }
        self.overview_dirty = true;
    }

    /// Whether someone is looking at terminal `t`: a focused window shows
    /// it in its active tab (or as its shown scratch), or a focused window
    /// with its Overview open, or a focused empty window, previews it.
    pub(super) fn looking(&self, t: TerminalId) -> bool {
        self.clients.values().any(|c| {
            c.focused && (c.visible.contains(&t) || (c.subscribed && c.preview == Some(t)))
        }) || self
            .observers
            .values()
            .any(|o| o.role == Role::EmptyWindow && o.focused && o.preview == Some(t))
    }

    /// Whether anyone receives the Overview.
    fn has_subscribers(&self) -> bool {
        !self.observers.is_empty() || self.clients.values().any(|c| c.subscribed)
    }

    /// The Overview as it stands.
    fn overview_now(&self) -> OverviewView {
        let terms = &self.terms;
        let inputs = ViewInputs {
            cwd_of: &|t| terms.get(&t).and_then(|h| h.cwd()),
            status: &self.status,
        };
        overview_view(
            &self.model,
            &inputs,
            &|t| self.looking(t),
            &|t| self.status.foreground_is_shell(t) == Some(false),
            self.desktop,
        )
    }

    /// Sends connection `w` the Overview as it stands.
    fn send_fresh_overview(&mut self, w: WindowId) {
        let view = self.overview_now();
        self.send_overview(&[w], &view);
    }

    /// Once per router iteration: when something the Overview shows may have
    /// changed and anyone receives it, builds one view and sends it to every
    /// subscriber, unless it equals the last one sent.
    pub(super) fn publish_overview(&mut self) {
        if !std::mem::take(&mut self.overview_dirty) {
            return;
        }
        if !self.has_subscribers() {
            self.last_overview = None;
            return;
        }
        let view = self.overview_now();
        if self.last_overview.as_ref() == Some(&view) {
            return;
        }
        let to: Vec<WindowId> = self
            .clients
            .iter()
            .filter(|(_, c)| c.subscribed)
            .map(|(w, _)| *w)
            .chain(self.observers.keys().copied())
            .collect();
        self.send_overview(&to, &view);
        self.last_overview = Some(view);
    }

    /// Queues `view` for each of `to` (windows or observers); one whose
    /// session has ended is dropped.
    fn send_overview(&mut self, to: &[WindowId], view: &OverviewView) {
        for &w in to {
            let out = match (self.clients.get(&w), self.observers.get(&w)) {
                (Some(c), _) => &c.link.out,
                (None, Some(o)) => &o.link.out,
                (None, None) => continue,
            };
            if !out.overview(view.clone()) {
                // Observers too: `detach` removes them.
                self.drop_overflowed(w);
            }
        }
    }

    /// Sends `msg` to every observer; one whose queue refuses it is dropped.
    pub(super) fn tell_observers(&mut self, msg: &ServerMsg) {
        let full: Vec<WindowId> = self
            .observers
            .iter()
            .filter(|(_, o)| !o.link.out.msg(msg.clone()))
            .map(|(w, _)| *w)
            .collect();
        for w in full {
            self.remove_observer(w);
        }
    }
}
