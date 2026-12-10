use super::*;
use std::time::{Duration, Instant};

fn at_in(line: &str, needle: &str) -> usize {
    line.find(needle).unwrap() + 1
}

fn path(p: &str, line: Option<u32>, col: Option<u32>) -> DetectedKind {
    DetectedKind::Path {
        path: p.to_owned(),
        line,
        col,
    }
}

fn shown<'a>(line: &'a str, d: &Detected) -> &'a str {
    &line[d.range.clone()]
}

#[test]
fn a_url_loses_its_trailing_period() {
    let l = "see https://example.org/a.";
    let d = detect(l, at_in(l, "example")).unwrap();
    assert_eq!(d.kind, DetectedKind::Url("https://example.org/a".into()));
    assert_eq!(shown(l, &d), "https://example.org/a");
}

#[test]
fn a_url_keeps_a_paren_that_closes_its_own() {
    let l = "(https://en.wikipedia.org/wiki/Rust_(programming_language))";
    let d = detect(l, 10).unwrap();
    assert_eq!(
        d.kind,
        DetectedKind::Url("https://en.wikipedia.org/wiki/Rust_(programming_language)".into())
    );
    assert_eq!(d.range, 1..l.len() - 1);
}

#[test]
fn a_file_url_is_detected() {
    let l = "open file:///tmp/a.txt now";
    let d = detect(l, 8).unwrap();
    assert_eq!(d.kind, DetectedKind::Url("file:///tmp/a.txt".into()));
}

#[test]
fn a_path_with_line_and_column() {
    let l = "error at src/pty.rs:42:7: oops";
    let d = detect(l, at_in(l, "pty")).unwrap();
    assert_eq!(d.kind, path("src/pty.rs", Some(42), Some(7)));
    assert_eq!(shown(l, &d), "src/pty.rs:42:7");
}

#[test]
fn rustc_arrow_and_paren_suffix() {
    let l = "--> crates/a/src/lib.rs:12:5";
    let d = detect(l, 8).unwrap();
    assert_eq!(d.kind, path("crates/a/src/lib.rs", Some(12), Some(5)));
    let l = "foo.rs(12,3)";
    let d = detect(l, 1).unwrap();
    assert_eq!(d.kind, path("foo.rs", Some(12), Some(3)));
    assert_eq!(d.range, 0..l.len());
    let d = detect("foo.rs(12)", 1).unwrap();
    assert_eq!(d.kind, path("foo.rs", Some(12), None));
}

#[test]
fn a_bare_name_with_an_extension() {
    let l = "● Updated README.md";
    let d = detect(l, l.len() - 2).unwrap();
    assert_eq!(d.kind, path("README.md", None, None));
    assert_eq!(shown(l, &d), "README.md");
}

#[test]
fn and_or_is_detected_for_the_existence_check_to_reject() {
    let d = detect("and/or", 1).unwrap();
    assert_eq!(d.kind, path("and/or", None, None));
}

#[test]
fn backticks_stay_outside_the_range() {
    let l = "`/etc/hosts`";
    let d = detect(l, 4).unwrap();
    assert_eq!(d.kind, path("/etc/hosts", None, None));
    assert_eq!(d.range, 1..11);
}

#[test]
fn wide_characters_before_the_match_give_byte_ranges() {
    let l = "日本語 src/main.rs";
    let d = detect(l, l.len() - 3).unwrap();
    assert_eq!(d.range, 10..l.len());
    assert_eq!(shown(l, &d), "src/main.rs");
    // An offset inside a multi-byte character is rounded down, not a panic.
    assert_eq!(detect(l, 1), None);
}

#[test]
fn parens_after_a_word_enclose_the_path() {
    let l = "● Update(src/main.rs)";
    let d = detect(l, at_in(l, "src")).unwrap();
    assert_eq!(d.kind, path("src/main.rs", None, None));
    assert_eq!(shown(l, &d), "src/main.rs");
}

#[test]
fn a_multibyte_prefix_does_not_matter() {
    let l = "⎿  src/main.rs";
    let d = detect(l, l.len() - 2).unwrap();
    assert_eq!(d.kind, path("src/main.rs", None, None));
    assert_eq!(shown(l, &d), "src/main.rs");
}

#[test]
fn a_sentence_period_after_a_suffix_is_outside_the_range() {
    let l = "see src/main.rs:1.";
    let d = detect(l, 6).unwrap();
    assert_eq!(d.kind, path("src/main.rs", Some(1), None));
    assert_eq!(shown(l, &d), "src/main.rs:1");
}

#[test]
fn a_trailing_colon_is_dropped() {
    let l = "src/a.rs:12:5: error";
    let d = detect(l, 2).unwrap();
    assert_eq!(d.kind, path("src/a.rs", Some(12), Some(5)));
    assert_eq!(shown(l, &d), "src/a.rs:12:5");
    let d = detect("src/a.rs:", 2).unwrap();
    assert_eq!(d.kind, path("src/a.rs", None, None));
}

#[test]
fn relative_prefixes_are_paths() {
    assert_eq!(detect("./run", 1).unwrap().kind, path("./run", None, None));
    assert_eq!(detect("../a", 1).unwrap().kind, path("../a", None, None));
    assert_eq!(detect("~/a", 1).unwrap().kind, path("~/a", None, None));
}

#[test]
fn whitespace_and_plain_words_are_not_links() {
    assert_eq!(detect("hello world", 5), None);
    assert_eq!(detect("hello world", 1), None);
    assert_eq!(detect("hello world", 8), None);
    assert_eq!(detect("hello", 99), None);
    assert_eq!(detect("version 3.14 here", 10), None);
    assert_eq!(detect("javascript:x", 2), None);
}

#[test]
fn a_4096_byte_word_is_none_without_a_quadratic_scan() {
    let l = "a".repeat(4096);
    let t = Instant::now();
    for at in [0, 2048, 4095] {
        assert_eq!(detect(&l, at), None);
    }
    assert!(
        t.elapsed() < Duration::from_millis(50),
        "took {:?}",
        t.elapsed()
    );
    let l = "(".repeat(4096);
    assert_eq!(detect(&l, 100), None);
}

fn r(raw: &RawLink, dir: Option<&str>, remote: bool) -> Option<LinkTarget> {
    resolve(raw, &Base { dir, remote }, Some("/home/u"), "myhost")
}

fn uri(s: &str) -> RawLink {
    RawLink::Uri(s.into())
}

#[test]
fn refuses_other_schemes() {
    for (u, s) in [
        ("javascript:x", "javascript"),
        ("ssh://h", "ssh"),
        ("mailto:a@b", "mailto"),
    ] {
        assert_eq!(
            r(&uri(u), None, false),
            Some(LinkTarget::Refused(Refusal::Scheme(s.into())))
        );
    }
}

#[test]
fn refuses_remote_file_hosts() {
    assert_eq!(
        r(&uri("file://other/etc/x"), None, false),
        Some(LinkTarget::Refused(Refusal::RemoteHost("other".into())))
    );
    let file = |p: &str| {
        Some(LinkTarget::File {
            path: p.into(),
            line: None,
            col: None,
        })
    };
    assert_eq!(r(&uri("file://localhost/a%20b"), None, false), file("/a b"));
    assert_eq!(r(&uri("file:///a"), None, false), file("/a"));
    assert_eq!(r(&uri("file://myhost/a"), None, false), file("/a"));
}

#[test]
fn http_urls_resolve_even_when_remote() {
    assert_eq!(
        r(&uri("https://x.org/a"), None, true),
        Some(LinkTarget::Url("https://x.org/a".into()))
    );
    assert_eq!(
        r(
            &RawLink::Text(DetectedKind::Url("http://x".into())),
            None,
            true
        ),
        Some(LinkTarget::Url("http://x".into()))
    );
}

fn rel(p: &str) -> RawLink {
    RawLink::Text(path(p, Some(3), None))
}

#[test]
fn paths_join_the_folder_and_normalise() {
    assert_eq!(
        r(&rel("src/../../lib.rs"), Some("/r/x"), false),
        Some(LinkTarget::File {
            path: "/r/lib.rs".into(),
            line: Some(3),
            col: None
        })
    );
    let f = |p: &str| {
        Some(LinkTarget::File {
            path: p.into(),
            line: Some(3),
            col: None,
        })
    };
    assert_eq!(r(&rel("../../../a"), Some("/r"), false), f("/a"));
    assert_eq!(r(&rel("/abs/./b"), None, false), f("/abs/b"));
    assert_eq!(r(&rel("~/c"), None, false), f("/home/u/c"));
    assert_eq!(
        resolve(
            &rel("~/c"),
            &Base {
                dir: None,
                remote: false
            },
            None,
            "h"
        ),
        None
    );
}

#[test]
fn unresolvable_paths_are_not_links() {
    assert_eq!(r(&rel("a/b"), None, false), None);
    assert_eq!(r(&rel("/abs"), Some("/r"), true), None);
}

#[test]
fn a_uri_over_4096_bytes_is_dropped() {
    let long = format!("https://x.org/{}", "a".repeat(MAX_URI_BYTES));
    assert_eq!(r(&RawLink::Uri(long), None, false), None);
    let exact = format!("https://x.org/{}", "a".repeat(MAX_URI_BYTES - 14));
    assert_eq!(exact.len(), MAX_URI_BYTES);
    assert!(r(&RawLink::Uri(exact), None, false).is_some());
    let over = format!("https://x.org/{}", "a".repeat(MAX_URI_BYTES - 13));
    assert_eq!(r(&RawLink::Uri(over), None, false), None);
}

#[test]
fn adversarial_url_tokens_stay_fast() {
    let tokens = [
        format!("{}{}", "http://".repeat(500), ")".repeat(500)),
        format!("{}{}", "https://(".repeat(400), ")]}".repeat(200)),
        format!("{}{}", "file://[{(".repeat(300), ")]}.,".repeat(200)),
    ];
    for l in &tokens {
        let t = Instant::now();
        for at in [0, l.len() / 2, l.len() - 1] {
            let _ = detect(l, at);
        }
        assert!(
            t.elapsed() < Duration::from_millis(100),
            "took {:?}",
            t.elapsed()
        );
    }
    // A trailing closer is still outside the range.
    let l = format!("{}{}", "http://".repeat(500), ")".repeat(500));
    assert_eq!(detect(&l, l.len() - 1), None);
}

#[test]
fn file_urls_are_not_links_when_remote() {
    assert_eq!(r(&uri("file:///x"), None, true), None);
    assert_eq!(r(&uri("file://localhost/x"), None, true), None);
}

#[test]
fn the_token_keeps_what_the_range_trims() {
    let l = "see https://example.org/a. ok";
    let d = detect(l, at_in(l, "example")).unwrap();
    assert_eq!(shown(l, &d), "https://example.org/a");
    assert_eq!(&l[d.token.clone()], "https://example.org/a.");

    let l = "(https://en.wikipedia.org/wiki/Rust_(programming_language))";
    let d = detect(l, 10).unwrap();
    assert_eq!(d.token, 1..l.len());

    let l = "at src/a.rs:3, then";
    let d = detect(l, at_in(l, "src")).unwrap();
    assert_eq!(shown(l, &d), "src/a.rs:3");
    assert_eq!(&l[d.token.clone()], "src/a.rs:3,");

    // A path stops at a bracket, and so does its token.
    let l = "[src/a.rs]";
    let d = detect(l, 2).unwrap();
    assert_eq!((d.range.clone(), d.token.clone()), (1..9, 1..9));
}
