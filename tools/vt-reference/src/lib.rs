//! `vt-reference`: jetty-vt beside two reference engines, `rio-vt` and `alacritty_terminal`. It holds the
//! differential commands (the same bytes into jetty-vt, rio-vt and alacritty, sorting each case by who agrees with whom; every
//! difference between the references in the built-in corpus carries a judged verdict in `verdicts.toml`), the speed and memory gate against rio-vt
//! (design section 7), and the reference engines' known failures on the conformance corpus.
//!
//! The tool is outside the root workspace, with its own lockfile, and is checked by hand with
//! `scripts/check-vt-reference.sh` (ADR-0030). The corpus, the runner and the ratchet are `vt-diff`'s; this crate
//! supplies the reference engines through [`vt_diff::conformance::EngineUnderTest`].
//!
//! This library holds the logic and returns data; `main.rs` is the only place that prints.

pub mod differential;
pub mod engine;
pub mod gate;
pub mod reference;

use std::num::NonZeroUsize;
use std::path::PathBuf;

use differential::DEFAULT_ENGINES;
use reference::EngineKind;

/// The reference engines' known failures on `vt-diff`'s conformance corpus.
pub const KNOWN_FAILURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/known-failures.toml");

/// Grid size for byte files when `VT_SIZE` is not set.
pub const DEFAULT_FILE_SIZE: (usize, usize) = (120, 40);

/// Why a command failed.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// A byte file could not be read.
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
    /// `/proc/loadavg` could not be read.
    #[error("cannot read /proc/loadavg")]
    ReadLoadAvg(#[source] std::io::Error),
    /// `/proc/loadavg` does not start with three numbers.
    #[error("cannot parse /proc/loadavg: {0:?}")]
    LoadAvg(String),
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
pub const USAGE: &str = "usage: vt-reference diff [--engines LIST] [FILE..] | fuzz [--engines LIST] [SEED [N]] | dump [--engines LIST] CASE | conformance | bench | mem <alacritty|rio|jetty-vt> | gate [ROUNDS]
LIST is a comma-separated choice of at least two of jetty-vt, rio and alacritty (default jetty-vt,rio,alacritty).";

/// A parsed command line.
#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    /// Differential test over the built-in corpus and these byte files.
    Diff {
        /// The engines to run.
        engines: Vec<EngineKind>,
        /// Byte files to run beside the corpus.
        files: Vec<PathBuf>,
    },
    /// Differential test over `n` random streams from `seed`.
    Fuzz {
        /// The engines to run.
        engines: Vec<EngineKind>,
        /// Generator seed.
        seed: u64,
        /// Number of streams.
        n: usize,
    },
    /// The engines' snapshots of one built-in case.
    Dump {
        /// The engines to run.
        engines: Vec<EngineKind>,
        /// The case's name.
        case: String,
    },
    /// Runs the conformance corpus on all three engines.
    Conformance,
    /// Parse throughput of every engine.
    Bench,
    /// Memory of one engine.
    Mem(EngineKind),
    /// The speed and memory gate (design section 7), `rounds` interleaved rounds per payload.
    Gate {
        /// Rounds per payload, at least [`gate::MIN_ROUNDS`].
        rounds: NonZeroUsize,
    },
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
    let differential = matches!(name.as_str(), "diff" | "fuzz" | "dump");
    let (engines, rest) = if differential {
        take_engines(rest)?
    } else {
        (DEFAULT_ENGINES.to_vec(), rest.to_vec())
    };
    let rest = rest.as_slice();
    match (name.as_str(), rest) {
        ("diff", files) => Ok(Command::Diff {
            engines,
            files: files.iter().map(PathBuf::from).collect(),
        }),
        ("fuzz", [] | [_] | [_, _]) => Ok(Command::Fuzz {
            engines,
            seed: number("SEED", rest.first(), 1)?,
            n: number("N", rest.get(1), 1000)?,
        }),
        ("dump", [case]) => Ok(Command::Dump {
            engines,
            case: case.clone(),
        }),
        ("conformance", []) => Ok(Command::Conformance),
        ("bench", []) => Ok(Command::Bench),
        ("mem", [engine]) => engine_kind(engine).map(Command::Mem),
        ("gate", [] | [_]) => rounds(rest.first()).map(|rounds| Command::Gate { rounds }),
        ("fuzz" | "dump" | "conformance" | "bench" | "mem" | "gate", _) => {
            Err(usage("wrong number of arguments"))
        }
        (other, _) => Err(Error::Usage(format!("unknown subcommand {other:?}"))),
    }
}

/// Takes `--engines LIST` or `--engines=LIST` out of the arguments; the default engines when absent.
fn take_engines(args: &[String]) -> Result<(Vec<EngineKind>, Vec<String>), Error> {
    let bad = |value: &str| Error::BadArgument {
        name: "--engines",
        value: value.to_owned(),
        expected: "two or three different names from jetty-vt, rio, alacritty, comma-separated",
    };
    let mut list = None;
    let mut rest = Vec::new();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let value = if arg == "--engines" {
            Some(args.next().ok_or_else(|| bad(""))?.as_str())
        } else {
            arg.strip_prefix("--engines=")
        };
        match value {
            Some(v) if list.is_none() => list = Some(v),
            Some(v) => return Err(bad(v)),
            None => rest.push(arg.clone()),
        }
    }
    let Some(list) = list else {
        return Ok((DEFAULT_ENGINES.to_vec(), rest));
    };
    let mut engines = Vec::new();
    for name in list.split(',') {
        let kind = engine_kind(name).map_err(|_| bad(list))?;
        if engines.contains(&kind) {
            return Err(bad(list));
        }
        engines.push(kind);
    }
    if engines.len() < 2 {
        return Err(bad(list));
    }
    Ok((engines, rest))
}

fn engine_kind(name: &str) -> Result<EngineKind, Error> {
    EngineKind::ALL
        .into_iter()
        .find(|kind| kind.name() == name)
        .ok_or_else(|| Error::BadArgument {
            name: "engine",
            value: name.to_string(),
            expected: "alacritty, rio or jetty-vt",
        })
}

fn rounds(text: Option<&String>) -> Result<NonZeroUsize, Error> {
    let default = NonZeroUsize::new(gate::DEFAULT_ROUNDS);
    let parsed = match text {
        None => default,
        Some(t) => t
            .parse()
            .ok()
            .filter(|n: &usize| *n >= gate::MIN_ROUNDS)
            .and_then(NonZeroUsize::new),
    };
    parsed.ok_or_else(|| Error::BadArgument {
        name: "ROUNDS",
        value: text.cloned().unwrap_or_default(),
        expected: "an integer of at least 3",
    })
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

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(line: &str) -> Result<Command, Error> {
        let args: Vec<String> = line.split_whitespace().map(String::from).collect();
        parse_command(&args)
    }

    #[test]
    fn good_command_lines_parse() {
        let all = DEFAULT_ENGINES.to_vec();
        assert_eq!(
            parse("fuzz").unwrap(),
            Command::Fuzz {
                engines: all.clone(),
                seed: 1,
                n: 1000
            }
        );
        assert_eq!(
            parse("fuzz 7 50").unwrap(),
            Command::Fuzz {
                engines: all.clone(),
                seed: 7,
                n: 50
            }
        );
        assert_eq!(
            parse("fuzz --engines rio,jetty-vt 7").unwrap(),
            Command::Fuzz {
                engines: vec![EngineKind::Rio, EngineKind::JettyVt],
                seed: 7,
                n: 1000
            }
        );
        assert_eq!(
            parse("dump a --engines=alacritty,rio").unwrap(),
            Command::Dump {
                engines: vec![EngineKind::Alacritty, EngineKind::Rio],
                case: "a".into()
            }
        );
        assert_eq!(parse("mem rio").unwrap(), Command::Mem(EngineKind::Rio));
        assert_eq!(
            parse("mem alacritty").unwrap(),
            Command::Mem(EngineKind::Alacritty)
        );
        assert_eq!(
            parse("mem jetty-vt").unwrap(),
            Command::Mem(EngineKind::JettyVt)
        );
        assert_eq!(parse("bench").unwrap(), Command::Bench);
        assert_eq!(
            parse("gate").unwrap(),
            Command::Gate {
                rounds: NonZeroUsize::new(5).unwrap()
            }
        );
        assert_eq!(
            parse("gate 7").unwrap(),
            Command::Gate {
                rounds: NonZeroUsize::new(7).unwrap()
            }
        );
        assert_eq!(parse("conformance").unwrap(), Command::Conformance);
        assert_eq!(
            parse("dump a").unwrap(),
            Command::Dump {
                engines: all.clone(),
                case: "a".into()
            }
        );
        assert_eq!(
            parse("diff x y").unwrap(),
            Command::Diff {
                engines: all,
                files: vec!["x".into(), "y".into()]
            }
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
            "mem jetty",
            "mem jetty-vt x",
            "dump",
            "gate 2",
            "gate x",
            "gate 5 6",
            "bench now",
            "conformance x",
            "fingerprint rio",
            "uncovered",
            "diff --engines",
            "diff --engines rio",
            "diff --engines rio,rio",
            "diff --engines rio,nope",
            "diff --engines rio,jetty-vt --engines rio,alacritty",
            "conformance --engines rio,alacritty",
        ] {
            assert!(parse(line).is_err(), "{line:?} was accepted");
        }
    }
}
