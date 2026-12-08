//! The conformance case format: TOML files of cases, each a byte stream, a grid size and the
//! expected screen, with the sources and principle that justify the expectation.

mod escape;
mod expect;
mod query;
mod steps;
mod value;

use std::collections::BTreeSet;
use std::path::Path;

use jetty_vt::ReplyKind;
use serde::Deserialize;

use crate::Error;
use crate::engine::attr;

pub use escape::{escape, unescape};
pub use expect::{
    CellExpect, DamageExpect, Expect, KindExpect, ModeName, ModesExpect, OutputExpect,
    PositionExpect, ViewportExpect, cursor_shape_name, mode_names, modify_other_keys_level,
};
pub use query::{At, Query, QueryResult};
pub use steps::{SpecStep, ViewportScroll};

/// Files in a case directory that are not case files.
const RESERVED_FILES: [&str; 2] = ["known-failures.toml", "not-engine.toml"];

/// The most bytes a case's `bytes` steps may expand to, `repeat` included.
pub const MAX_CASE_BYTES: usize = 16 << 20;

/// The attribute names a cell expectation may use, with their `engine::attr` bits.
pub const ATTR_NAMES: [(&str, u16); 13] = [
    ("bold", attr::BOLD),
    ("italic", attr::ITALIC),
    ("underline", attr::UNDERLINE),
    ("inverse", attr::INVERSE),
    ("dim", attr::DIM),
    ("strike", attr::STRIKE),
    ("hidden", attr::HIDDEN),
    ("double-underline", attr::DOUBLE_UNDERLINE),
    ("undercurl", attr::UNDERCURL),
    ("blink", attr::BLINK),
    ("rapid-blink", attr::RAPID_BLINK),
    ("dotted-underline", attr::DOTTED_UNDERLINE),
    ("dashed-underline", attr::DASHED_UNDERLINE),
];

/// The first word of each event's canonical text in an `output` expectation.
pub const EVENT_KINDS: [&str; 13] = [
    "bell",
    "title",
    "title-reset",
    "icon-name",
    "icon-name-reset",
    "cwd",
    "shell-mark",
    "program-status",
    "program-status-query",
    "notify-9",
    "notify-777",
    "notify-99",
    "progress",
];

/// One conformance case.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpecCase {
    /// Unique name across all files.
    pub name: String,
    /// The inventory rows this case covers.
    pub covers: Vec<String>,
    /// Grid width.
    pub cols: usize,
    /// Grid height.
    pub rows: usize,
    /// What to feed the terminal, in order.
    pub steps: Vec<SpecStep>,
    /// What must hold afterwards.
    pub expect: Expect,
    /// Engine settings the case asks for.
    pub config: CaseConfig,
    /// Quotes from primary sources, one per entry.
    pub sources: Vec<String>,
    /// The design principle (1 to 5) that rules the expectation.
    pub principle: u8,
}

impl SpecCase {
    /// The grid size (columns, rows) after all steps: the last resize, else the initial size.
    #[must_use]
    pub fn final_size(&self) -> (usize, usize) {
        final_size(self.cols, self.rows, &self.steps)
    }
}

fn final_size(cols: usize, rows: usize, steps: &[SpecStep]) -> (usize, usize) {
    steps.iter().fold((cols, rows), |size, s| match s {
        SpecStep::Resize(c, r) => (*c, *r),
        _ => size,
    })
}

/// The engine settings a case asks for; an engine's defaults apply to what it leaves out.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CaseConfig {
    /// Rows of scrollback.
    pub scrollback: Option<usize>,
    /// Reply kinds the engine must not send.
    pub replies_off: Vec<ReplyKind>,
    /// Whether the kitty keyboard protocol is available.
    pub kitty_keyboard: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFile {
    case: Vec<RawCase>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCase {
    name: String,
    covers: Vec<String>,
    size: [usize; 2],
    steps: Vec<steps::RawStep>,
    principle: u8,
    sources: Vec<String>,
    config: Option<RawConfig>,
    #[serde(default)]
    expect: expect::RawExpect,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    scrollback: Option<usize>,
    #[serde(default)]
    replies_off: Vec<String>,
    kitty_keyboard: Option<bool>,
}

/// Parses and validates one case file; `name` is the file name used in errors.
///
/// # Errors
///
/// Returns [`Error::Spec`], with a message naming the case and the broken rule, for:
///
/// - malformed TOML, an unknown field or a bad escape;
/// - a zero-sized `size`, an empty `covers` or `sources`, or a `principle` outside 1..=5;
/// - an unknown reply kind in `config.replies_off`;
/// - a step that does not have exactly one action, a `repeat` outside a `bytes` step, an `at` without a `mark` (or
///   the reverse), a `result` without a query (or the reverse), an unknown key, modifier or mouse name, a zero-sized
///   `resize`, or `bytes` that expand past [`MAX_CASE_BYTES`] with `repeat`;
/// - a mark defined twice, or a query that names a mark no earlier step defines;
/// - a query result of the wrong shape for its query;
/// - an expectation that is empty (unless the case has a query step), or whose `screen`, `viewport.rows`, `cursor`,
///   `cells`, `wrapped` or `damage.rows` fall outside the size after the last resize;
/// - an unknown attribute, cell kind, color, mode, event, cursor shape, `kitty_flags` bit or `modify_other_keys`
///   level; a mode in both `set` and `reset`; an `output` entry that is not exactly one of `reply`, `input` and
///   `event`; or a `positions` entry for a mark no step defines.
pub fn parse_file(name: &str, toml: &str) -> Result<Vec<SpecCase>, Error> {
    let raw: RawFile = ::toml::from_str(toml).map_err(|e| spec_err(name, e.to_string()))?;
    raw.case.into_iter().map(|c| convert(name, c)).collect()
}

fn spec_err(file: &str, message: String) -> Error {
    Error::Spec {
        file: file.to_owned(),
        message,
    }
}

fn convert(file: &str, c: RawCase) -> Result<SpecCase, Error> {
    let fail = |msg: &str| spec_err(file, format!("case {:?}: {msg}", c.name));
    let [cols, rows] = c.size;
    if cols == 0 || rows == 0 {
        return Err(fail("size must be positive"));
    }
    if c.covers.is_empty() {
        return Err(fail("covers must not be empty"));
    }
    if c.sources.is_empty() {
        return Err(fail("sources must not be empty"));
    }
    if !(1..=5).contains(&c.principle) {
        return Err(fail("principle must be in 1..=5"));
    }
    let config = c
        .config
        .as_ref()
        .map(case_config)
        .transpose()
        .map_err(|m| fail(&m))?;
    let parsed = steps::parse(c.steps).map_err(|m| fail(&m))?;
    let (final_cols, final_rows) = final_size(cols, rows, &parsed.steps);
    let cx = expect::Context {
        cols: final_cols,
        rows: final_rows,
        marks: &parsed.marks,
    };
    let expect = expect::parse(c.expect, &cx).map_err(|m| fail(&m))?;
    if expect.is_empty() && !parsed.has_query() {
        return Err(fail(
            "expect needs at least one field, or the case a query step",
        ));
    }
    Ok(SpecCase {
        name: c.name.clone(),
        covers: c.covers,
        cols,
        rows,
        steps: parsed.steps,
        expect,
        config: config.unwrap_or_default(),
        sources: c.sources,
        principle: c.principle,
    })
}

fn case_config(raw: &RawConfig) -> Result<CaseConfig, String> {
    let replies_off = raw
        .replies_off
        .iter()
        .map(|name| {
            ReplyKind::ALL
                .into_iter()
                .find(|kind| kind.name() == name)
                .ok_or_else(|| format!("unknown reply kind {name:?} in replies_off"))
        })
        .collect::<Result<_, _>>()?;
    Ok(CaseConfig {
        scrollback: raw.scrollback,
        replies_off,
        kitty_keyboard: raw.kitty_keyboard,
    })
}

/// Loads every `*.toml` in `dir` except `known-failures.toml` and `not-engine.toml`, in file
/// name order.
///
/// # Errors
///
/// Returns [`Error::Read`] if the directory or a file cannot be read, and [`Error::Spec`] for
/// an invalid file or a case name used twice.
pub fn load_dir(dir: &Path) -> Result<Vec<SpecCase>, Error> {
    let read = |path: &Path, source| Error::Read {
        path: path.to_path_buf(),
        source,
    };
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(|e| read(dir, e))? {
        let path = entry.map_err(|e| read(dir, e))?.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()).map(str::to_owned) else {
            continue;
        };
        if path.extension().is_some_and(|x| x == "toml") && !RESERVED_FILES.contains(&name.as_str())
        {
            files.push((name, path));
        }
    }
    files.sort();
    let mut seen = BTreeSet::new();
    let mut cases = Vec::new();
    for (name, path) in files {
        let text = std::fs::read_to_string(&path).map_err(|e| read(&path, e))?;
        for case in parse_file(&name, &text)? {
            if !seen.insert(case.name.clone()) {
                return Err(spec_err(
                    &name,
                    format!("case name {:?} is used twice", case.name),
                ));
            }
            cases.push(case);
        }
    }
    Ok(cases)
}

#[cfg(test)]
mod tests;
