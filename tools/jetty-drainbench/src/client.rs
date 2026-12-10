//! The non-GUI protocol client: a socket, a reader thread that acknowledges every update at once, and the
//! [`Waiter`] fed by that thread.

use std::io;
use std::path::Path;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use anyhow::bail;
use jetty_platform::{Stream, connect_at};
use jetty_protocol::{
    AttachTo, ClientMsg, FrameReader, LayoutNode, PROTO_VERSION, ServerMsg, WorkspaceView,
    write_msg,
};

use crate::waits::{Seen, Waiter};

/// A protocol client that acknowledges every update at once and reports workspace views and screen updates to
/// its [`Waiter`].
pub struct Client {
    stream: Arc<Stream>,
    write_lock: Arc<Mutex<()>>,
    /// What the run waits with.
    pub waits: Waiter,
}

struct SharedStream(Arc<Stream>);

impl io::Read for SharedStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        (&*self.0).read(buf)
    }
}

fn send_on(stream: &Stream, lock: &Mutex<()>, msg: &ClientMsg) -> io::Result<()> {
    let _guard = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    write_msg(&mut &*stream, msg)
}

impl Client {
    /// Connects to `sock`, attaches to the default workspace and sets the refresh rate. Each of the returned
    /// client's waits gives up after `timeout`.
    pub fn connect(sock: &Path, hz: f32, timeout: Duration) -> anyhow::Result<Self> {
        let stream = Arc::new(connect_at(sock)?);
        let write_lock = Arc::new(Mutex::new(()));
        send_on(
            &stream,
            &write_lock,
            &ClientMsg::Hello {
                proto: PROTO_VERSION,
                client_version: "drainbench".into(),
            },
        )?;
        send_on(
            &stream,
            &write_lock,
            &ClientMsg::Attach {
                to: AttachTo::Default,
                launch: None,
                env: Box::default(),
            },
        )?;
        let mut reader = FrameReader::new(SharedStream(Arc::clone(&stream)));
        match reader.read_msg::<ServerMsg>()? {
            Some(ServerMsg::Welcome { .. }) => {}
            other => bail!("expected Welcome, got {other:?}"),
        }
        send_on(&stream, &write_lock, &ClientMsg::Pace { refresh_hz: hz })?;
        let (tx, seen) = mpsc::channel();
        thread::Builder::new()
            .name("drainbench-client".into())
            .spawn({
                let stream = Arc::clone(&stream);
                let lock = Arc::clone(&write_lock);
                move || read_loop(reader, &stream, &lock, &tx)
            })?;
        Ok(Self {
            stream,
            write_lock,
            waits: Waiter::new(seen, timeout),
        })
    }

    pub fn send(&self, msg: &ClientMsg) -> io::Result<()> {
        send_on(&self.stream, &self.write_lock, msg)
    }
}

fn active_terms(ws: &WorkspaceView) -> Vec<u64> {
    ws.tabs.get(ws.active_tab as usize).map_or_default(|tab| {
        tab.layout
            .nodes
            .iter()
            .filter_map(|n| match n {
                LayoutNode::Leaf(t) => Some(t.0),
                _ => None,
            })
            .collect()
    })
}

fn read_loop(
    mut reader: FrameReader<SharedStream>,
    stream: &Stream,
    lock: &Mutex<()>,
    tx: &Sender<Seen>,
) {
    while let Ok(Some(msg)) = reader.read_msg::<ServerMsg>() {
        let seen = match msg {
            ServerMsg::TermUpdate(u) => {
                let done = ClientMsg::FrameDone {
                    seq: u.seq,
                    draw_ms: 1.0,
                };
                if send_on(stream, lock, &done).is_err() {
                    return;
                }
                Seen::Update(Box::new(u))
            }
            ServerMsg::Workspace(w) => Seen::Workspace(active_terms(&w), w.tabs.len()),
            _ => continue,
        };
        // The run may have finished and stopped listening; keep acking anyway.
        let _ = tx.send(seen);
    }
}
