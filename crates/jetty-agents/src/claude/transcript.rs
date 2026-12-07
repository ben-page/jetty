//! Claude Code's session transcript (`projects/<dir>/<session>.jsonl`), read for its Bash calls.
//!
//! The format is internal and "can break on any release", so every access is tolerant: a line or
//! shape not understood is skipped, never fatal.

use std::collections::HashSet;

use jetty_core::agent::{ActivityEvent, ActivityKey, CommandOutcome};
use serde_json::Value;

/// Longest line kept; a longer one is skipped up to its newline.
const MAX_LINE: usize = 16 * 1024 * 1024;
/// Largest line buffer kept for reuse; a bigger one is freed after its line.
const KEEP_CAPACITY: usize = 64 * 1024;
/// Most Bash calls remembered as running; past it the set restarts (a transcript this odd is
/// not worth more memory).
const MAX_RUNNING: usize = 4096;

/// Turns transcript bytes, fed as they arrive, into Bash [`ActivityEvent`]s.
#[derive(Debug, Default)]
pub struct TranscriptParser {
    /// The unfinished last line.
    partial: Vec<u8>,
    /// Discarding an oversized line until its newline.
    skipping: bool,
    /// Bash `tool_use` ids started and not yet finished.
    running: HashSet<String>,
    custom_title: Option<String>,
    ai_title: Option<String>,
}

impl TranscriptParser {
    /// A parser at the start of a transcript.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Consumes the next bytes; returns the events of every line they complete.
    pub fn feed(&mut self, mut bytes: &[u8]) -> Vec<ActivityEvent> {
        let mut out = Vec::new();
        while let Some(nl) = bytes.iter().position(|&b| b == b'\n') {
            let (line, rest) = (&bytes[..nl], &bytes[nl + 1..]);
            bytes = rest;
            if self.skipping {
                self.skipping = false;
            } else if self.partial.is_empty() {
                self.line(line, &mut out);
            } else if self.partial.len() + line.len() > MAX_LINE {
                self.partial = Vec::new();
            } else {
                let mut whole = std::mem::take(&mut self.partial);
                whole.extend_from_slice(line);
                self.line(&whole, &mut out);
                if whole.capacity() <= KEEP_CAPACITY {
                    whole.clear();
                    self.partial = whole;
                }
            }
        }
        if !self.skipping && !bytes.is_empty() {
            if self.partial.len() + bytes.len() > MAX_LINE {
                self.partial = Vec::new();
                self.skipping = true;
            } else {
                self.partial.extend_from_slice(bytes);
            }
        }
        out
    }

    /// The session's name: the last `customTitle`, else the last `aiTitle`.
    #[must_use]
    pub fn names(&self) -> Option<&str> {
        self.custom_title.as_deref().or(self.ai_title.as_deref())
    }

    fn line(&mut self, line: &[u8], out: &mut Vec<ActivityEvent>) {
        if line.len() > MAX_LINE {
            return;
        }
        let Ok(v) = serde_json::from_slice::<Value>(line) else {
            return;
        };
        if !v.is_object() || v.get("isSidechain").and_then(Value::as_bool) == Some(true) {
            return;
        }
        match v.get("type").and_then(Value::as_str) {
            Some("assistant") => self.assistant(&v, out),
            Some("user") => self.user(&v, out),
            Some("custom-title") => {
                if let Some(t) = v.get("customTitle").and_then(Value::as_str) {
                    self.custom_title = Some(t.to_owned());
                }
            }
            Some("ai-title") => {
                if let Some(t) = v.get("aiTitle").and_then(Value::as_str) {
                    self.ai_title = Some(t.to_owned());
                }
            }
            _ => {}
        }
    }

    /// `message.content[]` `tool_use` items named `Bash` start commands.
    fn assistant(&mut self, v: &Value, out: &mut Vec<ActivityEvent>) {
        let at = timestamp_of(v);
        for item in content_items(v) {
            if item.get("type").and_then(Value::as_str) != Some("tool_use")
                || item.get("name").and_then(Value::as_str) != Some("Bash")
            {
                continue;
            }
            let Some(id) = item.get("id").and_then(Value::as_str) else {
                continue;
            };
            let Some(command) = item
                .get("input")
                .and_then(|i| i.get("command"))
                .and_then(Value::as_str)
            else {
                continue;
            };
            let Ok(key) = ActivityKey::new(id) else {
                continue;
            };
            if self.running.len() >= MAX_RUNNING {
                self.running.clear();
            }
            self.running.insert(id.to_owned());
            out.push(ActivityEvent::CommandStarted {
                key,
                command: command.to_owned(),
                at_unix_ms: at,
            });
        }
    }

    /// `message.content[]` `tool_result` items for a running Bash call finish it.
    fn user(&mut self, v: &Value, out: &mut Vec<ActivityEvent>) {
        let at = timestamp_of(v);
        let result = v.get("toolUseResult");
        for item in content_items(v) {
            if item.get("type").and_then(Value::as_str) != Some("tool_result") {
                continue;
            }
            let Some(id) = item.get("tool_use_id").and_then(Value::as_str) else {
                continue;
            };
            if !self.running.remove(id) {
                continue;
            }
            let Ok(key) = ActivityKey::new(id) else {
                continue;
            };
            let text = content_text(item.get("content"));
            let interrupted = result
                .and_then(|r| r.get("interrupted"))
                .and_then(Value::as_bool)
                == Some(true);
            let outcome = if interrupted {
                CommandOutcome::Interrupted
            } else if item.get("is_error").and_then(Value::as_bool) == Some(true) {
                CommandOutcome::Failed {
                    exit: exit_code(&text),
                }
            } else {
                CommandOutcome::Passed
            };
            let output = result
                .and_then(streams)
                .filter(|s| !s.is_empty())
                .unwrap_or(text);
            out.push(ActivityEvent::CommandFinished {
                key,
                outcome,
                output,
                at_unix_ms: at,
            });
        }
    }
}

/// The items of `message.content`, when it is an array.
fn content_items(v: &Value) -> impl Iterator<Item = &Value> {
    v.get("message")
        .and_then(|m| m.get("content"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
}

/// A `tool_result`'s `content`: a string, or the concatenated `text` of its items.
fn content_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|i| i.get("text").and_then(Value::as_str))
            .collect(),
        _ => String::new(),
    }
}

/// `toolUseResult`'s non-empty `stdout` and `stderr`, joined by a newline, when it is an object
/// with them. Both empty (an interrupt, say) falls back to the `tool_result` content.
fn streams(result: &Value) -> Option<String> {
    let stdout = result.get("stdout").and_then(Value::as_str);
    let stderr = result.get("stderr").and_then(Value::as_str);
    if stdout.is_none() && stderr.is_none() {
        return None;
    }
    let parts: Vec<&str> = [stdout, stderr]
        .into_iter()
        .flatten()
        .filter(|s| !s.is_empty())
        .collect();
    Some(parts.join("\n"))
}

/// The status in a leading `Exit code N`.
pub(crate) fn exit_code(text: &str) -> Option<i32> {
    let rest = text.strip_prefix("Exit code ")?;
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    rest[..digits].parse().ok()
}

fn timestamp_of(v: &Value) -> Option<u64> {
    v.get("timestamp")
        .and_then(Value::as_str)
        .and_then(parse_timestamp)
}

/// Parses `YYYY-MM-DDTHH:MM:SS(.fff)?Z` to Unix milliseconds (1 to 9 fraction digits; past the
/// third they are dropped).
fn parse_timestamp(s: &str) -> Option<u64> {
    let b = s.as_bytes();
    let num = |r: std::ops::Range<usize>| -> Option<u64> {
        let part = b.get(r)?;
        if part.is_empty() || !part.iter().all(u8::is_ascii_digit) {
            return None;
        }
        part.iter().try_fold(0u64, |n, d| {
            n.checked_mul(10)?.checked_add(u64::from(d - b'0'))
        })
    };
    if b.len() < 20
        || b[4] != b'-'
        || b[7] != b'-'
        || b[10] != b'T'
        || b[13] != b':'
        || b[16] != b':'
        || b.last() != Some(&b'Z')
    {
        return None;
    }
    let (year, month, day) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (hour, min, sec) = (num(11..13)?, num(14..16)?, num(17..19)?);
    let ms = match &b[19..b.len() - 1] {
        [] => 0,
        [b'.', frac @ ..] if (1..=9).contains(&frac.len()) => {
            let n = num(20..20 + frac.len().min(3))?;
            n * 10u64.pow(3 - u32::try_from(frac.len().min(3)).ok()?)
        }
        _ => return None,
    };
    if year < 1970 || !(1..=12).contains(&month) || hour > 23 || min > 59 || sec > 59 {
        return None;
    }
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let month_days = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    let idx = usize::try_from(month - 1).ok()?;
    if day == 0 || day > month_days[idx] {
        return None;
    }
    let mut days = day - 1 + month_days[..idx].iter().sum::<u64>();
    for y in 1970..year {
        days += if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 {
            366
        } else {
            365
        };
    }
    Some(((days * 24 + hour) * 60 + min) * 60_000 + sec * 1000 + ms)
}

#[cfg(test)]
mod tests {
    use super::*;
    use jetty_core::agent::{ActivityKey, CommandOutcome};

    const BASH: &[u8] = include_bytes!("../../tests/fixtures/claude/bash.jsonl");
    const SIDECHAIN: &[u8] = include_bytes!("../../tests/fixtures/claude/sidechain.jsonl");
    const NAMES: &[u8] = include_bytes!("../../tests/fixtures/claude/names.jsonl");

    fn key(s: &str) -> ActivityKey {
        ActivityKey::new(s).unwrap()
    }

    fn started_at(evs: &[ActivityEvent], k: &str) -> Option<u64> {
        evs.iter().find_map(|e| match e {
            ActivityEvent::CommandStarted {
                key: kk,
                at_unix_ms,
                ..
            } if *kk == key(k) => *at_unix_ms,
            _ => None,
        })
    }

    fn finished<'a>(evs: &'a [ActivityEvent], k: &str) -> (CommandOutcome, &'a str, Option<u64>) {
        evs.iter()
            .find_map(|e| match e {
                ActivityEvent::CommandFinished {
                    key: kk,
                    outcome,
                    output,
                    at_unix_ms,
                } if *kk == key(k) => Some((*outcome, output.as_str(), *at_unix_ms)),
                _ => None,
            })
            .unwrap()
    }

    #[test]
    fn transcript_bash_start_and_finish() {
        let evs = TranscriptParser::new().feed(BASH);
        assert_eq!(evs.len(), 8, "{evs:#?}");
        assert_eq!(
            evs[0],
            ActivityEvent::CommandStarted {
                key: key("toolu_pass"),
                command: "make check".into(),
                at_unix_ms: Some(1_767_323_046_000),
            }
        );

        let (outcome, output, end) = finished(&evs, "toolu_pass");
        assert_eq!(outcome, CommandOutcome::Passed);
        assert_eq!(output, "all good\n1 warning");
        assert_eq!(end.unwrap() - started_at(&evs, "toolu_pass").unwrap(), 4200);

        let (outcome, output, _) = finished(&evs, "toolu_fail");
        assert_eq!(outcome, CommandOutcome::Failed { exit: Some(2) });
        assert_eq!(output, "Exit code 2\nmake: *** no rule");

        let (outcome, output, _) = finished(&evs, "toolu_deny");
        assert_eq!(outcome, CommandOutcome::Failed { exit: None });
        assert_eq!(output, "Permission to use Bash has been denied.");

        let (outcome, output, _) = finished(&evs, "toolu_int");
        assert_eq!(outcome, CommandOutcome::Interrupted);
        assert_eq!(output, "[Request interrupted by user for tool use]");
    }

    #[test]
    fn transcript_partial_line_is_buffered() {
        let whole = TranscriptParser::new().feed(BASH);
        assert_eq!(whole.len(), 8);
        // The first Bash call and its result: two lines, split at every byte offset.
        let lines: Vec<&[u8]> = BASH.split_inclusive(|&b| b == b'\n').collect();
        let pair = [lines[2], lines[3]].concat();
        let expected = TranscriptParser::new().feed(&pair);
        assert_eq!(expected.len(), 2);
        for i in 0..=pair.len() {
            let mut p = TranscriptParser::new();
            let mut got = p.feed(&pair[..i]);
            got.extend(p.feed(&pair[i..]));
            assert_eq!(got, expected, "split at {i}");
        }
        // Byte by byte over the whole fixture.
        let mut p = TranscriptParser::new();
        let got: Vec<_> = BASH.iter().flat_map(|b| p.feed(&[*b])).collect();
        assert_eq!(got, whole);
    }

    #[test]
    fn transcript_ignores_unknown_and_garbage() {
        let mut input = Vec::new();
        for line in [
            &br#"{"type":"mystery","message":{"content":[{"type":"tool_use","id":"x","name":"Bash","input":{"command":"ls"}}]}}"#[..],
            br#"[{"type":"assistant"}]"#,
            b"null",
            b"\xff\xfe{\"type\":\"assistant\"}",
            b"",
            br#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Read","input":{"file_path":"/x","command":"ls"}}]}}"#,
            br#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t2","name":"Bash","input":{"command":7}}]}}"#,
            br#"{"type":"assistant","message":{"content":"text only"}}"#,
            br#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"unknown","content":"x","is_error":false}]}}"#,
            br#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"x","is_error":false}]}}"#,
            br#"{"type":"custom-title","customTitle":42}"#,
            b"{not json",
        ] {
            input.extend_from_slice(line);
            input.push(b'\n');
        }
        let mut p = TranscriptParser::new();
        assert_eq!(p.feed(&input), Vec::new());
        assert_eq!(p.names(), None);
    }

    #[test]
    fn transcript_skips_oversized_line_and_recovers() {
        let lines: Vec<&[u8]> = BASH.split_inclusive(|&b| b == b'\n').collect();
        let valid = lines[2];
        let mut big = vec![b'{'; 17 * 1024 * 1024];
        big.push(b'\n');
        let expected = TranscriptParser::new().feed(valid);
        assert_eq!(expected.len(), 1);

        let mut p = TranscriptParser::new();
        let mut got = Vec::new();
        for chunk in big.chunks(1024 * 1024) {
            got.extend(p.feed(chunk));
        }
        got.extend(p.feed(valid));
        assert_eq!(got, expected);

        // In one feed, too.
        let mut p = TranscriptParser::new();
        assert_eq!(p.feed(&[&big[..], valid].concat()), expected);
    }

    #[test]
    fn oversized_line_frees_its_buffer() {
        let mut p = TranscriptParser::new();
        assert_eq!(p.feed(&vec![b'x'; 10 * 1024 * 1024]), Vec::new());
        let mut rest = vec![b'x'; 8 * 1024 * 1024];
        rest.push(b'\n');
        assert_eq!(p.feed(&rest), Vec::new());
        assert_eq!(p.partial.capacity(), 0);
    }

    #[test]
    fn transcript_skips_sidechain() {
        let mut p = TranscriptParser::new();
        assert_eq!(p.feed(SIDECHAIN), Vec::new());
    }

    #[test]
    fn transcript_names_prefer_custom_title() {
        let mut p = TranscriptParser::new();
        p.feed(NAMES);
        assert_eq!(p.names(), Some("Chosen by the user"));

        let mut p = TranscriptParser::new();
        p.feed(br#"{"type":"ai-title","aiTitle":"Only generated"}"#);
        assert_eq!(p.names(), None, "an unfinished line is not parsed yet");
        p.feed(b"\n");
        assert_eq!(p.names(), Some("Only generated"));
    }

    #[test]
    fn timestamps_parse_by_hand() {
        assert_eq!(parse_timestamp("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(
            parse_timestamp("2000-03-01T00:00:00.123Z"),
            Some(951_868_800_123)
        );
        assert_eq!(
            parse_timestamp("2026-01-02T03:04:06.5Z"),
            Some(1_767_323_046_500)
        );
        assert_eq!(parse_timestamp("2026-02-29T00:00:00Z"), None);
        assert_eq!(parse_timestamp("2026-01-02T03:04:06+01:00"), None);
        assert_eq!(parse_timestamp("2026-01-02 03:04:06Z"), None);
        assert_eq!(parse_timestamp("2026-13-02T03:04:06Z"), None);
        assert_eq!(parse_timestamp(""), None);
    }
}
