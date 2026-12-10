//! The crate's layering rule: the schema half (`src/schema.rs` and
//! `src/schema/`) names no file system, thread, clock, environment or
//! `notify` item. Only the I/O half touches the disk.
//!
//! The rule binds the code the schema half compiles into the library, which
//! both sides link. Its tests may use the whole crate (some load fixtures
//! through the file), so a `tests.rs` child and a trailing
//! `#[cfg(test)] mod tests { … }` block are not read.

use std::fs;
use std::path::{Path, PathBuf};

/// The modules of `std` that do I/O, run threads, read the clock or the
/// environment.
const STD_IO: &[&str] = &["env", "fs", "io", "net", "os", "process", "thread", "time"];

/// Clock types, however they were imported.
const CLOCKS: &[&str] = &["Instant", "SystemTime"];

/// Crates that watch or touch the disk.
const IO_CRATES: &[&str] = &["notify", "tempfile"];

/// How many files the schema half has without its tests: a test that reads
/// fewer has lost the directory, not proved the rule.
const SCHEMA_FILES: usize = 12;

/// The I/O items `src` names, in order: `std::<module>` for each module of
/// [`STD_IO`] (also inside a grouped import), each clock type, and each
/// crate of [`IO_CRATES`] used as a path or imported.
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
        if tok == "std" && next == Some("::") {
            found.extend(
                std_modules(&t[i + 2..])
                    .into_iter()
                    .filter(|m| STD_IO.contains(m))
                    .map(|m| format!("std::{m}")),
            );
        }
    }
    found
}

/// The first segments named right after `std::`: the one name, or the first
/// segment of each entry of a `{…}` group.
fn std_modules<'a>(rest: &[&'a str]) -> Vec<&'a str> {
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

/// `src` as identifiers, `::` and single other characters; whitespace
/// dropped. Comments and strings are read as code: stricter, never looser.
fn tokens(src: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = src;
    while let Some(c) = rest.chars().next() {
        let len = if c.is_ascii_alphabetic() || c == '_' {
            rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(rest.len())
        } else if rest.starts_with("::") {
            2
        } else {
            c.len_utf8()
        };
        if !c.is_whitespace() {
            out.push(&rest[..len]);
        }
        rest = &rest[len..];
    }
    out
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

/// The schema half's files, but its `tests.rs` children, each with its text.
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
            (shown, without_tests(&text).to_owned())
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
            io_names(text)
                .into_iter()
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
