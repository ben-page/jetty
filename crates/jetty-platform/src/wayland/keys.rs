//! The key tap: what the toolkit drops from the keyboard (keypad keys, and the Super, Hyper, Meta and lock
//! modifiers), read from our own `wl_keyboard` per seat ([`super::seat`] forwards its events here).
//!
//! A [`KeyTracker`] per keyboard compiles the keyboard's keymap into an xkb state ([`crate::xkb`]), follows its
//! modifier events, and turns each key event on our surface whose keysym is a keypad keysym into a [`KeyRecord`].
//! [`KeyTaps`] holds one tracker per seat and one record queue for all of them, and is the session's [`KeyTap`].
//! Nothing here touches Wayland: the trackers take the events as plain calls, so they are tested without a
//! compositor. Keysyms and records are terminal input: they are logged at `trace` only.

use std::collections::VecDeque;
use std::fs::File;
use std::io;
use std::os::unix::fs::FileExt;

use xkbcommon_dl::keysyms as sym;

use crate::keys::{KeyAction, KeyMods, KeyRecord, KeyTap, KeypadKey, MAX_KEY_RECORDS};
use crate::xkb::{Keymap, RealMods, State, XkbError};

/// The largest keymap, in bytes, that the tap reads (the compositor's `size`, trailing NUL included).
pub(crate) const MAX_KEYMAP: usize = 1 << 20;

/// Why a keyboard's keymap cannot be used. The messages never include keymap content.
#[derive(Debug, thiserror::Error)]
pub(crate) enum KeymapError {
    /// The keymap is not in the `xkb_v1` format (the compositor sent `no_keymap` or a format we do not know).
    #[error("the keymap is not in the xkb_v1 format")]
    Format,
    /// The keymap is larger than [`MAX_KEYMAP`].
    #[error("the keymap is larger than {MAX_KEYMAP} bytes")]
    TooLarge,
    /// The keymap's file could not be read.
    #[error("the keymap could not be read: {0}")]
    Read(#[source] io::Error),
    /// libxkbcommon is missing or refused the keymap.
    #[error(transparent)]
    Xkb(#[from] XkbError),
}

/// Reads the `size` bytes of a keymap file from offset 0 with positioned reads, so the file offset never moves: the
/// file description may be shared with the compositor and other clients. A `size` over [`MAX_KEYMAP`] is refused
/// before anything is read or allocated.
pub(crate) fn read_keymap(file: &File, size: u32) -> Result<Vec<u8>, KeymapError> {
    let size = usize::try_from(size).map_err(|_| KeymapError::TooLarge)?;
    if size > MAX_KEYMAP {
        return Err(KeymapError::TooLarge);
    }
    let mut bytes = vec![0; size];
    file.read_exact_at(&mut bytes, 0)
        .map_err(KeymapError::Read)?;
    Ok(bytes)
}

/// The keypad key a keysym names, `None` for any other keysym.
pub(crate) fn keypad_key(keysym: u32) -> Option<KeypadKey> {
    Some(match keysym {
        sym::KP_0 => KeypadKey::Kp0,
        sym::KP_1 => KeypadKey::Kp1,
        sym::KP_2 => KeypadKey::Kp2,
        sym::KP_3 => KeypadKey::Kp3,
        sym::KP_4 => KeypadKey::Kp4,
        sym::KP_5 => KeypadKey::Kp5,
        sym::KP_6 => KeypadKey::Kp6,
        sym::KP_7 => KeypadKey::Kp7,
        sym::KP_8 => KeypadKey::Kp8,
        sym::KP_9 => KeypadKey::Kp9,
        sym::KP_Decimal => KeypadKey::Decimal,
        sym::KP_Divide => KeypadKey::Divide,
        sym::KP_Multiply => KeypadKey::Multiply,
        sym::KP_Subtract => KeypadKey::Subtract,
        sym::KP_Add => KeypadKey::Add,
        sym::KP_Enter => KeypadKey::Enter,
        sym::KP_Equal => KeypadKey::Equal,
        sym::KP_Separator => KeypadKey::Separator,
        sym::KP_Left => KeypadKey::Left,
        sym::KP_Right => KeypadKey::Right,
        sym::KP_Up => KeypadKey::Up,
        sym::KP_Down => KeypadKey::Down,
        // `KP_Page_Up` and `KP_Page_Down` are the same keysyms.
        sym::KP_Prior => KeypadKey::PageUp,
        sym::KP_Next => KeypadKey::PageDown,
        sym::KP_Home => KeypadKey::Home,
        sym::KP_End => KeypadKey::End,
        sym::KP_Insert => KeypadKey::Insert,
        sym::KP_Delete => KeypadKey::Delete,
        sym::KP_Begin => KeypadKey::Begin,
        _ => return None,
    })
}

/// The real modifiers each reported modifier maps to in one keymap, found once per keymap.
#[derive(Debug, Clone, Copy)]
struct ModMap {
    alt: RealMods,
    super_: RealMods,
    /// Hyper's real modifiers that Super does not use: Hyper sharing Super's modifier is not reported (else every
    /// Super chord would also be Hyper).
    hyper: RealMods,
    /// Meta's real modifiers that Alt does not use, by the same rule.
    meta: RealMods,
    num_lock: RealMods,
}

impl ModMap {
    fn new(keymap: &Keymap) -> Result<Self, XkbError> {
        let alt = keymap.real_mods(c"Alt")?;
        let super_ = keymap.real_mods(c"Super")?;
        Ok(Self {
            alt,
            super_,
            hyper: keymap.real_mods(c"Hyper")?.without(super_),
            meta: keymap.real_mods(c"Meta")?.without(alt),
            num_lock: keymap.real_mods(c"NumLock")?,
        })
    }

    /// The reported modifiers for the real modifiers `active`.
    fn key_mods(self, active: RealMods) -> KeyMods {
        [
            (RealMods::SHIFT, KeyMods::SHIFT),
            (self.alt, KeyMods::ALT),
            (RealMods::CONTROL, KeyMods::CTRL),
            (self.super_, KeyMods::SUPER),
            (self.hyper, KeyMods::HYPER),
            (self.meta, KeyMods::META),
            (RealMods::LOCK, KeyMods::CAPS_LOCK),
            (self.num_lock, KeyMods::NUM_LOCK),
        ]
        .into_iter()
        .filter(|&(real, _)| active.intersects(real))
        .fold(KeyMods::EMPTY, |mods, (_, bit)| mods.union(bit))
    }
}

/// A compiled keymap's state and its modifier map: the tap is on.
struct Xkb {
    state: State,
    map: ModMap,
}

impl Xkb {
    fn compile(keymap: &[u8]) -> Result<Self, KeymapError> {
        if keymap.len() > MAX_KEYMAP {
            return Err(KeymapError::TooLarge);
        }
        let text = keymap.strip_suffix(b"\0").unwrap_or(keymap);
        let keymap = Keymap::compile(text)?;
        Ok(Self {
            state: State::new(&keymap)?,
            map: ModMap::new(&keymap)?,
        })
    }

    fn mods(&self) -> KeyMods {
        self.map.key_mods(self.state.active())
    }
}

/// One keyboard's tap: its keymap's xkb state, its modifiers and whether it focuses our surface. Takes the
/// keyboard's events as calls.
#[derive(Default)]
pub(crate) struct KeyTracker {
    /// `None` while the tap is off: no keymap yet, or the last one could not be used.
    xkb: Option<Xkb>,
    /// Whether the keyboard focuses our surface (from its enter to its leave).
    focused: bool,
    /// The keyboard's seat (its `wl_seat` global's registry name), for the warning.
    seat: u32,
}

impl KeyTracker {
    /// The tracker of the keyboard on `seat`, with its tap off until a keymap arrives.
    fn new(seat: u32) -> Self {
        Self {
            seat,
            ..Self::default()
        }
    }

    /// `wl_keyboard.keymap` in the `xkb_v1` format: the keymap's bytes (a trailing NUL is stripped). A keymap that
    /// cannot be used turns the tap off; a later one that can turns it on again, with no modifiers active.
    pub(crate) fn keymap(&mut self, keymap: &[u8]) {
        match Xkb::compile(keymap) {
            Ok(xkb) => self.xkb = Some(xkb),
            Err(e) => self.keymap_unusable(&e),
        }
    }

    /// A keymap the dispatch could not read or that is in another format: the tap goes off, with one warning.
    pub(crate) fn keymap_unusable(&mut self, why: &KeymapError) {
        tracing::warn!(
            seat = self.seat,
            reason = %why,
            "the key tap is off for this keyboard: its keymap cannot be used"
        );
        self.xkb = None;
    }

    /// `wl_keyboard.modifiers`.
    pub(crate) fn modifiers(&mut self, depressed: u32, latched: u32, locked: u32, group: u32) {
        if let Some(xkb) = self.xkb.as_mut() {
            xkb.state.update_mask(depressed, latched, locked, group);
        }
    }

    /// `wl_keyboard.enter` on our surface.
    pub(crate) fn enter(&mut self) {
        self.focused = true;
    }

    /// `wl_keyboard.leave` from our surface.
    pub(crate) fn leave(&mut self) {
        self.focused = false;
    }

    /// `wl_keyboard.key`: a record when the keyboard focuses our surface, its tap is on and the key's keysym at the
    /// current state is a keypad keysym.
    pub(crate) fn key(&mut self, code: u32, action: KeyAction) -> Option<KeyRecord> {
        if !self.focused {
            return None;
        }
        let xkb = self.xkb.as_ref()?;
        // Wayland sends evdev codes; xkb keycodes are evdev codes plus 8.
        let keysym = xkb.state.key_sym(code.checked_add(8)?);
        let key = keypad_key(keysym)?;
        let record = KeyRecord {
            key,
            action,
            code,
            mods: xkb.mods(),
        };
        tracing::trace!(?record, keysym, "keypad key");
        Some(record)
    }

    /// The modifiers now; `None` while the keyboard does not focus our surface or its tap is off.
    pub(crate) fn mods(&self) -> Option<KeyMods> {
        self.xkb.as_ref().filter(|_| self.focused).map(Xkb::mods)
    }
}

/// One seat's keyboard.
struct Keyboard {
    seat: u32,
    tracker: KeyTracker,
    /// When it last sent a key or modifiers event while focusing our surface, by [`KeyTaps::clock`].
    typed_at: u64,
}

/// The session's key tap: one [`KeyTracker`] per keyboard, keyed by seat, and one record queue for all of them.
pub(crate) struct KeyTaps {
    /// One per seat with a keyboard (a handful at most).
    keyboards: Vec<Keyboard>,
    /// The records not yet drained, oldest first; at most [`MAX_KEY_RECORDS`] (the oldest is dropped).
    queue: VecDeque<KeyRecord>,
    /// Arrival order of key and modifiers events, for "last".
    clock: u64,
}

impl Default for KeyTaps {
    fn default() -> Self {
        Self {
            keyboards: Vec::new(),
            // Its whole capacity up front, so pushing and draining never allocate.
            queue: VecDeque::with_capacity(MAX_KEY_RECORDS),
            clock: 0,
        }
    }
}

impl KeyTaps {
    /// See [`KeyTracker::keymap`].
    pub(crate) fn keymap(&mut self, seat: u32, keymap: &[u8]) {
        self.keyboard(seat).tracker.keymap(keymap);
    }

    /// See [`KeyTracker::keymap_unusable`].
    pub(crate) fn keymap_unusable(&mut self, seat: u32, why: &KeymapError) {
        self.keyboard(seat).tracker.keymap_unusable(why);
    }

    /// See [`KeyTracker::modifiers`].
    pub(crate) fn modifiers(
        &mut self,
        seat: u32,
        depressed: u32,
        latched: u32,
        locked: u32,
        group: u32,
    ) {
        self.clock += 1;
        let clock = self.clock;
        let keyboard = self.keyboard(seat);
        keyboard
            .tracker
            .modifiers(depressed, latched, locked, group);
        if keyboard.tracker.focused {
            keyboard.typed_at = clock;
        }
    }

    /// See [`KeyTracker::enter`].
    pub(crate) fn enter(&mut self, seat: u32) {
        self.keyboard(seat).tracker.enter();
    }

    /// See [`KeyTracker::leave`].
    pub(crate) fn leave(&mut self, seat: u32) {
        self.keyboard(seat).tracker.leave();
    }

    /// See [`KeyTracker::key`]; a record joins the queue, pushing out the oldest when it is full.
    pub(crate) fn key(&mut self, seat: u32, code: u32, action: KeyAction) {
        self.clock += 1;
        let clock = self.clock;
        let keyboard = self.keyboard(seat);
        if keyboard.tracker.focused {
            keyboard.typed_at = clock;
        }
        if let Some(record) = keyboard.tracker.key(code, action) {
            if self.queue.len() == MAX_KEY_RECORDS {
                self.queue.pop_front();
            }
            self.queue.push_back(record);
        }
    }

    /// The seat's keyboard is gone (the seat lost it, or the seat itself went).
    pub(crate) fn forget(&mut self, seat: u32) {
        self.keyboards.retain(|k| k.seat != seat);
    }

    /// The seat's keyboard, made on its first event (the keymap, which the compositor sends first).
    fn keyboard(&mut self, seat: u32) -> &mut Keyboard {
        let i = if let Some(i) = self.keyboards.iter().position(|k| k.seat == seat) {
            i
        } else {
            self.keyboards.push(Keyboard {
                seat,
                tracker: KeyTracker::new(seat),
                typed_at: 0,
            });
            self.keyboards.len() - 1
        };
        &mut self.keyboards[i]
    }
}

impl KeyTap for KeyTaps {
    fn drain(&mut self, out: &mut Vec<KeyRecord>) {
        // The queue keeps its buffer; `out` grows only if the caller's buffer is too small.
        out.extend(self.queue.drain(..));
    }

    /// The modifiers of the keyboard that last sent a key or modifiers event while focusing our surface (among
    /// those that still focus it); `None` when none does or that keyboard's tap is off.
    fn mods_now(&self) -> Option<KeyMods> {
        self.keyboards
            .iter()
            .filter(|k| k.tracker.focused)
            .max_by_key(|k| k.typed_at)
            .and_then(|k| k.tracker.mods())
    }
}

#[cfg(test)]
mod tests;
