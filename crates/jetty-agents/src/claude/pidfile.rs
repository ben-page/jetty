//! Claude Code's undocumented `sessions/<pid>.json`, read tolerantly.

use jetty_core::AgentSessionId;
use serde_json::Value;

/// What a pidfile says about one running claude.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Pidfile {
    /// `sessionId`, if valid.
    pub session_id: Option<AgentSessionId>,
    /// `cwd`, the folder claude started in.
    pub cwd: Option<String>,
    /// `name`, the session's display name, if not empty.
    pub name: Option<String>,
}

/// `procStart`: `/proc/<pid>/stat` field 22 of the claude that wrote the file, which Claude
/// writes as a decimal string (a number is taken too).
fn proc_start(v: &Value) -> Option<u64> {
    let s = v.get("procStart")?;
    s.as_u64().or_else(|| s.as_str()?.parse().ok())
}

/// Whether pidfile `bytes` was written by the process `pid` that started at `start_ticks`: both
/// its `pid` and its `procStart` are present and match, so a pid the kernel reused never does.
pub(crate) fn confirms(bytes: &[u8], pid: u32, start_ticks: u64) -> bool {
    let Ok(v) = serde_json::from_slice::<Value>(bytes) else {
        return false;
    };
    v.get("pid").and_then(Value::as_u64) == Some(u64::from(pid))
        && proc_start(&v) == Some(start_ticks)
}

/// Parses a pidfile written for `pid` started at `start_ticks`; `None` if it is not a JSON
/// object, names another pid, or names another start (a reused pid's leftover file).
pub(crate) fn parse_pidfile(bytes: &[u8], pid: u32, start_ticks: u64) -> Option<Pidfile> {
    let v: Value = serde_json::from_slice(bytes).ok()?;
    if !v.is_object() {
        return None;
    }
    if let Some(p) = v.get("pid").and_then(Value::as_u64)
        && p != u64::from(pid)
    {
        return None;
    }
    if proc_start(&v).is_some_and(|s| s != start_ticks) {
        return None;
    }
    let text = |k: &str| v.get(k).and_then(Value::as_str);
    Some(Pidfile {
        session_id: text("sessionId").and_then(|s| AgentSessionId::new(s).ok()),
        cwd: text("cwd").map(str::to_owned),
        name: text("name").filter(|n| !n.is_empty()).map(str::to_owned),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pidfile_parses_tolerantly() {
        let p = parse_pidfile(
            br#"{"pid":42,"sessionId":"abc-1","cwd":"/w","name":"fix it","nameSource":"user","status":"busy","procStart":"1","extra":[1]}"#,
            42,
            1,
        )
        .unwrap();
        assert_eq!(p.session_id, Some(AgentSessionId::new("abc-1").unwrap()));
        assert_eq!(p.cwd.as_deref(), Some("/w"));
        assert_eq!(p.name.as_deref(), Some("fix it"));

        let p = parse_pidfile(br#"{"sessionId":"abc-1","name":""}"#, 42, 1).unwrap();
        assert_eq!(p.name, None, "an empty name is no name");
        assert_eq!(p.cwd, None);

        let p = parse_pidfile(br#"{"sessionId":"bad\nid","name":7}"#, 42, 1).unwrap();
        assert_eq!(p, Pidfile::default());

        assert_eq!(
            parse_pidfile(br#"{"pid":43,"sessionId":"abc"}"#, 42, 1),
            None
        );
        assert_eq!(parse_pidfile(b"[]", 42, 1), None);
        assert_eq!(parse_pidfile(b"\xff", 42, 1), None);
        // A file left by an earlier process with the same pid.
        assert_eq!(
            parse_pidfile(br#"{"pid":42,"procStart":"9","sessionId":"abc"}"#, 42, 1),
            None
        );
    }

    /// The shape Claude Code 2.1 writes (fields checked against a real install).
    #[test]
    fn a_pidfile_confirms_its_process_by_pid_and_start() {
        let real = br#"{"pid":3285982,"sessionId":"7c1e","cwd":"/w","startedAt":1796876492782,"procStart":"3129187","version":"2.1.341","kind":"interactive","pidDomain":"linux:0986:pid:[4026531836]"}"#;
        assert!(confirms(real, 3_285_982, 3_129_187));
        // A reused pid: the start differs.
        assert!(!confirms(real, 3_285_982, 3_129_188));
        assert!(!confirms(real, 3_285_983, 3_129_187));
        // A number is taken too; a missing start or pid confirms nothing.
        assert!(confirms(br#"{"pid":5,"procStart":7}"#, 5, 7));
        assert!(!confirms(br#"{"pid":5}"#, 5, 7));
        assert!(!confirms(br#"{"procStart":"7"}"#, 5, 7));
        assert!(!confirms(br#"{"pid":5,"procStart":"x7"}"#, 5, 7));
        assert!(!confirms(b"not json", 5, 7));
    }
}
