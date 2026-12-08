//! `vt-diff diff [FILE..] | fuzz SEED N | bench | mem <alacritty|rio> | dump CASE`
//!
//! - `diff [FILE..]`       differential test over the built-in corpus and the given byte files
//!   (`VT_SIZE=COLSxROWS` sets the file grid, default 120x40)
//! - `fuzz SEED N`         differential test over N random escape-sequence streams
//! - `bench`               parse throughput on the Plan B payloads, both engines
//! - `mem <alacritty|rio>` RSS after 200,000 lines into 10,000 lines of scrollback at 103x28
//! - `dump CASE`           both engines' snapshots for one built-in case

use std::path::PathBuf;

use anyhow::Result;
use vt_diff::Which;

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("diff") => diff(&args[1..])?,
        Some("bench") => bench(),
        Some("dump") => print!("{}", vt_diff::dump(args.get(1).map_or("", String::as_str))?),
        Some("mem") => mem(args.get(1).map_or("alacritty", String::as_str))?,
        Some("fuzz") => fuzz(
            args.get(1).and_then(|s| s.parse().ok()).unwrap_or(1),
            args.get(2).and_then(|s| s.parse().ok()).unwrap_or(1000),
        ),
        _ => eprintln!(
            "usage: vt-diff diff [FILE..] | fuzz SEED N | bench | mem <alacritty|rio> | dump CASE"
        ),
    }
    Ok(())
}

fn diff(files: &[String]) -> Result<()> {
    let size = std::env::var("VT_SIZE")
        .ok()
        .map(|v| vt_diff::parse_size(&v))
        .transpose()?;
    let files: Vec<PathBuf> = files.iter().map(PathBuf::from).collect();
    let results = vt_diff::run_files(&files, size)?;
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

fn mem(engine: &str) -> Result<()> {
    let which = if engine == "rio" {
        Which::Rio
    } else {
        Which::Alacritty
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
