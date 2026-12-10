//! `vt-reference diff [--engines LIST] [FILE..] | fuzz [--engines LIST] [SEED [N]] | dump [--engines LIST] CASE | conformance | bench | mem <alacritty|rio|jetty-vt> | gate [ROUNDS]`
//!
//! - `diff [--engines LIST] [FILE..]`  differential test over the built-in corpus and the given byte files
//!   (`VT_SIZE=COLSxROWS` sets the file grid, default 120x40)
//! - `fuzz [--engines LIST] [SEED [N]]`  differential test over N random escape-sequence streams (defaults 1, 1000)
//! - `dump [--engines LIST] CASE`  the engines' snapshots for one built-in case (a name from the corpus, not a file)
//!
//! LIST names the engines to run: two or three of `jetty-vt`, `rio`, `alacritty`, comma-separated (default all three).
//! A case is sorted as all agree (no line), jetty-vt differing from references that agree (a lead, listed first), or the
//! references differing. With one reference there is no "references agree" to test, so any difference is a lead; with no
//! jetty-vt there are no leads. A panic in an engine is a finding. A difference is a lead to judge, not a verdict.
//! - `conformance`        runs the conformance corpus on all three engines
//! - `bench`              parse throughput on the Plan B payloads, every engine
//! - `mem <alacritty|rio|jetty-vt>` RSS after 200,000 lines into 10,000 lines of scrollback at 103x28
//! - `gate [ROUNDS]`      design section 7's speed and memory gate: PASS (exit 0), NOT MEASURED (2) or FAIL (3)
//!
//! Run from the repo root with `cargo run --release --manifest-path tools/vt-reference/Cargo.toml -- <command>`.

use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Result, bail};
use vt_diff::measure;
use vt_reference::Command;
use vt_reference::differential::{self, Class};
use vt_reference::gate::{self, Build, GateInput, Machine};
use vt_reference::reference::{self, EngineKind};

fn main() -> Result<ExitCode> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match vt_reference::parse_command(&args)? {
        Command::Diff { engines, files } => diff(&engines, &files)?,
        Command::Fuzz { engines, seed, n } => fuzz(&engines, seed, n),
        Command::Dump { engines, case } => print!("{}", differential::dump(&case, &engines)?),
        Command::Conformance => conformance()?,
        Command::Bench => bench(),
        Command::Mem(kind) => mem(kind)?,
        Command::Gate { rounds } => return gate(rounds),
    }
    Ok(ExitCode::SUCCESS)
}

fn diff(engines: &[EngineKind], files: &[PathBuf]) -> Result<()> {
    let size = std::env::var("VT_SIZE")
        .ok()
        .map(|v| vt_reference::parse_size(&v))
        .transpose()?;
    let results = vt_reference::differential::run_files(engines, files, size)?;
    print!(
        "{}",
        vt_reference::differential::render(&results, &differential::names(engines))
    );
    Ok(())
}

fn fuzz(engines: &[EngineKind], seed: u64, n: usize) {
    let report = differential::fuzz(engines, seed, n);
    for (class, example) in &report.examples {
        let label = if *class == Class::Lead {
            "LEAD"
        } else {
            "REFS"
        };
        println!("{label}  {example}");
    }
    let count = |class| report.counts.get(&class).copied().unwrap_or(0);
    println!(
        "streams: {n}, all agree: {}, jetty-vt differs from agreeing references: {}, references differ: {} (engines: {})",
        count(Class::Agree),
        count(Class::Lead),
        count(Class::ReferencesDiffer),
        differential::names(engines).join(", ")
    );
    for ((class, kind), count) in &report.kinds {
        let label = if *class == Class::Lead {
            "lead"
        } else {
            "references differ"
        };
        println!("  {label}, first difference in {kind}: {count}");
    }
}

fn bench() {
    println!("case                  alacritty MiB/s   rio MiB/s   jetty-vt MiB/s   jetty-vt/rio");
    for row in measure::bench(&reference::boxed(&EngineKind::ALL)) {
        println!(
            "{:<22}{:>15.1}{:>12.1}{:>17.1}{:>15.2}",
            row.name,
            row.rate("alacritty"),
            row.rate("rio"),
            row.rate("jetty-vt"),
            row.rate("jetty-vt") / row.rate("rio")
        );
    }
}

fn mem(kind: EngineKind) -> Result<()> {
    let report = measure::mem(&kind)?;
    println!("{}", measure::format_mem_line(kind.name(), &report));
    Ok(())
}

fn gate(rounds: NonZeroUsize) -> Result<ExitCode> {
    let build = Build::current();
    let before = Machine::read()?;
    let (mut aa, mut ab, mut rio_kib, mut jetty_kib) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    if build == Build::Release {
        aa = measure::bench_ab(&EngineKind::Rio, &EngineKind::Rio, rounds);
        ab = measure::bench_ab(&EngineKind::Rio, &EngineKind::JettyVt, rounds);
        for run in 0..gate::MEM_RUNS {
            let order = if run % 2 == 0 {
                [EngineKind::Rio, EngineKind::JettyVt]
            } else {
                [EngineKind::JettyVt, EngineKind::Rio]
            };
            for kind in order {
                let kib = mem_in_child(kind)?;
                match kind {
                    EngineKind::Rio => rio_kib.push(kib),
                    _ => jetty_kib.push(kib),
                }
            }
        }
    }
    let input = GateInput {
        build,
        rounds,
        before,
        after: Machine::read()?,
        aa,
        ab,
        rio_kib,
        jetty_kib,
    };
    let verdict = gate::decide(&input);
    println!("{}", gate::report(&input, &verdict));
    Ok(ExitCode::from(verdict.exit_code()))
}

/// Runs `vt-reference mem <engine>` in a fresh process, so the engine's memory is not mixed with the gate's own.
fn mem_in_child(kind: EngineKind) -> Result<u64> {
    let output = std::process::Command::new(std::env::current_exe()?)
        .args(["mem", kind.name()])
        .output()?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    if !output.status.success() {
        bail!("`mem {}` failed ({}): {stdout}", kind.name(), output.status);
    }
    match measure::parse_mem_line(stdout.trim_end(), kind.name()) {
        Some(kib) => Ok(kib),
        None => bail!(
            "`mem {}` printed an unexpected line: {stdout:?}",
            kind.name()
        ),
    }
}

fn conformance() -> Result<()> {
    let cases = vt_diff::spec::load_dir(Path::new(vt_diff::CORPUS_DIR))?;
    let results = vt_diff::conformance::run(&cases, &reference::boxed(&EngineKind::ALL));
    for r in &results {
        if r.failures.is_empty() {
            println!("PASS  {}", r.name);
        } else {
            let engines: Vec<&str> = r.failures.iter().map(|(e, _)| e.as_str()).collect();
            println!("FAIL  {}  ({})", r.name, engines.join(", "));
            for (engine, mismatches) in &r.failures {
                for m in mismatches {
                    println!("        {engine}: {m}");
                }
            }
        }
    }
    let passing = |engine: EngineKind| results.iter().filter(|r| r.passes(engine.name())).count();
    let unsupported = |engine: EngineKind| {
        results
            .iter()
            .filter(|r| r.unsupported.iter().any(|(e, _)| e == engine.name()))
            .count()
    };
    println!(
        "cases: {}, passing on jetty-vt: {}, rio: {} ({} not supported), alacritty: {} ({} not supported)",
        results.len(),
        passing(EngineKind::JettyVt),
        passing(EngineKind::Rio),
        unsupported(EngineKind::Rio),
        passing(EngineKind::Alacritty),
        unsupported(EngineKind::Alacritty),
    );
    Ok(())
}
