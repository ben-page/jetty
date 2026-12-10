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
}

impl KeyTracker {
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
        tracing::warn!(reason = %why, "the key tap is off for this keyboard: its keymap cannot be used");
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
                tracker: KeyTracker::default(),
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
mod tests {
    use std::io::{Seek, SeekFrom, Write};

    use super::*;
    use crate::conformance::key_tap_conformance;
    use crate::keys::{KeyAction, KeyMods, KeyRecord, KeyTap, KeypadKey, MAX_KEY_RECORDS};
    use crate::xkb::library;

    const SHARED: &[u8] = include_bytes!("../../testdata/keymap-shared.xkb");
    const OWN: &[u8] = include_bytes!("../../testdata/keymap-own.xkb");

    // Real modifier masks, as compositors send them (pinned by the xkb wrapper's tests).
    const SHIFT: u32 = 1;
    const LOCK: u32 = 1 << 1;
    const MOD1: u32 = 1 << 3;
    const MOD2: u32 = 1 << 4;
    const MOD3: u32 = 1 << 5;
    const MOD4: u32 = 1 << 6;
    const MOD5: u32 = 1 << 7;

    // Wayland key codes (evdev).
    const MAIN_4: u32 = 5;
    const A: u32 = 30;
    const KP_MULTIPLY: u32 = 55;
    const KP_4: u32 = 75;
    const KP_5: u32 = 76;
    const KP_ADD: u32 = 78;
    const KP_DECIMAL: u32 = 83;
    const KP_ENTER: u32 = 96;

    const SEAT_A: u32 = 3;
    const SEAT_B: u32 = 9;

    fn needs_xkb() {
        assert!(
            library().is_ok(),
            "this test needs libxkbcommon (libxkbcommon.so.0), which could not be loaded"
        );
    }

    /// A focused tracker on `keymap`.
    fn tracker(keymap: &[u8]) -> KeyTracker {
        needs_xkb();
        let mut t = KeyTracker::default();
        t.keymap(keymap);
        t.enter();
        t
    }

    fn rec(key: KeypadKey, action: KeyAction, code: u32, mods: KeyMods) -> KeyRecord {
        KeyRecord {
            key,
            action,
            code,
            mods,
        }
    }

    /// The modifiers a keypad press reports with these masks.
    fn mods_with(t: &mut KeyTracker, depressed: u32, locked: u32) -> KeyMods {
        t.modifiers(depressed, 0, locked, 0);
        let record = t.key(KP_ENTER, KeyAction::Press).expect("a keypad record");
        assert_eq!(t.mods(), Some(record.mods), "mods() agrees with the record");
        record.mods
    }

    #[test]
    fn keypad_four_with_num_lock_is_kp4_with_the_num_lock_bit() {
        let mut t = tracker(SHARED);
        t.modifiers(0, 0, MOD2, 0);
        assert_eq!(
            t.key(KP_4, KeyAction::Press),
            Some(rec(
                KeypadKey::Kp4,
                KeyAction::Press,
                KP_4,
                KeyMods::NUM_LOCK
            ))
        );
        assert_eq!(
            t.key(KP_4, KeyAction::Release),
            Some(rec(
                KeypadKey::Kp4,
                KeyAction::Release,
                KP_4,
                KeyMods::NUM_LOCK
            ))
        );
    }

    #[test]
    fn keypad_four_without_num_lock_is_kp_left() {
        let mut t = tracker(SHARED);
        t.modifiers(0, 0, 0, 0);
        assert_eq!(
            t.key(KP_4, KeyAction::Press),
            Some(rec(KeypadKey::Left, KeyAction::Press, KP_4, KeyMods::EMPTY))
        );
    }

    #[test]
    fn shift_keypad_four_with_num_lock_is_kp_left() {
        let mut t = tracker(SHARED);
        t.modifiers(SHIFT, 0, MOD2, 0);
        assert_eq!(
            t.key(KP_4, KeyAction::Press),
            Some(rec(
                KeypadKey::Left,
                KeyAction::Press,
                KP_4,
                KeyMods::SHIFT.union(KeyMods::NUM_LOCK)
            ))
        );
    }

    #[test]
    fn a_main_row_key_makes_no_record() {
        let mut t = tracker(SHARED);
        for locked in [0, MOD2] {
            t.modifiers(0, 0, locked, 0);
            assert_eq!(t.key(MAIN_4, KeyAction::Press), None, "main-row 4");
            assert_eq!(t.key(A, KeyAction::Press), None, "a");
            assert_eq!(t.key(A, KeyAction::Release), None, "a released");
        }
    }

    #[test]
    fn the_fixtures_keypad_keys_have_their_names() {
        let mut t = tracker(SHARED);
        let name = |t: &mut KeyTracker, code| t.key(code, KeyAction::Press).map(|r| r.key);
        t.modifiers(0, 0, MOD2, 0);
        assert_eq!(name(&mut t, KP_5), Some(KeypadKey::Kp5));
        assert_eq!(name(&mut t, KP_DECIMAL), Some(KeypadKey::Decimal));
        assert_eq!(name(&mut t, KP_ADD), Some(KeypadKey::Add));
        assert_eq!(name(&mut t, KP_MULTIPLY), Some(KeypadKey::Multiply));
        assert_eq!(name(&mut t, KP_ENTER), Some(KeypadKey::Enter));
        t.modifiers(0, 0, 0, 0);
        assert_eq!(name(&mut t, KP_5), Some(KeypadKey::Begin));
        assert_eq!(name(&mut t, KP_DECIMAL), Some(KeypadKey::Delete));
        assert_eq!(
            name(&mut t, u32::MAX),
            None,
            "a code past the keycode range"
        );
    }

    #[test]
    fn every_keypad_keysym_names_its_key() {
        use xkbcommon_dl::keysyms as k;
        let table = [
            (k::KP_0, KeypadKey::Kp0),
            (k::KP_1, KeypadKey::Kp1),
            (k::KP_2, KeypadKey::Kp2),
            (k::KP_3, KeypadKey::Kp3),
            (k::KP_4, KeypadKey::Kp4),
            (k::KP_5, KeypadKey::Kp5),
            (k::KP_6, KeypadKey::Kp6),
            (k::KP_7, KeypadKey::Kp7),
            (k::KP_8, KeypadKey::Kp8),
            (k::KP_9, KeypadKey::Kp9),
            (k::KP_Decimal, KeypadKey::Decimal),
            (k::KP_Divide, KeypadKey::Divide),
            (k::KP_Multiply, KeypadKey::Multiply),
            (k::KP_Subtract, KeypadKey::Subtract),
            (k::KP_Add, KeypadKey::Add),
            (k::KP_Enter, KeypadKey::Enter),
            (k::KP_Equal, KeypadKey::Equal),
            (k::KP_Separator, KeypadKey::Separator),
            (k::KP_Left, KeypadKey::Left),
            (k::KP_Right, KeypadKey::Right),
            (k::KP_Up, KeypadKey::Up),
            (k::KP_Down, KeypadKey::Down),
            (k::KP_Prior, KeypadKey::PageUp),
            (k::KP_Page_Up, KeypadKey::PageUp),
            (k::KP_Next, KeypadKey::PageDown),
            (k::KP_Page_Down, KeypadKey::PageDown),
            (k::KP_Home, KeypadKey::Home),
            (k::KP_End, KeypadKey::End),
            (k::KP_Insert, KeypadKey::Insert),
            (k::KP_Delete, KeypadKey::Delete),
            (k::KP_Begin, KeypadKey::Begin),
        ];
        for (sym, key) in table {
            assert_eq!(keypad_key(sym), Some(key), "{sym:#x}");
        }
        let named: std::collections::HashSet<_> = table.iter().map(|&(_, key)| key).collect();
        assert_eq!(
            named.len(),
            KeypadKey::ALL.len(),
            "every keypad key has a keysym"
        );
        for sym in [
            k::_4,
            k::a,
            k::Return,
            k::Left,
            k::KP_Tab,
            k::KP_Space,
            k::KP_F1,
            0,
        ] {
            assert_eq!(keypad_key(sym), None, "{sym:#x} is not a keypad key");
        }
    }

    #[test]
    fn super_held_sets_super_not_hyper_when_they_share_mod4() {
        let mut t = tracker(SHARED);
        assert_eq!(mods_with(&mut t, MOD4, 0), KeyMods::SUPER);
    }

    #[test]
    fn hyper_has_its_own_bit_on_its_own_modifier() {
        let mut t = tracker(OWN);
        assert_eq!(mods_with(&mut t, MOD3, 0), KeyMods::HYPER, "Hyper on Mod3");
        assert_eq!(mods_with(&mut t, MOD4, 0), KeyMods::SUPER, "Super on Mod4");
        assert_eq!(mods_with(&mut t, MOD5, 0), KeyMods::META, "Meta on Mod5");
        assert_eq!(mods_with(&mut t, MOD1, 0), KeyMods::ALT, "Alt on Mod1");
        assert_eq!(
            mods_with(&mut t, MOD3 | MOD4, 0),
            KeyMods::SUPER.union(KeyMods::HYPER),
            "both"
        );
    }

    #[test]
    fn meta_sharing_alt_is_not_reported() {
        let mut t = tracker(SHARED);
        assert_eq!(mods_with(&mut t, MOD1, 0), KeyMods::ALT);
    }

    #[test]
    fn caps_lock_on_sets_the_caps_lock_bit() {
        let mut t = tracker(SHARED);
        assert_eq!(mods_with(&mut t, 0, LOCK), KeyMods::CAPS_LOCK);
        assert_eq!(
            mods_with(&mut t, 0, LOCK | MOD2),
            KeyMods::CAPS_LOCK.union(KeyMods::NUM_LOCK),
            "with Num Lock"
        );
        assert_eq!(mods_with(&mut t, 0, 0), KeyMods::EMPTY, "both off");
    }

    #[test]
    fn keys_outside_our_focus_make_no_record() {
        needs_xkb();
        let mut t = KeyTracker::default();
        t.keymap(SHARED);
        assert_eq!(t.key(KP_4, KeyAction::Press), None, "before enter");
        assert_eq!(t.mods(), None, "no mods before enter");
        t.enter();
        assert!(t.key(KP_4, KeyAction::Press).is_some(), "after enter");
        t.leave();
        assert_eq!(t.key(KP_4, KeyAction::Release), None, "after leave");
        assert_eq!(t.mods(), None, "no mods after leave");
    }

    #[test]
    fn a_new_keymap_replaces_the_old() {
        let mut t = tracker(SHARED);
        assert_eq!(
            mods_with(&mut t, MOD3, 0),
            KeyMods::EMPTY,
            "Mod3 is nothing in the shared keymap"
        );
        assert_eq!(
            mods_with(&mut t, MOD4, 0),
            KeyMods::SUPER,
            "Super, without Hyper"
        );
        t.keymap(OWN);
        assert_eq!(
            mods_with(&mut t, MOD3, 0),
            KeyMods::HYPER,
            "Hyper follows to Mod3"
        );
        assert_eq!(
            mods_with(&mut t, MOD4, 0),
            KeyMods::SUPER,
            "Super stays on Mod4"
        );
    }

    #[test]
    fn a_bad_keymap_turns_the_tap_off_until_a_good_one() {
        let mut t = tracker(SHARED);
        // The shared keymap padded past the cap: it would compile, so only the cap refuses it.
        let mut oversized = SHARED.to_vec();
        oversized.resize(MAX_KEYMAP + 1, b' ');
        for (bad, what) in [
            (oversized.as_slice(), "oversized"),
            (&[0xff, 0xfe, 0x00, 0x01][..], "not text"),
            (&b""[..], "empty"),
            (&b"\0"[..], "only a NUL"),
        ] {
            t.keymap(SHARED);
            assert!(
                t.key(KP_4, KeyAction::Press).is_some(),
                "on before the {what} keymap"
            );
            t.keymap(bad);
            assert_eq!(
                t.key(KP_4, KeyAction::Press),
                None,
                "off after the {what} keymap"
            );
            assert_eq!(t.mods(), None, "no mods after the {what} keymap");
            t.modifiers(MOD4, 0, MOD2, 0);
            assert_eq!(
                t.mods(),
                None,
                "modifiers with the tap off after the {what} keymap"
            );
        }
        // As the compositor sends it: with its trailing NUL.
        let mut with_nul = SHARED.to_vec();
        with_nul.push(0);
        t.keymap(&with_nul);
        assert_eq!(mods_with(&mut t, MOD4, 0), KeyMods::SUPER, "on again");
        t.keymap_unusable(&KeymapError::Format);
        assert_eq!(
            t.mods(),
            None,
            "off after a keymap the dispatch could not use"
        );

        // A keymap before any modifiers event: no modifiers yet.
        let mut fresh = tracker(SHARED);
        assert_eq!(
            fresh.key(KP_4, KeyAction::Press),
            Some(rec(KeypadKey::Left, KeyAction::Press, KP_4, KeyMods::EMPTY))
        );
        // Key and modifiers events with no keymap yet.
        let mut none = KeyTracker::default();
        none.enter();
        none.modifiers(MOD4, 0, MOD2, 0);
        assert_eq!(
            none.key(KP_4, KeyAction::Press),
            None,
            "a key with no keymap"
        );
        assert_eq!(none.mods(), None, "no mods with no keymap");
    }

    #[test]
    fn the_keymap_is_read_without_moving_the_file_offset() {
        let mut file = tempfile::tempfile().expect("a temp file");
        let mut contents = SHARED.to_vec();
        contents.push(0);
        file.write_all(&contents).expect("write");
        file.seek(SeekFrom::Start(5)).expect("seek");
        let size = u32::try_from(contents.len()).expect("the fixture fits in u32");

        assert_eq!(
            read_keymap(&file, size).expect("read"),
            contents,
            "read whole, from offset 0"
        );
        assert_eq!(
            file.stream_position().expect("position"),
            5,
            "the offset is untouched"
        );

        assert!(
            read_keymap(&file, size + 1).is_err(),
            "a size past the file's end"
        );
        let over = u32::try_from(MAX_KEYMAP + 1).expect("the cap fits in u32");
        assert!(
            matches!(read_keymap(&file, over), Err(KeymapError::TooLarge)),
            "a size past the cap is refused before reading"
        );
        assert_eq!(
            file.stream_position().expect("position"),
            5,
            "still untouched"
        );
    }

    /// Key taps with one focused keyboard per seat, each on the shared keymap.
    fn taps(seats: &[u32]) -> KeyTaps {
        needs_xkb();
        let mut taps = KeyTaps::default();
        for &seat in seats {
            taps.keymap(seat, SHARED);
            taps.enter(seat);
        }
        taps
    }

    #[test]
    fn the_record_queue_keeps_the_newest() {
        let mut taps = taps(&[SEAT_A]);
        taps.modifiers(SEAT_A, 0, 0, MOD2, 0);
        let codes = [
            KP_4,
            KP_5,
            KP_ADD,
            KP_MULTIPLY,
            KP_ENTER,
            KP_DECIMAL,
            MAIN_4,
        ];
        let events: Vec<(u32, KeyAction)> = (0..=MAX_KEY_RECORDS)
            .map(|i| {
                let code = codes[i % (codes.len() - 1)];
                let action = if i % 3 == 0 {
                    KeyAction::Release
                } else {
                    KeyAction::Press
                };
                (code, action)
            })
            .collect();
        assert_eq!(events.len(), 65);
        for &(code, action) in &events {
            taps.key(SEAT_A, code, action);
        }
        let mut out = Vec::new();
        taps.drain(&mut out);
        let got: Vec<(u32, KeyAction)> = out.iter().map(|r| (r.code, r.action)).collect();
        assert_eq!(got, events[1..], "the oldest record is dropped");

        // A non-keypad key makes no record, so it never pushes a record out.
        taps.key(SEAT_A, MAIN_4, KeyAction::Press);
        taps.drain(&mut out);
        assert_eq!(out.len(), MAX_KEY_RECORDS, "nothing new");
    }

    #[test]
    fn the_mods_are_the_last_typing_keyboards() {
        let mut taps = taps(&[SEAT_A, SEAT_B]);
        taps.modifiers(SEAT_A, MOD4, 0, 0, 0);
        assert_eq!(taps.mods_now(), Some(KeyMods::SUPER), "A's modifiers");
        taps.modifiers(SEAT_B, MOD1, 0, 0, 0);
        assert_eq!(
            taps.mods_now(),
            Some(KeyMods::ALT),
            "B's modifiers came last"
        );
        taps.key(SEAT_A, MAIN_4, KeyAction::Press);
        assert_eq!(
            taps.mods_now(),
            Some(KeyMods::SUPER),
            "A typed last, with any key"
        );

        // Adversarial: the last typing keyboard leaves; the other still focuses our surface.
        taps.leave(SEAT_A);
        assert_eq!(taps.mods_now(), Some(KeyMods::ALT), "A left: B's");
        taps.modifiers(SEAT_A, MOD4 | MOD1, 0, 0, 0);
        assert_eq!(
            taps.mods_now(),
            Some(KeyMods::ALT),
            "A's events outside our focus do not count"
        );
        taps.leave(SEAT_B);
        assert_eq!(taps.mods_now(), None, "no keyboard focuses our surface");

        // The last typing keyboard's tap goes off.
        taps.enter(SEAT_B);
        taps.modifiers(SEAT_B, MOD1, 0, 0, 0);
        taps.keymap(SEAT_B, b"");
        assert_eq!(taps.mods_now(), None, "B's tap is off");
        taps.forget(SEAT_B);
        assert_eq!(taps.mods_now(), None, "B is gone");
    }

    #[test]
    fn records_from_every_keyboard_share_one_queue_in_arrival_order() {
        let mut taps = taps(&[SEAT_A, SEAT_B]);
        taps.modifiers(SEAT_B, MOD4, 0, MOD2, 0);
        taps.key(SEAT_A, KP_4, KeyAction::Press);
        taps.key(SEAT_B, KP_4, KeyAction::Press);
        taps.key(SEAT_A, KP_4, KeyAction::Release);
        let mut out = Vec::new();
        taps.drain(&mut out);
        let b_mods = KeyMods::SUPER.union(KeyMods::NUM_LOCK);
        assert_eq!(
            out,
            [
                rec(KeypadKey::Left, KeyAction::Press, KP_4, KeyMods::EMPTY),
                rec(KeypadKey::Kp4, KeyAction::Press, KP_4, b_mods),
                rec(KeypadKey::Left, KeyAction::Release, KP_4, KeyMods::EMPTY),
            ]
        );
    }

    #[test]
    fn key_taps_conform() {
        let mut taps = taps(&[SEAT_A]);
        taps.modifiers(SEAT_A, MOD4, 0, MOD2, 0);
        taps.key(SEAT_A, KP_4, KeyAction::Press);
        taps.key(SEAT_A, KP_ENTER, KeyAction::Press);
        let mods = KeyMods::SUPER.union(KeyMods::NUM_LOCK);
        key_tap_conformance(
            taps,
            &[
                rec(KeypadKey::Kp4, KeyAction::Press, KP_4, mods),
                rec(KeypadKey::Enter, KeyAction::Press, KP_ENTER, mods),
            ],
        );
    }
}
