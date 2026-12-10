//! `vt-diff conformance | uncovered | bench | mem | fingerprint`, all on jetty-vt
//!
//! - `conformance`        runs the conformance corpus on jetty-vt
//! - `uncovered`          v1 inventory rows no case covers, one per line
//! - `bench`              parse throughput on the Plan B payloads
//! - `mem`                RSS after 200,000 lines into 10,000 lines of scrollback at 103x28
//! - `fingerprint`        a hash of the engine's snapshot after each payload, one per line
//!
//! The reference engines (rio-vt, alacritty), the differential commands and the speed gate are
//! `tools/vt-reference`'s (ADR-0030).

use std::path::Path;

use anyhow::Result;
use vt_diff::Command;
use vt_diff::engine::JettyVtUnderTest;
use vt_diff::measure;

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match vt_diff::parse_command(&args)? {
        Command::Conformance => conformance()?,
        Command::Uncovered => {
            for key in vt_diff::conformance::uncovered_in(Path::new(vt_diff::CORPUS_DIR))? {
                println!("{key}");
            }
        }
        Command::Bench => bench(),
        Command::Mem => {
            let report = measure::mem(&JettyVtUnderTest)?;
            println!("{}", measure::format_mem_line("jetty-vt", &report));
        }
        Command::Fingerprint => {
            for (name, hash) in measure::fingerprints(&JettyVtUnderTest) {
                println!("{name} {hash:016x}");
            }
        }
    }
    Ok(())
}

fn bench() {
    println!("case                  jetty-vt MiB/s");
    for row in measure::bench(&[Box::new(JettyVtUnderTest)]) {
        println!("{:<22}{:>14.1}", row.name, row.rate("jetty-vt"));
    }
}

fn conformance() -> Result<()> {
    let cases = vt_diff::spec::load_dir(Path::new(vt_diff::CORPUS_DIR))?;
    let results = vt_diff::conformance::run(&cases, &[Box::new(JettyVtUnderTest)]);
    for r in &results {
        if r.failures.is_empty() {
            println!("PASS  {}", r.name);
        } else {
            println!("FAIL  {}", r.name);
            for (_, mismatches) in &r.failures {
                for m in mismatches {
                    println!("        {m}");
                }
            }
        }
    }
    let passing = results.iter().filter(|r| r.passes("jetty-vt")).count();
    println!("cases: {}, passing on jetty-vt: {passing}", results.len());
    Ok(())
}
