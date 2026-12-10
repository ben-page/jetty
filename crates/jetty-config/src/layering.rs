//! The crate's layering rule: the schema half (`src/schema.rs` and
//! `src/schema/`) names no file system, thread, clock, environment or
//! `notify` item, and does not call the I/O half. Only the I/O half touches
//! the disk.
//!
//! The rule binds the code the schema half compiles into the library, which
//! both sides link. Its tests may use the whole crate (some load fixtures
//! through the file), so a `tests.rs` child and a trailing
//! `#[cfg(test)] mod tests { … }` block are not read; every `mod tests` must
//! be under `#[cfg(test)]`, and no `#[path]` may point a module elsewhere.

use std::fs;
use std::path::{Path, PathBuf};

/// The modules of `std` that do I/O, run threads, read the clock or the
/// environment.
const STD_IO: &[&str] = &["env", "fs", "io", "net", "os", "process", "thread", "time"];

/// Clock types, however they were imported.
const CLOCKS: &[&str] = &["Instant", "SystemTime"];

/// Crates that watch or touch the disk.
const IO_CRATES: &[&str] = &["notify", "tempfile"];

/// What the I/O half exports at the crate root.
const ROOT_IO: &[&str] = &[
    "Watcher",
    "load",
    "watch",
    "write_setting",
    "write_settings",
];

/// How many files the schema half has without its tests: a test that reads
/// fewer has lost the directory, not proved the rule.
const SCHEMA_FILES: usize = 12;

/// The I/O items `src` names, in order: `std::<module>` for each module of
/// [`STD_IO`] (also inside a grouped import), each clock type, each crate of
/// [`IO_CRATES`] used as a path or imported, and the I/O half: `crate::io`
/// or `super::io`, and each of [`ROOT_IO`] after `crate::`.
fn io_names(src: &str) -> Vec<String> {
    let t = tokens(src);
    let mut found = Vec::new();
    for (i, &tok) in t.iter().enumerate() {
        let next = t.get(i + 1).copied();
        let prev = i.checked_sub(1).map(|p| t[p]);
        if CLOCKS.contains(&tok) {
            found.push(tok.to_owned());
        }
        if IO_CRATES.contains(&tok) && (next == Some("::") || matches!(prev, Some("use" | "crate")))
        {
            found.push(tok.to_owned());
        }
        if next != Some("::") {
            continue;
        }
        let banned = |m: &str| match tok {
            "std" => STD_IO.contains(&m),
            "crate" => m == "io" || ROOT_IO.contains(&m),
            "super" => m == "io",
            _ => false,
        };
        found.extend(
            first_segments(&t[i + 2..])
                .into_iter()
                .filter(|m| banned(m))
                .map(|m| format!("{tok}::{m}")),
        );
    }
    found
}

/// The first segments named right after a `std::`, `crate::` or `super::`:
/// the one name, or the first segment of each entry of a `{…}` group.
fn first_segments<'a>(rest: &[&'a str]) -> Vec<&'a str> {
    if rest.first() != Some(&"{") {
        return rest.first().copied().into_iter().collect();
    }
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut first = false;
    for &tok in rest {
        match tok {
            "{" => {
                depth += 1;
                first = depth == 1;
            }
            "}" => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    break;
                }
            }
            "," if depth == 1 => first = true,
            name if depth == 1 && first => {
                out.push(name);
                first = false;
            }
            _ => {}
        }
    }
    out
}

/// `src` as identifiers, `::`, string and char literals (each one opaque
/// token) and single other characters. Whitespace and comments (doc
/// comments and their links included) are dropped: they name no code.
fn tokens(src: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = src;
    while let Some(c) = rest.chars().next() {
        let comment = rest.starts_with("//") || rest.starts_with("/*");
        let len = if rest.starts_with("//") {
            rest.find('\n').unwrap_or(rest.len())
        } else if rest.starts_with("/*") {
            rest.find("*/").map_or(rest.len(), |end| end + 2)
        } else if let Some(len) = raw_string_len(rest) {
            len
        } else if c == '"' {
            string_len(rest)
        } else if c == '\'' {
            char_len(rest)
        } else if c.is_ascii_alphabetic() || c == '_' {
            rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(rest.len())
        } else if rest.starts_with("::") {
            2
        } else {
            c.len_utf8()
        };
        if !(c.is_whitespace() || comment) {
            out.push(&rest[..len]);
        }
        rest = &rest[len..];
    }
    out
}

/// The length of the raw string literal `src` starts with (`r"…"`,
/// `r#"…"#`, `br"…"`), if it starts with one.
fn raw_string_len(src: &str) -> Option<usize> {
    let body = src.strip_prefix('b').unwrap_or(src).strip_prefix('r')?;
    let hashes = body.len() - body.trim_start_matches('#').len();
    let open = src.len() - body.len() + hashes;
    if !src[open..].starts_with('"') {
        return None;
    }
    let close = format!("\"{}", "#".repeat(hashes));
    Some(
        src[open + 1..]
            .find(&close)
            .map_or(src.len(), |end| open + 1 + end + close.len()),
    )
}

/// The length of the string literal `src` starts with (at its `"`).
fn string_len(src: &str) -> usize {
    let bytes = src.as_bytes();
    let mut i = 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'"' => return i + 1,
            _ => i += 1,
        }
    }
    src.len()
}

/// The length of the char literal `src` starts with (at its `'`), or 1 for
/// a lifetime's quote.
fn char_len(src: &str) -> usize {
    let after = &src[1..];
    if after.starts_with('\\') {
        return after
            .get(2..)
            .and_then(|s| s.find('\''))
            .map_or(1, |end| end + 4);
    }
    match after.chars().next() {
        Some(c) if after[c.len_utf8()..].starts_with('\'') => c.len_utf8() + 2,
        _ => 1,
    }
}

/// `text` without its trailing `#[cfg(test)] mod tests { … }` block.
fn without_tests(text: &str) -> &str {
    text.find("\n#[cfg(test)]\nmod tests {")
        .map_or(text, |end| &text[..end])
}

/// Every `.rs` file below `dir`.
fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// The schema half's files, but its `tests.rs` children, each with its whole
/// text.
fn schema_sources() -> Vec<(PathBuf, String)> {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files: Vec<PathBuf> = Some(src.join("schema.rs"))
        .filter(|p| p.is_file())
        .into_iter()
        .collect();
    rust_files(&src.join("schema"), &mut files);
    files.sort();
    files
        .into_iter()
        .filter(|p| p.file_name().is_some_and(|n| n != "tests.rs"))
        .map(|p| {
            let text = fs::read_to_string(&p).unwrap();
            let shown = p.strip_prefix(&src).unwrap_or(&p).to_owned();
            (shown, text)
        })
        .collect()
}

#[test]
fn the_schema_half_names_no_io() {
    let files = schema_sources();
    let names: Vec<_> = files.iter().map(|(p, _)| p.display().to_string()).collect();
    assert!(
        files.len() >= SCHEMA_FILES,
        "read {} schema files, want at least {SCHEMA_FILES}: {names:?}",
        files.len()
    );
    let found: Vec<String> = files
        .iter()
        .flat_map(|(p, text)| {
            hidden_tests(text)
                .into_iter()
                .chain(io_names(without_tests(text)))
                .map(move |n| format!("{}: {n}", p.display()))
        })
        .collect();
    assert!(
        found.is_empty(),
        "the schema half names I/O:\n{}",
        found.join("\n")
    );
}

#[test]
fn the_matcher_finds_io_in_every_form() {
    for (src, want) in [
        ("use std::{fs, io};", &["std::fs", "std::io"][..]),
        (
            "use std::{\n    collections::BTreeMap,\n    fs::File,\n};",
            &["std::fs"],
        ),
        (
            "use std::{collections::{BTreeMap, BTreeSet}, io::{self, Write}};",
            &["std::io"],
        ),
        ("std::thread::spawn(f);", &["std::thread"]),
        ("let home = std::env::var(\"HOME\");", &["std::env"]),
        ("::std::fs::read(p)?;", &["std::fs"]),
        ("use std::process::Command;", &["std::process"]),
        ("use std::time::Instant;", &["std::time", "Instant"]),
        ("let t = Instant::now();", &["Instant"]),
        ("let t = time::SystemTime::now();", &["SystemTime"]),
        ("use notify::Watcher;", &["notify"]),
        ("fn f(e: notify::Error) {}", &["notify"]),
        ("use notify;", &["notify"]),
        ("extern crate notify;", &["notify"]),
        (
            "use {notify::Event, tempfile::tempdir};",
            &["notify", "tempfile"],
        ),
        // The schema half calling the I/O half.
        ("use crate::io::write_settings;", &["crate::io"]),
        ("let l = super::super::io::load(p, &b);", &["super::io"]),
        ("let l = crate::load(p, &b);", &["crate::load"]),
        ("crate::write_settings(p, &e)?;", &["crate::write_settings"]),
        ("crate::write_setting(p, &c)?;", &["crate::write_setting"]),
        ("let w = crate::watch(p, b, f)?;", &["crate::watch"]),
        ("fn keep(w: crate::Watcher) {}", &["crate::Watcher"]),
        (
            "use crate::{ConfigError, load, schema::Settings};",
            &["crate::load"],
        ),
        ("use crate::{io::{self, load}, Rgb};", &["crate::io"]),
        // Code after a string that holds `//` is still read.
        (
            "let u = \"https://example.com\"; std::fs::read(u);",
            &["std::fs"],
        ),
    ] {
        assert_eq!(io_names(src), want, "{src:?}");
    }
}

#[test]
fn the_matcher_passes_pure_code() {
    for src in [
        "use std::collections::BTreeMap;",
        "use std::path::{Path, PathBuf};",
        "use std::{fmt, str::FromStr};",
        "use std::{collections::{BTreeMap, BTreeSet}, ops::Range};",
        "/// Which attention changes notify (`[notifications]`).\npub enum NotifyWhen {}",
        "label: \"When to notify\",",
        "let filesystem = io_free(); let timeout = 3;",
        // Doc links and comments name no code.
        "/// The file's [`load`](crate::load) is the I/O half's ([`crate::io`]).\nfn f() {}",
        "// use std::fs;\n/* crate::write_settings */ let x = 1;",
        // Strings, chars and lifetimes are not paths.
        "let s = \"crate::load and std::fs\"; let q = '\"'; let e = '\\''; fn f<'a>(x: &'a str) {}",
        "let r = r#\"crate::io \" std::fs\"#;",
        // Pure crate paths.
        "use crate::schema::settings::{Settings, parse};\nuse crate::{ConfigError, Rgb};",
        "use super::problem::{Problem, Seg};",
    ] {
        assert_eq!(io_names(src), Vec::<String>::new(), "{src:?}");
    }
}

#[test]
fn a_trailing_test_module_is_not_read() {
    let text = "use std::fmt;\n\n#[cfg(test)]\nmod tests {\n    use std::fs;\n}\n";
    assert_eq!(without_tests(text), "use std::fmt;\n");
    // A test-only item that is not the tests module is still read.
    let text = "#[cfg(test)]\npub(crate) use std::fs;\n";
    assert_eq!(without_tests(text), text);
}

/// Each place in `src` where test code could hide from the scan: a
/// `mod tests` not directly under `#[cfg(test)]`, or a `#[path]` attribute.
fn hidden_tests(src: &str) -> Vec<String> {
    const CFG_TEST: [&str; 7] = ["#", "[", "cfg", "(", "test", ")", "]"];
    let t = tokens(src);
    let mut found = Vec::new();
    for (i, w) in t.windows(3).enumerate() {
        if w == ["#", "[", "path"] {
            found.push("#[path]".to_owned());
        }
        if w[0] == "mod" && w[1] == "tests" {
            // Step back over a visibility: `pub`, `pub(crate)`, `pub(in …)`.
            let mut start = i;
            while start > 0
                && matches!(
                    t[start - 1],
                    "pub" | "(" | ")" | "crate" | "super" | "self" | "in"
                )
            {
                start -= 1;
            }
            if start < CFG_TEST.len() || t[start - CFG_TEST.len()..start] != CFG_TEST {
                found.push("mod tests without #[cfg(test)]".to_owned());
            }
        }
    }
    found
}

#[test]
fn a_tests_module_must_be_test_only() {
    for (src, want) in [
        ("#[cfg(test)]\nmod tests;", 0),
        ("#[cfg(test)]\nmod tests {\n    use std::fs;\n}\n", 0),
        ("#[cfg(test)]\npub(crate) mod tests;", 0),
        ("// mod tests;\nfn f() {}", 0),
        ("mod tests;", 1),
        ("pub mod tests {}", 1),
        ("#[cfg(test)]\n#[path = \"other.rs\"]\nmod tests;", 2),
        ("#[cfg(any(test, feature = \"x\"))]\nmod tests;", 1),
        ("#[path = \"settings/tests.rs\"]\nmod helpers;", 1),
    ] {
        assert_eq!(hidden_tests(src).len(), want, "{src:?}");
    }
}
