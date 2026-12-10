//! Requests for text the terminal holds: a selection, the word or line around a position, a
//! search, the matches in a range, the link under a position.
//!
//! The router only checks that the window may reach the terminal and takes its state handle
//! (guarded, as every terminal call); it takes no terminal lock and compiles no pattern. It hands
//! the query to the asking window's session (`crate::session`), which runs it in steps
//! (`crate::query`) and answers every query exactly once, in the order the router handed them
//! over (a superseded search excepted). A query the router refused (not the window's terminal, or
//! the call panicked) is handed over all the same and answered empty in its turn.

use std::collections::HashSet;
use std::sync::Arc;

use jetty_core::WindowId;
use jetty_protocol::{Pos, PosRange, TerminalId};

use super::Router;
use crate::query::{Ask, LinkContext, Query, host_is_remote};

impl Router {
    /// Hands `ask` of terminal `term` (`what`, for a panic's log) to window `w`'s session, with
    /// the terminal's state when `w`'s workspace holds it.
    pub(super) fn query(&mut self, w: WindowId, term: TerminalId, what: &'static str, ask: Ask) {
        let t = term.into();
        let state = self.guarded(w, t, what, |h| Arc::clone(h.state()));
        let q = Query::new(t, state, ask, self.selection_limit);
        self.hand_over(w, q);
    }

    /// A selection by absolute lines and epochs, retired by `SelectRange`: answered empty, in its
    /// turn.
    pub(super) fn retired_selection(&mut self, w: WindowId, term: TerminalId) {
        let ask = Ask::Text {
            range: PosRange::default(),
            block: false,
        };
        let q = Query::new(term.into(), None, ask, self.selection_limit);
        self.hand_over(w, q);
    }

    /// Hands over the query for the link under `at`, with what the router knows to resolve it: the
    /// terminal's folder, whether its latest OSC 7 named another host, its foreground process, the
    /// home folder and this machine's host name.
    pub(super) fn link_at(&mut self, w: WindowId, term: TerminalId, request: u32, at: Pos) {
        let t = term.into();
        let context = LinkContext {
            known_cwd: self.known_cwd(t),
            remote_cwd: self.links.remote_cwd.contains(&t),
            foreground: self
                .guarded(w, t, "link at", |h| h.foreground_pid())
                .flatten(),
            home: self.links.home.clone(),
            local_host: self.links.local_host(),
        };
        let ask = Ask::Link {
            request,
            at,
            context,
        };
        self.query(w, term, "link at", ask);
    }

    /// Records whether terminal `t`'s latest OSC 7 named another host (`host`, empty for none).
    pub(super) fn note_cwd_host(&mut self, t: jetty_core::TerminalId, host: &str) {
        if host_is_remote(host, &self.links.local_host()) {
            self.links.remote_cwd.insert(t);
        } else {
            self.links.remote_cwd.remove(&t);
        }
    }

    /// Queues `q` for window `w`'s session; a window over its backlog budget is dropped like a
    /// lost connection.
    fn hand_over(&mut self, w: WindowId, q: Query) {
        if self.clients.get(&w).is_some_and(|c| !c.link.out.query(q)) {
            self.drop_overflowed(w);
        }
    }
}

/// What the router keeps to answer `LinkAt`.
pub(super) struct LinkLookup {
    /// Terminals whose latest OSC 7 named another host.
    remote_cwd: HashSet<jetty_core::TerminalId>,
    /// The server's home folder, for `~/` paths.
    home: Option<String>,
    /// Reads this machine's host name, at each use: the machine may be renamed while the server runs.
    hostname: fn() -> Option<String>,
}

impl LinkLookup {
    pub(super) fn new(home: Option<String>) -> Self {
        Self::with_hostname(home, jetty_platform::host_name)
    }

    /// Like [`new`](Self::new), with the host name read by `hostname`.
    fn with_hostname(home: Option<String>, hostname: fn() -> Option<String>) -> Self {
        Self {
            remote_cwd: HashSet::new(),
            home,
            hostname,
        }
    }

    /// This machine's host name, read now (`uname`, cheap); empty when unknown, so only an empty host or
    /// `localhost` is local.
    fn local_host(&self) -> String {
        (self.hostname)().unwrap_or_default()
    }

    /// Forgets terminal `t`, which has ended.
    pub(super) fn forget(&mut self, t: jetty_core::TerminalId) {
        self.remote_cwd.remove(&t);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_host_name_is_read_for_each_lookup() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static CALLS: AtomicUsize = AtomicUsize::new(0);
        fn counting() -> Option<String> {
            let n = CALLS.fetch_add(1, Ordering::Relaxed);
            (n > 0).then(|| format!("box{n}"))
        }
        let lookup = LinkLookup::with_hostname(None, counting);
        assert_eq!(lookup.local_host(), "", "unknown: empty");
        assert_eq!(lookup.local_host(), "box1");
        assert_eq!(lookup.local_host(), "box2", "a renamed machine is seen");
    }
}
