//! The switch gate of design section 7: reads the machine's state and decides PASS, FAIL or NOT MEASURED
//! from the speed and memory measurements. Pure apart from [`Machine::read`]; `main.rs` runs the
//! measurements and prints the report.

use std::fmt::{self, Write as _};
use std::num::NonZeroUsize;
use std::path::Path;

use vt_diff::measure::{AbRow, FEEDS_PER_SAMPLE, Samples, Verdict};

use crate::Error;

/// A 1-minute load average at or above this is not a quiet machine (`scripts/bench-common.sh`).
pub const MAX_LOAD: f64 = 1.0;

/// The CPU governor a measurement needs.
pub const GOVERNOR: &str = "performance";

/// Rounds per payload when the command line gives none (`scripts/bench-ab.sh`).
pub const DEFAULT_ROUNDS: usize = 5;

/// The fewest rounds a gate run accepts.
pub const MIN_ROUNDS: usize = 3;

/// Child-process memory runs per engine.
pub const MEM_RUNS: usize = 5;

/// The memory budget: 10,000,000 + 10,000 lines x 103 columns x 24 bytes.
pub const MEM_BUDGET_BYTES: u64 = 34_720_000;

const LOADAVG: &str = "/proc/loadavg";
const GOVERNOR_FILE: &str = "/sys/devices/system/cpu/cpu0/cpufreq/scaling_governor";

/// The machine's state at one moment.
#[derive(Debug, Clone, PartialEq)]
pub struct Machine {
    /// The CPU governor, or `n/a` when the machine has none.
    pub governor: String,
    /// The 1, 5 and 15 minute load averages.
    pub load: [f64; 3],
}

impl Machine {
    /// Reads the governor and the load average now. A governor file that cannot be read
    /// (a VM without cpufreq) reads as `n/a`, which is not quiet.
    ///
    /// # Errors
    /// [`Error::ReadLoadAvg`] when `/proc/loadavg` cannot be read, [`Error::LoadAvg`] when it is malformed.
    pub fn read() -> Result<Self, Error> {
        let loadavg = std::fs::read_to_string(Path::new(LOADAVG)).map_err(Error::ReadLoadAvg)?;
        let governor = std::fs::read_to_string(Path::new(GOVERNOR_FILE)).ok();
        Self::parse(&loadavg, governor.as_deref())
    }

    /// The state from the text of `/proc/loadavg` (the first three fields) and of the governor file.
    ///
    /// # Errors
    /// [`Error::LoadAvg`] when `loadavg` does not start with three numbers.
    pub fn parse(loadavg: &str, governor: Option<&str>) -> Result<Self, Error> {
        let bad = || Error::LoadAvg(loadavg.to_string());
        let mut fields = loadavg.split_whitespace();
        let mut load = [0.0; 3];
        for slot in &mut load {
            *slot = fields.next().and_then(|f| f.parse().ok()).ok_or_else(bad)?;
        }
        Ok(Self {
            governor: governor.map_or("n/a", str::trim).to_string(),
            load,
        })
    }

    /// Whether the machine is fit for measuring.
    ///
    /// # Errors
    /// The reasons it is not, governor first, joined by `; `.
    pub fn quiet(&self) -> Result<(), String> {
        let mut reasons = Vec::new();
        if self.governor != GOVERNOR {
            reasons.push(format!("governor is {}, not {GOVERNOR}", self.governor));
        }
        if self.load[0] >= MAX_LOAD {
            reasons.push(format!(
                "load average {:.2} is not under {MAX_LOAD:.2}",
                self.load[0]
            ));
        }
        if reasons.is_empty() {
            Ok(())
        } else {
            Err(reasons.join("; "))
        }
    }
}

/// How the `vt-reference` binary was built.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Build {
    /// Optimised: its timings mean something.
    Release,
    /// Unoptimised: its timings mean nothing.
    Debug,
}

impl Build {
    /// The build this binary is.
    #[must_use]
    pub const fn current() -> Self {
        if cfg!(debug_assertions) {
            Self::Debug
        } else {
            Self::Release
        }
    }
}

/// Everything the gate decides from.
#[derive(Debug, Clone)]
pub struct GateInput {
    /// How the binary was built.
    pub build: Build,
    /// Rounds per payload in both runs.
    pub rounds: NonZeroUsize,
    /// The machine before the run.
    pub before: Machine,
    /// The machine after the run.
    pub after: Machine,
    /// rio against a second rio: the noise floor.
    pub aa: Vec<AbRow>,
    /// rio against `jetty-vt`.
    pub ab: Vec<AbRow>,
    /// rio's engine memory per run, KiB.
    pub rio_kib: Vec<u64>,
    /// `jetty-vt`'s engine memory per run, KiB.
    pub jetty_kib: Vec<u64>,
}

/// The gate's decision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GateVerdict {
    /// Fast enough and small enough.
    Pass,
    /// Measured, and not fast enough or not small enough; the reasons.
    Fail(Vec<String>),
    /// The measurement cannot be trusted; the reasons.
    NotMeasured(Vec<String>),
}

impl GateVerdict {
    /// The process exit code: 0 for a pass, 2 for not measured, 3 for a fail (1 is a failed command).
    #[must_use]
    pub const fn exit_code(&self) -> u8 {
        match self {
            Self::Pass => 0,
            Self::NotMeasured(_) => 2,
            Self::Fail(_) => 3,
        }
    }
}

impl fmt::Display for GateVerdict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Pass => f.write_str("PASS"),
            Self::Fail(reasons) => write!(f, "FAIL ({})", reasons.join("; ")),
            Self::NotMeasured(reasons) => write!(f, "NOT MEASURED ({})", reasons.join("; ")),
        }
    }
}

/// The median of `runs`; for an even count the lower middle value. `None` when empty.
#[must_use]
pub fn median_kib(runs: &[u64]) -> Option<u64> {
    let mut sorted = runs.to_vec();
    sorted.sort_unstable();
    sorted.get(sorted.len().checked_sub(1)? / 2).copied()
}

/// Decides the gate. Anything that makes the numbers untrustworthy gives NOT MEASURED and hides
/// every failure; only trustworthy numbers can fail.
#[must_use]
pub fn decide(input: &GateInput) -> GateVerdict {
    if input.build == Build::Debug {
        return GateVerdict::NotMeasured(vec!["debug build (run with --release)".to_string()]);
    }
    let mut unreliable = Vec::new();
    for (when, machine) in [("before", &input.before), ("after", &input.after)] {
        if let Err(reason) = machine.quiet() {
            unreliable.push(format!("{when} the run: {reason}"));
        }
    }
    for row in &input.aa {
        let verdict = row.verdict();
        if verdict != Verdict::NoChange {
            unreliable.push(format!("A/A rio vs rio reads {verdict} on {}", row.payload));
        }
    }
    if input.aa.is_empty() || input.ab.is_empty() {
        unreliable.push("no speed runs".to_string());
    }
    let memory = median_kib(&input.rio_kib).zip(median_kib(&input.jetty_kib));
    if memory.is_none() {
        unreliable.push("no memory runs".to_string());
    }
    if !unreliable.is_empty() {
        return GateVerdict::NotMeasured(unreliable);
    }

    let mut failures: Vec<String> = input
        .ab
        .iter()
        .filter(|row| row.verdict() == Verdict::Slower)
        .map(|row| {
            format!(
                "jetty-vt is slower than rio on {} (B/A {:.2})",
                row.payload,
                row.ratio()
            )
        })
        .collect();
    if let Some((rio, jetty)) = memory {
        if jetty > rio {
            failures.push(format!(
                "jetty-vt memory {jetty} KiB is above rio's {rio} KiB"
            ));
        }
        if jetty * 1024 > MEM_BUDGET_BYTES {
            failures.push(format!(
                "jetty-vt memory {jetty} KiB is above the budget of 34,720,000 bytes"
            ));
        }
    }
    if failures.is_empty() {
        GateVerdict::Pass
    } else {
        GateVerdict::Fail(failures)
    }
}

/// The text `vt-reference gate` prints; its last line is the verdict.
#[must_use]
pub fn report(input: &GateInput, verdict: &GateVerdict) -> String {
    let mut out = String::new();
    let build = match input.build {
        Build::Release => "release",
        Build::Debug => "debug",
    };
    let _ = writeln!(
        out,
        "build: {build}, rounds {}, {FEEDS_PER_SAMPLE} feeds per sample",
        input.rounds
    );
    for (when, m) in [("before", &input.before), ("after", &input.after)] {
        let _ = writeln!(
            out,
            "machine {when}: governor {}, load {:.2} {:.2} {:.2}",
            m.governor, m.load[0], m.load[1], m.load[2]
        );
    }
    speed_table(&mut out, "A/A rio vs rio (noise floor)", &input.aa);
    speed_table(&mut out, "A/B rio vs jetty-vt", &input.ab);
    let _ = writeln!(out, "memory, engine KiB ({MEM_RUNS} runs each)");
    for (name, runs) in [("rio", &input.rio_kib), ("jetty-vt", &input.jetty_kib)] {
        let median = median_kib(runs).map_or_else(|| "n/a".to_string(), |m| m.to_string());
        let _ = writeln!(out, "  {name:<9} {runs:?} median {median}");
    }
    let _ = writeln!(out, "  budget    {MEM_BUDGET_BYTES} bytes");
    let _ = write!(out, "vt-reference gate: {verdict}");
    out
}

fn speed_table(out: &mut String, title: &str, rows: &[AbRow]) {
    let _ = writeln!(
        out,
        "{title}: median/min/max ms per sample, A | B, B/A, verdict"
    );
    for row in rows {
        let _ = writeln!(
            out,
            "  {:<22}{} | {}  {:.2}  {}",
            row.payload,
            ms(&row.a),
            ms(&row.b),
            row.ratio(),
            row.verdict()
        );
    }
}

fn ms(samples: &Samples) -> String {
    format!(
        "{:.3}/{:.3}/{:.3}",
        samples.median() * 1e3,
        samples.min() * 1e3,
        samples.max() * 1e3
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAYLOADS: [&str; 5] = [
        "scrolling",
        "scrolling_fullscreen",
        "dense_cells",
        "text",
        "unicode",
    ];

    fn quiet() -> Machine {
        Machine {
            governor: "performance".into(),
            load: [0.2, 0.2, 0.2],
        }
    }

    fn samples(secs: f64) -> Samples {
        Samples::new(vec![secs; 3]).expect("finite samples")
    }

    fn same(payload: &'static str) -> AbRow {
        AbRow {
            payload,
            a: samples(1.0),
            b: samples(1.0),
        }
    }

    fn slow(payload: &'static str) -> AbRow {
        AbRow {
            payload,
            a: samples(1.0),
            b: samples(1.5),
        }
    }

    fn input() -> GateInput {
        GateInput {
            build: Build::Release,
            rounds: NonZeroUsize::new(3).unwrap(),
            before: quiet(),
            after: quiet(),
            aa: PAYLOADS.map(same).to_vec(),
            ab: PAYLOADS.map(same).to_vec(),
            rio_kib: vec![8700; 5],
            jetty_kib: vec![8000; 5],
        }
    }

    fn not_measured(reasons: &[&str]) -> GateVerdict {
        GateVerdict::NotMeasured(reasons.iter().map(ToString::to_string).collect())
    }

    #[test]
    fn parses_loadavg() {
        let m = Machine::parse("0.52 0.37 0.31 1/900 12345\n", Some("performance\n")).unwrap();
        assert_eq!(m.load, [0.52, 0.37, 0.31]);
        assert_eq!(m.governor, "performance");
    }

    #[test]
    fn malformed_loadavg_is_an_error() {
        for text in ["", "abc 1 2", "0.5 0.4"] {
            assert!(
                matches!(
                    Machine::parse(text, Some("performance")),
                    Err(Error::LoadAvg(_))
                ),
                "{text:?} was accepted"
            );
        }
    }

    #[test]
    fn missing_governor_is_not_quiet() {
        let m = Machine::parse("0.1 0.1 0.1 1/1 1", None).unwrap();
        assert_eq!(m.governor, "n/a");
        assert_eq!(
            m.quiet(),
            Err("governor is n/a, not performance".to_string())
        );
    }

    #[test]
    fn quiet_needs_load_under_one() {
        let at = |load: f64| Machine {
            load: [load, 0.0, 0.0],
            ..quiet()
        };
        assert_eq!(at(0.99).quiet(), Ok(()));
        assert_eq!(
            at(1.0).quiet(),
            Err("load average 1.00 is not under 1.00".to_string())
        );
    }

    #[test]
    fn quiet_names_both_reasons_governor_first() {
        let m = Machine {
            governor: "powersave".into(),
            load: [1.5, 0.0, 0.0],
        };
        assert_eq!(
            m.quiet(),
            Err(
                "governor is powersave, not performance; load average 1.50 is not under 1.00"
                    .to_string()
            )
        );
    }

    #[test]
    fn a_clean_run_passes() {
        let verdict = decide(&input());
        assert_eq!(verdict, GateVerdict::Pass);
        assert_eq!(verdict.exit_code(), 0);
    }

    #[test]
    fn debug_build_is_not_measured() {
        let input = GateInput {
            build: Build::Debug,
            ..input()
        };
        assert_eq!(
            decide(&input),
            not_measured(&["debug build (run with --release)"])
        );
    }

    #[test]
    fn load_after_the_run_counts() {
        let mut input = input();
        input.after.load[0] = 1.5;
        assert_eq!(
            decide(&input),
            not_measured(&["after the run: load average 1.50 is not under 1.00"])
        );
    }

    #[test]
    fn noisy_aa_on_any_payload_is_not_measured() {
        let mut input = input();
        input.aa[2] = slow("dense_cells");
        assert_eq!(
            decide(&input),
            not_measured(&["A/A rio vs rio reads slower on dense_cells"])
        );
    }

    #[test]
    fn slower_on_one_payload_fails() {
        let mut input = input();
        input.ab[0] = slow("scrolling");
        let verdict = decide(&input);
        assert_eq!(
            verdict,
            GateVerdict::Fail(vec![
                "jetty-vt is slower than rio on scrolling (B/A 1.50)".to_string()
            ])
        );
        assert_eq!(verdict.exit_code(), 3);
    }

    #[test]
    fn memory_above_rio_fails_and_equal_passes() {
        let mut input = input();
        input.jetty_kib = vec![8701; 5];
        assert_eq!(
            decide(&input),
            GateVerdict::Fail(vec![
                "jetty-vt memory 8701 KiB is above rio's 8700 KiB".to_string()
            ])
        );
        input.jetty_kib = vec![8700; 5];
        assert_eq!(decide(&input), GateVerdict::Pass);
    }

    #[test]
    fn memory_above_the_budget_fails() {
        let mut input = input();
        input.rio_kib = vec![40_000; 5];
        input.jetty_kib = vec![33_907; 5];
        assert_eq!(
            decide(&input),
            GateVerdict::Fail(vec![
                "jetty-vt memory 33907 KiB is above the budget of 34,720,000 bytes".to_string()
            ])
        );
        input.jetty_kib = vec![33_906; 5];
        assert_eq!(decide(&input), GateVerdict::Pass);
    }

    #[test]
    fn not_measured_wins_over_fail() {
        let mut input = input();
        input.before.governor = "powersave".into();
        input.ab[0] = slow("scrolling");
        let verdict = decide(&input);
        assert_eq!(
            verdict,
            not_measured(&["before the run: governor is powersave, not performance"])
        );
        assert_eq!(verdict.exit_code(), 2);
    }

    #[test]
    fn missing_runs_are_not_measured() {
        let mut no_memory = input();
        no_memory.jetty_kib.clear();
        assert_eq!(decide(&no_memory), not_measured(&["no memory runs"]));
        let mut no_speed = input();
        no_speed.ab.clear();
        assert_eq!(decide(&no_speed), not_measured(&["no speed runs"]));
    }

    #[test]
    fn median_kib_of_runs() {
        assert_eq!(median_kib(&[]), None);
        assert_eq!(median_kib(&[5, 1, 3]), Some(3));
        assert_eq!(median_kib(&[4, 1, 3, 2]), Some(2));
    }

    #[test]
    fn report_ends_with_the_verdict() {
        let text = report(&input(), &GateVerdict::Pass);
        assert_eq!(text.lines().last(), Some("vt-reference gate: PASS"));
        for part in [
            "build: release, rounds 3, 8 feeds per sample",
            "machine before: governor performance, load 0.20 0.20 0.20",
            "A/A rio vs rio (noise floor)",
            "A/B rio vs jetty-vt",
            "memory, engine KiB",
        ] {
            assert!(text.contains(part), "missing {part:?} in\n{text}");
        }
        assert_eq!(not_measured(&["a", "b"]).to_string(), "NOT MEASURED (a; b)");
        assert_eq!(GateVerdict::Fail(vec!["x".into()]).to_string(), "FAIL (x)");
    }
}
