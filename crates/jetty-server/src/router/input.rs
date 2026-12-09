//! Host input (keys, text, paste, focus and mouse), turned into the bytes a program receives by the
//! terminal's engine and written to its PTY.

use jetty_core::{StatusInput, TerminalId as CoreTerminalId, WindowId};
use jetty_protocol::{KeyEvent, KeyKind, MouseEvent, TerminalId};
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
        self.guarded_in(reach, w, term.into(), what, |h| {
            let mut bytes = Vec::new();
            encode(&h.state().lock(), &mut bytes);
            if bytes.is_empty() {
                return false;
            }
            h.write(bytes);
            true
        })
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

    pub(super) fn mouse(&mut self, w: WindowId, term: TerminalId, event: MouseEvent) {
        self.encode_and_write(Reach::Workspace, w, term, "mouse", |st, out| {
            st.encode_mouse(&event, out);
        });
    }
}
