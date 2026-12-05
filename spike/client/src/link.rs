//! Connection to the terminal core: over the local socket, or in-process with no serialization.

use crossbeam_channel::{Receiver, Sender, unbounded};
use interprocess::local_socket::{GenericNamespaced, Stream, prelude::*};
use spike_proto::{ClientMsg, FrameReader, PROTO_VERSION, ServerMsg, write_msg};
use spike_server::run::{
    ClientHandle, CoreIn, SharedStream, own_euid, peer_allowed, start_session,
};
use std::io;
use std::thread;
use std::time::Instant;

pub enum LinkMode {
    Socket(String),
    InProc { shell: Vec<String> },
}

pub struct Link {
    rx: Receiver<(ServerMsg, Instant)>,
    tx: Sender<ClientMsg>,
}

const INPROC_CLIENT: u64 = 1;

impl Link {
    /// Spawns the reader thread; `on_msg` runs after each message is queued (e.g. request a repaint).
    pub fn open(
        mode: LinkMode,
        cols: u16,
        rows: u16,
        on_msg: impl Fn() + Send + 'static,
    ) -> io::Result<Self> {
        let (msg_tx, rx) = unbounded::<(ServerMsg, Instant)>();
        let (tx, out_rx) = unbounded::<ClientMsg>();
        match mode {
            LinkMode::InProc { shell } => {
                let session = start_session(&shell, cols, rows)?;
                let (srv_tx, srv_rx) = unbounded::<ServerMsg>();
                session
                    .tx
                    .send(CoreIn::Attach(ClientHandle {
                        id: INPROC_CLIENT,
                        tx: srv_tx,
                        writer: None,
                    }))
                    .map_err(|_| io::Error::other("core loop gone"))?;
                thread::Builder::new()
                    .name("link-read".into())
                    .spawn(move || {
                        for msg in srv_rx {
                            if msg_tx.send((msg, Instant::now())).is_err() {
                                return;
                            }
                            on_msg();
                        }
                    })?;
                let core_tx = session.tx;
                thread::Builder::new()
                    .name("link-write".into())
                    .spawn(move || {
                        for msg in out_rx {
                            let m = match msg {
                                ClientMsg::Input(b) => CoreIn::Input(b),
                                ClientMsg::Resize { cols, rows } => CoreIn::Resize { cols, rows },
                                ClientMsg::Ack { seq } => CoreIn::Ack {
                                    client: INPROC_CLIENT,
                                    seq,
                                },
                                ClientMsg::Hello { .. } => continue,
                            };
                            if core_tx.send(m).is_err() {
                                return;
                            }
                        }
                    })?;
            }
            LinkMode::Socket(name) => {
                let stream = Stream::connect(name.to_ns_name::<GenericNamespaced>()?)?;
                // Refuse a server run by another user (abstract socket names can be squatted).
                let peer = stream.peer_creds()?.euid();
                if !peer_allowed(peer, own_euid()?) {
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        format!("server euid {peer:?} is not ours"),
                    ));
                }
                let stream = SharedStream::new(stream);
                let mut writer = stream.clone();
                write_msg(
                    &mut writer,
                    &ClientMsg::Hello {
                        proto: PROTO_VERSION,
                    },
                )?;
                write_msg(&mut writer, &ClientMsg::Resize { cols, rows })?;
                let mut reader = FrameReader::new(stream);
                thread::Builder::new()
                    .name("link-read".into())
                    .spawn(move || {
                        while let Ok(Some(msg)) = reader.read_msg::<ServerMsg>() {
                            if msg_tx.send((msg, Instant::now())).is_err() {
                                return;
                            }
                            on_msg();
                        }
                    })?;
                thread::Builder::new()
                    .name("link-write".into())
                    .spawn(move || {
                        for msg in out_rx {
                            if write_msg(&mut writer, &msg).is_err() {
                                return;
                            }
                        }
                    })?;
            }
        }
        Ok(Self { rx, tx })
    }

    pub fn try_recv(&self) -> Option<(ServerMsg, Instant)> {
        self.rx.try_recv().ok()
    }

    pub fn send(&self, msg: ClientMsg) {
        let _ = self.tx.send(msg);
    }
}
