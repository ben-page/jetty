//! Connections without a workspace (an empty window showing only the
//! Overview, and the tray helper), the Overview subscription, previews, and
//! who is looking at a terminal.
//!
//! The Overview is built once per router iteration, when something it shows
//! may have changed (`overview_dirty`) and someone receives it: windows that
//! subscribed, and every observer (they are always subscribed). A view equal
//! to the last one published is sent only to subscribers that just asked for
//! it (`fresh_overview`).
//!
//! A preview streams a terminal to a connection that does not show it: a
//! window with its Overview open, or an empty window. The terminal then counts
//! as visible, and the connection may type into it and resize it, but
//! never scrolls or clicks it: those stay with the window showing it. A window
//! may also preview a terminal of its own workspace; one it shows is not
//! streamed again. While a window's Overview is open, its panes count as
//! hidden and only its preview as shown (#128).
//!
//! A preview's resize of a terminal outside its window's workspace makes that
//! window the terminal's size holder (`preview_holds`); the latest such resize
//! wins. The hold ends when the holder releases it (`ReleasePreviewSize`), its
//! preview moves away, or it leaves; the window then showing the terminal, if
//! another, gets `SizeReleased` and sends its own size again. The server keeps
//! no sizes, and the owning window's own resizes apply as before.

use std::collections::BTreeMap;
use std::time::Instant;

use jetty_core::{TerminalId, WindowId, WorkspaceId};
use jetty_protocol::{
    AttachTo, ClientMsg, ClientPrefs, LaunchSpec, OverviewView, ServerMsg, WindowModeView,
};

use super::launch::{launch_of, path_of};
use super::overview_actions::is_row_action;
use super::status::publish_visibility;
use super::{Carried, Client, Router, shown_set, stream, streamed_set};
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
    /// The terminal its Overview previews, if any (an empty window only):
    /// all its session streams.
    pub(super) preview: Option<TerminalId>,
    /// Whether the window has focus (`ClientMsg::WindowFocused`).
    pub(super) focused: bool,
    /// When the window last gained focus.
    pub(super) focused_at: Option<Instant>,
    /// It said goodbye (`Detach`) before leaving.
    pub(super) goodbye: bool,
    /// An empty window's workspace preferences, kept for when it shows one.
    pub(super) prefs: ClientPrefs,
}

/// Whether a connection other than `w` counts terminal `t` as shown: a
/// window showing it (see `shown_set`), or an empty window previewing it.
pub(super) fn shown_elsewhere<'a>(
    clients: &'a BTreeMap<WindowId, Client>,
    observers: &'a BTreeMap<WindowId, Observer>,
    w: WindowId,
) -> impl Fn(TerminalId) -> bool + 'a {
    move |t| {
        clients.iter().any(|(o, c)| *o != w && c.shown.contains(&t))
            || observers
                .iter()
                .any(|(o, ob)| *o != w && ob.preview == Some(t))
    }
}

impl Router {
    /// A connection without a workspace attached: no model change. It gets
    /// the Recently closed list, a first Overview at the end of this router
    /// iteration, and (an empty window) a held desktop hint; it is
    /// subscribed from now on. It counts as a client for the server's start;
    /// an empty window, never the tray, keeps a server without terminals
    /// alive while it is open (ADR-0035, `Router::keeping_alive`).
    pub(super) fn attach_observer(&mut self, link: ClientLink) {
        let w = link.window;
        let role = if link.attach == AttachTo::Tray {
            Role::Tray
        } else {
            Role::EmptyWindow
        };
        self.had_client = true;
        self.observers.insert(
            w,
            Observer {
                link,
                role,
                preview: None,
                focused: false,
                focused_at: None,
                goodbye: false,
                prefs: ClientPrefs::default(),
            },
        );
        tracing::info!(window = w.get(), ?role, "observer attached");
        let closed = session_views(self.model.recently_closed());
        self.send(w, ServerMsg::ClosedSessions(closed));
        self.want_fresh_overview(w);
        if role == Role::EmptyWindow {
            self.give_held_hint(w);
        }
    }

    /// How many empty windows (observers that are not the tray) are open.
    pub(super) fn empty_windows(&self) -> usize {
        self.observers
            .values()
            .filter(|o| o.role == Role::EmptyWindow)
            .count()
    }

    /// Forgets observer `w` and ends its connection. Returns whether it was
    /// one.
    pub(super) fn remove_observer(&mut self, w: WindowId) -> bool {
        let Some(o) = self.observers.remove(&w) else {
            return false;
        };
        self.end_preview_holds_of(w);
        let preview = o.preview.as_slice();
        self.damage.set_shown(&o.link.damage, preview, &[], None);
        let now = self.since_start();
        let elsewhere = shown_elsewhere(&self.clients, &self.observers, w);
        publish_visibility(&mut self.status, elsewhere, (preview, &[]), now);
        o.link.stream.shutdown();
        // A focused empty window may have been looking at its preview.
        self.overview_dirty = true;
        tracing::info!(window = w.get(), goodbye = o.goodbye, "observer removed");
        true
    }

    /// The server is exiting: every observer is told its window is closed.
    pub(super) fn close_observers(&mut self) {
        let observers = std::mem::take(&mut self.observers);
        for (w, o) in observers {
            self.close_link(w, o.link);
        }
    }

    /// A command from observer `w`. Both roles may subscribe, report focus,
    /// leave, reveal a terminal, raise a workspace's window, set attention,
    /// ask for the Overview and reopen a closed session; the tray reports
    /// desktop services; an empty window also previews and types into
    /// terminals, takes row actions, chooses a workspace and may quit
    /// everything. The rest is ignored: it has no workspace. An empty window
    /// also resizes its preview and releases that size.
    pub(super) fn observer_command(&mut self, w: WindowId, msg: ClientMsg) {
        let Some(role) = self.observers.get(&w).map(|o| o.role) else {
            return;
        };
        match msg {
            // Always subscribed: `on` asks for a fresh view, `off` is ignored.
            ClientMsg::SubscribeOverview { on: true } => self.want_fresh_overview(w),
            ClientMsg::WindowFocused { focused } => self.window_focused(w, focused),
            ClientMsg::Detach => {
                if let Some(o) = self.observers.get_mut(&w) {
                    o.goodbye = true;
                }
                if role == Role::Tray {
                    self.helper.said_goodbye();
                }
                self.remove_observer(w);
            }
            ClientMsg::Reveal {
                term,
                activation_token,
            } => self.reveal(w, term.into(), activation_token),
            ClientMsg::RaiseWorkspace {
                workspace,
                activation_token,
            } => self.raise_workspace(w, workspace.into(), activation_token),
            ClientMsg::SetAttention { term, attention } => {
                self.set_attention(term.into(), attention);
            }
            ClientMsg::ShowOverview {
                activation_token,
                request,
            } => self.show_overview(w, activation_token, request),
            ClientMsg::ReopenClosed {
                session,
                rerun,
                launch,
            } => self.reopen_detached(w, session.into(), rerun, launch.as_ref().map(launch_of)),
            ClientMsg::DesktopServices {
                tray_host,
                notification_service,
                hint,
            } if role == Role::Tray => self.desktop_services(tray_host, notification_service, hint),
            msg if role == Role::EmptyWindow => self.empty_window_command(w, msg),
            // Queries (`Span`, `Search`, `LinkAt`, …) name a workspace's terminal: neither this nor
            // `empty_window_command` answers them.
            _ => {}
        }
    }

    /// What only an empty window may do.
    fn empty_window_command(&mut self, w: WindowId, msg: ClientMsg) {
        match msg {
            ClientMsg::Preview { term } => self.set_preview(w, term.map(Into::into)),
            // `Default` is ignored, as from a window (the wire's contract).
            ClientMsg::SwitchWorkspace { to, launch } if !matches!(to, AttachTo::Default) => {
                self.attach_empty_window(w, &to, launch.as_ref());
            }
            ClientMsg::EndWorkspace { workspace } => self.end_workspace(w, workspace.into()),
            ClientMsg::SetPrefs(p) => {
                if let Some(o) = self.observers.get_mut(&w) {
                    o.prefs = p;
                }
            }
            // "Close All…" from the tray confirms in an empty window when no
            // window is open.
            ClientMsg::QuitAll => {
                tracing::info!(window = w.get(), "quit all requested from an empty window");
                let fx = self.quit_all_clearing();
                self.apply(fx);
            }
            // Limited to its preview there, except Clear all; a release ends only its own hold.
            msg @ (ClientMsg::Input { .. }
            | ClientMsg::Paste { .. }
            | ClientMsg::MarkSeen { .. }
            | ClientMsg::MarkAllSeen
            | ClientMsg::Resize { .. }
            | ClientMsg::ReleasePreviewSize { .. }) => {
                self.terminal_command(w, msg);
            }
            msg if is_row_action(&msg) => self.row_action(w, msg),
            _ => {}
        }
    }

    /// Empty window `w` chose a workspace (`SwitchWorkspace`): a
    /// detached one, or a new one with one tab running `launch` (its folder
    /// as for `Attach`); or, for a plain launch's handoff (`Default`), the
    /// most recently detached one, else a new one. It then becomes a window
    /// (same id, same connection) and gets its workspace view. A workspace
    /// shown in another window, or gone, is refused with a notice and `w`
    /// stays empty.
    pub(super) fn attach_empty_window(
        &mut self,
        w: WindowId,
        to: &AttachTo,
        launch: Option<&LaunchSpec>,
    ) {
        if !self.observers.contains_key(&w) {
            return;
        }
        let mut notice = None;
        let attached = match to {
            AttachTo::Workspace(id) => {
                let ws = WorkspaceId::from(*id);
                let Some(fx) = self.model.attach_window_to(w, ws) else {
                    let text = self.model.workspace(ws).map_or_else(
                        || "That workspace is closed.".to_owned(),
                        |wk| format!("{} is open in another window.", wk.name),
                    );
                    self.send(w, ServerMsg::Notice { text });
                    return;
                };
                Some((ws, fx))
            }
            AttachTo::NewWorkspace { cwd_from, name } => {
                let cwd = self.new_workspace_cwd(launch, *cwd_from);
                let launch = launch.map_or_default(launch_of);
                self.new_named_workspace(name.as_deref(), |m| {
                    m.attach_window_to_new(w, cwd, launch)
                })
            }
            AttachTo::Default => self
                .attach_default(
                    w,
                    launch.and_then(path_of),
                    launch.map_or_default(launch_of),
                )
                .map(|(ws, fx, said)| {
                    notice = said;
                    (ws, fx)
                }),
            _ => return,
        };
        // `w` is an empty window (an observer), so the model shows nothing in it and never refuses here.
        let Some((ws, fx)) = attached else {
            tracing::warn!(
                window = w.get(),
                "the model refused to show a workspace in an empty window"
            );
            return;
        };
        let Some(o) = self.observers.remove(&w) else {
            return;
        };
        tracing::info!(
            window = w.get(),
            workspace = ws.get(),
            "empty window shows a workspace"
        );
        let carried = Carried {
            prefs: o.prefs,
            // Its Overview is open until it says otherwise.
            subscribed: true,
            preview: o.preview,
            focused: o.focused,
            focused_at: o.focused_at,
        };
        self.register_client(w, o.link, ws, fx, carried);
        if let Some(text) = notice {
            self.send(w, ServerMsg::Notice { text });
        }
    }

    /// How a workspace reaches connection `w` when it asked for one that is
    /// detached ([`deliver`](Self::deliver)): a window by its mode, an empty
    /// window in place (as in switcher mode, or single window mode when its
    /// prefs say so), the tray by opening a window (as in window mode).
    pub(super) fn delivery_mode(&self, w: WindowId) -> Option<WindowModeView> {
        match (self.clients.get(&w), self.observers.get(&w)) {
            (Some(c), _) => Some(c.prefs.window_mode),
            (None, Some(o)) => match o.role {
                Role::EmptyWindow if o.prefs.window_mode == WindowModeView::Single => {
                    Some(WindowModeView::Single)
                }
                Role::EmptyWindow => Some(WindowModeView::Switcher),
                Role::Tray => Some(WindowModeView::Window),
            },
            (None, None) => None,
        }
    }

    /// Whether connection `w` is the tray helper.
    pub(super) fn is_tray(&self, w: WindowId) -> bool {
        self.observers.get(&w).is_some_and(|o| o.role == Role::Tray)
    }

    /// Whether any window (with a workspace or empty) is in single window
    /// mode, by the prefs it sent.
    pub(super) fn any_single_window(&self) -> bool {
        let single = |p: &ClientPrefs| p.window_mode == WindowModeView::Single;
        self.clients.values().any(|c| single(&c.prefs))
            || self
                .observers
                .values()
                .any(|o| o.role == Role::EmptyWindow && single(&o.prefs))
    }

    /// Window `w` starts or stops receiving the Overview; starting sends a
    /// fresh view, stopping ends its preview. Its panes count as hidden
    /// while it receives it, and as shown again once it stops.
    pub(super) fn subscribe_overview(&mut self, w: WindowId, on: bool) {
        let Some(c) = self.clients.get_mut(&w) else {
            return;
        };
        c.subscribed = on;
        if on {
            let shown = shown_set(&c.visible, c.preview, on);
            self.publish_shown(w, shown);
            self.want_fresh_overview(w);
        } else {
            // Publishes its panes as shown, with the preview gone.
            self.set_preview(w, None);
        }
    }

    /// Connection `w` previews `term` (or nothing): a subscribed window or an
    /// empty window. Its session streams the terminal (a full update, then
    /// damage) unless its window shows it already, and the terminal counts
    /// as visible. An unknown or exited terminal clears the preview. A preview
    /// that moves away ends the window's hold on its old terminal's size.
    pub(super) fn set_preview(&mut self, w: WindowId, term: Option<TerminalId>) {
        let term = term.filter(|t| self.terms.contains_key(t));
        let now = self.since_start();
        let old = match (self.clients.get(&w), self.observers.get(&w)) {
            (Some(c), _) => c.preview,
            (None, Some(o)) => o.preview,
            (None, None) => None,
        };
        if let Some(c) = self.clients.get(&w) {
            if !c.subscribed && term.is_some() {
                return;
            }
            let shown = shown_set(&c.visible, term, c.subscribed);
            let (streamed, only) = streamed_set(&c.visible, term);
            self.publish_shown(w, shown);
            if let Some(c) = self.clients.get_mut(&w) {
                c.preview = term;
            }
            self.stream(w, streamed, only);
        } else if let Some(o) = self
            .observers
            .get(&w)
            .filter(|o| o.role == Role::EmptyWindow && o.preview != term)
        {
            let (old, new) = (o.preview.as_slice(), term.as_slice());
            let elsewhere = shown_elsewhere(&self.clients, &self.observers, w);
            publish_visibility(&mut self.status, elsewhere, (old, new), now);
            stream(&self.damage, &self.terms, &o.link, (old, new), term);
            if let Some(o) = self.observers.get_mut(&w) {
                o.preview = term;
            }
        } else {
            return;
        }
        if let Some(old) = old.filter(|o| term != Some(*o)) {
            self.end_preview_hold(w, old);
        }
        // Whether someone looks at it may have changed.
        self.overview_dirty = true;
    }

    /// Connection `w`'s preview resized terminal `t`, which its window's
    /// workspace does not hold: `w` holds `t`'s size from now on, in place of
    /// any earlier holder.
    pub(super) fn hold_preview_size(&mut self, w: WindowId, t: TerminalId) {
        self.preview_holds.insert(t, w);
    }

    /// Ends connection `w`'s hold on terminal `t`'s size; nothing when another
    /// connection (or none) holds it. The window whose workspace holds `t` now,
    /// if there is one and it is not `w`, is told so and sends its own size
    /// again. Queued without blocking (ADR-0011).
    pub(super) fn end_preview_hold(&mut self, w: WindowId, t: TerminalId) {
        if self.preview_holds.get(&t) != Some(&w) {
            return;
        }
        self.preview_holds.remove(&t);
        if let Some(owner) = self.holder_of(t).filter(|o| *o != w) {
            self.send(owner, ServerMsg::SizeReleased { term: t.into() });
        }
    }

    /// Connection `w` left: every hold it has ends.
    pub(super) fn end_preview_holds_of(&mut self, w: WindowId) {
        let held: Vec<TerminalId> = self
            .preview_holds
            .iter()
            .filter(|(_, h)| **h == w)
            .map(|(t, _)| *t)
            .collect();
        for t in held {
            self.end_preview_hold(w, t);
        }
    }

    /// Terminal `t` ended: no connection previews it or holds its size any
    /// more. Its hold is dropped first, so nobody is told about a terminal
    /// that is gone.
    pub(super) fn forget_previews(&mut self, t: TerminalId) {
        self.preview_holds.remove(&t);
        let previewing: Vec<WindowId> = self
            .clients
            .iter()
            .filter(|(_, c)| c.preview == Some(t))
            .map(|(w, _)| *w)
            .chain(
                self.observers
                    .iter()
                    .filter(|(_, o)| o.preview == Some(t))
                    .map(|(w, _)| *w),
            )
            .collect();
        for w in previewing {
            self.set_preview(w, None);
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

    /// The window (with a workspace or empty) that gained focus most
    /// recently; one that never reported focus counts as the oldest. `None`
    /// with no window open (the tray is not one).
    pub(super) fn last_focused_window(&self) -> Option<WindowId> {
        let windows = self.clients.iter().map(|(w, c)| (c.focused_at, *w));
        let empty = self
            .observers
            .iter()
            .filter(|(_, o)| o.role == Role::EmptyWindow)
            .map(|(w, o)| (o.focused_at, *w));
        windows.chain(empty).max().map(|(_, w)| w)
    }

    /// Whether someone is looking at terminal `t`: a focused window shows
    /// it in its active tab (or as its shown scratch) with its Overview
    /// closed, or a focused window with its Overview open, or a focused
    /// empty window, previews it.
    pub(super) fn looking(&self, t: TerminalId) -> bool {
        self.clients
            .values()
            .any(|c| c.focused && c.shown.contains(&t))
            || self
                .observers
                .values()
                .any(|o| o.role == Role::EmptyWindow && o.focused && o.preview == Some(t))
    }

    /// Whether anyone receives the Overview.
    fn has_subscribers(&self) -> bool {
        !self.observers.is_empty() || self.clients.values().any(|c| c.subscribed)
    }

    /// Whether connection `w` receives the Overview.
    fn is_subscriber(&self, w: WindowId) -> bool {
        self.observers.contains_key(&w) || self.clients.get(&w).is_some_and(|c| c.subscribed)
    }

    /// Subscriber `w` gets the Overview at the next publish, even if it did
    /// not change.
    fn want_fresh_overview(&mut self, w: WindowId) {
        if !self.fresh_overview.contains(&w) {
            self.fresh_overview.push(w);
        }
        self.overview_dirty = true;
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

    /// Once per router iteration: when something the Overview shows may have
    /// changed and anyone receives it, builds one view and sends it to every
    /// subscriber, unless it equals the last one sent; then only subscribers
    /// that asked for a fresh view get it.
    pub(super) fn publish_overview(&mut self) {
        if !std::mem::take(&mut self.overview_dirty) {
            return;
        }
        let fresh = std::mem::take(&mut self.fresh_overview);
        if !self.has_subscribers() {
            self.last_overview = None;
            return;
        }
        let view = self.overview_now();
        let to: Vec<WindowId> = if self.last_overview.as_ref() == Some(&view) {
            fresh
                .into_iter()
                .filter(|w| self.is_subscriber(*w))
                .collect()
        } else {
            self.clients
                .iter()
                .filter(|(_, c)| c.subscribed)
                .map(|(w, _)| *w)
                .chain(self.observers.keys().copied())
                .collect()
        };
        for w in to {
            if self
                .outbox(w)
                .is_some_and(|out| !out.overview(view.clone()))
            {
                // Observers too: `detach` removes them.
                self.drop_overflowed(w);
            }
        }
        self.last_overview = Some(view);
    }

    /// Sends `msg` to every observer; one whose queue refuses it is dropped.
    pub(super) fn tell_observers(&mut self, msg: &ServerMsg) {
        self.tell_observers_where(msg, |_| true);
    }

    /// Sends `msg` to every tray helper; one whose queue refuses it is
    /// dropped.
    pub(super) fn tell_trays(&mut self, msg: &ServerMsg) {
        self.tell_observers_where(msg, |o| o.role == Role::Tray);
    }

    fn tell_observers_where(&mut self, msg: &ServerMsg, pick: impl Fn(&Observer) -> bool) {
        let full: Vec<WindowId> = self
            .observers
            .iter()
            .filter(|(_, o)| pick(o) && !o.link.out.msg(msg.clone()))
            .map(|(w, _)| *w)
            .collect();
        for w in full {
            self.drop_overflowed(w);
        }
    }
}
