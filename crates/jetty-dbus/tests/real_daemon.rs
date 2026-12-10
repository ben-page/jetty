//! Against a real `dbus-daemon`: each test starts a private daemon on a socket in its own temporary directory and
//! never touches the user's session bus. Run with `cargo test -p jetty-dbus -- --ignored --test-threads=1`.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::{BufRead, BufReader};
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crossbeam_channel::unbounded;
use jetty_dbus::{
    AppIdentity, BusAddress, Connection, Expiry, MatchRule, MenuItem, Message, Notification,
    NotificationEvent, Notifications, Properties, Reply, RequestNameReply, Signature,
    StatusNotifier, TrayEvent, TrayModel, Value, name_has_owner, name_owner_changes,
    parse_addresses, release_name, request_name,
};

const WAIT: Duration = Duration::from_secs(5);

/// The application's identity on the bus.
fn identity() -> AppIdentity {
    AppIdentity {
        name: "Example App".into(),
        notification_icon: "org.example.app".into(),
        desktop_entry: "org.example.App".into(),
        item_id: "example-app".into(),
        item_title: "Example App".into(),
        click_label: "Open".into(),
    }
}

/// A private `dbus-daemon`, killed and its directory removed when dropped.
struct Daemon {
    child: Child,
    dir: PathBuf,
    address: String,
}

impl Daemon {
    fn start() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .subsec_nanos();
        let dir = std::env::temp_dir().join(format!(
            "jetty-dbus-test-{}-{}-{nanos}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&dir).unwrap();
        let child = match Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address=1"])
            .arg(format!("--address=unix:dir={}", dir.display()))
            .env_remove("DBUS_SESSION_BUS_ADDRESS")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
        {
            Ok(child) => child,
            Err(e) => {
                let _ = std::fs::remove_dir_all(&dir);
                panic!("dbus-daemon runs: {e}");
            }
        };
        // The guard exists before anything else can panic, so a failure below still kills the daemon.
        let mut daemon = Self {
            child,
            dir,
            address: String::new(),
        };
        // Read the printed address on a thread, so a daemon that prints nothing fails the test in bounded time
        // (killing the daemon ends the read).
        let stdout = daemon.child.stdout.take().expect("a piped stdout");
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut line = String::new();
            let read = BufReader::new(stdout).read_line(&mut line).map(|_| line);
            let _ = tx.send(read);
        });
        let line = rx
            .recv_timeout(WAIT)
            .expect("dbus-daemon printed its address in time")
            .expect("reading dbus-daemon's address");
        line.trim().clone_into(&mut daemon.address);
        assert!(
            daemon.address.starts_with("unix:"),
            "address: {:?}",
            daemon.address
        );
        daemon
    }

    /// The uid the daemon expects: ours, read from the directory we created.
    fn uid(&self) -> u32 {
        std::fs::metadata(&self.dir).unwrap().uid()
    }

    fn connect(&self) -> Connection {
        let addresses = parse_addresses(&self.address).unwrap();
        let Some(BusAddress::UnixPath(path)) = addresses.first() else {
            panic!("expected a path address: {}", self.address);
        };
        assert!(path.starts_with(&self.dir), "the daemon is private");
        Connection::over(UnixStream::connect(path).unwrap(), self.uid()).unwrap()
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
#[ignore = "needs dbus-daemon; run with --ignored"]
fn real_hello_and_request_name() {
    let daemon = Daemon::start();
    let a = daemon.connect();
    assert!(a.unique_name().starts_with(':'), "{}", a.unique_name());
    assert_eq!(
        request_name(&a, "org.jetty.Test").unwrap(),
        RequestNameReply::PrimaryOwner
    );
    assert_eq!(
        request_name(&a, "org.jetty.Test").unwrap(),
        RequestNameReply::AlreadyOwner
    );
    // `open` parses the printed address (with its guid) and connects the same way.
    let b = Connection::open(&parse_addresses(&daemon.address).unwrap(), daemon.uid()).unwrap();
    assert_eq!(
        request_name(&b, "org.jetty.Test").unwrap(),
        RequestNameReply::Exists
    );
    release_name(&a, "org.jetty.Test").unwrap();
    assert_eq!(
        request_name(&b, "org.jetty.Test").unwrap(),
        RequestNameReply::PrimaryOwner
    );
}

#[test]
#[ignore = "needs dbus-daemon; run with --ignored"]
fn real_name_has_owner() {
    let daemon = Daemon::start();
    let a = daemon.connect();
    let watcher = daemon.connect();
    let changes = name_owner_changes(&watcher, "org.jetty.Owned").unwrap();
    assert!(!name_has_owner(&a, "org.jetty.Owned").unwrap());
    request_name(&a, "org.jetty.Owned").unwrap();
    assert!(name_has_owner(&watcher, "org.jetty.Owned").unwrap());
    let owner = a.unique_name().to_owned();
    assert_eq!(
        changes.recv_timeout(WAIT).unwrap(),
        (None, Some(owner.clone()))
    );
    a.close();
    assert_eq!(changes.recv_timeout(WAIT).unwrap(), (Some(owner), None));
    assert!(!name_has_owner(&watcher, "org.jetty.Owned").unwrap());
}

#[test]
#[ignore = "needs dbus-daemon; run with --ignored"]
fn real_signal_round_trip() {
    let daemon = Daemon::start();
    let listener = daemon.connect();
    let emitter = daemon.connect();
    let rx = listener
        .signals(
            MatchRule::new()
                .sender(emitter.unique_name())
                .interface("org.jetty.Test")
                .member("Ping")
                .arg0("hello"),
        )
        .unwrap();
    emitter
        .emit(
            "/t",
            "org.jetty.Test",
            "Ping",
            "su",
            vec![Value::Str("other".into()), Value::U32(1)],
        )
        .unwrap();
    emitter
        .emit(
            "/t",
            "org.jetty.Test",
            "Ping",
            "su",
            vec![Value::Str("hello".into()), Value::U32(2)],
        )
        .unwrap();
    let m = rx.recv_timeout(WAIT).unwrap();
    assert_eq!(m.sender.as_deref(), Some(emitter.unique_name()));
    assert_eq!(m.path.as_deref(), Some("/t"));
    assert_eq!(m.body, vec![Value::Str("hello".into()), Value::U32(2)]);
}

#[test]
#[ignore = "needs dbus-daemon; run with --ignored"]
fn real_call_round_trip() {
    let daemon = Daemon::start();
    let server = daemon.connect();
    let mut props = Properties::new();
    props.set("org.jetty.Test", "Title", Value::Str("Jetty".into()));
    server.export("/props", Box::new(props)).unwrap();
    server
        .export(
            "/echo",
            Box::new(|m: &Message| Reply::Ok(m.signature.clone(), m.body.clone())),
        )
        .unwrap();
    let client = daemon.connect();

    let mut m = Message::method_call("/echo", "Echo");
    m.destination = Some(server.unique_name().into());
    m.interface = Some("org.jetty.Test".into());
    m.signature = Signature::parse("a{sv}").unwrap();
    let dict = Value::Dict(
        Signature::parse("s").unwrap(),
        Signature::parse("v").unwrap(),
        vec![(
            Value::Str("k".into()),
            Value::Variant(Box::new(Value::I64(-5))),
        )],
    );
    m.body = vec![dict.clone()];
    assert_eq!(client.call(m, WAIT).unwrap().body, vec![dict]);

    let mut get = Message::method_call("/props", "Get");
    get.destination = Some(server.unique_name().into());
    get.interface = Some("org.freedesktop.DBus.Properties".into());
    get.signature = Signature::parse("ss").unwrap();
    get.body = vec![
        Value::Str("org.jetty.Test".into()),
        Value::Str("Title".into()),
    ];
    assert_eq!(
        client.call(get, WAIT).unwrap().body,
        vec![Value::Variant(Box::new(Value::Str("Jetty".into())))]
    );
}

#[test]
#[ignore = "needs dbus-daemon; run with --ignored"]
fn real_well_known_sender_is_checked_against_its_owner() {
    let daemon = Daemon::start();
    let owner = daemon.connect();
    request_name(&owner, "org.jetty.Owner").unwrap();
    let rogue = daemon.connect();
    let listener = daemon.connect();
    let rx = listener
        .signals(MatchRule::new().sender("org.jetty.Owner").member("Act"))
        .unwrap();
    let sync = listener
        .signals(MatchRule::new().sender(rogue.unique_name()).member("Sync"))
        .unwrap();
    // The daemon delivers a signal addressed to `listener` whatever its rules say.
    for member in ["Act", "Sync"] {
        let mut m = Message::signal("/t", "org.jetty.Test", member);
        m.destination = Some(listener.unique_name().into());
        m.signature = Signature::parse("s").unwrap();
        m.body = vec![Value::Str("forged".into())];
        rogue.send(m).unwrap();
    }
    sync.recv_timeout(WAIT).unwrap();
    owner
        .emit(
            "/t",
            "org.jetty.Test",
            "Act",
            "s",
            vec![Value::Str("real".into())],
        )
        .unwrap();
    let m = rx.recv_timeout(WAIT).unwrap();
    assert_eq!(m.body, vec![Value::Str("real".into())]);
    assert_eq!(m.sender.as_deref(), Some(owner.unique_name()));
}

#[test]
#[ignore = "needs dbus-daemon; run with --ignored"]
fn real_notify_against_a_fake_server() {
    const NAME: &str = "org.freedesktop.Notifications";
    const PATH: &str = "/org/freedesktop/Notifications";
    let daemon = Daemon::start();
    let server = daemon.connect();
    let (calls_tx, calls) = mpsc::channel();
    server
        .export(
            PATH,
            Box::new(move |m: &Message| {
                calls_tx.send(m.clone()).unwrap();
                match m.member.as_deref() {
                    Some("Notify") => {
                        Reply::Ok(Signature::parse("u").unwrap(), vec![Value::U32(7)])
                    }
                    Some("GetCapabilities") => Reply::Ok(
                        Signature::parse("as").unwrap(),
                        vec![Value::Array(
                            Signature::parse("s").unwrap(),
                            vec![Value::Str("actions".into())],
                        )],
                    ),
                    _ => Reply::empty(),
                }
            }),
        )
        .unwrap();
    assert_eq!(
        request_name(&server, NAME).unwrap(),
        RequestNameReply::PrimaryOwner
    );
    let client = daemon.connect();
    let (tx, events) = unbounded::<NotificationEvent>();
    let notes = Notifications::new(&client, &identity(), tx).unwrap();
    assert_eq!(notes.owner_at_start(), Some(server.unique_name()));
    assert_eq!(notes.capabilities().unwrap(), vec!["actions"]);
    let shown = notes
        .notify(&Notification {
            summary: "Build".into(),
            body: "Failed".into(),
            urgency: 1,
            expiry: Expiry::ServerDefault,
        })
        .unwrap();
    // The bus names the server that answered by its unique name.
    assert_eq!(shown.id, 7);
    assert_eq!(shown.server, server.unique_name());
    let _ = calls.recv_timeout(WAIT).unwrap(); // GetCapabilities
    let notify = calls.recv_timeout(WAIT).unwrap();
    assert_eq!(notify.member.as_deref(), Some("Notify"));
    assert_eq!(notify.signature.as_str(), "susssasa{sv}i");
    let emit = |member: &str, sig: &str, body: Vec<Value>| {
        server.emit(PATH, NAME, member, sig, body).unwrap();
    };
    emit(
        "ActivationToken",
        "us",
        vec![Value::U32(7), Value::Str("tok".into())],
    );
    emit(
        "ActionInvoked",
        "us",
        vec![Value::U32(7), Value::Str("default".into())],
    );
    emit(
        "NotificationClosed",
        "uu",
        vec![Value::U32(7), Value::U32(2)],
    );
    assert_eq!(
        events.recv_timeout(WAIT).unwrap(),
        NotificationEvent::Clicked {
            id: 7,
            token: Some("tok".into())
        }
    );
    assert_eq!(
        events.recv_timeout(WAIT).unwrap(),
        NotificationEvent::Closed { id: 7 }
    );
    notes.close(shown.id, &shown.server).unwrap();
    let close = calls.recv_timeout(WAIT).unwrap();
    assert_eq!(close.member.as_deref(), Some("CloseNotification"));
    assert_eq!(close.destination.as_deref(), Some(server.unique_name()));
}

/// A connection owning `name` whose object at `path` answers every call with an empty reply, after forwarding
/// it to the returned channel.
fn recording_service(
    daemon: &Daemon,
    name: &str,
    path: &str,
) -> (Connection, mpsc::Receiver<Message>) {
    let c = daemon.connect();
    let (tx, rx) = mpsc::channel();
    c.export(
        path,
        Box::new(move |m: &Message| {
            tx.send(m.clone()).unwrap();
            Reply::empty()
        }),
    )
    .unwrap();
    assert_eq!(
        request_name(&c, name).unwrap(),
        RequestNameReply::PrimaryOwner
    );
    (c, rx)
}

#[test]
#[ignore = "needs dbus-daemon; run with --ignored"]
fn real_sni_registration() {
    const WATCHER: &str = "org.kde.StatusNotifierWatcher";
    let daemon = Daemon::start();
    let (watcher, calls) = recording_service(&daemon, WATCHER, "/StatusNotifierWatcher");
    let app = daemon.connect();
    let (tx, events) = unbounded::<TrayEvent>();
    let model = TrayModel {
        tooltip: "Jetty".into(),
        menu: vec![MenuItem::Action {
            id: 1,
            label: "Open Overview".into(),
            enabled: true,
        }],
        ..TrayModel::default()
    };
    let item = StatusNotifier::start(&app, &identity(), model, tx).unwrap();
    let name = format!("org.kde.StatusNotifierItem-{}-1", std::process::id());
    let register = calls.recv_timeout(WAIT).unwrap();
    assert_eq!(
        register.member.as_deref(),
        Some("RegisterStatusNotifierItem")
    );
    assert_eq!(register.body, vec![Value::Str(name.clone())]);
    assert_eq!(register.sender.as_deref(), Some(app.unique_name()));
    // The host side: read a property, click the icon and a menu entry, as a tray host does.
    let call = |path: &str, interface: &str, member: &str, sig: &str, body: Vec<Value>| {
        let mut m = Message::method_call(path, member);
        m.destination = Some(name.clone());
        m.interface = Some(interface.into());
        m.signature = Signature::parse(sig).unwrap();
        m.body = body;
        watcher.call(m, WAIT).unwrap()
    };
    let id = call(
        "/StatusNotifierItem",
        "org.freedesktop.DBus.Properties",
        "Get",
        "ss",
        vec![
            Value::Str("org.kde.StatusNotifierItem".into()),
            Value::Str("Id".into()),
        ],
    );
    assert_eq!(
        id.body,
        vec![Value::Variant(Box::new(Value::Str("example-app".into())))]
    );
    call(
        "/StatusNotifierItem",
        "org.kde.StatusNotifierItem",
        "Activate",
        "ii",
        vec![Value::I32(0), Value::I32(0)],
    );
    assert_eq!(
        events.recv_timeout(WAIT).unwrap(),
        TrayEvent::Activated { token: None }
    );
    let layout = call(
        "/MenuBar",
        "com.canonical.dbusmenu",
        "GetLayout",
        "iias",
        vec![
            Value::I32(0),
            Value::I32(-1),
            Value::Array(Signature::parse("s").unwrap(), vec![]),
        ],
    );
    assert_eq!(layout.signature.as_str(), "u(ia{sv}av)");
    call(
        "/MenuBar",
        "com.canonical.dbusmenu",
        "Event",
        "isvu",
        vec![
            Value::I32(1),
            Value::Str("clicked".into()),
            Value::Variant(Box::new(Value::I32(0))),
            Value::U32(0),
        ],
    );
    assert_eq!(
        events.recv_timeout(WAIT).unwrap(),
        TrayEvent::Menu { id: 1, token: None }
    );
    let ping = call(
        "/StatusNotifierItem",
        "org.freedesktop.DBus.Peer",
        "Ping",
        "",
        vec![],
    );
    assert_eq!(ping.body, Vec::<Value>::new());
    // Hidden, the watcher's daemon no longer sees the name; shown again, the item registers again.
    item.hide().unwrap();
    assert!(!name_has_owner(&watcher, &name).unwrap());
    item.show().unwrap();
    assert!(name_has_owner(&watcher, &name).unwrap());
    assert_eq!(
        calls.recv_timeout(WAIT).unwrap().member.as_deref(),
        Some("RegisterStatusNotifierItem")
    );
}
