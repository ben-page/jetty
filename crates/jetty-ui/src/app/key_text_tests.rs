//! A key press a mode takes before the key router types nothing through the
//! real `ClientApp` (see `test_support`): the search bar closed by its chord
//! and select mode left by its chord (#220).

use egui::{Event, Key, Modifiers};
use jetty_config::{Action, parse_chord};
use jetty_protocol::{ClientMsg, KeyKind, SplitDir, TerminalId};

use super::ClientApp;
use super::test_support::{split, term, term_view};

fn alt_key(key: Key) -> Event {
    Event::Key {
        key,
        physical_key: Some(key),
        pressed: true,
        repeat: false,
        modifiers: Modifiers::ALT,
    }
}

fn plain_key(key: Key) -> Event {
    Event::Key {
        key,
        physical_key: Some(key),
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    }
}

fn text(t: &str) -> Event {
    Event::Text(t.to_owned())
}

/// Terminals 1 and 2 side by side, the keyboard on terminal 1, `action`
/// bound to `chord` (a chord egui-winit sends `Text` for). One frame has
/// run.
fn app_with(chord: &str, action: Action) -> ClientApp {
    let mut app = ClientApp::for_test();
    app.bindings.retain(|(_, a)| *a != action);
    app.bindings
        .push((parse_chord(chord).expect("valid chord"), action));
    app.show(split(SplitDir::Right, term(1), term(2)));
    app.add_term(term(1), term_view(80, 24, 100, 0));
    app.add_term(term(2), term_view(80, 24, 100, 0));
    app.focused = Some(term(1));
    app.key_frame(Vec::new());
    app
}

/// What reached terminal `to` as typing: key presses' text and plain text.
fn typed(sent: &[ClientMsg], to: TerminalId) -> Vec<String> {
    sent.iter()
        .filter_map(|m| match m {
            ClientMsg::Key { term, event } if *term == to && event.kind == KeyKind::Press => {
                Some(format!("key {:?} {:?}", event.key, event.text))
            }
            ClientMsg::Text { term, text } if *term == to => Some(format!("text {text:?}")),
            _ => None,
        })
        .collect()
}

#[test]
fn closing_the_search_bar_by_its_chord_types_nothing() {
    let mut app = app_with("alt+f", Action::Find);
    // egui-winit sends Alt chords' text (only Ctrl and Cmd withhold it).
    app.key_frame(vec![alt_key(Key::F), text("f")]);
    assert!(app.search.bar().is_some(), "the chord opens the bar");
    assert_eq!(app.search.bar().map(|b| b.query.as_str()), Some(""));
    app.take_sent();

    app.key_frame(vec![alt_key(Key::F), text("f")]);
    assert!(app.search.bar().is_none(), "the chord closes the bar");
    assert_eq!(typed(&app.take_sent(), term(1)), Vec::<String>::new());

    // A second key in the same frame types as usual.
    app.key_frame(vec![alt_key(Key::F), text("f")]);
    app.take_sent();
    app.key_frame(vec![
        alt_key(Key::F),
        text("f"),
        plain_key(Key::B),
        text("b"),
    ]);
    assert!(app.search.bar().is_none());
    assert_eq!(
        typed(&app.take_sent(), term(1)),
        ["key Char('b') \"b\""],
        "only the second key types"
    );

    // A `Text` in a later frame belongs to no key of the closing frame
    // (egui-winit sends a key's text in the same frame, right after it): it
    // is typed, as a `Text` after a shortcut's frame is.
    app.key_frame(vec![alt_key(Key::F), text("f")]);
    app.take_sent();
    app.key_frame(vec![alt_key(Key::F)]);
    assert!(app.search.bar().is_none());
    app.key_frame(vec![text("f")]);
    assert_eq!(typed(&app.take_sent(), term(1)), ["text \"f\""]);
}

#[test]
fn leaving_select_mode_by_its_chord_types_nothing() {
    let mut app = app_with("alt+m", Action::SelectMode);
    app.key_frame(vec![alt_key(Key::M), text("m")]);
    assert!(app.select.is_some(), "the chord enters select mode");
    app.take_sent();

    app.key_frame(vec![alt_key(Key::M), text("m")]);
    assert!(app.select.is_none(), "the chord leaves select mode");
    assert_eq!(typed(&app.take_sent(), term(1)), Vec::<String>::new());

    // A second key in the same frame types as usual.
    app.key_frame(vec![alt_key(Key::M), text("m")]);
    app.take_sent();
    app.key_frame(vec![
        alt_key(Key::M),
        text("m"),
        plain_key(Key::B),
        text("b"),
    ]);
    assert!(app.select.is_none());
    assert_eq!(
        typed(&app.take_sent(), term(1)),
        ["key Char('b') \"b\""],
        "only the second key types"
    );

    // A `Text` in a later frame is typed (see the search bar's test).
    app.key_frame(vec![alt_key(Key::M), text("m")]);
    app.take_sent();
    app.key_frame(vec![alt_key(Key::M)]);
    assert!(app.select.is_none());
    app.key_frame(vec![text("m")]);
    assert_eq!(typed(&app.take_sent(), term(1)), ["text \"m\""]);
}
