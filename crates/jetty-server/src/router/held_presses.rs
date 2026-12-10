//! The mouse presses reported to terminals and not yet released: when a
//! press's window can no longer reach its terminal (the tab moved to another
//! window or workspace, the window switched workspace or closed), the router
//! sends the release itself, so the program never believes a button is still
//! held (#334).

use jetty_core::{TerminalId, WindowId};
use jetty_protocol::{MouseEvent, MouseKind};

/// A press reported to a terminal and not yet released.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct HeldPress {
    /// The terminal that got the press.
    pub(super) term: TerminalId,
    /// The window the press came from.
    pub(super) window: WindowId,
    /// The press's report button number (0 left, 1 middle, 2 right).
    button: u8,
    /// The last cell reported for the press: its own, or a later move's
    /// from the same window.
    col: u16,
    row: u16,
    /// The press's modifier bits.
    mods: u8,
}

impl HeldPress {
    /// The release of this press, at its last cell with its modifiers.
    pub(super) fn release(&self) -> MouseEvent {
        let mut event = MouseEvent::default();
        event.kind = MouseKind::Release;
        event.button = self.button;
        event.col = self.col;
        event.row = self.row;
        event.mods = self.mods;
        event
    }
}

/// Every held reported press, at most one per terminal and button. Almost
/// always empty: nothing in it allocates until a press is held.
#[derive(Default)]
pub(super) struct HeldPresses {
    held: Vec<HeldPress>,
}

impl HeldPresses {
    /// Notes mouse `event` from window `w` that terminal `term` was given;
    /// `wrote`: its encoding wrote bytes. A press that wrote is held (in
    /// place of any press of its button on `term`, from any window); a
    /// release ends the press of its button on `term`, written or not; a
    /// move from `w` is the new last cell of `w`'s presses on `term`.
    pub(super) fn note(&mut self, w: WindowId, term: TerminalId, event: MouseEvent, wrote: bool) {
        match event.kind {
            MouseKind::Press if wrote => {
                self.end(term, event.button);
                self.held.push(HeldPress {
                    term,
                    window: w,
                    button: event.button,
                    col: event.col,
                    row: event.row,
                    mods: event.mods,
                });
            }
            MouseKind::Release => self.end(term, event.button),
            MouseKind::Move => {
                for p in &mut self.held {
                    if p.term == term && p.window == w {
                        (p.col, p.row) = (event.col, event.row);
                    }
                }
            }
            _ => {}
        }
    }

    /// Forgets the press of `button` held on `term`, if any.
    fn end(&mut self, term: TerminalId, button: u8) {
        self.held.retain(|p| (p.term, p.button) != (term, button));
    }

    /// Whether no press is held.
    pub(super) fn is_empty(&self) -> bool {
        self.held.is_empty()
    }

    /// Removes and returns a held press whose window can no longer reach its
    /// terminal (`reaches(window, term)` is false), if there is one.
    pub(super) fn take_lost(
        &mut self,
        reaches: impl Fn(WindowId, TerminalId) -> bool,
    ) -> Option<HeldPress> {
        let i = self.held.iter().position(|p| !reaches(p.window, p.term))?;
        Some(self.held.remove(i))
    }
}

#[cfg(test)]
mod tests;
