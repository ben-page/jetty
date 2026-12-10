use std::io::{Seek, SeekFrom, Write};

use super::*;
use crate::conformance::key_tap_conformance;
use crate::keys::{KeyAction, KeyMods, KeyRecord, KeyTap, KeypadKey, MAX_KEY_RECORDS};
use crate::xkb::library;

const SHARED: &[u8] = include_bytes!("../../../testdata/keymap-shared.xkb");
const OWN: &[u8] = include_bytes!("../../../testdata/keymap-own.xkb");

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
