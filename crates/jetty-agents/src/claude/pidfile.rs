//! Claude Code's undocumented `sessions/<pid>.json` (D8), read tolerantly.

use jetty_core::agent::AgentSessionId;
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

/// Parses a pidfile written for `pid`; `None` if it is not a JSON object or names another pid.
pub(crate) fn parse_pidfile(bytes: &[u8], pid: u32) -> Option<Pidfile> {
    let v: Value = serde_json::from_slice(bytes).ok()?;
    if !v.is_object() {
        return None;
    }
    if let Some(p) = v.get("pid").and_then(Value::as_u64)
        && p != u64::from(pid)
    {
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
        )
        .unwrap();
        assert_eq!(p.session_id, Some(AgentSessionId::new("abc-1").unwrap()));
        assert_eq!(p.cwd.as_deref(), Some("/w"));
        assert_eq!(p.name.as_deref(), Some("fix it"));

        let p = parse_pidfile(br#"{"sessionId":"abc-1","name":""}"#, 42).unwrap();
        assert_eq!(p.name, None, "an empty name is no name");
        assert_eq!(p.cwd, None);

        let p = parse_pidfile(br#"{"sessionId":"bad\nid","name":7}"#, 42).unwrap();
        assert_eq!(p, Pidfile::default());

        assert_eq!(parse_pidfile(br#"{"pid":43,"sessionId":"abc"}"#, 42), None);
        assert_eq!(parse_pidfile(b"[]", 42), None);
        assert_eq!(parse_pidfile(b"\xff", 42), None);
    }
}
