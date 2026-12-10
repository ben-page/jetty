//! Raising windows: this window when the server asks (`Raise`), the window
//! showing a terminal or workspace the Overview opens (`Reveal` or
//! `RaiseWorkspace` with an activation token from this window), and
//! reporting this window's focus (`WindowFocused`).
//!
//! On Wayland a window cannot raise itself without a token, and winit's own
//! tokens carry no input serial, so compositors with focus stealing
//! prevention ignore them. The window keeps a
//! [`jetty_platform::WaylandSession`] (created at its first frame; `None` on
//! X11; [`can_activate`](jetty_platform::WaylandSession::can_activate) is
//! false without `xdg_activation_v1`): its tokens carry the latest input serial
//! on this window, and it activates this window with a token another one
//! obtained. It runs on eframe's thread only, is pumped once per frame, and
//! is closed when the window closes. It is also the window's key tap
//! ([`RaiseUi::key_tap`], ADR-0033).

use std::time::Instant;

use jetty_platform::{KeyTap, WaylandSession};
use jetty_protocol::{
    ClientMsg, OverviewRequest, ServerMsg, TerminalId, WorkspaceId, valid_activation_token,
};

use super::windows::{TOKEN_POLL, TOKEN_WAIT};
use super::{ClientApp, WindowTarget};
use crate::ConnState;

/// The window's side of raising.
#[derive(Default)]
pub(super) struct RaiseUi {
    /// The Wayland session; `None` until the first frame, on X11, or once
    /// closed.
    wayland: Option<WaylandSession>,
    /// Whether creating the session was tried (once per window).
    tried: bool,
    /// A `Raise` to carry out, the latest one winning.
    raise: Option<PendingRaise>,
    /// A `Reveal` or `RaiseWorkspace` waiting for its token.
    reveal: RevealWait,
    /// What was last reported with `WindowFocused`.
    focus: FocusReport,
}

impl RaiseUi {
    /// Forgets what belongs to a server that is gone (its terminal ids and
    /// raises); the next connection gets this window's focus again.
    pub(super) fn reset(&mut self) {
        self.raise = None;
        self.reveal = RevealWait::default();
        self.focus = FocusReport::default();
    }

    /// The key tap: the Wayland session's when there is a session, else
    /// `other` (the app's `NoKeyTap`, or a test's tap).
    pub(super) fn key_tap<'a>(&'a mut self, other: &'a mut dyn KeyTap) -> &'a mut dyn KeyTap {
        match &mut self.wayland {
            Some(session) => session.keys(),
            None => other,
        }
    }
}

/// A `Raise` the window has not carried out yet.
struct PendingRaise {
    /// Its activation token.
    token: Option<String>,
}

/// What the server summons this window to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Summons {
    /// Come to the front (`Raise`), with this activation token.
    Raise(Option<String>),
    /// Open the Overview here (`OverviewRequest`: the tray's Open Overview
    /// or Close All… reached this window).
    OpenOverlay(OverviewRequest),
    /// Open a window showing only the Overview (`OpenOverview`: there is no
    /// window to show it in).
    Launch(WindowTarget),
}

/// What `msg` summons this window to do, if it is a raise or an Overview
/// request.
pub(super) fn summons(msg: ServerMsg) -> Option<Summons> {
    match msg {
        ServerMsg::Raise { activation_token } => Some(Summons::Raise(activation_token)),
        ServerMsg::OverviewRequest(request) => Some(Summons::OpenOverlay(request)),
        ServerMsg::OpenOverview { request } => {
            Some(Summons::Launch(WindowTarget::Overview { request }))
        }
        _ => None,
    }
}

/// How this window is raised for a `Raise`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum RaisePlan {
    /// Activate this window with the token, then ask for focus.
    Activate(String),
    /// Ask for the user's attention; the desktop decides (no token, or no
    /// activation to use one).
    Attention,
}

/// How to carry out `Raise { activation_token: token }`: activation with a
/// valid token when this window can activate, else a request for
/// attention.
pub(super) fn raise_plan(token: Option<String>, can_activate: bool) -> RaisePlan {
    match token {
        Some(t) if can_activate && is_token(&t) => RaisePlan::Activate(t),
        _ => RaisePlan::Attention,
    }
}

/// Whether `t` may be passed on: the protocol's rule, and not empty (an
/// empty token is no token).
fn is_token(t: &str) -> bool {
    !t.is_empty() && valid_activation_token(t)
}

/// What the Overview brings to the front in another window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Bring {
    /// A terminal (`Reveal`): its tab is selected and it is focused.
    Terminal(TerminalId),
    /// A workspace's window as it is (`RaiseWorkspace`).
    Workspace(WorkspaceId),
}

impl Bring {
    /// The message that brings it, with `activation_token`.
    fn msg(self, activation_token: Option<String>) -> ClientMsg {
        match self {
            Self::Terminal(term) => ClientMsg::Reveal {
                term,
                activation_token,
            },
            Self::Workspace(workspace) => ClientMsg::RaiseWorkspace {
                workspace,
                activation_token,
            },
        }
    }
}

/// A `Reveal` or `RaiseWorkspace` waiting for its activation token: asked
/// for at the click or key, sent with the token when it arrives or without
/// one after [`TOKEN_WAIT`]. A window with no workspace closes only after
/// its message is sent (`CloseWindow` follows the reveal).
#[derive(Default)]
pub(super) struct RevealWait {
    /// What to bring, and when its token was asked for (`None`: not yet).
    pending: Option<(Bring, Option<Instant>)>,
    /// The window closes once nothing is pending.
    close: bool,
}

impl RevealWait {
    /// Brings `target`. With `can_wait` (a session can ask for a token)
    /// it waits for one; without, its message goes now with none. Returns
    /// what to send now: also a pending one this replaces, without its
    /// token (the session keeps one request in flight).
    pub(super) fn start(&mut self, target: Bring, can_wait: bool) -> Vec<ClientMsg> {
        let mut now: Vec<ClientMsg> = self
            .pending
            .take()
            .map(|(b, _)| b.msg(None))
            .into_iter()
            .collect();
        if can_wait {
            self.pending = Some((target, None));
        } else {
            now.push(target.msg(None));
        }
        now
    }

    /// Whether to ask for a token now: a `Reveal` or `RaiseWorkspace` is
    /// pending and has not asked yet (marked asked at `now`).
    pub(super) fn token_request(&mut self, now: Instant) -> bool {
        match &mut self.pending {
            Some((_, at @ None)) => {
                *at = Some(now);
                true
            }
            _ => false,
        }
    }

    /// The message to send: with `token` once it arrives (one breaking the
    /// protocol's rule counts as none, sent at once), without one once
    /// [`TOKEN_WAIT`] has passed since asking. A token with nothing pending
    /// is dropped.
    pub(super) fn poll(&mut self, token: Option<String>, now: Instant) -> Option<ClientMsg> {
        let (target, asked) = self.pending?;
        if let Some(t) = token {
            self.pending = None;
            return Some(target.msg(Some(t).filter(|t| is_token(t))));
        }
        let at = asked?;
        if now.saturating_duration_since(at) < TOKEN_WAIT {
            return None;
        }
        self.pending = None;
        Some(target.msg(None))
    }

    /// Whether a `Reveal` or `RaiseWorkspace` waits for its token.
    pub(super) fn waiting(&self) -> bool {
        self.pending.is_some()
    }

    /// The window (with no workspace) is to close: `true` when it may close
    /// now; else it closes once the pending `Reveal` or `RaiseWorkspace` is
    /// sent ([`take_close`](Self::take_close)).
    pub(super) fn close_window(&mut self) -> bool {
        if self.pending.is_some() {
            self.close = true;
            false
        } else {
            true
        }
    }

    /// Whether the window closes now: it was to close and its `Reveal` or
    /// `RaiseWorkspace` has gone.
    pub(super) fn take_close(&mut self) -> bool {
        self.pending.is_none() && std::mem::take(&mut self.close)
    }
}

/// `WindowFocused`, sent once per change of focus and once after each
/// connection is ready.
#[derive(Default)]
pub(super) struct FocusReport {
    /// What the server was last told; `None` on a new connection.
    sent: Option<bool>,
}

impl FocusReport {
    /// The message for `focused`, when the connection is `ready` and the
    /// server has not been told this yet.
    pub(super) fn update(&mut self, focused: bool, ready: bool) -> Option<ClientMsg> {
        if !ready || self.sent == Some(focused) {
            return None;
        }
        self.sent = Some(focused);
        Some(ClientMsg::WindowFocused { focused })
    }
}

impl ClientApp {
    /// Carries out what the server summons this window to do (see
    /// [`summons`]).
    pub(super) fn summoned(&mut self, msg: ServerMsg) {
        match summons(msg) {
            Some(Summons::Raise(token)) => self.raise.raise = Some(PendingRaise { token }),
            Some(Summons::OpenOverlay(request)) => self.open_overview(request),
            Some(Summons::Launch(target)) => self.queue_launch(target),
            None => {}
        }
    }

    /// Whether this window can ask for and use activation tokens: a Wayland
    /// session whose compositor offers `xdg_activation_v1`.
    fn can_activate(&self) -> bool {
        self.raise
            .wayland
            .as_ref()
            .is_some_and(WaylandSession::can_activate)
    }

    /// From `logic`, first thing each frame: creates the Wayland session at the
    /// first frame, then dispatches its events (once per frame; eframe's
    /// loop has read them from the socket).
    pub(super) fn pump_wayland(&mut self, frame: &eframe::Frame) {
        if !std::mem::replace(&mut self.raise.tried, true) {
            self.raise.wayland = WaylandSession::new(frame)
                .inspect_err(|e| {
                    tracing::warn!(error = %e, "no Wayland session: no activation or key tap");
                })
                .ok()
                .flatten();
            tracing::debug!(
                session = self.raise.wayland.is_some(),
                activation = self.can_activate(),
                "window activation"
            );
        }
        if let Some(a) = &mut self.raise.wayland {
            a.pump(frame);
        }
    }

    /// From `logic`, after the server's messages (so the view a `Raise`
    /// follows is applied): raises this window for a `Raise` that arrived
    /// ([`raise_plan`]); a later `Raise` replaces an earlier one.
    pub(super) fn carry_out_raise(&mut self, frame: &eframe::Frame) {
        let Some(PendingRaise { token }) = self.raise.raise.take() else {
            return;
        };
        let plan = raise_plan(token, self.can_activate());
        let activated = match (&plan, &mut self.raise.wayland) {
            (RaisePlan::Activate(t), Some(a)) => a
                .activate(frame, t)
                .inspect_err(|e| tracing::warn!(error = %e, "could not activate the window"))
                .is_ok(),
            _ => false,
        };
        tracing::debug!(?plan, activated, "raising the window");
        let cmd = if activated {
            egui::ViewportCommand::Focus
        } else {
            egui::ViewportCommand::RequestUserAttention(egui::UserAttentionType::Informational)
        };
        self.ctx.send_viewport_cmd(cmd);
    }

    /// Raises the window showing `target` (the Overview's Open): asks for an
    /// activation token now, at the click or key, and sends the `Reveal` or
    /// `RaiseWorkspace` when it arrives (see
    /// [`reveal_tokens`](Self::reveal_tokens)). With no session (X11) it
    /// goes at once without one.
    pub(super) fn reveal_with_token(&mut self, target: Bring) {
        let can_wait = self.can_activate();
        for m in self.raise.reveal.start(target, can_wait) {
            self.send(m);
        }
    }

    /// Closes a window with no workspace once its `Reveal` or
    /// `RaiseWorkspace` (if one waits for its token) is sent.
    pub(super) fn close_after_reveal(&mut self) {
        if self.raise.reveal.close_window() {
            self.close_empty_window();
        }
    }

    /// From the end of `logic` and of `ui` (the frame of the click or key):
    /// asks for a pending reveal's token, takes a token that arrived, sends
    /// the `Reveal` or `RaiseWorkspace` (with its token, or without after
    /// [`TOKEN_WAIT`]), and closes the window if it waited for that. Keeps
    /// frames coming while a token is awaited: the session sees its answer
    /// only when a frame pumps it.
    pub(super) fn reveal_tokens(&mut self, frame: &eframe::Frame) {
        let now = Instant::now();
        if self.raise.reveal.token_request(now)
            && let Some(a) = &mut self.raise.wayland
        {
            a.request_token(frame);
        }
        // Taken every frame, so a late answer never serves a later reveal.
        let token = self
            .raise
            .wayland
            .as_mut()
            .and_then(|a| a.poll_token(frame));
        if let Some(m) = self.raise.reveal.poll(token, now) {
            self.send(m);
        }
        if self.raise.reveal.take_close() {
            self.close_empty_window();
        }
        if self.raise.reveal.waiting() {
            self.ctx.request_repaint_after(TOKEN_POLL);
        }
    }

    /// From `logic`: tells the server when this window's focus changes, and
    /// once each connection is ready.
    pub(super) fn report_focus(&mut self, ctx: &egui::Context) {
        let focused = super::window_has_focus(ctx);
        let ready = self.conn_state() == Some(ConnState::Ready);
        if let Some(m) = self.raise.focus.update(focused, ready) {
            self.send(m);
        }
    }

    /// From `logic`: the window is closing (a close request is in this
    /// frame's input, from the user or from a `Close` sent earlier): the
    /// Wayland session releases its Wayland objects while the display is still
    /// live (a plain drop would leak them).
    pub(super) fn close_wayland_if_closing(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        if ctx.input(|i| i.viewport().close_requested())
            && let Some(a) = self.raise.wayland.take()
        {
            a.close(frame);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    /// Nothing to send now.
    const NONE: Vec<ClientMsg> = Vec::new();

    fn t(n: u64) -> Bring {
        Bring::Terminal(TerminalId::from(n))
    }

    fn reveal(target: Bring, activation_token: Option<String>) -> ClientMsg {
        target.msg(activation_token)
    }

    #[test]
    fn raise_without_token_asks_for_attention() {
        assert_eq!(raise_plan(None, true), RaisePlan::Attention);
        assert_eq!(raise_plan(None, false), RaisePlan::Attention);
        // A token but no session (X11): attention.
        assert_eq!(raise_plan(Some("tok".into()), false), RaisePlan::Attention);
        // A token breaking the protocol's rule, or empty: as none.
        for bad in ["", "a b", "é", &"a".repeat(257)] {
            assert_eq!(
                raise_plan(Some(bad.to_owned()), true),
                RaisePlan::Attention,
                "{bad:?}"
            );
        }
        assert_eq!(
            raise_plan(Some("tok-1".into()), true),
            RaisePlan::Activate("tok-1".into())
        );
    }

    #[test]
    fn token_request_waits_then_sends() {
        let t0 = Instant::now();
        let ms = Duration::from_millis;
        let mut w = RevealWait::default();
        // With activation: nothing goes until the token arrives.
        assert_eq!(w.start(t(3), true), NONE);
        assert!(w.waiting());
        assert_eq!(w.poll(None, t0 + TOKEN_WAIT), None, "has not asked yet");
        assert!(w.token_request(t0), "asks once");
        assert!(!w.token_request(t0 + ms(10)), "one request per reveal");
        assert_eq!(w.poll(None, t0 + ms(100)), None, "still waiting");
        assert_eq!(
            w.poll(Some("tok".into()), t0 + ms(120)),
            Some(reveal(t(3), Some("tok".into())))
        );
        assert!(!w.waiting());
        assert_eq!(w.poll(Some("late".into()), t0 + ms(130)), None, "dropped");

        // No token in time: sent without one after TOKEN_WAIT.
        assert_eq!(w.start(t(4), true), NONE);
        assert!(w.token_request(t0));
        assert_eq!(w.poll(None, t0 + TOKEN_WAIT.saturating_sub(ms(1))), None);
        assert_eq!(w.poll(None, t0 + TOKEN_WAIT), Some(reveal(t(4), None)));

        // A token breaking the rule is no token, sent at once.
        assert_eq!(w.start(t(5), true), NONE);
        assert!(w.token_request(t0));
        assert_eq!(
            w.poll(Some("bad token".into()), t0 + ms(5)),
            Some(reveal(t(5), None))
        );

        // A second reveal replaces the first, which goes without its token.
        assert_eq!(w.start(t(6), true), NONE);
        assert!(w.token_request(t0));
        assert_eq!(w.start(t(7), true), vec![reveal(t(6), None)]);
        assert!(w.token_request(t0), "the new reveal asks again");
        assert_eq!(
            w.poll(Some("tok-7".into()), t0 + ms(5)),
            Some(reveal(t(7), Some("tok-7".into())))
        );

        // No session (X11): at once, without a token.
        assert_eq!(w.start(t(8), false), vec![reveal(t(8), None)]);
        assert!(!w.waiting());
        assert!(!w.token_request(t0));
    }

    #[test]
    fn a_workspace_is_raised_with_its_token() {
        let t0 = Instant::now();
        let mut w = RevealWait::default();
        let ws = Bring::Workspace(WorkspaceId::from(4));
        assert_eq!(w.start(ws, true), NONE);
        assert!(w.token_request(t0));
        assert_eq!(
            w.poll(Some("tok".into()), t0),
            Some(ClientMsg::RaiseWorkspace {
                workspace: WorkspaceId::from(4),
                activation_token: Some("tok".into()),
            })
        );
        // No session: at once, without a token.
        assert_eq!(
            w.start(ws, false),
            vec![ClientMsg::RaiseWorkspace {
                workspace: WorkspaceId::from(4),
                activation_token: None,
            }]
        );
    }

    #[test]
    fn open_elsewhere_closes_an_empty_window() {
        let t0 = Instant::now();
        let mut w = RevealWait::default();
        // The Overview's Open on a terminal shown in another window, from a
        // window with no workspace: RevealWithToken, then CloseWindow.
        assert_eq!(w.start(t(3), true), NONE);
        assert!(!w.close_window(), "waits for the Reveal");
        assert!(!w.take_close());
        assert!(w.token_request(t0));
        assert!(!w.take_close(), "the token has not arrived");
        assert_eq!(
            w.poll(Some("tok".into()), t0),
            Some(reveal(t(3), Some("tok".into())))
        );
        assert!(w.take_close(), "closes once the Reveal is sent");
        assert!(!w.take_close(), "once");

        // Timed out: still closes after the Reveal.
        assert_eq!(w.start(t(4), true), NONE);
        assert!(!w.close_window());
        assert!(w.token_request(t0));
        assert_eq!(w.poll(None, t0 + TOKEN_WAIT), Some(reveal(t(4), None)));
        assert!(w.take_close());

        // No session: the Reveal has gone, so it closes at once.
        assert_eq!(w.start(t(5), false), vec![reveal(t(5), None)]);
        assert!(w.close_window());
        assert!(!w.take_close());
    }

    #[test]
    fn focus_changes_send_window_focused_once() {
        let mut f = FocusReport::default();
        assert_eq!(f.update(true, false), None, "not connected yet");
        assert_eq!(
            f.update(true, true),
            Some(ClientMsg::WindowFocused { focused: true }),
            "once after connecting"
        );
        assert_eq!(f.update(true, true), None);
        assert_eq!(
            f.update(false, true),
            Some(ClientMsg::WindowFocused { focused: false })
        );
        assert_eq!(f.update(false, true), None);
        assert_eq!(f.update(true, false), None, "connection lost");
        // A new connection is told again.
        let mut raise = RaiseUi {
            focus: f,
            ..RaiseUi::default()
        };
        raise.reset();
        assert_eq!(
            raise.focus.update(false, true),
            Some(ClientMsg::WindowFocused { focused: false })
        );
    }

    /// A ready test app showing terminals 1 and 2, terminal 1 focused.
    fn showing_two_terminals() -> ClientApp {
        use super::super::test_support::{split, term};
        let mut app = ClientApp::for_test();
        app.set_conn_state(ConnState::Ready);
        app.show(split(jetty_protocol::SplitDir::Right, term(1), term(2)));
        app.focused = Some(term(1));
        app
    }

    /// The terminal focus reports in `sent`.
    fn focus_reports(sent: &[ClientMsg]) -> Vec<ClientMsg> {
        sent.iter()
            .filter(|m| matches!(m, ClientMsg::FocusReport { .. }))
            .cloned()
            .collect()
    }

    /// The `SetPrefs` in `sent`.
    fn set_prefs(sent: &[ClientMsg]) -> Vec<ClientMsg> {
        sent.iter()
            .filter(|m| matches!(m, ClientMsg::SetPrefs(_)))
            .cloned()
            .collect()
    }

    fn focus_report(n: u64, focused: bool) -> ClientMsg {
        ClientMsg::FocusReport {
            term: TerminalId::from(n),
            focused,
        }
    }

    /// `settings` with a change that reaches the prefs, and one that does
    /// not.
    fn edited(settings: &jetty_config::Settings) -> jetty_config::Settings {
        let mut new = settings.clone();
        new.workspaces.auto_per_repo = !new.workspaces.auto_per_repo;
        new.tabs.style = jetty_config::TabStyle::Scroll;
        new
    }

    #[test]
    fn a_hidden_window_reports_terminal_focus_out() {
        let mut app = showing_two_terminals();
        app.shown_frame(true);
        assert_eq!(focus_reports(&app.take_sent()), [focus_report(1, true)]);
        // The window loses focus while hidden: only `logic` runs.
        app.hidden_frame(false);
        assert_eq!(focus_reports(&app.take_sent()), [focus_report(1, false)]);
        app.hidden_frame(false);
        assert_eq!(focus_reports(&app.take_sent()), [], "once");
    }

    #[test]
    fn a_hidden_window_applies_a_config_reload() {
        let mut app = showing_two_terminals();
        app.hidden_frame(true);
        app.take_sent();
        let new = edited(&app.settings);
        app.reload_file(new.clone());
        app.hidden_frame(true);
        assert_eq!(app.settings, new, "applied");
        assert_eq!(app.tab_style, jetty_config::TabStyle::Scroll);
        assert_eq!(
            set_prefs(&app.take_sent()),
            [ClientMsg::SetPrefs(crate::workspaces::prefs_of(&new))],
            "the server is told"
        );
    }

    #[test]
    fn hidden_window_work_happens_once_in_a_shown_window() {
        let mut app = showing_two_terminals();
        app.shown_frame(true);
        let sent = app.take_sent();
        assert_eq!(focus_reports(&sent), [focus_report(1, true)]);
        assert_eq!(set_prefs(&sent).len(), 1, "the first prefs");
        let new = edited(&app.settings);
        app.reload_file(new.clone());
        // `logic` then `ui` in one pass, the window losing focus.
        app.shown_frame(false);
        let sent = app.take_sent();
        assert_eq!(focus_reports(&sent), [focus_report(1, false)]);
        assert_eq!(
            set_prefs(&sent),
            [ClientMsg::SetPrefs(crate::workspaces::prefs_of(&new))]
        );
        assert_eq!(app.settings, new);
        assert!(app.settings_rx.is_empty(), "the reload is taken");
    }

    #[test]
    fn a_hidden_window_reload_keeps_the_settings_dialogs_preview() {
        use jetty_config::{SettingValue, entry};
        let mut app = showing_two_terminals();
        app.hidden_frame(true);
        app.take_sent();
        let d = super::super::Dialog::Settings(Box::new(
            super::super::settings_view::SettingsDialog::new(app.settings.clone(), app.font_px),
        ));
        assert!(app.open_dialog(d));
        let Some(super::super::Dialog::Settings(d)) = app.dialog.as_mut() else {
            panic!("no settings dialog");
        };
        d.draft.set(
            entry("colors.scheme").expect("entry"),
            SettingValue::Str("gruvbox-dark".into()),
        );
        app.preview_settings();
        let new = edited(&app.settings);
        app.reload_file(new.clone());
        app.hidden_frame(false);
        assert_eq!(
            app.settings.colors.name(),
            "gruvbox-dark",
            "still previewed"
        );
        assert_eq!(app.tab_style, jetty_config::TabStyle::Scroll, "the file's");
        assert_eq!(
            set_prefs(&app.take_sent()),
            [ClientMsg::SetPrefs(crate::workspaces::prefs_of(&new))],
            "the file's prefs, once"
        );
        assert!(app.dialog.is_open(), "the dialog stays open");
    }

    /// The window focus reports in `sent`.
    fn window_reports(sent: &[ClientMsg]) -> Vec<ClientMsg> {
        sent.iter()
            .filter(|m| matches!(m, ClientMsg::WindowFocused { .. }))
            .cloned()
            .collect()
    }

    #[test]
    fn a_hidden_window_reports_its_own_focus_out() {
        let mut app = showing_two_terminals();
        app.shown_frame(true);
        assert_eq!(
            window_reports(&app.take_sent()),
            [ClientMsg::WindowFocused { focused: true }]
        );
        app.shown_frame(true);
        assert_eq!(window_reports(&app.take_sent()), [], "once when shown");
        // The window loses focus while hidden: only `logic` runs.
        app.hidden_frame(false);
        assert_eq!(
            window_reports(&app.take_sent()),
            [ClientMsg::WindowFocused { focused: false }]
        );
        app.hidden_frame(false);
        assert_eq!(window_reports(&app.take_sent()), [], "once when hidden");
    }

    #[test]
    fn a_hidden_window_stops_marking_its_terminals_seen() {
        use jetty_protocol::{StatusView, TerminalView};
        let status = |app: &mut ClientApp, s: StatusView| {
            let mut v = TerminalView::default();
            v.id = TerminalId::from(1);
            v.status = s;
            app.statuses.terminals.insert(v.id, v);
        };
        let marks = |sent: Vec<ClientMsg>| -> Vec<ClientMsg> {
            sent.into_iter()
                .filter(|m| matches!(m, ClientMsg::MarkSeen { .. }))
                .collect()
        };
        let mut app = showing_two_terminals();
        status(&mut app, StatusView::Done);
        app.shown_frame(true);
        assert_eq!(
            marks(app.take_sent()),
            [ClientMsg::MarkSeen {
                term: TerminalId::from(1)
            }],
            "seen while focused"
        );
        // The window loses focus while hidden, then the terminal fails.
        app.hidden_frame(false);
        status(&mut app, StatusView::Failed);
        app.hidden_frame(false);
        assert_eq!(marks(app.take_sent()), [], "not seen while unfocused");
    }

    #[test]
    fn overview_request_opens_the_overlay() {
        for request in [OverviewRequest::Show, OverviewRequest::ConfirmQuitAll] {
            assert_eq!(
                summons(ServerMsg::OverviewRequest(request)),
                Some(Summons::OpenOverlay(request))
            );
        }
        assert_eq!(
            summons(ServerMsg::Raise {
                activation_token: Some("tok".into())
            }),
            Some(Summons::Raise(Some("tok".into())))
        );
        assert_eq!(summons(ServerMsg::WindowClosed), None);
    }

    #[test]
    fn open_overview_reply_queues_a_launch() {
        let target = WindowTarget::Overview {
            request: OverviewRequest::ConfirmQuitAll,
        };
        assert_eq!(
            summons(ServerMsg::OpenOverview {
                request: OverviewRequest::ConfirmQuitAll
            }),
            Some(Summons::Launch(target.clone()))
        );
        // The launch queue runs it like any window, with a token.
        let mut app = ClientApp::for_test();
        app.queue_launch(target.clone());
        let launched = app.windows.next_launch_for_test(Some("tok".into()));
        assert_eq!(
            launched.map(|l| (l.target, l.activation_token)),
            Some((target, Some("tok".into())))
        );
    }

    #[test]
    fn the_token_cap_is_the_protocols() {
        assert_eq!(
            jetty_platform::MAX_ACTIVATION_TOKEN,
            jetty_protocol::MAX_ACTIVATION_TOKEN
        );
    }
}
