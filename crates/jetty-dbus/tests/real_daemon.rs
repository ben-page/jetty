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

use jetty_dbus::{
    BusAddress, Connection, MatchRule, Message, Properties, Reply, RequestNameReply, Signature,
    Value, name_has_owner, name_owner_changes, parse_addresses, release_name, request_name,
};

const WAIT: Duration = Duration::from_secs(5);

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
