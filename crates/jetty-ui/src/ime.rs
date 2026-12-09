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
mod tests {
    use super::*;

    fn preedit(text: &str, active: Option<std::ops::Range<usize>>) -> ImeEvent {
        ImeEvent::Preedit {
            text: text.into(),
            active_range_chars: active,
        }
    }

    fn commit(text: &str) -> ImeEvent {
        ImeEvent::Commit(text.into())
    }

    /// Feeds `events`, returning every output.
    fn feed(s: &mut ImeState, events: &[ImeEvent]) -> Vec<ImeOut> {
        events.iter().map(|e| s.on_event(e)).collect()
    }

    #[test]
    fn preedit_then_commit() {
        // fcitx5 on Wayland, space picks "测试" (egui-winit-0.38.0/src/lib.rs:754).
        let mut s = ImeState::default();
        assert_eq!(s.on_event(&preedit("ce", Some(2..2))), ImeOut::Preedit);
        assert_eq!(s.preedit().map(|p| p.text.as_str()), Some("ce"));
        let out = feed(
            &mut s,
            &[
                preedit("", None),
                commit("测试"),
                preedit("", Some(0..0)),
                preedit("", None),
                preedit("", None),
            ],
        );
        assert_eq!(
            out,
            vec![
                ImeOut::Preedit,
                ImeOut::Commit("测试".into()),
                ImeOut::None,
                ImeOut::None,
                ImeOut::None,
            ]
        );
        assert_eq!(s.preedit(), None);
    }

    #[test]
    fn windows_sequence() {
        let mut s = ImeState::default();
        #[allow(deprecated)] // egui-winit still reports it on Windows
        let disabled = ImeEvent::Disabled;
        let out = feed(
            &mut s,
            &[
                preedit("测试", Some(0..2)),
                preedit("", None),
                commit("测试"),
                disabled,
            ],
        );
        assert_eq!(
            out,
            vec![
                ImeOut::Preedit,
                ImeOut::Preedit,
                ImeOut::Commit("测试".into()),
                ImeOut::None,
            ]
        );
        assert_eq!(s.preedit(), None);
    }

    #[test]
    fn empty_preedit_ends_composition() {
        let mut s = ImeState::default();
        assert_eq!(s.on_event(&preedit("n", Some(1..1))), ImeOut::Preedit);
        assert_eq!(s.on_event(&preedit("ni", Some(2..2))), ImeOut::Preedit);
        assert_eq!(
            s.preedit(),
            Some(&Preedit {
                text: "ni".into(),
                active: Some(2..2),
            })
        );
        // The same preedit again changes nothing.
        assert_eq!(s.on_event(&preedit("ni", Some(2..2))), ImeOut::None);
        assert_eq!(s.on_event(&preedit("", Some(0..0))), ImeOut::Preedit);
        assert_eq!(s.preedit(), None);
        assert_eq!(s.on_event(&preedit("", None)), ImeOut::None, "idempotent");
        // `clear` reports whether something was showing.
        assert_eq!(s.on_event(&preedit("x", None)), ImeOut::Preedit);
        assert!(s.clear());
        assert!(!s.clear());
        assert_eq!(s.preedit(), None);
    }

    #[test]
    fn newline_commit_is_ignored() {
        let mut s = ImeState::default();
        assert_eq!(s.on_event(&commit("\n")), ImeOut::None);
        assert_eq!(s.on_event(&commit("\r")), ImeOut::None);
        assert_eq!(s.on_event(&commit("")), ImeOut::None);
        assert_eq!(s.on_event(&preedit("\n", None)), ImeOut::None);
        assert_eq!(s.on_event(&preedit("\r", None)), ImeOut::None);
        assert_eq!(s.preedit(), None);
        // A commit that types nothing still ends a composition that shows.
        assert_eq!(s.on_event(&preedit("a", None)), ImeOut::Preedit);
        assert_eq!(s.on_event(&commit("\n")), ImeOut::Preedit);
        assert_eq!(s.preedit(), None);
        let ds = ImeEvent::DeleteSurrounding {
            before_chars: 1,
            after_chars: 0,
        };
        assert_eq!(s.on_event(&ds), ImeOut::None);
    }

    #[test]
    fn commit_strips_controls() {
        let mut s = ImeState::default();
        assert_eq!(
            s.on_event(&commit("a\u{1b}[31mb\u{85}")),
            ImeOut::Commit("a[31mb".into())
        );
        assert_eq!(s.on_event(&commit("\u{1b}\u{7f}")), ImeOut::None);
    }

    /// `(col, text, wide, active)` of each cell.
    fn cells(out: &[PreeditCell]) -> Vec<(u16, &str, bool, bool)> {
        out.iter()
            .map(|c| (c.col, c.text.as_str(), c.wide, c.active))
            .collect()
    }

    fn p(text: &str, active: Option<std::ops::Range<usize>>) -> Preedit {
        Preedit {
            text: text.into(),
            active,
        }
    }

    #[test]
    fn layout_wide_chars_take_two_cells() {
        let mut out = Vec::new();
        let caret = layout(&p("测试", None), 3, 80, &mut out);
        assert_eq!(
            cells(&out),
            vec![(3, "测", true, false), (5, "试", true, false)]
        );
        assert_eq!(caret, 7);
        // Narrow chars take one; a combining mark joins the char before it.
        let caret = layout(&p("ae\u{301}x", None), 0, 80, &mut out);
        assert_eq!(
            cells(&out),
            vec![
                (0, "a", false, false),
                (1, "e\u{301}", false, false),
                (2, "x", false, false)
            ]
        );
        assert_eq!(caret, 3);
    }

    #[test]
    fn layout_shifts_left_at_the_edge() {
        let mut out = Vec::new();
        let caret = layout(&p("测试测试", None), 76, 80, &mut out);
        let cols: Vec<u16> = out.iter().map(|c| c.col).collect();
        assert_eq!(cols, vec![72, 74, 76, 78]);
        assert_eq!(caret, 80, "after the last cell; the view clamps it");
        // A cursor past the row (a pending wrap) is the same.
        layout(&p("ab", None), 80, 80, &mut out);
        assert_eq!(
            cells(&out),
            vec![(78, "a", false, false), (79, "b", false, false)]
        );
    }

    #[test]
    fn layout_shows_the_tail_when_too_long() {
        let mut out = Vec::new();
        let caret = layout(&p("abcdefgh", None), 2, 5, &mut out);
        assert_eq!(
            cells(&out),
            vec![
                (0, "d", false, false),
                (1, "e", false, false),
                (2, "f", false, false),
                (3, "g", false, false),
                (4, "h", false, false)
            ]
        );
        assert_eq!(caret, 5);
        // A caret inside the hidden head sits at the first column.
        let caret = layout(&p("abcdefgh", Some(1..1)), 2, 5, &mut out);
        assert_eq!(caret, 0);
        // Nothing fits on an empty row.
        assert_eq!(layout(&p("abc", None), 0, 0, &mut out), 0);
        assert_eq!(out, Vec::new());
    }

    #[test]
    fn layout_never_splits_a_wide_char() {
        let mut out = Vec::new();
        // Odd rows, a narrow char first, every cursor column: wide chars always fit whole.
        for text in ["测试测", "a测试", "测a试b测", "测"] {
            for cols in 1..=7u16 {
                for cursor in 0..=cols {
                    let caret = layout(&p(text, None), cursor, cols, &mut out);
                    let mut next = 0;
                    for c in &out {
                        let end = c.col + if c.wide { 2 } else { 1 };
                        assert!(
                            c.col >= next && end <= cols,
                            "{text:?} {cursor}/{cols}: {out:?}"
                        );
                        next = end;
                    }
                    assert!(caret <= cols, "{text:?} {cursor}/{cols}: caret {caret}");
                    // Only the head is dropped: the cells are a suffix of the text.
                    let shown: String = out.iter().map(|c| c.text.as_str()).collect();
                    assert!(
                        text.ends_with(&shown),
                        "{text:?} {cursor}/{cols}: {shown:?}"
                    );
                }
            }
        }
        // "测" on a one-column row cannot show at all.
        layout(&p("测", None), 0, 1, &mut out);
        assert_eq!(out, Vec::new());
    }

    #[test]
    fn active_range_is_inverse() {
        let mut out = Vec::new();
        let caret = layout(&p("ni测试", Some(2..3)), 0, 80, &mut out);
        assert_eq!(
            cells(&out),
            vec![
                (0, "n", false, false),
                (1, "i", false, false),
                (2, "测", true, true),
                (4, "试", true, false)
            ]
        );
        assert_eq!(caret, 4, "the caret is at the end of the active range");
        // An empty range marks nothing, but places the caret.
        let caret = layout(&p("abc", Some(1..1)), 10, 80, &mut out);
        assert!(out.iter().all(|c| !c.active));
        assert_eq!(caret, 11);
        // The buffers are reused.
        let before: Vec<*const u8> = out.iter().map(|c| c.text.as_ptr()).collect();
        layout(&p("xyz", None), 10, 80, &mut out);
        let after: Vec<*const u8> = out.iter().map(|c| c.text.as_ptr()).collect();
        assert_eq!(before, after);
    }
}
