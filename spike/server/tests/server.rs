use interprocess::local_socket::{GenericNamespaced, Stream, prelude::*};
use spike_proto::{ClientMsg, FrameReader, PROTO_VERSION, Row, ServerMsg, write_msg};
use spike_server::run::{ServerConfig, SharedStream, run};
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread;
use std::time::{Duration, Instant};

static COUNTER: AtomicU32 = AtomicU32::new(0);

fn start(shell: &[&str]) -> (String, thread::JoinHandle<std::io::Result<()>>) {
    let name = format!(
        "spike-test-{}-{}.sock",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::SeqCst)
    );
    let cfg = ServerConfig {
        socket_name: name.clone(),
        shell: shell.iter().map(|s| s.to_string()).collect(),
        cols: 80,
        rows: 24,
    };
    (name, thread::spawn(move || run(cfg)))
}

struct Client {
    reader: FrameReader<SharedStream>,
    writer: SharedStream,
}

impl Client {
    fn connect(name: &str) -> Client {
        let deadline = Instant::now() + Duration::from_secs(3);
        let stream = loop {
            let ns = name.to_ns_name::<GenericNamespaced>().unwrap();
            match Stream::connect(ns) {
                Ok(s) => break s,
                Err(_) if Instant::now() < deadline => thread::sleep(Duration::from_millis(20)),
                Err(e) => panic!("connect failed: {e}"),
            }
        };
        stream
            .set_recv_timeout(Some(Duration::from_millis(100)))
            .unwrap();
        let shared = SharedStream::new(stream);
        let mut c = Client {
            reader: FrameReader::new(shared.clone()),
            writer: shared,
        };
        c.send(ClientMsg::Hello {
            proto: PROTO_VERSION,
        });
        c
    }

    fn send(&mut self, msg: ClientMsg) {
        write_msg(&mut self.writer, &msg).unwrap();
    }

    /// Next message within `timeout`, or None.
    fn recv(&mut self, timeout: Duration) -> Option<ServerMsg> {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            match self.reader.read_msg::<ServerMsg>() {
                Ok(Some(m)) => return Some(m),
                Ok(None) => return None,
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    continue;
                }
                Err(e) => panic!("read error: {e}"),
            }
        }
        None
    }

    /// Reads messages until one has a row satisfying `pred`.
    fn wait_for_row(&mut self, timeout: Duration, pred: impl Fn(&str) -> bool) -> bool {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if let Some(msg) = self.recv(deadline - Instant::now()) {
                if let ServerMsg::Update { seq, .. } = &msg {
                    let seq = *seq;
                    self.send(ClientMsg::Ack { seq });
                }
                if rows_of(&msg).iter().any(|r| pred(&text(r))) {
                    return true;
                }
            }
        }
        false
    }
}

fn rows_of(msg: &ServerMsg) -> Vec<Row> {
    match msg {
        ServerMsg::Snapshot { lines, .. } => lines.clone(),
        ServerMsg::Update { changed, .. } => changed.clone(),
        ServerMsg::Exited => vec![],
    }
}

fn text(r: &Row) -> String {
    r.cells.iter().map(|c| c.ch).collect()
}

#[test]
fn snapshot_on_connect_shows_shell_output() {
    let (name, _h) = start(&["sh", "-c", "printf hi; sleep 5"]);
    let mut c = Client::connect(&name);
    assert!(c.wait_for_row(Duration::from_secs(5), |t| t.contains("hi")));
}

#[test]
fn input_is_echoed() {
    let (name, _h) = start(&["sh"]);
    let mut c = Client::connect(&name);
    c.send(ClientMsg::Input(b"echo abc123\n".to_vec()));
    assert!(c.wait_for_row(Duration::from_secs(5), |t| t.contains("abc123")));
}

#[test]
fn unacked_client_gets_at_most_two_updates() {
    let (name, _h) = start(&["sh", "-c", "yes | head -c 50000000; sleep 5"]);
    let mut c = Client::connect(&name);
    assert!(matches!(
        c.recv(Duration::from_secs(2)),
        Some(ServerMsg::Snapshot { .. })
    ));
    let start = Instant::now();
    let mut seqs = vec![];
    while start.elapsed() < Duration::from_secs(1) {
        if let Some(ServerMsg::Update { seq, .. }) = c.recv(Duration::from_millis(100)) {
            seqs.push(seq);
        }
    }
    assert!(seqs.len() <= 2, "got {} updates without acking", seqs.len());
    assert!(!seqs.is_empty(), "expected some updates");
    for seq in seqs {
        c.send(ClientMsg::Ack { seq });
    }
    // Flow must resume after acking; generous timeout because this checks liveness, not latency.
    assert!(c.wait_for_row(Duration::from_secs(5), |t| t.trim() == "y"));
}

#[test]
fn reconnect_gets_snapshot_and_shell_survives() {
    let (name, _h) = start(&["sh"]);
    {
        let mut c = Client::connect(&name);
        c.send(ClientMsg::Input(b"export MARK=zz9\n".to_vec()));
        thread::sleep(Duration::from_millis(200));
    }
    let mut c = Client::connect(&name);
    assert!(matches!(
        c.recv(Duration::from_secs(2)),
        Some(ServerMsg::Snapshot { .. })
    ));
    c.send(ClientMsg::Input(b"echo $MARK\n".to_vec()));
    assert!(c.wait_for_row(Duration::from_secs(5), |t| t.trim() == "zz9"));
}

#[test]
fn exit_sends_exited() {
    let (name, h) = start(&["sh", "-c", "sleep 0.3; exit 0"]);
    let mut c = Client::connect(&name);
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut exited = false;
    while Instant::now() < deadline && !exited {
        match c.recv(Duration::from_millis(200)) {
            Some(ServerMsg::Exited) => exited = true,
            Some(ServerMsg::Update { seq, .. }) => c.send(ClientMsg::Ack { seq }),
            _ => {}
        }
    }
    assert!(exited);
    assert!(h.join().unwrap().is_ok());
}

#[test]
fn silent_client_does_not_block_others() {
    let (name, _h) = start(&["sh", "-c", "printf ready; sleep 5"]);
    // Connect and never send Hello.
    let deadline = Instant::now() + Duration::from_secs(3);
    let _silent = loop {
        match Stream::connect(name.clone().to_ns_name::<GenericNamespaced>().unwrap()) {
            Ok(s) => break s,
            Err(_) if Instant::now() < deadline => thread::sleep(Duration::from_millis(20)),
            Err(e) => panic!("connect failed: {e}"),
        }
    };
    let mut c = Client::connect(&name);
    assert!(matches!(
        c.recv(Duration::from_secs(1)),
        Some(ServerMsg::Snapshot { .. })
    ));
}

#[test]
fn only_same_user_peers_allowed() {
    use spike_server::run::peer_allowed;
    assert!(peer_allowed(Some(1000), 1000));
    assert!(!peer_allowed(Some(0), 1000));
    assert!(!peer_allowed(None, 1000));
}

#[test]
fn large_paste_into_flooding_program_does_not_deadlock() {
    // `yes` floods output and never reads stdin: a big paste fills the tty input buffer.
    // Writing input on the thread that drains PTY output would block it forever.
    let (name, _h) = start(&["sh", "-c", "stty raw -echo; yes"]);
    let mut c = Client::connect(&name);
    assert!(matches!(
        c.recv(Duration::from_secs(2)),
        Some(ServerMsg::Snapshot { .. })
    ));
    c.send(ClientMsg::Input(b"x\n".repeat(256 * 1024)));
    // Drain for a moment, acking, then require updates to keep flowing.
    let settle = Instant::now() + Duration::from_secs(2);
    while Instant::now() < settle {
        if let Some(ServerMsg::Update { seq, .. }) = c.recv(Duration::from_millis(100)) {
            c.send(ClientMsg::Ack { seq });
        }
    }
    let mut later = 0;
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if let Some(ServerMsg::Update { seq, .. }) = c.recv(Duration::from_millis(100)) {
            later += 1;
            c.send(ClientMsg::Ack { seq });
        }
    }
    assert!(
        later > 0,
        "server stopped producing updates after a large paste (deadlock)"
    );
}
