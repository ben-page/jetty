//! Text, span and search requests over the engine's positions.
#![allow(clippy::expect_used)]

mod common;

use std::collections::HashMap;
use std::sync::Arc;

use common::{
    ClientOptions, HomeSpawner, LIVENESS, StateSpawner, TestClient, TestServer, attach,
    canonical_tempdir, flush,
};
use crossbeam_channel::{Receiver, unbounded};
use jetty_protocol::{
    AttachTo, ClientMsg, LinkTargetView, LinkView, MAX_SEARCH_ERROR, Pos, PosRange, SearchOutcome,
    SearchQuery, ServerMsg, SpanKind, TerminalId,
};
use jetty_server::{QueueBudget, ServerConfig};
use jetty_term::TermState;
use parking_lot::Mutex;
use tempfile::TempDir;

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

/// A server whose spawner hands the test every terminal's state, so a test can hold a terminal's
/// lock as a PTY reader feeding a long batch does.
struct Locking {
    server: TestServer,
    spawned: Receiver<(u64, Arc<Mutex<TermState>>)>,
    states: HashMap<u64, Arc<Mutex<TermState>>>,
}

impl Locking {
    fn start() -> Self {
        Self::start_with(|_| {})
    }

    fn start_with(tweak: impl FnOnce(&mut ServerConfig)) -> Self {
        let (tx, spawned) = unbounded();
        let server = TestServer::start_with_config(|cfg| {
            cfg.spawner = Arc::new(StateSpawner(tx));
            tweak(cfg);
        });
        Self {
            server,
            spawned,
            states: HashMap::new(),
        }
    }

    /// Terminal `t`'s state.
    fn state(&mut self, t: u64) -> Arc<Mutex<TermState>> {
        while !self.states.contains_key(&t) {
            let (id, state) = self.next_spawned();
            self.states.insert(id, state);
        }
        Arc::clone(&self.states[&t])
    }

    /// The next terminal started, and its state.
    fn next_spawned(&self) -> (u64, Arc<Mutex<TermState>>) {
        self.spawned
            .recv_timeout(LIVENESS)
            .expect("a terminal started")
    }
}

/// Prints `needle` in terminal `t` and returns the range of the printed word.
fn print_needle(c: &mut TestClient, t: u64) -> PosRange {
    c.type_str(t, "printf 'nee%s\\n' dle\n");
    let r = wait_row(c, t, "needle");
    // The prompt after it, so no more output is on its way.
    c.wait_until("the prompt", |c| {
        c.screen_rows(t)
            .get(r + 1)
            .is_some_and(|row| row.contains('$'))
    });
    PosRange::new(pos(c, t, r, 0), pos(c, t, r, 5))
}

/// A search for `needle` in terminal `t`, from its last row back.
fn search_needle(c: &TestClient, t: u64, request: u32) -> ClientMsg {
    let last = *c.row_starts[&t].last().expect("a row");
    ClientMsg::Search {
        term: TerminalId::from(t),
        request,
        query: SearchQuery::new("needle".to_owned(), last),
    }
}

/// A search for the matches of `needle` on terminal `t`'s screen.
fn visible_needle(c: &TestClient, t: u64, request: u32) -> ClientMsg {
    let rows = c.screen_rows(t).len();
    let within = PosRange::new(pos(c, t, 0, 0), pos(c, t, rows - 1, 0));
    ClientMsg::SearchVisible {
        term: TerminalId::from(t),
        request,
        query: SearchQuery::new("needle".to_owned(), within.end),
        within,
    }
}

fn select_msg(t: u64, range: PosRange) -> ClientMsg {
    ClientMsg::SelectRange {
        term: TerminalId::from(t),
        range,
        block: false,
    }
}

/// The next `n` `SelectedText` answers, in the order they arrive.
fn selected_texts(c: &mut TestClient, n: usize) -> Vec<String> {
    let mut texts = Vec::new();
    while texts.len() < n {
        let r = c.wait_for("a selected text", |_, m| {
            matches!(m, ServerMsg::SelectedText { .. })
        });
        if let ServerMsg::SelectedText { text } = r.msg {
            texts.push(text);
        }
    }
    texts
}

/// The answers to `request` among `c`'s search results.
fn outcomes(c: &TestClient, request: u32) -> Vec<SearchOutcome> {
    c.searches
        .iter()
        .filter(|(r, _)| *r == request)
        .map(|(_, o)| o.clone())
        .collect()
}

/// The answers to `request` among `c`'s visible matches.
fn matches_of(c: &TestClient, request: u32) -> Vec<Vec<PosRange>> {
    c.visible_matches
        .iter()
        .filter(|(r, _)| *r == request)
        .map(|(_, m)| m.clone())
        .collect()
}

#[test]
fn a_query_waiting_for_a_terminal_does_not_stall_the_router() {
    let mut f = Locking::start();
    let (mut a, t) = attach(&f.server);
    let (mut b, b_term) = attach(&f.server);
    let needle = print_needle(&mut a, t);
    let row = c_row(&a, t, needle.start);
    let term = TerminalId::from(t);
    let state = f.state(t);

    let guard = state.lock();
    a.send(&ClientMsg::SelectText {
        term,
        start: (row, 0),
        end: (row, 5),
        block: false,
    });
    a.send(&select_msg(t, needle));
    a.send(&ClientMsg::SelectTextAbs {
        term,
        epoch: 0,
        start: (0, 0),
        end: (0, 5),
        block: false,
    });
    // Not a small number: `flush` counts its span requests up from 0.
    a.send(&ClientMsg::Span {
        term,
        request: 100,
        at: needle.start,
        kind: SpanKind::Word,
        word_chars: String::new(),
    });
    a.send(&search_needle(&a, t, 2));
    a.send(&visible_needle(&a, t, 3));
    // The router goes on: another window types, and this one opens a tab.
    b.type_str(b_term, "echo b$((1+1))\n");
    b.wait_screen(b_term, "b2");
    a.send(&ClientMsg::NewTab { cwd_from: None });
    a.wait_workspace(|w| w.tabs.len() == 2);
    assert!(
        a.selected.is_none()
            && a.spans.is_empty()
            && a.searches.is_empty()
            && a.visible_matches.is_empty(),
        "nothing is answered while the terminal is locked"
    );
    drop(guard);

    assert_eq!(selected_texts(&mut a, 3), ["needle", "needle", ""]);
    a.wait_until("every answer", |c| {
        !c.spans.is_empty() && !c.searches.is_empty() && !c.visible_matches.is_empty()
    });
    a.selected = None;
    flush(&mut a);
    assert_eq!(a.selected, None, "one answer per selection");
    assert_eq!(a.spans.len(), 2, "the span and flush's: {:?}", a.spans);
    assert_eq!(a.spans[0], (100, Some(needle)));
    assert_eq!(outcomes(&a, 2).len(), 1, "{:?}", a.searches);
    assert!(matches!(outcomes(&a, 2)[0], SearchOutcome::Found(_)));
    let matches = matches_of(&a, 3);
    assert_eq!(matches.len(), 1, "{:?}", a.visible_matches);
    assert!(!matches[0].is_empty(), "the needle is on screen");
}

/// The live-relative line of `at`, as of the latest update (the view is at the bottom).
fn c_row(c: &TestClient, t: u64, at: Pos) -> i32 {
    let row = c.row_starts[&t]
        .iter()
        .rposition(|s| s.screen == at.screen && s.line == at.line && s.offset <= at.offset)
        .expect("the row is on screen");
    i32::try_from(row).expect("a row")
}

#[test]
fn a_newer_search_supersedes_the_one_before() {
    let mut f = Locking::start();
    let (mut a, t) = attach(&f.server);
    let needle = print_needle(&mut a, t);
    a.send(&ClientMsg::NewTab { cwd_from: None });
    let ws = a.wait_workspace(|w| w.tabs.len() == 2);
    let other = common::active_terms(&ws)[0];
    a.wait_until("the new tab's first update", |c| {
        c.row_starts.contains_key(&other)
    });
    let state = f.state(t);

    let guard = state.lock();
    a.send(&search_needle(&a, t, 1));
    // Another terminal of the window: not superseded.
    a.send(&search_needle(&a, other, 10));
    a.send(&search_needle(&a, t, 2));
    a.send(&search_needle(&a, t, 3));
    // A visible-match search supersedes no search.
    a.send(&visible_needle(&a, t, 20));
    a.send(&select_msg(t, needle));
    // Superseded searches are answered at once, lock or no lock.
    a.wait_until("searches 1 and 2 answered", |c| {
        !outcomes(c, 1).is_empty() && !outcomes(c, 2).is_empty()
    });
    assert_eq!(outcomes(&a, 1), [SearchOutcome::Gone]);
    assert_eq!(outcomes(&a, 2), [SearchOutcome::Gone]);
    assert!(outcomes(&a, 3).is_empty(), "search 3 waits for the lock");
    drop(guard);

    a.wait_until("the other answers", |c| {
        !outcomes(c, 3).is_empty()
            && !outcomes(c, 10).is_empty()
            && !matches_of(c, 20).is_empty()
            && c.selected.is_some()
    });
    assert_eq!(a.selected.as_deref(), Some("needle"));
    assert!(
        matches!(outcomes(&a, 3)[..], [SearchOutcome::Found(_)]),
        "{:?}",
        a.searches
    );
    assert_eq!(outcomes(&a, 10), [SearchOutcome::NotFound]);
    assert!(!matches_of(&a, 20)[0].is_empty(), "the needle is on screen");

    // And a search supersedes no visible-match search.
    let guard = state.lock();
    a.send(&visible_needle(&a, t, 30));
    a.send(&search_needle(&a, t, 40));
    drop(guard);
    a.wait_until("both answers", |c| {
        !matches_of(c, 30).is_empty() && !outcomes(c, 40).is_empty()
    });
    assert!(!matches_of(&a, 30)[0].is_empty(), "the needle is on screen");
    assert!(matches!(outcomes(&a, 40)[..], [SearchOutcome::Found(_)]));

    flush(&mut a);
    for request in [1, 2, 3, 10, 40] {
        assert_eq!(
            outcomes(&a, request).len(),
            1,
            "{request}: {:?}",
            a.searches
        );
    }
    for request in [20, 30] {
        assert_eq!(matches_of(&a, request).len(), 1, "{request}");
    }
}

#[test]
fn selection_answers_keep_request_order() {
    let mut f = Locking::start();
    let (mut a, t) = attach(&f.server);
    let (_b, b_term) = attach(&f.server);
    let needle = print_needle(&mut a, t);
    let state = f.state(t);

    let guard = state.lock();
    a.send(&select_msg(t, needle));
    // Not the window's terminal: refused, and answered in its turn.
    a.send(&select_msg(b_term, needle));
    a.send(&ClientMsg::NewTab { cwd_from: None });
    a.wait_workspace(|w| w.tabs.len() == 2);
    assert_eq!(a.selected, None, "the refused selection waits its turn");
    drop(guard);

    assert_eq!(selected_texts(&mut a, 2), ["needle", ""]);
}

/// The `i`th query of a flood of terminal `t`.
type Flood = fn(u64, u32) -> ClientMsg;

/// A window that floods queries without reading is dropped. The flood of
/// selections stays queued behind the locked terminal, so the server's queue
/// budget drops the window. The flood of searches does not queue: each
/// supersedes the last and its answer (`Gone`) is written at once, so the
/// window is dropped only once those answers fill the socket's send buffer
/// and the writer blocks. That ties the test to the buffer being smaller
/// than 20,000 answers (the kernel's default is far smaller); the budget's
/// own drop of a stuck writer is what is asserted.
#[test]
fn a_window_flooding_queries_without_reading_is_dropped() {
    let mut f = Locking::start_with(|cfg| {
        cfg.queue_budget = QueueBudget {
            bytes: 1024 * 1024,
            msgs: 64,
        };
    });
    let (mut b, b_term) = attach(&f.server);
    f.state(b_term);
    let floods: [(&str, Flood); 2] = [
        // Never superseded: every one waits for the locked terminal.
        ("selections", |t, _| select_msg(t, PosRange::default())),
        // Each supersedes the last, whose answer is written at once.
        ("searches", |t, i| ClientMsg::Search {
            term: TerminalId::from(t),
            request: i,
            query: SearchQuery::new("x".to_owned(), Pos::default()),
        }),
    ];
    for (n, (what, flood)) in floods.into_iter().enumerate() {
        let x = f.server.connect_with(ClientOptions {
            read: false,
            attach: AttachTo::NewWorkspace {
                cwd_from: None,
                name: None,
            },
            ..ClientOptions::default()
        });
        let ws = x.workspace.as_ref().expect("a workspace").id;
        let (xt, state) = f.next_spawned();
        let guard = state.lock();
        for i in 0..20_000 {
            if x.try_send(&flood(xt, i)).is_err() {
                break; // already dropped
            }
        }
        b.wait_until(&format!("the window flooding {what} dropped"), |c| {
            c.workspaces
                .as_ref()
                .is_some_and(|l| l.iter().any(|s| s.id == ws && !s.shown))
        });
        drop(guard);
        // Another window still works.
        b.type_str(b_term, &format!("echo alive$(({n}+40))\n"));
        b.wait_screen(b_term, &format!("alive{}", n + 40));
    }
}

/// Asks for the link at `at` and returns the one answer to `request`.
fn link_at(c: &mut TestClient, t: u64, request: u32, at: Pos) -> Option<LinkView> {
    c.send(&ClientMsg::LinkAt {
        term: TerminalId::from(t),
        request,
        at,
    });
    c.wait_until("a link answer", |c| {
        c.links.iter().any(|(r, _)| *r == request)
    });
    let answers: Vec<_> = c.links.iter().filter(|(r, _)| *r == request).collect();
    assert_eq!(answers.len(), 1, "exactly one answer");
    answers[0].1.clone()
}

/// The target of the link at `at`, if any.
fn target_at(c: &mut TestClient, t: u64, request: u32, at: Pos) -> Option<LinkTargetView> {
    link_at(c, t, request, at).map(|l| l.target)
}

#[test]
fn link_at_answers_an_osc8_link() {
    let server = TestServer::start();
    let (mut c, t) = attach(&server);
    c.type_str(
        t,
        "printf '\\033]8;;https://a.example\\033\\\\here\\033]8;;\\033\\\\\\n'\n",
    );
    let r = wait_row(&mut c, t, "here");
    let at = pos(&c, t, r, 1);
    let link = link_at(&mut c, t, 1, at).expect("a link");
    assert_eq!(link.target, LinkTargetView::Url("https://a.example".into()));
    assert_eq!(
        link.ranges,
        [PosRange::new(pos(&c, t, r, 0), pos(&c, t, r, 3))]
    );
}

/// A bash server with shell integration, a temp `HOME` and its scripts dir (bound so the server ends first).
fn bash_server() -> (TempDir, TempDir, TestServer) {
    let scripts = tempfile::tempdir().expect("scripts");
    let dir = jetty_pty::install_shell_integration(&scripts.path().join("si")).expect("install");
    let home = tempfile::tempdir().expect("home");
    let path = home.path().to_path_buf();
    let server = TestServer::start_with_config(move |cfg| {
        cfg.spawner = Arc::new(HomeSpawner { home: path });
        cfg.shell = vec!["bash".into()];
        cfg.integration_dir = Some(dir);
    });
    (scripts, home, server)
}

fn rows_reading(c: &TestClient, t: u64, text: &str) -> Vec<usize> {
    c.screen_rows(t)
        .iter()
        .enumerate()
        .filter(|(_, r)| r.trim_end() == text)
        .map(|(i, _)| i)
        .collect()
}

#[test]
fn link_at_resolves_a_relative_path_against_the_marks_folder() {
    let (_scripts, _home, server) = bash_server();
    let (_da, a) = canonical_tempdir();
    let (_db, b) = canonical_tempdir();
    let (mut c, t) = attach(&server);
    // Each `cd` is its own command, so the next prompt's mark carries the new folder.
    run(&mut c, t, &format!("cd {a}; echo in-a"), "in-a");
    run(&mut c, t, "echo src/x.rs:3", "src/x.rs:3");
    let in_a = pos(&c, t, rows_reading(&c, t, "src/x.rs:3")[0], 2);
    run(&mut c, t, &format!("cd {b}; echo in-b"), "in-b");
    c.type_str(t, "echo src/x.rs:3\n");
    c.wait_until("the second echo", |c| {
        rows_reading(c, t, "src/x.rs:3").len() == 2
    });
    let in_b = pos(&c, t, rows_reading(&c, t, "src/x.rs:3")[1], 2);
    let file = |dir: &str| LinkTargetView::File {
        path: format!("{dir}/src/x.rs"),
        line: Some(3),
        col: None,
    };
    assert_eq!(target_at(&mut c, t, 1, in_a), Some(file(&a)));
    assert_eq!(target_at(&mut c, t, 2, in_b), Some(file(&b)));
}

#[test]
fn a_remote_osc7_host_turns_paths_off() {
    let server = TestServer::start();
    let (mut c, t) = attach(&server);
    run(
        &mut c,
        t,
        "printf '\\033]7;file://elsewhere/tmp\\033\\\\'; echo /etc/hosts",
        "/etc/hosts",
    );
    let r = wait_row(&mut c, t, "/etc/hosts");
    let at = pos(&c, t, r, 2);
    assert_eq!(target_at(&mut c, t, 1, at), None);
    run(&mut c, t, "echo https://a.example", "https://a.example");
    let r = wait_row(&mut c, t, "https://a.example");
    let at = pos(&c, t, r, 2);
    assert_eq!(
        target_at(&mut c, t, 2, at),
        Some(LinkTargetView::Url("https://a.example".into()))
    );
}

#[test]
fn a_remote_program_in_the_foreground_turns_paths_off() {
    // A script named `ssh`: its name is all the check reads. `sleep` runs as its child, not by `exec`, so
    // the foreground process stays the script (a copied multi-call binary such as uutils or busybox won't
    // run as `ssh`, and `/bin/sleep` is not everywhere).
    let (_d, dir) = canonical_tempdir();
    let script = format!("{dir}/ssh");
    std::fs::write(&script, "#!/bin/sh\nsleep 30\n:\n").expect("write the script");
    std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755))
        .expect("make the script executable");
    let server = TestServer::start();
    let (mut c, t) = attach(&server);
    run(&mut c, t, "echo /etc/hosts", "/etc/hosts");
    let r = wait_row(&mut c, t, "/etc/hosts");
    let at = pos(&c, t, r, 2);
    let hosts = LinkTargetView::File {
        path: "/etc/hosts".into(),
        line: None,
        col: None,
    };
    assert_eq!(target_at(&mut c, t, 1, at), Some(hosts));
    c.wait_until("the shell in the foreground", |c| {
        c.busy.get(&t) == Some(&false)
    });
    c.type_str(t, &format!("{script}\n"));
    c.wait_until("ssh in the foreground", |c| c.busy.get(&t) == Some(&true));
    assert_eq!(target_at(&mut c, t, 2, at), None);
}

#[test]
fn the_run_under_the_pointer_survives_the_range_cap() {
    let server = TestServer::start();
    let (mut c, t) = attach(&server);
    // 70 runs of one link id, "a " each: 140 columns, two rows of 80.
    run(
        &mut c,
        t,
        "i=0; while [ $i -lt 70 ]; do printf '\\033]8;id=x;https://a.example\\033\\\\a\\033]8;;\\033\\\\ '; \
         i=$((i+1)); done; echo; echo done70",
        "done70",
    );
    let first = row_of(&c, t, "done70").expect("done70") - 2;
    assert!(
        c.screen_rows(t)[first].starts_with("a a a"),
        "{:?}",
        c.screen_rows(t)
    );
    // The 68th run, at column 134: row 2, column 54.
    let at = pos(&c, t, first + 1, 54);
    let link = link_at(&mut c, t, 1, at).expect("a link");
    assert_eq!(link.ranges.len(), 64);
    assert!(
        link.ranges.iter().any(|r| r.start <= at && at <= r.end),
        "the run under the pointer is kept: {:?}",
        link.ranges.last()
    );
}

#[test]
fn link_at_answers_once_for_a_gone_position() {
    let server = TestServer::start_with_config(|cfg| cfg.scrollback = 10);
    let (mut c, t) = attach(&server);
    c.type_str(t, "echo https://gone.example\n");
    let r = wait_row(&mut c, t, "https://gone.example");
    let at = pos(&c, t, r, 2);
    run(
        &mut c,
        t,
        "i=0; while [ $i -lt 100 ]; do echo x$i; i=$((i+1)); done",
        "x99",
    );
    assert_eq!(link_at(&mut c, t, 1, at), None);
    // A later answer proves no second one was queued before it.
    c.send(&ClientMsg::Span {
        term: TerminalId::from(t),
        request: 2,
        at,
        kind: SpanKind::Word,
        word_chars: String::new(),
    });
    c.wait_until("the span", |c| !c.spans.is_empty());
    assert_eq!(c.links, [(1, None)]);
}
