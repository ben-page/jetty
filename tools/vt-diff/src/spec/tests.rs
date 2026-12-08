//! Tests of the case format.

use std::collections::BTreeMap;

use jetty_vt::{
    AnsiMode, CaseMode, Color, CursorShape, DecMode, Key, KeyEvent, KeyKind, KittyFlags, Modifiers,
    ModifyOtherKeys, MouseButton, MouseEvent, MouseKind, NamedKey, ReplyKind, SpanKind,
};

use super::expect::{
    CellExpect, DamageExpect, KindExpect, ModeName, ModesExpect, OutputExpect, PositionExpect,
    ViewportExpect,
};
use super::query::{At, Query, QueryResult};
use super::steps::ViewportScroll;
use super::*;

const DOC: &str = r#"
[[case]]
name = "ed1_cursor_row1_clears_row0"
covers = ["`CSI 1 J`"]
size = [5, 3]
steps = [ { bytes = 'aaaaa\r\nbbbbb\r\nccccc\e[2;3H\e[1J' }, { resize = [4, 3] } ]
principle = 2
sources = ["VT510 RM, ED: quote"]
[case.expect]
screen = ["", "   bb", "ccccc"]
cursor = [1, 2]
cells = [ { row = 0, col = 0, text = "X", attrs = ["double-underline"] } ]
"#;

fn err_message(r: Result<Vec<SpecCase>, Error>) -> String {
    match r {
        Err(Error::Spec { message, .. }) => message,
        other => panic!("expected Error::Spec, got {other:?}"),
    }
}

#[test]
fn parses_the_documented_shape() {
    let cases = parse_file("t.toml", DOC).unwrap();
    assert_eq!(cases.len(), 1);
    let c = &cases[0];
    assert_eq!(c.name, "ed1_cursor_row1_clears_row0");
    assert_eq!((c.cols, c.rows, c.principle), (5, 3, 2));
    assert_eq!(
        c.steps[0],
        SpecStep::Bytes(b"aaaaa\r\nbbbbb\r\nccccc\x1b[2;3H\x1b[1J".to_vec())
    );
    assert_eq!(c.steps[1], SpecStep::Resize(4, 3));
    assert_eq!(
        c.expect.screen.as_deref(),
        Some(&[String::new(), "   bb".into(), "ccccc".into()][..])
    );
    assert_eq!(c.expect.cursor, Some((1, 2)));
    assert_eq!(c.expect.cells.len(), 1);
    assert_eq!(
        c.expect.cells[0].attrs.as_deref(),
        Some(&["double-underline".to_string()][..])
    );
    assert_eq!(c.sources.len(), 1);
}

#[test]
fn unknown_field_is_an_error() {
    let doc = DOC.replace("cursor = [1, 2]", "curser = [1, 2]");
    assert!(matches!(
        parse_file("t.toml", &doc),
        Err(Error::Spec { .. })
    ));
}

#[test]
fn case_without_expectations_is_an_error() {
    let doc = r#"
[[case]]
name = "n"
covers = ["c"]
size = [5, 3]
steps = []
principle = 1
sources = ["s"]
[case.expect]
"#;
    assert!(err_message(parse_file("t.toml", doc)).contains("\"n\""));
}

#[test]
fn screen_line_count_must_match_rows() {
    let doc = DOC.replace(
        r#"screen = ["", "   bb", "ccccc"]"#,
        r#"screen = ["", "   bb"]"#,
    );
    assert!(err_message(parse_file("t.toml", &doc)).contains("screen"));
}

#[test]
fn principle_sources_and_covers_are_required() {
    for (from, to, word) in [
        ("principle = 2", "principle = 0", "principle"),
        ("principle = 2", "principle = 6", "principle"),
        (
            r#"sources = ["VT510 RM, ED: quote"]"#,
            "sources = []",
            "sources",
        ),
        (r#"covers = ["`CSI 1 J`"]"#, "covers = []", "covers"),
    ] {
        let doc = DOC.replace(from, to);
        assert!(
            err_message(parse_file("t.toml", &doc)).contains(word),
            "{to}"
        );
    }
}

#[test]
fn bad_attr_and_out_of_range_positions_are_errors() {
    for (from, to) in [
        (r#"attrs = ["double-underline"]"#, r#"attrs = ["flashing"]"#),
        ("row = 0, col = 0", "row = 3, col = 0"),
        ("cursor = [1, 2]", "cursor = [1, 5]"),
    ] {
        let doc = DOC.replace(from, to);
        assert!(
            matches!(parse_file("t.toml", &doc), Err(Error::Spec { .. })),
            "{to}"
        );
    }
}

#[test]
fn expectations_are_validated_against_the_final_size() {
    // 5x3 resized to 4x2: a 2-line screen and a cursor inside 2x4 are valid.
    let doc = DOC.replace("resize = [4, 3]", "resize = [4, 2]").replace(
        r#"screen = ["", "   bb", "ccccc"]"#,
        r#"screen = ["", "   bb"]"#,
    );
    let cases = parse_file("t.toml", &doc).unwrap();
    assert_eq!(cases[0].final_size(), (4, 2));
    // Row 2 and column 4 exist initially but not after the resize.
    for (from, to) in [
        ("cursor = [1, 2]", "cursor = [2, 0]"),
        ("cursor = [1, 2]", "cursor = [0, 4]"),
        ("row = 0, col = 0", "row = 2, col = 0"),
    ] {
        let bad = doc.replace(from, to);
        assert!(
            matches!(parse_file("t.toml", &bad), Err(Error::Spec { .. })),
            "{to}"
        );
    }
    // The initial three lines no longer match the final two rows.
    let three = doc.replace(r#"screen = ["", "   bb"]"#, r#"screen = ["", "   bb", ""]"#);
    assert!(err_message(parse_file("t.toml", &three)).contains("screen"));
}

#[test]
fn zero_sized_resize_is_an_error() {
    for to in ["resize = [0, 2]", "resize = [4, 0]"] {
        let doc = DOC.replace("resize = [4, 3]", to);
        assert!(
            err_message(parse_file("t.toml", &doc)).contains("resize"),
            "{to}"
        );
    }
}

#[test]
fn load_dir_sorts_skips_reserved_files_and_rejects_duplicates() {
    let dir = std::env::temp_dir().join(format!("vt-diff-spec-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("b.toml"), DOC.replace("ed1_cursor", "b_ed1")).unwrap();
    std::fs::write(dir.join("a.toml"), DOC.replace("ed1_cursor", "a_ed1")).unwrap();
    std::fs::write(dir.join("known-failures.toml"), "not a case file").unwrap();
    let names: Vec<_> = load_dir(&dir)
        .unwrap()
        .into_iter()
        .map(|c| c.name)
        .collect();
    assert_eq!(names, ["a_ed1_row1_clears_row0", "b_ed1_row1_clears_row0"]);
    std::fs::write(dir.join("c.toml"), DOC.replace("ed1_cursor", "a_ed1")).unwrap();
    assert!(matches!(load_dir(&dir), Err(Error::Spec { .. })));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A one-case document of size 10x4 around the given pieces.
fn doc(header: &str, steps: &str, expect: &str) -> String {
    format!(
        "[[case]]\nname = \"c\"\ncovers = [\"x\"]\nsize = [10, 4]\nprinciple = 1\nsources = [\"s\"]\n\
         {header}\nsteps = [{steps}]\n[case.expect]\n{expect}\n"
    )
}

fn parse_one(text: &str) -> SpecCase {
    parse_file("t.toml", text).unwrap().remove(0)
}

const EVERY_STEP: &str = r#"
  { bytes = 'ab\e[1m' },
  { bytes = 'x', repeat = 3 },
  { resize = [10, 4] },
  { take_damage = true },
  { key = { key = "a", mods = ["ctrl", "shift"], kind = "release", text = "a", shifted = "A", base = "a" } },
  { key = { key = "f5" } },
  { paste = 'text\e[201~' },
  { commit = 'é' },
  { focus = "in" },
  { focus = "out" },
  { mouse = { kind = "press", button = "left", row = 0, col = 4, mods = [] } },
  { scroll_viewport = 3 },
  { scroll_viewport = "bottom" },
  { mark = "a", at = [0, 3] },
  { mark = "b", at = [-1, 2] },
  { text = { from = [0, 0], to = "a", block = false }, result = 'ab\ncd' },
  { search = { pattern = "ab", from = [0, 0], backward = true, regex = true, case = "insensitive" }, result = [[0, 0], [0, 1]] },
  { search = { pattern = "zz", from = "b" }, result = "none" },
  { span = { kind = "word", at = [0, 1], word_chars = "-_" }, result = [[0, 0], [0, 4]] },
  { prompt = { from = [5, 0], backward = true }, result = [2, 0] },
  { command_output = { at = [3, 0] }, result = "none" },
"#;

/// The steps [`EVERY_STEP`] parses to.
fn expected_steps() -> Vec<SpecStep> {
    let cell = |row, col| At::Cell(row, col);
    vec![
        SpecStep::Bytes(b"ab\x1b[1m".to_vec()),
        SpecStep::Bytes(b"xxx".to_vec()),
        SpecStep::Resize(10, 4),
        SpecStep::TakeDamage,
        SpecStep::Key(KeyEvent {
            key: Key::Char('a'),
            mods: Modifiers::CTRL | Modifiers::SHIFT,
            kind: KeyKind::Release,
            text: "a".into(),
            shifted: Some('A'),
            base_layout: Some('a'),
        }),
        SpecStep::Key(KeyEvent {
            key: Key::Named(NamedKey::F(5)),
            mods: Modifiers::empty(),
            kind: KeyKind::Press,
            text: String::new(),
            shifted: None,
            base_layout: None,
        }),
        SpecStep::Paste("text\x1b[201~".into()),
        SpecStep::Commit("é".into()),
        SpecStep::Focus(true),
        SpecStep::Focus(false),
        SpecStep::Mouse(MouseEvent {
            kind: MouseKind::Press,
            button: MouseButton::Left,
            row: 0,
            col: 4,
            mods: Modifiers::empty(),
        }),
        SpecStep::ScrollViewport(ViewportScroll::By(3)),
        SpecStep::ScrollViewport(ViewportScroll::Bottom),
        SpecStep::Mark {
            name: "a".into(),
            at: (0, 3),
        },
        SpecStep::Mark {
            name: "b".into(),
            at: (-1, 2),
        },
        SpecStep::Query {
            query: Query::Text {
                from: cell(0, 0),
                to: At::Mark("a".into()),
                block: false,
            },
            result: QueryResult::Text("ab\ncd".into()),
        },
        SpecStep::Query {
            query: Query::Search {
                pattern: "ab".into(),
                from: cell(0, 0),
                backward: true,
                regex: true,
                case: CaseMode::Insensitive,
            },
            result: QueryResult::Range((0, 0), (0, 1)),
        },
        SpecStep::Query {
            query: Query::Search {
                pattern: "zz".into(),
                from: At::Mark("b".into()),
                backward: false,
                regex: false,
                case: CaseMode::Smart,
            },
            result: QueryResult::None,
        },
        SpecStep::Query {
            query: Query::Span {
                kind: SpanKind::Word,
                at: cell(0, 1),
                word_chars: "-_".into(),
            },
            result: QueryResult::Range((0, 0), (0, 4)),
        },
        SpecStep::Query {
            query: Query::Prompt {
                from: cell(5, 0),
                backward: true,
            },
            result: QueryResult::Point((2, 0)),
        },
        SpecStep::Query {
            query: Query::CommandOutput { at: cell(3, 0) },
            result: QueryResult::None,
        },
    ]
}

#[test]
fn parses_every_step_kind() {
    let case = parse_one(&doc(
        "config = { scrollback = 100, replies_off = [\"status\"], kitty_keyboard = false }",
        EVERY_STEP,
        "cursor = [0, 0]",
    ));
    assert_eq!(
        case.config,
        CaseConfig {
            scrollback: Some(100),
            replies_off: vec![ReplyKind::Status],
            kitty_keyboard: Some(false),
        }
    );
    assert_eq!(case.steps, expected_steps());
}

#[test]
fn parses_every_expectation() {
    let marks = r#"{ mark = "a", at = [1, 3] }, { mark = "b", at = [0, 0] }"#;
    let expect = r##"
screen = ["ab", "", "", ""]
scrollback = ["old", "newer"]
cursor = [0, 1]
pending_wrap = true
wrapped = [0, 2]
cells = [ { row = 0, col = 1, text = "中", kind = "wide", attrs = ["bold", "dashed-underline"], fg = "default", bg = "4", underline_color = "#ff0000" } ]
modes = { set = ["?7", "4", "keypad"], reset = ["?25"] }
kitty_flags = 1
modify_other_keys = 2
cursor_shape = "bar"
cursor_blink = false
output = [ { reply = '\e[0n' }, { event = "bell" }, { event = "title a b" }, { input = '\e[A' } ]
damage = { rows = [1], full = false, cursor_or_modes = true }
positions = { a = [1, 3], b = "gone" }
viewport = { offset = 1, rows = ["2", "3", "", ""] }
"##;
    let e = parse_one(&doc("", marks, expect)).expect;
    assert_eq!(
        e.screen,
        Some(vec![
            "ab".into(),
            String::new(),
            String::new(),
            String::new()
        ])
    );
    assert_eq!(e.scrollback, Some(vec!["old".into(), "newer".into()]));
    assert_eq!(e.cursor, Some((0, 1)));
    assert_eq!(e.pending_wrap, Some(true));
    assert_eq!(e.wrapped, Some(vec![0, 2]));
    assert_eq!(
        e.cells,
        vec![CellExpect {
            row: 0,
            col: 1,
            text: Some("中".into()),
            kind: Some(KindExpect::Wide),
            attrs: Some(vec!["bold".into(), "dashed-underline".into()]),
            fg: Some(Color::Default),
            bg: Some(Color::Indexed(4)),
            underline_color: Some(Color::Rgb(255, 0, 0)),
        }]
    );
    assert_eq!(
        e.modes,
        Some(ModesExpect {
            set: vec![
                ModeName::Dec(DecMode::AutoWrap),
                ModeName::Ansi(AnsiMode::Insert),
                ModeName::Keypad
            ],
            reset: vec![ModeName::Dec(DecMode::ShowCursor)],
        })
    );
    assert_eq!(e.kitty_flags, Some(KittyFlags::DISAMBIGUATE));
    assert_eq!(e.modify_other_keys, Some(ModifyOtherKeys::Level2));
    assert_eq!(e.cursor_shape, Some(CursorShape::Bar));
    assert_eq!(e.cursor_blink, Some(false));
    assert_eq!(
        e.output,
        Some(vec![
            OutputExpect::Reply(b"\x1b[0n".to_vec()),
            OutputExpect::Event("bell".into()),
            OutputExpect::Event("title a b".into()),
            OutputExpect::Input(b"\x1b[A".to_vec()),
        ])
    );
    assert_eq!(
        e.damage,
        Some(DamageExpect {
            rows: Some(vec![1]),
            full: Some(false),
            cursor_or_modes: Some(true),
        })
    );
    assert_eq!(
        e.positions,
        BTreeMap::from([
            ("a".to_owned(), PositionExpect::At(1, 3)),
            ("b".to_owned(), PositionExpect::Gone),
        ])
    );
    assert_eq!(
        e.viewport,
        Some(ViewportExpect {
            offset: 1,
            rows: vec!["2".into(), "3".into(), String::new(), String::new()],
        })
    );
}

#[test]
fn a_step_with_two_actions_is_an_error() {
    for steps in [
        "{ bytes = 'a', resize = [1, 1] }",
        "{ take_damage = true, focus = \"in\" }",
        "{ repeat = 2 }",
        "{ bytes = 'a', at = [0, 0] }",
        "{ resize = [2, 2], repeat = 2 }",
        "{ bytes = 'a', repeat = 0 }",
        "{ mark = \"a\" }",
        "{ take_damage = false }",
    ] {
        let message = err_message(parse_file("t.toml", &doc("", steps, "cursor = [0, 0]")));
        assert!(message.contains("\"c\""), "{steps}: {message}");
    }
}

#[test]
fn result_belongs_to_query_steps_only() {
    let query = "{ text = { from = [0, 0], to = [0, 1] } }";
    let with_result = "{ text = { from = [0, 0], to = [0, 1] }, result = 'ab' }";
    assert!(
        err_message(parse_file("t.toml", &doc("", query, "cursor = [0, 0]"))).contains("result")
    );
    let message = err_message(parse_file(
        "t.toml",
        &doc("", "{ bytes = 'a', result = 'ab' }", "cursor = [0, 0]"),
    ));
    assert!(message.contains("result"), "{message}");
    assert!(parse_file("t.toml", &doc("", with_result, "cursor = [0, 0]")).is_ok());
}

#[test]
fn a_result_must_fit_its_query() {
    for step in [
        r"{ text = { from = [0, 0], to = [0, 1] }, result = [0, 1] }",
        r#"{ search = { pattern = "a", from = [0, 0] }, result = 'a' }"#,
        r#"{ span = { kind = "line", at = [0, 0] }, result = "none" }"#,
        r"{ prompt = { from = [0, 0] }, result = [[0, 0], [0, 1]] }",
        r"{ command_output = { at = [0, 0] }, result = [1, 2] }",
    ] {
        assert!(
            parse_file("t.toml", &doc("", step, "cursor = [0, 0]")).is_err(),
            "{step}"
        );
    }
}

#[test]
fn undefined_or_duplicate_marks_are_errors() {
    let text_from_b =
        r#"{ mark = "a", at = [0, 0] }, { text = { from = "b", to = "a" }, result = '' }"#;
    let before_use =
        r#"{ text = { from = "a", to = [0, 1] }, result = '' }, { mark = "a", at = [0, 0] }"#;
    let twice = r#"{ mark = "a", at = [0, 0] }, { mark = "a", at = [0, 1] }"#;
    for (steps, expect, word) in [
        (text_from_b, "cursor = [0, 0]", "\"b\""),
        (before_use, "cursor = [0, 0]", "\"a\""),
        (twice, "cursor = [0, 0]", "\"a\""),
        (
            r#"{ mark = "a", at = [0, 0] }"#,
            "positions = { z = \"gone\" }",
            "\"z\"",
        ),
    ] {
        let message = err_message(parse_file("t.toml", &doc("", steps, expect)));
        assert!(message.contains(word), "{steps}: {message}");
    }
}

#[test]
fn bad_names_are_errors() {
    let key = |k: &str| format!("{{ key = {{ key = {k} }} }}");
    let cursor = "cursor = [0, 0]";
    let cell = |fields: &str| format!("cells = [ {{ row = 0, col = 0, {fields} }} ]");
    for (header, steps, expect, word) in [
        (
            "",
            String::new(),
            "modes = { set = [\"?2\"] }".to_owned(),
            "?2",
        ),
        (
            "",
            String::new(),
            "modes = { set = [\"5\"] }".to_owned(),
            "\"5\"",
        ),
        (
            "",
            String::new(),
            "modes = { set = [\"?7\"], reset = [\"?7\"] }".to_owned(),
            "both",
        ),
        (
            "",
            String::new(),
            "cursor_shape = \"beam\"".to_owned(),
            "beam",
        ),
        (
            "",
            String::new(),
            "output = [ { event = \"beep x\" } ]".to_owned(),
            "beep",
        ),
        (
            "",
            String::new(),
            "output = [ { event = \"bell\", reply = \"a\" } ]".to_owned(),
            "output",
        ),
        ("", String::new(), "output = [ {} ]".to_owned(), "output"),
        ("", key("\"hyperspace\""), cursor.to_owned(), "hyperspace"),
        (
            "",
            "{ key = { key = \"a\", mods = [\"fn\"] } }".to_owned(),
            cursor.to_owned(),
            "fn",
        ),
        (
            "",
            "{ key = { key = \"a\", kind = \"tap\" } }".to_owned(),
            cursor.to_owned(),
            "tap",
        ),
        (
            "",
            "{ focus = \"sideways\" }".to_owned(),
            cursor.to_owned(),
            "sideways",
        ),
        (
            "",
            "{ mouse = { kind = \"press\", button = \"thumb\", row = 0, col = 0 } }".to_owned(),
            cursor.to_owned(),
            "thumb",
        ),
        (
            "config = { replies_off = [\"da1\"] }",
            String::new(),
            cursor.to_owned(),
            "da1",
        ),
        ("", String::new(), cell("fg = \"#12\""), "#12"),
        ("", String::new(), cell("bg = \"256\""), "256"),
        ("", String::new(), cell("kind = \"half\""), "half"),
        (
            "",
            String::new(),
            "kitty_flags = 32".to_owned(),
            "kitty_flags",
        ),
        (
            "",
            String::new(),
            "modify_other_keys = 3".to_owned(),
            "modify_other_keys",
        ),
    ] {
        let message = err_message(parse_file("t.toml", &doc(header, &steps, &expect)));
        assert!(message.contains(word), "{expect}{steps}: {message}");
        assert!(message.contains("\"c\""), "{message}");
    }
}

#[test]
fn positions_are_checked_against_the_final_size() {
    for expect in [
        "damage = { rows = [4] }",
        "wrapped = [4]",
        "viewport = { offset = 0, rows = [\"a\"] }",
    ] {
        assert!(
            parse_file("t.toml", &doc("", "", expect)).is_err(),
            "{expect}"
        );
    }
}

#[test]
fn repeat_is_capped() {
    let steps = "{ bytes = 'a', repeat = 20000000 }";
    let message = err_message(parse_file("t.toml", &doc("", steps, "cursor = [0, 0]")));
    assert!(message.contains("16 MiB"), "{message}");
    let two = "{ bytes = 'a', repeat = 10000000 }, { bytes = 'a', repeat = 10000000 }";
    let message = err_message(parse_file("t.toml", &doc("", two, "cursor = [0, 0]")));
    assert!(message.contains("16 MiB"), "{message}");
}

#[test]
fn a_query_step_alone_satisfies_expect() {
    let query = r"{ text = { from = [0, 0], to = [0, 1] }, result = '' }";
    assert!(parse_file("t.toml", &doc("", query, "")).is_ok());
    assert!(err_message(parse_file("t.toml", &doc("", "{ bytes = 'a' }", ""))).contains("expect"));
}

#[test]
fn constants_match_their_tables() {
    assert_eq!(ATTR_NAMES.len(), 13);
    assert_eq!(EVENT_KINDS.len(), 13);
    let modes = mode_names();
    assert_eq!(modes.len(), DecMode::ALL.len() + AnsiMode::ALL.len() + 1);
    assert!(modes.contains(&"?2026".to_owned()) && modes.contains(&"20".to_owned()));
    assert!(modes.contains(&"keypad".to_owned()));
}
