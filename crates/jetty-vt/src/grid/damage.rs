//! Which rows changed since the embedder last asked.

use std::ops::Range;

/// What changed besides rows, reported by `Terminal::take_damage`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct DamageReport {
    /// Every row changed; the row list is then every row.
    pub full: bool,
    /// The cursor or a mode changed.
    pub cursor_or_modes: bool,
}

/// A bit per row, plus a flag for "everything".
#[derive(Debug)]
pub(crate) struct Damage {
    bits: Vec<u64>,
    rows: u16,
    full: bool,
}

const fn words(rows: u16) -> usize {
    (rows as usize).div_ceil(64)
}

impl Damage {
    /// Tracks `rows` rows, all of them damaged.
    pub(crate) fn new(rows: u16) -> Self {
        Self {
            bits: vec![0; words(rows)],
            rows,
            full: true,
        }
    }

    /// Marks one row; rows past the end are ignored.
    pub(crate) fn mark(&mut self, row: u16) {
        if row >= self.rows {
            return;
        }
        if let Some(word) = self.bits.get_mut(usize::from(row) / 64) {
            *word |= 1 << (row % 64);
        }
    }

    /// Marks every row in the range.
    pub(crate) fn mark_range(&mut self, rows: Range<u16>) {
        for row in rows.start..rows.end.min(self.rows) {
            self.mark(row);
        }
    }

    #[expect(dead_code, reason = "used by plan 04")]
    /// Marks every row.
    pub(crate) fn mark_all(&mut self) {
        self.full = true;
    }

    #[cfg_attr(not(test), expect(dead_code, reason = "used by plan 04"))]
    /// Whether nothing is marked.
    pub(crate) fn is_empty(&self) -> bool {
        !self.full && self.bits.iter().all(|&word| word == 0)
    }

    /// Changes the row count; everything is then damaged.
    pub(crate) fn resize(&mut self, rows: u16) {
        self.rows = rows;
        self.bits.clear();
        self.bits.resize(words(rows), 0);
        self.full = true;
    }

    /// Appends the marked rows to `out` in ascending order (every row when full), clears the marks and returns
    /// whether the damage was full.
    pub(crate) fn take(&mut self, out: &mut Vec<u16>) -> bool {
        let full = self.full;
        if full {
            out.extend(0..self.rows);
        } else {
            for (index, &word) in self.bits.iter().enumerate() {
                let mut remaining = word;
                while remaining != 0 {
                    let bit = remaining.trailing_zeros();
                    remaining &= remaining - 1;
                    // `index * 64 + bit` is below `rows`, which is a `u16`.
                    out.push(u16::try_from(index * 64 + bit as usize).unwrap_or(u16::MAX));
                }
            }
        }
        self.bits.fill(0);
        self.full = false;
        full
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_damage_is_full() {
        let mut damage = Damage::new(3);
        let mut rows = Vec::new();
        assert!(damage.take(&mut rows));
        assert_eq!(rows, [0, 1, 2]);
        assert!(damage.is_empty());
    }

    #[test]
    fn take_lists_marked_rows_in_order_and_clears() {
        let mut damage = Damage::new(70);
        let mut rows = Vec::new();
        damage.take(&mut rows);
        rows.clear();
        damage.mark(66);
        damage.mark(2);
        damage.mark_range(0..1);
        assert!(!damage.take(&mut rows));
        assert_eq!(rows, [0, 2, 66]);
        rows.clear();
        assert!(!damage.take(&mut rows));
        assert_eq!(rows, Vec::<u16>::new());
    }

    #[test]
    fn resize_marks_all() {
        let mut damage = Damage::new(3);
        let mut rows = Vec::new();
        damage.take(&mut rows);
        rows.clear();
        damage.resize(5);
        assert!(damage.take(&mut rows));
        assert_eq!(rows, [0, 1, 2, 3, 4]);
    }
}
