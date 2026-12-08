//! Parse throughput and memory of the engines.

use std::path::Path;
use std::time::Instant;

use crate::engine::{self, Engine};
use crate::{Error, SCROLLBACK, corpus};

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
        let mut a = engine::Alacritty::new(103, 28, SCROLLBACK);
        let mut r = engine::Rio::new(103, 28, SCROLLBACK);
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
            let mut r = engine::Rio::new(103, 28, SCROLLBACK);
            r.feed(&payload);
            Box::new(r)
        }
        Which::Alacritty => {
            let mut a = engine::Alacritty::new(103, 28, SCROLLBACK);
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
