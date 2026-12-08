//! CSI parameters: up to [`MAX_PARAMS`] values, grouped into parameters and sub-parameters.

/// Values, parameters and sub-parameters together; later ones are dropped.
pub(crate) const MAX_PARAMS: usize = 32;

/// Each value saturates here.
const MAX_VALUE: u16 = u16::MAX;

/// Where the value being read lives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Open {
    /// No value is being read.
    Closed,
    /// The last stored value is being read.
    Stored,
    /// The value is being read but did not fit, so its digits are ignored.
    Dropped,
}

/// The parameters of one control sequence.
///
/// Built by the parser with [`digit`](Self::digit), [`separator`](Self::separator),
/// [`sub_separator`](Self::sub_separator) and [`finish`](Self::finish); read through [`get`](Self::get),
/// [`value`](Self::value) and [`iter`](Self::iter).
#[derive(Clone, Debug)]
pub(crate) struct Params {
    values: [u16; MAX_PARAMS],
    /// Bit `i` is set when value `i` begins a parameter (not a sub-parameter).
    starts: u32,
    len: u8,
    overflowed: bool,
    open: Open,
    /// Whether the next value begins a parameter.
    next_starts: bool,
    /// A separator ended the input so far, so a final empty value is owed.
    dangling: bool,
}

impl Params {
    #[must_use]
    pub(crate) const fn new() -> Self {
        Self {
            values: [0; MAX_PARAMS],
            starts: 0,
            len: 0,
            overflowed: false,
            open: Open::Closed,
            next_starts: true,
            dangling: false,
        }
    }

    /// Forgets everything, ready for the next sequence.
    pub(crate) const fn clear(&mut self) {
        *self = Self::new();
    }

    /// Appends a decimal digit to the value being read, starting one if needed.
    pub(crate) fn digit(&mut self, digit: u8) {
        if self.open == Open::Closed {
            self.open_value();
        }
        if self.open == Open::Stored {
            let slot = &mut self.values[usize::from(self.len) - 1];
            let next = u32::from(*slot) * 10 + u32::from(digit);
            *slot = u16::try_from(next).unwrap_or(MAX_VALUE);
        }
    }

    /// Ends the current parameter (`;`).
    pub(crate) fn separator(&mut self) {
        self.end_value(true);
    }

    /// Ends the current value within a parameter (`:`).
    pub(crate) fn sub_separator(&mut self) {
        self.end_value(false);
    }

    /// Ends the sequence: a trailing separator owes one more empty value.
    pub(crate) fn finish(&mut self) {
        if self.dangling {
            self.open_value();
        }
        self.open = Open::Closed;
        self.dangling = false;
    }

    #[cfg_attr(not(test), expect(dead_code, reason = "used by plan 02"))]
    /// Whether any value was dropped for lack of room.
    #[must_use]
    pub(crate) const fn overflowed(&self) -> bool {
        self.overflowed
    }

    /// The number of parameters; `CSI r` has 0, `CSI ;5r` has 2.
    #[must_use]
    pub(crate) const fn len(&self) -> usize {
        self.starts.count_ones() as usize
    }

    #[cfg_attr(not(test), expect(dead_code, reason = "used by plan 02"))]
    #[must_use]
    pub(crate) const fn is_empty(&self) -> bool {
        self.starts == 0
    }

    /// Parameter `i` with its sub-parameters: `38:2::1:2:3` is `[38, 2, 0, 1, 2, 3]`.
    #[must_use]
    pub(crate) fn get(&self, i: usize) -> Option<&[u16]> {
        if i >= self.len() {
            return None;
        }
        let begin = nth_set_bit(self.starts, i);
        let end = if i + 1 < self.len() {
            nth_set_bit(self.starts, i + 1)
        } else {
            usize::from(self.len)
        };
        Some(&self.values[begin..end])
    }

    /// The first value of parameter `i`; 0 if it is missing or empty.
    #[must_use]
    pub(crate) fn value(&self, i: usize) -> u16 {
        self.get(i).map_or(0, |parameter| parameter[0])
    }

    #[cfg_attr(not(test), expect(dead_code, reason = "used by plan 02"))]
    /// [`value`](Self::value), or `default` when that is 0.
    #[must_use]
    pub(crate) fn value_or(&self, i: usize, default: u16) -> u16 {
        match self.value(i) {
            0 => default,
            v => v,
        }
    }

    /// Every parameter with its sub-parameters.
    pub(crate) fn iter(&self) -> impl Iterator<Item = &[u16]> {
        (0..self.len()).filter_map(|i| self.get(i))
    }

    fn end_value(&mut self, ends_parameter: bool) {
        if self.open == Open::Closed {
            self.open_value();
        }
        self.open = Open::Closed;
        self.next_starts = ends_parameter;
        self.dangling = true;
    }

    /// Starts a value, stored if there is room.
    fn open_value(&mut self) {
        self.dangling = false;
        if usize::from(self.len) == MAX_PARAMS {
            self.overflowed = true;
            self.open = Open::Dropped;
        } else {
            if self.next_starts {
                self.starts |= 1 << self.len;
            }
            self.len += 1;
            self.open = Open::Stored;
        }
    }
}

impl Default for Params {
    fn default() -> Self {
        Self::new()
    }
}

/// The index of the `n`th (0-based) set bit; the caller guarantees it exists.
fn nth_set_bit(mut bits: u32, n: usize) -> usize {
    for _ in 0..n {
        bits &= bits - 1;
    }
    bits.trailing_zeros() as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Params {
        let mut params = Params::new();
        for byte in text.bytes() {
            match byte {
                b'0'..=b'9' => params.digit(byte - b'0'),
                b';' => params.separator(),
                b':' => params.sub_separator(),
                _ => unreachable!("not a parameter byte"),
            }
        }
        params.finish();
        params
    }

    #[test]
    fn empty_and_missing_values() {
        assert_eq!(parse("").len(), 0);
        assert!(parse("").is_empty());
        let params = parse(";5");
        assert_eq!(params.len(), 2);
        assert_eq!(params.value(0), 0);
        assert_eq!(params.value(1), 5);
        assert_eq!(params.value_or(0, 1), 1);
        assert_eq!(params.value(9), 0);
    }

    #[test]
    fn trailing_separator_adds_an_empty_parameter() {
        assert_eq!(parse("5;").len(), 2);
        assert_eq!(parse(";").len(), 2);
    }

    #[test]
    fn colons_make_sub_parameters() {
        let params = parse("38:2::1:2:3;1");
        assert_eq!(params.len(), 2);
        assert_eq!(params.get(0), Some(&[38, 2, 0, 1, 2, 3][..]));
        assert_eq!(params.get(1), Some(&[1][..]));
        assert_eq!(params.get(2), None);
        assert_eq!(params.iter().count(), 2);
    }

    #[test]
    fn values_saturate_at_65535() {
        let params = parse(&"9".repeat(38));
        assert_eq!(params.value(0), 65535);
        assert_eq!(parse("65536").value(0), 65535);
    }

    #[test]
    fn values_past_32_are_dropped() {
        let params = parse(&["1"; 33].join(";"));
        assert_eq!(params.len(), 32);
        assert!(params.overflowed());
        assert!(!parse(&["1"; 32].join(";")).overflowed());
    }

    #[test]
    fn digits_of_a_dropped_value_do_not_reach_the_last_kept_one() {
        let params = parse(&format!("{}2004", "1;".repeat(32)));
        assert_eq!(params.len(), 32);
        assert_eq!(params.value(31), 1);
        assert!(params.overflowed());
    }

    #[test]
    fn clear_forgets_everything() {
        let mut params = parse("1;2:3");
        params.clear();
        assert!(params.is_empty());
        assert!(!params.overflowed());
    }
}
