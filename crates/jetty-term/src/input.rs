//! Host input encoded by the engine: the bytes a program receives for a key, text, paste, focus change or mouse
//! event.

use jetty_protocol::{KeyEvent, MouseEvent};

use crate::term::TermState;
use crate::wire;

impl TermState {
    /// Appends the bytes `event` sends to the program: nothing when the engine reports nothing for it, or when
    /// the wire names a key it does not have.
    pub fn encode_key(&self, event: &KeyEvent, out: &mut Vec<u8>) {
        if let Some(event) = wire::key_event(event) {
            self.term.encode_key(&event, out);
        }
    }

    /// Appends the bytes committing `text` with no key sends (an IME commit or a compose result).
    pub fn encode_text(&self, text: &str, out: &mut Vec<u8>) {
        self.term.encode_text(text, out);
    }

    /// Appends the bytes pasting `text` sends, bracketed when the program asked.
    pub fn encode_paste(&self, text: &str, out: &mut Vec<u8>) {
        self.term.encode_paste(text, out);
    }

    /// Appends the bytes a focus change sends, when the program asked to hear of it.
    pub fn encode_focus(&self, focused: bool, out: &mut Vec<u8>) {
        self.term.encode_focus(focused, out);
    }

    /// Appends the bytes a mouse event sends, when the program asked to hear of it.
    pub fn encode_mouse(&self, event: &MouseEvent, out: &mut Vec<u8>) {
        if let Some(event) = wire::mouse_event(*event) {
            self.term.encode_mouse(&event, out);
        }
    }
}
