//! Behavior: what the terminal does for each operation, one module per family.
//!
//! Operations receive a [`Ctx`] (and a parsed [`Sequence`](crate::parser::Sequence) where they have parameters).
//! The dispatch tables route to them; they change [`State`] and report through the sink.

pub(crate) mod altscreen;
pub(crate) mod charset;
pub(crate) mod control;
pub(crate) mod cursor;
pub(crate) mod edit;
pub(crate) mod erase;
pub(crate) mod keyboard;
pub(crate) mod marks;
pub(crate) mod modes;
pub(crate) mod osc;
pub(crate) mod print;
pub(crate) mod reply;
pub(crate) mod reset;
pub(crate) mod resize;
pub(crate) mod scroll;
pub(crate) mod scrollback;
pub(crate) mod sgr;
pub(crate) mod sync;
pub(crate) mod tabs;
pub(crate) mod title;

use std::time::Instant;

use crate::config::ReplyKind;
use crate::event::{Event, Sink};
use crate::state::{Screen, State};

/// What an operation receives: the state, where events go, and the time of the feed.
pub(crate) struct Ctx<'a> {
    pub(crate) state: &'a mut State,
    pub(crate) sink: &'a mut dyn Sink,
    #[expect(dead_code, reason = "read by plan 03's synchronized-update deadline")]
    pub(crate) now: Instant,
}

impl Ctx<'_> {
    /// The active screen.
    pub(crate) fn screen(&mut self) -> &mut Screen {
        self.state.screens.active_mut()
    }

    /// Reports `event` to the host.
    pub(crate) fn emit(&mut self, event: Event) {
        self.sink.event(event);
    }

    #[cfg_attr(not(test), expect(dead_code, reason = "used by plan 03"))]
    /// Sends `bytes` to the program as a reply of `kind`, unless the configuration turns that kind off.
    pub(crate) fn reply(&mut self, kind: ReplyKind, bytes: &[u8]) {
        if self.state.config.replies.contains(kind) {
            self.emit(Event::Reply(bytes.to_vec()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, ReplyKinds, Size};

    #[test]
    fn reply_policy_drops_kinds_that_are_off() {
        let mut config = Config::new(Size::new(10, 3));
        config.replies = ReplyKinds::V1_DEFAULT.without(ReplyKind::Status);
        let mut state = State::new(config);
        let mut events: Vec<Event> = Vec::new();
        let mut ctx = Ctx {
            state: &mut state,
            sink: &mut events,
            now: Instant::now(),
        };
        ctx.reply(ReplyKind::Status, b"\x1b[0n");
        ctx.reply(ReplyKind::CursorPosition, b"\x1b[1;1R");
        assert_eq!(events, [Event::Reply(b"\x1b[1;1R".to_vec())]);
    }
}
