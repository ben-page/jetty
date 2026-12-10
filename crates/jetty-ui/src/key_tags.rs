//! Matching the key tap's keypad records to egui's key presses (ADR-0033).
//!
//! egui reports a keypad key as its main-row twin (Keypad 4 is `Num4`, or `ArrowLeft` with Num Lock off) and drops
//! the Super, Hyper, Meta and lock modifiers. The key tap records each keypad press with every modifier. Each frame
//! [`KeyTagger::begin_frame`] files the tap's new press records as pending, and [`KeyTagger::tag`] gives a first
//! press of the key a record predicts that record's keypad name and modifiers. Records are matched, never trusted: a
//! record no press claims by the end of the frame after the one it was drained in is dropped, and a press no record
//! predicts goes on untagged.
//!
//! Keypad `*` has no egui key: egui reports it as `Text("*")` only. [`KeyTagger::tag_text`] matches its record to a
//! `Text` the key router would send as bare text, makes the same text a repeat while the key is held, and
//! [`KeyTagger::take_releases`] hands out its release record (paired with its press by code).

use egui::{Event, Key};
use jetty_platform::{KeyAction, KeyMods, KeyRecord, KeyTap, KeypadKey, MAX_KEY_RECORDS};
use jetty_protocol::KeyKind;

/// The most records pending at once: a frame's drain and the one before it, each capped at [`MAX_KEY_RECORDS`] by
/// the tap's contract. A tap that breaks it loses its oldest records, never memory.
const PENDING_CAP: usize = 2 * MAX_KEY_RECORDS;

/// How many frames a record stays pending: the frame it was drained in and the next.
const FRAMES_PENDING: u64 = 2;

/// The most text-only keys held at once (one Keypad `*` on each of a few keyboards). A tap that sends more
/// presses than releases loses its oldest, never memory.
const HELD_TEXT_CAP: usize = 4;

/// The keypad name and full modifiers a key press gets from its record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct KeypadTag {
    /// The keypad key the platform recorded.
    pub key: KeypadKey,
    /// The modifiers the platform recorded with it.
    pub mods: KeyMods,
}

/// What a `Text` the key router would send as bare text is, when a keypad key egui reports as text only (Keypad
/// `*`) typed it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TextKeypad {
    /// The keypad key.
    pub key: KeypadKey,
    /// A press, or a repeat while the key is held.
    pub kind: KeyKind,
    /// Every modifier, from the tap: egui reports none with a `Text`.
    pub mods: KeyMods,
    /// A press whose key's earlier release is due: that release goes before this press (a fast second tap, its
    /// release and press drained together), not at the end of the frame.
    pub release_first: bool,
}

/// A press record waiting for the egui press (or, for a text-only key, the text) it predicts.
#[derive(Debug, Clone, Copy)]
struct Pending {
    record: KeyRecord,
    /// The frame it was drained in.
    frame: u64,
    /// A text-only key's release record came before its text: its release is due as soon as it matches.
    released: bool,
}

/// A text-only key whose press matched its text and whose release record has not been drained.
#[derive(Debug, Clone, Copy)]
struct HeldText {
    key: KeypadKey,
    code: u32,
}

/// Matches the key tap's keypad records to egui's key presses. Pure: it sees the tap only through [`KeyTap`], and
/// egui only through the events it is handed. Its buffers are reserved once, so a frame allocates nothing.
#[derive(Debug)]
pub(crate) struct KeyTagger {
    /// Press records not yet matched, oldest first.
    pending: Vec<Pending>,
    /// The frame's drain, reused.
    drained: Vec<KeyRecord>,
    /// Text-only keys held, oldest first.
    held_text: Vec<HeldText>,
    /// Text-only keys released in this frame, for [`KeyTagger::take_releases`].
    releases: Vec<KeypadKey>,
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
            held_text: Vec::with_capacity(HELD_TEXT_CAP),
            releases: Vec::with_capacity(MAX_KEY_RECORDS),
            frame: 0,
            mods_now: None,
        }
    }
}

impl KeyTagger {
    /// Starts a frame: drops the records drained two frames ago and the releases the last frame did not take,
    /// files the tap's new press records as pending, pairs a text-only key's release record with its press, and
    /// keeps the tap's modifiers. Any other release record is ignored: egui reports those releases itself, and the
    /// key router names them after their press.
    pub(crate) fn begin_frame(&mut self, tap: &mut dyn KeyTap) {
        self.frame += 1;
        let frame = self.frame;
        self.pending.retain(|p| frame - p.frame < FRAMES_PENDING);
        self.releases.clear();
        self.drained.clear();
        tap.drain(&mut self.drained);
        for i in 0..self.drained.len() {
            let record = self.drained[i];
            match record.action {
                KeyAction::Press => {
                    if self.pending.len() == PENDING_CAP {
                        self.pending.remove(0);
                    }
                    self.pending.push(Pending {
                        record,
                        frame,
                        released: false,
                    });
                }
                KeyAction::Release if keypad_text(record.key).is_some() => self.release(record),
                KeyAction::Release => {}
            }
        }
        self.mods_now = tap.mods_now();
    }

    /// Pairs a text-only key's release record with its press, by code: a held key's release is due now; a press
    /// still waiting for its text is marked released. A release with no press (the key was down when the keyboard
    /// entered the window, or its press aged out) pairs with nothing.
    fn release(&mut self, record: KeyRecord) {
        if let Some(i) = self.held_text.iter().position(|h| h.code == record.code) {
            let held = self.held_text.remove(i);
            self.releases.push(held.key);
        } else if let Some(p) = self.pending.iter_mut().find(|p| {
            p.record.code == record.code && !p.released && keypad_text(p.record.key).is_some()
        }) {
            p.released = true;
        }
    }

    /// The tag for `ev`: for a first press (not a repeat), the oldest pending record that predicts its key, which is
    /// consumed with every record before it that predicts a key (egui never reported those). A text-only record
    /// (Keypad `*`) is skipped, not dropped: it waits for its text ([`Self::tag_text`]) or ages out. Any other
    /// event gets `None` and consumes nothing.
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

    /// What `text` is when the key router would send it as bare text (no key press behind it): a press of the
    /// oldest pending text-only record that types it, which is consumed; else, while such a key is held (its press
    /// matched, its release record not drained before this frame), a repeat; else `None`, and it stays text. A
    /// press takes the key's release still due in this frame, drained before it, as `release_first`.
    ///
    /// When a mode takes the `*` text before the router (the search bar, a preedit, menu mode, the Overview's list
    /// search), its record is not consumed: it stays pending up to the age limit and may tag one later bare
    /// `Text("*")`. Only Keypad `*` itself, a Compose result or synthetic input make one; a main-row press is never
    /// tagged, since Shift+8's text pairs with its press.
    pub(crate) fn tag_text(&mut self, text: &str) -> Option<TextKeypad> {
        let types = |k: KeypadKey| keypad_text(k) == Some(text);
        if let Some(i) = self.pending.iter().position(|p| types(p.record.key)) {
            let p = self.pending.remove(i);
            let key = p.record.key;
            // A release due for the key now was drained before this press: the key went up before it went down.
            let release_first = match self.releases.iter().position(|&k| k == key) {
                Some(r) => {
                    self.releases.remove(r);
                    true
                }
                None => false,
            };
            if p.released {
                self.releases.push(key);
            } else {
                if self.held_text.len() == HELD_TEXT_CAP {
                    self.held_text.remove(0);
                }
                self.held_text.push(HeldText {
                    key,
                    code: p.record.code,
                });
            }
            tracing::trace!(
                ?key,
                mods = p.record.mods.bits(),
                "a keypad record tags a text"
            );
            return Some(TextKeypad {
                key,
                kind: KeyKind::Press,
                mods: p.record.mods,
                release_first,
            });
        }
        // A key released in this frame was still down for the frame's events: they came before its record.
        let key = self
            .held_text
            .iter()
            .map(|h| h.key)
            .chain(self.releases.iter().copied())
            .find(|&k| types(k))?;
        Some(TextKeypad {
            key,
            kind: KeyKind::Repeat,
            mods: self.mods_now.unwrap_or_default(),
            release_first: false,
        })
    }

    /// Appends the text-only keys released in this frame to `out`, each once. The key router calls it at the end
    /// of the frame and sends a release only for a press it sent. A frame that does not call it drops them.
    pub(crate) fn take_releases(&mut self, out: &mut Vec<KeypadKey>) {
        out.append(&mut self.releases);
    }

    /// The tap's modifiers at the start of the frame, `None` while the platform cannot tell.
    pub(crate) fn mods_now(&self) -> Option<KeyMods> {
        self.mods_now
    }

    /// Drops every pending record, held text-only key and release due (the window lost the keyboard).
    pub(crate) fn forget(&mut self) {
        self.pending.clear();
        self.held_text.clear();
        self.releases.clear();
    }

    /// The pending records' keys, oldest first.
    #[cfg(test)]
    fn pending_keys(&self) -> impl Iterator<Item = KeypadKey> + '_ {
        self.pending.iter().map(|p| p.record.key)
    }

    /// The buffers' capacities, to show a frame allocates nothing.
    #[cfg(test)]
    fn capacities(&self) -> [usize; 4] {
        [
            self.pending.capacity(),
            self.drained.capacity(),
            self.held_text.capacity(),
            self.releases.capacity(),
        ]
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

/// Whether a press of `k` is followed by a `Text` event (egui-winit 0.38 over winit 0.30), so the key router waits
/// for it. The rule: a key whose keysym types a printable character does; a key with no character (Begin, the
/// navigation keys) or a control character egui drops (Keypad Enter's carriage return, as for the main Enter) does
/// not, and goes at once. Re-checked with [`predicted_key`] on every eframe upgrade (ADR-0033); a wrong `true` drops
/// the key's press, a wrong `false` sends it without its text.
pub(crate) fn keypad_types_text(k: KeypadKey) -> bool {
    use KeypadKey as K;
    match k {
        K::Kp0
        | K::Kp1
        | K::Kp2
        | K::Kp3
        | K::Kp4
        | K::Kp5
        | K::Kp6
        | K::Kp7
        | K::Kp8
        | K::Kp9
        | K::Decimal
        | K::Divide
        | K::Multiply
        | K::Subtract
        | K::Add
        | K::Equal
        | K::Separator => true,
        K::Enter
        | K::Begin
        | K::Left
        | K::Right
        | K::Up
        | K::Down
        | K::PageUp
        | K::PageDown
        | K::Home
        | K::End
        | K::Insert
        | K::Delete => false,
    }
}

/// The text egui reports for a keypad key it has no `Key` for (Keypad `*`), or `None` for a key [`predicted_key`]
/// names. Re-checked with that table on every eframe upgrade (ADR-0033).
pub(crate) fn keypad_text(k: KeypadKey) -> Option<&'static str> {
    (k == KeypadKey::Multiply).then_some("*")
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
