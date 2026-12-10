//! Keypad keys reach the terminal as keypad keys (ADR-0033), through the real `ClientApp` with a `FakeTap`: a tagged
//! press goes by its keypad name, its repeat and release follow it, shortcuts still match egui's key, and a keypad
//! press a mode or a dialog takes still uses up its record.

use egui::{Event, ImeEvent, Key, Modifiers};
use jetty_config::{Action, parse_chord};
use jetty_platform::{KeyAction, KeyMods, KeyRecord, KeypadKey};
use jetty_protocol::{ClientMsg, KeyCode, KeyKind, KeyName, OverviewRequest, Pos, TerminalId};

use super::test_support::term;
use super::{ClientApp, Dialog};
use crate::key_tags::FakeTap;
use crate::overview::{Focus, GroupBy, Row};
use crate::select_mode::MarkMode;

fn key(key: Key, pressed: bool, repeat: bool) -> Event {
    Event::Key {
        key,
        physical_key: Some(key),
        pressed,
        repeat,
        modifiers: Modifiers::NONE,
    }
}

fn text(t: &str) -> Event {
    Event::Text(t.to_owned())
}

/// A press of `k` typing `t`, then its release, in one frame (so egui calls the next press a first press).
fn typing(k: Key, t: &str) -> Vec<Event> {
    vec![key(k, true, false), text(t), key(k, false, false)]
}

fn record(key: KeypadKey, code: u32) -> KeyRecord {
    KeyRecord {
        key,
        action: KeyAction::Press,
        code,
        mods: KeyMods::NUM_LOCK,
    }
}

const KP4: u32 = 83;
const KP5: u32 = 84;

/// The key events that reached terminal `to`: kind, key and text.
fn keys_to(sent: &[ClientMsg], to: TerminalId) -> Vec<(KeyKind, KeyCode, String)> {
    sent.iter()
        .filter_map(|m| match m {
            ClientMsg::Key { term, event } if *term == to => {
                Some((event.kind, event.key, event.text.clone()))
            }
            _ => None,
        })
        .collect()
}

fn press(code: KeyCode, text: &str) -> (KeyKind, KeyCode, String) {
    (KeyKind::Press, code, text.to_owned())
}

#[test]
fn a_keypad_press_reaches_the_terminal_as_a_keypad_key() {
    let tap = FakeTap::default();
    let mut app = ClientApp::with_key_tap(&tap);
    tap.push(record(KeypadKey::Kp5, KP5));
    app.key_frame(vec![key(Key::Num5, true, false), text("5")]);
    assert_eq!(
        keys_to(&app.take_sent(), term(1)),
        [press(KeyCode::Named(KeyName::Kp5), "5")]
    );
}

#[test]
fn without_a_tap_a_keypad_press_is_the_main_row_key() {
    let tap = FakeTap::default();
    let mut app = ClientApp::with_key_tap(&tap);
    app.key_frame(vec![key(Key::Num5, true, false), text("5")]);
    assert_eq!(
        keys_to(&app.take_sent(), term(1)),
        [press(KeyCode::Char('5'), "5")]
    );
}

#[test]
fn a_keypad_repeat_and_release_name_the_keypad_key() {
    let tap = FakeTap::default();
    let mut app = ClientApp::with_key_tap(&tap);
    let kp5 = KeyCode::Named(KeyName::Kp5);
    tap.push(record(KeypadKey::Kp5, KP5));
    app.key_frame(vec![key(Key::Num5, true, false), text("5")]);
    app.key_frame(vec![key(Key::Num5, true, true), text("5")]);
    app.key_frame(vec![key(Key::Num5, false, false)]);
    assert_eq!(
        keys_to(&app.take_sent(), term(1)),
        [
            press(kp5, "5"),
            (KeyKind::Repeat, kp5, "5".to_owned()),
            (KeyKind::Release, kp5, String::new()),
        ]
    );
}

#[test]
fn keypad_enter_still_fires_a_binding_on_enter() {
    let tap = FakeTap::default();
    let mut app = ClientApp::with_key_tap(&tap);
    app.bindings
        .push((parse_chord("enter").expect("valid chord"), Action::Find));
    tap.push(record(KeypadKey::Enter, 104));
    app.key_frame(vec![
        key(Key::Enter, true, false),
        key(Key::Enter, false, false),
    ]);
    assert!(
        app.search.bar().is_some(),
        "the binding opened the search bar"
    );
    assert_eq!(keys_to(&app.take_sent(), term(1)), []);
}

/// Turns on, or off, something that takes a keypad press before the key router.
type Toggle = fn(&mut ClientApp);

#[test]
fn keys_a_mode_takes_still_consume_their_records() {
    let cases: [(&str, Toggle, Toggle); 6] = [
        (
            "search bar",
            |a| a.search.open(term(1)),
            |a| a.search.close(),
        ),
        (
            "select mode",
            |a| a.select = Some(MarkMode::new(term(1), Pos::default())),
            |a| a.select = None,
        ),
        ("menu mode", |a| a.menu.enter(), |a| a.menu.leave()),
        (
            "preedit",
            |a| {
                a.key_frame(vec![Event::Ime(ImeEvent::Preedit {
                    text: "n".to_owned(),
                    active_range_chars: None,
                })]);
            },
            // Ended without a frame between: a frame there would age the record out and hide a leak.
            |a| {
                a.ime.end();
            },
        ),
        (
            "dialog",
            |a| assert!(a.open_dialog(Dialog::About)),
            ClientApp::close_dialog,
        ),
        (
            "Overview",
            |a| a.open_overview(OverviewRequest::Show),
            ClientApp::close_overview,
        ),
    ];
    let main_row_4 = [
        press(KeyCode::Char('4'), "4"),
        (KeyKind::Release, KeyCode::Char('4'), String::new()),
    ];
    let mut wrong = Vec::new();
    for (why, turn_on, turn_off) in cases {
        let tap = FakeTap::default();
        let mut app = ClientApp::with_key_tap(&tap);
        turn_on(&mut app);
        tap.push(record(KeypadKey::Kp4, KP4));
        app.key_frame(typing(Key::Num4, "4"));
        let taken = keys_to(&app.take_sent(), term(1));
        turn_off(&mut app);
        app.take_sent();
        app.key_frame(typing(Key::Num4, "4"));
        let after = keys_to(&app.take_sent(), term(1));
        if !taken.is_empty() || after != main_row_4 {
            wrong.push(format!("{why}: took {taken:?}, then {after:?}"));
        }
    }
    assert_eq!(wrong, Vec::<String>::new());
}

#[test]
fn a_record_from_before_the_window_lost_focus_tags_no_later_press() {
    // Drained in a frame the window lacks the keyboard: no press after the focus change may claim it.
    let tap = FakeTap::default();
    let mut app = ClientApp::with_key_tap(&tap);
    tap.push(record(KeypadKey::Kp4, KP4));
    app.key_frame_in(false, Vec::new());
    app.take_sent();
    app.key_frame(typing(Key::Num4, "4"));
    assert_eq!(
        keys_to(&app.take_sent(), term(1))[..1],
        [press(KeyCode::Char('4'), "4")]
    );
}

#[test]
fn a_record_queued_while_the_window_was_hidden_tags_no_press_when_focus_returns() {
    // Queued before the focus left, drained only in the frame it came back (hidden windows draw no frame).
    let tap = FakeTap::default();
    let mut app = ClientApp::with_key_tap(&tap);
    tap.push(record(KeypadKey::Kp4, KP4));
    app.hidden_frame(false);
    app.hidden_frame(true);
    app.take_sent();
    app.key_frame(typing(Key::Num4, "4"));
    assert_eq!(
        keys_to(&app.take_sent(), term(1))[..1],
        [press(KeyCode::Char('4'), "4")]
    );
}

#[test]
fn a_record_drained_before_the_window_lost_focus_tags_no_press_after_it() {
    // The window losing focus between the frames: the record waits a frame for its press, focus leaves and comes
    // back, and a main-row 4 then is the main-row key.
    let tap = FakeTap::default();
    let mut app = ClientApp::with_key_tap(&tap);
    tap.push(record(KeypadKey::Kp4, KP4));
    app.key_frame(Vec::new());
    app.shown_frame(false);
    app.shown_frame(true);
    app.take_sent();
    app.key_frame(typing(Key::Num4, "4"));
    assert_eq!(
        keys_to(&app.take_sent(), term(1))[..1],
        [press(KeyCode::Char('4'), "4")]
    );
}

#[test]
fn a_keypad_release_after_the_keyboard_moves_reaches_no_terminal() {
    let tap = FakeTap::default();
    let mut app = ClientApp::with_key_tap(&tap);
    app.set_conn_state(crate::ConnState::Ready);
    app.shown_frame(true);
    tap.push(record(KeypadKey::Kp5, KP5));
    app.key_frame(vec![key(Key::Num5, true, false), text("5")]);
    assert_eq!(
        keys_to(&app.take_sent(), term(1)),
        [press(KeyCode::Named(KeyName::Kp5), "5")]
    );
    app.focus(term(2));
    app.shown_frame(true);
    app.take_sent();
    app.key_frame(vec![key(Key::Num5, false, false)]);
    let sent = app.take_sent();
    assert_eq!(keys_to(&sent, term(1)), []);
    assert_eq!(keys_to(&sent, term(2)), []);
}

#[test]
fn a_keypad_press_typed_in_the_overview_preview_reaches_its_terminal_as_the_keypad_key() {
    let tap = FakeTap::default();
    let mut app = ClientApp::with_key_tap(&tap);
    app.open_overview(OverviewRequest::Show);
    let view = super::overview_tests::jetty_view(&app);
    app.overview_view(view);
    let ov = app.overview.as_mut().expect("open");
    // Grouped by workspace every terminal has a row.
    ov.set_group(GroupBy::Workspace);
    app.refresh_overview();
    let ov = app.overview.as_mut().expect("open");
    let row = ov
        .rows()
        .iter()
        .position(|r| matches!(r, Row::Terminal { id, .. } if *id == term(1)))
        .expect("terminal 1's row");
    ov.select(row);
    ov.focus = Focus::Preview;
    app.take_sent();
    tap.push(record(KeypadKey::Kp5, KP5));
    app.key_frame(vec![key(Key::Num5, true, false), text("5")]);
    assert_eq!(
        keys_to(&app.take_sent(), term(1)),
        [press(KeyCode::Named(KeyName::Kp5), "5")]
    );
}
