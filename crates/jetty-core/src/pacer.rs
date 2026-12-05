//! Per-client push pacing: credit window plus a feedback-tuned interval.

use std::time::Duration;

const EMA_ALPHA: f32 = 0.2;

/// Ceiling for a client-reported draw time, in milliseconds. The value comes
/// from the client over IPC, so it is clamped to keep all arithmetic finite.
const MAX_DRAW_MS: f32 = 1000.0;

/// Decides when the server may push the next screen update to one client.
/// Times are supplied by the caller (no clock inside core).
#[derive(Clone, Debug)]
pub struct PushPacer {
    refresh_hz: f32,
    ema_draw_ms: f32,
    last_push: Option<Duration>,
    in_flight: Vec<u64>,
}

impl Default for PushPacer {
    fn default() -> Self {
        Self::new()
    }
}

impl PushPacer {
    /// Maximum unacknowledged pushes.
    pub const MAX_IN_FLIGHT: usize = 2;

    /// A pacer for a 60 Hz client that has not drawn anything yet.
    #[must_use]
    pub fn new() -> Self {
        Self {
            refresh_hz: 60.0,
            ema_draw_ms: 0.0,
            last_push: None,
            in_flight: Vec::new(),
        }
    }

    /// Sets the client's refresh rate, clamped to 1..=1000 Hz. Non-finite values are ignored.
    pub fn set_refresh_hz(&mut self, hz: f32) {
        if hz.is_finite() {
            self.refresh_hz = hz.clamp(1.0, 1000.0);
        }
    }

    /// Records that update `seq` was drawn in `draw_ms`. Unknown `seq` is ignored.
    pub fn frame_done(&mut self, seq: u64, draw_ms: f32) {
        let Some(i) = self.in_flight.iter().position(|s| *s == seq) else {
            return;
        };
        self.in_flight.remove(i);
        let sample = if draw_ms.is_finite() {
            draw_ms.clamp(0.0, MAX_DRAW_MS)
        } else {
            0.0
        };
        self.ema_draw_ms = EMA_ALPHA * sample + (1.0 - EMA_ALPHA) * self.ema_draw_ms;
    }

    /// The minimum gap between pushes: `max(1/hz, ema(draw_ms))`.
    #[must_use]
    pub fn min_interval(&self) -> Duration {
        let ms = (1000.0 / self.refresh_hz).max(self.ema_draw_ms);
        Duration::from_secs_f32(ms / 1000.0)
    }

    /// When the next push may happen: `None` if the credit window is full,
    /// `Some(now)` if the interval has already elapsed, else the due time.
    #[must_use]
    pub fn ready_at(&self, now: Duration) -> Option<Duration> {
        if self.in_flight.len() >= Self::MAX_IN_FLIGHT {
            return None;
        }
        Some(match self.last_push {
            Some(last) => last
                .checked_add(self.min_interval())
                .unwrap_or(Duration::MAX)
                .max(now),
            None => now,
        })
    }

    /// Records that update `seq` was pushed at `now`.
    pub fn pushed(&mut self, seq: u64, now: Duration) {
        self.in_flight.push(seq);
        self.last_push = Some(now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(v: u64) -> Duration {
        Duration::from_millis(v)
    }

    #[test]
    fn idle_push_is_immediate() {
        let p = PushPacer::new();
        assert_eq!(p.ready_at(ms(123)), Some(ms(123)));
    }

    #[test]
    fn in_flight_limit_blocks() {
        let mut p = PushPacer::new();
        p.pushed(1, ms(0));
        p.pushed(2, ms(20));
        assert_eq!(p.ready_at(ms(100)), None);
    }

    #[test]
    fn frame_done_frees_slot() {
        let mut p = PushPacer::new();
        p.pushed(1, ms(0));
        p.pushed(2, ms(20));
        p.frame_done(1, 1.0);
        assert!(p.ready_at(ms(100)).is_some());
    }

    #[test]
    fn unknown_frame_done_is_ignored() {
        let mut p = PushPacer::new();
        p.pushed(1, ms(0));
        let before = p.min_interval();
        p.frame_done(99, 500.0);
        assert_eq!(p.min_interval(), before);
        p.pushed(2, ms(20));
        assert_eq!(p.ready_at(ms(100)), None, "slot 1 is still in flight");
    }

    #[test]
    fn min_interval_tracks_refresh() {
        let mut p = PushPacer::new();
        p.set_refresh_hz(120.0);
        let got = p.min_interval().as_secs_f64() * 1000.0;
        assert!((got - 8.333).abs() < 0.01, "{got}");
        p.set_refresh_hz(1e9);
        assert_eq!(p.min_interval(), Duration::from_millis(1));
        p.set_refresh_hz(0.0);
        assert_eq!(p.min_interval(), Duration::from_secs(1));
    }

    #[test]
    fn huge_draw_ms_does_not_panic() {
        let mut p = PushPacer::new();
        p.pushed(1, Duration::MAX);
        p.frame_done(1, f32::MAX);
        assert!(p.min_interval() <= Duration::from_secs(1));
        assert!(p.ready_at(Duration::MAX).is_some());
        p.pushed(2, ms(0));
        p.frame_done(2, f32::INFINITY);
        p.frame_done(3, f32::NAN);
        assert!(p.min_interval() <= Duration::from_secs(1));
    }

    #[test]
    fn slow_draws_stretch_interval() {
        let mut p = PushPacer::new();
        for seq in 0..10 {
            p.pushed(seq, ms(seq * 100));
            p.frame_done(seq, 40.0);
        }
        assert!(p.min_interval() >= ms(30), "{:?}", p.min_interval());
    }

    #[test]
    fn ready_after_interval_when_recently_pushed() {
        let mut p = PushPacer::new();
        p.pushed(1, ms(0));
        assert_eq!(p.ready_at(ms(5)), Some(p.min_interval()));
        let got = p.min_interval().as_secs_f64() * 1000.0;
        assert!((got - 16.667).abs() < 0.01);
        assert_eq!(p.ready_at(ms(50)), Some(ms(50)));
    }
}
