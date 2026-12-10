#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::*;
use crate::TrayError;
use crate::fixtures::{one, term, tid};
use crate::model::Shown;
use crate::ports::{
    ConfigWriter, HintStore, NotificationClient, Notifier, ShownStore, Starter, TrayIcon,
};
use crate::shown::ShownRecord;
use jetty_protocol::{NotificationView, StatusView, WorkspaceId};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::thread;

use crossbeam_channel::{bounded, unbounded};

/// Every wait for something that should happen.
const WAIT: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, PartialEq)]
enum NoteCall {
    Notify(Notification),
    /// A close of the id at the server.
    Close(u32, String),
}

/// The server that answers for the notification service when a test starts.
const FIRST: &str = ":1.1";

/// A close of `id` at [`FIRST`].
fn closed(id: u32) -> NoteCall {
    NoteCall::Close(id, FIRST.into())
}

#[derive(Debug, Clone, PartialEq)]
enum IconCall {
    Set(TrayModel),
    Hide,
    /// The icon was dropped (it unregisters).
    Dropped,
}

/// The notification clients subscribed to the server's signals ([`Harness::broadcast`]): each one's event sender,
/// alive while the client is.
type Subscribers = Arc<Mutex<Vec<Weak<Sender<NotificationEvent>>>>>;

/// Subscribes a client that sends its events on `events`; the client holds the returned handle.
fn subscribe(
    subscribers: &Subscribers,
    events: Sender<NotificationEvent>,
) -> Arc<Sender<NotificationEvent>> {
    let events = Arc::new(events);
    subscribers.lock().unwrap().push(Arc::downgrade(&events));
    events
}

/// Records calls and numbers notifications 1, 2, … . With a gate, `notify` waits for one message on it first;
/// so do `close` with `close_gate` and `body_markup` with `cap_gate`, each after reporting the call.
struct FakeNotifier {
    calls: Sender<NoteCall>,
    /// The server a show reaches: it answers the show. A test changes it to replace the server; a show already
    /// reported is answered by the server it reached.
    server: Arc<Mutex<String>>,
    /// The last id given out; a test sets it to make a restarted server number again.
    next: Arc<AtomicU32>,
    /// Whether it renders body markup; `None`: `body_markup` fails (no answer yet). A test may change it: a
    /// server that was replaced.
    caps: Arc<Mutex<Option<bool>>>,
    /// One message per `body_markup` call, sent as the call starts.
    cap_calls: Sender<()>,
    gate: Option<Receiver<()>>,
    close_gate: Option<Receiver<()>>,
    cap_gate: Option<Receiver<()>>,
    /// Its subscription to the server's signals: [`Harness::broadcast`] reaches it while it lives.
    _events: Arc<Sender<NotificationEvent>>,
}

impl Notifier for FakeNotifier {
    fn body_markup(&self) -> Result<bool, TrayError> {
        let _ = self.cap_calls.send(());
        if let Some(g) = &self.cap_gate {
            let _ = g.recv();
        }
        self.caps
            .lock()
            .unwrap()
            .ok_or(TrayError::Handshake("no capabilities in this test"))
    }

    fn notify(&self, n: &Notification) -> Result<Shown, TrayError> {
        // The answer is fixed before the call is reported: a test that changes the server or the numbering once
        // it sees the call changes the next show's answer, never this one's.
        let shown = Shown {
            id: self.next.fetch_add(1, Ordering::SeqCst) + 1,
            server: self.server.lock().unwrap().clone(),
        };
        self.calls.send(NoteCall::Notify(n.clone())).unwrap();
        if let Some(g) = &self.gate {
            let _ = g.recv();
        }
        Ok(shown)
    }

    fn close(&self, id: u32, server: &str) -> Result<(), TrayError> {
        self.calls.send(NoteCall::Close(id, server.into())).unwrap();
        if let Some(g) = &self.close_gate {
            let _ = g.recv();
        }
        Ok(())
    }
}

struct FakeIcon(Sender<IconCall>);

impl Drop for FakeIcon {
    fn drop(&mut self) {
        let _ = self.0.send(IconCall::Dropped);
    }
}

/// Makes a fake on demand and counts the calls.
struct FakeStarter<T> {
    make: Box<dyn Fn() -> T + Send>,
    starts: Arc<AtomicUsize>,
}

impl<T> Starter<T> for FakeStarter<T> {
    fn start(&self) -> Option<T> {
        self.starts.fetch_add(1, Ordering::SeqCst);
        Some((self.make)())
    }
}

impl TrayIcon for FakeIcon {
    fn set(&self, m: TrayModel) -> Result<(), TrayError> {
        self.0.send(IconCall::Set(m)).unwrap();
        Ok(())
    }

    fn hide(&self) -> Result<(), TrayError> {
        self.0.send(IconCall::Hide).unwrap();
        Ok(())
    }
}

/// Records launches. With `park`, each launch then reports itself on the first channel and waits for one message
/// on the second: the loop is held inside it.
struct FakeLauncher {
    launches: Sender<(Launch, Option<String>)>,
    park: Option<(Sender<()>, Receiver<()>)>,
}

impl Launcher for FakeLauncher {
    fn launch(&self, what: Launch, token: Option<String>) -> std::io::Result<()> {
        self.launches.send((what, token)).unwrap();
        if let Some((entered, release)) = &self.park {
            entered.send(()).unwrap();
            let _ = release.recv();
        }
        Ok(())
    }
}

struct FakeWriter(Sender<()>);

impl ConfigWriter for FakeWriter {
    fn hide_permanently(&self) -> Result<(), TrayError> {
        self.0.send(()).unwrap();
        Ok(())
    }
}

/// A hints store that keeps what it is given in memory.
struct FakeHintStore(Arc<Mutex<Vec<Hints>>>);

impl HintStore for FakeHintStore {
    fn save(&self, hints: Hints) -> Result<(), TrayError> {
        self.0.lock().unwrap().push(hints);
        Ok(())
    }
}

/// How a test's service is built.
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent test switches, each read once by `start`"
)]
struct Options {
    notifier: bool,
    tray: bool,
    /// Whether the notifier renders body markup; `None`: it does not answer.
    caps: Option<bool>,
    gate: Option<Receiver<()>>,
    /// The first notifier's `close` waits on it.
    close_gate: Option<Receiver<()>>,
    /// The first notifier's `body_markup` waits on it.
    cap_gate: Option<Receiver<()>>,
    /// The launcher's park ([`FakeLauncher`]).
    park: Option<(Sender<()>, Receiver<()>)>,
    /// The first client's events reach the loop through a rendezvous: [`Harness::broadcast`] returns once the
    /// loop has taken the event, so whatever the test sends next is handled after it.
    rendezvous: bool,
    settings: NotificationSettings,
    hints: Hints,
    /// How long the service waits for its notification worker at the end (`None`: the default).
    exit_wait: Option<Duration>,
    /// The bus closes inside the loop, right after `select!` returns an enable change and before the loop
    /// checks the bus again ([`TrayService::with_after_select`]); [`Harness::bus_closed`] is `None`.
    close_bus_on_enabled: bool,
    /// The settings errors at start ([`TrayService::with_settings_errors`]).
    settings_errors: Vec<SettingsError>,
    /// The record the service keeps ([`TrayService::with_shown_record`]).
    record: Option<ShownRecord>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            notifier: true,
            tray: true,
            caps: None,
            gate: None,
            close_gate: None,
            cap_gate: None,
            park: None,
            rendezvous: false,
            settings: NotificationSettings::default(),
            hints: Hints::default(),
            exit_wait: None,
            close_bus_on_enabled: false,
            settings_errors: Vec::new(),
            record: None,
        }
    }
}

/// A running service and both ends of everything it talks to. The clock starts at `t0` and moves only when the
/// test moves it; the next local midnight is `t0 + 5 h`.
struct Harness {
    out: Receiver<ClientMsg>,
    server: Option<Sender<ServerMsg>>,
    tray: Sender<TrayEvent>,
    settings: Sender<NotificationSettings>,
    enabled: Sender<(bool, bool)>,
    /// Each reload's settings errors, through a rendezvous: [`Harness::reload`] returns once the loop has taken
    /// them, so whatever the test sends next is handled after them.
    settings_errors: Sender<Vec<SettingsError>>,
    note_starts: Arc<AtomicUsize>,
    tray_starts: Arc<AtomicUsize>,
    check: Sender<ServiceCheck>,
    note_calls: Receiver<NoteCall>,
    /// One message per `body_markup` call of any notifier.
    cap_calls: Receiver<()>,
    /// What the first notifier answers to `body_markup`.
    caps: Arc<Mutex<Option<bool>>>,
    /// The first notifier's last id.
    next_id: Arc<AtomicU32>,
    /// The server every notifier's shows reach ([`FakeNotifier::server`]).
    answering: Arc<Mutex<String>>,
    icon_calls: Receiver<IconCall>,
    launches: Receiver<(Launch, Option<String>)>,
    writes: Receiver<()>,
    now: Arc<Mutex<Instant>>,
    ended: Receiver<Ended>,
    /// Dropping it is the session bus going away.
    bus_closed: Option<Sender<()>>,
    /// The hints the service saved, in order.
    saved_hints: Arc<Mutex<Vec<Hints>>>,
    subscribers: Subscribers,
}

const MIDNIGHT: Duration = Duration::from_hours(5);

/// The notifiers' ends that a test reads.
struct NoteEnds {
    calls: Receiver<NoteCall>,
    cap_calls: Receiver<()>,
    caps: Arc<Mutex<Option<bool>>>,
    next_id: Arc<AtomicU32>,
    answering: Arc<Mutex<String>>,
    subscribers: Subscribers,
}

/// A notification client: `notifier` built around the sending end of its own events channel, a rendezvous
/// when `rendezvous`. It starts from the server its shows reach now.
fn client(
    rendezvous: bool,
    notifier: impl FnOnce(Sender<NotificationEvent>) -> FakeNotifier,
) -> NotificationClient<FakeNotifier> {
    let (tx, events) = if rendezvous { bounded(0) } else { unbounded() };
    let notifier = notifier(tx);
    let owner = Some(notifier.server.lock().unwrap().clone());
    NotificationClient {
        notifier,
        events,
        owner,
    }
}

/// The first notification client (if `o.notifier`), the starter of later ones, and their ends.
fn notifiers(
    o: &mut Options,
    starts: &Arc<AtomicUsize>,
) -> (
    Option<NotificationClient<FakeNotifier>>,
    FakeStarter<NotificationClient<FakeNotifier>>,
    NoteEnds,
) {
    let (calls_tx, calls) = unbounded();
    let (cap_tx, cap_calls) = unbounded();
    let caps = Arc::new(Mutex::new(o.caps));
    let next_id = Arc::new(AtomicU32::new(0));
    let answering = Arc::new(Mutex::new(FIRST.to_owned()));
    let subscribers = Subscribers::default();
    let first = o.notifier.then(|| {
        client(o.rendezvous, |events| FakeNotifier {
            calls: calls_tx.clone(),
            server: Arc::clone(&answering),
            next: Arc::clone(&next_id),
            caps: Arc::clone(&caps),
            cap_calls: cap_tx.clone(),
            gate: o.gate.take(),
            close_gate: o.close_gate.take(),
            cap_gate: o.cap_gate.take(),
            _events: subscribe(&subscribers, events),
        })
    });
    let (shared_caps, subs) = (Arc::clone(&caps), Arc::clone(&subscribers));
    let shared_server = Arc::clone(&answering);
    let starter = FakeStarter {
        make: Box::new(move || {
            client(false, |events| FakeNotifier {
                calls: calls_tx.clone(),
                server: Arc::clone(&shared_server),
                next: Arc::new(AtomicU32::new(0)),
                caps: Arc::clone(&shared_caps),
                cap_calls: cap_tx.clone(),
                gate: None,
                close_gate: None,
                cap_gate: None,
                _events: subscribe(&subs, events),
            })
        }),
        starts: Arc::clone(starts),
    };
    let ends = NoteEnds {
        calls,
        cap_calls,
        caps,
        next_id,
        answering,
        subscribers,
    };
    (first, starter, ends)
}

fn start(mut o: Options) -> Harness {
    let (out_tx, out) = unbounded();
    let (server_tx, server) = unbounded();
    let (tray_tx, tray) = unbounded();
    let (settings_tx, settings) = unbounded();
    let (check_tx, check) = unbounded();
    let (enabled_tx, enabled) = unbounded();
    let (errors_tx, settings_errors) = bounded(0);
    let (ic_tx, icon_calls) = unbounded();
    let (l_tx, launches) = unbounded();
    let (w_tx, writes) = unbounded();
    let saved_hints = Arc::new(Mutex::new(Vec::new()));
    let t0 = Instant::now();
    let now = Arc::new(Mutex::new(t0));
    let note_starts = Arc::new(AtomicUsize::new(0));
    let tray_starts = Arc::new(AtomicUsize::new(0));
    let (notifier, note_starter, ends) = notifiers(&mut o, &note_starts);
    let icon = o.tray.then(|| FakeIcon(ic_tx.clone()));
    let tray_starter = FakeStarter {
        make: Box::new(move || FakeIcon(ic_tx.clone())),
        starts: Arc::clone(&tray_starts),
    };
    let service = TrayService::new(
        notifier,
        icon,
        FakeLauncher {
            launches: l_tx,
            park: o.park,
        },
        FakeWriter(w_tx),
        o.settings,
        o.hints,
        Box::new(FakeHintStore(Arc::clone(&saved_hints))),
    )
    .with_starters(note_starter, tray_starter)
    .with_exit_wait(o.exit_wait.unwrap_or(EXIT_WAIT))
    .with_settings_errors(o.settings_errors);
    let service = match o.record {
        Some(record) => service.with_shown_record(record),
        None => service,
    };
    let (ended_tx, ended) = bounded(1);
    let (bus_tx, bus_closed) = bounded::<()>(0);
    let (service, bus_tx) = if o.close_bus_on_enabled {
        let mut held = Some(bus_tx);
        let service = service.with_after_select(move |e| {
            if matches!(e, Event::Enabled(_)) {
                // Dropping the sender closes the bus.
                drop(held.take());
            }
        });
        (service, None)
    } else {
        (service, Some(bus_tx))
    };
    let clock_now = Arc::clone(&now);
    thread::spawn(move || {
        let clock = move || *clock_now.lock().unwrap();
        let midnight = move || Some(t0 + MIDNIGHT);
        let why = service.run(
            out_tx,
            Inputs {
                server,
                tray,
                settings,
                enabled,
                check,
                bus_closed,
                settings_errors,
            },
            &clock,
            &midnight,
        );
        let _ = ended_tx.send(why);
    });
    Harness {
        out,
        server: Some(server_tx),
        tray: tray_tx,
        settings: settings_tx,
        enabled: enabled_tx,
        settings_errors: errors_tx,
        note_starts,
        tray_starts,
        check: check_tx,
        note_calls: ends.calls,
        cap_calls: ends.cap_calls,
        caps: ends.caps,
        next_id: ends.next_id,
        answering: ends.answering,
        icon_calls,
        launches,
        writes,
        now,
        ended,
        bus_closed: bus_tx,
        saved_hints,
        subscribers: ends.subscribers,
    }
}

impl Harness {
    /// The notification server's signal `e` as the bus delivers it: to every notification client still
    /// subscribed. Panics when no client takes it.
    fn broadcast(&self, e: &NotificationEvent) {
        let live: Vec<_> = self
            .subscribers
            .lock()
            .unwrap()
            .iter()
            .filter_map(Weak::upgrade)
            .collect();
        let taken = live.iter().filter(|tx| tx.send(e.clone()).is_ok()).count();
        assert!(taken > 0, "no notification client took {e:?}");
    }

    /// The notification server is replaced by `to`: shows reach it from now on, and its takeover is reported.
    fn replace_server(&self, to: &str) {
        self.reach(to);
        self.broadcast(&changed(Some(to)));
    }

    /// Shows reach the server `to` from now on (its takeover is not reported yet).
    fn reach(&self, to: &str) {
        to.clone_into(&mut self.answering.lock().unwrap());
    }

    fn send(&self, m: ServerMsg) {
        self.server.as_ref().unwrap().send(m).unwrap();
    }

    fn view(&self, v: OverviewView) {
        self.send(ServerMsg::Overview(v));
    }

    /// A reload of the settings that left `errors`; returns once the loop has taken it.
    fn reload(&self, errors: &[&str]) {
        self.reload_errors(
            errors
                .iter()
                .map(|e| SettingsError::of(None, e, e))
                .collect(),
        );
    }

    /// A reload of the settings that left `errors`; returns once the loop has taken it.
    fn reload_errors(&self, errors: Vec<SettingsError>) {
        self.settings_errors.send(errors).unwrap();
    }

    fn advance(&self, d: Duration) {
        *self.now.lock().unwrap() += d;
    }

    fn next_out(&self) -> ClientMsg {
        self.out
            .recv_timeout(WAIT)
            .expect("a message to the server")
    }

    fn next_note(&self) -> NoteCall {
        self.note_calls
            .recv_timeout(WAIT)
            .expect("a notification call")
    }

    fn next_icon(&self) -> IconCall {
        self.icon_calls.recv_timeout(WAIT).expect("a tray call")
    }

    /// Skips tray calls until one that `ok` accepts.
    fn icon_until(&self, ok: impl Fn(&IconCall) -> bool) -> IconCall {
        loop {
            let c = self.next_icon();
            if ok(&c) {
                return c;
            }
        }
    }

    /// Waits until the tray shows the model for `v`: the service has taken `v` and its menu.
    fn taken(&self, v: &OverviewView, paused: bool) {
        let want = IconCall::Set(tray_model(v, &MenuState { paused }).0);
        self.icon_until(|c| *c == want);
    }

    fn next_launch(&self) -> (Launch, Option<String>) {
        self.launches.recv_timeout(WAIT).expect("a launch")
    }

    fn menu(&self, v: &OverviewView, paused: bool, action: &TrayAction, token: Option<&str>) {
        let id = menu_id(v, paused, action);
        self.tray
            .send(TrayEvent::Menu {
                id,
                token: token.map(str::to_owned),
            })
            .unwrap();
    }

    /// Why the loop ended; panics when it does not.
    fn ended(&self) -> Ended {
        self.ended.recv_timeout(WAIT).expect("the loop ended")
    }
}

/// The menu id of `action` in the menu for `v`.
fn menu_id(v: &OverviewView, paused: bool, action: &TrayAction) -> u32 {
    tray_model(v, &MenuState { paused })
        .1
        .id_of(action)
        .expect("the action is in the menu")
}

/// `t1` idle (a first view, which only primes), then `t1` in `status`; returns once the service has taken the
/// second view (its menu is the tray's), so menu ids from it are valid.
fn prime_then(h: &Harness, status: StatusView) -> OverviewView {
    h.view(one(vec![term(1, StatusView::Idle)]));
    let v = one(vec![term(1, status)]);
    h.view(v.clone());
    h.taken(&v, false);
    v
}

fn notified(c: &NoteCall) -> &Notification {
    match c {
        NoteCall::Notify(n) => n,
        other @ NoteCall::Close(..) => panic!("expected a notification, got {other:?}"),
    }
}

/// The notification service's new owner `to` (`None`: none), as the client reports it.
fn changed(to: Option<&str>) -> NotificationEvent {
    NotificationEvent::ServerChanged {
        owner: to.map(str::to_owned),
    }
}

#[test]
fn click_reveals_with_the_token() {
    let h = start(Options::default());
    prime_then(&h, StatusView::NeedsYou);
    let n = h.next_note();
    assert_eq!(notified(&n).summary, "t1");
    h.broadcast(&NotificationEvent::Clicked {
        id: 1,
        token: Some("tok".into()),
    });
    assert_eq!(
        h.next_out(),
        ClientMsg::Reveal {
            term: tid(1),
            activation_token: Some("tok".into()),
        }
    );
}

#[test]
fn a_click_that_overtakes_its_id_still_reveals() {
    let (gate_tx, gate) = unbounded();
    let h = start(Options {
        gate: Some(gate),
        ..Options::default()
    });
    prime_then(&h, StatusView::NeedsYou);
    // The notification is on its way; its id is not back yet when the click comes.
    h.next_note();
    h.broadcast(&NotificationEvent::Clicked {
        id: 1,
        token: Some("early".into()),
    });
    gate_tx.send(()).unwrap();
    assert_eq!(
        h.next_out(),
        ClientMsg::Reveal {
            term: tid(1),
            activation_token: Some("early".into()),
        }
    );
}

/// A record store in memory; its clones share the entries.
#[derive(Clone, Default)]
struct MemShown(Arc<Mutex<Vec<(u32, String)>>>);

impl MemShown {
    fn entries(&self) -> Vec<(u32, String)> {
        self.0.lock().unwrap().clone()
    }

    /// Waits for the entries to become `want` (the loop saves on its own thread).
    fn wait_for(&self, want: &[(u32, String)]) {
        let end = Instant::now() + WAIT;
        while self.entries() != want && Instant::now() < end {
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(self.entries(), want);
    }
}

impl ShownStore for MemShown {
    fn load(&self) -> Vec<(u32, String)> {
        self.entries()
    }

    fn save(&self, shown: &[(u32, String)]) -> Result<(), TrayError> {
        *self.0.lock().unwrap() = shown.to_vec();
        Ok(())
    }
}

#[test]
fn a_dismissed_notification_leaves_the_record() {
    // The fake notifier is not recording: the record starts as a recording notifier would have left it.
    let store = MemShown(Arc::new(Mutex::new(vec![
        (1, FIRST.to_owned()),
        (2, FIRST.to_owned()),
    ])));
    let h = start(Options {
        record: Some(ShownRecord::new(Box::new(store.clone()))),
        ..Options::default()
    });
    prime_then(&h, StatusView::NeedsYou);
    h.next_note(); // id 1
    h.broadcast(&NotificationEvent::Closed { id: 1 });
    store.wait_for(&[(2, FIRST.to_owned())]);
    // An id the service does not track (and that does not exist) leaves the record as it is.
    h.broadcast(&NotificationEvent::Closed { id: 2 });
    h.broadcast(&NotificationEvent::Closed { id: 9 });
    thread::sleep(Duration::from_millis(100));
    assert_eq!(store.entries(), [(2, FIRST.to_owned())]);
}

#[test]
fn a_close_that_overtakes_its_id_leaves_the_record_when_replayed() {
    let (gate_tx, gate) = unbounded();
    let store = MemShown(Arc::new(Mutex::new(vec![(1, FIRST.to_owned())])));
    let h = start(Options {
        gate: Some(gate),
        record: Some(ShownRecord::new(Box::new(store.clone()))),
        ..Options::default()
    });
    prime_then(&h, StatusView::NeedsYou);
    h.next_note();
    h.broadcast(&NotificationEvent::Closed { id: 1 });
    thread::sleep(Duration::from_millis(100));
    assert_eq!(store.entries(), [(1, FIRST.to_owned())], "not known yet");
    gate_tx.send(()).unwrap();
    store.wait_for(&[]);
}

#[test]
fn a_hung_notification_server_does_not_stall_the_loop() {
    let (gate_tx, gate) = unbounded();
    let h = start(Options {
        gate: Some(gate),
        ..Options::default()
    });
    prime_then(&h, StatusView::NeedsYou);
    h.next_note(); // now blocked inside `notify`
    h.tray
        .send(TrayEvent::Activated {
            token: Some("a".into()),
        })
        .unwrap();
    assert!(matches!(h.next_out(), ClientMsg::ShowOverview { .. }));
    gate_tx.send(()).unwrap();
}

#[test]
fn reveal_of_detached_launches_with_the_saved_token() {
    let h = start(Options::default());
    let v = prime_then(&h, StatusView::Idle);
    h.menu(&v, false, &TrayAction::Reveal(tid(1)), Some("tok"));
    assert_eq!(
        h.next_out(),
        ClientMsg::Reveal {
            term: tid(1),
            activation_token: Some("tok".into()),
        }
    );
    // The terminal's workspace was detached: the server asks for a window.
    h.send(ServerMsg::OpenWindow {
        workspace: WorkspaceId::from(3),
    });
    assert_eq!(
        h.next_launch(),
        (
            Launch::AttachWorkspace(WorkspaceId::from(3)),
            Some("tok".into())
        )
    );
    // A token is used once.
    h.send(ServerMsg::OpenWindow {
        workspace: WorkspaceId::from(4),
    });
    assert_eq!(
        h.next_launch(),
        (Launch::AttachWorkspace(WorkspaceId::from(4)), None)
    );

    // Too late: a token is kept 5 s.
    h.menu(&v, false, &TrayAction::Reveal(tid(1)), Some("tok2"));
    h.next_out();
    h.advance(Duration::from_secs(6));
    h.send(ServerMsg::OpenWindow {
        workspace: WorkspaceId::from(3),
    });
    assert_eq!(
        h.next_launch(),
        (Launch::AttachWorkspace(WorkspaceId::from(3)), None)
    );
}

#[test]
fn tray_click_and_close_all_ask_for_the_overview() {
    let h = start(Options::default());
    h.tray
        .send(TrayEvent::Activated {
            token: Some("a".into()),
        })
        .unwrap();
    assert_eq!(
        h.next_out(),
        ClientMsg::ShowOverview {
            activation_token: Some("a".into()),
            request: OverviewRequest::Show,
        }
    );
    // Before any view the menu is the empty one.
    let empty = OverviewView::default();
    h.menu(&empty, false, &TrayAction::CloseAll, Some("b"));
    assert_eq!(
        h.next_out(),
        ClientMsg::ShowOverview {
            activation_token: Some("b".into()),
            request: OverviewRequest::ConfirmQuitAll,
        }
    );
    h.menu(&empty, false, &TrayAction::NewWindow, Some("c"));
    assert_eq!(h.next_launch(), (Launch::NewWorkspace, Some("c".into())));
}

#[test]
fn open_overview_reply_launches_it() {
    let h = start(Options::default());
    let empty = OverviewView::default();
    h.menu(&empty, false, &TrayAction::OpenOverview, Some("o"));
    assert_eq!(
        h.next_out(),
        ClientMsg::ShowOverview {
            activation_token: Some("o".into()),
            request: OverviewRequest::Show,
        }
    );
    // No window is open: the server asks the tray to open one for the Overview.
    h.send(ServerMsg::OpenOverview {
        request: OverviewRequest::ConfirmQuitAll,
    });
    assert_eq!(
        h.next_launch(),
        (
            Launch::Overview(OverviewRequest::ConfirmQuitAll),
            Some("o".into())
        )
    );
}

#[test]
fn tray_model_is_set_only_on_change() {
    let h = start(Options::default());
    let v1 = one(vec![term(1, StatusView::Idle)]);
    h.view(v1.clone());
    assert_eq!(
        h.next_icon(),
        IconCall::Set(tray_model(&v1, &MenuState::default()).0)
    );
    h.view(v1.clone());
    // The tray worker handles calls in order: had the repeat set the model, that call would come first.
    h.menu(&v1, false, &TrayAction::HideUntilRestart, None);
    assert_eq!(h.next_icon(), IconCall::Hide);
    let v2 = one(vec![term(1, StatusView::NeedsYou)]);
    h.view(v2.clone());
    let IconCall::Set(m2) = h.next_icon() else {
        panic!("expected the new model");
    };
    assert_eq!(m2, tray_model(&v2, &MenuState::default()).0);
    assert!(m2.attention, "a terminal needs you");
}

#[test]
fn clear_pause_resume_from_the_menu() {
    let (gate_tx, gate) = unbounded();
    let release = |n| (0..n).for_each(|_| gate_tx.send(()).unwrap());
    release(2);
    let h = start(Options {
        gate: Some(gate),
        ..Options::default()
    });
    h.view(one(vec![
        term(1, StatusView::Idle),
        term(2, StatusView::Idle),
    ]));
    h.view(one(vec![
        term(1, StatusView::NeedsYou),
        term(2, StatusView::Failed),
    ]));
    let shown: Vec<_> = (0..2)
        .map(|_| notified(&h.next_note()).summary.clone())
        .collect();
    assert_eq!(shown, ["t1", "t2"]);
    // A third notification, held inside `notify`: the worker reported the first two ids before taking it.
    let v = one(vec![
        term(1, StatusView::NeedsYou),
        term(2, StatusView::Done),
    ]);
    h.view(v.clone());
    h.next_note();
    h.taken(&v, false);
    h.menu(&v, false, &TrayAction::ClearNotifications, None);
    // Paused for an hour: the menu offers Resume. Menu clicks are handled in order, so Clear was handled
    // before this model was set, while the third id was still unknown.
    h.menu(&v, false, &TrayAction::PauseHour, None);
    h.taken(&v, true);
    release(100);
    assert_eq!(h.next_note(), closed(1));
    assert_eq!(h.next_note(), closed(2));
    // The third was on its way when Clear came: it is closed as soon as it arrives.
    assert_eq!(h.next_note(), closed(3));

    // Changes notify nothing while paused.
    let quiet = one(vec![term(1, StatusView::Done), term(2, StatusView::Done)]);
    h.view(quiet.clone());
    h.taken(&quiet, true);
    h.menu(&quiet, true, &TrayAction::Resume, None);
    // Resumed (menu clicks and views arrive on different channels: wait for the unpaused menu).
    h.taken(&quiet, false);
    let v = one(vec![
        term(1, StatusView::Done),
        term(2, StatusView::NeedsYou),
    ]);
    h.view(v.clone());
    // The next notification is the one after Resume: t1's Done during the pause was dropped.
    let n = h.next_note();
    assert_eq!(notified(&n).summary, "t2");
    assert!(notified(&n).body.starts_with("Needs you"));

    // Until tomorrow: quiet until the local midnight, then notifying again.
    h.taken(&v, false);
    h.menu(&v, false, &TrayAction::PauseUntilTomorrow, None);
    h.taken(&v, true);
    h.advance(MIDNIGHT.checked_sub(Duration::from_secs(1)).unwrap());
    let before = one(vec![
        term(1, StatusView::Failed),
        term(2, StatusView::NeedsYou),
    ]);
    h.view(before.clone());
    h.taken(&before, true);
    h.advance(Duration::from_secs(2));
    h.view(one(vec![
        term(1, StatusView::Failed),
        term(2, StatusView::Done),
    ]));
    let n = h.next_note();
    assert_eq!(
        notified(&n).summary,
        "t2",
        "t1's Failed came before midnight"
    );
}

#[test]
fn hide_until_restart_and_permanently() {
    let h = start(Options::default());
    let empty = OverviewView::default();
    h.menu(&empty, false, &TrayAction::HideUntilRestart, None);
    assert_eq!(h.next_icon(), IconCall::Hide);
    // The writer runs before the hide is queued, so a write would be visible by now.
    assert!(
        h.writes.try_recv().is_err(),
        "until restart leaves the settings alone"
    );
    h.menu(&empty, false, &TrayAction::HidePermanently, None);
    assert_eq!(h.next_icon(), IconCall::Hide);
    h.writes
        .try_recv()
        .expect("permanently turns the setting off");
}

#[test]
fn program_notification_is_shown() {
    let h = start(Options::default());
    h.view(one(vec![term(1, StatusView::Idle)]));
    let mut n = NotificationView::default();
    n.term = tid(1);
    n.title = Some("Build".into());
    n.body = "done <ok>".into();
    h.send(ServerMsg::TerminalNotification(n));
    let call = h.next_note();
    assert_eq!(notified(&call).summary, "Build");
    // Escaped: until the capabilities say otherwise, the server is assumed to render markup.
    assert_eq!(notified(&call).body, "done &lt;ok&gt;\nw");
}

#[test]
fn bodies_are_plain_for_a_server_without_markup() {
    let (gate_tx, gate) = unbounded();
    let h = start(Options {
        caps: Some(false),
        gate: Some(gate),
        ..Options::default()
    });
    h.view(one(vec![term(1, StatusView::Idle)]));
    let program = |body: &str| {
        let mut n = NotificationView::default();
        n.term = tid(1);
        n.body = body.into();
        ServerMsg::TerminalNotification(n)
    };
    // The capabilities are asked first, so their answer is back once the first notification is shown.
    h.send(program("first"));
    h.next_note();
    gate_tx.send(()).unwrap();
    h.send(program("a <b>"));
    let call = h.next_note();
    assert_eq!(notified(&call).body, "a <b>\nw");
    gate_tx.send(()).unwrap();
}

#[test]
fn server_gone_ends_the_loop() {
    let mut h = start(Options::default());
    h.server = None;
    assert_eq!(h.ended(), Ended::ServerGone);
}

#[test]
fn window_closed_ends_the_loop() {
    let h = start(Options::default());
    h.send(ServerMsg::WindowClosed);
    assert_eq!(h.ended(), Ended::ServerClosed);
}

#[test]
fn everything_disabled_says_goodbye() {
    let h = start(Options {
        notifier: false,
        tray: false,
        ..Options::default()
    });
    assert_eq!(h.next_out(), ClientMsg::Detach);
    assert_eq!(h.ended(), Ended::Goodbye);
}

#[test]
fn a_lost_bus_ends_the_loop_without_a_goodbye() {
    // A running service: the bus goes, the loop ends, and nothing says goodbye.
    let mut h = start(Options::default());
    h.bus_closed = None;
    assert_eq!(h.ended(), Ended::BusLost);
    assert!(
        h.out.try_recv().is_err(),
        "a Detach would stop the server restarting the helper"
    );

    // Server messages queued when the bus goes: the lost bus still wins, and a queued WindowClosed is not
    // taken for a goodbye.
    let mut h = start(Options::default());
    h.bus_closed = None;
    // The loop may be gone already; either way the first thing it saw was the bus.
    let _ = h.server.as_ref().unwrap().send(ServerMsg::WindowClosed);
    assert_eq!(h.ended(), Ended::BusLost);
    assert!(h.out.try_recv().is_err());

    // The bus and the server gone together: the bus is the one reported (the server is gone either way).
    let mut h = start(Options::default());
    h.bus_closed = None;
    h.server = None;
    assert_eq!(h.ended(), Ended::BusLost);
    assert!(h.out.try_recv().is_err());
}

#[test]
fn settings_reload_applies_to_the_next_view() {
    let h = start(Options::default());
    h.view(one(vec![term(1, StatusView::Idle)]));
    let mut s = NotificationSettings::default();
    s.needs_you = false;
    h.settings.send(s).unwrap();
    h.view(one(vec![term(1, StatusView::NeedsYou)]));
    h.view(one(vec![term(1, StatusView::Failed)]));
    let n = h.next_note();
    assert!(
        notified(&n).body.starts_with("Failed"),
        "Needs you was off: {:?}",
        notified(&n).body
    );
}

#[test]
fn service_check_hint_once() {
    let h = start(Options::default());
    h.check
        .send(ServiceCheck {
            tray_host: false,
            notification_service: true,
        })
        .unwrap();
    let ClientMsg::DesktopServices {
        tray_host,
        notification_service,
        hint,
    } = h.next_out()
    else {
        panic!("expected DesktopServices");
    };
    assert!(!tray_host && notification_service);
    assert!(
        hint.expect("a hint the first time")
            .contains("AppIndicator")
    );
    let told = *h
        .saved_hints
        .lock()
        .unwrap()
        .last()
        .expect("the hint is saved");
    assert!(told.told_tray && !told.told_notifications, "{told:?}");

    // The next helper start has been told already.
    let h = start(Options {
        hints: told,
        ..Options::default()
    });
    h.check
        .send(ServiceCheck {
            tray_host: false,
            notification_service: true,
        })
        .unwrap();
    assert_eq!(
        h.next_out(),
        ClientMsg::DesktopServices {
            tray_host: false,
            notification_service: true,
            hint: None,
        }
    );

    // Both present: nothing to say.
    let h = start(Options::default());
    h.check
        .send(ServiceCheck {
            tray_host: true,
            notification_service: true,
        })
        .unwrap();
    assert_eq!(
        h.next_out(),
        ClientMsg::DesktopServices {
            tray_host: true,
            notification_service: true,
            hint: None,
        }
    );
    assert!(
        h.saved_hints.lock().unwrap().is_empty(),
        "nothing told, nothing saved"
    );
}

#[test]
fn no_hint_for_a_service_the_helper_does_not_use() {
    let h = start(Options {
        tray: false,
        ..Options::default()
    });
    h.check
        .send(ServiceCheck {
            tray_host: false,
            notification_service: true,
        })
        .unwrap();
    // Reported as not missing: no standing "install a tray host" line for
    // an icon the user turned off.
    assert_eq!(
        h.next_out(),
        ClientMsg::DesktopServices {
            tray_host: true,
            notification_service: true,
            hint: None,
        }
    );
}

#[test]
fn no_hint_for_notifications_when_they_are_off() {
    let h = start(Options {
        notifier: false,
        ..Options::default()
    });
    h.check
        .send(ServiceCheck {
            tray_host: true,
            notification_service: false,
        })
        .unwrap();
    assert_eq!(
        h.next_out(),
        ClientMsg::DesktopServices {
            tray_host: true,
            notification_service: true,
            hint: None,
        }
    );
}

#[test]
fn a_stale_menu_click_never_runs_another_action() {
    let h = start(Options::default());
    let before = one(vec![term(1, StatusView::Idle), term(2, StatusView::Idle)]);
    h.view(before.clone());
    h.taken(&before, false);
    let reveal_t1 = menu_id(&before, false, &TrayAction::Reveal(tid(1)));
    let until_restart = menu_id(&before, false, &TrayAction::HideUntilRestart);
    // t1 closes; the host still shows the old menu and reports its ids.
    let after = one(vec![term(2, StatusView::Idle)]);
    h.view(after.clone());
    h.taken(&after, false);
    for id in [reveal_t1, until_restart] {
        h.tray.send(TrayEvent::Menu { id, token: None }).unwrap();
    }
    // Clicks are handled in order: by the Hide, the stale Reveal has been handled too.
    assert_eq!(h.next_icon(), IconCall::Hide);
    assert!(
        h.out.try_recv().is_err(),
        "the gone terminal's id revealed nothing"
    );
    assert!(
        h.writes.try_recv().is_err(),
        "Until Next Launch stayed Until Next Launch"
    );
}

#[test]
fn a_notification_withdrawn_on_its_way_is_closed_when_it_arrives() {
    let (gate_tx, gate) = unbounded();
    let h = start(Options {
        gate: Some(gate),
        ..Options::default()
    });
    prime_then(&h, StatusView::NeedsYou);
    h.next_note(); // held inside `notify`: its id is not known yet
    // The user looks at the terminal (it also changes, so the tray shows when the view was taken).
    let mut seen = term(1, StatusView::Failed);
    seen.looking = true;
    let seen = one(vec![seen]);
    h.view(seen.clone());
    h.taken(&seen, false);
    gate_tx.send(()).unwrap();
    assert_eq!(h.next_note(), closed(1), "closed as soon as its id arrives");
}

#[test]
fn invalid_tokens_never_reach_the_server_or_a_window() {
    let h = start(Options::default());
    h.tray
        .send(TrayEvent::Activated {
            token: Some("has space".into()),
        })
        .unwrap();
    assert_eq!(
        h.next_out(),
        ClientMsg::ShowOverview {
            activation_token: None,
            request: OverviewRequest::Show,
        }
    );
    h.send(ServerMsg::OpenOverview {
        request: OverviewRequest::Show,
    });
    assert_eq!(
        h.next_launch(),
        (Launch::Overview(OverviewRequest::Show), None)
    );
    let empty = OverviewView::default();
    h.menu(
        &empty,
        false,
        &TrayAction::NewWindow,
        Some(&"t".repeat(257)),
    );
    assert_eq!(
        h.next_launch(),
        (Launch::NewWorkspace, None),
        "too long for the wire"
    );
    h.menu(
        &empty,
        false,
        &TrayAction::NewWindow,
        Some(&"t".repeat(256)),
    );
    assert_eq!(
        h.next_launch(),
        (Launch::NewWorkspace, Some("t".repeat(256)))
    );
}

#[test]
fn tray_off_drops_the_icon() {
    let h = start(Options::default());
    let v = one(vec![term(1, StatusView::Idle)]);
    h.view(v.clone());
    h.taken(&v, false);
    h.enabled.send((true, false)).unwrap();
    assert_eq!(h.next_icon(), IconCall::Dropped);
    // Without an icon a view no longer reaches the tray; the notifications go on.
    h.view(one(vec![term(1, StatusView::NeedsYou)]));
    h.send(ServerMsg::WindowClosed);
    h.ended();
    assert!(h.icon_calls.try_recv().is_err(), "nothing after the drop");
}

#[test]
fn tray_on_starts_one_and_pushes_the_current_model() {
    let h = start(Options {
        tray: false,
        ..Options::default()
    });
    let v = one(vec![term(1, StatusView::NeedsYou)]);
    h.view(v.clone());
    h.enabled.send((true, true)).unwrap();
    h.taken(&v, false);
    // Already on: no second icon.
    h.enabled.send((true, true)).unwrap();
    let v2 = one(vec![term(1, StatusView::Idle)]);
    h.view(v2.clone());
    h.taken(&v2, false);
    assert_eq!(h.tray_starts.load(Ordering::SeqCst), 1);
}

#[test]
fn both_off_says_goodbye() {
    let h = start(Options::default());
    h.enabled.send((false, false)).unwrap();
    assert_eq!(h.next_out(), ClientMsg::Detach);
    h.ended();
}

#[test]
fn notifications_on_starts_the_client() {
    let h = start(Options {
        notifier: false,
        ..Options::default()
    });
    h.view(one(vec![term(1, StatusView::Idle)]));
    h.enabled.send((true, true)).unwrap();
    let mut n = NotificationView::default();
    n.term = tid(1);
    n.title = Some("Build".into());
    n.body = "done".into();
    h.send(ServerMsg::TerminalNotification(n));
    assert_eq!(notified(&h.next_note()).summary, "Build");
    assert_eq!(h.note_starts.load(Ordering::SeqCst), 1);
}

fn program_note(term: u64, body: &str) -> ServerMsg {
    let mut n = NotificationView::default();
    n.term = tid(term);
    n.body = body.into();
    ServerMsg::TerminalNotification(n)
}

#[test]
fn switching_notifications_on_shows_nothing_for_changes_made_while_off() {
    let h = start(Options::default());
    // t1 changes and changes back; t2 is in Needs you before and after; t3 and t4 do not exist yet.
    let first = one(vec![
        term(1, StatusView::Idle),
        term(2, StatusView::NeedsYou),
    ]);
    h.view(first.clone());
    h.taken(&first, false);
    h.enabled.send((false, true)).unwrap();
    let off = one(vec![
        term(1, StatusView::Failed),
        term(2, StatusView::NeedsYou),
        term(3, StatusView::NeedsYou),
    ]);
    h.view(off.clone());
    h.taken(&off, false);
    h.send(program_note(2, "while off"));
    let back = one(vec![
        term(1, StatusView::Idle),
        term(2, StatusView::NeedsYou),
        term(3, StatusView::NeedsYou),
        term(4, StatusView::Idle),
    ]);
    h.view(back.clone());
    h.taken(&back, false);
    h.enabled.send((true, true)).unwrap();
    // The first notification after switching on is for what changes after it: nothing came before it.
    let on = one(vec![
        term(1, StatusView::Idle),
        term(2, StatusView::NeedsYou),
        term(3, StatusView::NeedsYou),
        term(4, StatusView::Failed),
    ]);
    h.view(on.clone());
    h.taken(&on, false);
    assert_eq!(notified(&h.next_note()).summary, "t4");
}

#[test]
fn a_show_in_flight_at_switch_off_is_closed_and_the_next_one_stays() {
    in_flight_at_switch_off(false);
    in_flight_at_switch_off(true);
}

/// Two shows for one terminal are in flight when notifications are switched off; the server answers before
/// (`after_on` false) or after they are switched on again.
fn in_flight_at_switch_off(after_on: bool) {
    let (gate_tx, gate) = unbounded();
    let h = start(Options {
        gate: Some(gate),
        ..Options::default()
    });
    let first = one(vec![term(1, StatusView::Idle)]);
    h.view(first.clone());
    h.taken(&first, false);
    // The first is held inside `notify`, the second is queued behind it.
    let v = one(vec![term(1, StatusView::NeedsYou)]);
    h.view(v.clone());
    h.next_note();
    h.send(program_note(1, "second"));
    h.taken(&v, false);
    h.enabled.send((false, true)).unwrap();
    let idle = one(vec![term(1, StatusView::Idle)]);
    h.view(idle.clone());
    h.taken(&idle, false);
    if after_on {
        h.enabled.send((true, true)).unwrap();
        // The loop has taken the switch on once it has taken this view (Working notifies nobody).
        let working = one(vec![term(1, StatusView::Working)]);
        h.view(working.clone());
        h.taken(&working, false);
    }
    gate_tx.send(()).unwrap();
    // The retired worker never makes the second show, so it may have ended (and dropped the gate) already.
    let _ = gate_tx.send(());
    assert_eq!(
        h.next_note(),
        closed(1),
        "closed although the switch off came first"
    );
    if !after_on {
        h.enabled.send((true, true)).unwrap();
    }
    let v = one(vec![term(1, StatusView::Failed)]);
    h.view(v.clone());
    assert_eq!(notified(&h.next_note()).summary, "t1");
    // The service knows it: a click on it reveals the terminal.
    h.broadcast(&NotificationEvent::Clicked { id: 1, token: None });
    assert_eq!(
        h.next_out(),
        ClientMsg::Reveal {
            term: tid(1),
            activation_token: None,
        }
    );
}

#[test]
fn shows_decided_without_a_client_doom_nothing_later() {
    let h = start(Options {
        notifier: false,
        ..Options::default()
    });
    let first = one(vec![term(1, StatusView::Idle)]);
    h.view(first.clone());
    h.taken(&first, false);
    // Decided while there is no client: settled as failed.
    let v = one(vec![term(1, StatusView::NeedsYou)]);
    h.view(v.clone());
    h.taken(&v, false);
    h.send(program_note(1, "nobody to show it"));
    // Looked at, then a new event, after the client starts.
    let seen = {
        let mut t = term(1, StatusView::Failed);
        t.looking = true;
        one(vec![t])
    };
    h.view(seen.clone());
    h.taken(&seen, false);
    h.enabled.send((true, true)).unwrap();
    let away = one(vec![term(1, StatusView::NeedsYou)]);
    h.view(away.clone());
    h.taken(&away, false);
    h.view(one(vec![term(1, StatusView::Done)]));
    assert_eq!(notified(&h.next_note()).summary, "t1");
    h.broadcast(&NotificationEvent::Clicked { id: 1, token: None });
    assert_eq!(
        h.next_out(),
        ClientMsg::Reveal {
            term: tid(1),
            activation_token: None,
        }
    );
}

#[test]
fn a_restarted_notification_server_forgets_what_was_on_screen() {
    let h = start(Options {
        caps: Some(false),
        ..Options::default()
    });
    h.cap_calls.recv_timeout(WAIT).unwrap(); // the read at start
    h.view(one(vec![
        term(1, StatusView::Idle),
        term(2, StatusView::Idle),
    ]));
    let v = one(vec![
        term(1, StatusView::NeedsYou),
        term(2, StatusView::Idle),
    ]);
    h.view(v.clone());
    h.taken(&v, false);
    assert_eq!(notified(&h.next_note()).summary, "t1"); // id 1

    // A click waits for an id (7) the service does not know yet; then the server restarts and numbers again
    // from 7. The service has handled the change once it asks for the capabilities again.
    h.broadcast(&NotificationEvent::Clicked { id: 7, token: None });
    h.next_id.store(6, Ordering::SeqCst);
    h.replace_server(":1.2");
    h.cap_calls.recv_timeout(WAIT).unwrap();

    // A click on the old server's id 1 reveals nothing.
    h.broadcast(&NotificationEvent::Clicked {
        id: 1,
        token: Some("old".into()),
    });
    // Clear All Notifications closes nothing (a pause and a resume order it before what follows).
    h.menu(&v, false, &TrayAction::ClearNotifications, None);
    h.menu(&v, false, &TrayAction::PauseHour, None);
    h.taken(&v, true);
    h.menu(&v, true, &TrayAction::Resume, None);
    h.taken(&v, false);
    // Looking at the terminal closes nothing.
    let mut seen = term(1, StatusView::Failed);
    seen.looking = true;
    let seen = one(vec![seen, term(2, StatusView::Idle)]);
    h.view(seen.clone());
    h.taken(&seen, false);

    // A notification of the new server with id 7: the first call after all that is its show, not a close, and
    // its click (not the one that waited across the restart) reveals it.
    let mut again = term(1, StatusView::Failed);
    again.looking = true;
    h.view(one(vec![again, term(2, StatusView::NeedsYou)]));
    assert_eq!(notified(&h.next_note()).summary, "t2");
    h.broadcast(&NotificationEvent::Clicked {
        id: 7,
        token: Some("new".into()),
    });
    assert_eq!(
        h.next_out(),
        ClientMsg::Reveal {
            term: tid(2),
            activation_token: Some("new".into()),
        }
    );
}

#[test]
fn a_restarted_notification_server_is_asked_for_its_capabilities_again() {
    let h = start(Options {
        caps: Some(true),
        ..Options::default()
    });
    h.cap_calls.recv_timeout(WAIT).unwrap();
    h.view(one(vec![term(1, StatusView::Idle)]));
    // The new server renders no markup.
    *h.caps.lock().unwrap() = Some(false);
    h.replace_server(":1.2");
    h.cap_calls.recv_timeout(WAIT).unwrap();
    // The worker has the answer by the time it shows the first notification. A click on that notification is
    // answered only after the loop has taken the worker's results in order (the answer, then the id).
    h.send(program_note(1, "first"));
    h.next_note();
    h.broadcast(&NotificationEvent::Clicked { id: 1, token: None });
    assert!(matches!(h.next_out(), ClientMsg::Reveal { .. }));
    h.send(program_note(1, "a <b>"));
    assert_eq!(notified(&h.next_note()).body, "a <b>\nw");
}

#[test]
fn a_new_server_that_numbers_from_1_again_reveals_only_its_own() {
    let mut h = start(Options {
        caps: Some(false),
        ..Options::default()
    });
    h.cap_calls.recv_timeout(WAIT).unwrap();
    h.view(one(vec![
        term(1, StatusView::Idle),
        term(2, StatusView::Idle),
    ]));
    let a = one(vec![
        term(1, StatusView::NeedsYou),
        term(2, StatusView::Idle),
    ]);
    h.view(a.clone());
    h.taken(&a, false);
    assert_eq!(notified(&h.next_note()).summary, "t1"); // id 1, on screen for t1
    // The server restarts and numbers from 1 again.
    h.next_id.store(0, Ordering::SeqCst);
    h.replace_server(":1.2");
    h.cap_calls.recv_timeout(WAIT).unwrap();
    h.view(one(vec![
        term(1, StatusView::NeedsYou),
        term(2, StatusView::NeedsYou),
    ]));
    assert_eq!(notified(&h.next_note()).summary, "t2"); // id 1 again, for t2
    h.broadcast(&NotificationEvent::Clicked {
        id: 1,
        token: Some("new".into()),
    });
    assert_eq!(
        h.next_out(),
        ClientMsg::Reveal {
            term: tid(2),
            activation_token: Some("new".into()),
        }
    );
    // At exit both notifications numbered 1 are closed, each at the server that showed it.
    h.server = None;
    assert_eq!(h.ended(), Ended::ServerGone);
    let mut closes: Vec<_> = h.note_calls.try_iter().collect();
    closes.sort_by_key(|c| format!("{c:?}"));
    assert_eq!(
        closes,
        [
            NoteCall::Close(1, ":1.1".into()),
            NoteCall::Close(1, ":1.2".into())
        ]
    );
}

#[test]
fn a_click_buffered_before_the_restart_does_not_replay_into_the_new_id() {
    let h = start(Options {
        caps: Some(false),
        ..Options::default()
    });
    h.cap_calls.recv_timeout(WAIT).unwrap();
    // Nothing is on screen: a click on id 1 waits for its id.
    h.broadcast(&NotificationEvent::Clicked {
        id: 1,
        token: Some("old".into()),
    });
    h.replace_server(":1.2");
    h.cap_calls.recv_timeout(WAIT).unwrap();
    h.view(one(vec![term(1, StatusView::Idle)]));
    let v = one(vec![term(1, StatusView::NeedsYou)]);
    h.view(v.clone());
    h.taken(&v, false);
    assert_eq!(notified(&h.next_note()).summary, "t1"); // the new server's id 1
    h.broadcast(&NotificationEvent::Clicked {
        id: 1,
        token: Some("new".into()),
    });
    // The first message is the new click's: the buffered one did not replay.
    assert_eq!(
        h.next_out(),
        ClientMsg::Reveal {
            term: tid(1),
            activation_token: Some("new".into()),
        }
    );
}

#[test]
fn a_notification_the_replaced_server_answered_across_a_change_is_not_tracked() {
    let (gate_tx, gate) = unbounded();
    let mut h = start(Options {
        caps: Some(false),
        gate: Some(gate),
        rendezvous: true,
        ..Options::default()
    });
    h.cap_calls.recv_timeout(WAIT).unwrap();
    h.view(one(vec![
        term(1, StatusView::Idle),
        term(2, StatusView::Idle),
    ]));
    let v = one(vec![
        term(1, StatusView::NeedsYou),
        term(2, StatusView::Idle),
    ]);
    h.view(v.clone());
    h.taken(&v, false);
    // The show reached the first server and is held inside `notify`; the server is replaced. The loop took the
    // change when `replace_server` returned, and has handled it once it has taken a view sent after it (a
    // terminal appears). Then the first server's answer (id 1) comes.
    assert_eq!(notified(&h.next_note()).summary, "t1");
    h.replace_server(":1.2");
    let w = one(vec![
        term(1, StatusView::NeedsYou),
        term(2, StatusView::Idle),
        term(3, StatusView::Idle),
    ]);
    h.view(w.clone());
    h.taken(&w, false);
    gate_tx.send(()).unwrap();
    gate_tx.send(()).unwrap();
    h.view(one(vec![
        term(1, StatusView::NeedsYou),
        term(2, StatusView::NeedsYou),
        term(3, StatusView::Idle),
    ]));
    assert_eq!(notified(&h.next_note()).summary, "t2"); // id 2, from the new server
    // A click on the old answer's id (1) reveals nothing, and nothing was closed: the first message is the
    // click on t2's own.
    h.broadcast(&NotificationEvent::Clicked {
        id: 1,
        token: Some("stale".into()),
    });
    h.broadcast(&NotificationEvent::Clicked {
        id: 2,
        token: Some("new".into()),
    });
    assert_eq!(
        h.next_out(),
        ClientMsg::Reveal {
            term: tid(2),
            activation_token: Some("new".into()),
        }
    );
    // Looking at terminal 1 closes nothing either: its show was never tracked.
    let mut seen = term(1, StatusView::NeedsYou);
    seen.looking = true;
    let seen = one(vec![
        seen,
        term(2, StatusView::NeedsYou),
        term(3, StatusView::Idle),
    ]);
    h.view(seen.clone());
    h.taken(&seen, false);
    assert!(h.note_calls.try_recv().is_err(), "nothing was closed");
    // At exit each notification is closed at the server that showed it: the old answer's id 1 at the old one.
    h.server = None;
    assert_eq!(h.ended(), Ended::ServerGone);
    let mut closes: Vec<_> = h.note_calls.try_iter().collect();
    closes.sort_by_key(|c| format!("{c:?}"));
    assert_eq!(
        closes,
        [
            NoteCall::Close(1, ":1.1".into()),
            NoteCall::Close(2, ":1.2".into())
        ]
    );
}

/// Two notifications (terminals 1 and 2) on screen; returns once both are shown.
fn two_on_screen(h: &Harness) {
    h.view(one(vec![
        term(1, StatusView::Idle),
        term(2, StatusView::Idle),
    ]));
    let v = one(vec![
        term(1, StatusView::NeedsYou),
        term(2, StatusView::NeedsYou),
    ]);
    h.view(v.clone());
    h.taken(&v, false);
    assert!(matches!(h.next_note(), NoteCall::Notify(_)));
    assert!(matches!(h.next_note(), NoteCall::Notify(_)));
}

#[test]
fn ending_closes_what_is_on_screen_before_returning() {
    // The server is gone.
    let mut h = start(Options::default());
    prime_then(&h, StatusView::NeedsYou);
    assert!(matches!(h.next_note(), NoteCall::Notify(_)));
    h.server = None;
    assert_eq!(h.ended(), Ended::ServerGone);
    assert_eq!(
        h.note_calls.try_recv(),
        Ok(closed(1)),
        "closed before run returned"
    );

    // The server closed the window.
    let h = start(Options::default());
    prime_then(&h, StatusView::NeedsYou);
    assert!(matches!(h.next_note(), NoteCall::Notify(_)));
    h.send(ServerMsg::WindowClosed);
    assert_eq!(h.ended(), Ended::ServerClosed);
    assert_eq!(h.note_calls.try_recv(), Ok(closed(1)));

    // Two terminals.
    let mut h = start(Options::default());
    two_on_screen(&h);
    h.server = None;
    assert_eq!(h.ended(), Ended::ServerGone);
    let mut closes: Vec<_> = h.note_calls.try_iter().collect();
    closes.sort_by_key(|c| format!("{c:?}"));
    assert_eq!(closes, [closed(1), closed(2)]);
}

#[test]
fn a_bus_lost_as_the_loop_takes_an_enable_change_beats_its_goodbye() {
    // The settings turn everything off, and the bus goes after `select!` took that change but before it is
    // handled: the loop reports the lost bus, and nothing says goodbye (#352).
    let h = start(Options {
        close_bus_on_enabled: true,
        ..Options::default()
    });
    h.enabled.send((false, false)).unwrap();
    assert_eq!(h.ended(), Ended::BusLost);
    assert!(
        h.out.try_recv().is_err(),
        "a Detach would stop the server restarting the helper"
    );
}

#[test]
fn a_lost_bus_makes_no_close_calls() {
    let mut h = start(Options::default());
    prime_then(&h, StatusView::NeedsYou);
    assert!(matches!(h.next_note(), NoteCall::Notify(_)));
    h.bus_closed = None;
    assert_eq!(h.ended(), Ended::BusLost);
    assert!(h.note_calls.try_recv().is_err());
}

#[test]
fn a_hung_show_does_not_hold_the_exit_past_its_deadline() {
    let (gate_tx, gate) = unbounded();
    let mut h = start(Options {
        gate: Some(gate),
        exit_wait: Some(Duration::from_millis(100)),
        ..Options::default()
    });
    prime_then(&h, StatusView::NeedsYou);
    assert!(matches!(h.next_note(), NoteCall::Notify(_))); // the server hangs inside this call
    h.server = None;
    assert_eq!(h.ended(), Ended::ServerGone);
    // The server answers at last: the worker closes what it shows, as it does after a retirement.
    gate_tx.send(()).unwrap();
    assert_eq!(h.next_note(), closed(1));
}

#[test]
fn a_goodbye_from_the_settings_closes_what_is_on_screen_before_returning() {
    let h = start(Options::default());
    prime_then(&h, StatusView::NeedsYou);
    assert!(matches!(h.next_note(), NoteCall::Notify(_)));
    h.enabled.send((false, false)).unwrap();
    assert_eq!(h.ended(), Ended::Goodbye);
    assert_eq!(
        h.note_calls.try_recv(),
        Ok(closed(1)),
        "closed before run returned"
    );
}

#[test]
fn a_goodbye_from_the_settings_waits_for_the_notification_worker() {
    // The server hangs inside a show: the worker cannot end, so the wait for it runs its whole deadline.
    let wait = Duration::from_millis(100);
    let (gate_tx, gate) = unbounded();
    let h = start(Options {
        gate: Some(gate),
        exit_wait: Some(wait),
        ..Options::default()
    });
    prime_then(&h, StatusView::NeedsYou);
    assert!(matches!(h.next_note(), NoteCall::Notify(_)));
    let sent = Instant::now();
    h.enabled.send((false, false)).unwrap();
    assert_eq!(h.ended(), Ended::Goodbye);
    assert!(sent.elapsed() >= wait, "returned without waiting");
    gate_tx.send(()).unwrap();
    assert_eq!(h.next_note(), closed(1));
}

#[test]
fn a_capabilities_answer_from_the_old_server_is_dropped() {
    let (cap_tx, cap_gate) = unbounded();
    let h = start(Options {
        caps: Some(false),
        cap_gate: Some(cap_gate),
        rendezvous: true,
        ..Options::default()
    });
    // The read at start is held: the old server will answer "no markup".
    h.cap_calls.recv_timeout(WAIT).unwrap();
    // The server changes; the loop has handled the change once it has taken a view sent after it.
    h.replace_server(":1.2");
    let v = one(vec![term(1, StatusView::Idle)]);
    h.view(v.clone());
    h.taken(&v, false);
    // The old server's answer comes after the change. Once the read the change asked for has started, that
    // answer is the loop's to take; the new server never answers.
    cap_tx.send(()).unwrap();
    h.cap_calls.recv_timeout(WAIT).unwrap();
    *h.caps.lock().unwrap() = None;
    h.send(program_note(1, "a <b>"));
    // The change's read and the one before the show fail.
    cap_tx.send(()).unwrap();
    cap_tx.send(()).unwrap();
    assert_eq!(
        notified(&h.next_note()).body,
        "a &lt;b&gt;\nw",
        "escaped: markup is assumed until the new server answers"
    );
}

#[test]
fn a_client_started_again_assumes_markup_until_it_answers() {
    let h = start(Options {
        caps: Some(false),
        ..Options::default()
    });
    h.view(one(vec![term(1, StatusView::Idle)]));
    // The capabilities ("no markup") are read before this show, so the loop has them by the switch off.
    h.send(program_note(1, "first"));
    h.next_note();
    *h.caps.lock().unwrap() = None;
    h.enabled.send((false, true)).unwrap();
    assert_eq!(h.next_note(), closed(1));
    h.enabled.send((true, true)).unwrap();
    h.send(program_note(1, "a <b>"));
    assert_eq!(
        notified(&h.next_note()).body,
        "a &lt;b&gt;\nw",
        "escaped: the new client has not answered"
    );
}

#[test]
fn a_client_retired_by_a_switch_off_reaches_the_loop_with_nothing() {
    let (close_tx, close_gate) = unbounded();
    let h = start(Options {
        close_gate: Some(close_gate),
        ..Options::default()
    });
    prime_then(&h, StatusView::NeedsYou);
    assert!(matches!(h.next_note(), NoteCall::Notify(_)));
    // Switched off: the old client closes id 1 against a slow server, and lives until that call ends.
    h.enabled.send((false, true)).unwrap();
    assert_eq!(h.next_note(), closed(1));
    // Switched on: the new client shows the next notification (the switch on applies before the view).
    h.enabled.send((true, true)).unwrap();
    h.view(one(vec![term(1, StatusView::Failed)]));
    assert!(matches!(h.next_note(), NoteCall::Notify(_)));
    // Each click reveals once.
    for token in ["a", "b"] {
        h.broadcast(&NotificationEvent::Clicked {
            id: 1,
            token: Some(token.into()),
        });
    }
    for token in ["a", "b"] {
        assert_eq!(
            h.next_out(),
            ClientMsg::Reveal {
                term: tid(1),
                activation_token: Some(token.into()),
            }
        );
    }
    close_tx.send(()).unwrap();
}

#[test]
fn the_exit_waits_for_a_worker_retired_by_a_switch_off() {
    let wait = Duration::from_millis(100);
    let (close_tx, close_gate) = unbounded();
    let mut h = start(Options {
        close_gate: Some(close_gate),
        exit_wait: Some(wait),
        ..Options::default()
    });
    two_on_screen(&h);
    // Switched off: one close is held by a slow server, the other queued behind it.
    h.enabled.send((false, true)).unwrap();
    assert!(matches!(h.next_note(), NoteCall::Close(..)));
    let sent = Instant::now();
    h.server = None;
    assert_eq!(h.ended(), Ended::ServerGone);
    assert!(
        sent.elapsed() >= wait,
        "returned without waiting for the retired worker"
    );
    close_tx.send(()).unwrap();
    assert!(matches!(h.next_note(), NoteCall::Close(..)));
}

#[test]
fn a_worker_result_taken_with_a_settings_goodbye_is_still_closed() {
    // A show's answer and a switch-off are both ready at one `select!`, which picks one at random: in 40 runs
    // the order that once dropped the answer (8d7e4f0) is missed with probability 2^-40.
    for _ in 0..40 {
        answer_and_goodbye_together();
    }
}

/// The loop is held in a launch while a show is answered (id 1) and both settings are switched off; when it
/// goes on, the answer and the switch-off are ready together. The id is closed before the loop returns.
fn answer_and_goodbye_together() {
    let (gate_tx, gate) = unbounded();
    let (entered_tx, entered) = unbounded();
    let (release_tx, release) = unbounded();
    let h = start(Options {
        gate: Some(gate),
        park: Some((entered_tx, release)),
        ..Options::default()
    });
    two_shows_in_flight(&h);
    h.send(ServerMsg::OpenWindow {
        workspace: WorkspaceId::from(1),
    });
    entered.recv_timeout(WAIT).unwrap();
    // t1's show is answered; once t2's has started, t1's answer waits in the loop's channel.
    gate_tx.send(()).unwrap();
    assert!(matches!(h.next_note(), NoteCall::Notify(_)));
    h.enabled.send((false, false)).unwrap();
    release_tx.send(()).unwrap();
    gate_tx.send(()).unwrap();
    assert_eq!(h.ended(), Ended::Goodbye);
    let calls: Vec<_> = h.note_calls.try_iter().collect();
    assert!(calls.contains(&closed(1)), "{calls:?}");
}

/// Shows for terminals 1 and 2 are decided; returns once t1's is held inside `notify`, t2's queued behind it.
fn two_shows_in_flight(h: &Harness) {
    h.view(one(vec![
        term(1, StatusView::Idle),
        term(2, StatusView::Idle),
    ]));
    h.view(one(vec![
        term(1, StatusView::NeedsYou),
        term(2, StatusView::NeedsYou),
    ]));
    assert!(matches!(h.next_note(), NoteCall::Notify(_)));
}

mod servers;
mod settings;
