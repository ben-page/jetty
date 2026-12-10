use egui::{Event, Key, Modifiers};
use jetty_platform::conformance::key_tap_conformance;
use jetty_platform::{KeyAction, KeyMods, KeyRecord, KeypadKey, MAX_KEY_RECORDS};

use super::*;

fn key(key: Key, pressed: bool, repeat: bool) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat,
        modifiers: Modifiers::NONE,
    }
}

/// A first press of `k` (no repeat).
fn press(k: Key) -> Event {
    key(k, true, false)
}

fn record(key: KeypadKey, action: KeyAction, mods: KeyMods) -> KeyRecord {
    KeyRecord {
        key,
        action,
        code: 79,
        mods,
    }
}

/// A press record with Num Lock on.
fn pressed(key: KeypadKey) -> KeyRecord {
    record(key, KeyAction::Press, KeyMods::NUM_LOCK)
}

fn tag(key: KeypadKey, mods: KeyMods) -> KeypadTag {
    KeypadTag { key, mods }
}

/// A tagger and the fake tap it drains, which the test fills between frames.
struct Rig {
    tap: FakeTap,
    tagger: KeyTagger,
}

impl Rig {
    fn new() -> Self {
        Self {
            tap: FakeTap::default(),
            tagger: KeyTagger::default(),
        }
    }

    /// Starts a frame in which the tap has `records`.
    fn frame(&mut self, records: &[KeyRecord]) {
        for r in records {
            self.tap.push(*r);
        }
        self.tagger.begin_frame(&mut self.tap);
    }

    fn tag(&mut self, ev: &Event) -> Option<KeypadTag> {
        self.tagger.tag(ev)
    }

    fn pending(&self) -> Vec<KeypadKey> {
        self.tagger.pending_keys().collect()
    }
}

#[test]
fn every_keypad_key_predicts_the_key_egui_sends() {
    use KeypadKey as K;
    let table = [
        (K::Kp0, Some(Key::Num0)),
        (K::Kp1, Some(Key::Num1)),
        (K::Kp2, Some(Key::Num2)),
        (K::Kp3, Some(Key::Num3)),
        (K::Kp4, Some(Key::Num4)),
        (K::Kp5, Some(Key::Num5)),
        (K::Kp6, Some(Key::Num6)),
        (K::Kp7, Some(Key::Num7)),
        (K::Kp8, Some(Key::Num8)),
        (K::Kp9, Some(Key::Num9)),
        (K::Decimal, Some(Key::Period)),
        (K::Divide, Some(Key::Slash)),
        (K::Subtract, Some(Key::Minus)),
        (K::Add, Some(Key::Plus)),
        (K::Enter, Some(Key::Enter)),
        (K::Equal, Some(Key::Equals)),
        (K::Separator, Some(Key::Comma)),
        (K::Left, Some(Key::ArrowLeft)),
        (K::Right, Some(Key::ArrowRight)),
        (K::Up, Some(Key::ArrowUp)),
        (K::Down, Some(Key::ArrowDown)),
        (K::PageUp, Some(Key::PageUp)),
        (K::PageDown, Some(Key::PageDown)),
        (K::Home, Some(Key::Home)),
        (K::End, Some(Key::End)),
        (K::Insert, Some(Key::Insert)),
        (K::Delete, Some(Key::Delete)),
        (K::Begin, Some(Key::Num5)),
        (K::Multiply, None),
    ];
    let keys: std::collections::HashSet<_> = table.iter().map(|(k, _)| *k).collect();
    assert_eq!(
        keys.len(),
        KeypadKey::ALL.len(),
        "the table names every keypad key once"
    );
    for (k, expected) in table {
        assert_eq!(predicted_key(k), expected, "{k:?}");
    }
}

#[test]
fn a_keypad_record_tags_the_press_it_predicts() {
    let mut rig = Rig::new();
    let mods = KeyMods::NUM_LOCK.union(KeyMods::SUPER);
    rig.frame(&[record(KeypadKey::Kp4, KeyAction::Press, mods)]);
    assert_eq!(rig.tag(&press(Key::Num4)), Some(tag(KeypadKey::Kp4, mods)));
    assert_eq!(rig.tag(&press(Key::Num4)), None, "a record tags one press");
}

#[test]
fn num_lock_off_keypad_four_tags_the_arrow() {
    let mut rig = Rig::new();
    rig.frame(&[record(KeypadKey::Left, KeyAction::Press, KeyMods::EMPTY)]);
    assert_eq!(rig.tag(&press(Key::Num4)), None);
    assert_eq!(
        rig.tag(&press(Key::ArrowLeft)),
        Some(tag(KeypadKey::Left, KeyMods::EMPTY))
    );
}

#[test]
fn a_press_with_no_record_is_untagged() {
    let mut rig = Rig::new();
    rig.frame(&[]);
    assert_eq!(rig.tag(&press(Key::Num4)), None);
    // A press no record predicts consumes none.
    rig.frame(&[pressed(KeypadKey::Kp5)]);
    assert_eq!(rig.tag(&press(Key::Num4)), None);
    assert_eq!(rig.pending(), [KeypadKey::Kp5]);
    assert_eq!(
        rig.tag(&press(Key::Num5)),
        Some(tag(KeypadKey::Kp5, KeyMods::NUM_LOCK))
    );
}

#[test]
fn a_record_egui_never_reported_is_dropped_by_a_later_match() {
    let mut rig = Rig::new();
    rig.frame(&[pressed(KeypadKey::Enter), pressed(KeypadKey::Kp4)]);
    assert_eq!(
        rig.tag(&press(Key::Num4)),
        Some(tag(KeypadKey::Kp4, KeyMods::NUM_LOCK))
    );
    assert_eq!(rig.tag(&press(Key::Enter)), None);
    assert_eq!(rig.pending(), []);
}

#[test]
fn a_text_only_record_survives_a_later_match_until_it_ages_out() {
    let mut rig = Rig::new();
    rig.frame(&[pressed(KeypadKey::Multiply), pressed(KeypadKey::Kp4)]);
    assert_eq!(
        rig.tag(&press(Key::Num4)),
        Some(tag(KeypadKey::Kp4, KeyMods::NUM_LOCK))
    );
    assert_eq!(
        rig.pending(),
        [KeypadKey::Multiply],
        "a match skips a text-only record (Task 6 matches it to its text)"
    );
    rig.frame(&[]);
    assert_eq!(rig.pending(), [KeypadKey::Multiply]);
    rig.frame(&[]);
    assert_eq!(rig.pending(), [], "it ages out like any record");
}

#[test]
fn a_record_matched_in_the_next_frame_tags_its_press() {
    let mut rig = Rig::new();
    rig.frame(&[pressed(KeypadKey::Kp1)]);
    rig.frame(&[]);
    assert_eq!(
        rig.tag(&press(Key::Num1)),
        Some(tag(KeypadKey::Kp1, KeyMods::NUM_LOCK))
    );
}

#[test]
fn a_record_two_frames_old_is_dropped() {
    let mut rig = Rig::new();
    rig.frame(&[pressed(KeypadKey::Kp1)]);
    rig.frame(&[]);
    rig.frame(&[pressed(KeypadKey::Kp2)]);
    assert_eq!(rig.tag(&press(Key::Num1)), None);
    assert_eq!(rig.pending(), [KeypadKey::Kp2]);
}

#[test]
fn repeats_releases_and_text_consume_no_record() {
    let mut rig = Rig::new();
    rig.frame(&[pressed(KeypadKey::Kp1)]);
    assert_eq!(rig.tag(&key(Key::Num1, true, true)), None, "a repeat");
    assert_eq!(rig.tag(&key(Key::Num1, false, false)), None, "a release");
    assert_eq!(rig.tag(&Event::Text("1".into())), None, "text");
    assert_eq!(rig.tag(&Event::WindowFocused(true)), None);
    assert_eq!(rig.pending(), [KeypadKey::Kp1]);
    assert_eq!(
        rig.tag(&press(Key::Num1)),
        Some(tag(KeypadKey::Kp1, KeyMods::NUM_LOCK))
    );
}

#[test]
fn forget_drops_every_pending_record() {
    let mut rig = Rig::new();
    rig.frame(&[pressed(KeypadKey::Kp1), pressed(KeypadKey::Multiply)]);
    rig.tagger.forget();
    assert_eq!(rig.pending(), []);
    assert_eq!(rig.tag(&press(Key::Num1)), None);
    // Records drained after it tag as before.
    rig.frame(&[pressed(KeypadKey::Kp2)]);
    assert_eq!(
        rig.tag(&press(Key::Num2)),
        Some(tag(KeypadKey::Kp2, KeyMods::NUM_LOCK))
    );
}

#[test]
fn a_main_row_twin_before_its_keypad_press_takes_the_tag() {
    // ADR-0033: a main-row key and its keypad twin pressed within one frame can swap names; each still types once.
    let mut rig = Rig::new();
    rig.frame(&[pressed(KeypadKey::Kp1)]);
    let main_row = press(Key::Num1);
    let keypad = press(Key::Num1);
    assert_eq!(
        rig.tag(&main_row),
        Some(tag(KeypadKey::Kp1, KeyMods::NUM_LOCK)),
        "the first press egui reports takes the record"
    );
    assert_eq!(rig.tag(&keypad), None);
}

#[test]
fn two_presses_of_one_keypad_key_in_a_frame_tag_in_order() {
    let mut rig = Rig::new();
    rig.frame(&[
        record(KeypadKey::Kp7, KeyAction::Press, KeyMods::NUM_LOCK),
        record(KeypadKey::Kp7, KeyAction::Release, KeyMods::NUM_LOCK),
        record(
            KeypadKey::Kp7,
            KeyAction::Press,
            KeyMods::NUM_LOCK.union(KeyMods::HYPER),
        ),
    ]);
    assert_eq!(
        rig.tag(&press(Key::Num7)),
        Some(tag(KeypadKey::Kp7, KeyMods::NUM_LOCK))
    );
    assert_eq!(
        rig.tag(&press(Key::Num7)),
        Some(tag(KeypadKey::Kp7, KeyMods::NUM_LOCK.union(KeyMods::HYPER)))
    );
    assert_eq!(rig.tag(&press(Key::Num7)), None);
}

#[test]
fn a_release_record_is_never_pending() {
    // A key held when the keyboard entered the window: its release comes with no press.
    let mut rig = Rig::new();
    rig.frame(&[record(
        KeypadKey::Kp1,
        KeyAction::Release,
        KeyMods::NUM_LOCK,
    )]);
    assert_eq!(rig.pending(), []);
    assert_eq!(rig.tag(&press(Key::Num1)), None);
}

#[test]
fn sixty_five_records_in_one_drain_all_tag() {
    // One more than a tap may append: the tagger neither panics nor loses one.
    let mut rig = Rig::new();
    let records = vec![pressed(KeypadKey::Kp1); MAX_KEY_RECORDS + 1];
    rig.frame(&records);
    for i in 0..=MAX_KEY_RECORDS {
        assert_eq!(
            rig.tag(&press(Key::Num1)),
            Some(tag(KeypadKey::Kp1, KeyMods::NUM_LOCK)),
            "press {i}"
        );
    }
    assert_eq!(rig.tag(&press(Key::Num1)), None);
}

#[test]
fn a_flood_of_records_keeps_the_newest_within_the_cap() {
    let mut rig = Rig::new();
    let mut records = vec![pressed(KeypadKey::Kp1); MAX_KEY_RECORDS];
    records.extend(vec![pressed(KeypadKey::Kp2); PENDING_CAP]);
    rig.frame(&records);
    assert_eq!(rig.pending().len(), PENDING_CAP);
    assert_eq!(rig.tag(&press(Key::Num1)), None, "the oldest are dropped");
    for _ in 0..PENDING_CAP {
        assert!(rig.tag(&press(Key::Num2)).is_some());
    }
}

#[test]
fn begin_frame_keeps_the_taps_modifiers() {
    let mut rig = Rig::new();
    assert_eq!(rig.tagger.mods_now(), None);
    rig.tap
        .set_mods(Some(KeyMods::SUPER.union(KeyMods::CAPS_LOCK)));
    rig.frame(&[]);
    assert_eq!(
        rig.tagger.mods_now(),
        Some(KeyMods::SUPER.union(KeyMods::CAPS_LOCK))
    );
    rig.tap.set_mods(None);
    rig.frame(&[]);
    assert_eq!(rig.tagger.mods_now(), None);
}

#[test]
fn frames_allocate_nothing_once_warm() {
    let mut rig = Rig::new();
    let before = rig.tagger.capacities();
    let records = vec![pressed(KeypadKey::Kp3); MAX_KEY_RECORDS];
    for _ in 0..10 {
        rig.frame(&records);
        rig.tag(&press(Key::Num3));
    }
    assert_eq!(rig.tagger.capacities(), before);
}

#[test]
fn the_fake_tap_conforms() {
    let expected = [
        pressed(KeypadKey::Kp1),
        record(KeypadKey::Kp1, KeyAction::Release, KeyMods::NUM_LOCK),
        pressed(KeypadKey::Multiply),
    ];
    let tap = FakeTap::default();
    tap.set_mods(Some(KeyMods::META));
    for r in expected {
        tap.push(r);
    }
    key_tap_conformance(tap, &expected);
}
