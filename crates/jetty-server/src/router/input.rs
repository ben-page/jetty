//! Host input (keys, text, paste, focus and mouse), turned into the bytes a program receives by the
//! terminal's engine and written to its PTY.

use jetty_core::{StatusInput, TerminalId as CoreTerminalId, WindowId};
use jetty_protocol::{KeyEvent, KeyKind, MouseEvent, TerminalId};
use jetty_pty::TerminalIo;
use jetty_term::TermState;

use super::Router;
use super::commands::Reach;

impl Router {
    /// Encodes one input event for terminal `term` of window `w` and writes the bytes, after the terminal's
    /// lock is dropped. `true` when bytes were written. A terminal `w` cannot `reach`, or whose encoder
    /// panicked, is left alone (see `guarded_in`).
    fn encode_and_write(
        &mut self,
        reach: Reach,
        w: WindowId,
        term: TerminalId,
        what: &'static str,
        encode: impl FnOnce(&TermState, &mut Vec<u8>),
    ) -> bool {
        self.guarded_in(reach, w, term.into(), what, |h| write_encoded(h, encode))
            .unwrap_or(false)
    }

    /// Records user activity on `term` for input that produced bytes.
    fn typed(&mut self, term: TerminalId, wrote: bool) {
        if wrote {
            self.status_input(CoreTerminalId::from(term), StatusInput::UserInput);
        }
    }

    /// The clock for a key's stamp, read before its bytes are encoded and queued so the stamp does not
    /// include the encode and the queueing; `None` (no clock read) while the latency trace is off.
    fn key_clock(&self) -> Option<u64> {
        self.latency.on().then(jetty_platform::monotonic_ns)
    }

    /// Stamps a key at `at` (from [`Self::key_clock`]) if its bytes were queued for `term`, for the latency
    /// trace (see `crate::latency`).
    fn stamp_key(&self, term: TerminalId, wrote: bool, at: Option<u64>) {
        if let (true, Some(at)) = (wrote, at) {
            self.latency.key(CoreTerminalId::from(term), at);
        }
    }

    pub(super) fn key(&mut self, w: WindowId, term: TerminalId, event: &KeyEvent) {
        let at = self.key_clock();
        let wrote = self.encode_and_write(Reach::Shown, w, term, "key", |st, out| {
            st.encode_key(event, out);
        });
        let pressed = wrote && event.kind != KeyKind::Release;
        self.stamp_key(term, pressed, at);
        self.typed(term, pressed);
    }

    pub(super) fn text(&mut self, w: WindowId, term: TerminalId, text: &str) {
        let at = self.key_clock();
        let wrote = self.encode_and_write(Reach::Shown, w, term, "text", |st, out| {
            st.encode_text(text, out);
        });
        self.stamp_key(term, wrote, at);
        self.typed(term, wrote);
    }

    pub(super) fn paste(&mut self, w: WindowId, term: TerminalId, text: &str) {
        let wrote = self.encode_and_write(Reach::Shown, w, term, "paste", |st, out| {
            st.encode_paste(text, out);
        });
        self.typed(term, wrote);
    }

    pub(super) fn focus_report(&mut self, w: WindowId, term: TerminalId, focused: bool) {
        self.encode_and_write(Reach::Shown, w, term, "focus", |st, out| {
            st.encode_focus(focused, out);
        });
    }

    /// A mouse event from window `w` for `term`; a press reported to the
    /// program is held until its release (see `held_presses`).
    pub(super) fn mouse(&mut self, w: WindowId, term: TerminalId, event: MouseEvent) {
        let t = CoreTerminalId::from(term);
        let wrote = self.guarded_in(Reach::Workspace, w, t, "mouse", |h| {
            write_encoded(h, |st, out| st.encode_mouse(&event, out))
        });
        if let Some(wrote) = wrote {
            self.held_presses.note(w, t, event, wrote);
        }
    }

    /// Releases every held press whose window can no longer reach its
    /// terminal (the tab moved to another window or workspace, the window
    /// switched workspace or closed): the release is encoded and written to
    /// the terminal directly, since its window cannot send it. A press whose
    /// terminal is gone or stopped after a panic is dropped unwritten. Run
    /// after every loop turn; nothing to do (and no allocation) while no
    /// press is held.
    pub(super) fn release_lost_presses(&mut self) {
        if self.held_presses.is_empty() {
            return;
        }
        // Taken out so the reach check can read the router; nothing below
        // notes a press (checked before it goes back).
        let mut held = std::mem::take(&mut self.held_presses);
        while let Some(lost) = held.take_lost(|w, t| self.owned(w, t).is_some()) {
            if self.stopped.contains(&lost.term) {
                continue;
            }
            let release = lost.release();
            self.guarded_term(lost.term, "mouse", |h| {
                write_encoded(h, |st, out| st.encode_mouse(&release, out))
            });
        }
        debug_assert!(
            self.held_presses.is_empty(),
            "a press was noted while the held presses were taken out"
        );
        self.held_presses = held;
    }
}

/// Encodes input with `encode` from terminal `h`'s state and writes the
/// bytes after its lock is dropped. `true` when bytes were written.
fn write_encoded(h: &dyn TerminalIo, encode: impl FnOnce(&TermState, &mut Vec<u8>)) -> bool {
    let mut bytes = Vec::new();
    encode(&h.state().lock(), &mut bytes);
    if bytes.is_empty() {
        return false;
    }
    h.write(bytes);
    true
}

#[cfg(test)]
mod tests;
