//! Steps: what a case does to the terminal, parsed from `steps = [...]`.

use std::collections::BTreeSet;

use jetty_vt::{
    CaseMode, Key, KeyEvent, KeyKind, Modifiers, MouseButton, MouseEvent, MouseKind, NamedKey,
    SpanKind,
};
use serde::Deserialize;
use toml::Value;

use super::{MAX_CASE_BYTES, unescape};

/// One step of a case.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SpecStep {
    /// Bytes written to the terminal; `repeat` is already expanded.
    Bytes(Vec<u8>),
    /// Resize to columns and rows.
    Resize(usize, usize),
    /// Takes and discards damage; `expect.damage` reads the next take.
    TakeDamage,
    /// A key event, encoded for the program.
    Key(KeyEvent),
    /// Pasted text, encoded for the program.
    Paste(String),
    /// Committed text with no key, encoded for the program.
    Commit(String),
    /// The window gained (`true`) or lost focus.
    Focus(bool),
    /// A mouse event, encoded for the program.
    Mouse(MouseEvent),
    /// Scrolls the viewport.
    ScrollViewport(ViewportScroll),
    /// Names a position, to be used by later queries and by `expect.positions`.
    Mark {
        /// The mark's name.
        name: String,
        /// Row (0 is the live top, negative rows are history) and column.
        at: (i64, usize),
    },
    /// A question about the terminal's text, with its expected answer.
    Query {
        /// The question.
        query: Query,
        /// The expected answer.
        result: QueryResult,
    },
}

/// How a `scroll_viewport` step moves the viewport.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewportScroll {
    /// By this many rows; positive scrolls into history.
    By(i64),
    /// Back to the live screen.
    Bottom,
}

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

/// What [`parse`] found in a case's steps.
pub(super) struct ParsedSteps {
    pub(super) steps: Vec<SpecStep>,
    pub(super) marks: BTreeSet<String>,
}

impl ParsedSteps {
    pub(super) fn has_query(&self) -> bool {
        self.steps
            .iter()
            .any(|s| matches!(s, SpecStep::Query { .. }))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RawStep {
    bytes: Option<String>,
    repeat: Option<usize>,
    resize: Option<[usize; 2]>,
    take_damage: Option<bool>,
    key: Option<RawKey>,
    paste: Option<String>,
    commit: Option<String>,
    focus: Option<String>,
    mouse: Option<RawMouse>,
    scroll_viewport: Option<Value>,
    mark: Option<String>,
    at: Option<[i64; 2]>,
    text: Option<RawText>,
    search: Option<RawSearch>,
    span: Option<RawSpan>,
    prompt: Option<RawPrompt>,
    command_output: Option<RawCommandOutput>,
    result: Option<Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawKey {
    key: String,
    #[serde(default)]
    mods: Vec<String>,
    kind: Option<String>,
    #[serde(default)]
    text: String,
    shifted: Option<String>,
    base: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawMouse {
    kind: String,
    button: String,
    row: u16,
    col: u16,
    #[serde(default)]
    mods: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawText {
    from: Value,
    to: Value,
    #[serde(default)]
    block: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSearch {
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
struct RawSpan {
    kind: String,
    at: Value,
    #[serde(default)]
    word_chars: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPrompt {
    from: Value,
    #[serde(default)]
    backward: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCommandOutput {
    at: Value,
}

const MODIFIERS: [(&str, Modifiers); 8] = [
    ("shift", Modifiers::SHIFT),
    ("alt", Modifiers::ALT),
    ("ctrl", Modifiers::CTRL),
    ("super", Modifiers::SUPER),
    ("hyper", Modifiers::HYPER),
    ("meta", Modifiers::META),
    ("caps-lock", Modifiers::CAPS_LOCK),
    ("num-lock", Modifiers::NUM_LOCK),
];

const KEY_KINDS: [(&str, KeyKind); 3] = [
    ("press", KeyKind::Press),
    ("repeat", KeyKind::Repeat),
    ("release", KeyKind::Release),
];

const MOUSE_KINDS: [(&str, MouseKind); 3] = [
    ("press", MouseKind::Press),
    ("release", MouseKind::Release),
    ("move", MouseKind::Move),
];

const MOUSE_BUTTONS: [(&str, MouseButton); 10] = [
    ("left", MouseButton::Left),
    ("middle", MouseButton::Middle),
    ("right", MouseButton::Right),
    ("none", MouseButton::None),
    ("wheel-up", MouseButton::WheelUp),
    ("wheel-down", MouseButton::WheelDown),
    ("wheel-left", MouseButton::WheelLeft),
    ("wheel-right", MouseButton::WheelRight),
    ("back", MouseButton::Back),
    ("forward", MouseButton::Forward),
];

const CASE_MODES: [(&str, CaseMode); 3] = [
    ("sensitive", CaseMode::Sensitive),
    ("insensitive", CaseMode::Insensitive),
    ("smart", CaseMode::Smart),
];

const SPAN_KINDS: [(&str, SpanKind); 2] = [("word", SpanKind::Word), ("line", SpanKind::Line)];

/// The value named `name` in `table`, or an error naming the `what` it is not.
fn lookup<T: Copy>(table: &[(&str, T)], what: &str, name: &str) -> Result<T, String> {
    table
        .iter()
        .find_map(|&(n, value)| (n == name).then_some(value))
        .ok_or_else(|| format!("unknown {what} {name:?}"))
}

/// Parses a step list: validates each step, expands `repeat` within [`MAX_CASE_BYTES`] and checks that every mark
/// is defined once and before use.
///
/// # Errors
///
/// A message naming the step and the broken rule.
pub(super) fn parse(raw: Vec<RawStep>) -> Result<ParsedSteps, String> {
    let mut parsed = ParsedSteps {
        steps: Vec::with_capacity(raw.len()),
        marks: BTreeSet::new(),
    };
    let mut budget = MAX_CASE_BYTES;
    for (i, step) in raw.into_iter().enumerate() {
        let n = i + 1;
        let one = step_kind(&step).map_err(|m| format!("step {n}: {m}"))?;
        let converted = match one {
            StepKind::Query => query_step(step, &parsed.marks),
            StepKind::Mark => mark_step(step, &mut parsed.marks),
            StepKind::Plain => plain_step(step, &mut budget),
        };
        parsed
            .steps
            .push(converted.map_err(|m| format!("step {n}: {m}"))?);
    }
    Ok(parsed)
}

enum StepKind {
    Plain,
    Mark,
    Query,
}

/// Checks that the step has exactly one action and only the modifier keys that belong to it.
fn step_kind(step: &RawStep) -> Result<StepKind, String> {
    let plain = [
        step.bytes.is_some(),
        step.resize.is_some(),
        step.take_damage.is_some(),
        step.key.is_some(),
        step.paste.is_some(),
        step.commit.is_some(),
        step.focus.is_some(),
        step.mouse.is_some(),
        step.scroll_viewport.is_some(),
    ];
    let queries = [
        step.text.is_some(),
        step.search.is_some(),
        step.span.is_some(),
        step.prompt.is_some(),
        step.command_output.is_some(),
    ];
    let count = |flags: &[bool]| flags.iter().filter(|set| **set).count();
    let actions = count(&plain) + count(&queries) + usize::from(step.mark.is_some());
    if actions != 1 {
        return Err(format!(
            "a step has exactly one action (bytes, resize, take_damage, key, paste, commit, focus, mouse, \
             scroll_viewport, mark, text, search, span, prompt, command_output), found {actions}"
        ));
    }
    let is_query = count(&queries) == 1;
    if step.repeat.is_some() && step.bytes.is_none() {
        return Err("repeat belongs to bytes steps only".to_owned());
    }
    if step.at.is_some() != step.mark.is_some() {
        return Err("at belongs to mark steps, and a mark needs it".to_owned());
    }
    if step.result.is_some() != is_query {
        return Err("result belongs to query steps, and a query needs it".to_owned());
    }
    Ok(if is_query {
        StepKind::Query
    } else if step.mark.is_some() {
        StepKind::Mark
    } else {
        StepKind::Plain
    })
}

fn mark_step(step: RawStep, marks: &mut BTreeSet<String>) -> Result<SpecStep, String> {
    let (Some(name), Some([row, col])) = (step.mark, step.at) else {
        return Err("a mark needs a name and at".to_owned());
    };
    let col = usize::try_from(col).map_err(|_| format!("mark {name:?}: negative column"))?;
    if !marks.insert(name.clone()) {
        return Err(format!("mark {name:?} is defined twice"));
    }
    Ok(SpecStep::Mark {
        name,
        at: (row, col),
    })
}

fn plain_step(step: RawStep, budget: &mut usize) -> Result<SpecStep, String> {
    if let Some(text) = step.bytes {
        let bytes = unescape(&text)?;
        let repeat = step.repeat.unwrap_or(1);
        if repeat == 0 {
            return Err("repeat must be at least 1".to_owned());
        }
        let total = bytes
            .len()
            .checked_mul(repeat)
            .filter(|total| total <= budget)
            .ok_or_else(|| format!("the case expands to more than {} MiB", MAX_CASE_BYTES >> 20))?;
        *budget -= total;
        return Ok(SpecStep::Bytes(bytes.repeat(repeat)));
    }
    if let Some([cols, rows]) = step.resize {
        if cols == 0 || rows == 0 {
            return Err("resize must be positive".to_owned());
        }
        return Ok(SpecStep::Resize(cols, rows));
    }
    if let Some(on) = step.take_damage {
        return if on {
            Ok(SpecStep::TakeDamage)
        } else {
            Err("take_damage must be true".to_owned())
        };
    }
    if let Some(key) = step.key {
        return key_event(key).map(SpecStep::Key);
    }
    if let Some(text) = step.paste {
        return utf8(&text, "paste").map(SpecStep::Paste);
    }
    if let Some(text) = step.commit {
        return utf8(&text, "commit").map(SpecStep::Commit);
    }
    if let Some(focus) = step.focus {
        return match focus.as_str() {
            "in" => Ok(SpecStep::Focus(true)),
            "out" => Ok(SpecStep::Focus(false)),
            other => Err(format!(
                "unknown focus {other:?}: expected \"in\" or \"out\""
            )),
        };
    }
    if let Some(mouse) = step.mouse {
        return mouse_event(&mouse).map(SpecStep::Mouse);
    }
    match step.scroll_viewport {
        Some(Value::Integer(rows)) => Ok(SpecStep::ScrollViewport(ViewportScroll::By(rows))),
        Some(Value::String(to)) if to == "bottom" => {
            Ok(SpecStep::ScrollViewport(ViewportScroll::Bottom))
        }
        _ => Err("scroll_viewport is an integer or \"bottom\"".to_owned()),
    }
}

/// Decodes the escape language to text; the result must be valid UTF-8.
fn utf8(text: &str, what: &str) -> Result<String, String> {
    String::from_utf8(unescape(text)?).map_err(|_| format!("{what} is not valid UTF-8"))
}

fn modifiers(names: &[String]) -> Result<Modifiers, String> {
    names.iter().try_fold(Modifiers::empty(), |all, name| {
        lookup(&MODIFIERS, "modifier", name).map(|m| all | m)
    })
}

fn one_char(text: &str, what: &str) -> Result<char, String> {
    let mut chars = text.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) => Ok(c),
        _ => Err(format!("{what} {text:?} is not one character")),
    }
}

fn key_event(raw: RawKey) -> Result<KeyEvent, String> {
    let key = match one_char(&raw.key, "key") {
        Ok(c) => Key::Char(c),
        Err(_) => Key::Named(
            NamedKey::from_name(&raw.key).ok_or_else(|| format!("unknown key {:?}", raw.key))?,
        ),
    };
    Ok(KeyEvent {
        key,
        mods: modifiers(&raw.mods)?,
        kind: raw
            .kind
            .map_or(Ok(KeyKind::Press), |k| lookup(&KEY_KINDS, "key kind", &k))?,
        text: raw.text,
        shifted: raw.shifted.map(|s| one_char(&s, "shifted")).transpose()?,
        base_layout: raw.base.map(|s| one_char(&s, "base")).transpose()?,
    })
}

fn mouse_event(raw: &RawMouse) -> Result<MouseEvent, String> {
    Ok(MouseEvent {
        kind: lookup(&MOUSE_KINDS, "mouse kind", &raw.kind)?,
        button: lookup(&MOUSE_BUTTONS, "mouse button", &raw.button)?,
        row: raw.row,
        col: raw.col,
        mods: modifiers(&raw.mods)?,
    })
}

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

fn query_step(step: RawStep, marks: &BTreeSet<String>) -> Result<SpecStep, String> {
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
