//! Input methods (IME), pure: egui's [`ImeEvent`]s become a preedit to show or text to type
//! ([`ImeState`]), and a preedit becomes cells on the cursor row ([`layout`], D10). The window
//! draws the cells into the terminal grid with [`TermView::set_preedit`](crate::term_view::TermView::set_preedit)
//! (D9), so the terminal renderer's fonts draw them.

use egui::ImeEvent;
use unicode_width::UnicodeWidthChar;

/// The composition in progress.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Preedit {
    /// The text being composed.
    pub text: String,
    /// The IME's active range (or caret, when empty), in chars of `text`.
    pub active: Option<std::ops::Range<usize>>,
}

/// What one IME event means for the terminal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImeOut {
    /// Nothing changed.
    None,
    /// The preedit changed (shown, replaced or ended): read [`ImeState::preedit`].
    Preedit,
    /// Text to type into the terminal; the composition has ended.
    Commit(String),
}

/// The input method's state for one window.
#[derive(Debug, Default)]
pub struct ImeState {
    /// The preedit showing, if any.
    preedit: Option<Preedit>,
}

impl ImeState {
    /// Applies one IME event.
    ///
    /// A `Preedit` with text (other than `"\n"` or `"\r"`) shows it; an empty one ends the
    /// composition (fcitx5 on Wayland repeats it, so it is idempotent). A `Commit` ends the
    /// composition and returns its text without C0/C1 controls; an empty, `"\n"` or `"\r"` commit
    /// types nothing (the Enter key event delivers Enter) and reports [`ImeOut::Preedit`] only if a
    /// preedit was showing. `DeleteSurrounding` (a terminal cannot delete text it did not type)
    /// and the deprecated `Enabled`/`Disabled` change nothing.
    pub fn on_event(&mut self, ev: &ImeEvent) -> ImeOut {
        match ev {
            ImeEvent::Preedit {
                text,
                active_range_chars,
            } => {
                if is_newline(text) {
                    ImeOut::None
                } else if text.is_empty() {
                    self.end()
                } else {
                    self.show(text, active_range_chars.clone())
                }
            }
            ImeEvent::Commit(text) => {
                // `char::is_control` is C0, DEL and C1, so a lone "\n" or "\r" types nothing.
                let typed: String = text.chars().filter(|c| !c.is_control()).collect();
                let ended = self.end();
                if typed.is_empty() {
                    ended
                } else {
                    ImeOut::Commit(typed)
                }
            }
            // A terminal cannot delete text it did not type; egui-winit still sends the
            // deprecated `Disabled` on Windows.
            #[allow(deprecated)]
            ImeEvent::DeleteSurrounding { .. } | ImeEvent::Enabled | ImeEvent::Disabled => {
                ImeOut::None
            }
        }
    }

    /// Shows `text`, reusing the preedit's buffer; [`ImeOut::None`] if it already shows.
    fn show(&mut self, text: &str, active: Option<std::ops::Range<usize>>) -> ImeOut {
        let p = self.preedit.get_or_insert_with(Preedit::default);
        if p.text == text && p.active == active {
            return ImeOut::None;
        }
        p.text.clear();
        p.text.push_str(text);
        p.active = active;
        ImeOut::Preedit
    }

    /// Ends the composition: [`ImeOut::Preedit`] if one was showing.
    fn end(&mut self) -> ImeOut {
        if self.clear() {
            ImeOut::Preedit
        } else {
            ImeOut::None
        }
    }

    /// The preedit showing; `None` when no composition shows.
    pub fn preedit(&self) -> Option<&Preedit> {
        self.preedit.as_ref()
    }

    /// Ends the composition without typing anything. True if a preedit was showing.
    pub fn clear(&mut self) -> bool {
        self.preedit.take().is_some()
    }
}

/// A lone `"\n"` or `"\r"`: the Enter key event delivers Enter (egui's `TextEdit` ignores the
/// same, `egui-0.38.0/src/widgets/text_edit/builder.rs:1467-1472`).
fn is_newline(text: &str) -> bool {
    text == "\n" || text == "\r"
}

/// One preedit cell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreeditCell {
    /// The cell's column on the row.
    pub col: u16,
    /// The base char plus any zero-width chars after it.
    pub text: String,
    /// True when the char spans this column and the next.
    pub wide: bool,
    /// True when the char is in the IME's (non-empty) active range: drawn inverse.
    pub active: bool,
}

/// Lays `p` out on a row of `cols` cells starting at `cursor_col` (D10): never wraps; shifted left
/// to end at the last column; the tail when longer than the row. Widths come from
/// `unicode-width`, the server engine's width table (jetty-vt's rule, D13), so a wide char takes
/// two cells and is never split. Reuses the text buffers already in `out`. Returns the cells and
/// the caret column: the end of the active range, else the end of the text. That is `cols` when
/// the caret follows a preedit ending at the last column;
/// [`TermView::set_preedit`](crate::term_view::TermView::set_preedit) keeps the cursor on the
/// row, and the caret's offset from the first cell stays exact.
pub fn layout(p: &Preedit, cursor_col: u16, cols: u16, out: &mut Vec<PreeditCell>) -> u16 {
    let active = p.active.clone().filter(|r| r.start < r.end);
    // The char index the caret sits before.
    let caret_char = p.active.as_ref().map_or(usize::MAX, |r| r.end);
    // Pass 1: one cell per char of non-zero width, columns from 0; zero-width chars join the
    // cell before them, and controls are dropped.
    let mut n = 0usize;
    let mut width = 0u16;
    let mut caret = None;
    for (i, ch) in p.text.chars().enumerate() {
        if i == caret_char {
            caret = Some(width);
        }
        let w = match ch.width() {
            Some(0) => {
                if let Some(cell) = n.checked_sub(1).and_then(|last| out.get_mut(last)) {
                    cell.text.push(ch);
                    cell.active |= active.as_ref().is_some_and(|r| r.contains(&i));
                }
                continue;
            }
            Some(1) => 1u16,
            Some(_) => 2,
            None => continue,
        };
        if n == out.len() {
            out.push(PreeditCell {
                col: 0,
                text: String::new(),
                wide: false,
                active: false,
            });
        }
        let cell = &mut out[n];
        cell.col = width;
        cell.text.clear();
        cell.text.push(ch);
        cell.wide = w == 2;
        cell.active = active.as_ref().is_some_and(|r| r.contains(&i));
        n += 1;
        width = width.saturating_add(w);
    }
    out.truncate(n);
    let caret = caret.unwrap_or(width);
    // Pass 2: drop whole cells from the head until the rest fits the row (a wide char is
    // never split), then shift left so it ends by the last column.
    let head = out
        .iter()
        .position(|c| width - c.col <= cols)
        .unwrap_or(out.len());
    let skipped = out.get(head).map_or(width, |c| c.col);
    out.drain(..head);
    let span = width - skipped;
    let start = cursor_col.min(cols - span);
    for c in out.iter_mut() {
        c.col = c.col - skipped + start;
    }
    start + caret.saturating_sub(skipped).min(span)
}

#[cfg(test)]
mod tests;
