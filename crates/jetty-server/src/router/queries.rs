//! Requests for text the terminal holds: a selection, the word or line around a position, a
//! search, the matches in a range.
//!
//! The router only checks that the window may reach the terminal and takes its state handle
//! (guarded, as every terminal call); it takes no terminal lock and compiles no pattern. It hands
//! the query to the asking window's session (`crate::session`), which runs it in steps
//! (`crate::query`) and answers every query exactly once, in the order the router handed them
//! over (a superseded search excepted). A query the router refused (not the window's terminal, or
//! the call panicked) is handed over all the same and answered empty in its turn.

use std::sync::Arc;

use jetty_core::WindowId;
use jetty_protocol::{PosRange, TerminalId};

use super::Router;
use crate::query::{Ask, Query};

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

    /// Queues `q` for window `w`'s session; a window over its backlog budget is dropped like a
    /// lost connection.
    fn hand_over(&mut self, w: WindowId, q: Query) {
        if self.clients.get(&w).is_some_and(|c| !c.link.out.query(q)) {
            self.drop_overflowed(w);
        }
    }
}
