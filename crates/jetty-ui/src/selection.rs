//! The text selection of one terminal: pure positions, no screen access.

use jetty_protocol::{DecodedCell, TerminalId};

/// How the selection grows while dragging.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelKind {
    /// Cell by cell.
    Cell,
    /// Word by word.
    Word,
    /// Whole lines.
    Line,
}

/// A selection in one terminal. Positions are `(line, column)`; lines are
/// absolute, as in the server's `SelectTextAbs`: a line keeps naming the
/// same text while output streams, until the terminal's `epoch` changes
/// (viewport row `r` is line `top_line + r`, see
/// [`crate::term_view::TermView::top_line`]). The app clears a selection that
/// stops naming its text (see
/// [`crate::term_view::TermView::selection_survives`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selection {
    /// The terminal the selection is in.
    pub term: TerminalId,
    /// The terminal epoch the lines were taken in.
    pub epoch: u32,
    /// Where the selection started.
    pub anchor: (u64, u16),
    /// Where it currently ends (may be before the anchor).
    pub head: (u64, u16),
    /// How it grows.
    pub kind: SelKind,
}

impl Selection {
    /// A cell selection of one position (a click before any drag).
    pub fn new(term: TerminalId, epoch: u32, at: (u64, u16)) -> Self {
        Self {
            term,
            epoch,
            anchor: at,
            head: at,
            kind: SelKind::Cell,
        }
    }

    /// True for a cell selection that has not moved off its anchor.
    pub fn is_empty(&self) -> bool {
        self.kind == SelKind::Cell && self.anchor == self.head
    }

    /// The selected span as `(start, end)`, ordered by `(line, column)`, both
    /// ends included. A line selection spans whole lines: start column 0, end
    /// column `u16::MAX`.
    pub fn range(&self) -> ((u64, u16), (u64, u16)) {
        let (start, end) = if self.anchor <= self.head {
            (self.anchor, self.head)
        } else {
            (self.head, self.anchor)
        };
        if self.kind == SelKind::Line {
            ((start.0, 0), (end.0, u16::MAX))
        } else {
            (start, end)
        }
    }

    /// Turns this into a word selection: both ends move out to the edges of
    /// the word they are in. `row` is the screen row at the selection's line;
    /// both ends must lie on that row (a double click). A position past the
    /// end of the row counts as the last cell; an empty row changes nothing
    /// but the kind.
    ///
    /// A word is a run of letters, digits and `_-./~:@` (so paths, URLs and
    /// identifiers select whole). Standing on anything else selects the run
    /// of such characters instead.
    pub fn extend_word(&mut self, row: &[DecodedCell]) {
        self.kind = SelKind::Word;
        if row.is_empty() {
            return;
        }
        let last = row.len() - 1;
        let clamp = |col: u16| usize::from(col).min(last);
        let (start, end) = self.range();
        let from = word_start(row, clamp(start.1));
        let to = word_end(row, clamp(end.1));
        self.anchor = (start.0, to_col(from));
        self.head = (end.0, to_col(to));
        // Keep anchor <= head so a later drag extends from the right side.
        if self.anchor > self.head {
            std::mem::swap(&mut self.anchor, &mut self.head);
        }
    }
}

fn to_col(i: usize) -> u16 {
    u16::try_from(i).unwrap_or(u16::MAX)
}

/// Characters besides letters and digits that belong to a word.
const WORD_PUNCT: &str = "_-./~:@";

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || WORD_PUNCT.contains(c)
}

/// The cell holding the character at `i`: a wide character's spacer belongs
/// to the cell before it.
fn base_index(row: &[DecodedCell], mut i: usize) -> usize {
    while i > 0 && row[i].wide_spacer {
        i -= 1;
    }
    i
}

fn class(row: &[DecodedCell], i: usize) -> bool {
    row[base_index(row, i)]
        .text
        .chars()
        .next()
        .is_some_and(is_word_char)
}

fn word_start(row: &[DecodedCell], at: usize) -> usize {
    let want = class(row, at);
    let mut i = base_index(row, at);
    while i > 0 && class(row, i - 1) == want {
        i = base_index(row, i - 1);
    }
    i
}

fn word_end(row: &[DecodedCell], at: usize) -> usize {
    let want = class(row, at);
    let mut i = at;
    while i + 1 < row.len() && class(row, i + 1) == want {
        i += 1;
    }
    i
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cells(s: &str) -> Vec<DecodedCell> {
        s.chars()
            .map(|c| DecodedCell {
                text: c.to_string(),
                ..DecodedCell::default()
            })
            .collect()
    }

    fn sel(anchor: (u64, u16), head: (u64, u16), kind: SelKind) -> Selection {
        Selection {
            term: TerminalId::from(1),
            epoch: 0,
            anchor,
            head,
            kind,
        }
    }

    #[test]
    fn selection_range_is_ordered() {
        let forward = sel((1, 4), (3, 2), SelKind::Cell);
        assert_eq!(forward.range(), ((1, 4), (3, 2)));
        let backward = sel((3, 2), (1, 4), SelKind::Cell);
        assert_eq!(backward.range(), ((1, 4), (3, 2)));
        let same_line = sel((2, 9), (2, 3), SelKind::Cell);
        assert_eq!(same_line.range(), ((2, 3), (2, 9)));
    }

    #[test]
    fn line_selection_covers_whole_rows() {
        let s = sel((5, 7), (3, 1), SelKind::Line);
        assert_eq!(s.range(), ((3, 0), (5, u16::MAX)));
    }

    #[test]
    fn click_without_drag_is_empty() {
        let mut s = Selection::new(TerminalId::from(1), 0, (0, 3));
        assert!(s.is_empty());
        s.head = (0, 4);
        assert!(!s.is_empty());
    }

    #[test]
    fn selection_word_extends_to_word_boundaries() {
        let row = cells("echo foo_bar/baz.rs  next");
        let mut s = Selection::new(TerminalId::from(1), 0, (0, 9));
        s.extend_word(&row);
        assert_eq!(s.kind, SelKind::Word);
        // "foo_bar/baz.rs" is columns 5..=18: `_`, `/` and `.` are word chars.
        assert_eq!(s.range(), ((0, 5), (0, 18)));
    }

    #[test]
    fn word_extension_stops_at_spaces_and_row_edges() {
        let row = cells("ab cd");
        let mut first = Selection::new(TerminalId::from(1), 0, (0, 1));
        first.extend_word(&row);
        assert_eq!(first.range(), ((0, 0), (0, 1)));
        let mut last = Selection::new(TerminalId::from(1), 0, (0, 4));
        last.extend_word(&row);
        assert_eq!(last.range(), ((0, 3), (0, 4)));
    }

    #[test]
    fn word_extension_on_a_space_selects_the_run_of_spaces() {
        let row = cells("a   b");
        let mut s = Selection::new(TerminalId::from(1), 0, (0, 2));
        s.extend_word(&row);
        assert_eq!(s.range(), ((0, 1), (0, 3)));
    }

    #[test]
    fn word_extension_keeps_wide_characters_together() {
        let mut row = cells("x");
        row.push(DecodedCell {
            text: "世".into(),
            ..DecodedCell::default()
        });
        row.push(DecodedCell {
            wide_spacer: true,
            ..DecodedCell::default()
        });
        row.extend(cells(" y"));
        let mut s = Selection::new(TerminalId::from(1), 0, (0, 2));
        s.extend_word(&row);
        assert_eq!(s.range(), ((0, 0), (0, 2)));
    }

    #[test]
    fn word_extension_clamps_columns_beyond_the_row() {
        let row = cells("ab");
        let mut s = Selection::new(TerminalId::from(1), 0, (0, 40));
        s.extend_word(&row);
        assert_eq!(s.range(), ((0, 0), (0, 1)));
        let mut none = Selection::new(TerminalId::from(1), 0, (0, 3));
        none.extend_word(&[]);
        assert_eq!(none.kind, SelKind::Word);
        assert_eq!(none.range(), ((0, 3), (0, 3)));
    }

    #[test]
    fn extending_a_backward_drag_covers_both_words() {
        let row = cells("one two three");
        let mut s = sel((0, 9), (0, 1), SelKind::Cell);
        s.extend_word(&row);
        assert_eq!(s.range(), ((0, 0), (0, 12)));
    }
}
