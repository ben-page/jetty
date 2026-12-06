//! Deterministic fakes for the probe's ports.
//!
//! A [`FakeScreen`] is shared (`Rc<RefCell>`) between a [`FakeSource`] and a
//! [`FakeKeyboard`]. Every visible tap toggles (XORs) the pixels of a spot, so
//! a `Dot` draws it and the following `Backspace` erases it, and queues the
//! resulting frame stamped `t0 + delay`. Nothing ever sleeps: `next_frame`
//! returns a queued frame at once, or `Ok(None)` at once (a simulated timeout).

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::time::{Duration, Instant};

use super::{FrameSource, Key, Keyboard, ProbeError};
use crate::frame::{Frame, Region};

/// Screen width of the fake, in pixels.
pub const WIDTH: u32 = 100;
/// Screen height of the fake, in pixels.
pub const HEIGHT: u32 = 50;
/// The noise pixel, far from every spot the tests type into.
pub const NOISE: Region = Region {
    x: 0,
    y: 0,
    w: 1,
    h: 1,
};
/// How long after a tap the noise frame is stamped (before any real change).
const NOISE_AT: Duration = Duration::from_millis(1);

/// The simulated screen plus a log of every key typed.
pub struct FakeScreen {
    /// Pair `k` (the `k`-th `Dot` and the `Backspace` after it) toggles `spots[k % len]`.
    pub spots: Vec<Region>,
    /// Tap-to-frame delay; `None` means no tap ever shows.
    pub delay: Option<Duration>,
    /// Every `n`-th tap (1-based) has no visible effect.
    pub drop_every: Option<usize>,
    /// If set, each tap first queues a frame with only the noise pixel toggled.
    pub noise: bool,
    /// Every key tapped, in order.
    pub log: Vec<Key>,
    shown: Frame,
    pending: VecDeque<Frame>,
}

impl FakeScreen {
    /// A blank screen where every pair toggles `spot` after `delay`.
    pub fn new(spot: Region, delay: Option<Duration>) -> Self {
        Self {
            spots: vec![spot],
            delay,
            drop_every: None,
            noise: false,
            log: Vec::new(),
            shown: Frame {
                width: WIDTH,
                height: HEIGHT,
                stride: WIDTH * 4,
                data: vec![0; (WIDTH * 4 * HEIGHT) as usize],
                captured_at: Instant::now(),
            },
            pending: VecDeque::new(),
        }
    }

    /// Wraps the screen and returns a source and keyboard sharing it.
    pub fn rig(self) -> (Rc<RefCell<FakeScreen>>, FakeSource, FakeKeyboard) {
        let screen = Rc::new(RefCell::new(self));
        let source = FakeSource {
            screen: Rc::clone(&screen),
        };
        let keyboard = FakeKeyboard {
            screen: Rc::clone(&screen),
        };
        (screen, source, keyboard)
    }

    fn toggle(&mut self, r: Region) {
        let stride = self.shown.stride as usize;
        for y in r.y..r.y + r.h {
            let start = y as usize * stride + r.x as usize * 4;
            for b in &mut self.shown.data[start..start + r.w as usize * 4] {
                *b ^= 0xFF;
            }
        }
    }

    fn queue(&mut self, captured_at: Instant) {
        let mut frame = self.shown.clone();
        frame.captured_at = captured_at;
        self.pending.push_back(frame);
    }

    fn tap(&mut self, key: Key, t0: Instant) {
        let index = self.log.len();
        self.log.push(key);
        let Some(delay) = self.delay else { return };
        if self
            .drop_every
            .is_some_and(|n| (index + 1).is_multiple_of(n))
        {
            return;
        }
        if self.noise {
            self.toggle(NOISE);
            self.queue(t0 + NOISE_AT);
        }
        let spot = self.spots[(index / 2) % self.spots.len()];
        self.toggle(spot);
        self.queue(t0 + delay);
    }
}

/// [`FrameSource`] over a shared [`FakeScreen`].
pub struct FakeSource {
    screen: Rc<RefCell<FakeScreen>>,
}

impl FrameSource for FakeSource {
    fn next_frame(&mut self, _timeout: Duration) -> Result<Option<Frame>, ProbeError> {
        Ok(self.screen.borrow_mut().pending.pop_front())
    }

    fn current(&mut self, _timeout: Duration) -> Result<Frame, ProbeError> {
        let mut screen = self.screen.borrow_mut();
        screen.pending.clear();
        Ok(screen.shown.clone())
    }
}

/// [`Keyboard`] over a shared [`FakeScreen`].
pub struct FakeKeyboard {
    screen: Rc<RefCell<FakeScreen>>,
}

impl Keyboard for FakeKeyboard {
    fn tap(&mut self, key: Key) -> Result<Instant, ProbeError> {
        let t0 = Instant::now();
        self.screen.borrow_mut().tap(key, t0);
        Ok(t0)
    }
}
