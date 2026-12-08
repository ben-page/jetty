//! Matching a compiled [`Search`] against the text cells of one logical line, byte by byte, without copying the
//! line into a string.
//!
//! A match is found in two passes: the forward DFA scans from the start of the unsearched text to the end of the
//! leftmost-first match, then the reverse DFA scans back from that end to its start.

use std::ops::{ControlFlow, RangeInclusive};

use regex_automata::Anchored;
use regex_automata::hybrid::LazyStateID;
use regex_automata::hybrid::dfa::{Cache, DFA};
use regex_automata::util::start;

use super::Search;
use crate::grid::Point;
use crate::query::lines::{Lines, TextCell, TextCells};

/// A match: the cell of its first byte and the last cell it covers (a wide character's spacer).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct CellMatch {
    pub(super) start: Point,
    pub(super) end: Point,
}

/// Searches logical lines with one [`Search`], reusing the lazy DFAs' caches.
pub(super) struct Matcher<'s> {
    search: &'s Search,
    forward: Cache,
    reverse: Cache,
}

impl<'s> Matcher<'s> {
    pub(super) fn new(search: &'s Search) -> Self {
        Self {
            search,
            forward: search.forward.create_cache(),
            reverse: search.reverse.create_cache(),
        }
    }

    /// Calls `f` with every non-empty match of the logical line `line`, leftmost-first and non-overlapping,
    /// until `f` breaks.
    pub(super) fn for_each(
        &mut self,
        lines: Lines<'_>,
        line: RangeInclusive<i64>,
        mut f: impl FnMut(CellMatch) -> ControlFlow<()>,
    ) {
        let line = Line::new(lines, line);
        let Some(first) = line.cells(line.first).next() else {
            return;
        };
        let mut scan = Some(Scan {
            from: Spot {
                cell: first.point,
                inner: 0,
            },
            behind: None,
        });
        while let Some(current) = scan {
            let Some(found) = self.forward_end(&line, current) else {
                return;
            };
            let Some(end) = found.end else {
                scan = line.skip_char(found.next);
                continue;
            };
            let Some(start) = self.reverse_start(&line, current, &found, end) else {
                scan = line.skip_char(found.next);
                continue;
            };
            let m = CellMatch {
                start,
                end: Point {
                    row: end.cell.point.row,
                    col: end.cell.last,
                },
            };
            if f(m).is_break() {
                return;
            }
            scan = found.next.map(|next| Scan {
                from: next.spot,
                behind: Some(end.last_byte()),
            });
        }
    }

    /// Finds the end of the leftmost-first match at or after `scan.from`.
    fn forward_end<'a>(&mut self, line: &Line<'a>, scan: Scan) -> Option<Found<'a>> {
        let mut dfa = Lazy {
            dfa: &self.search.forward,
            cache: &mut self.forward,
        };
        let config = start::Config::new()
            .anchored(Anchored::No)
            .look_behind(scan.behind);
        let mut state = dfa.start(&config);
        let mut found = None;
        let mut previous: Option<TextCell<'a>> = None;
        let mut dead = false;
        'cells: for (n, cell) in line.cells(scan.from.cell).enumerate() {
            let bytes = CellBytes::new(&cell);
            let first = if n == 0 { scan.from.inner } else { 0 };
            for inner in first..bytes.len() {
                let byte = bytes.get(inner);
                state = dfa.step(state, byte);
                if state.is_match() {
                    let end = if inner > 0 {
                        Some(End {
                            cell,
                            included: inner,
                        })
                    } else {
                        previous.map(End::whole)
                    };
                    found = Some(Found {
                        end,
                        next: Some(Next {
                            spot: Spot {
                                cell: cell.point,
                                inner,
                            },
                            byte,
                        }),
                    });
                } else if state.is_dead() {
                    dead = true;
                    break 'cells;
                }
            }
            previous = Some(cell);
        }
        if !dead && dfa.finish(state).is_match() {
            found = Some(Found {
                end: previous.map(End::whole),
                next: None,
            });
        }
        found
    }

    /// Finds the first cell of the match that ends at `end` (just before `found.next`), no earlier than
    /// `scan.from`. `None` for an empty match.
    fn reverse_start(
        &mut self,
        line: &Line<'_>,
        scan: Scan,
        found: &Found<'_>,
        end: End<'_>,
    ) -> Option<Point> {
        let mut dfa = Lazy {
            dfa: &self.search.reverse,
            cache: &mut self.reverse,
        };
        let config = start::Config::new()
            .anchored(Anchored::Yes)
            .look_behind(found.next.map(|next| next.byte));
        let mut state = dfa.start(&config);
        // The cell of the byte after the one fed next.
        let mut after = found.next.map(|next| next.spot.cell);
        let mut fed_any = false;
        let mut best = None;
        for cell in line.between(scan.from.cell, end.cell.point).rev() {
            let bytes = CellBytes::new(&cell);
            let high = if cell.point == end.cell.point {
                end.included
            } else {
                bytes.len()
            };
            let low = if cell.point == scan.from.cell {
                scan.from.inner
            } else {
                0
            };
            for inner in (low..high).rev() {
                state = dfa.step(state, bytes.get(inner));
                if state.is_dead() {
                    return best;
                }
                if state.is_match() && fed_any {
                    best = after;
                }
                fed_any = true;
                after = Some(cell.point);
            }
        }
        let flagged = match scan.behind {
            Some(byte) => dfa.step(state, byte).is_match(),
            None => dfa.finish(state).is_match(),
        };
        if flagged && fed_any {
            best = after;
        }
        best
    }
}

/// A lazy DFA with its cache, whose steps cannot fail.
struct Lazy<'a> {
    dfa: &'a DFA,
    cache: &'a mut Cache,
}

#[expect(
    clippy::expect_used,
    reason = "invariant: the lazy DFA never gives up without a cache-clear minimum, quit bytes or an unsupported anchor"
)]
impl Lazy<'_> {
    fn start(&mut self, config: &start::Config) -> LazyStateID {
        self.dfa
            .start_state(self.cache, config)
            .expect("an unanchored or anchored start is always supported")
    }

    fn step(&mut self, state: LazyStateID, byte: u8) -> LazyStateID {
        self.dfa
            .next_state(self.cache, state, byte)
            .expect("the cache never gives up")
    }

    fn finish(&mut self, state: LazyStateID) -> LazyStateID {
        self.dfa
            .next_eoi_state(self.cache, state)
            .expect("the cache never gives up")
    }
}

/// A place in a line's bytes: byte `inner` of the cell at `cell`.
#[derive(Clone, Copy, Debug)]
struct Spot {
    cell: Point,
    inner: usize,
}

/// Where a scan starts and the byte before it.
#[derive(Clone, Copy, Debug)]
struct Scan {
    from: Spot,
    behind: Option<u8>,
}

/// The byte a match ends before and where it is.
#[derive(Clone, Copy, Debug)]
struct Next {
    spot: Spot,
    byte: u8,
}

/// The end of a match: the first `included` bytes of `cell` are the last that it covers.
#[derive(Clone, Copy)]
struct End<'a> {
    cell: TextCell<'a>,
    included: usize,
}

impl<'a> End<'a> {
    fn whole(cell: TextCell<'a>) -> Self {
        Self {
            included: CellBytes::new(&cell).len(),
            cell,
        }
    }

    fn last_byte(self) -> u8 {
        CellBytes::new(&self.cell).get(self.included - 1)
    }
}

/// What the forward scan found: the end of the latest match (`None` when it is empty at the scan's start) and the
/// byte after it (`None` at the end of the line).
struct Found<'a> {
    end: Option<End<'a>>,
    next: Option<Next>,
}

/// The text cells of one logical line.
struct Line<'a> {
    lines: Lines<'a>,
    first: Point,
    last: Point,
}

impl<'a> Line<'a> {
    fn new(lines: Lines<'a>, rows: RangeInclusive<i64>) -> Self {
        Self {
            lines,
            first: Point {
                row: *rows.start(),
                col: 0,
            },
            last: Point {
                row: *rows.end(),
                col: lines.cols().saturating_sub(1),
            },
        }
    }

    /// The cells from `from` to the end of the line.
    fn cells(&self, from: Point) -> TextCells<'a> {
        self.lines.text_cells(from, self.last)
    }

    fn between(&self, from: Point, to: Point) -> TextCells<'a> {
        self.lines.text_cells(from, to)
    }

    /// The scan that starts one character after `at`, with the last byte of that character behind it; `None`
    /// at the end of the line.
    fn skip_char(&self, at: Option<Next>) -> Option<Scan> {
        let at = at?;
        let mut cells = self.cells(at.spot.cell);
        let cell = cells.next()?;
        let bytes = CellBytes::new(&cell);
        let after = at.spot.inner + bytes.char_len(at.spot.inner);
        let from = if after < bytes.len() {
            Spot {
                cell: cell.point,
                inner: after,
            }
        } else {
            Spot {
                cell: cells.next()?.point,
                inner: 0,
            }
        };
        Some(Scan {
            from,
            behind: Some(bytes.get(after - 1)),
        })
    }
}

/// The UTF-8 bytes of a text cell: its character, then its zero-width marks.
struct CellBytes<'a> {
    head: [u8; 4],
    head_len: usize,
    marks: &'a [u8],
}

impl<'a> CellBytes<'a> {
    fn new(cell: &TextCell<'a>) -> Self {
        let mut head = [0; 4];
        let head_len = cell.ch.encode_utf8(&mut head).len();
        Self {
            head,
            head_len,
            marks: cell.marks.as_bytes(),
        }
    }

    fn len(&self) -> usize {
        self.head_len + self.marks.len()
    }

    fn get(&self, index: usize) -> u8 {
        match index.checked_sub(self.head_len) {
            None => self.head[index],
            Some(mark) => self.marks[mark],
        }
    }

    /// The length of the UTF-8 character that starts at byte `index`.
    fn char_len(&self, index: usize) -> usize {
        match self.get(index) {
            0x00..=0x7f => 1,
            0xc0..=0xdf => 2,
            0xe0..=0xef => 3,
            _ => 4,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Size;
    use crate::grid::{Cell, Grid, StyleId};
    use crate::query::{CaseMode, PatternKind};

    /// A one-row grid holding `text`, one char per cell.
    fn grid(text: &str) -> Grid {
        let cols = u16::try_from(text.len()).unwrap();
        let mut grid = Grid::new(Size::new(cols, 1), 0);
        for (col, ch) in text.chars().enumerate() {
            grid.row_mut(0).put(col, Cell::new(ch, StyleId::DEFAULT));
        }
        grid
    }

    fn matches(text: &str, pattern: &str, kind: PatternKind) -> Vec<(u16, u16)> {
        let grid = grid(text);
        let search = Search::new(pattern, kind, CaseMode::Sensitive).unwrap();
        let mut found = Vec::new();
        Matcher::new(&search).for_each(Lines::new(&grid), 0..=0, |m| {
            found.push((m.start.col, m.end.col));
            ControlFlow::Continue(())
        });
        found
    }

    #[test]
    fn every_match_of_a_line_in_order() {
        assert_eq!(
            matches("abab ab", "ab", PatternKind::Literal),
            [(0, 1), (2, 3), (5, 6)]
        );
    }

    #[test]
    fn leftmost_first_prefers_the_earlier_alternative() {
        assert_eq!(
            matches("samwise", "sam|samwise", PatternKind::Regex),
            [(0, 2)]
        );
    }

    #[test]
    fn break_stops_iteration() {
        let grid = grid("aaa");
        let search = Search::new("a", PatternKind::Literal, CaseMode::Sensitive).unwrap();
        let mut calls = 0;
        Matcher::new(&search).for_each(Lines::new(&grid), 0..=0, |_| {
            calls += 1;
            ControlFlow::Break(())
        });
        assert_eq!(calls, 1);
    }
}
