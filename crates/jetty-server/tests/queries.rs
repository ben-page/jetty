//! Text, span and search requests over the engine's positions.
#![allow(clippy::expect_used)]

mod common;

use common::{TestClient, TestServer, attach};
use jetty_protocol::{
    ClientMsg, MAX_SEARCH_ERROR, Pos, PosRange, SearchOutcome, SearchQuery, SpanKind, TerminalId,
};

/// Waits for a row that reads exactly `text` and returns its index.
fn wait_row(c: &mut TestClient, t: u64, text: &str) -> usize {
    c.wait_until(text, |c| row_of(c, t, text).is_some());
    row_of(c, t, text).expect("the row")
}

fn row_of(c: &TestClient, t: u64, text: &str) -> Option<usize> {
    c.screen_rows(t).iter().position(|r| r.trim_end() == text)
}

/// The position of column `col` of viewport row `row`, as of the latest update.
fn pos(c: &TestClient, t: u64, row: usize, col: u32) -> Pos {
    let start = &c.row_starts[&t][row];
    Pos::new(start.screen, start.line, start.offset + col)
}

fn select_range(c: &mut TestClient, t: u64, range: PosRange) -> String {
    c.selected = None;
    c.send(&ClientMsg::SelectRange {
        term: TerminalId::from(t),
        range,
        block: false,
    });
    c.wait_until("selected text", |c| c.selected.is_some());
    c.selected.clone().expect("selected")
}

/// Runs `script` in the shell and waits until it printed `done`.
fn run(c: &mut TestClient, t: u64, script: &str, done: &str) {
    c.type_str(t, &format!("{script}\n"));
    wait_row(c, t, done);
}

#[test]
fn select_range_reads_the_text_between_positions() {
    let server = TestServer::start();
    let (mut c, t) = attach(&server);
    c.type_str(t, "printf 'ab\\ncd\\n'\n");
    let r = wait_row(&mut c, t, "ab");
    wait_row(&mut c, t, "cd");
    let range = PosRange::new(pos(&c, t, r, 0), pos(&c, t, r + 1, 1));
    assert_eq!(select_range(&mut c, t, range), "ab\ncd");
}

#[test]
fn a_selection_survives_more_output() {
    let server = TestServer::start();
    let (mut c, t) = attach(&server);
    run(
        &mut c,
        t,
        "i=0; while [ $i -lt 15 ]; do echo L$i; i=$((i+1)); done",
        "L14",
    );
    let r = wait_row(&mut c, t, "L5");
    let range = PosRange::new(pos(&c, t, r, 0), pos(&c, t, r, 1));
    run(
        &mut c,
        t,
        "i=0; while [ $i -lt 50 ]; do echo M$i; i=$((i+1)); done",
        "M49",
    );
    assert_eq!(select_range(&mut c, t, range), "L5");
}

#[test]
fn a_selection_survives_a_resize() {
    let server = TestServer::start();
    let (mut c, t) = attach(&server);
    c.type_str(t, "echo hello world\n");
    let r = wait_row(&mut c, t, "hello world");
    let range = PosRange::new(pos(&c, t, r, 0), pos(&c, t, r, 10));
    c.send(&ClientMsg::Resize {
        term: TerminalId::from(t),
        cols: 6,
        rows: 24,
    });
    c.wait_update(t, |u| u.cols == 6);
    assert_eq!(select_range(&mut c, t, range), "hello world");
}

#[test]
fn select_text_abs_answers_empty() {
    let server = TestServer::start();
    let (mut c, t) = attach(&server);
    c.selected = None;
    c.send(&ClientMsg::SelectTextAbs {
        term: TerminalId::from(t),
        epoch: 0,
        start: (0, 0),
        end: (1, 1),
        block: false,
    });
    c.wait_until("an answer", |c| c.selected.is_some());
    assert_eq!(c.selected.as_deref(), Some(""));
}

#[test]
fn a_gone_position_answers_empty() {
    let server = TestServer::start_with_config(|cfg| cfg.scrollback = 10);
    let (mut c, t) = attach(&server);
    c.type_str(t, "echo gone0\n");
    let r = wait_row(&mut c, t, "gone0");
    let range = PosRange::new(pos(&c, t, r, 0), pos(&c, t, r, 4));
    run(
        &mut c,
        t,
        "i=0; while [ $i -lt 100 ]; do echo x$i; i=$((i+1)); done",
        "x99",
    );
    assert_eq!(select_range(&mut c, t, range), "");

    let term = TerminalId::from(t);
    c.send(&ClientMsg::Span {
        term,
        request: 1,
        at: range.start,
        kind: SpanKind::Word,
        word_chars: String::new(),
    });
    c.send(&ClientMsg::Search {
        term,
        request: 2,
        query: SearchQuery::new("x".to_owned(), range.start),
    });
    c.wait_until("both answers", |c| {
        !c.spans.is_empty() && !c.searches.is_empty()
    });
    assert_eq!(c.spans, [(1, None)]);
    assert_eq!(c.searches, [(2, SearchOutcome::Gone)]);
}

#[test]
fn span_returns_the_word_under_a_position() {
    let server = TestServer::start();
    let (mut c, t) = attach(&server);
    c.type_str(t, "printf 'foo bar-baz qux\\n'\n");
    let r = wait_row(&mut c, t, "foo bar-baz qux");
    c.send(&ClientMsg::Span {
        term: TerminalId::from(t),
        request: 7,
        at: pos(&c, t, r, 5),
        kind: SpanKind::Word,
        word_chars: "-".to_owned(),
    });
    c.wait_until("a span", |c| !c.spans.is_empty());
    let (request, range) = c.spans[0];
    assert_eq!(request, 7);
    let range = range.expect("a word");
    assert_eq!(select_range(&mut c, t, range), "bar-baz");
}

fn search(c: &mut TestClient, t: u64, request: u32, pattern: &str, regex: bool) -> SearchOutcome {
    let last = *c.row_starts[&t].last().expect("a row");
    let mut query = SearchQuery::new(pattern.to_owned(), last);
    if regex {
        query.kind = jetty_protocol::PatternKind::Regex;
    }
    c.send(&ClientMsg::Search {
        term: TerminalId::from(t),
        request,
        query,
    });
    c.wait_until("a search result", |c| {
        c.searches.iter().any(|(r, _)| *r == request)
    });
    c.searches
        .iter()
        .find(|(r, _)| *r == request)
        .map(|(_, outcome)| outcome.clone())
        .expect("the result")
}

#[test]
fn search_finds_a_match_in_scrollback() {
    let server = TestServer::start();
    let (mut c, t) = attach(&server);
    c.type_str(t, "printf 'needle\\n'\n");
    let r = wait_row(&mut c, t, "needle");
    let expected = PosRange::new(pos(&c, t, r, 0), pos(&c, t, r, 5));
    run(
        &mut c,
        t,
        "i=0; while [ $i -lt 300 ]; do echo y$i; i=$((i+1)); done",
        "y299",
    );
    let outcome = search(&mut c, t, 3, "needle", false);
    assert_eq!(outcome, SearchOutcome::Found(expected));
    assert_eq!(select_range(&mut c, t, expected), "needle");
}

#[test]
fn search_without_a_match_is_not_found() {
    let server = TestServer::start();
    let (mut c, t) = attach(&server);
    c.type_str(t, "echo ready\n");
    wait_row(&mut c, t, "ready");
    assert_eq!(
        search(&mut c, t, 4, "zzqqzz", false),
        SearchOutcome::NotFound
    );
}

#[test]
fn search_reports_a_bad_pattern() {
    let server = TestServer::start();
    let (mut c, t) = attach(&server);
    c.type_str(t, "echo ready\n");
    wait_row(&mut c, t, "ready");
    let SearchOutcome::BadPattern(message) = search(&mut c, t, 5, "(", true) else {
        panic!("expected a bad pattern");
    };
    assert_ne!(message, "");
    assert!(message.len() <= MAX_SEARCH_ERROR, "{}", message.len());
}

#[test]
fn a_reversed_range_longer_than_one_chunk_reads_in_order() {
    let server = TestServer::start();
    let (mut c, t) = attach(&server);
    run(
        &mut c,
        t,
        "i=0; while [ $i -lt 700 ]; do echo N$i; i=$((i+1)); done",
        "N699",
    );
    let r = wait_row(&mut c, t, "N699");
    let oldest = c.oldest[&t];
    let range = PosRange::new(pos(&c, t, r, 3), oldest);
    let text = select_range(&mut c, t, range);
    let lines: Vec<&str> = text.lines().collect();
    assert!(lines.len() > 512, "read {} lines", lines.len());
    assert_eq!(lines.last(), Some(&"N699"));
    let numbered: Vec<u32> = lines
        .iter()
        .filter_map(|l| l.strip_prefix('N')?.parse().ok())
        .collect();
    assert_eq!(numbered.len(), 700);
    assert!(numbered.windows(2).all(|w| w[1] == w[0] + 1));
}

/// The matches `SearchVisible` answered for `request`, after waiting (bounded) for the one answer.
fn search_visible(
    c: &mut TestClient,
    t: u64,
    request: u32,
    pattern: &str,
    within: PosRange,
) -> Vec<PosRange> {
    c.send(&ClientMsg::SearchVisible {
        term: TerminalId::from(t),
        request,
        query: SearchQuery::new(pattern.to_owned(), within.end),
        within,
    });
    c.wait_until("visible matches", |c| {
        c.visible_matches.iter().any(|(r, _)| *r == request)
    });
    let answers: Vec<_> = c
        .visible_matches
        .iter()
        .filter(|(r, _)| *r == request)
        .collect();
    assert_eq!(answers.len(), 1, "exactly one answer");
    answers[0].1.clone()
}

#[test]
fn search_visible_answers_once() {
    let server = TestServer::start();
    let (mut c, t) = attach(&server);
    run(&mut c, t, "seq 1 300", "300");
    let rows = c.screen_rows(t);
    let last = rows.len() - 1;
    let within = PosRange::new(pos(&c, t, 0, 0), pos(&c, t, last, 0));
    let mut expected = Vec::new();
    for (r, text) in rows.iter().enumerate() {
        for (col, ch) in text.char_indices() {
            let start = pos(&c, t, r, u32::try_from(col).expect("a column"));
            if ch == '1' && start <= within.end {
                let end = Pos::new(start.screen, start.line, start.offset);
                expected.push(PosRange::new(start, end));
            }
        }
    }
    assert!(
        expected.len() >= 2,
        "the screen holds some matches: {}",
        expected.len()
    );
    assert_eq!(search_visible(&mut c, t, 6, "1", within), expected);
    // A second request is answered separately.
    assert_eq!(search_visible(&mut c, t, 7, "1", within), expected);
    assert_eq!(c.visible_matches.len(), 2);
}

#[test]
fn search_visible_in_a_terminal_not_the_clients_answers_empty() {
    let server = TestServer::start();
    let (mut c, t) = attach(&server);
    c.type_str(t, "echo ready\n");
    wait_row(&mut c, t, "ready");
    let within = PosRange::new(pos(&c, t, 0, 0), pos(&c, t, 1, 0));
    let stranger = t + 1000;
    assert_eq!(search_visible(&mut c, stranger, 8, "ready", within), []);
    // An empty pattern is a bad pattern and answers empty.
    assert_eq!(search_visible(&mut c, t, 9, "", within), []);
}

#[test]
fn scroll_to_pushes_a_revealed_viewport() {
    let server = TestServer::start();
    let (mut c, t) = attach(&server);
    c.type_str(t, "printf 'needle\\n'\n");
    let r = wait_row(&mut c, t, "needle");
    let expected = PosRange::new(pos(&c, t, r, 0), pos(&c, t, r, 5));
    run(
        &mut c,
        t,
        "i=0; while [ $i -lt 300 ]; do echo y$i; i=$((i+1)); done",
        "y299",
    );
    let SearchOutcome::Found(found) = search(&mut c, t, 11, "needle", false) else {
        panic!("the old line is found");
    };
    assert_eq!(found, expected);
    assert!(!c.row_starts[&t].contains(&found.start), "off screen first");
    c.send(&ClientMsg::ScrollTo {
        term: TerminalId::from(t),
        at: found.start,
    });
    c.wait_until("the revealed viewport", |c| {
        c.row_starts[&t].contains(&found.start)
    });
    c.wait_screen(t, "needle");
}
