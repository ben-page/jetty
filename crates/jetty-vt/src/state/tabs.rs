//! `TabStops`: the columns horizontal tab stops at.

/// The tab stop of every column, as a bit set, with xterm's fixed-array semantics: column 0 never holds a stop,
/// shrinking forgets nothing, and a clear-all also covers columns a later grow adds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TabStops {
    stops: Vec<u64>,
    /// Columns whose stop is known; a column at or past it has never been part of the terminal.
    tracked: u16,
    /// Whether columns past `tracked` get the default stop every eighth column (false after `clear_all`).
    defaults_beyond: bool,
}

const INTERVAL: u16 = 8;
const WORD: usize = u64::BITS as usize;

impl TabStops {
    /// Stops at every eighth column of `cols`.
    pub(crate) fn new(cols: u16) -> Self {
        let mut tabs = Self {
            stops: Vec::new(),
            tracked: 0,
            defaults_beyond: true,
        };
        tabs.resize(cols);
        tabs
    }

    /// Changes the width. Stops are never dropped; columns never tracked before stop every eighth column unless
    /// every stop was cleared (xterm's `TabReset` runs only at start and reset).
    pub(crate) fn resize(&mut self, cols: u16) {
        if cols <= self.tracked {
            return;
        }
        self.stops.resize(usize::from(cols).div_ceil(WORD), 0);
        if self.defaults_beyond {
            for col in (self.tracked..cols).filter(|col| *col % INTERVAL == 0) {
                self.set(col);
            }
        }
        self.tracked = cols;
    }

    /// Whether a tab stops at `col`.
    #[cfg(test)]
    pub(crate) fn is_stop(&self, col: u16) -> bool {
        self.stops
            .get(usize::from(col) / WORD)
            .is_some_and(|word| word & bit(col) != 0)
    }

    /// Whether every column of a screen `cols` wide has a known stop, for the terminal's invariant check.
    #[cfg(test)]
    pub(crate) fn covers(&self, cols: u16) -> bool {
        self.tracked >= cols && self.stops.len() >= usize::from(self.tracked).div_ceil(WORD)
    }

    /// Sets a stop at `col`; column 0 never holds one.
    pub(crate) fn set(&mut self, col: u16) {
        if col == 0 {
            return;
        }
        if let Some(word) = self.stops.get_mut(usize::from(col) / WORD) {
            *word |= bit(col);
        }
    }

    /// Clears the stop at `col`.
    pub(crate) fn clear(&mut self, col: u16) {
        if let Some(word) = self.stops.get_mut(usize::from(col) / WORD) {
            *word &= !bit(col);
        }
    }

    /// Clears every stop, including those of columns a later grow adds.
    pub(crate) fn clear_all(&mut self) {
        self.stops.fill(0);
        self.defaults_beyond = false;
    }

    /// The first stop after `col`, or `last` when there is none (or it lies past `last`).
    #[must_use]
    pub(crate) fn next(&self, col: u16, last: u16) -> u16 {
        let from = usize::from(col) + 1;
        let first = from / WORD;
        let Some(&head) = self.stops.get(first) else {
            return last;
        };
        let head = head & (u64::MAX << (from % WORD));
        let tail = self.stops[first + 1..].iter().copied();
        std::iter::once(head)
            .chain(tail)
            .zip(first..)
            .find(|(word, _)| *word != 0)
            .and_then(|(word, index)| {
                u16::try_from(index * WORD + word.trailing_zeros() as usize).ok()
            })
            .map_or(last, |stop| stop.min(last))
    }

    /// The last stop before `col`, or column 0 when there is none.
    #[must_use]
    pub(crate) fn previous(&self, col: u16) -> u16 {
        let Some(last_col) = col.checked_sub(1) else {
            return 0;
        };
        let top = usize::from(last_col) / WORD;
        let below = u64::MAX >> (WORD - 1 - usize::from(last_col) % WORD);
        (0..=top)
            .rev()
            .find_map(|index| {
                let word = *self.stops.get(index)?;
                let word = if index == top { word & below } else { word };
                (word != 0).then(|| index * WORD + WORD - 1 - word.leading_zeros() as usize)
            })
            .map_or(0, |stop| u16::try_from(stop).unwrap_or(0))
    }
}

fn bit(col: u16) -> u64 {
    1 << (usize::from(col) % WORD)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_stops_every_eight() {
        let tabs = TabStops::new(30);
        let stops: Vec<u16> = (0..30).filter(|&col| tabs.is_stop(col)).collect();
        assert_eq!(stops, [8, 16, 24]);
    }

    #[test]
    fn next_and_previous() {
        let tabs = TabStops::new(30);
        assert_eq!(tabs.next(0, 29), 8);
        assert_eq!(tabs.next(8, 29), 16);
        assert_eq!(tabs.next(24, 29), 29);
        assert_eq!(tabs.next(29, 29), 29);
        assert_eq!(tabs.previous(9), 8);
        assert_eq!(tabs.previous(8), 0);
        assert_eq!(tabs.previous(3), 0);
    }

    #[test]
    fn set_and_clear() {
        let mut tabs = TabStops::new(30);
        tabs.set(3);
        assert_eq!(tabs.next(0, 29), 3);
        tabs.clear(8);
        assert_eq!(tabs.next(3, 29), 16);
        tabs.set(0);
        assert!(!tabs.is_stop(0));
    }

    #[test]
    fn clear_all_leaves_no_stops() {
        let mut tabs = TabStops::new(30);
        tabs.clear_all();
        assert_eq!(tabs.next(0, 29), 29);
    }

    #[test]
    fn grow_gives_new_columns_default_stops() {
        let mut tabs = TabStops::new(10);
        tabs.resize(30);
        assert!(tabs.is_stop(16));
        assert!(tabs.is_stop(24));
    }

    #[test]
    fn shrink_then_grow_keeps_stops() {
        let mut tabs = TabStops::new(30);
        tabs.set(13);
        tabs.clear(16);
        tabs.resize(10);
        tabs.resize(30);
        assert!(tabs.is_stop(13));
        assert!(!tabs.is_stop(16));
        assert!(tabs.is_stop(24));
    }

    #[test]
    fn grow_after_clear_all_adds_no_stops() {
        let mut tabs = TabStops::new(10);
        tabs.clear_all();
        tabs.resize(30);
        assert_eq!(tabs.next(0, 29), 29);
    }
}
