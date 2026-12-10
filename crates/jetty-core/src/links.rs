//! Finding links in a line of terminal text and resolving them to targets.
//!
//! Pure string work: no filesystem, no environment. [`detect`] finds the URL or path under a byte offset in one
//! logical line; [`resolve`] turns a detected or OSC 8 link into something the window may open, or a refusal.

use std::ops::Range;

/// The longest URI kept, in bytes; a longer one is dropped.
pub const MAX_URI_BYTES: usize = 4096;

/// A link found in text: its byte range in the line (the text as shown, suffix included) and what it names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Detected {
    /// Byte range of the link text in the line.
    pub range: Range<usize>,
    /// Byte range of the token the link was found in, before trailing punctuation and unmatched closers were
    /// trimmed: it holds `range`, and a caller that cut the line checks this against its cut edges.
    pub token: Range<usize>,
    /// What it names.
    pub kind: DetectedKind,
}

/// What a detected link names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DetectedKind {
    /// A URL, as written.
    Url(String),
    /// A file path with an optional line and column, suffix removed.
    Path {
        /// The path as written.
        path: String,
        /// The 1-based line.
        line: Option<u32>,
        /// The 1-based column.
        col: Option<u32>,
    },
}

/// A link before resolution: an OSC 8 URI, or text the detector found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RawLink {
    /// An OSC 8 URI.
    Uri(String),
    /// A match in plain text.
    Text(DetectedKind),
}

/// Where relative paths resolve.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Base<'a> {
    /// The folder in effect where the link was printed.
    pub dir: Option<&'a str>,
    /// The text came from another machine, so plain-text paths mean nothing here.
    pub remote: bool,
}

/// A resolved link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkTarget {
    /// An `http` or `https` URL.
    Url(String),
    /// A local file.
    File {
        /// Absolute, normalised.
        path: String,
        /// The 1-based line.
        line: Option<u32>,
        /// The 1-based column.
        col: Option<u32>,
    },
    /// Shown but never opened.
    Refused(Refusal),
}

/// Why a link is shown but not opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// A scheme other than `http`, `https` and `file`.
    Scheme(String),
    /// A `file://` URL naming another machine.
    RemoteHost(String),
}

const URL_SCHEMES: [&str; 3] = ["http://", "https://", "file://"];

/// Ends a token: whitespace and quote-like characters.
fn ends_token(c: char) -> bool {
    c.is_whitespace() || matches!(c, '"' | '\'' | '`' | '<' | '>')
}

/// Finds the link covering byte offset `at` in `line`, if any. Linear in the token around `at`: each scan is one pass.
pub fn detect(line: &str, at: usize) -> Option<Detected> {
    if at >= line.len() {
        return None;
    }
    let at = line.floor_char_boundary(at);
    let (ts, te) = bounds(line, at, ends_token)?;
    let token = &line[ts..te];
    if let Some(found) = detect_url(token, ts, at) {
        return Some(found);
    }
    // Brackets and an opening parenthesis (not a `(line)` suffix) enclose a path.
    let (ps, pe) = bounds_in(line, ts, te, at, |i, c| {
        ends_token(c)
            || matches!(c, '[' | ']' | '{' | '}')
            || (c == '(' && !line[i + 1..te].starts_with(|d: char| d.is_ascii_digit()))
    })?;
    detect_path(line, ps, pe, at)
}

/// The run around `at` bounded by `stop` characters (not including them); `None` if `at` is on one.
fn bounds(line: &str, at: usize, stop: impl Fn(char) -> bool) -> Option<(usize, usize)> {
    bounds_in(line, 0, line.len(), at, |_, c| stop(c))
}

fn bounds_in(
    line: &str,
    lo: usize,
    hi: usize,
    at: usize,
    stop: impl Fn(usize, char) -> bool,
) -> Option<(usize, usize)> {
    let here = line[at..hi].chars().next()?;
    if stop(at, here) {
        return None;
    }
    let mut start = lo;
    for (i, c) in line[lo..at].char_indices().rev() {
        if stop(lo + i, c) {
            start = lo + i + c.len_utf8();
            break;
        }
    }
    let mut end = hi;
    for (i, c) in line[at..hi].char_indices() {
        if stop(at + i, c) {
            end = at + i;
            break;
        }
    }
    Some((start, end))
}

fn detect_url(token: &str, base: usize, at: usize) -> Option<Detected> {
    // Candidate starts at or before `at`. Only the first and the last are tried (two linear trims), so a token
    // full of schemes costs no more than a token without.
    let mut first = None;
    let mut last = None;
    for scheme in URL_SCHEMES {
        for (s, _) in token.match_indices(scheme) {
            if s + base > at {
                break;
            }
            let prev_ok = token[..s]
                .chars()
                .next_back()
                .is_none_or(|c| !c.is_alphanumeric());
            if prev_ok {
                first = Some(first.map_or((s, scheme.len()), |f: (usize, usize)| {
                    if s < f.0 { (s, scheme.len()) } else { f }
                }));
                last = Some(last.map_or((s, scheme.len()), |l: (usize, usize)| {
                    if s > l.0 { (s, scheme.len()) } else { l }
                }));
            }
        }
    }
    for (s, scheme_len) in [first, last].into_iter().flatten() {
        let end = s + trim_url_end(&token[s..]);
        if end - s > scheme_len && at < base + end {
            return Some(Detected {
                range: base + s..base + end,
                token: base + s..base + token.len(),
                kind: DetectedKind::Url(token[s..end].to_owned()),
            });
        }
    }
    None
}

/// The length of `url` after dropping trailing punctuation and closers with no opener inside it. Linear: the
/// bracket counts are taken once and adjusted as characters drop.
fn trim_url_end(url: &str) -> usize {
    let count = |c: char| url.matches(c).count();
    let (mut round, mut square, mut curly) = (
        (count('('), count(')')),
        (count('['), count(']')),
        (count('{'), count('}')),
    );
    let mut end = url.len();
    while let Some(last) = url[..end].chars().next_back() {
        let drop = match last {
            '.' | ',' | ';' | ':' | '!' | '?' => true,
            ')' if round.1 > round.0 => {
                round.1 -= 1;
                true
            }
            ']' if square.1 > square.0 => {
                square.1 -= 1;
                true
            }
            '}' if curly.1 > curly.0 => {
                curly.1 -= 1;
                true
            }
            _ => false,
        };
        if !drop {
            break;
        }
        end -= last.len_utf8();
    }
    end
}

fn detect_path(line: &str, start: usize, token_end: usize, at: usize) -> Option<Detected> {
    let mut end = token_end;
    // Trim trailing punctuation, but keep a `(line)` / `(line,col)` suffix.
    loop {
        let cur = &line[start..end];
        let last = cur.chars().next_back()?;
        let drop = match last {
            '.' | ',' | ';' | ':' | '!' | '?' | ']' | '}' => true,
            ')' => paren_suffix(cur).is_none(),
            _ => false,
        };
        if !drop {
            break;
        }
        end -= last.len_utf8();
    }
    if at >= end {
        return None;
    }
    let text = &line[start..end];
    let (path, line_no, col) = split_suffix(text);
    if !looks_like_path(path) {
        return None;
    }
    Some(Detected {
        range: start..end,
        token: start..token_end,
        kind: DetectedKind::Path {
            path: path.to_owned(),
            line: line_no,
            col,
        },
    })
}

/// `(digits)` or `(digits,digits)` at the end of `s`: the text before it, the line and the column.
fn paren_suffix(s: &str) -> Option<(&str, u32, Option<u32>)> {
    let inner = s.strip_suffix(')')?;
    let open = inner.rfind('(')?;
    let (line, col) = match inner[open + 1..].split_once(',') {
        Some((l, c)) => (l.parse().ok()?, Some(c.parse().ok()?)),
        None => (inner[open + 1..].parse().ok()?, None),
    };
    let digits_ok = inner[open + 1..]
        .chars()
        .all(|c| c.is_ascii_digit() || c == ',');
    (digits_ok && open > 0).then_some((&inner[..open], line, col))
}

/// Splits `:line`, `:line:col` or `(line[,col])` off the end of `text`.
fn split_suffix(text: &str) -> (&str, Option<u32>, Option<u32>) {
    if let Some((p, l, c)) = paren_suffix(text) {
        return (p, Some(l), c);
    }
    let num = |s: &str| -> Option<u32> {
        (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
            .then(|| s.parse().ok())
            .flatten()
    };
    if let Some((rest, last)) = text.rsplit_once(':').and_then(|(r, l)| Some((r, num(l)?))) {
        if let Some((rest2, first)) = rest.rsplit_once(':').and_then(|(r, l)| Some((r, num(l)?))) {
            return (rest2, Some(first), Some(last));
        }
        return (rest, Some(last), None);
    }
    (text, None, None)
}

fn looks_like_path(p: &str) -> bool {
    if p.is_empty() || p.contains("://") {
        return false;
    }
    if p.starts_with('/') {
        return p.len() > 1;
    }
    if p.contains('/') {
        return p != "~/" && p.chars().any(|c| c != '/' && c != '.');
    }
    // A bare name needs an extension with a letter in it ("README.md", not "3.14").
    match p.rsplit_once('.') {
        Some((stem, ext)) => {
            !stem.is_empty()
                && ext.chars().all(|c| c.is_ascii_alphanumeric())
                && ext.chars().any(|c| c.is_ascii_alphabetic())
        }
        None => false,
    }
}

/// Resolves a link to a target. `None` means it is not a link here.
pub fn resolve(
    raw: &RawLink,
    base: &Base<'_>,
    home: Option<&str>,
    local_host: &str,
) -> Option<LinkTarget> {
    match raw {
        RawLink::Uri(uri) | RawLink::Text(DetectedKind::Url(uri)) => {
            resolve_uri(uri, base, local_host)
        }
        RawLink::Text(DetectedKind::Path { path, line, col }) => {
            if base.remote {
                return None;
            }
            let full = if let Some(rest) = path.strip_prefix("~/") {
                format!("{}/{rest}", home?.trim_end_matches('/'))
            } else if path.starts_with('/') {
                path.clone()
            } else {
                format!("{}/{path}", base.dir?.trim_end_matches('/'))
            };
            Some(LinkTarget::File {
                path: normalise(&full),
                line: *line,
                col: *col,
            })
        }
    }
}

fn resolve_uri(uri: &str, base: &Base<'_>, local_host: &str) -> Option<LinkTarget> {
    if uri.len() > MAX_URI_BYTES {
        return None;
    }
    let colon = uri.find(':')?;
    let scheme = &uri[..colon];
    let valid = scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    if !valid {
        return None;
    }
    match scheme.to_ascii_lowercase().as_str() {
        "http" | "https" => Some(LinkTarget::Url(uri.to_owned())),
        "file" => {
            let rest = uri[colon + 1..].strip_prefix("//")?;
            let slash = rest.find('/').unwrap_or(rest.len());
            let (host, path) = rest.split_at(slash);
            if !(host.is_empty() || host.eq_ignore_ascii_case("localhost") || host == local_host) {
                return Some(LinkTarget::Refused(Refusal::RemoteHost(host.to_owned())));
            }
            // An empty host over ssh names the other machine's file, not ours.
            if base.remote || path.is_empty() {
                return None;
            }
            let path = percent_decode(path)?;
            Some(LinkTarget::File {
                path: normalise(&path),
                line: None,
                col: None,
            })
        }
        _ => Some(LinkTarget::Refused(Refusal::Scheme(scheme.to_owned()))),
    }
}

fn percent_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |x: u8| (x as char).to_digit(16);
        if b[i] == b'%'
            && i + 2 < b.len()
            && let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2]))
            && let Ok(v) = u8::try_from(h * 16 + l)
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    if out.contains(&0) {
        return None;
    }
    String::from_utf8(out).ok()
}

/// Removes `.` and `..` components lexically; `..` at the root stays at the root.
fn normalise(path: &str) -> String {
    let abs = path.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if parts.last().is_some_and(|p| *p != "..") {
                    parts.pop();
                } else if !abs {
                    parts.push("..");
                }
            }
            p => parts.push(p),
        }
    }
    let joined = parts.join("/");
    if abs { format!("/{joined}") } else { joined }
}

#[cfg(test)]
mod tests;
