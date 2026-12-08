//! Small parsers for values that several parts of the case format share.

use toml::Value;

use super::unescape;

/// The value named `name` in `table`, or an error naming the `what` it is not.
pub(super) fn lookup<T: Copy>(table: &[(&str, T)], what: &str, name: &str) -> Result<T, String> {
    table
        .iter()
        .find_map(|&(n, value)| (n == name).then_some(value))
        .ok_or_else(|| format!("unknown {what} {name:?}"))
}

/// Decodes the escape language to text; the result must be valid UTF-8.
pub(super) fn utf8(text: &str, what: &str) -> Result<String, String> {
    String::from_utf8(unescape(text)?).map_err(|_| format!("{what} is not valid UTF-8"))
}

/// `[row, col]` with a column that is not negative.
pub(super) fn point(value: &Value) -> Option<(i64, usize)> {
    let [row, col] = value.as_array()?.as_slice() else {
        return None;
    };
    Some((row.as_integer()?, usize::try_from(col.as_integer()?).ok()?))
}

/// `[[row, col], [row, col]]`.
pub(super) fn range(value: &Value) -> Option<((i64, usize), (i64, usize))> {
    let [start, end] = value.as_array()?.as_slice() else {
        return None;
    };
    Some((point(start)?, point(end)?))
}
