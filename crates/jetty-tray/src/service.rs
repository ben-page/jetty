//! The helper's service loop: server messages and desktop events in, notifications, the tray icon, window
//! launches and server messages out.
//!
//! # Threads
//!
//! [`TrayService::run`] runs on the caller's thread. Once started, the [`Notifier`] and the [`TrayIcon`] each
//! live on a worker thread (`jetty-tray-notify`, `jetty-tray-icon`) that the loop feeds through bounded queues, so
//! a hung notification server or tray host (each bus call may block for seconds) never stops the loop from
//! reading the server. The one exception: a starter (`NotifierStarter`, `TrayStarter`) makes a bus call on the
//! loop's thread when the user turns the setting on, so the loop may block for that call. Notification ids come
//! back from the worker over a channel. The
//! [`Launcher`] and the [`ConfigWriter`] run on the loop's thread: they only spawn a process or replace a file.

mod follow;
mod servers;
mod worker;

use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, TryRecvError, never, select};
use jetty_config::NotificationSettings;
use jetty_protocol::{
    ClientMsg, OverviewRequest, OverviewView, ServerMsg, TerminalId, valid_activation_token,
};

use crate::Hints;
use crate::launch::{Launch, Launcher};
use crate::menu::{MenuActions, MenuState, TrayAction, tray_model};
use crate::model::{Notification, NotificationEvent, TrayEvent, TrayModel};
use crate::policy::{NotifyAction, NotifyPolicy};
use crate::ports::{ConfigWriter, HintStore, NotificationClient, Notifier, Starter, TrayIcon};
use crate::services_check::{ServiceCheck, hint_for};
use crate::settings_notice::{Conditions, NoticeAction, SettingsError, SettingsNotice};
use crate::shown::ShownRecord;
use servers::{Answer, Settled};
use worker::{Early, IconWorker, NoteDone, NoteWorker, Retired};

/// What a notification is about: the service tracks each by its subject.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Subject {
    /// A terminal's notification.
    Terminal(TerminalId),
    /// The notice about the settings file ([`SettingsNotice`]).
    Settings,
}

/// How long the activation token of a desktop event is kept for the window launch it may cause.
const TOKEN_KEEP: Duration = Duration::from_secs(5);
/// How long "Pause Notifications → For 1 Hour" pauses.
const PAUSE_HOUR: Duration = Duration::from_hours(1);
/// The pause "Until Tomorrow" falls back to when the local midnight is unknown.
const PAUSE_DAY: Duration = Duration::from_hours(24);
/// The longest the loop waits at its end for the notification worker to make its calls (the closes among them).
pub const EXIT_WAIT: Duration = Duration::from_secs(2);

/// Why [`TrayService::run`] returned; the helper's exit code follows from it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    /// The server connection ended (a hang-up, or a message the reader refused).
    ServerGone,
    /// The server sent `WindowClosed`.
    ServerClosed,
    /// The helper said goodbye (`Detach`): nothing left to show, or the settings turned both off.
    Goodbye,
    /// The session bus connection ended. No `Detach` was sent, so the server restarts the helper.
    BusLost,
}

/// What the service listens to besides the server. A closed channel is simply no longer listened to.
#[derive(Debug)]
pub struct Inputs {
    /// Server messages; the loop ends when this closes.
    pub server: Receiver<ServerMsg>,
    /// What the user does with the tray icon.
    pub tray: Receiver<TrayEvent>,
    /// The `[notifications]` settings after each reload; they apply from the next event on.
    pub settings: Receiver<NotificationSettings>,
    /// `([notifications] enabled, [tray] enabled)` after each reload: the icon and the notification client are
    /// dropped or started to match (needs [`TrayService::with_starters`]).
    pub enabled: Receiver<(bool, bool)>,
    /// The desktop-services check, sent once about 3 s after start.
    pub check: Receiver<ServiceCheck>,
    /// Disconnects when the desktop's bus connection ends; `never()` without a bus. The loop then ends at once,
    /// without a `Detach`.
    pub bus_closed: Receiver<()>,
    /// Each reload's errors (empty when the file loaded cleanly).
    pub settings_errors: Receiver<Vec<SettingsError>>,
}

/// The tray helper's service.
pub struct TrayService<N: Notifier, T: TrayIcon, L: Launcher, W: ConfigWriter> {
    notifier: Option<NotificationClient<N>>,
    tray: Option<T>,
    launcher: L,
    writer: W,
    settings: NotificationSettings,
    hints: Hints,
    hint_store: Box<dyn HintStore>,
    notifier_starter: Option<Box<dyn Starter<NotificationClient<N>> + Send>>,
    tray_starter: Option<Box<dyn Starter<T> + Send>>,
    exit_wait: Duration,
    /// Runs on every event `select!` returns, before the loop looks at the bus again (tests only).
    #[cfg(test)]
    after_select: Option<AfterSelect>,
    /// The settings errors at start.
    settings_errors: Vec<SettingsError>,
    /// The record of the notifications on screen, when the helper keeps one.
    shown_record: Option<ShownRecord>,
}

impl<N, T, L, W> TrayService<N, T, L, W>
where
    N: Notifier + 'static,
    T: TrayIcon + 'static,
    L: Launcher,
    W: ConfigWriter,
{
    /// A service with the notification client `notifier` and the tray icon `tray` (each `None` when disabled or
    /// unavailable), the hints already given and the store that records them.
    pub fn new(
        notifier: Option<NotificationClient<N>>,
        tray: Option<T>,
        launcher: L,
        writer: W,
        settings: NotificationSettings,
        hints: Hints,
        hint_store: Box<dyn HintStore>,
    ) -> Self {
        Self {
            notifier,
            tray,
            launcher,
            writer,
            settings,
            hints,
            hint_store,
            notifier_starter: None,
            tray_starter: None,
            exit_wait: EXIT_WAIT,
            #[cfg(test)]
            after_select: None,
            settings_errors: Vec::new(),
            shown_record: None,
        }
    }

    /// Runs `hook` on every event `select!` returns, before the loop checks the bus again: the one window a test
    /// cannot reach from outside the loop.
    #[cfg(test)]
    #[must_use]
    fn with_after_select(mut self, hook: impl FnMut(&Event) + Send + 'static) -> Self {
        self.after_select = Some(Box::new(hook));
        self
    }

    /// Sets how long [`TrayService::run`] waits at its end for the notification worker ([`EXIT_WAIT`] by default).
    #[must_use]
    pub fn with_exit_wait(mut self, wait: Duration) -> Self {
        self.exit_wait = wait;
        self
    }

    /// The settings errors at start: held until the first Overview, which decides on them (with no window open
    /// they are announced: the server also restarts the helper with no window).
    #[must_use]
    pub fn with_settings_errors(mut self, errors: Vec<SettingsError>) -> Self {
        self.settings_errors = errors;
        self
    }

    /// The record of the notifications on screen ([`RecordingNotifier`](crate::RecordingNotifier) keeps it): the
    /// service forgets a notification the user closed, so the next helper does not close it again.
    #[must_use]
    pub fn with_shown_record(mut self, record: ShownRecord) -> Self {
        self.shown_record = Some(record);
        self
    }

    /// Lets the service start the notification client and the tray icon when `Inputs::enabled` turns them on.
    #[must_use]
    pub fn with_starters(
        mut self,
        notifier: impl Starter<NotificationClient<N>> + Send + 'static,
        tray: impl Starter<T> + Send + 'static,
    ) -> Self {
        self.notifier_starter = Some(Box::new(notifier));
        self.tray_starter = Some(Box::new(tray));
        self
    }

    /// Runs until the server connection ends, the server sends `WindowClosed` or the bus connection ends
    /// (`Inputs::bus_closed`; no `Detach`, so the server restarts the helper, and it wins over anything else
    /// that is ready); every other end first closes the notifications on screen and waits for the notification
    /// workers' calls (the current worker's and those of workers the settings retired), up to the exit wait;
    /// with neither a notifier nor a tray it sends `Detach` (a goodbye: the server will not restart the helper)
    /// and returns at once. `clock` is the time; `midnight` the next local midnight, for "Pause Notifications →
    /// Until Tomorrow". Never panics on bad input.
    pub fn run(
        self,
        out: Sender<ClientMsg>,
        inputs: Inputs,
        clock: &dyn Fn() -> Instant,
        midnight: &dyn Fn() -> Option<Instant>,
    ) -> Ended {
        self.run_timed(out, inputs, clock, midnight).0
    }

    /// As [`TrayService::run`], and also the deadline of the exit wait (the exit wait after the loop ended, so
    /// that what the caller waits for afterwards can share it).
    pub fn run_timed(
        self,
        out: Sender<ClientMsg>,
        inputs: Inputs,
        clock: &dyn Fn() -> Instant,
        midnight: &dyn Fn() -> Option<Instant>,
    ) -> (Ended, Instant) {
        let notes = self
            .notifier
            .and_then(|c| started("notification", NoteWorker::start(c, 0)));
        let icon = self
            .tray
            .and_then(|t| started("tray", IconWorker::start(t)));
        if notes.is_none() && icon.is_none() {
            tracing::info!("neither notifications nor a tray icon: saying goodbye");
            let _ = out.send(ClientMsg::Detach);
            return (Ended::Goodbye, Instant::now() + self.exit_wait);
        }
        let start_notes = self.notifier_starter.map(|s| {
            Box::new(move |generation| {
                s.start()
                    .and_then(|c| started("notification", NoteWorker::start(c, generation)))
            }) as Box<dyn Fn(u64) -> Option<NoteWorker>>
        });
        let start_icon = self.tray_starter.map(|s| {
            Box::new(move || {
                s.start()
                    .and_then(|t| started("tray", IconWorker::start(t)))
            }) as Box<dyn Fn() -> Option<IconWorker>>
        });
        let mut policy = NotifyPolicy::new();
        // Until the server's capabilities are known, assume it renders markup: escaping for a server that does
        // not shows `&amp;`, while not escaping for one that does lets terminal output inject markup.
        policy.set_markup(true);
        let view = OverviewView::default();
        let actions = tray_model(&view, &MenuState::default()).1;
        let mut state = Loop {
            out,
            launcher: self.launcher,
            writer: self.writer,
            notes,
            icon,
            policy,
            notice: SettingsNotice::new(&self.settings_errors),
            settings: self.settings,
            hints: self.hints,
            hint_store: self.hint_store,
            view,
            model: None,
            actions,
            token: None,
            early: Early::default(),
            generation: 0,
            midnight,
            exit_wait: self.exit_wait,
            retired: Vec::new(),
            start_notes,
            start_icon,
            shown_record: self.shown_record,
            #[cfg(test)]
            after_select: self.after_select,
        };
        state.serve(inputs, clock)
    }
}

/// `token` if it is a valid activation token by the protocol's rule, else `None`. The desktop's tokens were
/// checked by jetty-dbus already; this keeps an invalid one from the server and from a window's environment
/// whatever the source.
fn checked(token: Option<String>) -> Option<String> {
    token.filter(|t| {
        let ok = valid_activation_token(t);
        if !ok {
            tracing::debug!(len = t.len(), "dropping an invalid activation token");
        }
        ok
    })
}

/// The worker `r` started, or `None` (logged) when its thread could not start.
fn started<T>(what: &str, r: std::io::Result<T>) -> Option<T> {
    r.inspect_err(|e| tracing::warn!(error = %e, "could not start the {what} worker"))
        .ok()
}

/// The loop's state.
struct Loop<'a, L, W> {
    out: Sender<ClientMsg>,
    launcher: L,
    writer: W,
    notes: Option<NoteWorker>,
    icon: Option<IconWorker>,
    policy: NotifyPolicy,
    /// The settings-error notice.
    notice: SettingsNotice,
    settings: NotificationSettings,
    hints: Hints,
    hint_store: Box<dyn HintStore>,
    /// The last Overview.
    view: OverviewView,
    /// The last model given to the tray.
    model: Option<TrayModel>,
    /// What each menu id does.
    actions: MenuActions,
    /// The activation token of the last desktop event that asked the server for something, and when.
    token: Option<(String, Instant)>,
    early: Early,
    /// How many times the notification server has changed; a capabilities answer carries the number it was read
    /// for. (A show's answer carries the server that gave it instead: see `servers.rs`.)
    generation: u64,
    midnight: &'a dyn Fn() -> Option<Instant>,
    /// The longest the end of the loop waits for the notification workers.
    exit_wait: Duration,
    /// The workers the settings retired whose threads may still be making their last calls (the closes):
    /// [`Loop::serve`] waits for them at the end.
    retired: Vec<Retired>,
    /// Starts the notification worker in the given server generation (`None`: no starter, enabling live does
    /// nothing).
    start_notes: Option<Box<dyn Fn(u64) -> Option<NoteWorker>>>,
    /// Starts the tray worker.
    start_icon: Option<Box<dyn Fn() -> Option<IconWorker>>>,
    /// [`TrayService::with_shown_record`]'s record.
    shown_record: Option<ShownRecord>,
    /// [`TrayService::with_after_select`]'s hook.
    #[cfg(test)]
    after_select: Option<AfterSelect>,
}

/// A hook on each event `select!` returns ([`TrayService::with_after_select`]; tests only).
#[cfg(test)]
type AfterSelect = Box<dyn FnMut(&Event) + Send>;

/// One thing the loop reacts to.
enum Event {
    Server(ServerMsg),
    Note(NotificationEvent),
    Tray(TrayEvent),
    Check(ServiceCheck),
    Done(NoteDone),
    /// A settings reload left these errors.
    SettingsErrors(Vec<SettingsError>),
    /// `([notifications] enabled, [tray] enabled)` changed.
    Enabled((bool, bool)),
}

/// Whether the loop goes on.
#[derive(PartialEq, Eq)]
enum Next {
    Continue,
    Stop(Ended),
}

impl<L: Launcher, W: ConfigWriter> Loop<'_, L, W> {
    /// Runs the loop; unless the bus was lost, it then withdraws the notifications on screen and waits for the
    /// notification workers, the current one and those the settings retired, all within `exit_wait`. Returns
    /// why it ended and the deadline of that wait.
    fn serve(&mut self, inputs: Inputs, clock: &dyn Fn() -> Instant) -> (Ended, Instant) {
        let ended = self.serve_events(inputs, clock);
        let deadline = Instant::now() + self.exit_wait;
        if ended != Ended::BusLost {
            self.withdraw_notes(clock());
            for worker in self.retired.drain(..) {
                worker.finish(deadline.saturating_duration_since(Instant::now()));
            }
        }
        (ended, deadline)
    }

    /// What the loop listens to from the current notification worker: its results and its client's events.
    fn listening(&self) -> (Receiver<NoteDone>, Receiver<NotificationEvent>) {
        self.notes.as_ref().map_or_else(
            || (never(), never()),
            |w| (w.done.clone(), w.events.clone()),
        )
    }

    fn serve_events(&mut self, inputs: Inputs, clock: &dyn Fn() -> Instant) -> Ended {
        let Inputs {
            server,
            mut tray,
            mut settings,
            mut enabled,
            mut check,
            bus_closed,
            mut settings_errors,
        } = inputs;
        let (mut done, mut notes) = self.listening();
        loop {
            // First, whatever else is ready: a lost bus must reach the server as a failed exit, not as a goodbye.
            if bus_closed.try_recv() == Err(TryRecvError::Disconnected) {
                return Self::bus_lost();
            }
            let mut event = Some(select! {
                recv(bus_closed) -> _ => return Self::bus_lost(),
                recv(server) -> m => {
                    let Ok(m) = m else {
                        tracing::info!("the server connection ended");
                        return Ended::ServerGone;
                    };
                    Event::Server(m)
                },
                recv(notes) -> e => {
                    let Ok(e) = e else { notes = never(); continue; };
                    Event::Note(e)
                },
                recv(tray) -> e => {
                    let Ok(e) = e else { tray = never(); continue; };
                    Event::Tray(e)
                },
                recv(check) -> c => {
                    let Ok(c) = c else { check = never(); continue; };
                    Event::Check(c)
                },
                recv(done) -> d => {
                    let Ok(d) = d else { done = never(); continue; };
                    Event::Done(d)
                },
                recv(settings_errors) -> e => {
                    let Ok(e) = e else { settings_errors = never(); continue; };
                    Event::SettingsErrors(e)
                },
                recv(enabled) -> e => {
                    let Ok(e) = e else { enabled = never(); continue; };
                    Event::Enabled(e)
                },
                recv(settings) -> s => {
                    match s {
                        Ok(s) => self.settings = s,
                        Err(_) => settings = never(),
                    }
                    continue;
                },
            });
            #[cfg(test)]
            if let (Some(hook), Some(e)) = (self.after_select.as_mut(), event.as_ref()) {
                hook(e);
            }
            if bus_closed.try_recv() == Err(TryRecvError::Disconnected) {
                return Self::bus_lost();
            }
            // Whatever arrived before this event applies first: a settings reload, an enable change, and the
            // worker's results (an id the event may refer to).
            for s in settings.try_iter() {
                self.settings = s;
            }
            // So does a pending enable change: a notifier the user just turned on exists before the event that
            // needs it. Only the last value counts. An enable change is never handled before the check above: a
            // goodbye it says must not beat a lost bus.
            let taken = match event.take_if(|v| matches!(v, Event::Enabled(_))) {
                Some(Event::Enabled(e)) => Some(e),
                _ => None,
            };
            if let Some(e) = enabled.try_iter().last().or(taken) {
                // A worker result this iteration already took from its channel is applied before the change: it
                // is nowhere else once the loop stops, and the withdrawal below closes what it reports.
                if let Some(Event::Done(d)) = event.take_if(|v| matches!(v, Event::Done(_))) {
                    self.worker_done(d, clock());
                }
                if let Next::Stop(why) = self.follow(e, clock()) {
                    return why;
                }
                (done, notes) = self.listening();
            }
            let now = clock();
            if !matches!(event, Some(Event::Done(_))) {
                for d in done.try_iter().collect::<Vec<_>>() {
                    self.worker_done(d, now);
                }
            }
            if let Some(event) = event
                && let Next::Stop(why) = self.handle(event, now)
            {
                return why;
            }
        }
    }

    fn bus_lost() -> Ended {
        tracing::warn!(
            "the session bus connection ended; exiting so the server restarts the helper"
        );
        Ended::BusLost
    }

    fn handle(&mut self, event: Event, now: Instant) -> Next {
        match event {
            Event::Server(m) => return self.server(m, now),
            Event::Note(e) => self.note(e, now),
            Event::Tray(TrayEvent::Activated { token }) => {
                self.ask(token, now, |activation_token| ClientMsg::ShowOverview {
                    activation_token,
                    request: OverviewRequest::Show,
                });
            }
            Event::Tray(TrayEvent::Menu { id, token }) => self.menu(id, token, now),
            Event::Check(c) => self.desktop_services(c),
            Event::Done(d) => self.worker_done(d, now),
            Event::SettingsErrors(errors) => self.settings_reloaded(&errors, now),
            // Taken out of the event before it is handled (`serve_events`).
            Event::Enabled(_) => {}
        }
        Next::Continue
    }

    fn server(&mut self, msg: ServerMsg, now: Instant) -> Next {
        match msg {
            ServerMsg::Overview(view) => {
                let actions = self.policy.on_view(&view, &self.settings, now);
                self.apply(actions);
                self.view = view;
                let actions = self.notice.on_overview(self.notice_conditions(now));
                self.apply_notice(actions);
                self.refresh_tray(now);
            }
            ServerMsg::TerminalNotification(n) => {
                let actions = self.policy.on_program(&n, &self.view, &self.settings, now);
                self.apply(actions);
            }
            ServerMsg::OpenWindow { workspace } => {
                let token = self.take_token(now);
                self.launch(Launch::AttachWorkspace(workspace), token);
            }
            ServerMsg::OpenOverview { request } => {
                let token = self.take_token(now);
                self.launch(Launch::Overview(request), token);
            }
            ServerMsg::WindowClosed => {
                tracing::info!("the server closed the tray's connection");
                return Next::Stop(Ended::ServerClosed);
            }
            _ => {}
        }
        Next::Continue
    }

    fn note(&mut self, event: NotificationEvent, now: Instant) {
        match event {
            NotificationEvent::Clicked { id, token } => match self.policy.term_of(id) {
                Some(term) => self.reveal(term, token, now),
                // As a click on the tray icon: an open Overview window is raised, else the server asks for one.
                None if self.notice.is_ours(id) => {
                    self.ask(token, now, |activation_token| ClientMsg::ShowOverview {
                        activation_token,
                        request: OverviewRequest::Show,
                    });
                }
                None => self
                    .early
                    .push(id, NotificationEvent::Clicked { id, token }, now),
            },
            NotificationEvent::Closed { id } => {
                if self.policy.term_of(id).is_some() {
                    self.policy.closed(id);
                    self.forget_shown(id);
                } else if self.notice.is_ours(id) {
                    self.notice.closed(id);
                    self.forget_shown(id);
                } else {
                    // Not forgotten yet: replayed through here once the show's id is known.
                    self.early.push(id, NotificationEvent::Closed { id }, now);
                }
            }
            NotificationEvent::ServerChanged { owner } => self.server_changed(owner, now),
        }
    }

    /// The notification `id` of the current client closed: the record forgets it (the id is the current server's).
    fn forget_shown(&self, id: u32) {
        if let (Some(record), Some(server)) = (
            &self.shown_record,
            self.notes.as_ref().and_then(|n| n.servers.current()),
        ) {
            record.forget(id, server);
        }
    }

    /// The notification server's name has a new owner (`owner`, or none). Every id on screen was the old
    /// server's (the settings notice's too), and a click or a look carrying one must reveal and close nothing:
    /// they are forgotten, and closed only when the client goes away, at the old server. So are the clicks
    /// waiting for an id. As at start, the new server is assumed to render markup until it says otherwise. Shows
    /// the new owner answered before this event reached the loop are tracked now.
    fn server_changed(&mut self, owner: Option<String>, now: Instant) {
        tracing::info!(owner = owner.as_deref(), "the notification server changed");
        self.generation += 1;
        let mut forgotten = self.policy.forget_on_screen();
        forgotten.extend(self.notice.forget_shown());
        // Every signal of the old server came before this event (one queue, in the bus's order), so what is
        // buffered here was meant for it. A click that arrives after this and waits for an id is the new
        // server's: ids are unique per server, so replaying it when a show gets that id is right.
        self.early = Early::default();
        self.policy.set_markup(true);
        let Some(notes) = &mut self.notes else {
            return;
        };
        notes.read_capabilities(self.generation);
        for s in notes.servers.changed(owner, &forgotten) {
            self.settle(s, now);
        }
    }

    fn worker_done(&mut self, done: NoteDone, now: Instant) {
        match done {
            NoteDone::Markup { markup, generation } if generation == self.generation => {
                self.policy.set_markup(markup);
            }
            NoteDone::Markup { .. } => {
                // Read before the notification server changed: perhaps the old server's answer. The new one's
                // follows; until then markup is assumed.
                tracing::debug!("a capabilities answer from before a server change is dropped");
            }
            NoteDone::Shown {
                subject,
                id,
                server,
            } => {
                self.answered(
                    Answer::Shown {
                        subject,
                        id,
                        server,
                    },
                    now,
                );
            }
            NoteDone::Failed { subject } => self.answered(Answer::Failed { subject }, now),
        }
    }

    /// Takes the worker's answer to a show: it is tracked only if the current server gave it (`servers.rs`).
    fn answered(&mut self, a: Answer, now: Instant) {
        let Some(notes) = &mut self.notes else {
            // No client to trust an id from (unreachable: answers come from the current worker).
            let (Answer::Shown { subject, .. } | Answer::Failed { subject }) = a;
            self.settle_failed(subject);
            return;
        };
        for s in notes.servers.answer(a) {
            self.settle(s, now);
        }
    }

    fn settle(&mut self, s: Settled, now: Instant) {
        match s {
            Settled::Ours {
                subject,
                id,
                server,
            } => {
                let events = self.early.take(id, now);
                if self.settle_shown(subject, id) {
                    for e in events {
                        self.note(e, now);
                    }
                } else if let Some(notes) = &self.notes {
                    // Withdrawn (looked at, ended, cleared) while it was on its way.
                    notes.close(id, &server);
                }
            }
            Settled::Stale { subject, id } => {
                // A server that has been replaced gave this id: not tracked, so a click can never reveal through
                // another server's notification of that number. The terminal's show is settled; the notification
                // is closed at its server when the client goes away.
                tracing::debug!(
                    id,
                    "a notification answered by a replaced server is not tracked"
                );
                self.settle_failed(subject);
            }
            Settled::Failed { subject } => self.settle_failed(subject),
        }
    }

    /// Records that the notification for `subject` is on screen as `id`; false when it was withdrawn meanwhile.
    fn settle_shown(&mut self, subject: Subject, id: u32) -> bool {
        match subject {
            Subject::Terminal(term) => self.policy.shown(term, id),
            Subject::Settings => self.notice.shown(id),
        }
    }

    /// Settles the show for `subject` as failed.
    fn settle_failed(&mut self, subject: Subject) {
        match subject {
            Subject::Terminal(term) => self.policy.show_failed(term),
            Subject::Settings => self.notice.show_failed(),
        }
    }

    /// A settings reload left `errors` ([`SettingsNotice::on_reload`]): a clean one withdraws the notice; errors
    /// show or replace it when no window shows a workspace and notifications are not paused, and are recorded as
    /// seen (withdrawing a notice for another set) when one does. Before the first Overview they are held for it.
    fn settings_reloaded(&mut self, errors: &[SettingsError], now: Instant) {
        let actions = self.notice.on_reload(errors, self.notice_conditions(now));
        self.apply_notice(actions);
    }

    /// What the settings notice decides by at `now`: whether a window shows a workspace in the last Overview,
    /// whether notifications are paused, and whether the service renders markup.
    fn notice_conditions(&self, now: Instant) -> Conditions {
        Conditions {
            window_open: self.view.workspaces.iter().any(|w| w.window.is_some()),
            paused: self.policy.paused(now),
            markup: self.policy.markup(),
        }
    }

    fn apply_notice(&mut self, actions: Vec<NoticeAction>) {
        for a in actions {
            match a {
                NoticeAction::Show(note) => {
                    let sent = self
                        .notes
                        .as_ref()
                        .is_some_and(|notes| notes.show(Subject::Settings, note));
                    if !sent {
                        // No client, or the queue is full: settled now, never left in flight.
                        self.notice.show_not_sent();
                    }
                }
                NoticeAction::Close(id) => self.close_current(id),
            }
        }
    }

    fn menu(&mut self, id: u32, token: Option<String>, now: Instant) {
        // Ids are stable across rebuilds, so a click from a menu the host showed before the last rebuild still
        // means what it showed, or nothing (a terminal that has gone, the header).
        let Some(action) = self.actions.get(id).cloned() else {
            tracing::debug!(id, "a menu id this menu does not have");
            return;
        };
        match action {
            TrayAction::Reveal(term) => self.reveal(term, token, now),
            TrayAction::OpenOverview => {
                self.ask(token, now, |activation_token| ClientMsg::ShowOverview {
                    activation_token,
                    request: OverviewRequest::Show,
                });
            }
            TrayAction::CloseAll => {
                self.ask(token, now, |activation_token| ClientMsg::ShowOverview {
                    activation_token,
                    request: OverviewRequest::ConfirmQuitAll,
                });
            }
            TrayAction::NewWindow => self.launch(Launch::NewWorkspace, token),
            TrayAction::ClearNotifications => {
                let actions = self.policy.clear_all();
                self.apply(actions);
            }
            TrayAction::PauseHour => self.pause(Some(now + PAUSE_HOUR), now),
            TrayAction::PauseUntilTomorrow => {
                let until = (self.midnight)().unwrap_or_else(|| {
                    tracing::warn!("the local midnight is unknown; pausing for a day");
                    now + PAUSE_DAY
                });
                self.pause(Some(until), now);
            }
            TrayAction::Resume => self.pause(None, now),
            TrayAction::HideUntilRestart => self.hide(),
            TrayAction::HidePermanently => {
                if let Err(e) = self.writer.hide_permanently() {
                    tracing::warn!(error = %e, "could not turn the tray icon off in the settings");
                }
                self.hide();
            }
        }
    }

    fn reveal(&mut self, term: TerminalId, token: Option<String>, now: Instant) {
        self.ask(token, now, |activation_token| ClientMsg::Reveal {
            term,
            activation_token,
        });
    }

    /// Sends the server the message `msg` builds around `token`, and keeps the token for the window launch the
    /// server may ask for in reply (`OpenWindow`, `OpenOverview`).
    fn ask(
        &mut self,
        token: Option<String>,
        now: Instant,
        msg: impl FnOnce(Option<String>) -> ClientMsg,
    ) {
        let token = checked(token);
        self.token = token.clone().map(|t| (t, now));
        let _ = self.out.send(msg(token));
    }

    /// The kept token, if it is at most [`TOKEN_KEEP`] old; it is used once.
    fn take_token(&mut self, now: Instant) -> Option<String> {
        self.token
            .take()
            .filter(|(_, at)| now.saturating_duration_since(*at) <= TOKEN_KEEP)
            .map(|(t, _)| t)
    }

    fn launch(&self, what: Launch, token: Option<String>) {
        if let Err(e) = self.launcher.launch(what, checked(token)) {
            tracing::warn!(error = %e, "could not open a window");
        }
    }

    fn apply(&mut self, actions: Vec<NotifyAction>) {
        let Some(notes) = &self.notes else {
            // No client: a show decided now is settled as failed, never left in flight.
            for a in actions {
                if let NotifyAction::Show { term, .. } = a {
                    self.policy.show_failed(term);
                }
            }
            return;
        };
        for a in actions {
            match a {
                NotifyAction::Show {
                    term,
                    summary,
                    body,
                    urgency,
                    expiry,
                } => {
                    let note = Notification {
                        summary,
                        body,
                        urgency,
                        expiry,
                    };
                    if !notes.show(Subject::Terminal(term), note) {
                        self.policy.show_failed(term);
                    }
                }
                NotifyAction::Close(id) => self.close_current(id),
            }
        }
    }

    /// Closes the tracked notification `id` at the current server: every id on screen is its own, the others are
    /// never tracked.
    fn close_current(&self, id: u32) {
        let Some(notes) = &self.notes else {
            return;
        };
        if let Some(server) = notes.servers.current() {
            notes.close(id, server);
        } else {
            tracing::debug!(id, "no notification server to close an id at");
        }
    }

    fn pause(&mut self, until: Option<Instant>, now: Instant) {
        self.policy.pause_until(until);
        self.refresh_tray(now);
    }

    fn hide(&self) {
        if let Some(icon) = &self.icon {
            icon.hide();
        }
    }

    /// Rebuilds the menu from the last view; the tray gets the model only when it changed.
    fn refresh_tray(&mut self, now: Instant) {
        let Some(icon) = &self.icon else {
            return;
        };
        let state = MenuState {
            paused: self.policy.paused(now),
        };
        let (model, actions) = tray_model(&self.view, &state);
        // Always taken: equal labels can stand for other terminals.
        self.actions = actions;
        if self.model.as_ref() != Some(&model) {
            icon.set(model.clone());
            self.model = Some(model);
        }
    }

    /// Reports the services to the server with a hint for what is missing, once ever per service. A service the
    /// helper does not use (disabled, or failed to start) gets no hint and is reported as present: nothing is
    /// missing for what the user turned off, so the Overview shows no standing line for it.
    fn desktop_services(&mut self, c: ServiceCheck) {
        let wanted = ServiceCheck {
            tray_host: c.tray_host || self.icon.is_none(),
            notification_service: c.notification_service || self.notes.is_none(),
        };
        let hint = hint_for(wanted, self.hints);
        // Recorded first, so a crash right after the message never repeats the hint.
        if hint.is_some() {
            self.hints.told_tray |= !wanted.tray_host;
            self.hints.told_notifications |= !wanted.notification_service;
            if let Err(e) = self.hint_store.save(self.hints) {
                tracing::warn!(error = %e, "could not record the desktop-services hint");
            }
        }
        let _ = self.out.send(ClientMsg::DesktopServices {
            tray_host: wanted.tray_host,
            notification_service: wanted.notification_service,
            hint,
        });
    }
}

#[cfg(test)]
mod tests;
