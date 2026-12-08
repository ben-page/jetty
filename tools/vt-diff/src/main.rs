//! `vt-diff diff [FILE..] | fuzz [SEED [N]] | bench | mem <alacritty|rio> | dump CASE | conformance | uncovered`
//!
//! - `diff [FILE..]`       differential test over the built-in corpus and the given byte files
//!   (`VT_SIZE=COLSxROWS` sets the file grid, default 120x40)
//! - `fuzz [SEED [N]]`     differential test over N random escape-sequence streams (defaults 1, 1000)
//! - `bench`               parse throughput on the Plan B payloads, both engines
//! - `mem <alacritty|rio>` RSS after 200,000 lines into 10,000 lines of scrollback at 103x28
//! - `conformance`        runs the conformance corpus on all three engines
//! - `uncovered`          v1 inventory rows no case covers, one per line
//! - `dump CASE`           both engines' snapshots for one built-in case (a name from the corpus, not a file)

use std::path::{Path, PathBuf};

use anyhow::Result;
use vt_diff::conformance::EngineKind;
use vt_diff::{Command, Which};

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match vt_diff::parse_command(&args)? {
        Command::Diff(files) => diff(&files)?,
        Command::Bench => bench(),
        Command::Dump(case) => print!("{}", vt_diff::dump(&case)?),
        Command::Mem(which) => mem(which)?,
        Command::Conformance => conformance()?,
        Command::Uncovered => {
            for key in vt_diff::conformance::uncovered_in(Path::new(vt_diff::CORPUS_DIR))? {
                println!("{key}");
            }
        }
        Command::Fuzz { seed, n } => fuzz(seed, n),
    }
    Ok(())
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
    println!("case                  alacritty MiB/s   rio MiB/s   rio/alacritty");
    for row in vt_diff::bench() {
        println!(
            "{:<22}{:>15.1}{:>12.1}{:>16.2}",
            row.name,
            row.alacritty,
            row.rio,
            row.rio / row.alacritty
        );
    }
}

fn mem(which: Which) -> Result<()> {
    let engine = match which {
        Which::Rio => "rio",
        Which::Alacritty => "alacritty",
    };
    let m = vt_diff::mem(which)?;
    println!(
        "{engine}: rss before {} KiB, after {} KiB, engine ~{} KiB",
        m.before,
        m.after,
        m.after.saturating_sub(m.before)
    );
    Ok(())
}

fn conformance() -> Result<()> {
    let cases = vt_diff::spec::load_dir(Path::new(vt_diff::CORPUS_DIR))?;
    let results = vt_diff::conformance::run(&cases);
    for r in &results {
        if r.failures.is_empty() {
            println!("PASS  {}", r.name);
        } else {
            let engines: Vec<&str> = r.failures.iter().map(|(e, _)| e.name()).collect();
            println!("FAIL  {}  ({})", r.name, engines.join(", "));
            for (engine, mismatches) in &r.failures {
                for m in mismatches {
                    println!("        {}: {m}", engine.name());
                }
            }
        }
    }
    let passing = |engine: EngineKind| results.iter().filter(|r| r.passes(engine)).count();
    let unsupported = |engine: EngineKind| {
        results
            .iter()
            .filter(|r| r.unsupported.iter().any(|(e, _)| *e == engine))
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
