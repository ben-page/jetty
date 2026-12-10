//! The contract every [`AgentAdapter`] must meet.
//!
//! This is a test helper: it panics (asserts) on a violation, which is its purpose. It exists
//! under `cfg(test)` and the `conformance` feature, for adapter crates' own tests.

use super::{
    AdapterId, AgentAdapter, AgentInput, AgentIntegration, AgentOutput, DetectContext, Detection,
    MAX_HOOK_PAYLOAD, MonitorContext,
};
use crate::ids::TerminalId;

/// A fixed pseudo-random byte stream (an LCG), so runs are reproducible and need no dependency.
fn garbage_bytes(len: usize) -> Vec<u8> {
    let mut x: u32 = 0x1234_5678;
    (0..len)
        .map(|_| {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (x >> 24) as u8
        })
        .collect()
}

fn assert_no_activity(outs: &[AgentOutput], what: &str) {
    assert!(
        !outs.iter().any(|o| matches!(o, AgentOutput::Activity(_))),
        "adapter emitted Activity from garbage ({what})"
    );
}

fn assert_reads_ask_for_bytes(outs: &[AgentOutput], what: &str) {
    assert!(
        !outs
            .iter()
            .any(|o| matches!(o, AgentOutput::Read { max_bytes: 0, .. })),
        "a Read must ask for at least one byte, naming its cap ({what})"
    );
}

/// Asserts that `a` meets the adapter contract.
///
/// Checks that the id round-trips, an empty context detects `No`, `detect` accepts every one of
/// `samples`, and a monitor survives a fixed stream of garbage inputs without emitting
/// `Activity`, and every `Read` it asks for names a `max_bytes` above zero. An adapter with an
/// [`integration`](AgentAdapter::integration) is also held to the integration's contract.
///
/// # Panics
/// On any contract violation.
pub fn adapter_conformance(a: &dyn AgentAdapter, samples: &[DetectContext]) {
    let id = a.id();
    assert_eq!(AdapterId::new(id.as_str()), Ok(id), "id must round-trip");
    assert_eq!(
        a.detect(&DetectContext::default()),
        Detection::No,
        "empty context must not detect"
    );
    for s in samples {
        let _ = a.detect(s);
        if let Some(p) = &s.foreground {
            let _ = a.identity_file(p);
        }
    }
    let _ = a.process_env();

    for root in a.file_roots() {
        assert!(
            std::path::Path::new(&root).is_absolute(),
            "file_roots must be absolute folders: {root:?}"
        );
    }

    let cx = MonitorContext {
        terminal: TerminalId::from(1),
        cwd: None,
        detection: Detection::ByProfile,
        foreground: None,
    };
    let (mut monitor, initial) = a.monitor(cx);
    assert_no_activity(&initial, "monitor start");
    assert_reads_ask_for_bytes(&initial, "monitor start");

    let all_bytes: Vec<u8> = (0..=255).collect();
    let mut inputs = vec![
        AgentInput::Hook { json: Vec::new() },
        AgentInput::Hook {
            json: garbage_bytes(512),
        },
        AgentInput::Hook {
            json: all_bytes.clone(),
        },
        AgentInput::Hook {
            json: b"{\"a\":".to_vec(),
        },
        AgentInput::Hook {
            json: b"null".to_vec(),
        },
        AgentInput::Tick,
        AgentInput::Foreground(None),
    ];
    for path in ["", "/no/such", "relative", "\u{0}"] {
        let path = || path.to_owned();
        inputs.push(AgentInput::FileRead {
            path: path(),
            bytes: Vec::new(),
        });
        inputs.push(AgentInput::FileRead {
            path: path(),
            bytes: garbage_bytes(2048),
        });
        inputs.push(AgentInput::FileRead {
            path: path(),
            bytes: all_bytes.clone(),
        });
        inputs.push(AgentInput::FileMissing { path: path() });
        inputs.push(AgentInput::FileAppended {
            path: path(),
            bytes: Vec::new(),
        });
        inputs.push(AgentInput::FileAppended {
            path: path(),
            bytes: garbage_bytes(777),
        });
        inputs.push(AgentInput::FileReset { path: path() });
    }
    inputs.push(AgentInput::Tick);
    for input in inputs {
        let what = format!("{input:?}").chars().take(60).collect::<String>();
        let outs = monitor.handle(input);
        assert_no_activity(&outs, &what);
        assert_reads_ask_for_bytes(&outs, &what);
    }

    if let Some(i) = a.integration() {
        integration_conformance(i);
    }
}

/// Asserts that an adapter's integration meets its contract: `global_integration` answers the
/// same on every call, `apply_integration` refuses unparsable bytes, and (while a global
/// integration is offered) accepts an absent file and its own output, and what it returns has the
/// integration (`integration_present`), and `reduce_hook` answers empty, garbage, non-object and
/// largest payloads with nothing or one JSON object on one line.
fn integration_conformance(i: &dyn AgentIntegration) {
    let first = i.global_integration();
    for _ in 0..3 {
        assert_eq!(
            i.global_integration(),
            first,
            "global_integration must answer the same on every call"
        );
    }
    assert!(
        i.apply_integration(Some(b"not json")).is_err(),
        "apply_integration must refuse unparsable input"
    );
    let mut current: Option<Vec<u8>> = None;
    // An adapter with no global integration to offer may refuse to apply it.
    if first.is_some() {
        for _ in 0..2 {
            // Absent, then the integration's own output applied again.
            let applied = i.apply_integration(current.as_deref()).unwrap_or_else(|e| {
                panic!("apply_integration must accept an absent file and its own output: {e}")
            });
            assert!(
                i.integration_present(Some(&applied)),
                "the output of apply_integration must satisfy integration_present"
            );
            current = Some(applied);
        }
    }
    let _ = i.integration_present(None);
    let _ = i.integration_present(Some(b"not json"));

    let mut largest = br#"{"hook_event_name":"Stop","x":""#.to_vec();
    largest.resize(MAX_HOOK_PAYLOAD - 2, b'a');
    largest.extend_from_slice(b"\"}");
    let garbage = garbage_bytes(512);
    let payloads: [&[u8]; 9] = [
        b"",
        &garbage,
        b"not json",
        b"{\"a\":",
        b"[]",
        b"null",
        b"\"s\"",
        b"1",
        &largest,
    ];
    for p in payloads {
        if let Some(event) = i.reduce_hook(p) {
            let what: String = String::from_utf8_lossy(p).chars().take(40).collect();
            assert!(
                is_one_json_object(&event),
                "reduce_hook must return nothing or one JSON object on one line (for {what:?})"
            );
        }
    }
}

/// Deepest nesting [`is_one_json_object`] follows.
const MAX_JSON_DEPTH: usize = 128;

/// Whether `b` is exactly one JSON object (RFC 8259), UTF-8, with no line break: what a hook
/// line can carry.
fn is_one_json_object(b: &[u8]) -> bool {
    if b.contains(&b'\n') || b.contains(&b'\r') || std::str::from_utf8(b).is_err() {
        return false;
    }
    let mut p = Json { b, i: 0 };
    p.ws();
    if p.peek() != Some(b'{') || !p.value(0) {
        return false;
    }
    p.ws();
    p.i == b.len()
}

/// A JSON validator over bytes: each method consumes one production and says whether it held.
struct Json<'a> {
    b: &'a [u8],
    i: usize,
}

impl Json<'_> {
    fn peek(&self) -> Option<u8> {
        self.b.get(self.i).copied()
    }

    fn eat(&mut self, c: u8) -> bool {
        let hit = self.peek() == Some(c);
        if hit {
            self.i += 1;
        }
        hit
    }

    fn ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.i += 1;
        }
    }

    fn literal(&mut self, s: &[u8]) -> bool {
        let hit = self.b[self.i..].starts_with(s);
        if hit {
            self.i += s.len();
        }
        hit
    }

    fn value(&mut self, depth: usize) -> bool {
        if depth > MAX_JSON_DEPTH {
            return false;
        }
        self.ws();
        match self.peek() {
            Some(b'{') => self.seq(b'}', depth, |p, d| {
                p.string()
                    && {
                        p.ws();
                        p.eat(b':')
                    }
                    && p.value(d)
            }),
            Some(b'[') => self.seq(b']', depth, Self::value),
            Some(b'"') => self.string(),
            Some(b't') => self.literal(b"true"),
            Some(b'f') => self.literal(b"false"),
            Some(b'n') => self.literal(b"null"),
            _ => self.number(),
        }
    }

    /// `open close`, or `open item (, item)* close`; `open` is the byte at the cursor.
    fn seq(&mut self, close: u8, depth: usize, item: fn(&mut Self, usize) -> bool) -> bool {
        self.i += 1;
        self.ws();
        if self.eat(close) {
            return true;
        }
        loop {
            self.ws();
            if !item(self, depth + 1) {
                return false;
            }
            self.ws();
            if self.eat(close) {
                return true;
            }
            if !self.eat(b',') {
                return false;
            }
        }
    }

    fn string(&mut self) -> bool {
        if !self.eat(b'"') {
            return false;
        }
        while let Some(c) = self.peek() {
            self.i += 1;
            match c {
                b'"' => return true,
                b'\\' => match self.peek() {
                    Some(b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't') => self.i += 1,
                    Some(b'u') => {
                        let hex = self.b.get(self.i + 1..self.i + 5);
                        if !hex.is_some_and(|h| h.iter().all(u8::is_ascii_hexdigit)) {
                            return false;
                        }
                        self.i += 5;
                    }
                    _ => return false,
                },
                0..=0x1f => return false,
                _ => {}
            }
        }
        false
    }

    fn digits(&mut self) -> bool {
        let start = self.i;
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.i += 1;
        }
        self.i > start
    }

    fn number(&mut self) -> bool {
        self.eat(b'-');
        if !self.eat(b'0') && !self.digits() {
            return false;
        }
        if self.eat(b'.') && !self.digits() {
            return false;
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.i += 1;
            if !self.eat(b'+') {
                self.eat(b'-');
            }
            if !self.digits() {
                return false;
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;
    use crate::agent::{AgentMonitor, GlobalIntegration, IntegrationError};

    struct Quiet;
    struct QuietMonitor;

    impl AgentMonitor for QuietMonitor {
        fn handle(&mut self, _: AgentInput) -> Vec<AgentOutput> {
            Vec::new()
        }
    }

    impl AgentAdapter for Quiet {
        fn id(&self) -> AdapterId {
            AdapterId::generic()
        }
        fn display_name(&self) -> String {
            "Quiet".into()
        }
        fn detect(&self, cx: &DetectContext) -> Detection {
            if cx.profile_adapter.is_some() {
                Detection::ByProfile
            } else {
                Detection::No
            }
        }
        fn monitor(&self, _: MonitorContext) -> (Box<dyn AgentMonitor>, Vec<AgentOutput>) {
            (Box::new(QuietMonitor), Vec::new())
        }
    }

    #[test]
    fn trivial_adapter_conforms() {
        let sample = DetectContext {
            profile_adapter: Some(AdapterId::generic()),
            ..DetectContext::default()
        };
        adapter_conformance(&Quiet, &[sample]);
    }

    /// The word the fake integration adds to a file of one word per line: present when a line is
    /// it. A line holding a space is unparsable.
    const MARK: &[u8] = b"jetty";

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Flaw {
        /// None: a correct adapter with an integration.
        No,
        AcceptsGarbageIntegration,
        DetectsEmptyContext,
        ChattyMonitor,
        /// `global_integration` names another file on each call.
        UnsteadyIntegration,
        /// `apply_integration` returns contents `integration_present` does not accept.
        AppliesWithoutPresence,
        /// `apply_integration` always fails, though a global integration is offered.
        AppliesNothing,
        /// `reduce_hook` returns its input as is, which need not be one JSON object.
        ReducesToNonObject,
        /// `file_roots` names a relative folder.
        RelativeRoot,
        /// The monitor starts by reading with a cap of zero.
        ZeroCapRead,
    }

    struct Flawed {
        flaw: Flaw,
        calls: AtomicU32,
    }

    fn flawed(flaw: Flaw) -> Flawed {
        Flawed {
            flaw,
            calls: AtomicU32::new(0),
        }
    }

    struct ChattyMonitor;

    impl AgentMonitor for ChattyMonitor {
        fn handle(&mut self, _: AgentInput) -> Vec<AgentOutput> {
            vec![AgentOutput::Activity(
                crate::agent::ActivityEvent::CommandStarted {
                    key: crate::agent::ActivityKey::new("k").unwrap(),
                    command: "x".into(),
                    at_unix_ms: None,
                },
            )]
        }
    }

    impl AgentAdapter for Flawed {
        fn id(&self) -> AdapterId {
            AdapterId::generic()
        }
        fn display_name(&self) -> String {
            String::new()
        }
        fn detect(&self, _: &DetectContext) -> Detection {
            if self.flaw == Flaw::DetectsEmptyContext {
                Detection::ByProfile
            } else {
                Detection::No
            }
        }
        fn monitor(&self, _: MonitorContext) -> (Box<dyn AgentMonitor>, Vec<AgentOutput>) {
            if self.flaw == Flaw::ChattyMonitor {
                (Box::new(ChattyMonitor), Vec::new())
            } else if self.flaw == Flaw::ZeroCapRead {
                let read = AgentOutput::Read {
                    path: "/state/projects/a".into(),
                    max_bytes: 0,
                };
                (Box::new(QuietMonitor), vec![read])
            } else {
                (Box::new(QuietMonitor), Vec::new())
            }
        }
        fn integration(&self) -> Option<&dyn AgentIntegration> {
            Some(self)
        }
        fn file_roots(&self) -> Vec<String> {
            let root = if self.flaw == Flaw::RelativeRoot {
                "state/projects"
            } else {
                "/state/projects"
            };
            vec![root.into()]
        }
    }

    impl AgentIntegration for Flawed {
        fn global_integration(&self) -> Option<GlobalIntegration> {
            let n = if self.flaw == Flaw::UnsteadyIntegration {
                self.calls.fetch_add(1, Ordering::Relaxed)
            } else {
                0
            };
            Some(GlobalIntegration {
                path: format!("/no/such/settings-{n}"),
                addition: "jetty".into(),
            })
        }
        fn integration_present(&self, current: Option<&[u8]>) -> bool {
            current.is_some_and(|c| c.split(|&b| b == b'\n').any(|line| line == MARK))
        }
        fn apply_integration(&self, current: Option<&[u8]>) -> Result<Vec<u8>, IntegrationError> {
            if self.flaw == Flaw::AppliesNothing {
                return Err(IntegrationError::Unparsable("never applies".into()));
            }
            let current = current.unwrap_or_default();
            if self.flaw != Flaw::AcceptsGarbageIntegration && current.contains(&b' ') {
                return Err(IntegrationError::Unparsable("not one word per line".into()));
            }
            if self.flaw == Flaw::AppliesWithoutPresence || self.integration_present(Some(current))
            {
                return Ok(current.to_vec());
            }
            let mut out = current.to_vec();
            out.extend_from_slice(MARK);
            out.push(b'\n');
            Ok(out)
        }
        fn reduce_hook(&self, payload: &[u8]) -> Option<Vec<u8>> {
            if self.flaw == Flaw::ReducesToNonObject {
                return Some(payload.to_vec());
            }
            (!payload.is_empty()).then(|| format!("{{\"len\":{}}}", payload.len()).into_bytes())
        }
    }

    #[test]
    fn adapter_with_an_integration_conforms() {
        adapter_conformance(&flawed(Flaw::No), &[]);
    }

    #[test]
    #[should_panic(expected = "refuse unparsable")]
    fn accepting_garbage_integration_fails_conformance() {
        adapter_conformance(&flawed(Flaw::AcceptsGarbageIntegration), &[]);
    }

    #[test]
    #[should_panic(expected = "must not detect")]
    fn detecting_an_empty_context_fails_conformance() {
        adapter_conformance(&flawed(Flaw::DetectsEmptyContext), &[]);
    }

    #[test]
    #[should_panic(expected = "Activity from garbage")]
    fn activity_from_garbage_fails_conformance() {
        adapter_conformance(&flawed(Flaw::ChattyMonitor), &[]);
    }

    #[test]
    #[should_panic(expected = "same on every call")]
    fn an_unsteady_global_integration_fails_conformance() {
        adapter_conformance(&flawed(Flaw::UnsteadyIntegration), &[]);
    }

    #[test]
    #[should_panic(expected = "integration_present")]
    fn applying_without_presence_fails_conformance() {
        adapter_conformance(&flawed(Flaw::AppliesWithoutPresence), &[]);
    }

    #[test]
    #[should_panic(expected = "must accept an absent file")]
    fn an_apply_that_always_fails_fails_conformance() {
        adapter_conformance(&flawed(Flaw::AppliesNothing), &[]);
    }

    #[test]
    #[should_panic(expected = "one JSON object")]
    fn reducing_a_hook_to_a_non_object_fails_conformance() {
        adapter_conformance(&flawed(Flaw::ReducesToNonObject), &[]);
    }

    #[test]
    #[should_panic(expected = "file_roots must be absolute")]
    fn a_relative_file_root_fails_conformance() {
        adapter_conformance(&flawed(Flaw::RelativeRoot), &[]);
    }

    #[test]
    #[should_panic(expected = "at least one byte")]
    fn a_read_with_no_cap_fails_conformance() {
        adapter_conformance(&flawed(Flaw::ZeroCapRead), &[]);
    }

    #[test]
    fn the_object_check_accepts_exactly_one_json_object_on_one_line() {
        for good in [
            &b"{}"[..],
            b" { } ",
            br#"{"a":[1,-2.5e3,0,true,false,null,{"b":"\u00e9\n\""}],"c":"\u00e9"}"#,
            "{\"\u{e9}\":1E+2}".as_bytes(),
        ] {
            assert!(
                is_one_json_object(good),
                "{}",
                String::from_utf8_lossy(good)
            );
        }
        for bad in [
            &b""[..],
            b"[]",
            b"null",
            b"\"s\"",
            b"1",
            b"{",
            b"{} {}",
            b"{}x",
            br#"{"a":}"#,
            br#"{"a":1,}"#,
            br#"{"a" 1}"#,
            br"{a:1}",
            br#"{"a":01}"#,
            br#"{"a":-}"#,
            br#"{"a":1.}"#,
            br#"{"a":"\x"}"#,
            br#"{"a":"\u12"}"#,
            b"{\"a\":\"\x01\"}",
            b"{\"a\":\"\xff\"}",
            b"{\n}",
            b"{\"a\":\"b\"}\r",
        ] {
            assert!(!is_one_json_object(bad), "{}", String::from_utf8_lossy(bad));
        }
        let deep = format!("{{\"a\":{}{}}}", "[".repeat(1000), "]".repeat(1000));
        assert!(!is_one_json_object(deep.as_bytes()), "nesting is bounded");
    }
}
