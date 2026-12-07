//! Spike (issue #75): compares `rio-vt` with `alacritty_terminal` 0.26.
//!
//! Subcommands:
//! - `diff [FILE..]`       differential test over the built-in corpus and the given byte files
//! - `bench`               parse throughput on the Plan B payloads, both engines
//! - `mem <alacritty|rio>` RSS after 200,000 lines into 10,000 lines of scrollback at 103x28
//! - `fuzz SEED N`         differential test over N random escape-sequence streams

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod corpus;
mod snap;

use std::time::Instant;

use snap::{Engine, Snap};

const SCROLLBACK: usize = 10_000;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("diff") => diff(&args[1..]),
        Some("bench") => bench(),
        Some("dump") => dump(args.get(1).map(String::as_str).unwrap_or("")),
        Some("mem") => mem(args.get(1).map(String::as_str).unwrap_or("alacritty")),
        Some("fuzz") => fuzz(
            args.get(1).and_then(|s| s.parse().ok()).unwrap_or(1),
            args.get(2).and_then(|s| s.parse().ok()).unwrap_or(1000),
        ),
        _ => eprintln!("usage: vt-eval diff [FILE..] | bench | mem <alacritty|rio> | fuzz SEED N"),
    }
}

/// Both engines must be shareable behind a lock across threads (Jetty's reader, session and router).
#[allow(dead_code)]
fn send_check() {
    fn is_send<T: Send>() {}
    is_send::<alacritty_terminal::Term<alacritty_terminal::event::VoidListener>>();
    is_send::<rio_vt::crosswords::Crosswords<rio_vt::event::VoidListener>>();
}

/// Runs one case through both engines; returns the differences (empty when equal).
fn compare(case: &corpus::Case) -> Vec<String> {
    let mut a = snap::Alacritty::new(case.cols, case.rows, SCROLLBACK);
    let mut r = snap::Rio::new(case.cols, case.rows, SCROLLBACK);
    for step in &case.steps {
        match step {
            corpus::Step::Bytes(b) => {
                a.feed(b);
                r.feed(b);
            }
            corpus::Step::Resize(c, l) => {
                a.resize(*c, *l);
                r.resize(*c, *l);
            }
        }
    }
    Snap::diff(&a.snap(), &r.snap())
}

fn diff(files: &[String]) {
    let mut cases = corpus::builtin();
    for f in files {
        let bytes = std::fs::read(f).expect("read corpus file");
        let (cols, rows) = std::env::var("VT_SIZE")
            .ok()
            .and_then(|v| v.split_once('x').map(|(c, r)| (c.parse().unwrap(), r.parse().unwrap())))
            .unwrap_or((120, 40));
        cases.push(corpus::Case::bytes(f.clone(), cols, rows, bytes));
    }
    let (mut pass, mut fail) = (0, 0);
    for case in &cases {
        let d = compare(case);
        if d.is_empty() {
            pass += 1;
            println!("same  {}", case.name);
        } else {
            fail += 1;
            println!("DIFF  {}  ({} differences)", case.name, d.len());
            for line in d.iter().take(6) {
                println!("        {line}");
            }
        }
    }
    println!("cases: {}, same: {pass}, different: {fail}", cases.len());
}

fn fuzz(seed: u64, n: usize) {
    let mut fail = 0;
    let mut kinds = std::collections::BTreeMap::<String, usize>::new();
    for i in 0..n {
        let case = corpus::random(seed.wrapping_add(i as u64));
        let d = compare(&case);
        if !d.is_empty() {
            fail += 1;
            let kind = d[0].split(':').next().unwrap_or("").to_string();
            let count = kinds.entry(kind).or_default();
            *count += 1;
            if *count <= 3 {
                let min = shrink(case);
                println!("DIFF  {}  first: {}", min.name, compare(&min)[0]);
                println!("      minimal ({}x{}): {}", min.cols, min.rows, show(&min));
            }
        }
    }
    println!("streams: {n}, same: {}, different: {fail}", n - fail);
    for (k, v) in kinds {
        println!("  first difference in {k}: {v}");
    }
}

fn bench() {
    const ROUNDS: usize = 7;
    println!("case                  alacritty MiB/s   rio MiB/s   rio/alacritty");
    for (name, payload) in corpus::bench_payloads(103, 28) {
        let mib = payload.len() as f64 / (1024.0 * 1024.0);
        let mut a = snap::Alacritty::new(103, 28, SCROLLBACK);
        let mut r = snap::Rio::new(103, 28, SCROLLBACK);
        // Warm both: fills scrollback so every round measures the steady state.
        a.feed(&payload);
        r.feed(&payload);
        let mut best = |engine: &mut dyn Engine| {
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
        println!("{name:<22}{:>15.1}{:>12.1}{:>16.2}", mib / ta, mib / tr, ta / tr);
    }
}

fn mem(engine: &str) {
    let mut payload = Vec::new();
    for i in 1..=200_000u32 {
        payload.extend_from_slice(format!("{i}\r\n").as_bytes());
    }
    let before = rss_kib();
    let held: Box<dyn std::any::Any> = match engine {
        "rio" => {
            let mut r = snap::Rio::new(103, 28, SCROLLBACK);
            r.feed(&payload);
            Box::new(r)
        }
        _ => {
            let mut a = snap::Alacritty::new(103, 28, SCROLLBACK);
            a.feed(&payload);
            Box::new(a)
        }
    };
    let after = rss_kib();
    println!(
        "{engine}: rss before {before} KiB, after {after} KiB, engine ~{} KiB",
        after.saturating_sub(before)
    );
    std::hint::black_box(held);
}

fn rss_kib() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    status
        .lines()
        .find(|l| l.starts_with("VmRSS:"))
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|v| v.parse().ok())
        .unwrap_or(0)
}

/// Prints both engines' full snapshots for one built-in case.
pub fn dump(name: &str) {
    let case = corpus::builtin().into_iter().find(|c| c.name == name).expect("case name");
    let mut a = snap::Alacritty::new(case.cols, case.rows, SCROLLBACK);
    let mut r = snap::Rio::new(case.cols, case.rows, SCROLLBACK);
    for step in &case.steps {
        match step {
            corpus::Step::Bytes(b) => {
                a.feed(b);
                r.feed(b);
            }
            corpus::Step::Resize(c, l) => {
                a.resize(*c, *l);
                r.resize(*c, *l);
            }
        }
    }
    for (label, s) in [("alacritty", a.snap()), ("rio", r.snap())] {
        println!("{label}: history {} cursor {:?}", s.history, s.cursor);
        for (i, l) in s.lines.iter().enumerate() {
            let t: String = l.iter().map(|c| c.text.as_str()).collect();
            let wraps = l.last().is_some_and(|c| c.attrs & snap::attr::WRAP != 0);
            println!("  {:>3} |{t}|{}", i as i64 - s.history as i64, if wraps { " (wraps)" } else { "" });
        }
    }
}

/// Greedily drops steps while the first difference keeps its kind.
fn shrink(mut case: corpus::Case) -> corpus::Case {
    let kind = |c: &corpus::Case| compare(c).first().map(|d| d.split(':').next().unwrap_or("").to_string());
    let want = kind(&case);
    let mut i = 0;
    while i < case.steps.len() {
        let mut trial = corpus::Case { name: case.name.clone(), cols: case.cols, rows: case.rows, steps: case.steps.clone() };
        trial.steps.remove(i);
        if kind(&trial) == want {
            case = trial;
        } else {
            i += 1;
        }
    }
    case
}

fn show(case: &corpus::Case) -> String {
    case.steps
        .iter()
        .map(|s| match s {
            corpus::Step::Bytes(b) => String::from_utf8_lossy(b).escape_debug().to_string().replace("\\u{1b}", "ESC"),
            corpus::Step::Resize(c, l) => format!(" <resize {c}x{l}> "),
        })
        .collect()
}
