//! `TabStops`: the columns horizontal tab stops at.

/// The tab stop of every column, as a bit set. New columns stop every eight.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TabStops {
    stops: Vec<u64>,
    cols: u16,
}

const INTERVAL: u16 = 8;

impl TabStops {
    /// Stops at every eighth column of `cols`.
    pub(crate) fn new(cols: u16) -> Self {
        let mut tabs = Self {
            stops: Vec::new(),
            cols: 0,
        };
        tabs.resize(cols);
        tabs
    }

    /// Changes the width: stops of kept columns stay, new columns stop every eighth.
    pub(crate) fn resize(&mut self, cols: u16) {
        for col in cols..self.cols {
            self.set(col, false);
        }
        self.stops.resize(usize::from(cols).div_ceil(64), 0);
        for col in self.cols..cols {
            self.set(col, col % INTERVAL == 0);
        }
        self.cols = cols;
    }

    #[cfg_attr(not(test), expect(dead_code, reason = "used by plan 02"))]
    /// Whether a tab stops at `col`.
    pub(crate) fn is_stop(&self, col: u16) -> bool {
        self.stops
            .get(usize::from(col) / 64)
            .is_some_and(|word| word & (1 << (col % 64)) != 0)
    }

    fn set(&mut self, col: u16, on: bool) {
        if let Some(word) = self.stops.get_mut(usize::from(col) / 64) {
            if on {
                *word |= 1 << (col % 64);
            } else {
                *word &= !(1 << (col % 64));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stops(tabs: &TabStops, cols: u16) -> Vec<u16> {
        (0..cols).filter(|&col| tabs.is_stop(col)).collect()
    }

    #[test]
    fn new_stops_every_eighth_column() {
        assert_eq!(stops(&TabStops::new(30), 40), [0, 8, 16, 24]);
    }

    #[test]
    fn resize_keeps_stops_and_extends_the_pattern() {
        let mut tabs = TabStops::new(20);
        tabs.resize(10);
        assert_eq!(stops(&tabs, 40), [0, 8]);
        tabs.resize(26);
        assert_eq!(stops(&tabs, 40), [0, 8, 16, 24]);
    }
}
