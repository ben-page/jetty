//! Measurement orchestration: one measured block, and an A/B comparison of
//! two targets.
//!
//! A block launches a fresh target, lets it settle, calibrates (retrying up
//! to [`MeasureOptions::calibration_attempts`] times when the target reacted
//! but the region was unstable or too large), samples in the region
//! calibration found, and stops the target. [`run`] is one block;
//! [`compare`] alternates blocks of A and B. Both are generic over the probe's
//! ports and over [`Launch`], so they are tested with fakes; the composition
//! root (`main.rs` and `linux.rs`, and the live test) passes the real
//! capture, keyboard, clock and [`Launcher`](crate::target::Launcher), which
//! implements [`Launch`] in its own module.
//!
//! Safety guarantees:
//! - Sampling only ever uses the region a successful calibration returned in
//!   the same block.
//! - Each block checks that every target process is still running right
//!   before calibrating, again right before sampling, and right before every
//!   sample key ([`Probe::sample_while`]); once one has exited, nothing more
//!   is typed. Only a key racing the exit can still land elsewhere.
//! - A target that dies *during* calibration, or one that loses focus while
//!   still running, isn't detected directly. Calibration stops on its first
//!   round that sees no change (one stray `.` at most), and sampling stops
//!   after [`ProbeConfig::max_consecutive_timeouts`] timeouts in a row
//!   ([`ProbeError::TargetUnresponsive`]), so only that many keys can go to
//!   another window.

use std::fmt;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use rand::Rng;

use crate::frame::Region;
use crate::gate::{self, Gate};
use crate::probe::{Clock, FrameSource, Keyboard, Probe, ProbeConfig, ProbeError, TimedSample};
use crate::stats::{self, Summary};
use crate::target::TargetError;

/// Port: something that starts a fresh terminal under test.
pub trait Launch {
    /// Keeps the terminal alive; dropping it stops the terminal.
    type Running: Alive;
    /// A short name for messages.
    fn label(&self) -> &str;
    /// Starts the terminal, maximized if `maximized`.
    ///
    /// # Errors
    /// Any error starting it.
    fn launch(&self, maximized: bool) -> Result<Self::Running, TargetError>;
}

/// A started terminal that can say whether it is still running, and that
/// may keep the probe's samples beside its own trace.
pub trait Alive {
    /// `Ok` while every process of the terminal is running.
    ///
    /// # Errors
    /// An error naming the process that exited (or the query that failed).
    fn check_alive(&mut self) -> Result<(), TargetError>;

    /// Keeps the block's samples, once sampling has ended, if this launch
    /// writes a latency trace that they anchor (the `jetty` preset writes them
    /// to `probe-<n>.log` beside its `jetty-<n>.log`). Others ignore them.
    ///
    /// # Errors
    /// A failed write loses only the trace's anchor; the measurement's
    /// result stands.
    fn record_samples(&mut self, _samples: &[SampleTimes]) -> Result<(), TargetError> {
        Ok(())
    }

    /// Stops the terminal and finishes what its drop would have to do
    /// silently (the `jetty` preset copies its logs out of its private
    /// directory).
    ///
    /// # Errors
    /// What that last step could not do; the terminal is stopped either way.
    fn stop(self) -> Result<(), TargetError>
    where
        Self: Sized,
    {
        Ok(())
    }
}

/// One sample's two ends on `CLOCK_MONOTONIC`, in nanoseconds: the clock of
/// the latency trace's stamps ([`jetty_platform::monotonic_ns`]), so the
/// trace's lines for this key fall inside `[injected, seen]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SampleTimes {
    /// Just before the key was written.
    pub injected: u64,
    /// When the frame that showed the change arrived; `None` for a timeout.
    pub seen: Option<u64>,
}

impl fmt::Display for SampleTimes {
    /// The probe log's line: `injected=<ns> seen=<ns>`, or `seen=none` for a
    /// timeout.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.seen {
            Some(seen) => write!(f, "injected={} seen={seen}", self.injected),
            None => write!(f, "injected={} seen=none", self.injected),
        }
    }
}

/// Converts an [`Instant`] to `CLOCK_MONOTONIC` nanoseconds through one pair
/// of reads of both, taken together.
///
/// On Linux `Instant` reads `CLOCK_MONOTONIC` too, but does not expose its
/// value; the pair supplies the offset. The pair's `Instant` is read between
/// two reads of the nanosecond clock, and its value is their midpoint, so
/// every converted stamp is off by at most half their spread (a few hundred
/// nanoseconds). The offset is the same for every stamp, so differences
/// between converted stamps are exact.
#[derive(Debug, Clone, Copy)]
pub struct MonotonicNs {
    at: Instant,
    ns: u64,
}

impl MonotonicNs {
    /// Takes the pair now.
    #[must_use]
    pub fn now() -> Self {
        let before = jetty_platform::monotonic_ns();
        let at = Instant::now();
        let after = jetty_platform::monotonic_ns();
        Self {
            at,
            ns: before + after.saturating_sub(before) / 2,
        }
    }

    /// `instant` in `CLOCK_MONOTONIC` nanoseconds.
    #[must_use]
    pub fn ns(&self, instant: Instant) -> u64 {
        let nanos = |d: Duration| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX);
        if instant >= self.at {
            self.ns.saturating_add(nanos(instant - self.at))
        } else {
            self.ns.saturating_sub(nanos(self.at - instant))
        }
    }

    /// The sample's two ends in nanoseconds.
    #[must_use]
    pub fn sample(&self, sample: &TimedSample) -> SampleTimes {
        SampleTimes {
            injected: self.ns(sample.injected),
            seen: sample.seen.map(|seen| self.ns(seen)),
        }
    }
}

/// How each block runs.
#[derive(Debug, Clone)]
pub struct MeasureOptions {
    /// Probe tuning; `samples` is the count per block, rounded up to even
    /// (see [`even`]). Its `cancel` flag is also checked before each launch.
    pub probe: ProbeConfig,
    /// Pause after launching, for the window to map and take focus (and for
    /// the compositor to pick up a just-created virtual keyboard).
    pub settle: Duration,
    /// Launch targets maximized.
    pub maximized: bool,
    /// Calibration attempts per block, at least one. A failed attempt is
    /// retried only if the target reacted to every key
    /// ([`ProbeError::target_reacted`]), never after
    /// [`ProbeError::NothingChanged`] or a cancel.
    pub calibration_attempts: usize,
}

impl Default for MeasureOptions {
    fn default() -> Self {
        Self {
            probe: ProbeConfig::default(),
            settle: Duration::from_millis(1500),
            maximized: true,
            calibration_attempts: 3,
        }
    }
}

/// How a comparison runs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CompareOptions {
    /// Blocks per target; A and B alternate, so `2 * blocks` blocks run.
    pub blocks: usize,
    /// Display refresh rate; one frame (`1000 / refresh_hz` ms) is the gate.
    pub refresh_hz: f64,
}

/// The outcome of one block.
#[derive(Debug, Clone, PartialEq)]
pub struct BlockResult {
    /// The screen region calibration found.
    pub region: Region,
    /// One entry per sample: the latency, or `None` for a timeout.
    pub samples: Vec<Option<Duration>>,
    /// Frames the capture dropped (its queue was full) during the block.
    pub evicted: u64,
}

/// The outcome of a comparison.
#[derive(Debug, Clone, PartialEq)]
pub struct CompareReport {
    /// Target A's summary over all its blocks.
    pub a: Summary,
    /// Target B's summary over all its blocks.
    pub b: Summary,
    /// Target A's samples, blocks in order.
    pub samples_a: Vec<Option<Duration>>,
    /// Target B's samples, blocks in order.
    pub samples_b: Vec<Option<Duration>>,
    /// Frames dropped during target A's blocks.
    pub evicted_a: u64,
    /// Frames dropped during target B's blocks.
    pub evicted_b: u64,
    /// The gate's verdict on these samples ([`gate::evaluate`]).
    pub gate: Gate,
}

/// What a measurement is doing, for progress output.
#[derive(Debug, Clone, Copy)]
pub enum Progress<'a> {
    /// A block is starting its target.
    Launching {
        /// The target.
        label: &'a str,
        /// 1-based block number.
        block: usize,
        /// Total blocks.
        of: usize,
    },
    /// A calibration attempt failed in a way that is safe to retry; the
    /// next attempt is starting.
    Recalibrating {
        /// The target.
        label: &'a str,
        /// 1-based number of the attempt now starting (2 or more).
        attempt: usize,
        /// Total attempts allowed.
        of: usize,
        /// Why the previous attempt failed.
        cause: &'a ProbeError,
    },
    /// Calibration succeeded.
    Calibrated {
        /// The target.
        label: &'a str,
        /// The region found.
        region: Region,
    },
    /// A block finished sampling.
    Sampled {
        /// The target.
        label: &'a str,
        /// The block's samples.
        samples: &'a [Option<Duration>],
    },
    /// The block's trace could not be kept; its measurement stands.
    NotSaved {
        /// The target.
        label: &'a str,
        /// What failed.
        error: &'a TargetError,
    },
}

/// Why a measurement failed.
#[derive(Debug, thiserror::Error)]
pub enum MeasureError {
    /// The cancel flag was set; nothing further was typed.
    #[error("cancelled")]
    Cancelled,
    /// The target could not be started.
    #[error("starting {label}")]
    Launch {
        /// The target.
        label: String,
        /// Why.
        #[source]
        source: TargetError,
    },
    /// The target exited before calibration, before sampling, or between
    /// samples; nothing more was typed.
    #[error("{label} is not running; stopped before typing into it")]
    TargetExited {
        /// The target.
        label: String,
        /// Which process exited, and how.
        #[source]
        source: TargetError,
    },
    /// Calibration or sampling failed.
    #[error("measuring {label}")]
    Probe {
        /// The target.
        label: String,
        /// Why.
        #[source]
        source: ProbeError,
    },
}

impl MeasureError {
    /// True if the measurement stopped because the cancel flag was set.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        matches!(self, Self::Cancelled)
    }
}

/// `n` rounded up to the next even number, so sampling (which alternates `.`
/// and Backspace) ends on Backspace and leaves no `.` behind. Saturates at
/// `usize::MAX`.
#[must_use]
pub fn even(n: usize) -> usize {
    n.saturating_add(n % 2)
}

/// Measures one target once: launch, settle, calibrate, sample, stop.
///
/// `samples` in `options.probe` is rounded up to even.
///
/// # Errors
/// See [`MeasureError`]. The target is stopped on every path.
pub fn run<S, K, C, L, R>(
    source: &mut S,
    keyboard: &mut K,
    clock: &C,
    target: &L,
    options: &MeasureOptions,
    rng: &mut R,
    progress: &mut dyn FnMut(Progress<'_>),
) -> Result<BlockResult, MeasureError>
where
    S: FrameSource,
    K: Keyboard,
    C: Clock,
    L: Launch,
    R: Rng,
{
    let mut ports = Ports {
        source,
        keyboard,
        time: clock,
        options,
        rng,
        progress,
        clock: MonotonicNs::now(),
    };
    ports.block(target, 1, 1)
}

/// Compares A and B: `blocks` blocks each, alternating A, B, A, B…, each
/// block on a freshly launched and calibrated target. The same capture and
/// keyboard serve every block.
///
/// # Errors
/// See [`MeasureError`]; the first failing block ends the comparison.
#[expect(
    clippy::too_many_arguments,
    reason = "the ports (capture, keyboard, clock), the two targets, the two option sets, the rng \
              and progress are each separate; grouping them would only add a wrapper type"
)]
pub fn compare<S, K, C, L, R>(
    source: &mut S,
    keyboard: &mut K,
    clock: &C,
    (a, b): (&L, &L),
    options: &MeasureOptions,
    compare_options: &CompareOptions,
    rng: &mut R,
    progress: &mut dyn FnMut(Progress<'_>),
) -> Result<CompareReport, MeasureError>
where
    S: FrameSource,
    K: Keyboard,
    C: Clock,
    L: Launch,
    R: Rng,
{
    let mut ports = Ports {
        source,
        keyboard,
        time: clock,
        options,
        rng,
        progress,
        clock: MonotonicNs::now(),
    };
    let of = compare_options.blocks.saturating_mul(2);
    let (mut samples_a, mut samples_b) = (Vec::new(), Vec::new());
    let (mut evicted_a, mut evicted_b) = (0, 0);
    for round in 0..compare_options.blocks {
        let block = ports.block(a, 2 * round + 1, of)?;
        samples_a.extend(block.samples);
        evicted_a += block.evicted;
        let block = ports.block(b, 2 * round + 2, of)?;
        samples_b.extend(block.samples);
        evicted_b += block.evicted;
    }
    Ok(CompareReport {
        a: stats::summarize(&samples_a),
        b: stats::summarize(&samples_b),
        evicted_a,
        evicted_b,
        gate: gate::evaluate(&samples_a, &samples_b, compare_options.refresh_hz),
        samples_a,
        samples_b,
    })
}

/// Everything a block needs besides its target.
struct Ports<'a, S, K, C, R> {
    source: &'a mut S,
    keyboard: &'a mut K,
    /// Where pauses and deadlines get their time.
    time: &'a C,
    options: &'a MeasureOptions,
    rng: &'a mut R,
    progress: &'a mut dyn FnMut(Progress<'_>),
    /// Converts the samples' instants for the latency trace; taken once at
    /// the start, so every block shares one offset.
    clock: MonotonicNs,
}

impl<S: FrameSource, K: Keyboard, C: Clock, R: Rng> Ports<'_, S, K, C, R> {
    /// One block on a fresh instance of `target`; it is stopped (dropped)
    /// before this returns, on every path.
    fn block<L: Launch>(
        &mut self,
        target: &L,
        block: usize,
        of: usize,
    ) -> Result<BlockResult, MeasureError> {
        let label = target.label();
        let cancelled = self
            .options
            .probe
            .cancel
            .as_ref()
            .is_some_and(|c| c.load(Ordering::Relaxed));
        if cancelled {
            return Err(MeasureError::Cancelled);
        }
        (self.progress)(Progress::Launching { label, block, of });
        let mut running =
            target
                .launch(self.options.maximized)
                .map_err(|source| MeasureError::Launch {
                    label: label.to_owned(),
                    source,
                })?;
        let measured = self.measure(&mut running, label);
        // Stopped on every path; a failed copy of the trace's logs is
        // reported, and the measurement stands.
        if let Err(error) = running.stop() {
            (self.progress)(Progress::NotSaved {
                label,
                error: &error,
            });
        }
        measured
    }

    /// Settles, calibrates and samples the launched `running`.
    fn measure<A: Alive>(
        &mut self,
        running: &mut A,
        label: &str,
    ) -> Result<BlockResult, MeasureError> {
        self.time.sleep(self.options.settle);
        let exited = |source| MeasureError::TargetExited {
            label: label.to_owned(),
            source,
        };
        let probe_error = |source| match source {
            ProbeError::Cancelled => MeasureError::Cancelled,
            source => MeasureError::Probe {
                label: label.to_owned(),
                source,
            },
        };

        let mut probe = Probe {
            source: &mut *self.source,
            keyboard: &mut *self.keyboard,
            clock: self.time,
            config: ProbeConfig {
                samples: even(self.options.probe.samples),
                ..self.options.probe.clone()
            },
        };
        let attempts = self.options.calibration_attempts.max(1);
        let mut attempt = 1;
        let region = loop {
            running.check_alive().map_err(exited)?;
            match probe.calibrate() {
                Ok(region) => break region,
                Err(cause) if attempt < attempts && cause.target_reacted() => {
                    attempt += 1;
                    (self.progress)(Progress::Recalibrating {
                        label,
                        attempt,
                        of: attempts,
                        cause: &cause,
                    });
                }
                Err(e) => return Err(probe_error(e)),
            }
        };
        (self.progress)(Progress::Calibrated { label, region });
        running.check_alive().map_err(exited)?;
        // Checked right before every sample key: a target that exits (say,
        // Ctrl-C in its window) gets no more keys, nor does whatever window
        // takes focus after it.
        let mut gone = None;
        let mut alive = || match running.check_alive() {
            Ok(()) => true,
            Err(e) => {
                gone = Some(e);
                false
            }
        };
        // Only drops while keys are being typed count: the launch, settle,
        // calibration and teardown drops are not the sampling's.
        let evicted_before = probe.source.evicted_frames();
        let timed = match probe.sample_timed(region, self.rng, &mut alive) {
            Err(ProbeError::TargetGone) => {
                // `alive` said so, so it kept the reason; the fallback only
                // keeps the stop honest if it ever did not.
                return Err(gone
                    .take()
                    .map_or_else(|| probe_error(ProbeError::TargetGone), exited));
            }
            other => other.map_err(probe_error)?,
        };
        let evicted = probe.source.evicted_frames().saturating_sub(evicted_before);
        let samples: Vec<Option<Duration>> = timed.iter().map(TimedSample::latency).collect();
        // After sampling, so writing the log never delays a key.
        let anchors: Vec<SampleTimes> = timed.iter().map(|t| self.clock.sample(t)).collect();
        if let Err(error) = running.record_samples(&anchors) {
            (self.progress)(Progress::NotSaved {
                label,
                error: &error,
            });
        }
        (self.progress)(Progress::Sampled {
            label,
            samples: &samples,
        });
        Ok(BlockResult {
            region,
            samples,
            evicted,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::os::unix::process::ExitStatusExt;
    use std::process::ExitStatus;
    use std::rc::Rc;
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;
    use std::time::Duration;

    use rand::SeedableRng;
    use rand::rngs::StdRng;

    use super::*;
    use crate::frame::Region;
    use crate::probe::fakes::{FakeClock, FakeScreen};
    use crate::probe::{Key, ProbeConfig, ProbeError};

    const SPOT: Region = Region {
        x: 40,
        y: 10,
        w: 2,
        h: 3,
    };

    type Log = Rc<RefCell<Vec<String>>>;
    /// Each block's recorded samples, in block order.
    type Recorded = Rc<RefCell<Vec<Vec<SampleTimes>>>>;

    /// A target that logs launches and drops, and sets the fake screen's
    /// delay while it runs (`None`: typing never shows).
    struct FakeTarget {
        label: &'static str,
        delay: Option<Duration>,
        /// How many `check_alive` calls succeed; `None`: all of them.
        alive_checks: Option<usize>,
        screen: Rc<RefCell<FakeScreen>>,
        log: Log,
        recorded: Recorded,
    }

    struct FakeRunning {
        label: &'static str,
        alive_checks: Option<usize>,
        log: Log,
        recorded: Recorded,
    }

    impl Launch for FakeTarget {
        type Running = FakeRunning;
        fn label(&self) -> &str {
            self.label
        }
        fn launch(&self, maximized: bool) -> Result<FakeRunning, TargetError> {
            assert!(maximized);
            self.screen.borrow_mut().delay = self.delay;
            self.log.borrow_mut().push(format!("launch {}", self.label));
            Ok(FakeRunning {
                label: self.label,
                alive_checks: self.alive_checks,
                log: Rc::clone(&self.log),
                recorded: Rc::clone(&self.recorded),
            })
        }
    }

    impl Alive for FakeRunning {
        fn check_alive(&mut self) -> Result<(), TargetError> {
            match &mut self.alive_checks {
                Some(0) => Err(TargetError::Exited {
                    name: "gone".into(),
                    status: ExitStatus::from_raw(0),
                }),
                Some(n) => {
                    *n -= 1;
                    Ok(())
                }
                None => Ok(()),
            }
        }

        fn record_samples(&mut self, samples: &[SampleTimes]) -> Result<(), TargetError> {
            self.recorded.borrow_mut().push(samples.to_vec());
            Ok(())
        }
    }

    impl Drop for FakeRunning {
        fn drop(&mut self) {
            self.log.borrow_mut().push(format!("drop {}", self.label));
        }
    }

    fn options(samples: usize) -> MeasureOptions {
        MeasureOptions {
            probe: ProbeConfig {
                samples,
                gap_min: Duration::ZERO,
                gap_max: Duration::ZERO,
                settle: Duration::ZERO,
                ..ProbeConfig::default()
            },
            settle: Duration::ZERO,
            maximized: true,
            calibration_attempts: 3,
        }
    }

    #[allow(clippy::unnecessary_wraps)] // reads better in sample lists
    fn ms(v: u64) -> Option<Duration> {
        Some(Duration::from_millis(v))
    }

    struct Rig {
        screen: Rc<RefCell<FakeScreen>>,
        source: crate::probe::fakes::FakeSource,
        keyboard: crate::probe::fakes::FakeKeyboard,
        log: Log,
        recorded: Recorded,
    }

    impl Rig {
        fn new() -> Self {
            let (screen, source, keyboard) = FakeScreen::new(SPOT, None).rig();
            Self {
                screen,
                source,
                keyboard,
                log: Log::default(),
                recorded: Recorded::default(),
            }
        }

        fn target(&self, label: &'static str, delay: Option<Duration>) -> FakeTarget {
            FakeTarget {
                label,
                delay,
                alive_checks: None,
                screen: Rc::clone(&self.screen),
                log: Rc::clone(&self.log),
                recorded: Rc::clone(&self.recorded),
            }
        }

        fn keys(&self) -> Vec<Key> {
            self.screen.borrow().log.clone()
        }
    }

    /// A source that counts the frames it hands out as evictions while `sampling`
    /// is set, and whose counter the test can also bump from outside sampling.
    struct EvictingSource {
        inner: crate::probe::fakes::FakeSource,
        evicted: Rc<std::cell::Cell<u64>>,
        sampling: Rc<std::cell::Cell<bool>>,
        during_sampling: Rc<std::cell::Cell<u64>>,
    }

    impl EvictingSource {
        fn tick(&self) {
            if self.sampling.get() {
                self.evicted.set(self.evicted.get() + 1);
                self.during_sampling.set(self.during_sampling.get() + 1);
            }
        }
    }

    impl FrameSource for EvictingSource {
        fn next_frame(
            &mut self,
            timeout: Duration,
        ) -> Result<Option<crate::frame::Frame>, ProbeError> {
            self.tick();
            self.inner.next_frame(timeout)
        }
        fn current(&mut self, timeout: Duration) -> Result<crate::frame::Frame, ProbeError> {
            self.tick();
            self.inner.current(timeout)
        }
        fn evicted_frames(&self) -> u64 {
            self.evicted.get()
        }
    }

    #[test]
    fn only_evictions_while_sampling_are_reported() {
        let mut rig = Rig::new();
        let (a, b) = (rig.target("a", ms(10)), rig.target("b", ms(20)));
        let evicted = Rc::new(std::cell::Cell::new(0));
        let sampling = Rc::new(std::cell::Cell::new(false));
        let during = Rc::new(std::cell::Cell::new(0));
        let mut source = EvictingSource {
            inner: rig.source,
            evicted: Rc::clone(&evicted),
            sampling: Rc::clone(&sampling),
            during_sampling: Rc::clone(&during),
        };
        let report = compare(
            &mut source,
            &mut rig.keyboard,
            &FakeClock::default(),
            (&a, &b),
            &options(4),
            &CompareOptions {
                blocks: 1,
                refresh_hz: 60.0,
            },
            &mut StdRng::seed_from_u64(1),
            &mut |p| match p {
                // Drops while launching and settling, and right before sampling.
                Progress::Launching { .. } => evicted.set(evicted.get() + 100),
                Progress::Calibrated { .. } => {
                    evicted.set(evicted.get() + 1000);
                    sampling.set(true);
                }
                // Drops at teardown.
                Progress::Sampled { .. } => {
                    sampling.set(false);
                    evicted.set(evicted.get() + 10_000);
                }
                Progress::Recalibrating { .. } | Progress::NotSaved { .. } => {}
            },
        )
        .unwrap();
        let total = during.get();
        assert!(total > 0, "sampling never read a frame");
        // `Calibrated` is reported before sampling begins and `Sampled` after
        // it ends, so their bumps and the launch bumps are outside the delta.
        assert_eq!(report.evicted_a + report.evicted_b, total);
        assert!(report.evicted_a > 0 && report.evicted_b > 0);
        assert!(report.evicted_a < 100 && report.evicted_b < 100);
    }

    /// `injected=<ns> seen=<ns>` as its two numbers.
    fn parse_sample_line(line: &str) -> (u64, u64) {
        let (injected, seen) = line.split_once(' ').unwrap();
        (
            injected.strip_prefix("injected=").unwrap().parse().unwrap(),
            seen.strip_prefix("seen=").unwrap().parse().unwrap(),
        )
    }

    #[test]
    fn samples_are_logged_in_the_monotonic_clock() {
        // The state `only_evictions_while_sampling_are_reported` builds: A and
        // B, one block each, on the fake screen and keyboard.
        let mut rig = Rig::new();
        let (a, b) = (rig.target("a", ms(10)), rig.target("b", ms(20)));
        let start = jetty_platform::monotonic_ns();
        let report = compare(
            &mut rig.source,
            &mut rig.keyboard,
            &FakeClock::default(),
            (&a, &b),
            &options(4),
            &CompareOptions {
                blocks: 1,
                refresh_hz: 60.0,
            },
            &mut StdRng::seed_from_u64(1),
            &mut |_| {},
        )
        .unwrap();
        let end = jetty_platform::monotonic_ns();
        let recorded = rig.recorded.borrow();
        assert_eq!(recorded.len(), 2, "one record per block: {recorded:?}");
        for (lines, samples) in recorded.iter().zip([&report.samples_a, &report.samples_b]) {
            assert_eq!(lines.len(), samples.len(), "one line per sample");
            for (line, sample) in lines.iter().zip(samples) {
                let (injected, seen) = parse_sample_line(&line.to_string());
                // The key was written during the run, on the trace's clock.
                assert!(
                    start <= injected && injected <= end,
                    "{start} {injected} {end}"
                );
                let logged = Duration::from_nanos(seen - injected);
                let latency = sample.unwrap();
                assert!(
                    logged.abs_diff(latency) <= Duration::from_micros(100),
                    "{logged:?} vs {latency:?}"
                );
            }
        }
    }

    #[test]
    fn a_timed_out_sample_is_logged_without_a_seen_time() {
        let line = SampleTimes {
            injected: 7,
            seen: None,
        };
        assert_eq!(line.to_string(), "injected=7 seen=none");
    }

    #[test]
    fn even_rounds_odd_counts_up() {
        assert_eq!(even(0), 0);
        assert_eq!(even(1), 2);
        assert_eq!(even(2), 2);
        assert_eq!(even(199), 200);
    }

    #[test]
    fn run_calibrates_samples_and_drops_target() {
        let mut rig = Rig::new();
        let target = rig.target("a", ms(12));
        let result = run(
            &mut rig.source,
            &mut rig.keyboard,
            &FakeClock::default(),
            &target,
            &options(5),
            &mut StdRng::seed_from_u64(1),
            &mut |_| {},
        )
        .unwrap();
        assert_eq!(result.region, SPOT);
        // Rounded up to even, so sampling ends on Backspace.
        assert_eq!(result.samples, vec![ms(12); 6]);
        let keys = rig.keys();
        assert_eq!(keys.len(), 6 + 6);
        assert_eq!(keys.last(), Some(&Key::Backspace));
        assert_eq!(*rig.log.borrow(), ["launch a", "drop a"]);
    }

    #[test]
    fn failed_calibration_types_nothing_more() {
        let mut rig = Rig::new();
        let target = rig.target("a", None);
        let err = run(
            &mut rig.source,
            &mut rig.keyboard,
            &FakeClock::default(),
            &target,
            &options(4),
            &mut StdRng::seed_from_u64(1),
            &mut |_| {},
        )
        .unwrap_err();
        assert!(matches!(
            err,
            MeasureError::Probe {
                source: ProbeError::NothingChanged,
                ..
            }
        ));
        assert_eq!(rig.keys(), [Key::Dot]);
        assert_eq!(*rig.log.borrow(), ["launch a", "drop a"]);
    }

    #[test]
    fn dead_target_is_never_typed_into() {
        let mut rig = Rig::new();
        let mut target = rig.target("a", ms(12));
        target.alive_checks = Some(0);
        let err = run(
            &mut rig.source,
            &mut rig.keyboard,
            &FakeClock::default(),
            &target,
            &options(4),
            &mut StdRng::seed_from_u64(1),
            &mut |_| {},
        )
        .unwrap_err();
        assert!(matches!(err, MeasureError::TargetExited { .. }), "{err:?}");
        assert_eq!(rig.keys(), []);
        assert_eq!(*rig.log.borrow(), ["launch a", "drop a"]);
    }

    #[test]
    fn target_exiting_mid_sampling_stops_typing() {
        // Alive for the checks before calibrating and before sampling, then
        // for 3 samples; the 4th check finds it gone (say Ctrl-C in its
        // window), so no 4th sample key is typed.
        let mut rig = Rig::new();
        let mut target = rig.target("a", ms(12));
        target.alive_checks = Some(2 + 3);
        let err = run(
            &mut rig.source,
            &mut rig.keyboard,
            &FakeClock::default(),
            &target,
            &options(10),
            &mut StdRng::seed_from_u64(1),
            &mut |_| {},
        )
        .unwrap_err();
        match err {
            MeasureError::TargetExited { label, source } => {
                assert_eq!(label, "a");
                assert_eq!(source.to_string(), "gone exited early (exit status: 0)");
            }
            other => panic!("expected TargetExited, got {other:?}"),
        }
        assert_eq!(rig.keys().len(), 6 + 3);
        assert_eq!(*rig.log.borrow(), ["launch a", "drop a"]);
    }

    const FAR: Region = Region {
        x: 80,
        y: 40,
        w: 2,
        h: 3,
    };

    #[test]
    fn calibration_is_retried_after_an_unstable_region() {
        // Pair 0 changes FAR, every later pair SPOT: attempt 1 (pairs 0-2)
        // disagrees, attempt 2 (pairs 3-5) finds SPOT.
        let mut rig = Rig::new();
        let mut spots = vec![SPOT; 50];
        spots[0] = FAR;
        rig.screen.borrow_mut().spots = spots;
        let target = rig.target("a", ms(12));
        let mut retries = Vec::new();
        let result = run(
            &mut rig.source,
            &mut rig.keyboard,
            &FakeClock::default(),
            &target,
            &options(4),
            &mut StdRng::seed_from_u64(1),
            &mut |p| {
                if let Progress::Recalibrating {
                    label,
                    attempt,
                    of,
                    cause,
                } = p
                {
                    retries.push(format!("{label} {attempt}/{of}: {cause}"));
                }
            },
        )
        .unwrap();
        assert_eq!(result.region, SPOT);
        assert_eq!(result.samples, vec![ms(12); 4]);
        assert_eq!(retries.len(), 1, "{retries:?}");
        assert!(retries[0].starts_with("a 2/3: "), "{retries:?}");
        assert!(retries[0].contains("don't overlap"), "{retries:?}");
        assert_eq!(rig.keys().len(), 6 + 6 + 4);
        assert_eq!(*rig.log.borrow(), ["launch a", "drop a"]);
    }

    #[test]
    fn calibration_gives_up_after_three_attempts() {
        let mut rig = Rig::new();
        rig.screen.borrow_mut().spots = vec![SPOT, FAR];
        let target = rig.target("a", ms(12));
        let mut retries = 0;
        let err = run(
            &mut rig.source,
            &mut rig.keyboard,
            &FakeClock::default(),
            &target,
            &options(4),
            &mut StdRng::seed_from_u64(1),
            &mut |p| {
                if matches!(p, Progress::Recalibrating { .. }) {
                    retries += 1;
                }
            },
        )
        .unwrap_err();
        assert!(
            matches!(
                err,
                MeasureError::Probe {
                    source: ProbeError::RoundsDisagree(_),
                    ..
                }
            ),
            "{err:?}"
        );
        assert_eq!(retries, 2);
        // Three attempts of three `.`/Backspace rounds, and no sampling.
        assert_eq!(rig.keys().len(), 3 * 6);
        assert_eq!(*rig.log.borrow(), ["launch a", "drop a"]);
    }

    #[test]
    fn calibration_is_not_retried_after_the_target_exits() {
        // Alive for attempt 1 only: attempt 2 must not start.
        let mut rig = Rig::new();
        rig.screen.borrow_mut().spots = vec![SPOT, FAR];
        let mut target = rig.target("a", ms(12));
        target.alive_checks = Some(1);
        let err = run(
            &mut rig.source,
            &mut rig.keyboard,
            &FakeClock::default(),
            &target,
            &options(4),
            &mut StdRng::seed_from_u64(1),
            &mut |_| {},
        )
        .unwrap_err();
        assert!(matches!(err, MeasureError::TargetExited { .. }), "{err:?}");
        assert_eq!(rig.keys().len(), 6);
    }

    #[test]
    fn cancel_before_launch_starts_nothing() {
        let mut rig = Rig::new();
        let target = rig.target("a", ms(12));
        let mut opts = options(4);
        opts.probe.cancel = Some(Arc::new(AtomicBool::new(true)));
        let err = compare(
            &mut rig.source,
            &mut rig.keyboard,
            &FakeClock::default(),
            (&target, &target),
            &opts,
            &CompareOptions {
                blocks: 2,
                refresh_hz: 60.0,
            },
            &mut StdRng::seed_from_u64(1),
            &mut |_| {},
        )
        .unwrap_err();
        assert!(err.is_cancelled());
        assert_eq!(*rig.log.borrow(), [] as [&str; 0]);
        assert_eq!(rig.keys(), []);
    }

    #[test]
    fn compare_alternates_fresh_targets_per_block() {
        let mut rig = Rig::new();
        let (a, b) = (rig.target("a", ms(10)), rig.target("b", ms(20)));
        let mut launched = Vec::new();
        let report = compare(
            &mut rig.source,
            &mut rig.keyboard,
            &FakeClock::default(),
            (&a, &b),
            &options(3),
            &CompareOptions {
                blocks: 2,
                refresh_hz: 60.0,
            },
            &mut StdRng::seed_from_u64(1),
            &mut |p| {
                if let Progress::Launching { label, block, of } = p {
                    launched.push(format!("{label} {block}/{of}"));
                }
            },
        )
        .unwrap();
        assert_eq!(
            *rig.log.borrow(),
            [
                "launch a", "drop a", "launch b", "drop b", "launch a", "drop a", "launch b",
                "drop b"
            ]
        );
        assert_eq!(launched, ["a 1/4", "b 2/4", "a 3/4", "b 4/4"]);
        assert_eq!(report.samples_a, vec![ms(10); 8]);
        assert_eq!(report.samples_b, vec![ms(20); 8]);
        assert!((report.a.p50_ms - 10.0).abs() < 1e-9);
        assert!((report.b.p50_ms - 20.0).abs() < 1e-9);
        assert_eq!(
            report.gate,
            gate::evaluate(&report.samples_a, &report.samples_b, 60.0)
        );
        assert!((report.gate.delta_p50_ms - 10.0).abs() < 1e-9);
    }

    #[test]
    fn compare_gate_fails_when_b_is_a_frame_slower() {
        let mut rig = Rig::new();
        let (a, b) = (rig.target("a", ms(10)), rig.target("b", ms(30)));
        let report = compare(
            &mut rig.source,
            &mut rig.keyboard,
            &FakeClock::default(),
            (&a, &b),
            &options(2),
            &CompareOptions {
                blocks: 1,
                refresh_hz: 60.0,
            },
            &mut StdRng::seed_from_u64(1),
            &mut |_| {},
        )
        .unwrap();
        assert!((report.gate.delta_p50_ms - 20.0).abs() < 1e-9);
        assert!(
            report
                .gate
                .failures
                .iter()
                .any(|f| matches!(f, gate::GateFailure::Slower { .. })),
            "{:?}",
            report.gate.failures
        );
    }

    #[test]
    fn compare_gate_fails_when_b_misses_a_third_of_its_keys() {
        // B is as fast as A when it responds, but every 3rd key never shows.
        let mut rig = Rig::new();
        let (a, b) = (rig.target("a", ms(12)), rig.target("b", ms(12)));
        let screen = Rc::clone(&rig.screen);
        let report = compare(
            &mut rig.source,
            &mut rig.keyboard,
            &FakeClock::default(),
            (&a, &b),
            &options(30),
            &CompareOptions {
                blocks: 1,
                refresh_hz: 60.0,
            },
            &mut StdRng::seed_from_u64(1),
            &mut |p| {
                if let Progress::Calibrated { label, .. } = p {
                    screen.borrow_mut().drop_every = (label == "b").then_some(3);
                }
            },
        )
        .unwrap();
        assert_eq!(report.b.timeouts, 10);
        assert!(
            report
                .gate
                .failures
                .contains(&gate::GateFailure::TooManyTimeouts {
                    side: gate::Side::B,
                    timeouts: 10,
                    total: 30,
                }),
            "{:?}",
            report.gate.failures
        );
    }
}
