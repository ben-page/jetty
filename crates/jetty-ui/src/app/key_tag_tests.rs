//! The app feeds the key tagger every frame (ADR-0033): each event of a frame is tagged once, whichever path takes
//! the frame, and losing the window's focus drops what is pending.

use egui::{Event, Key, Modifiers};
use jetty_config::{Action, parse_chord};
use jetty_platform::{KeyAction, KeyMods, KeyRecord, KeypadKey};
use jetty_protocol::{OverviewRequest, SplitDir};

use super::test_support::{split, term, term_view};
use super::{ClientApp, Dialog};
use crate::key_tags::{FakeTap, KeypadTag};

fn key(key: Key, pressed: bool, modifiers: Modifiers) -> Event {
    Event::Key {
        key,
        physical_key: Some(key),
        pressed,
        repeat: false,
        modifiers,
    }
}

fn press(k: Key) -> Event {
    key(k, true, Modifiers::NONE)
}

/// A press and its release in one frame, so egui calls the next press a first press, not a repeat.
fn tap_key(k: Key) -> Vec<Event> {
    vec![press(k), key(k, false, Modifiers::NONE)]
}

const KP4: KeyRecord = KeyRecord {
    key: KeypadKey::Kp4,
    action: KeyAction::Press,
    code: 83,
    mods: KeyMods::NUM_LOCK,
};

const KP4_TAG: Option<KeypadTag> = Some(KeypadTag {
    key: KeypadKey::Kp4,
    mods: KeyMods::NUM_LOCK,
});

/// Terminals 1 and 2, the keyboard on terminal 1, the app draining `tap`. One frame has run.
fn app_with(tap: &FakeTap) -> ClientApp {
    let mut app = ClientApp::for_test();
    app.set_key_tap(Box::new(tap.clone()));
    app.show(split(SplitDir::Right, term(1), term(2)));
    app.add_term(term(1), term_view(80, 24, 100, 0));
    app.add_term(term(2), term_view(80, 24, 100, 0));
    app.focused = Some(term(1));
    app.key_frame(Vec::new());
    app
}

#[test]
fn a_keypad_press_is_tagged_in_its_frame() {
    let tap = FakeTap::default();
    let mut app = app_with(&tap);
    tap.push(KP4);
    app.key_frame(vec![
        press(Key::Num4),
        Event::Text("4".into()),
        key(Key::Num4, false, Modifiers::NONE),
    ]);
    assert_eq!(app.tags, [KP4_TAG, None, None]);
}

#[test]
fn a_dialog_frame_consumes_its_keypad_record() {
    let tap = FakeTap::default();
    let mut app = app_with(&tap);
    app.open_dialog(Dialog::About);
    tap.push(KP4);
    app.key_frame(tap_key(Key::Num4));
    assert_eq!(app.tags, [KP4_TAG, None]);
    app.close_dialog();
    app.key_frame(tap_key(Key::Num4));
    assert_eq!(app.tags, [None, None], "the dialog's press took the record");
}

#[test]
fn an_overview_frame_consumes_its_keypad_record() {
    let tap = FakeTap::default();
    let mut app = app_with(&tap);
    app.open_overview(OverviewRequest::Show);
    tap.push(KP4);
    app.key_frame(vec![press(Key::Num4)]);
    assert!(app.overview.is_some());
    assert_eq!(app.tags, [KP4_TAG]);
}

#[test]
fn a_dialog_opened_mid_frame_still_tags_the_rest_of_the_frame() {
    let tap = FakeTap::default();
    let mut app = app_with(&tap);
    app.bindings.push((
        parse_chord("ctrl+shift+p").expect("valid chord"),
        Action::CommandPalette,
    ));
    tap.push(KP4);
    app.key_frame(vec![
        key(Key::P, true, Modifiers::CTRL | Modifiers::SHIFT),
        press(Key::Num4),
    ]);
    assert!(app.dialog.is_open(), "the chord opened the palette");
    assert_eq!(app.tags, [None, KP4_TAG]);
}

#[test]
fn losing_the_windows_focus_forgets_pending_records() {
    let tap = FakeTap::default();
    let mut app = app_with(&tap);
    tap.push(KP4);
    app.key_frame(Vec::new());
    app.shown_frame(true);
    app.key_frame(tap_key(Key::Num4));
    assert_eq!(
        app.tags,
        [KP4_TAG, None],
        "a focused window keeps it a frame"
    );

    tap.push(KP4);
    app.key_frame(Vec::new());
    app.shown_frame(false);
    app.key_frame(tap_key(Key::Num4));
    assert_eq!(app.tags, [None, None]);
}
