//! The client half of the opt-in latency split trace (`JETTY_LATENCY_TRACE=1`): when a frame took a key
//! in, when each update arrived, when the UI frame that applied it was built, and when that frame was
//! painted.
//!
//! All lines are `info` on target `jetty_latency`; stamps are [`jetty_platform::monotonic_ns`], comparable
//! across processes and with the latency probe's own (`probe-<n>.log`):
//! - `key_in`: a frame whose input holds a key press or text, stamped in `raw_input_hook` as the frame
//!   starts ([`FrameTrace::key_in`]): after the kernel, the compositor and the client's wait for a frame.
//!   It is logged at the frame's end, after the frame's work, so no log write delays the key.
//! - `seq`, `received`, `drawn`: the connection reader stamps `received` for an update's `seq` as it comes
//!   off the socket; the frame that applied the update stamps `drawn` where it reports `FrameDone`, at
//!   the end of the client's `ui` ("UI frame built", before tessellation, paint, submit and present), and
//!   logs one line per `seq` ([`FrameStamps`]).
//! - `seq`, `painted`: the frame's last terminal paint (`jetty_render::pipeline::PaintStamp`, in
//!   egui-wgpu's paint callbacks, just before the submit), logged per `seq` at the next frame's end
//!   ([`FrameTrace::frame_end`]); the frame asks for that next frame.
//!
//! The server logs the same `seq` with the key it answered (`jetty_server`'s `latency`).
//! `scripts/latency-split.sh` joins the lines: by `seq` alone (three stages, router to frame built), or
//! with `--probe`, inside each probe sample's `[injected, seen]` window, into seven hops that sum to the
//! sample's key-to-screen latency.
//!
//! [`FrameStamps`] and [`FrameTrace`] are pure: callers pass the stamps in. Their records are a fixed
//! ring and a list allocated once, so stamping never allocates. Off, they record nothing, and callers
//! check `on` (one `bool` load) before they read the clock.

use std::sync::{Mutex, PoisonError};

/// Updates received and not yet drawn that are remembered; older ones are forgotten.
const SLOTS: usize = 64;

/// The `received` stamps of updates not yet drawn, by `seq`.
pub struct FrameStamps {
    on: bool,
    ring: Mutex<Ring>,
}

/// `(seq, received)` slots, `seq` 0 when empty (the server's first `seq` is 1); `next` is the slot the
/// next update takes, so the newest is the one before it.
struct Ring {
    slots: [(u64, u64); SLOTS],
    next: usize,
}

impl FrameStamps {
    /// The trace's client half, recording only when `on`.
    #[must_use]
    pub fn new(on: bool) -> Self {
        Self {
            on,
            ring: Mutex::new(Ring {
                slots: [(0, 0); SLOTS],
                next: 0,
            }),
        }
    }

    /// Whether the trace is on; callers read the clock only then.
    #[must_use]
    pub fn on(&self) -> bool {
        self.on
    }

    /// An update with `seq` arrived at `at`. Updates of one push share its `seq` and arrive together:
    /// only the first is stamped. `seq` 0 is never sent and is ignored.
    pub fn received(&self, seq: u64, at: u64) {
        if !self.on || seq == 0 {
            return;
        }
        let mut ring = self.ring.lock().unwrap_or_else(PoisonError::into_inner);
        let next = ring.next;
        if ring.slots[(next + SLOTS - 1) % SLOTS].0 == seq {
            return;
        }
        ring.slots[next] = (seq, at);
        ring.next = (next + 1) % SLOTS;
    }

    /// The frame that applied the update with `seq` was drawn: its `received` stamp (the newest with that
    /// `seq`), taken so that no later frame reports it again.
    pub fn drawn(&self, seq: u64) -> Option<u64> {
        if !self.on || seq == 0 {
            return None;
        }
        let mut ring = self.ring.lock().unwrap_or_else(PoisonError::into_inner);
        let next = ring.next;
        let slot = (1..=SLOTS)
            .map(|back| (next + SLOTS - back) % SLOTS)
            .find(|&i| ring.slots[i].0 == seq)?;
        ring.slots[slot].0 = 0;
        Some(ring.slots[slot].1)
    }
}

/// The UI thread's half of the client trace: when a frame took a key in, and when the frame that
/// applied an update was painted.
///
/// eframe hands each frame's input to `raw_input_hook` before the frame runs: a frame whose input
/// holds a key press or text is stamped there ([`key_in`](Self::key_in)), and nothing is logged until
/// the frame's work is done ([`take_key_in`](Self::take_key_in) at its end). The frame that applied
/// updates hands their `seq`s to [`drawn`](Self::drawn); its terminals are painted after the frame is
/// built (egui-wgpu's paint callbacks, `jetty_render::pipeline::PaintStamp`), so the *next* frame's end
/// passes that stamp to [`frame_end`](Self::frame_end), which reports each `seq` with it, once. Pure:
/// callers pass the stamps in. The `seq` lists are allocated once (when on) and reused, so no frame
/// allocates.
pub struct FrameTrace {
    on: bool,
    /// This frame's key stamp, until its end logs it.
    key_in: Option<u64>,
    /// The `seq`s this frame applied.
    drawing: Vec<u64>,
    /// The `seq`s the last frame applied, waiting for its paint stamp.
    painting: Vec<u64>,
}

impl FrameTrace {
    /// The UI thread's trace, recording only when `on`.
    #[must_use]
    pub fn new(on: bool) -> Self {
        let slots = if on { SLOTS } else { 0 };
        Self {
            on,
            key_in: None,
            drawing: Vec::with_capacity(slots),
            painting: Vec::with_capacity(slots),
        }
    }

    /// Whether the trace is on.
    #[must_use]
    pub fn on(&self) -> bool {
        self.on
    }

    /// A frame's input `events`: stamps `clock()` if they hold a key press or text and no key is
    /// stamped yet. Off, nothing, without reading the clock.
    pub fn key_in(&mut self, events: &[egui::Event], clock: impl FnOnce() -> u64) {
        if !self.on || self.key_in.is_some() {
            return;
        }
        let keyed = events.iter().any(|e| {
            matches!(
                e,
                egui::Event::Key { pressed: true, .. } | egui::Event::Text(_)
            )
        });
        if keyed {
            self.key_in = Some(clock());
        }
    }

    /// The key stamp taken since the last call, if any: logged once the frame's work is done.
    pub fn take_key_in(&mut self) -> Option<u64> {
        self.key_in.take()
    }

    /// This frame applied the updates with `seqs`; they wait for its paint stamp.
    pub fn drawn(&mut self, seqs: &[u64]) {
        if self.on {
            self.drawing.extend_from_slice(seqs);
        }
    }

    /// The end of a frame, which has not painted yet: `painted` is the last frame's paint stamp (`None`
    /// if it painted no terminal). Reports each `seq` the last frame applied with it, once, to `log`;
    /// this frame's `seq`s then wait for the next call.
    pub fn frame_end(&mut self, painted: Option<u64>, mut log: impl FnMut(u64, u64)) {
        if let Some(at) = painted {
            for &seq in &self.painting {
                log(seq, at);
            }
        }
        // Either way: a frame's seqs wait for that frame's paint only.
        self.painting.clear();
        std::mem::swap(&mut self.painting, &mut self.drawing);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Draws frames at `frames` that applied `seq`: `(received, drawn)` for each one that carried a stamp.
    fn drawn(s: &FrameStamps, seq: u64, frames: &[u64]) -> Vec<(u64, u64)> {
        frames
            .iter()
            .filter_map(|&at| s.drawn(seq).map(|received| (received, at)))
            .collect()
    }

    #[test]
    fn trace_off_records_nothing() {
        let s = FrameStamps::new(false);
        assert!(!s.on());
        s.received(7, 1);
        assert_eq!(drawn(&s, 7, &[3, 5]), []);
    }

    #[test]
    fn the_frame_that_applied_an_update_carries_its_stamp() {
        let s = FrameStamps::new(true);
        assert!(s.on());
        // Two terminals' updates of one push share its `seq`: the first arrival counts.
        s.received(7, 1);
        s.received(7, 2);
        assert_eq!(drawn(&s, 7, &[3, 5]), [(1, 3)]);
        assert_eq!(drawn(&s, 8, &[6]), []);
    }

    #[test]
    fn the_newest_update_with_a_seq_wins_and_old_ones_are_forgotten() {
        let s = FrameStamps::new(true);
        // A reconnected server counts `seq` from 1 again; an undrawn stamp from before must not answer.
        s.received(1, 10);
        s.received(2, 11);
        s.received(1, 20);
        assert_eq!(drawn(&s, 1, &[21]), [(20, 21)]);
        // The ring holds the last `SLOTS` updates.
        let slots = u64::try_from(SLOTS).unwrap();
        for seq in 100..100 + slots {
            s.received(seq, seq);
        }
        assert_eq!(drawn(&s, 2, &[30]), []);
        assert_eq!(drawn(&s, 100, &[200]), [(100, 200)]);
    }

    fn press(key: egui::Key, pressed: bool) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    #[test]
    fn key_in_is_stamped_once_per_frame_with_a_key() {
        let mut t = FrameTrace::new(true);
        // Two presses (and the text one types) in one frame: one stamp, logged once.
        let two = [
            press(egui::Key::Period, true),
            egui::Event::Text(".".into()),
            press(egui::Key::Backspace, true),
        ];
        t.key_in(&two, || 5);
        assert_eq!(t.take_key_in(), Some(5));
        assert_eq!(t.take_key_in(), None);
        // Text alone, as an input method commits it, is a key too.
        t.key_in(&[egui::Event::Text("a".into())], || 6);
        assert_eq!(t.take_key_in(), Some(6));
        // No key press and no text: no stamp, and no clock read.
        let none = [press(egui::Key::Period, false), egui::Event::PointerGone];
        t.key_in(&none, || unreachable!("no key"));
        t.key_in(&[], || unreachable!("no input"));
        assert_eq!(t.take_key_in(), None);
        // Not yet logged (a frame whose ui did not run): the first key's stamp stays.
        t.key_in(&two, || 7);
        t.key_in(&two, || 8);
        assert_eq!(t.take_key_in(), Some(7));
        // Off: nothing, and no clock read.
        let mut off = FrameTrace::new(false);
        assert!(!off.on());
        off.key_in(&two, || unreachable!("off"));
        assert_eq!(off.take_key_in(), None);
    }

    /// Ends a frame whose predecessor painted at `painted`: the `(seq, painted)` pairs reported.
    fn end(t: &mut FrameTrace, painted: Option<u64>) -> Vec<(u64, u64)> {
        let mut out = Vec::new();
        t.frame_end(painted, |seq, at| out.push((seq, at)));
        out
    }

    #[test]
    fn painted_follows_the_frame_that_applied_the_seq() {
        let mut t = FrameTrace::new(true);
        assert!(t.on());
        // Frame 1 applies seqs 7 and 8; at its end only frame 0's paint is known (and frame 0
        // applied nothing).
        t.drawn(&[7, 8]);
        assert_eq!(end(&mut t, Some(1)), []);
        // Frame 2's end carries frame 1's paint stamp.
        assert_eq!(end(&mut t, Some(50)), [(7, 50), (8, 50)]);
        // Frame 2 applied nothing: frame 3 reports nothing, whatever frame 2 painted.
        assert_eq!(end(&mut t, Some(60)), []);
        // A frame that painted no terminal: its seqs get no stamp, and a later paint is not theirs.
        t.drawn(&[9]);
        assert_eq!(end(&mut t, Some(61)), []);
        assert_eq!(end(&mut t, None), []);
        assert_eq!(end(&mut t, Some(70)), []);
        // Off: nothing.
        let mut off = FrameTrace::new(false);
        off.drawn(&[7]);
        assert_eq!(end(&mut off, Some(5)), []);
        assert_eq!(end(&mut off, Some(6)), []);
        assert_eq!(off.painting.capacity() + off.drawing.capacity(), 0);
    }
}
