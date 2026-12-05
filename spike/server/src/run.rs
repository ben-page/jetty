//! Spike server: one PTY + `TermCore`, a coalescing/flow-controlled core loop, and a local socket.
//!
//! The core loop is transport-agnostic (`Session` + `ClientHandle`) so the client can also run it
//! in-process with no serialization, which isolates the IPC hop for measurement.

use crate::core::TermCore;
use crossbeam_channel::{Receiver, Sender, bounded, unbounded};
use interprocess::local_socket::{GenericNamespaced, ListenerOptions, Stream, prelude::*};
use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};
use spike_proto::{ClientMsg, FrameReader, PROTO_VERSION, ServerMsg, write_msg};
use std::io::{self, Read, Write};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// Maximum updates in flight before the client must ack.
pub const MAX_UNACKED: u64 = 2;
/// Minimum interval between updates to one client.
pub const MIN_UPDATE_INTERVAL: Duration = Duration::from_millis(4);
/// A client must send `Hello` within this time.
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(2);

pub struct ServerConfig {
    pub socket_name: String,
    pub shell: Vec<String>,
    pub cols: u16,
    pub rows: u16,
}

/// Messages into the core loop.
pub enum CoreIn {
    Pty(Vec<u8>),
    PtyClosed,
    Input(Vec<u8>),
    Resize { cols: u16, rows: u16 },
    Ack { client: u64, seq: u64 },
    Attach(ClientHandle),
    Detach { client: u64 },
}

/// A connected viewer: the core loop sends `ServerMsg`s into `tx`.
pub struct ClientHandle {
    pub id: u64,
    pub tx: Sender<ServerMsg>,
    /// Joined on shutdown so `Exited` is delivered before `run` returns.
    pub writer: Option<JoinHandle<()>>,
}

/// A running shell plus its core loop.
pub struct Session {
    pub tx: Sender<CoreIn>,
    pub core: JoinHandle<()>,
}

/// Spawns the shell on a PTY, a PTY reader thread, and the core loop thread.
pub fn start_session(shell: &[String], cols: u16, rows: u16) -> io::Result<Session> {
    let pty = native_pty_system()
        .openpty(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        })
        .map_err(io::Error::other)?;
    let (program, args) = shell
        .split_first()
        .ok_or_else(|| io::Error::other("empty shell command"))?;
    let mut cmd = CommandBuilder::new(program);
    cmd.args(args);
    cmd.env("TERM", "xterm-256color");
    if let Ok(cwd) = std::env::current_dir() {
        cmd.cwd(cwd);
    }
    let mut child = pty.slave.spawn_command(cmd).map_err(io::Error::other)?;
    drop(pty.slave);
    let reader = pty.master.try_clone_reader().map_err(io::Error::other)?;
    let writer = pty.master.take_writer().map_err(io::Error::other)?;

    let (tx, rx) = unbounded::<CoreIn>();
    // Bounded so a fast producer is back-pressured at the PTY instead of growing memory.
    let (pty_tx, pty_rx) = bounded::<Vec<u8>>(16);
    spawn_pty_reader(reader, pty_tx);
    let core = thread::Builder::new().name("core".into()).spawn(move || {
        core_loop(TermCore::new(cols, rows), pty.master, writer, rx, pty_rx);
        let _ = child.kill();
        let _ = child.wait();
    })?;
    Ok(Session { tx, core })
}

fn spawn_pty_writer(mut writer: Box<dyn Write + Send>) -> Sender<Vec<u8>> {
    let (tx, rx) = unbounded::<Vec<u8>>();
    let _ = thread::Builder::new()
        .name("pty-write".into())
        .spawn(move || {
            for bytes in rx {
                if writer
                    .write_all(&bytes)
                    .and_then(|()| writer.flush())
                    .is_err()
                {
                    return;
                }
            }
        });
    tx
}

fn spawn_pty_reader(mut reader: Box<dyn Read + Send>, tx: Sender<Vec<u8>>) {
    let _ = thread::Builder::new()
        .name("pty-read".into())
        .spawn(move || {
            let mut buf = vec![0u8; 64 * 1024];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => return,
                    Ok(n) => {
                        if tx.send(buf[..n].to_vec()).is_err() {
                            return;
                        }
                    }
                }
            }
        });
}

struct Attached {
    handle: ClientHandle,
    sent_seq: u64,
    acked_seq: u64,
    last_send: Instant,
}

impl Attached {
    fn can_send(&self) -> bool {
        self.sent_seq - self.acked_seq < MAX_UNACKED
    }
}

/// Owns the terminal state. Feeds PTY output, coalesces damage, and sends updates to the
/// attached client subject to `MAX_UNACKED` and `MIN_UPDATE_INTERVAL`.
pub fn core_loop(
    mut core: TermCore,
    master: Box<dyn MasterPty + Send>,
    pty_writer: Box<dyn Write + Send>,
    rx: Receiver<CoreIn>,
    pty_rx: Receiver<Vec<u8>>,
) {
    let mut client: Option<Attached> = None;
    // Input goes to the PTY on its own thread: a blocking write must never stop this thread
    // from draining PTY output, or a program that floods output without reading stdin
    // deadlocks against a large paste.
    let input_tx = spawn_pty_writer(pty_writer);
    loop {
        let wait = match &client {
            Some(c) if core.is_dirty() && c.can_send() => {
                (c.last_send + MIN_UPDATE_INTERVAL).saturating_duration_since(Instant::now())
            }
            _ => Duration::from_secs(3600),
        };
        // PTY output is read straight from its bounded channel (no forwarding thread);
        // a closed PTY channel means the shell exited.
        let msg = crossbeam_channel::select! {
            recv(pty_rx) -> chunk => Some(chunk.map_or(CoreIn::PtyClosed, CoreIn::Pty)),
            recv(rx) -> m => match m { Ok(m) => Some(m), Err(_) => return },
            default(wait) => None,
        };
        match msg {
            Some(CoreIn::Pty(bytes)) => core.feed(&bytes),
            Some(CoreIn::PtyClosed) => {
                if let Some(mut c) = client.take() {
                    let _ = c.handle.tx.send(ServerMsg::Exited);
                    drop(c.handle.tx);
                    if let Some(w) = c.handle.writer.take() {
                        let _ = w.join();
                    }
                }
                return;
            }
            Some(CoreIn::Input(bytes)) => {
                let _ = input_tx.send(bytes);
            }
            Some(CoreIn::Resize { cols, rows }) => {
                core.resize(cols, rows);
                let _ = master.resize(PtySize {
                    rows,
                    cols,
                    pixel_width: 0,
                    pixel_height: 0,
                });
            }
            Some(CoreIn::Ack { client: id, seq }) => {
                if let Some(c) = client.as_mut().filter(|c| c.handle.id == id) {
                    c.acked_seq = c.acked_seq.max(seq.min(c.sent_seq));
                }
            }
            Some(CoreIn::Attach(handle)) => {
                // A new client replaces the old one; dropping the old sender ends its writer.
                let snapshot = core.snapshot();
                if handle.tx.send(snapshot).is_ok() {
                    client = Some(Attached {
                        handle,
                        sent_seq: 0,
                        acked_seq: 0,
                        last_send: Instant::now(),
                    });
                }
            }
            Some(CoreIn::Detach { client: id }) => {
                if client.as_ref().is_some_and(|c| c.handle.id == id) {
                    client = None;
                }
            }
            None => {}
        }
        if let Some(c) = client.as_mut()
            && core.is_dirty()
            && c.can_send()
            && c.last_send.elapsed() >= MIN_UPDATE_INTERVAL
        {
            let seq = c.sent_seq + 1;
            if let Some(mut update) = core.take_update(seq) {
                if let ServerMsg::Update { sent_at_us, .. } = &mut update {
                    *sent_at_us = spike_proto::now_us();
                }
                if c.handle.tx.send(update).is_err() {
                    client = None;
                } else {
                    c.sent_seq = seq;
                    c.last_send = Instant::now();
                }
            }
        }
    }
}

/// Runs the socket server until the shell exits. One client at a time; a new connection
/// replaces the previous one.
pub fn run(cfg: ServerConfig) -> io::Result<()> {
    let session = start_session(&cfg.shell, cfg.cols, cfg.rows)?;
    let name = cfg.socket_name.clone().to_ns_name::<GenericNamespaced>()?;
    let listener = ListenerOptions::new().name(name).create_sync()?;
    let core_tx = session.tx.clone();
    thread::Builder::new()
        .name("accept".into())
        .spawn(move || {
            let mut next_id = 1u64;
            for conn in listener.incoming() {
                let Ok(conn) = conn else { continue };
                let id = next_id;
                next_id += 1;
                let core_tx = core_tx.clone();
                // Handshake per connection so a silent client can't block the accept loop.
                let _ = thread::Builder::new()
                    .name(format!("client-{id}-hello"))
                    .spawn(move || {
                        if let Err(e) = serve_client(id, conn, core_tx) {
                            eprintln!("spike-server: client {id} rejected: {e}");
                        }
                    });
            }
        })?;
    session
        .core
        .join()
        .map_err(|_| io::Error::other("core thread panicked"))
}

fn serve_client(id: u64, conn: Stream, core_tx: Sender<CoreIn>) -> io::Result<()> {
    let peer = conn.peer_creds()?.euid();
    if !peer_allowed(peer, own_euid()?) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("peer euid {peer:?} is not the server's user"),
        ));
    }
    conn.set_recv_timeout(Some(HANDSHAKE_TIMEOUT))?;
    let conn = SharedStream::new(conn);
    let mut send_half = conn.clone();
    let mut reader = FrameReader::new(conn);
    match reader.read_msg::<ClientMsg>()? {
        Some(ClientMsg::Hello { proto }) if proto == PROTO_VERSION => {}
        other => {
            return Err(io::Error::other(format!(
                "expected Hello v{PROTO_VERSION}, got {other:?}"
            )));
        }
    }
    reader.get_ref().get().set_recv_timeout(None)?;
    let (tx, rx) = unbounded::<ServerMsg>();
    let writer = thread::Builder::new()
        .name(format!("client-{id}-write"))
        .spawn(move || {
            for msg in rx {
                if write_msg(&mut send_half, &msg).is_err() {
                    return;
                }
            }
        })?;
    core_tx
        .send(CoreIn::Attach(ClientHandle {
            id,
            tx,
            writer: Some(writer),
        }))
        .map_err(|_| io::Error::other("core loop gone"))?;
    thread::Builder::new()
        .name(format!("client-{id}-read"))
        .spawn(move || {
            loop {
                let msg = match reader.read_msg::<ClientMsg>() {
                    Ok(Some(m)) => m,
                    Ok(None) | Err(_) => break,
                };
                let forwarded = match msg {
                    ClientMsg::Input(bytes) => CoreIn::Input(bytes),
                    ClientMsg::Resize { cols, rows } => CoreIn::Resize { cols, rows },
                    ClientMsg::Ack { seq } => CoreIn::Ack { client: id, seq },
                    ClientMsg::Hello { .. } => continue,
                };
                if core_tx.send(forwarded).is_err() {
                    return;
                }
            }
            let _ = core_tx.send(CoreIn::Detach { client: id });
        })?;
    Ok(())
}

/// A local-socket stream shared between a reader and a writer thread
/// (`&Stream` implements `Read` and `Write`).
#[derive(Clone)]
pub struct SharedStream(Arc<Stream>);

impl SharedStream {
    pub fn new(stream: Stream) -> Self {
        Self(Arc::new(stream))
    }

    pub fn get(&self) -> &Stream {
        &self.0
    }
}

impl Read for SharedStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        (&*self.0).read(buf)
    }
}

impl Write for SharedStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        (&*self.0).write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        (&*self.0).flush()
    }
}

/// Only connections from the server's own user may attach (abstract sockets have no file permissions).
pub fn peer_allowed(peer_euid: Option<u32>, own_euid: u32) -> bool {
    peer_euid == Some(own_euid)
}

/// Effective user ID of this process.
pub fn own_euid() -> io::Result<u32> {
    use std::os::unix::fs::MetadataExt;
    Ok(std::fs::metadata("/proc/self")?.uid())
}
