//! `vt-diff`: the test bench for Jetty's VT engine. It is a differential harness (the same bytes
//! into `rio-vt` and `alacritty_terminal`, reporting where the two differ; every difference in the
//! built-in corpus carries a judged verdict in `verdicts.toml`) and a conformance runner (the spec
//! corpus in `corpus/`, whose expectations come from primary sources, run on both engines, with a
//! coverage ratchet over the v1 inventory rows).
//!
//! This library holds the logic and returns data; `main.rs` is the only place that prints.

pub mod conformance;
mod corpus;
pub mod inventory;
mod snap;
pub mod spec;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

pub use corpus::{Case, Step};
use snap::{Engine, Snap};

/// Scrollback lines both engines keep.
pub const SCROLLBACK: usize = 10_000;

/// The conformance corpus directory of this checkout (a dev tool, run from the repo).
pub const CORPUS_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/corpus");

/// Grid size for byte files when `VT_SIZE` is not set.
pub const DEFAULT_FILE_SIZE: (usize, usize) = (120, 40);

/// Why a harness command failed.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// A corpus file could not be read.
    #[error("cannot read {}: {source}", path.display())]
    Read {
        /// The file.
        path: PathBuf,
        /// The cause.
        source: std::io::Error,
    },
    /// `VT_SIZE` is not `COLSxROWS`.
    #[error("bad size {0:?}: expected COLSxROWS, for example 120x40")]
    BadSize(String),
    /// No built-in case has this name.
    #[error("no built-in case named {0:?}")]
    UnknownCase(String),
    /// `/proc/self/status` could not be read.
    #[error("cannot read /proc/self/status")]
    ReadRss(#[source] std::io::Error),
    /// `/proc/self/status` has no resident-set size.
    #[error("no VmRSS line in /proc/self/status")]
    NoRss,
    /// The inventory document has a malformed row.
    #[error("inventory: {0}")]
    Inventory(String),
    /// A conformance case file is malformed or a case breaks a rule.
    #[error("{file}: {message}")]
    Spec {
        /// The file name.
        file: String,
        /// What is wrong, naming the case.
        message: String,
    },
    /// The subcommand is missing or unknown, or has the wrong arguments.
    #[error("{0}\n{USAGE}")]
    Usage(String),
    /// An argument has the wrong form.
    #[error("bad {name} {value:?}: expected {expected}")]
    BadArgument {
        /// What the argument is.
        name: &'static str,
        /// What was given.
        value: String,
        /// What was expected.
        expected: &'static str,
    },
}

/// The command line synopsis.
pub const USAGE: &str = "usage: vt-diff diff [FILE..] | fuzz [SEED [N]] | bench | mem <alacritty|rio> | dump CASE | conformance | uncovered";

/// A parsed command line.
#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    /// Differential test over the built-in corpus and these byte files.
    Diff(Vec<PathBuf>),
    /// Differential test over `n` random streams from `seed`.
    Fuzz {
        /// Generator seed.
        seed: u64,
        /// Number of streams.
        n: usize,
    },
    /// Parse throughput of both engines.
    Bench,
    /// Memory of one engine.
    Mem(Which),
    /// Both engines' snapshots of one built-in case.
    Dump(String),
    /// Runs the conformance corpus on both engines.
    Conformance,
    /// Lists the v1 inventory rows no case covers.
    Uncovered,
}

/// Parses the arguments after the program name.
///
/// # Errors
/// [`Error::Usage`] for a missing or unknown subcommand or a wrong argument count;
/// [`Error::BadArgument`] when an argument does not parse.
pub fn parse_command(args: &[String]) -> Result<Command, Error> {
    fn number<T: std::str::FromStr>(
        name: &'static str,
        text: Option<&String>,
        default: T,
    ) -> Result<T, Error> {
        text.map_or(Ok(default), |t| {
            t.parse().map_err(|_| Error::BadArgument {
                name,
                value: t.clone(),
                expected: "a non-negative integer",
            })
        })
    }
    let usage = |why: &str| Error::Usage(why.to_string());
    let (name, rest) = args
        .split_first()
        .ok_or_else(|| usage("missing subcommand"))?;
    match (name.as_str(), rest) {
        ("diff", files) => Ok(Command::Diff(files.iter().map(PathBuf::from).collect())),
        ("fuzz", [] | [_] | [_, _]) => Ok(Command::Fuzz {
            seed: number("SEED", rest.first(), 1)?,
            n: number("N", rest.get(1), 1000)?,
        }),
        ("bench", []) => Ok(Command::Bench),
        ("mem", [engine]) => match engine.as_str() {
            "alacritty" => Ok(Command::Mem(Which::Alacritty)),
            "rio" => Ok(Command::Mem(Which::Rio)),
            _ => Err(Error::BadArgument {
                name: "engine",
                value: engine.clone(),
                expected: "alacritty or rio",
            }),
        },
        ("conformance", []) => Ok(Command::Conformance),
        ("uncovered", []) => Ok(Command::Uncovered),
        ("dump", [case]) => Ok(Command::Dump(case.clone())),
        ("fuzz" | "bench" | "mem" | "dump" | "conformance" | "uncovered", _) => {
            Err(usage("wrong number of arguments"))
        }
        (other, _) => Err(Error::Usage(format!("unknown subcommand {other:?}"))),
    }
}

/// Parses `COLSxROWS`.
///
/// # Errors
/// [`Error::BadSize`] when the text is not two numbers joined by `x`.
pub fn parse_size(text: &str) -> Result<(usize, usize), Error> {
    let bad = || Error::BadSize(text.to_string());
    let (cols, rows) = text.split_once('x').ok_or_else(bad)?;
    Ok((
        cols.parse().map_err(|_| bad())?,
        rows.parse().map_err(|_| bad())?,
    ))
}

/// Both engines must be shareable behind a lock across threads (Jetty's reader, session and router).
#[allow(dead_code)]
fn send_check() {
    fn is_send<T: Send>() {}
    is_send::<alacritty_terminal::Term<alacritty_terminal::event::VoidListener>>();
    is_send::<rio_vt::crosswords::Crosswords<rio_vt::event::VoidListener>>();
}

/// Runs a case through both engines and returns them with the case's steps applied.
fn run_both(case: &Case) -> (snap::Alacritty, snap::Rio) {
    let mut a = snap::Alacritty::new(case.cols, case.rows, SCROLLBACK);
    let mut r = snap::Rio::new(case.cols, case.rows, SCROLLBACK);
    for step in &case.steps {
        match step {
            Step::Bytes(b) => {
                a.feed(b);
                r.feed(b);
            }
            Step::Resize(c, l) => {
                a.resize(*c, *l);
                r.resize(*c, *l);
            }
        }
    }
    (a, r)
}

/// Runs one case through both engines; returns the differences (empty when equal).
#[must_use]
pub fn compare(case: &Case) -> Vec<String> {
    let (a, r) = run_both(case);
    Snap::diff(&a.snap(), &r.snap())
}

/// Runs the built-in corpus; each case name with its difference lines (empty: the engines agree).
/// Sorted by case name.
#[must_use]
pub fn run_corpus() -> Vec<(String, Vec<String>)> {
    let mut out: Vec<_> = corpus::builtin()
        .iter()
        .map(|c| (c.name.clone(), compare(c)))
        .collect();
    out.sort_by(|x, y| x.0.cmp(&y.0));
    out
}

/// Runs the built-in corpus plus byte files; `size` overrides the grid for the files.
///
/// # Errors
/// [`Error::Read`] when a file cannot be read.
pub fn run_files(
    files: &[PathBuf],
    size: Option<(usize, usize)>,
) -> Result<Vec<(String, Vec<String>)>, Error> {
    let (cols, rows) = size.unwrap_or(DEFAULT_FILE_SIZE);
    let mut out = run_corpus();
    for f in files {
        let bytes = std::fs::read(f).map_err(|source| Error::Read {
            path: f.clone(),
            source,
        })?;
        let case = Case::bytes(f.display().to_string(), cols, rows, bytes);
        out.push((case.name.clone(), compare(&case)));
    }
    Ok(out)
}

/// The result of a fuzz run.
#[derive(Debug, Default)]
pub struct FuzzReport {
    /// Streams run.
    pub streams: usize,
    /// Streams on which the engines differ.
    pub different: usize,
    /// Count of streams by the kind of their first difference.
    pub kinds: BTreeMap<String, usize>,
    /// Minimal reproducers: the first three of each kind.
    pub examples: Vec<String>,
}

/// Differential test over `n` random escape-sequence streams from `seed`.
#[must_use]
pub fn fuzz(seed: u64, n: usize) -> FuzzReport {
    let mut report = FuzzReport {
        streams: n,
        ..FuzzReport::default()
    };
    for i in 0..n {
        let case = corpus::random(seed.wrapping_add(i as u64));
        let d = compare(&case);
        let Some(first) = d.first() else { continue };
        report.different += 1;
        let count = report.kinds.entry(kind_of(first)).or_default();
        *count += 1;
        if *count <= 3 {
            let min = shrink(case);
            let first = compare(&min).into_iter().next().unwrap_or_default();
            report.examples.push(format!(
                "{}  first: {first}\n      minimal ({}x{}): {}",
                min.name,
                min.cols,
                min.rows,
                show(&min)
            ));
        }
    }
    report
}

fn kind_of(difference: &str) -> String {
    difference.split(':').next().unwrap_or("").to_string()
}

/// Greedily drops steps while the first difference keeps its kind.
fn shrink(mut case: Case) -> Case {
    let kind = |c: &Case| compare(c).first().map(|d| kind_of(d));
    let want = kind(&case);
    let mut i = 0;
    while i < case.steps.len() {
        let mut trial = Case {
            name: case.name.clone(),
            cols: case.cols,
            rows: case.rows,
            steps: case.steps.clone(),
        };
        trial.steps.remove(i);
        if kind(&trial) == want {
            case = trial;
        } else {
            i += 1;
        }
    }
    case
}

fn show(case: &Case) -> String {
    case.steps
        .iter()
        .map(|s| match s {
            Step::Bytes(b) => String::from_utf8_lossy(b)
                .escape_debug()
                .to_string()
                .replace("\\u{1b}", "ESC"),
            Step::Resize(c, l) => format!(" <resize {c}x{l}> "),
        })
        .collect()
}

/// One row of the parse-throughput table.
#[derive(Debug)]
pub struct BenchRow {
    /// Payload name.
    pub name: &'static str,
    /// `alacritty_terminal`, MiB/s.
    pub alacritty: f64,
    /// `rio-vt`, MiB/s.
    pub rio: f64,
}

/// Parse throughput on the Plan B payloads, both engines (best of seven rounds).
#[must_use]
#[allow(clippy::cast_precision_loss)] // payload sizes are far below 2^52
pub fn bench() -> Vec<BenchRow> {
    const ROUNDS: usize = 7;
    let mut rows = Vec::new();
    for (name, payload) in corpus::bench_payloads(103, 28) {
        let mib = payload.len() as f64 / (1024.0 * 1024.0);
        let mut a = snap::Alacritty::new(103, 28, SCROLLBACK);
        let mut r = snap::Rio::new(103, 28, SCROLLBACK);
        // Warm both: fills scrollback so every round measures the steady state.
        a.feed(&payload);
        r.feed(&payload);
        let best = |engine: &mut dyn Engine| {
            let mut best = f64::MAX;
            for _ in 0..ROUNDS {
                let t = Instant::now();
                engine.feed(&payload);
                best = best.min(t.elapsed().as_secs_f64());
            }
            best
        };
        let ta = best(&mut a);
        let tr = best(&mut r);
        rows.push(BenchRow {
            name,
            alacritty: mib / ta,
            rio: mib / tr,
        });
    }
    rows
}

/// Which engine `mem` measures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Which {
    /// `alacritty_terminal`.
    Alacritty,
    /// `rio-vt`.
    Rio,
}

/// Resident-set growth after 200,000 lines into 10,000 lines of scrollback at 103x28.
#[derive(Debug)]
pub struct MemReport {
    /// RSS before the engine exists, KiB.
    pub before: u64,
    /// RSS after the lines were fed, KiB.
    pub after: u64,
}

/// Measures one engine's memory.
///
/// # Errors
/// [`Error::ReadRss`] or [`Error::NoRss`] when the resident set size cannot be read.
pub fn mem(which: Which) -> Result<MemReport, Error> {
    let mut payload = Vec::new();
    for i in 1..=200_000u32 {
        payload.extend_from_slice(format!("{i}\r\n").as_bytes());
    }
    let before = rss_kib()?;
    let held: Box<dyn std::any::Any> = match which {
        Which::Rio => {
            let mut r = snap::Rio::new(103, 28, SCROLLBACK);
            r.feed(&payload);
            Box::new(r)
        }
        Which::Alacritty => {
            let mut a = snap::Alacritty::new(103, 28, SCROLLBACK);
            a.feed(&payload);
            Box::new(a)
        }
    };
    let after = rss_kib()?;
    std::hint::black_box(held);
    Ok(MemReport { before, after })
}

fn rss_kib() -> Result<u64, Error> {
    let status = std::fs::read_to_string(Path::new("/proc/self/status")).map_err(Error::ReadRss)?;
    status
        .lines()
        .find(|l| l.starts_with("VmRSS:"))
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|v| v.parse().ok())
        .ok_or(Error::NoRss)
}

#[allow(clippy::cast_possible_wrap)] // line counts are far below i64::MAX
/// Both engines' full snapshots for one built-in case, as text.
///
/// # Errors
/// [`Error::UnknownCase`] when no built-in case has this name.
pub fn dump(name: &str) -> Result<String, Error> {
    use std::fmt::Write as _;
    let case = corpus::builtin()
        .into_iter()
        .find(|c| c.name == name)
        .ok_or_else(|| Error::UnknownCase(name.to_string()))?;
    let (a, r) = run_both(&case);
    let mut out = String::new();
    for (label, s) in [("alacritty", a.snap()), ("rio", r.snap())] {
        let _ = writeln!(out, "{label}: history {} cursor {:?}", s.history, s.cursor);
        for (i, l) in s.lines.iter().enumerate() {
            let t: String = l.iter().map(|c| c.text.as_str()).collect();
            let wraps = l.last().is_some_and(|c| c.attrs & snap::attr::WRAP != 0);
            let _ = writeln!(
                out,
                "  {:>3} |{t}|{}",
                i as i64 - s.history as i64,
                if wraps { " (wraps)" } else { "" }
            );
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(line: &str) -> Result<Command, Error> {
        let args: Vec<String> = line.split_whitespace().map(String::from).collect();
        parse_command(&args)
    }

    #[test]
    fn good_command_lines_parse() {
        assert_eq!(parse("fuzz").unwrap(), Command::Fuzz { seed: 1, n: 1000 });
        assert_eq!(
            parse("fuzz 7 50").unwrap(),
            Command::Fuzz { seed: 7, n: 50 }
        );
        assert_eq!(parse("mem rio").unwrap(), Command::Mem(Which::Rio));
        assert_eq!(
            parse("mem alacritty").unwrap(),
            Command::Mem(Which::Alacritty)
        );
        assert_eq!(parse("bench").unwrap(), Command::Bench);
        assert_eq!(parse("conformance").unwrap(), Command::Conformance);
        assert_eq!(parse("uncovered").unwrap(), Command::Uncovered);
        assert_eq!(parse("dump a").unwrap(), Command::Dump("a".into()));
        assert_eq!(
            parse("diff x y").unwrap(),
            Command::Diff(vec!["x".into(), "y".into()])
        );
    }

    #[test]
    fn bad_command_lines_are_errors() {
        for line in [
            "",
            "frobnicate",
            "fuzz abc",
            "fuzz 1 -5",
            "fuzz 1 2 3",
            "mem",
            "mem rio2",
            "mem alacrity",
            "dump",
            "bench now",
            "conformance x",
            "uncovered x",
            "uncovered x y",
        ] {
            assert!(parse(line).is_err(), "{line:?} was accepted");
        }
    }

    #[test]
    fn rss_io_error_keeps_its_source() {
        let e = Error::ReadRss(std::io::Error::other("boom"));
        assert!(std::error::Error::source(&e).is_some());
    }
}
