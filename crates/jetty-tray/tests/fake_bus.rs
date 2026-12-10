//! The real service on the real D-Bus adapters (`Notifications`, `StatusNotifier` behind `SniTray`), against a
//! fake notification server and a fake `StatusNotifierWatcher` on the in-process bus. Never the user's bus. The
//! identity is not Jetty's, so a string that reaches the desktop comes from the identity given: a notification's
//! app name and the item's `Id` are checked end to end.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::atomic::{AtomicU32, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, bounded, never, unbounded};
use jetty_config::NotificationSettings;
use jetty_dbus::testing::{FakeBus, FakePeer};
use jetty_dbus::{
    AppIdentity, Message, Notifications, PROPERTIES_INTERFACE, Reply, Signature, Value,
};
use jetty_protocol::{
    ClientMsg, OverviewRequest, OverviewTab, OverviewTerminal, OverviewView, OverviewWorkspace,
    ServerMsg, StatusView, TerminalId, WorkspaceId,
};
use jetty_tray::{
    ConfigWriter, FileHints, Hints, Inputs, Launch, Launcher, MenuState, NotificationClient,
    NotificationEvent, SniTray, TrayError, TrayService, tray_model,
};

const WAIT: Duration = Duration::from_secs(5);
const NOTIFICATIONS: &str = "org.freedesktop.Notifications";
const NOTIFICATIONS_PATH: &str = "/org/freedesktop/Notifications";
const WATCHER: &str = "org.kde.StatusNotifierWatcher";

/// An application's identity whose every string differs from Jetty's.
fn identity() -> AppIdentity {
    AppIdentity {
        name: "Example App".into(),
        notification_icon: "org.example.app".into(),
        tray_icon: "org.example.app-tray".into(),
        desktop_entry: "org.example.App".into(),
        item_id: "example-app".into(),
        item_title: "Example App".into(),
        click_label: "Open".into(),
    }
}

fn sig(s: &str) -> Signature {
    Signature::parse(s).unwrap()
}

/// A notification server: every call to the returned channel, `Notify` answered with ids 1, 2, ….
fn notification_server(bus: &FakeBus) -> (FakePeer, Receiver<Message>) {
    notification_server_from(bus, 1)
}

/// A notification server whose first id is `first`.
fn notification_server_from(bus: &FakeBus, first: u32) -> (FakePeer, Receiver<Message>) {
    let peer = bus.peer(NOTIFICATIONS);
    let (tx, rx) = unbounded();
    let next = AtomicU32::new(first);
    peer.handle(NOTIFICATIONS_PATH, move |m: &Message| {
        tx.send(m.clone()).unwrap();
        match m.member.as_deref() {
            Some("Notify") => Reply::Ok(
                sig("u"),
                vec![Value::U32(next.fetch_add(1, Ordering::SeqCst))],
            ),
            Some("GetCapabilities") => Reply::Ok(
                sig("as"),
                vec![Value::Array(sig("s"), vec![Value::Str("actions".into())])],
            ),
            Some("CloseNotification") => Reply::empty(),
            _ => Reply::unknown_method(m),
        }
    });
    (peer, rx)
}

/// A watcher: every call to the returned channel, each answered empty.
fn watcher(bus: &FakeBus) -> (FakePeer, Receiver<Message>) {
    let peer = bus.peer(WATCHER);
    let (tx, rx) = unbounded();
    peer.handle("/StatusNotifierWatcher", move |m: &Message| {
        tx.send(m.clone()).unwrap();
        Reply::empty()
    });
    (peer, rx)
}

fn signal(peer: &FakePeer, member: &str, id: u32, text: &str) {
    peer.emit(
        NOTIFICATIONS_PATH,
        NOTIFICATIONS,
        member,
        "us",
        vec![Value::U32(id), Value::Str(text.into())],
    )
    .unwrap();
}

struct NoLaunch;

impl Launcher for NoLaunch {
    fn launch(&self, what: Launch, _token: Option<String>) -> std::io::Result<()> {
        panic!("nothing should be launched: {what:?}");
    }
}

struct NoWrite;

impl ConfigWriter for NoWrite {
    fn hide_permanently(&self) -> Result<(), TrayError> {
        panic!("nothing should be written");
    }
}

fn view(status: StatusView) -> OverviewView {
    view_of(&[(7, status)])
}

/// One workspace with a terminal `agent<n>` for each `(n, status)`.
fn view_of(terms: &[(u64, StatusView)]) -> OverviewView {
    let terminals = terms
        .iter()
        .map(|(n, status)| {
            let mut t = OverviewTerminal::default();
            t.view.id = TerminalId::from(*n);
            t.view.status = *status;
            t.title = "agent".into();
            t
        })
        .collect();
    let mut tab = OverviewTab::default();
    tab.terminals = terminals;
    let mut w = OverviewWorkspace::default();
    w.id = WorkspaceId::from(1);
    w.name = "repo".into();
    w.tabs = vec![tab];
    let mut v = OverviewView::default();
    v.workspaces = vec![w];
    v
}

fn next_member(calls: &Receiver<Message>, member: &str) -> Message {
    let deadline = Instant::now() + WAIT;
    loop {
        let m = calls
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap_or_else(|_| panic!("a {member} call"));
        if m.member.as_deref() == Some(member) {
            return m;
        }
    }
}

/// The service on the bus: what a test drives and reads.
struct Rig {
    server_tx: crossbeam_channel::Sender<ServerMsg>,
    out: Receiver<ClientMsg>,
    runner: thread::JoinHandle<()>,
    item_name: String,
    /// One message per notification-server change the loop has taken from its client.
    changes: Receiver<()>,
}

/// The client's events, passed on to the loop through a rendezvous: a server change is reported on the returned
/// channel once the loop has taken it, so whatever the test sends after that is handled after the change.
fn rendezvous(from: Receiver<NotificationEvent>) -> (Receiver<NotificationEvent>, Receiver<()>) {
    let (to_loop, events) = bounded(0);
    let (changes_tx, changes) = unbounded();
    thread::spawn(move || {
        for e in from {
            let server_changed = matches!(e, NotificationEvent::ServerChanged { .. });
            if to_loop.send(e).is_err() {
                return;
            }
            if server_changed {
                let _ = changes_tx.send(());
            }
        }
    });
    (events, changes)
}

/// Starts the service on `conn` with the tray item registered with `watcher_calls`' watcher.
fn start_service(conn: &jetty_dbus::Connection, watcher_calls: &Receiver<Message>) -> Rig {
    let (notes_tx, notes) = unbounded();
    let notifier = Notifications::new(conn, &identity(), notes_tx).unwrap();
    let (events, changes) = rendezvous(notes);
    let (tray_tx, tray) = unbounded();
    let start_model = tray_model(&OverviewView::default(), &MenuState::default()).0;
    let item = SniTray::start(conn, &identity(), &[], start_model, tray_tx).unwrap();
    let register = next_member(watcher_calls, "RegisterStatusNotifierItem");
    let Some(Value::Str(item_name)) = register.body.first().cloned() else {
        panic!("the item registers with its name");
    };

    let (out_tx, out) = unbounded();
    let (server_tx, server_msgs) = unbounded();
    let service = TrayService::new(
        Some(NotificationClient::new(notifier, events)),
        Some(item),
        NoLaunch,
        NoWrite,
        NotificationSettings::default(),
        Hints::default(),
        Box::new(FileHints::new(
            std::env::temp_dir().join("jetty-tray-test-unused-hints"),
        )),
    );
    let runner = thread::spawn(move || {
        service.run(
            out_tx,
            Inputs {
                server: server_msgs,
                tray,
                settings: never(),
                enabled: never(),
                check: never(),
                bus_closed: never(),
            },
            &Instant::now,
            &|| None,
        );
    });
    Rig {
        server_tx,
        out,
        runner,
        item_name,
        changes,
    }
}

#[test]
fn overview_notifies_and_a_click_reveals_through_the_bus() {
    let bus = FakeBus::new();
    let (server, server_calls) = notification_server(&bus);
    let (watcher, watcher_calls) = watcher(&bus);
    let conn = bus.connect();

    let Rig {
        server_tx,
        out,
        runner,
        item_name,
        ..
    } = start_service(&conn, &watcher_calls);

    // A first view only primes; a terminal then needing you is notified.
    server_tx
        .send(ServerMsg::Overview(view(StatusView::Idle)))
        .unwrap();
    server_tx
        .send(ServerMsg::Overview(view(StatusView::NeedsYou)))
        .unwrap();
    let notify = next_member(&server_calls, "Notify");
    assert_eq!(
        notify.body[0],
        Value::Str("Example App".into()),
        "the app name is the identity's"
    );
    assert_eq!(notify.body[3], Value::Str("agent".into()), "the summary");
    assert_eq!(
        notify.body[4],
        Value::Str("Needs you\nrepo".into()),
        "the body"
    );

    // The user clicks it; the server sent an activation token first.
    signal(&server, "ActivationToken", 1, "tok-1");
    signal(&server, "ActionInvoked", 1, "default");
    assert_eq!(
        out.recv_timeout(WAIT).unwrap(),
        ClientMsg::Reveal {
            term: TerminalId::from(7),
            activation_token: Some("tok-1".into()),
        }
    );

    // The item's `Id` is the identity's.
    let mut get = Message::method_call("/StatusNotifierItem", "Get");
    get.destination = Some(item_name.clone());
    get.interface = Some(PROPERTIES_INTERFACE.into());
    get.signature = sig("ss");
    get.body = vec![
        Value::Str("org.kde.StatusNotifierItem".into()),
        Value::Str("Id".into()),
    ];
    assert_eq!(
        watcher.connection().call(get, WAIT).unwrap().body,
        [Value::Variant(Box::new(Value::Str("example-app".into())))]
    );

    // The panel activates the tray item: the Overview is asked for.
    let mut activate = Message::method_call("/StatusNotifierItem", "Activate");
    activate.destination = Some(item_name);
    activate.interface = Some("org.kde.StatusNotifierItem".into());
    activate.signature = sig("ii");
    activate.body = vec![Value::I32(0), Value::I32(0)];
    watcher.connection().call(activate, WAIT).unwrap();
    assert_eq!(
        out.recv_timeout(WAIT).unwrap(),
        ClientMsg::ShowOverview {
            activation_token: None,
            request: OverviewRequest::Show,
        }
    );

    drop(server_tx);
    runner.join().unwrap();
}

#[test]
fn a_stale_id_from_a_new_notification_server_reveals_nothing() {
    let bus = FakeBus::new();
    let (old, old_calls) = notification_server(&bus);
    let (_watcher, watcher_calls) = watcher(&bus);
    let conn = bus.connect();
    let rig = start_service(&conn, &watcher_calls);
    rig.server_tx
        .send(ServerMsg::Overview(view(StatusView::Idle)))
        .unwrap();
    rig.server_tx
        .send(ServerMsg::Overview(view(StatusView::NeedsYou)))
        .unwrap();
    next_member(&old_calls, "Notify");

    // The server is replaced by one that numbers its notifications from 5.
    let (new, new_calls) = replace_server(&bus, &old, 5, &rig.changes);

    // A click on the old server's id 1 arrives from the new server: it reveals nothing. The terminal needs
    // you again; the new notification (id 5) is the one a click reveals.
    signal(&new, "ActivationToken", 1, "tok-stale");
    signal(&new, "ActionInvoked", 1, "default");
    rig.server_tx
        .send(ServerMsg::Overview(view(StatusView::Done)))
        .unwrap();
    rig.server_tx
        .send(ServerMsg::Overview(view(StatusView::NeedsYou)))
        .unwrap();
    next_member(&new_calls, "Notify");
    signal(&new, "ActivationToken", 5, "tok-new");
    signal(&new, "ActionInvoked", 5, "default");
    assert_eq!(
        rig.out.recv_timeout(WAIT).unwrap(),
        ClientMsg::Reveal {
            term: TerminalId::from(7),
            activation_token: Some("tok-new".into()),
        }
    );

    drop(rig.server_tx);
    rig.runner.join().unwrap();
}

/// Replaces the notification server: the old one leaves, a new one numbering from `first` takes the name.
/// Returns once the loop has taken both changes (`changes`, [`Rig::changes`]): what the test sends next is
/// decided in the new server's generation.
fn replace_server(
    bus: &FakeBus,
    old: &FakePeer,
    first: u32,
    changes: &Receiver<()>,
) -> (FakePeer, Receiver<Message>) {
    let observer = bus.connect();
    let gone = jetty_dbus::name_owner_changes(&observer, NOTIFICATIONS).unwrap();
    old.connection().close();
    while gone.recv_timeout(WAIT).unwrap().1.is_some() {}
    let new = notification_server_from(bus, first);
    // The old owner leaving, then the new one arriving.
    for _ in 0..2 {
        changes.recv_timeout(WAIT).unwrap();
    }
    new
}

#[test]
fn a_new_server_that_numbers_from_1_again_reveals_only_its_own() {
    let bus = FakeBus::new();
    let (old, old_calls) = notification_server(&bus);
    let (_watcher, watcher_calls) = watcher(&bus);
    let conn = bus.connect();
    let rig = start_service(&conn, &watcher_calls);
    let send = |v: OverviewView| rig.server_tx.send(ServerMsg::Overview(v)).unwrap();
    send(view_of(&[(7, StatusView::Idle), (8, StatusView::Idle)]));
    send(view_of(&[(7, StatusView::NeedsYou), (8, StatusView::Idle)]));
    next_member(&old_calls, "Notify"); // id 1, for terminal 7

    let (new, new_calls) = replace_server(&bus, &old, 1, &rig.changes);
    send(view_of(&[
        (7, StatusView::NeedsYou),
        (8, StatusView::NeedsYou),
    ]));
    next_member(&new_calls, "Notify"); // id 1 again, for terminal 8
    signal(&new, "ActivationToken", 1, "tok-new");
    signal(&new, "ActionInvoked", 1, "default");
    assert_eq!(
        rig.out.recv_timeout(WAIT).unwrap(),
        ClientMsg::Reveal {
            term: TerminalId::from(8),
            activation_token: Some("tok-new".into()),
        }
    );
    drop(rig.server_tx);
    rig.runner.join().unwrap();
}

#[test]
fn a_click_buffered_before_the_restart_does_not_replay_into_the_new_id() {
    let bus = FakeBus::new();
    let (old, _old_calls) = notification_server(&bus);
    let (_watcher, watcher_calls) = watcher(&bus);
    let conn = bus.connect();
    let rig = start_service(&conn, &watcher_calls);
    // A click on id 1 before the service knows any id 1 waits for it; then the server is replaced.
    signal(&old, "ActivationToken", 1, "tok-old");
    signal(&old, "ActionInvoked", 1, "default");
    let (new, new_calls) = replace_server(&bus, &old, 1, &rig.changes);
    let send = |v: OverviewView| rig.server_tx.send(ServerMsg::Overview(v)).unwrap();
    send(view(StatusView::Idle));
    send(view(StatusView::NeedsYou));
    next_member(&new_calls, "Notify"); // the new server's id 1
    signal(&new, "ActivationToken", 1, "tok-new");
    signal(&new, "ActionInvoked", 1, "default");
    assert_eq!(
        rig.out.recv_timeout(WAIT).unwrap(),
        ClientMsg::Reveal {
            term: TerminalId::from(7),
            activation_token: Some("tok-new".into()),
        }
    );
    drop(rig.server_tx);
    rig.runner.join().unwrap();
}
