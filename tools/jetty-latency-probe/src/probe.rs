//! The measurement algorithm: calibration and sampling over two ports.
//!
//! [`FrameSource`] supplies captured frames and [`Keyboard`] injects keys. The
//! algorithm only sees these traits, so it is tested with fakes; the real
//! adapters (screencast capture, virtual keyboard) live in other modules and
//! are wired together by the composition root (`main.rs` and `linux.rs`).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use rand::Rng;

use crate::frame::{Frame, Region, diff_bbox, region_differs};

mod error;

pub use error::{KeyboardError, ProbeError, SourceError};

/// Port: a stream of captured frames of the screen.
///
/// Contract for implementations:
/// - Both methods block the calling thread for at most about `timeout`.
/// - [`next_frame`](FrameSource::next_frame) returns frames in arrival order
///   and never returns a frame twice; every frame it returns is newer than any
///   frame returned before by either method.
/// - [`current`](FrameSource::current) returns the most recent frame. When
///   nothing newer has arrived (an idle screen, where compositors send no
///   frames), that may be a copy of a frame already returned, with its
///   original `captured_at`.
/// - `captured_at` is the instant the frame arrived in this process, on the
///   same clock as [`Keyboard::tap`].
/// - Errors mean the source is broken (stream gone, bad format), not that no
///   frame arrived; the probe aborts on them.
/// - The probe calls it from one thread only; it need not be `Send` or `Sync`.
pub trait FrameSource {
    /// Blocks up to `timeout` for a frame newer than any previously returned.
    ///
    /// Returns `Ok(None)` on timeout. A zero `timeout` returns an already
    /// queued frame, if any, without waiting.
    ///
    /// # Errors
    /// [`ProbeError::Source`] if the capture stream failed.
    fn next_frame(&mut self, timeout: Duration) -> Result<Option<Frame>, ProbeError>;

    /// Discards queued frames and returns the most recent one (waits up to
    /// `timeout` if none has arrived yet).
    ///
    /// If no frame arrived since the last call to either method, this is a
    /// copy of the most recent frame already returned (same `captured_at`).
    ///
    /// # Errors
    /// [`ProbeError::Source`] if the capture stream failed or no frame ever
    /// arrived within `timeout`.
    fn current(&mut self, timeout: Duration) -> Result<Frame, ProbeError>;

    /// How many frames the source has dropped so far because the probe fell
    /// behind (a drop-oldest queue). Sources that never drop report 0.
    fn evicted_frames(&self) -> u64 {
        0
    }
}

/// The only keys the probe ever types.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    /// `.`: a visible, harmless character.
    Dot,
    /// Backspace: erases the `.` again.
    Backspace,
}

/// Port: a keyboard that types into whatever window has focus.
///
/// Contract for implementations:
/// - [`tap`](Keyboard::tap) presses and releases the key and flushes both
///   events as one unit, so no key is ever left held, even if the probe stops
///   right after a tap.
/// - It blocks only as long as writing the events takes.
/// - The probe calls it from one thread only; it need not be `Send` or `Sync`.
pub trait Keyboard {
    /// Press + release + sync as one unit; returns the instant just before the
    /// press was written.
    ///
    /// # Errors
    /// [`ProbeError::Keyboard`] if the events could not be written.
    fn tap(&mut self, key: Key) -> Result<Instant, ProbeError>;
}

/// One sample's two ends, on the clock of [`Keyboard::tap`] and
/// [`Frame::captured_at`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimedSample {
    /// The instant [`Keyboard::tap`] returned: just before the key was written.
    pub injected: Instant,
    /// The `captured_at` of the first frame whose region changed; `None` for a
    /// timeout.
    pub seen: Option<Instant>,
}

impl TimedSample {
    /// The sample's latency (`seen - injected`), or `None` for a timeout.
    #[must_use]
    pub fn latency(&self) -> Option<Duration> {
        self.seen
            .map(|seen| seen.saturating_duration_since(self.injected))
    }
}

/// Tuning for a probe run.
#[derive(Debug, Clone)]
pub struct ProbeConfig {
    /// Number of samples to take.
    pub samples: usize,
    /// Shortest random pause before each sample.
    pub gap_min: Duration,
    /// Longest random pause before each sample.
    pub gap_max: Duration,
    /// How long to wait for a change before counting a timeout.
    pub timeout: Duration,
    /// Calibration rounds; at least one is always run.
    pub calibration_rounds: usize,
    /// Largest share of the screen (0..=1) the calibrated region may cover.
    pub max_region_fraction: f64,
    /// Quiet time around each calibration round, letting the screen settle.
    pub settle: Duration,
    /// When set to `true`, the probe stops before typing anything further and
    /// returns [`ProbeError::Cancelled`].
    pub cancel: Option<Arc<AtomicBool>>,
    /// Sampling stops with [`ProbeError::TargetUnresponsive`] after this many
    /// timeouts in a row (a success resets the count), since the target has
    /// likely crashed or lost focus and keys may be going elsewhere. Fewer
    /// timeouts in a row are recorded as usual. `0` disables the check.
    pub max_consecutive_timeouts: usize,
}

impl Default for ProbeConfig {
    fn default() -> Self {
        Self {
            samples: 200,
            gap_min: Duration::from_millis(50),
            gap_max: Duration::from_millis(150),
            timeout: Duration::from_millis(500),
            calibration_rounds: 3,
            max_region_fraction: 0.05,
            settle: Duration::from_millis(300),
            cancel: None,
            max_consecutive_timeouts: 5,
        }
    }
}

/// Port: time. The probe reads the clock and pauses only through this, so a
/// test can run its waits without sleeping.
pub trait Clock {
    /// The current instant.
    fn now(&self) -> Instant;
    /// Blocks the calling thread for `duration`.
    fn sleep(&self, duration: Duration);
}

/// [`Clock`] over the operating system's monotonic clock and `thread::sleep`.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn sleep(&self, duration: Duration) {
        std::thread::sleep(duration);
    }
}

/// The measurement algorithm, borrowing its three ports for one run.
pub struct Probe<'a, S: FrameSource, K: Keyboard, C: Clock> {
    /// Where frames come from.
    pub source: &'a mut S,
    /// Where keys go.
    pub keyboard: &'a mut K,
    /// Where time comes from.
    pub clock: &'a C,
    /// Tuning.
    pub config: ProbeConfig,
}

impl<S: FrameSource, K: Keyboard, C: Clock> Probe<'_, S, K, C> {
    /// Finds the screen region that typing changes.
    ///
    /// Each of the `calibration_rounds` rounds waits `settle`, grabs the
    /// current frame, types `.`, waits up to `timeout` for the first frame
    /// that differs, records the changed box, then types Backspace and drains
    /// frames for `settle`. The result is the union of the boxes.
    ///
    /// Then comes a quiet check: without typing, it takes the current frame
    /// and watches frames for `settle`. If anything inside the region changes,
    /// the region isn't (only) the typed text. It could be a spinner, progress
    /// bar or clock that changed first in every round and so produced stable,
    /// overlapping boxes. Changes elsewhere on screen are ignored, so an
    /// animated desktop panel can't fail calibration. A change that happens
    /// only in step with typing can't be told apart from the typed text.
    ///
    /// Safety: if a round sees no change, nothing more is typed (not even
    /// Backspace), since the `.` may have gone to an unknown window.
    ///
    /// # Errors
    /// - [`ProbeError::NothingChanged`] if a round saw no change.
    /// - [`ProbeError::RoundsDisagree`] if two rounds' boxes don't overlap.
    /// - [`ProbeError::ChangedWithoutTyping`] if the region changed during the
    ///   quiet check.
    /// - [`ProbeError::RegionTooLarge`] if the union covers more than
    ///   `max_region_fraction` of the screen.
    /// - [`ProbeError::Cancelled`] if the cancel flag was set before a round.
    /// - Port errors, unchanged.
    pub fn calibrate(&mut self) -> Result<Region, ProbeError> {
        let rounds = self.config.calibration_rounds.max(1);
        let mut boxes: Vec<Region> = Vec::with_capacity(rounds);
        let mut screen_pixels = 0;
        for _ in 0..rounds {
            self.clock.sleep(self.config.settle);
            self.check_cancel()?;
            let before = self.source.current(self.config.timeout)?;
            screen_pixels = u64::from(before.width) * u64::from(before.height);
            let t0 = self.keyboard.tap(Key::Dot)?;
            let Some(bbox) = self.wait_for(t0, before, diff_bbox)? else {
                return Err(ProbeError::NothingChanged);
            };
            boxes.push(bbox);
            self.keyboard.tap(Key::Backspace)?;
            self.drain(self.config.settle)?;
        }

        let stable = boxes
            .iter()
            .enumerate()
            .all(|(i, a)| boxes[i + 1..].iter().all(|b| a.overlaps(b)));
        if !stable {
            return Err(ProbeError::RoundsDisagree(boxes));
        }
        // At least one round ran and every round pushed a box, so `reduce` is
        // `Some`; the fallback error is unreachable but avoids a panic path.
        let union = boxes
            .into_iter()
            .reduce(|a, b| a.union(&b))
            .ok_or(ProbeError::NothingChanged)?;
        #[expect(
            clippy::cast_precision_loss,
            reason = "pixel counts are far below 2^52, so the conversion is exact"
        )]
        let fraction = union.area() as f64 / screen_pixels as f64;
        if fraction > self.config.max_region_fraction {
            return Err(ProbeError::RegionTooLarge(fraction * 100.0));
        }
        if self.changes_without_typing(union)? {
            return Err(ProbeError::ChangedWithoutTyping(union));
        }
        Ok(union)
    }

    /// Quiet check: true if `region` changes within `settle` while nothing is
    /// typed. Polls at least once, so even a zero `settle` looks at the frame
    /// that is queued.
    fn changes_without_typing(&mut self, region: Region) -> Result<bool, ProbeError> {
        let reference = self.source.current(self.config.timeout)?;
        let deadline = self.clock.now() + self.config.settle;
        loop {
            let remaining = deadline.saturating_duration_since(self.clock.now());
            let Some(frame) = self.source.next_frame(remaining)? else {
                return Ok(false);
            };
            if region_differs(&reference, &frame, region) {
                return Ok(true);
            }
            if self.clock.now() >= deadline {
                return Ok(false);
            }
        }
    }

    /// Alternates Dot/Backspace; returns one entry per sample (None = timeout).
    ///
    /// Before each sample it pauses a uniform random gap in
    /// `[gap_min, gap_max]`, then grabs the current frame, which also discards
    /// late frames from an earlier timed-out sample. The latency runs from the
    /// tap to the first frame stamped at or after the tap whose pixels inside
    /// `region` differ; changes outside `region` are ignored, and a frame
    /// stamped before the tap only replaces the reference frame. A sample with no such frame within
    /// `timeout` is recorded as `None`, never dropped, unless
    /// `max_consecutive_timeouts` of them come in a row: then sampling stops,
    /// as the target is no longer reacting and keys may be going elsewhere.
    ///
    /// Call this only after [`calibrate`](Self::calibrate) has succeeded.
    /// [`sample_while`](Self::sample_while) does the same, but also stops as
    /// soon as the target is gone.
    ///
    /// # Errors
    /// - [`ProbeError::Cancelled`] if the cancel flag was set before a sample;
    ///   nothing further is typed.
    /// - [`ProbeError::TargetUnresponsive`] right after the
    ///   `max_consecutive_timeouts`-th timeout in a row; nothing further is
    ///   typed.
    /// - Port errors, unchanged.
    pub fn sample(
        &mut self,
        region: Region,
        rng: &mut impl Rng,
    ) -> Result<Vec<Option<Duration>>, ProbeError> {
        self.sample_while(region, rng, &mut || true)
    }

    /// [`sample`](Self::sample) with a liveness guard: `alive` is called
    /// immediately before each tap, and when it returns `false` sampling
    /// stops without typing that key, since the key would go to whichever
    /// window has focus now.
    ///
    /// # Errors
    /// As for [`sample`](Self::sample), plus [`ProbeError::TargetGone`] when
    /// `alive` returns `false`.
    pub fn sample_while(
        &mut self,
        region: Region,
        rng: &mut impl Rng,
        alive: &mut dyn FnMut() -> bool,
    ) -> Result<Vec<Option<Duration>>, ProbeError> {
        let samples = self.sample_timed(region, rng, alive)?;
        Ok(samples.iter().map(TimedSample::latency).collect())
    }

    /// [`sample_while`](Self::sample_while), keeping each sample's two ends:
    /// the instant the key was written and the instant its change was seen.
    ///
    /// # Errors
    /// As for [`sample_while`](Self::sample_while).
    pub fn sample_timed(
        &mut self,
        region: Region,
        rng: &mut impl Rng,
        alive: &mut dyn FnMut() -> bool,
    ) -> Result<Vec<TimedSample>, ProbeError> {
        let mut samples = Vec::with_capacity(self.config.samples);
        let mut timeouts_in_a_row = 0;
        for i in 0..self.config.samples {
            self.clock
                .sleep(random_gap(self.config.gap_min, self.config.gap_max, rng));
            self.check_cancel()?;
            let key = if i % 2 == 0 { Key::Dot } else { Key::Backspace };
            let before = self.source.current(self.config.timeout)?;
            if !alive() {
                return Err(ProbeError::TargetGone);
            }
            let injected = self.keyboard.tap(key)?;
            let seen = self.wait_for(injected, before, |reference, f| {
                region_differs(reference, f, region).then_some(f.captured_at)
            })?;
            timeouts_in_a_row = if seen.is_some() {
                0
            } else {
                timeouts_in_a_row + 1
            };
            let limit = self.config.max_consecutive_timeouts;
            if limit > 0 && timeouts_in_a_row >= limit {
                return Err(ProbeError::TargetUnresponsive(timeouts_in_a_row));
            }
            samples.push(TimedSample { injected, seen });
        }
        Ok(samples)
    }

    /// Returns `Err(Cancelled)` if the cancel flag is set.
    fn check_cancel(&self) -> Result<(), ProbeError> {
        // A lone flag guarding no other data: relaxed ordering is enough.
        let cancelled = self
            .config
            .cancel
            .as_ref()
            .is_some_and(|c| c.load(Ordering::Relaxed));
        if cancelled {
            Err(ProbeError::Cancelled)
        } else {
            Ok(())
        }
    }

    /// Feeds frames to `matches(reference, frame)` until it returns `Some`,
    /// or until `timeout` (measured from `t0`) has passed, giving `None`.
    ///
    /// `reference` starts as `before`, the frame taken just before the tap. A
    /// frame stamped before `t0` can't be a response to the tap (it was
    /// rendered earlier and delivered late), so it isn't offered to `matches`:
    /// it becomes the new reference, and the wait goes on.
    ///
    /// The deadline has passed when the source has nothing more within the
    /// remaining time, when a frame is stamped after it (so a late change is
    /// never measured as a latency above `timeout`), or when the wall clock
    /// passes it after a non-matching frame (so a flood of frames can't keep
    /// the wait going). At least one `next_frame` call is made, so a frame
    /// already queued is still seen if this thread stalled past the deadline.
    fn wait_for<T>(
        &mut self,
        t0: Instant,
        before: Frame,
        mut matches: impl FnMut(&Frame, &Frame) -> Option<T>,
    ) -> Result<Option<T>, ProbeError> {
        let deadline = t0 + self.config.timeout;
        let mut reference = before;
        loop {
            let remaining = deadline.saturating_duration_since(self.clock.now());
            let Some(frame) = self.source.next_frame(remaining)? else {
                return Ok(None);
            };
            if frame.captured_at > deadline {
                return Ok(None);
            }
            if frame.captured_at < t0 {
                reference = frame;
            } else if let Some(found) = matches(&reference, &frame) {
                return Ok(Some(found));
            }
            if self.clock.now() >= deadline {
                return Ok(None);
            }
        }
    }

    /// Discards frames for `period`, returning early if the source goes quiet.
    fn drain(&mut self, period: Duration) -> Result<(), ProbeError> {
        let deadline = self.clock.now() + period;
        loop {
            let remaining = deadline.saturating_duration_since(self.clock.now());
            if remaining.is_zero() || self.source.next_frame(remaining)?.is_none() {
                return Ok(());
            }
        }
    }
}

/// A uniform random pause in `[min, max]` (bounds in either order), at
/// microsecond resolution.
fn random_gap(min: Duration, max: Duration, rng: &mut impl Rng) -> Duration {
    let micros = |d: Duration| u64::try_from(d.as_micros()).unwrap_or(u64::MAX);
    let (lo, hi) = (micros(min.min(max)), micros(min.max(max)));
    Duration::from_micros(rng.random_range(lo..=hi))
}

#[cfg(test)]
pub(crate) mod fakes;

#[cfg(test)]
mod tests {
    use super::fakes::{FakeClock, FakeScreen, HEIGHT, NOISE, WIDTH};
    use super::*;
    use rand::SeedableRng;
    use rand::rngs::StdRng;

    const SPOT: Region = Region {
        x: 40,
        y: 10,
        w: 2,
        h: 3,
    };
    const DELAY: Duration = Duration::from_millis(12);

    /// A config that never sleeps.
    fn config(samples: usize) -> ProbeConfig {
        ProbeConfig {
            samples,
            gap_min: Duration::ZERO,
            gap_max: Duration::ZERO,
            settle: Duration::ZERO,
            ..ProbeConfig::default()
        }
    }

    fn rng() -> StdRng {
        StdRng::seed_from_u64(7)
    }

    #[test]
    fn calibration_finds_typed_region() {
        let (screen, mut source, mut keyboard) = FakeScreen::new(SPOT, Some(DELAY)).rig();
        let mut probe = Probe {
            source: &mut source,
            keyboard: &mut keyboard,
            clock: &FakeClock::default(),
            config: config(0),
        };
        assert_eq!(probe.calibrate().unwrap(), SPOT);
        // Every round types a `.` and erases it again.
        let log = &screen.borrow().log;
        assert_eq!(log.len(), 6);
        assert!(log.chunks(2).all(|pair| pair == [Key::Dot, Key::Backspace]));
    }

    #[test]
    fn calibration_fails_when_nothing_changes() {
        let (screen, mut source, mut keyboard) = FakeScreen::new(SPOT, None).rig();
        let mut probe = Probe {
            source: &mut source,
            keyboard: &mut keyboard,
            clock: &FakeClock::default(),
            config: config(0),
        };
        assert!(matches!(probe.calibrate(), Err(ProbeError::NothingChanged)));
        assert_eq!(screen.borrow().log, [Key::Dot]);
    }

    const FAR: Region = Region {
        x: 80,
        y: 40,
        w: 2,
        h: 3,
    };

    #[test]
    fn calibration_rejects_rounds_that_disagree_and_names_the_boxes() {
        let mut fake = FakeScreen::new(SPOT, Some(DELAY));
        fake.spots.push(FAR);
        let (_screen, mut source, mut keyboard) = fake.rig();
        let mut probe = Probe {
            source: &mut source,
            keyboard: &mut keyboard,
            clock: &FakeClock::default(),
            config: config(0),
        };
        let err = probe.calibrate().unwrap_err();
        match &err {
            ProbeError::RoundsDisagree(boxes) => assert_eq!(boxes, &[SPOT, FAR, SPOT]),
            other => panic!("expected RoundsDisagree, got {other:?}"),
        }
        let msg = err.to_string();
        assert!(msg.contains("2x3 at (40, 10)"), "{msg}");
        assert!(msg.contains("2x3 at (80, 40)"), "{msg}");
        assert!(msg.contains("don't overlap"), "{msg}");
    }

    #[test]
    fn only_failures_after_which_the_target_reacted_allow_typing_again() {
        assert!(ProbeError::RoundsDisagree(vec![SPOT, FAR]).target_reacted());
        assert!(ProbeError::ChangedWithoutTyping(SPOT).target_reacted());
        assert!(ProbeError::RegionTooLarge(10.0).target_reacted());
        assert!(!ProbeError::NothingChanged.target_reacted());
        assert!(!ProbeError::Cancelled.target_reacted());
        assert!(!ProbeError::from(SourceError::Stopped).target_reacted());
        assert!(
            !ProbeError::from(KeyboardError::Write(std::io::ErrorKind::BrokenPipe.into()))
                .target_reacted()
        );
        assert!(!ProbeError::TargetGone.target_reacted());
        assert!(!ProbeError::TargetUnresponsive(5).target_reacted());
    }

    #[test]
    fn calibration_rejects_large_region() {
        // 25 x 20 = 500 pixels = 10% of the 100 x 50 screen.
        let big = Region {
            x: 10,
            y: 10,
            w: 25,
            h: 20,
        };
        assert_eq!(big.area() * 10, u64::from(WIDTH * HEIGHT));
        let (_screen, mut source, mut keyboard) = FakeScreen::new(big, Some(DELAY)).rig();
        let mut probe = Probe {
            source: &mut source,
            keyboard: &mut keyboard,
            clock: &FakeClock::default(),
            config: config(0),
        };
        match probe.calibrate() {
            Err(ProbeError::RegionTooLarge(pct)) => assert!((pct - 10.0).abs() < 1e-9),
            other => panic!("expected RegionTooLarge, got {other:?}"),
        }
    }

    #[test]
    fn sample_measures_injected_delay() {
        let (_screen, mut source, mut keyboard) = FakeScreen::new(SPOT, Some(DELAY)).rig();
        let mut probe = Probe {
            source: &mut source,
            keyboard: &mut keyboard,
            clock: &FakeClock::default(),
            config: config(10),
        };
        let samples = probe.sample(SPOT, &mut rng()).unwrap();
        assert_eq!(samples, vec![Some(DELAY); 10]);
    }

    #[test]
    fn sample_timeout_is_counted_not_dropped() {
        let mut fake = FakeScreen::new(SPOT, Some(DELAY));
        fake.drop_every = Some(3);
        let (_screen, mut source, mut keyboard) = fake.rig();
        let mut probe = Probe {
            source: &mut source,
            keyboard: &mut keyboard,
            clock: &FakeClock::default(),
            config: config(9),
        };
        let samples = probe.sample(SPOT, &mut rng()).unwrap();
        assert_eq!(samples.len(), 9);
        assert_eq!(samples.iter().filter(|s| s.is_none()).count(), 3);
        for (i, s) in samples.iter().enumerate() {
            let expected = if (i + 1).is_multiple_of(3) {
                None
            } else {
                Some(DELAY)
            };
            assert_eq!(*s, expected, "sample {i}");
        }
    }

    #[test]
    fn noise_outside_region_is_ignored() {
        let mut fake = FakeScreen::new(SPOT, Some(DELAY));
        fake.noise = true;
        assert!(!NOISE.overlaps(&SPOT));
        let (_screen, mut source, mut keyboard) = fake.rig();
        let mut probe = Probe {
            source: &mut source,
            keyboard: &mut keyboard,
            clock: &FakeClock::default(),
            config: config(6),
        };
        let samples = probe.sample(SPOT, &mut rng()).unwrap();
        assert_eq!(samples, vec![Some(DELAY); 6]);
    }

    #[test]
    fn samples_alternate_dot_and_backspace() {
        let (screen, mut source, mut keyboard) = FakeScreen::new(SPOT, Some(DELAY)).rig();
        let mut probe = Probe {
            source: &mut source,
            keyboard: &mut keyboard,
            clock: &FakeClock::default(),
            config: config(5),
        };
        probe.sample(SPOT, &mut rng()).unwrap();
        assert_eq!(
            screen.borrow().log,
            [Key::Dot, Key::Backspace, Key::Dot, Key::Backspace, Key::Dot]
        );
    }

    #[test]
    fn cancel_stops_sampling() {
        let cancel = Arc::new(AtomicBool::new(true));
        let (screen, mut source, mut keyboard) = FakeScreen::new(SPOT, Some(DELAY)).rig();
        let mut probe = Probe {
            source: &mut source,
            keyboard: &mut keyboard,
            clock: &FakeClock::default(),
            config: ProbeConfig {
                cancel: Some(Arc::clone(&cancel)),
                ..config(5)
            },
        };
        assert!(matches!(
            probe.sample(SPOT, &mut rng()),
            Err(ProbeError::Cancelled)
        ));
        assert_eq!(screen.borrow().log, []);
    }

    #[test]
    fn cancel_stops_calibration() {
        let cancel = Arc::new(AtomicBool::new(true));
        let (screen, mut source, mut keyboard) = FakeScreen::new(SPOT, Some(DELAY)).rig();
        let mut probe = Probe {
            source: &mut source,
            keyboard: &mut keyboard,
            clock: &FakeClock::default(),
            config: ProbeConfig {
                cancel: Some(cancel),
                ..config(0)
            },
        };
        assert!(matches!(probe.calibrate(), Err(ProbeError::Cancelled)));
        assert_eq!(screen.borrow().log, []);
    }

    #[test]
    fn unresponsive_target_stops_typing() {
        // Calibration succeeds, then the target stops reacting (crashed, or
        // focus moved): typing must stop after N consecutive timeouts.
        let (screen, mut source, mut keyboard) = FakeScreen::new(SPOT, Some(DELAY)).rig();
        let mut probe = Probe {
            source: &mut source,
            keyboard: &mut keyboard,
            clock: &FakeClock::default(),
            config: config(20),
        };
        let region = probe.calibrate().unwrap();
        screen.borrow_mut().delay = None;
        let n = probe.config.max_consecutive_timeouts;
        assert_eq!(n, 5);
        assert!(matches!(
            probe.sample(region, &mut rng()),
            Err(ProbeError::TargetUnresponsive(5))
        ));
        assert_eq!(screen.borrow().log.len(), 6 + n);
    }

    #[test]
    fn target_gone_stops_typing_before_the_next_tap() {
        // The target exits after 3 samples: the guard, checked right before
        // each tap, stops sampling with no further key.
        let (screen, mut source, mut keyboard) = FakeScreen::new(SPOT, Some(DELAY)).rig();
        let mut probe = Probe {
            source: &mut source,
            keyboard: &mut keyboard,
            clock: &FakeClock::default(),
            config: config(10),
        };
        let region = probe.calibrate().unwrap();
        let mut checks = 0;
        let mut alive = || {
            checks += 1;
            checks <= 3
        };
        assert!(matches!(
            probe.sample_while(region, &mut rng(), &mut alive),
            Err(ProbeError::TargetGone)
        ));
        assert_eq!(checks, 4);
        assert_eq!(screen.borrow().log.len(), 6 + 3);
    }

    #[test]
    fn target_gone_before_first_sample_types_nothing() {
        let (screen, mut source, mut keyboard) = FakeScreen::new(SPOT, Some(DELAY)).rig();
        let mut probe = Probe {
            source: &mut source,
            keyboard: &mut keyboard,
            clock: &FakeClock::default(),
            config: config(4),
        };
        assert!(matches!(
            probe.sample_while(SPOT, &mut rng(), &mut || false),
            Err(ProbeError::TargetGone)
        ));
        assert_eq!(screen.borrow().log, []);
    }

    #[test]
    fn success_resets_consecutive_timeouts() {
        // Pairs of timeouts separated by successes never reach 3 in a row.
        let mut fake = FakeScreen::new(SPOT, Some(DELAY));
        let late = Duration::from_millis(600);
        fake.slow_taps = [0, 1, 3, 4, 6, 7].map(|i| (i, late)).to_vec();
        let (_screen, mut source, mut keyboard) = fake.rig();
        let mut probe = Probe {
            source: &mut source,
            keyboard: &mut keyboard,
            clock: &FakeClock::default(),
            config: ProbeConfig {
                max_consecutive_timeouts: 3,
                ..config(9)
            },
        };
        let samples = probe.sample(SPOT, &mut rng()).unwrap();
        assert_eq!(samples.len(), 9);
        assert_eq!(samples.iter().filter(|s| s.is_none()).count(), 6);
    }

    #[test]
    fn consecutive_timeouts_at_limit_stop_sampling() {
        let mut fake = FakeScreen::new(SPOT, Some(DELAY));
        let late = Duration::from_millis(600);
        fake.slow_taps = [2, 3, 4].map(|i| (i, late)).to_vec();
        let (screen, mut source, mut keyboard) = fake.rig();
        let mut probe = Probe {
            source: &mut source,
            keyboard: &mut keyboard,
            clock: &FakeClock::default(),
            config: ProbeConfig {
                max_consecutive_timeouts: 3,
                ..config(9)
            },
        };
        assert!(matches!(
            probe.sample(SPOT, &mut rng()),
            Err(ProbeError::TargetUnresponsive(3))
        ));
        assert_eq!(screen.borrow().log.len(), 5);
    }

    #[test]
    fn random_gap_stays_within_bounds() {
        let mut rng = rng();
        let (lo, hi) = (Duration::from_millis(50), Duration::from_millis(150));
        for _ in 0..1000 {
            let gap = random_gap(lo, hi, &mut rng);
            assert!((lo..=hi).contains(&gap), "{gap:?}");
        }
        let fixed = Duration::from_millis(80);
        assert_eq!(random_gap(fixed, fixed, &mut rng), fixed);
        // Swapped bounds are tolerated rather than panicking.
        assert!((lo..=hi).contains(&random_gap(hi, lo, &mut rng)));
    }

    #[test]
    fn calibration_rejects_region_that_changes_without_typing() {
        // A ticking pixel changes before every `.` shows, so each round's
        // first diff is the ticker; only the quiet check can catch it.
        let mut fake = FakeScreen::new(SPOT, Some(DELAY));
        fake.ticking = true;
        let (_screen, mut source, mut keyboard) = fake.rig();
        let mut probe = Probe {
            source: &mut source,
            keyboard: &mut keyboard,
            clock: &FakeClock::default(),
            config: config(0),
        };
        let err = probe.calibrate().unwrap_err();
        assert!(
            matches!(err, ProbeError::ChangedWithoutTyping(r) if r == NOISE),
            "{err:?}"
        );
        assert!(err.to_string().contains("while nothing was typed"), "{err}");
    }

    #[test]
    fn late_change_is_timeout_and_next_sample_is_fresh() {
        // Tap 0 shows after 600 ms, past the 500 ms timeout. It must count as
        // a timeout, and must not leak into (or block) the next samples.
        let mut fake = FakeScreen::new(SPOT, Some(DELAY));
        fake.slow_taps = vec![(0, Duration::from_millis(600))];
        let (_screen, mut source, mut keyboard) = fake.rig();
        let mut probe = Probe {
            source: &mut source,
            keyboard: &mut keyboard,
            clock: &FakeClock::default(),
            config: config(3),
        };
        assert_eq!(probe.config.timeout, Duration::from_millis(500));
        let samples = probe.sample(SPOT, &mut rng()).unwrap();
        assert_eq!(samples, [None, Some(DELAY), Some(DELAY)]);
    }

    #[test]
    fn change_stamped_after_deadline_is_timeout() {
        // The probe stalls 1 s after tap 0, so the 600 ms change has already
        // arrived when it polls; its stamp is past the deadline all the same.
        let mut fake = FakeScreen::new(SPOT, Some(DELAY));
        fake.lagged_taps = vec![(0, Duration::from_secs(1))];
        fake.slow_taps = vec![(0, Duration::from_millis(600))];
        let (_screen, mut source, mut keyboard) = fake.rig();
        let mut probe = Probe {
            source: &mut source,
            keyboard: &mut keyboard,
            clock: &FakeClock::default(),
            config: config(2),
        };
        let samples = probe.sample(SPOT, &mut rng()).unwrap();
        assert_eq!(samples, [None, Some(DELAY)]);
    }

    #[test]
    fn stalled_probe_still_measures_change_that_arrived_in_time() {
        // The probe stalls 1 s after tapping, past its wall-clock deadline,
        // but the change arrived at 12 ms and is already queued: the one poll
        // made past the deadline still counts it.
        let mut fake = FakeScreen::new(SPOT, Some(DELAY));
        fake.lagged_taps = vec![(0, Duration::from_secs(1))];
        let (_screen, mut source, mut keyboard) = fake.rig();
        let mut probe = Probe {
            source: &mut source,
            keyboard: &mut keyboard,
            clock: &FakeClock::default(),
            config: config(1),
        };
        let samples = probe.sample(SPOT, &mut rng()).unwrap();
        assert_eq!(samples, [Some(DELAY)]);
    }

    #[test]
    fn change_stamped_before_tap_is_not_a_zero_latency() {
        // A frame rendered before tap 0 arrives only after it. It is not the
        // response to the key: it becomes the new reference, and the wait
        // goes on to the real change 12 ms after the tap.
        let mut fake = FakeScreen::new(SPOT, Some(DELAY));
        fake.stale_taps = vec![0];
        let (_screen, mut source, mut keyboard) = fake.rig();
        let mut probe = Probe {
            source: &mut source,
            keyboard: &mut keyboard,
            clock: &FakeClock::default(),
            config: config(2),
        };
        let samples = probe.sample(SPOT, &mut rng()).unwrap();
        assert_eq!(samples, [Some(DELAY), Some(DELAY)]);
    }

    #[test]
    fn endless_noise_still_times_out() {
        // The `.` never shows, and the source floods noise frames whose
        // stamps never pass the deadline; the wall clock must end the wait.
        let mut fake = FakeScreen::new(SPOT, None);
        fake.ticking = true;
        let (_screen, mut source, mut keyboard) = fake.rig();
        let mut probe = Probe {
            source: &mut source,
            keyboard: &mut keyboard,
            clock: &FakeClock::default(),
            config: ProbeConfig {
                timeout: Duration::ZERO,
                ..config(2)
            },
        };
        let samples = probe.sample(SPOT, &mut rng()).unwrap();
        assert_eq!(samples, [None, None]);
    }

    #[test]
    fn probe_waits_on_the_injected_clock() {
        // Every clock reading is 100 ms later than the last, so a 150 ms
        // drain ends after the first frame and before the second, though
        // both are queued and no real time passes.
        let mut fake = FakeScreen::new(SPOT, Some(DELAY));
        fake.noise = true;
        let (screen, mut source, mut keyboard) = fake.rig();
        let clock = FakeClock::stepping(Duration::from_millis(100));
        let mut probe = Probe {
            source: &mut source,
            keyboard: &mut keyboard,
            clock: &clock,
            config: config(0),
        };
        probe.keyboard.tap(Key::Dot).unwrap();
        assert_eq!(screen.borrow().pending_changes(), 2);
        probe.drain(Duration::from_millis(150)).unwrap();
        assert_eq!(screen.borrow().pending_changes(), 1);

        // The pauses go through the clock too: each of calibration's three
        // rounds sleeps its settle first, and nothing really waits.
        let clock = FakeClock::default();
        let (_screen, mut source, mut keyboard) = FakeScreen::new(SPOT, Some(DELAY)).rig();
        let mut probe = Probe {
            source: &mut source,
            keyboard: &mut keyboard,
            clock: &clock,
            config: ProbeConfig {
                settle: Duration::from_secs(60),
                ..config(0)
            },
        };
        assert_eq!(probe.calibrate().unwrap(), SPOT);
        assert_eq!(clock.slept(), [Duration::from_secs(60); 3]);
    }
}
