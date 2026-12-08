//! Query steps: questions about the terminal's text, with their expected answers.

use std::collections::BTreeSet;

use jetty_vt::{CaseMode, SpanKind};
use serde::Deserialize;
use toml::Value;

use super::steps::{RawStep, SpecStep, lookup, utf8};

/// A position in a query: a cell or a named mark.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum At {
    /// Row (0 is the live top, negative rows are history) and column.
    Cell(i64, usize),
    /// A mark defined by an earlier step.
    Mark(String),
}

/// A question about the terminal's text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Query {
    /// The text between two positions.
    Text {
        /// The first position.
        from: At,
        /// The last position.
        to: At,
        /// A rectangle with the positions as corners, not a stream.
        block: bool,
    },
    /// The first match of a pattern.
    Search {
        /// The pattern.
        pattern: String,
        /// Where the search starts.
        from: At,
        /// Search toward older text.
        backward: bool,
        /// The pattern is a regular expression.
        regex: bool,
        /// How case is treated; `smart` when the case omits it.
        case: CaseMode,
    },
    /// The word or line around a position.
    Span {
        /// Word or line.
        kind: SpanKind,
        /// The position.
        at: At,
        /// Punctuation that belongs to words.
        word_chars: String,
    },
    /// The nearest prompt.
    Prompt {
        /// Where the lookup starts.
        from: At,
        /// Look toward older text.
        backward: bool,
    },
    /// The output of the command around a position.
    CommandOutput {
        /// The position.
        at: At,
    },
}

/// The expected answer to a [`Query`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QueryResult {
    /// Extracted text.
    Text(String),
    /// A range of positions, both ends included.
    Range((i64, usize), (i64, usize)),
    /// One position.
    Point((i64, usize)),
    /// No match, no prompt or no command.
    None,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RawText {
    from: Value,
    to: Value,
    #[serde(default)]
    block: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RawSearch {
    pattern: String,
    from: Value,
    #[serde(default)]
    backward: bool,
    #[serde(default)]
    regex: bool,
    case: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RawSpan {
    kind: String,
    at: Value,
    #[serde(default)]
    word_chars: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RawPrompt {
    from: Value,
    #[serde(default)]
    backward: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RawCommandOutput {
    at: Value,
}

const CASE_MODES: [(&str, CaseMode); 3] = [
    ("sensitive", CaseMode::Sensitive),
    ("insensitive", CaseMode::Insensitive),
    ("smart", CaseMode::Smart),
];

const SPAN_KINDS: [(&str, SpanKind); 2] = [("word", SpanKind::Word), ("line", SpanKind::Line)];

/// A position: `[row, col]` or the name of a mark in `marks`.
fn at(value: &Value, marks: &BTreeSet<String>) -> Result<At, String> {
    match value {
        Value::String(name) if marks.contains(name) => Ok(At::Mark(name.clone())),
        Value::String(name) => Err(format!("mark {name:?} is not defined before this step")),
        other => point(other)
            .map(|(row, col)| At::Cell(row, col))
            .ok_or_else(|| format!("a position is [row, col] or a mark name, not {other}")),
    }
}

/// `[row, col]` with a column that is not negative.
fn point(value: &Value) -> Option<(i64, usize)> {
    let [row, col] = value.as_array()?.as_slice() else {
        return None;
    };
    Some((row.as_integer()?, usize::try_from(col.as_integer()?).ok()?))
}

fn range(value: &Value) -> Option<((i64, usize), (i64, usize))> {
    let [start, end] = value.as_array()?.as_slice() else {
        return None;
    };
    Some((point(start)?, point(end)?))
}

pub(super) fn parse(step: RawStep, marks: &BTreeSet<String>) -> Result<SpecStep, String> {
    let Some(result) = step.result else {
        return Err("a query needs a result".to_owned());
    };
    let query = if let Some(t) = step.text {
        Query::Text {
            from: at(&t.from, marks)?,
            to: at(&t.to, marks)?,
            block: t.block,
        }
    } else if let Some(s) = step.search {
        Query::Search {
            pattern: s.pattern,
            from: at(&s.from, marks)?,
            backward: s.backward,
            regex: s.regex,
            case: s.case.map_or(Ok(CaseMode::Smart), |c| {
                lookup(&CASE_MODES, "case mode", &c)
            })?,
        }
    } else if let Some(s) = step.span {
        Query::Span {
            kind: lookup(&SPAN_KINDS, "span kind", &s.kind)?,
            at: at(&s.at, marks)?,
            word_chars: s.word_chars,
        }
    } else if let Some(p) = step.prompt {
        Query::Prompt {
            from: at(&p.from, marks)?,
            backward: p.backward,
        }
    } else if let Some(c) = step.command_output {
        Query::CommandOutput {
            at: at(&c.at, marks)?,
        }
    } else {
        return Err("a query step has no query".to_owned());
    };
    let result = query_result(&query, &result)?;
    Ok(SpecStep::Query { query, result })
}

/// Reads `value` as the answer `query` can give: text for a text query, a range or `"none"` for a search or a
/// command, a range for a span, a point or `"none"` for a prompt.
fn query_result(query: &Query, value: &Value) -> Result<QueryResult, String> {
    let wrong = |expected: &str| format!("the result of this query is {expected}, not {value}");
    if matches!(value, Value::String(s) if s == "none")
        && matches!(
            query,
            Query::Search { .. } | Query::CommandOutput { .. } | Query::Prompt { .. }
        )
    {
        return Ok(QueryResult::None);
    }
    match query {
        Query::Text { .. } => match value {
            Value::String(text) => utf8(text, "result").map(QueryResult::Text),
            _ => Err(wrong("a string")),
        },
        Query::Span { .. } => range(value)
            .map(|(a, b)| QueryResult::Range(a, b))
            .ok_or_else(|| wrong("[[row, col], [row, col]]")),
        Query::Search { .. } | Query::CommandOutput { .. } => range(value)
            .map(|(a, b)| QueryResult::Range(a, b))
            .ok_or_else(|| wrong("[[row, col], [row, col]] or \"none\"")),
        Query::Prompt { .. } => point(value)
            .map(QueryResult::Point)
            .ok_or_else(|| wrong("[row, col] or \"none\"")),
    }
}
