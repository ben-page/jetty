//! `vt-diff`: the test bench for Jetty's VT engine, `jetty-vt`. It is a conformance runner (the spec corpus in
//! `corpus/`, whose expectations come from primary sources, run on jetty-vt, with a coverage ratchet over the v1
//! inventory rows and a ratchet over jetty-vt's known failures), and the speed, memory and fingerprint measurements of
//! the engine. Engines reach the runner and the measurements through [`conformance::EngineUnderTest`]; the reference
//! engines (rio-vt, alacritty) and the differential commands live in `tools/vt-reference`, outside the workspace
//! (ADR-0031).
//!
//! `fuzz` feeds jetty-vt random and malformed streams and checks the properties that need no second engine; the
//! differential against the reference engines is `tools/vt-reference`'s.
//!
//! This library holds the logic and returns data; `main.rs` is the only place that prints.

pub mod conformance;
pub mod corpus;
pub mod engine;
pub mod fuzz;
pub mod inventory;
pub mod measure;
pub mod spec;

use std::path::PathBuf;

pub use corpus::{Case, Step};

/// Scrollback lines every engine keeps unless a case sets its own.
pub const SCROLLBACK: usize = 10_000;

/// The conformance corpus directory of this checkout (a dev tool, run from the repo).
pub const CORPUS_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/corpus");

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
}

/// The command line synopsis.
pub const USAGE: &str =
    "usage: vt-diff conformance | uncovered | bench | mem | fingerprint | fuzz [SEED [N]]";

/// A parsed command line.
#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    /// Runs the conformance corpus on jetty-vt.
    Conformance,
    /// Lists the v1 inventory rows no case covers.
    Uncovered,
    /// jetty-vt's parse throughput.
    Bench,
    /// jetty-vt's memory.
    Mem,
    /// A hash of jetty-vt's snapshot after each Plan B payload.
    Fingerprint,
    /// Feeds jetty-vt `n` random and `n` malformed streams from `seed` and checks the properties of [`fuzz`].
    Fuzz {
        /// The first seed.
        seed: u64,
        /// How many seeds.
        n: usize,
    },
}

/// Seed and count `fuzz` uses when the command line gives none.
const FUZZ_DEFAULTS: (u64, usize) = (1, 1000);

/// Parses the arguments after the program name.
///
/// # Errors
/// [`Error::Usage`] for a missing or unknown subcommand, or for any argument after it.
pub fn parse_command(args: &[String]) -> Result<Command, Error> {
    let usage = |why: &str| Error::Usage(why.to_string());
    let (name, rest) = args
        .split_first()
        .ok_or_else(|| usage("missing subcommand"))?;
    let command = match name.as_str() {
        "conformance" => Command::Conformance,
        "uncovered" => Command::Uncovered,
        "bench" => Command::Bench,
        "mem" => Command::Mem,
        "fingerprint" => Command::Fingerprint,
        "fuzz" if rest.len() <= 2 => {
            let number = |text: &str, what: &str| {
                text.parse::<u64>()
                    .map_err(|_| usage(&format!("{what} must be a non-negative number: {text:?}")))
            };
            let seed = rest
                .first()
                .map_or(Ok(FUZZ_DEFAULTS.0), |t| number(t, "seed"))?;
            let n = match rest.get(1) {
                Some(t) => {
                    usize::try_from(number(t, "count")?).map_err(|_| usage("count is too large"))?
                }
                None => FUZZ_DEFAULTS.1,
            };
            return Ok(Command::Fuzz { seed, n });
        }
        other => return Err(Error::Usage(format!("unknown subcommand {other:?}"))),
    };
    if rest.is_empty() {
        Ok(command)
    } else {
        Err(usage("wrong number of arguments"))
    }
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
        assert_eq!(parse("conformance").unwrap(), Command::Conformance);
        assert_eq!(parse("uncovered").unwrap(), Command::Uncovered);
        assert_eq!(parse("bench").unwrap(), Command::Bench);
        assert_eq!(parse("mem").unwrap(), Command::Mem);
        assert_eq!(parse("fingerprint").unwrap(), Command::Fingerprint);
        assert_eq!(parse("fuzz").unwrap(), Command::Fuzz { seed: 1, n: 1000 });
        assert_eq!(parse("fuzz 7").unwrap(), Command::Fuzz { seed: 7, n: 1000 });
        assert_eq!(
            parse("fuzz 7 50").unwrap(),
            Command::Fuzz { seed: 7, n: 50 }
        );
    }

    #[test]
    fn bad_command_lines_are_errors() {
        for line in [
            "",
            "frobnicate",
            "mem rio",
            "mem jetty-vt",
            "fingerprint alacritty",
            "fingerprint jetty-vt",
            "bench now",
            "conformance x",
            "uncovered x",
            "uncovered x y",
            "diff",
            "fuzz abc",
            "fuzz 1 -5",
            "fuzz 1 2 3",
            "gate",
            "dump a",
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
