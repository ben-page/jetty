//! Matching the key tap's keypad records to egui's key presses (ADR-0033).
//!
//! egui reports a keypad key as its main-row twin (Keypad 4 is `Num4`, or `ArrowLeft` with Num Lock off) and drops
//! the Super, Hyper, Meta and lock modifiers. The key tap records each keypad press with every modifier. Each frame
//! [`KeyTagger::begin_frame`] files the tap's new press records as pending, and [`KeyTagger::tag`] gives a first
//! press of the key a record predicts that record's keypad name and modifiers. Records are matched, never trusted: a
//! record no press claims by the end of the frame after the one it was drained in is dropped, and a press no record
//! predicts goes on untagged.

use egui::{Event, Key};
use jetty_platform::{KeyAction, KeyMods, KeyRecord, KeyTap, KeypadKey, MAX_KEY_RECORDS};

/// The most records pending at once: a frame's drain and the one before it, each capped at [`MAX_KEY_RECORDS`] by
/// the tap's contract. A tap that breaks it loses its oldest records, never memory.
const PENDING_CAP: usize = 2 * MAX_KEY_RECORDS;

/// How many frames a record stays pending: the frame it was drained in and the next.
const FRAMES_PENDING: u64 = 2;

/// The keypad name and full modifiers a key press gets from its record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct KeypadTag {
    /// The keypad key the platform recorded.
    pub key: KeypadKey,
    /// The modifiers the platform recorded with it.
    pub mods: KeyMods,
}

/// A press record waiting for the egui press it predicts.
#[derive(Debug, Clone, Copy)]
struct Pending {
    record: KeyRecord,
    /// The frame it was drained in.
    frame: u64,
}

/// Matches the key tap's keypad records to egui's key presses. Pure: it sees the tap only through [`KeyTap`], and
/// egui only through the events it is handed. Its buffers are reserved once, so a frame allocates nothing.
#[derive(Debug)]
pub(crate) struct KeyTagger {
    /// Press records not yet matched, oldest first.
    pending: Vec<Pending>,
    /// The frame's drain, reused.
    drained: Vec<KeyRecord>,
    /// The current frame's number.
    frame: u64,
    /// The tap's modifiers at the start of the frame.
    mods_now: Option<KeyMods>,
}

impl Default for KeyTagger {
    fn default() -> Self {
        Self {
            pending: Vec::with_capacity(PENDING_CAP),
            drained: Vec::with_capacity(MAX_KEY_RECORDS),
            frame: 0,
            mods_now: None,
        }
    }
}

impl KeyTagger {
    /// Starts a frame: drops the records drained two frames ago, files the tap's new press records as pending (a
    /// release is never pending: repeats and releases take their press's name later, Task 5), and keeps the tap's
    /// modifiers.
    pub(crate) fn begin_frame(&mut self, tap: &mut dyn KeyTap) {
        self.frame += 1;
        let frame = self.frame;
        self.pending.retain(|p| frame - p.frame < FRAMES_PENDING);
        self.drained.clear();
        tap.drain(&mut self.drained);
        for record in &self.drained {
            if record.action != KeyAction::Press {
                continue;
            }
            if self.pending.len() == PENDING_CAP {
                self.pending.remove(0);
            }
            self.pending.push(Pending {
                record: *record,
                frame,
            });
        }
        self.mods_now = tap.mods_now();
    }

    /// The tag for `ev`: for a first press (not a repeat), the oldest pending record that predicts its key, which is
    /// consumed with every record before it that predicts a key (egui never reported those). A text-only record
    /// (Keypad `*`) is skipped, not dropped: it waits for its text (Task 6) or ages out. Any other event gets
    /// `None` and consumes nothing.
    pub(crate) fn tag(&mut self, ev: &Event) -> Option<KeypadTag> {
        let Event::Key {
            key,
            pressed: true,
            repeat: false,
            ..
        } = ev
        else {
            return None;
        };
        let found = self
            .pending
            .iter()
            .position(|p| predicted_key(p.record.key) == Some(*key))?;
        let record = self.pending[found].record;
        let mut i = 0;
        self.pending.retain(|p| {
            let keep = i > found || (i < found && predicted_key(p.record.key).is_none());
            i += 1;
            keep
        });
        let tag = KeypadTag {
            key: record.key,
            mods: record.mods,
        };
        tracing::trace!(key = ?tag.key, mods = tag.mods.bits(), "a keypad record tags a press");
        Some(tag)
    }

    /// The tap's modifiers at the start of the frame, `None` while the platform cannot tell.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "Task 6 of the keypad plan (#331) reads it for keys with no record"
        )
    )]
    pub(crate) fn mods_now(&self) -> Option<KeyMods> {
        self.mods_now
    }

    /// Drops every pending record (the window lost the keyboard).
    pub(crate) fn forget(&mut self) {
        self.pending.clear();
    }

    /// The pending records' keys, oldest first.
    #[cfg(test)]
    fn pending_keys(&self) -> impl Iterator<Item = KeypadKey> + '_ {
        self.pending.iter().map(|p| p.record.key)
    }

    /// The buffers' capacities, to show a frame allocates nothing.
    #[cfg(test)]
    fn capacities(&self) -> (usize, usize) {
        (self.pending.capacity(), self.drained.capacity())
    }
}

/// The egui key a press of `k` arrives as (egui-winit 0.38 over winit 0.30), or `None` for Keypad `*`, which egui
/// reports as text only. Every eframe upgrade re-checks this table (ADR-0033); a wrong row costs that key its
/// keypad name, never a wrong key.
pub(crate) fn predicted_key(k: KeypadKey) -> Option<Key> {
    use KeypadKey as K;
    Some(match k {
        K::Kp0 => Key::Num0,
        K::Kp1 => Key::Num1,
        K::Kp2 => Key::Num2,
        K::Kp3 => Key::Num3,
        K::Kp4 => Key::Num4,
        // Begin has no logical key in winit: egui falls back to the physical key, Keypad 5.
        K::Kp5 | K::Begin => Key::Num5,
        K::Kp6 => Key::Num6,
        K::Kp7 => Key::Num7,
        K::Kp8 => Key::Num8,
        K::Kp9 => Key::Num9,
        K::Decimal => Key::Period,
        K::Divide => Key::Slash,
        K::Subtract => Key::Minus,
        K::Add => Key::Plus,
        K::Enter => Key::Enter,
        K::Equal => Key::Equals,
        K::Separator => Key::Comma,
        K::Left => Key::ArrowLeft,
        K::Right => Key::ArrowRight,
        K::Up => Key::ArrowUp,
        K::Down => Key::ArrowDown,
        K::PageUp => Key::PageUp,
        K::PageDown => Key::PageDown,
        K::Home => Key::Home,
        K::End => Key::End,
        K::Insert => Key::Insert,
        K::Delete => Key::Delete,
        K::Multiply => return None,
    })
}

/// A key tap the test fills: clones share one queue, so a test keeps a clone to add records and set the modifiers
/// between frames while the tagger (or the app) owns another.
#[cfg(test)]
#[derive(Debug, Clone, Default)]
pub(crate) struct FakeTap(std::rc::Rc<std::cell::RefCell<FakeKeys>>);

/// What a [`FakeTap`] and its clones share.
#[cfg(test)]
#[derive(Debug, Default)]
struct FakeKeys {
    records: Vec<KeyRecord>,
    mods: Option<KeyMods>,
}

#[cfg(test)]
impl FakeTap {
    /// Queues `record` for the next drain.
    pub(crate) fn push(&self, record: KeyRecord) {
        self.0.borrow_mut().records.push(record);
    }

    /// Sets what `mods_now` answers.
    pub(crate) fn set_mods(&self, mods: Option<KeyMods>) {
        self.0.borrow_mut().mods = mods;
    }
}

#[cfg(test)]
impl KeyTap for FakeTap {
    fn drain(&mut self, out: &mut Vec<KeyRecord>) {
        out.append(&mut self.0.borrow_mut().records);
    }

    fn mods_now(&self) -> Option<KeyMods> {
        self.0.borrow().mods
    }
}

#[cfg(test)]
mod tests;
