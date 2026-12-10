//! The hook socket: `jetty-server hook <adapter-id>` sends one line per hook event (ADR-0019).
//!
//! One accept thread; each connection gets a short thread of its own that checks the peer's user
//! and reads one line of at most [`MAX_LINE`] bytes within the configured line timeout (standards §1.5), so a
//! silent or slow peer never delays another.

use std::io::{self, Read};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use crossbeam_channel::Sender;
use jetty_core::agent::AdapterId;
use jetty_core::ids::TerminalId;
use jetty_platform::{
    Listener, Stream, accept, listen_at, peer_is_us, set_read_timeout, shutdown_listener,
};
use serde_json::Value;

use crate::host::{AgentsError, HostMsg};

/// Longest line accepted, newline excluded.
const MAX_LINE: usize = 64 * 1024;
/// The default time a peer has to send its whole line.
pub(crate) const HOOK_LINE_TIMEOUT: Duration = Duration::from_secs(2);
/// Most connections read at once; more are closed at once.
const MAX_CONNECTIONS: usize = 64;
/// Pause after a failed `accept` (e.g. out of file descriptors).
const ACCEPT_BACKOFF: Duration = Duration::from_millis(50);
/// The accept thread's name.
const THREAD_NAME: &str = "jetty-agents-hooks";

/// The listening hook socket. Dropping it stops the accept thread and removes the socket file.
pub(crate) struct HookListener {
    listener: Arc<Listener>,
    stop: Arc<AtomicBool>,
    accept: Option<thread::JoinHandle<()>>,
}

impl HookListener {
    /// Binds `path` and starts the accept thread; each valid line reaches `host`.
    pub(crate) fn start(
        path: &Path,
        host: Sender<HostMsg>,
        line_timeout: Duration,
    ) -> Result<Self, AgentsError> {
        let listener = Arc::new(listen_at(path).map_err(|source| AgentsError::Listen {
            path: path.to_path_buf(),
            source,
        })?);
        let stop = Arc::new(AtomicBool::new(false));
        let (l, s) = (Arc::clone(&listener), Arc::clone(&stop));
        let accept = thread::Builder::new()
            .name(THREAD_NAME.to_owned())
            .spawn(move || accept_loop(&l, &host, &s, line_timeout))
            .map_err(|source| AgentsError::Thread {
                name: THREAD_NAME.to_owned(),
                source,
            })?;
        Ok(Self {
            listener,
            stop,
            accept: Some(accept),
        })
    }
}

impl Drop for HookListener {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Err(e) = shutdown_listener(&self.listener) {
            tracing::debug!(error = %e, "hook listener shutdown");
        }
        // The accept thread wakes at once and drops its handle, so the socket file is gone when
        // this returns.
        if let Some(t) = self.accept.take() {
            let _ = t.join();
        }
    }
}

/// Decrements the live-connection count when a connection thread ends, however it ends.
struct Slot(Arc<AtomicUsize>);

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

fn accept_loop(
    listener: &Listener,
    host: &Sender<HostMsg>,
    stop: &AtomicBool,
    line_timeout: Duration,
) {
    let live = Arc::new(AtomicUsize::new(0));
    loop {
        let conn = accept(listener);
        if stop.load(Ordering::Acquire) {
            break;
        }
        match conn {
            Ok(stream) => {
                if live.fetch_add(1, Ordering::AcqRel) >= MAX_CONNECTIONS {
                    live.fetch_sub(1, Ordering::AcqRel);
                    tracing::debug!("too many hook connections; one closed");
                    continue;
                }
                let slot = Slot(Arc::clone(&live));
                let host = host.clone();
                let spawned = thread::Builder::new()
                    .name("jetty-agents-hook".to_owned())
                    .spawn(move || {
                        let _slot = slot;
                        serve(&stream, &host, line_timeout);
                    });
                if let Err(e) = spawned {
                    tracing::warn!(error = %e, "no thread for a hook connection; dropped");
                }
            }
            Err(e) => {
                tracing::warn!(error = %e, "hook accept failed");
                thread::sleep(ACCEPT_BACKOFF);
            }
        }
    }
}

/// Reads one hook line from `stream` and hands it to the host.
fn serve(stream: &Stream, host: &Sender<HostMsg>, line_timeout: Duration) {
    if !peer_is_us(stream) {
        tracing::warn!("refused a hook connection from another user");
        return;
    }
    let Some(line) = read_line(stream, line_timeout) else {
        tracing::debug!("hook connection dropped: no line within the limits");
        return;
    };
    if let Some((terminal, adapter, json)) = parse_line(&line) {
        let _ = host.send(HostMsg::Hook {
            terminal,
            adapter,
            json,
        });
    } else {
        tracing::debug!("malformed hook line ignored");
    }
}

/// One line (without its newline; end of stream also ends it) of at most [`MAX_LINE`] bytes,
/// read within `timeout` in total; `None` if it is longer, slower, or the read fails.
fn read_line(stream: &Stream, timeout: Duration) -> Option<Vec<u8>> {
    let deadline = Instant::now() + timeout;
    let mut line = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let left = deadline.checked_duration_since(Instant::now())?;
        if left.is_zero() {
            return None;
        }
        set_read_timeout(stream, Some(left)).ok()?;
        let mut reader = stream;
        let n = match reader.read(&mut chunk) {
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return None,
        };
        if n == 0 {
            return (!line.is_empty()).then_some(line);
        }
        let got = &chunk[..n];
        if let Some(nl) = got.iter().position(|&b| b == b'\n') {
            line.extend_from_slice(&got[..nl]);
            return (line.len() <= MAX_LINE).then_some(line);
        }
        line.extend_from_slice(got);
        if line.len() > MAX_LINE {
            return None;
        }
    }
}

/// `{"terminal":<u64>,"adapter":"<id>","event":{…}}` as the terminal, the adapter and the
/// event's JSON. A line with no `adapter` names none (the bare `hook` of a global hook written
/// before hook commands named their adapter); one whose `adapter` is not a valid id is refused.
fn parse_line(line: &[u8]) -> Option<(TerminalId, Option<AdapterId>, Vec<u8>)> {
    let v: Value = serde_json::from_slice(line).ok()?;
    let terminal = v.get("terminal")?.as_u64()?;
    let adapter = match v.get("adapter") {
        None => None,
        Some(a) => Some(AdapterId::new(a.as_str()?).ok()?),
    };
    let event = v.get("event").filter(|e| e.is_object())?;
    Some((
        TerminalId::from(terminal),
        adapter,
        serde_json::to_vec(event).ok()?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_line_takes_terminal_and_event_object() {
        let (t, adapter, json) =
            parse_line(br#"{"terminal":7,"event":{"hook_event_name":"Stop"}}"#).unwrap();
        assert_eq!(t, TerminalId::from(7));
        assert_eq!(adapter, None, "a line without an id names no adapter");
        assert_eq!(json, br#"{"hook_event_name":"Stop"}"#);
        for bad in [
            &br#"{"terminal":"7","event":{}}"#[..],
            br#"{"terminal":-1,"event":{}}"#,
            br#"{"terminal":7,"event":"x"}"#,
            br#"{"terminal":7}"#,
            b"[]",
            b"not json",
        ] {
            assert_eq!(parse_line(bad), None, "{}", String::from_utf8_lossy(bad));
        }
    }

    #[test]
    fn parse_line_takes_the_adapter_id_and_drops_a_bad_one() {
        let (t, adapter, json) =
            parse_line(br#"{"terminal":7,"adapter":"claude-code","event":{"a":1}}"#).unwrap();
        assert_eq!(t, TerminalId::from(7));
        assert_eq!(adapter, Some(AdapterId::new("claude-code").unwrap()));
        assert_eq!(json, br#"{"a":1}"#);
        let long = format!(
            r#"{{"terminal":7,"adapter":"{}","event":{{}}}}"#,
            "a".repeat(65)
        );
        for bad in [
            &br#"{"terminal":7,"adapter":7,"event":{}}"#[..],
            br#"{"terminal":7,"adapter":null,"event":{}}"#,
            br#"{"terminal":7,"adapter":["claude-code"],"event":{}}"#,
            br#"{"terminal":7,"adapter":"","event":{}}"#,
            br#"{"terminal":7,"adapter":"Claude","event":{}}"#,
            br#"{"terminal":7,"adapter":"a b","event":{}}"#,
            long.as_bytes(),
        ] {
            assert_eq!(parse_line(bad), None, "{}", String::from_utf8_lossy(bad));
        }
    }
}
