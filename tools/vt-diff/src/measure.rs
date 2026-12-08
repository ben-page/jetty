//! Parse throughput and memory of the engines.

use std::path::Path;
use std::time::Instant;

use crate::conformance::EngineKind;
use crate::engine::{self, Engine};
use crate::{Error, SCROLLBACK, corpus};

/// The grid every measurement runs on, columns by rows.
pub const GRID: (usize, usize) = (103, 28);

/// Lines `mem` feeds into the scrollback.
pub const MEM_LINES: u32 = 200_000;

/// The Plan B parse payloads at the measurement grid, about 1 MiB each.
#[must_use]
pub fn payloads() -> Vec<(&'static str, Vec<u8>)> {
    corpus::bench_payloads(GRID.0, GRID.1)
}

/// One engine, built at the measurement grid and scrollback, fed bytes.
pub struct Feeder {
    kind: EngineKind,
    engine: Box<dyn Engine>,
}

impl std::fmt::Debug for Feeder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Feeder")
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

impl Feeder {
    /// A fresh engine of `kind`.
    #[must_use]
    pub fn new(kind: EngineKind) -> Self {
        let (cols, rows) = GRID;
        let engine: Box<dyn Engine> = match kind {
            EngineKind::Alacritty => Box::new(engine::Alacritty::new(cols, rows, SCROLLBACK)),
            EngineKind::Rio => Box::new(engine::Rio::new(cols, rows, SCROLLBACK)),
            EngineKind::JettyVt => Box::new(engine::JettyVt::new(cols, rows, SCROLLBACK)),
        };
        Self { kind, engine }
    }

    /// Feeds `bytes` to the engine.
    pub fn feed(&mut self, bytes: &[u8]) {
        self.engine.feed(bytes);
    }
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
    /// `jetty-vt`, MiB/s.
    pub jetty_vt: f64,
}

/// Parse throughput on the Plan B payloads, every engine (best of seven rounds).
#[must_use]
#[allow(clippy::cast_precision_loss)] // payload sizes are far below 2^52
pub fn bench() -> Vec<BenchRow> {
    const ROUNDS: usize = 7;
    let mut rows = Vec::new();
    for (name, payload) in payloads() {
        let mib = payload.len() as f64 / (1024.0 * 1024.0);
        // Warm first: fills scrollback so every round measures the steady state.
        let best = |kind: EngineKind| {
            let mut feeder = Feeder::new(kind);
            feeder.feed(&payload);
            let mut best = f64::MAX;
            for _ in 0..ROUNDS {
                let t = Instant::now();
                feeder.feed(&payload);
                best = best.min(t.elapsed().as_secs_f64());
            }
            mib / best
        };
        rows.push(BenchRow {
            name,
            alacritty: best(EngineKind::Alacritty),
            rio: best(EngineKind::Rio),
            jetty_vt: best(EngineKind::JettyVt),
        });
    }
    rows
}

/// Resident-set growth after [`MEM_LINES`] lines into 10,000 lines of scrollback at 103x28.
#[derive(Debug)]
pub struct MemReport {
    /// RSS before the engine exists, KiB.
    pub before: u64,
    /// RSS after the lines were fed, KiB.
    pub after: u64,
}

impl MemReport {
    /// What the engine added, KiB.
    #[must_use]
    pub fn engine_kib(&self) -> u64 {
        self.after.saturating_sub(self.before)
    }
}

/// Measures one engine's memory.
///
/// # Errors
/// [`Error::ReadRss`] or [`Error::NoRss`] when the resident set size cannot be read.
pub fn mem(kind: EngineKind) -> Result<MemReport, Error> {
    let mut payload = Vec::new();
    for i in 1..=MEM_LINES {
        payload.extend_from_slice(format!("{i}\r\n").as_bytes());
    }
    let before = rss_kib()?;
    let mut feeder = Feeder::new(kind);
    feeder.feed(&payload);
    let after = rss_kib()?;
    std::hint::black_box(feeder);
    Ok(MemReport { before, after })
}

/// The line `vt-diff mem <engine>` prints, which `parse_mem_line` reads back.
#[must_use]
pub fn format_mem_line(kind: EngineKind, report: &MemReport) -> String {
    format!(
        "{}: rss before {} KiB, after {} KiB, engine ~{} KiB",
        kind.name(),
        report.before,
        report.after,
        report.engine_kib()
    )
}

/// The engine and its memory (KiB) from a line `format_mem_line` wrote; `None` for any other text.
#[must_use]
pub fn parse_mem_line(line: &str) -> Option<(EngineKind, u64)> {
    let (name, rest) = line.split_once(": rss before ")?;
    let kind = EngineKind::ALL.into_iter().find(|k| k.name() == name)?;
    let (_, engine) = rest.split_once(", engine ~")?;
    let kib = engine.strip_suffix(" KiB")?.parse().ok()?;
    Some((kind, kib))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feeder_builds_every_engine() {
        for kind in EngineKind::ALL {
            Feeder::new(kind).feed(b"ab\r\n");
        }
    }

    #[test]
    fn payloads_are_the_five_plan_b_payloads() {
        let payloads = payloads();
        let names: Vec<_> = payloads.iter().map(|(name, _)| *name).collect();
        assert_eq!(
            names,
            [
                "scrolling",
                "scrolling_fullscreen",
                "dense_cells",
                "text",
                "unicode"
            ]
        );
        for (name, bytes) in &payloads {
            assert!(bytes.len() >= 1 << 20, "{name} is {} bytes", bytes.len());
        }
    }

    #[test]
    fn mem_line_round_trips() {
        let report = MemReport {
            before: 100,
            after: 8_800,
        };
        for kind in EngineKind::ALL {
            assert_eq!(
                parse_mem_line(&format_mem_line(kind, &report)),
                Some((kind, 8_700))
            );
        }
        assert_eq!(
            format_mem_line(EngineKind::Rio, &report),
            "rio: rss before 100 KiB, after 8800 KiB, engine ~8700 KiB"
        );
    }

    #[test]
    fn mem_line_parse_rejects_other_text() {
        for line in [
            "",
            "rio: rss before 1 KiB",
            "vim: rss before 1 KiB, after 2 KiB, engine ~1 KiB",
            "rio: rss before 1 KiB, after 2 KiB, engine ~x KiB",
        ] {
            assert_eq!(parse_mem_line(line), None, "{line:?}");
        }
    }
}
