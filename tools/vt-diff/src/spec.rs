//! The conformance case format: TOML files of cases, each a byte stream, a grid size and the
//! expected screen, with the sources and principle that justify the expectation.

use std::collections::BTreeSet;
use std::path::Path;

use serde::Deserialize;

use crate::Error;
use crate::snap::attr;

/// Files in a case directory that are not case files.
const RESERVED_FILES: [&str; 2] = ["known-failures.toml", "not-engine.toml"];

/// The attribute names a cell expectation may use, with their `snap::attr` bits.
pub const ATTR_NAMES: [(&str, u16); 9] = [
    ("bold", attr::BOLD),
    ("italic", attr::ITALIC),
    ("underline", attr::UNDERLINE),
    ("inverse", attr::INVERSE),
    ("dim", attr::DIM),
    ("strike", attr::STRIKE),
    ("hidden", attr::HIDDEN),
    ("double-underline", attr::DOUBLE_UNDERLINE),
    ("undercurl", attr::UNDERCURL),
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
        SpecStep::Bytes(_) => size,
    })
}

/// One step of a case.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SpecStep {
    /// Bytes written to the terminal.
    Bytes(Vec<u8>),
    /// Resize to columns and rows.
    Resize(usize, usize),
}

/// The expected end state; at least one field is set.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Expect {
    /// Each row's text with trailing spaces trimmed; exactly `rows` lines.
    pub screen: Option<Vec<String>>,
    /// Cursor row and column, 0-based.
    pub cursor: Option<(usize, usize)>,
    /// Individual cell expectations.
    pub cells: Vec<CellExpect>,
}

/// The expectation for one cell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CellExpect {
    /// Row, 0-based.
    pub row: usize,
    /// Column, 0-based.
    pub col: usize,
    /// The cell's text, if checked.
    pub text: Option<String>,
    /// The exact set of attribute names (from [`ATTR_NAMES`]), if checked.
    pub attrs: Option<Vec<String>>,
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
    steps: Vec<RawStep>,
    principle: u8,
    sources: Vec<String>,
    expect: RawExpect,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawStep {
    bytes: Option<String>,
    resize: Option<[usize; 2]>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawExpect {
    screen: Option<Vec<String>>,
    cursor: Option<[usize; 2]>,
    #[serde(default)]
    cells: Vec<RawCell>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCell {
    row: usize,
    col: usize,
    text: Option<String>,
    attrs: Option<Vec<String>>,
}

/// Decodes the escapes allowed in `bytes`: `\e`, `\r`, `\n`, `\t`, `\\` and `\xNN`.
///
/// # Errors
///
/// Returns a message for any other escape, a truncated `\x`, or a trailing `\`.
pub fn unescape(s: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            let mut buf = [0u8; 4];
            out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            continue;
        }
        match chars.next() {
            Some('e') => out.push(0x1b),
            Some('r') => out.push(b'\r'),
            Some('n') => out.push(b'\n'),
            Some('t') => out.push(b'\t'),
            Some('\\') => out.push(b'\\'),
            Some('x') => {
                let hex: String = chars.by_ref().take(2).collect();
                let byte = (hex.len() == 2 && hex.chars().all(|h| h.is_ascii_hexdigit()))
                    .then(|| u8::from_str_radix(&hex, 16).ok())
                    .flatten()
                    .ok_or_else(|| format!("bad \\x escape {hex:?}: expected two hex digits"))?;
                out.push(byte);
            }
            Some(other) => return Err(format!("unknown escape \\{other}")),
            None => return Err("trailing backslash".to_owned()),
        }
    }
    Ok(out)
}

/// Parses and validates one case file; `name` is the file name used in errors.
///
/// # Errors
///
/// Returns [`Error::Spec`] for malformed TOML, unknown fields, bad escapes, or a case that
/// breaks a rule (no expectation, wrong `screen` length, empty `covers` or `sources`,
/// `principle` outside 1..=5, unknown attribute, zero-sized resize, position or screen length outside the size after
/// the last resize).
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
    let mut steps = Vec::with_capacity(c.steps.len());
    for step in c.steps {
        steps.push(match (step.bytes, step.resize) {
            (Some(b), None) => SpecStep::Bytes(unescape(&b).map_err(|m| fail(&m))?),
            (None, Some([w, h])) if w == 0 || h == 0 => {
                return Err(fail("resize must be positive"));
            }
            (None, Some([w, h])) => SpecStep::Resize(w, h),
            _ => return Err(fail("a step has exactly one of bytes, resize")),
        });
    }
    let (final_cols, final_rows) = final_size(cols, rows, &steps);
    let e = c.expect;
    if e.screen.is_none() && e.cursor.is_none() && e.cells.is_empty() {
        return Err(fail("expect needs at least one of screen, cursor, cells"));
    }
    if let Some(screen) = &e.screen
        && screen.len() != final_rows
    {
        return Err(fail(&format!(
            "screen has {} lines, expected {final_rows} (the size after the last resize)",
            screen.len()
        )));
    }
    if let Some([r, col]) = e.cursor
        && (r >= final_rows || col >= final_cols)
    {
        return Err(fail("cursor is outside the final size"));
    }
    let mut cells = Vec::with_capacity(e.cells.len());
    for cell in e.cells {
        if cell.row >= final_rows || cell.col >= final_cols {
            return Err(fail(&format!(
                "cell ({}, {}) is outside the final size",
                cell.row, cell.col
            )));
        }
        if let Some(names) = &cell.attrs
            && let Some(bad) = names
                .iter()
                .find(|n| !ATTR_NAMES.iter().any(|(k, _)| k == n))
        {
            return Err(fail(&format!("unknown attribute {bad:?}")));
        }
        cells.push(CellExpect {
            row: cell.row,
            col: cell.col,
            text: cell.text,
            attrs: cell.attrs,
        });
    }
    Ok(SpecCase {
        name: c.name.clone(),
        covers: c.covers,
        cols,
        rows,
        steps,
        expect: Expect {
            screen: e.screen,
            cursor: e.cursor.map(|[r, col]| (r, col)),
            cells,
        },
        sources: c.sources,
        principle: c.principle,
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
mod tests {
    use super::*;

    const DOC: &str = r#"
[[case]]
name = "ed1_cursor_row1_clears_row0"
covers = ["`CSI 1 J`"]
size = [5, 3]
steps = [ { bytes = 'aaaaa\r\nbbbbb\r\nccccc\e[2;3H\e[1J' }, { resize = [4, 3] } ]
principle = 2
sources = ["VT510 RM, ED: quote"]
[case.expect]
screen = ["", "   bb", "ccccc"]
cursor = [1, 2]
cells = [ { row = 0, col = 0, text = "X", attrs = ["double-underline"] } ]
"#;

    fn err_message(r: Result<Vec<SpecCase>, Error>) -> String {
        match r {
            Err(Error::Spec { message, .. }) => message,
            other => panic!("expected Error::Spec, got {other:?}"),
        }
    }

    #[test]
    fn unescape_handles_every_escape() {
        assert_eq!(
            unescape(r"a\e[1J\r\n\t\\\x7f").unwrap(),
            b"a\x1b[1J\r\n\t\\\x7f".to_vec()
        );
    }

    #[test]
    fn unknown_escape_is_an_error() {
        assert!(unescape(r"\q").is_err());
        assert!(unescape(r"\x4").is_err());
        assert!(unescape(r"\x+1").is_err());
        assert!(unescape(r"\x-1").is_err());
    }

    #[test]
    fn parses_the_documented_shape() {
        let cases = parse_file("t.toml", DOC).unwrap();
        assert_eq!(cases.len(), 1);
        let c = &cases[0];
        assert_eq!(c.name, "ed1_cursor_row1_clears_row0");
        assert_eq!((c.cols, c.rows, c.principle), (5, 3, 2));
        assert_eq!(
            c.steps[0],
            SpecStep::Bytes(b"aaaaa\r\nbbbbb\r\nccccc\x1b[2;3H\x1b[1J".to_vec())
        );
        assert_eq!(c.steps[1], SpecStep::Resize(4, 3));
        assert_eq!(
            c.expect.screen.as_deref(),
            Some(&[String::new(), "   bb".into(), "ccccc".into()][..])
        );
        assert_eq!(c.expect.cursor, Some((1, 2)));
        assert_eq!(c.expect.cells.len(), 1);
        assert_eq!(
            c.expect.cells[0].attrs.as_deref(),
            Some(&["double-underline".to_string()][..])
        );
        assert_eq!(c.sources.len(), 1);
    }

    #[test]
    fn unknown_field_is_an_error() {
        let doc = DOC.replace("cursor = [1, 2]", "curser = [1, 2]");
        assert!(matches!(
            parse_file("t.toml", &doc),
            Err(Error::Spec { .. })
        ));
    }

    #[test]
    fn case_without_expectations_is_an_error() {
        let doc = r#"
[[case]]
name = "n"
covers = ["c"]
size = [5, 3]
steps = []
principle = 1
sources = ["s"]
[case.expect]
"#;
        assert!(err_message(parse_file("t.toml", doc)).contains("\"n\""));
    }

    #[test]
    fn screen_line_count_must_match_rows() {
        let doc = DOC.replace(
            r#"screen = ["", "   bb", "ccccc"]"#,
            r#"screen = ["", "   bb"]"#,
        );
        assert!(err_message(parse_file("t.toml", &doc)).contains("screen"));
    }

    #[test]
    fn principle_sources_and_covers_are_required() {
        for (from, to, word) in [
            ("principle = 2", "principle = 0", "principle"),
            ("principle = 2", "principle = 6", "principle"),
            (
                r#"sources = ["VT510 RM, ED: quote"]"#,
                "sources = []",
                "sources",
            ),
            (r#"covers = ["`CSI 1 J`"]"#, "covers = []", "covers"),
        ] {
            let doc = DOC.replace(from, to);
            assert!(
                err_message(parse_file("t.toml", &doc)).contains(word),
                "{to}"
            );
        }
    }

    #[test]
    fn bad_attr_and_out_of_range_positions_are_errors() {
        for (from, to) in [
            (r#"attrs = ["double-underline"]"#, r#"attrs = ["blink"]"#),
            ("row = 0, col = 0", "row = 3, col = 0"),
            ("cursor = [1, 2]", "cursor = [1, 5]"),
        ] {
            let doc = DOC.replace(from, to);
            assert!(
                matches!(parse_file("t.toml", &doc), Err(Error::Spec { .. })),
                "{to}"
            );
        }
    }

    #[test]
    fn expectations_are_validated_against_the_final_size() {
        // 5x3 resized to 4x2: a 2-line screen and a cursor inside 2x4 are valid.
        let doc = DOC.replace("resize = [4, 3]", "resize = [4, 2]").replace(
            r#"screen = ["", "   bb", "ccccc"]"#,
            r#"screen = ["", "   bb"]"#,
        );
        let cases = parse_file("t.toml", &doc).unwrap();
        assert_eq!(cases[0].final_size(), (4, 2));
        // Row 2 and column 4 exist initially but not after the resize.
        for (from, to) in [
            ("cursor = [1, 2]", "cursor = [2, 0]"),
            ("cursor = [1, 2]", "cursor = [0, 4]"),
            ("row = 0, col = 0", "row = 2, col = 0"),
        ] {
            let bad = doc.replace(from, to);
            assert!(
                matches!(parse_file("t.toml", &bad), Err(Error::Spec { .. })),
                "{to}"
            );
        }
        // The initial three lines no longer match the final two rows.
        let three = doc.replace(r#"screen = ["", "   bb"]"#, r#"screen = ["", "   bb", ""]"#);
        assert!(err_message(parse_file("t.toml", &three)).contains("screen"));
    }

    #[test]
    fn zero_sized_resize_is_an_error() {
        for to in ["resize = [0, 2]", "resize = [4, 0]"] {
            let doc = DOC.replace("resize = [4, 3]", to);
            assert!(
                err_message(parse_file("t.toml", &doc)).contains("resize"),
                "{to}"
            );
        }
    }

    #[test]
    fn load_dir_sorts_skips_reserved_files_and_rejects_duplicates() {
        let dir = std::env::temp_dir().join(format!("vt-diff-spec-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("b.toml"), DOC.replace("ed1_cursor", "b_ed1")).unwrap();
        std::fs::write(dir.join("a.toml"), DOC.replace("ed1_cursor", "a_ed1")).unwrap();
        std::fs::write(dir.join("known-failures.toml"), "not a case file").unwrap();
        let names: Vec<_> = load_dir(&dir)
            .unwrap()
            .into_iter()
            .map(|c| c.name)
            .collect();
        assert_eq!(names, ["a_ed1_row1_clears_row0", "b_ed1_row1_clears_row0"]);
        std::fs::write(dir.join("c.toml"), DOC.replace("ed1_cursor", "a_ed1")).unwrap();
        assert!(matches!(load_dir(&dir), Err(Error::Spec { .. })));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
