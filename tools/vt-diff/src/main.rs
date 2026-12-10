//! `vt-diff diff [FILE..] | fuzz [SEED [N]] | bench | mem <alacritty|rio|jetty-vt> | fingerprint <alacritty|rio|jetty-vt> | gate [ROUNDS] | dump CASE | conformance | uncovered`
//!
//! - `diff [FILE..]`       differential test over the built-in corpus and the given byte files
//!   (`VT_SIZE=COLSxROWS` sets the file grid, default 120x40)
//! - `fuzz [SEED [N]]`     differential test over N random escape-sequence streams (defaults 1, 1000)
//! - `bench`               parse throughput on the Plan B payloads, every engine
//! - `mem <alacritty|rio|jetty-vt>` RSS after 200,000 lines into 10,000 lines of scrollback at 103x28
//! - `fingerprint <alacritty|rio|jetty-vt>` a hash of the engine's snapshot after each payload, one per line
//! - `gate [ROUNDS]`       design section 7's speed and memory gate: PASS (exit 0), NOT MEASURED (2) or FAIL (3)
//! - `conformance`        runs the conformance corpus on all three engines
//! - `uncovered`          v1 inventory rows no case covers, one per line
//! - `dump CASE`           both engines' snapshots for one built-in case (a name from the corpus, not a file)

use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Result, bail};
use vt_diff::Command;
use vt_diff::gate::{self, Build, GateInput, Machine};
use vt_diff::measure;
use vt_diff::reference::{self, EngineKind};

fn main() -> Result<ExitCode> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match vt_diff::parse_command(&args)? {
        Command::Diff(files) => diff(&files)?,
        Command::Bench => bench(),
        Command::Dump(case) => print!("{}", vt_diff::dump(&case)?),
        Command::Mem(kind) => mem(kind)?,
        Command::Fingerprint(kind) => {
            for (name, hash) in measure::fingerprints(&kind) {
                println!("{name} {hash:016x}");
            }
        }
        Command::Conformance => conformance()?,
        Command::Uncovered => {
            for key in vt_diff::conformance::uncovered_in(Path::new(vt_diff::CORPUS_DIR))? {
                println!("{key}");
            }
        }
        Command::Fuzz { seed, n } => fuzz(seed, n),
        Command::Gate { rounds } => return gate(rounds),
    }
    Ok(ExitCode::SUCCESS)
}

fn diff(files: &[PathBuf]) -> Result<()> {
    let size = std::env::var("VT_SIZE")
        .ok()
        .map(|v| vt_diff::parse_size(&v))
        .transpose()?;
    let results = vt_diff::run_files(files, size)?;
    let different = results.iter().filter(|(_, d)| !d.is_empty()).count();
    for (name, d) in &results {
        if d.is_empty() {
            println!("same  {name}");
        } else {
            println!("DIFF  {name}  ({} differences)", d.len());
            for line in d.iter().take(6) {
                println!("        {line}");
            }
        }
    }
    println!(
        "cases: {}, same: {}, different: {different}",
        results.len(),
        results.len() - different
    );
    Ok(())
}

fn fuzz(seed: u64, n: usize) {
    let report = vt_diff::fuzz(seed, n);
    for example in &report.examples {
        println!("DIFF  {example}");
    }
    println!(
        "streams: {n}, same: {}, different: {}",
        n - report.different,
        report.different
    );
    for (kind, count) in &report.kinds {
        println!("  first difference in {kind}: {count}");
    }
}

fn bench() {
    println!("case                  alacritty MiB/s   rio MiB/s   jetty-vt MiB/s   jetty-vt/rio");
    for row in vt_diff::measure::bench(&reference::all()) {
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
    let report = vt_diff::measure::mem(&kind)?;
    println!(
        "{}",
        vt_diff::measure::format_mem_line(kind.name(), &report)
    );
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

/// Runs `vt-diff mem <engine>` in a fresh process, so the engine's memory is not mixed with the gate's own.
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
    let results = vt_diff::conformance::run(&cases, &reference::all());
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
