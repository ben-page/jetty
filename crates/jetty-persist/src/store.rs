//! The JSON-backed [`SessionStore`] for Recently closed.

use jetty_core::{
    AdapterId, AgentSessionId, AgentSessionRef, SessionId, SessionRecord, SessionStore, StoreError,
};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::atomic::{io_err, quarantine, remove_stale_temps, write_atomic};

/// Stores Recently closed records in `<dir>/recently-closed.json`.
pub struct JsonSessionStore {
    path: PathBuf,
}

impl JsonSessionStore {
    /// A store keeping its file in `dir`.
    #[must_use]
    pub fn new(dir: &Path) -> Self {
        Self {
            path: dir.join(FILE_NAME),
        }
    }
}

const FILE_NAME: &str = "recently-closed.json";
const VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
struct FileDto {
    version: u32,
    items: Vec<RecordDto>,
}

#[derive(Serialize, Deserialize)]
struct RecordDto {
    id: u64,
    cwd: Option<String>,
    title: String,
    closed_at_unix: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    agent: Option<AgentSessionDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    profile: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct AgentSessionDto {
    adapter: String,
    session: String,
}

impl From<&AgentSessionRef> for AgentSessionDto {
    fn from(a: &AgentSessionRef) -> Self {
        Self {
            adapter: a.adapter.as_str().to_owned(),
            session: a.session.as_str().to_owned(),
        }
    }
}

impl AgentSessionDto {
    /// The agent session, if core accepts both ids.
    fn into_core(self) -> Option<AgentSessionRef> {
        Some(AgentSessionRef {
            adapter: AdapterId::new(&self.adapter).ok()?,
            session: AgentSessionId::new(&self.session).ok()?,
        })
    }
}

impl From<&SessionRecord> for RecordDto {
    fn from(r: &SessionRecord) -> Self {
        Self {
            id: r.id.get(),
            cwd: r.cwd.clone(),
            title: r.title.clone(),
            closed_at_unix: r.closed_at_unix,
            last_command: r.last_command.clone(),
            agent: r.agent.as_ref().map(AgentSessionDto::from),
            profile: r.profile.clone(),
        }
    }
}

/// Most characters a stored session's profile name may have: the wire's
/// `MAX_TITLE` in `jetty-protocol`, which this crate does not depend on (a
/// `jetty-server` test pins the two equal).
pub const MAX_PROFILE_NAME: usize = 256;

/// Whether the wire accepts `name` as a session's profile: at most
/// [`MAX_PROFILE_NAME`] characters and no NUL.
fn is_valid_profile_name(name: &str) -> bool {
    name.chars().count() <= MAX_PROFILE_NAME && !name.contains('\0')
}

/// A loaded record. A `last_command` core would not have kept (too long, or
/// holding control characters) is dropped: it would fail every client's
/// `ClosedSessions` validation, and the session is still worth reopening.
/// An agent session whose ids core rejects, or a profile name the wire would
/// refuse, is dropped the same way.
impl From<RecordDto> for SessionRecord {
    fn from(r: RecordDto) -> Self {
        Self {
            id: SessionId::from(r.id),
            cwd: r.cwd,
            title: r.title,
            closed_at_unix: r.closed_at_unix,
            last_command: r
                .last_command
                .filter(|c| jetty_core::is_valid_command_text(c)),
            agent: r.agent.and_then(AgentSessionDto::into_core),
            profile: r.profile.filter(|p| is_valid_profile_name(p)),
        }
    }
}

impl SessionStore for JsonSessionStore {
    fn load(&self) -> Result<Vec<SessionRecord>, StoreError> {
        remove_stale_temps(&self.path, SystemTime::now());
        let bytes = match fs::read(&self.path) {
            Ok(b) => b,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(io_err("read", &self.path, &e)),
        };
        match serde_json::from_slice::<FileDto>(&bytes) {
            Ok(f) if f.version == VERSION => {
                Ok(f.items.into_iter().map(SessionRecord::from).collect())
            }
            Ok(f) => Err(quarantine(
                &self.path,
                &format!("unknown version {}", f.version),
            )),
            Err(e) => Err(quarantine(&self.path, &format!("parse error: {e}"))),
        }
    }

    fn save(&self, items: &[SessionRecord]) -> Result<(), StoreError> {
        let dir = self.path.parent().unwrap_or(Path::new("."));
        jetty_platform::create_private_dir_all(dir).map_err(|e| io_err("create", dir, &e))?;
        let dto = FileDto {
            version: VERSION,
            items: items.iter().map(RecordDto::from).collect(),
        };
        let json = serde_json::to_vec_pretty(&dto).map_err(|e| StoreError::Io {
            action: "encode",
            path: self.path.display().to_string(),
            source: Box::new(e),
        })?;
        write_atomic(&self.path, &json).map_err(|e| io_err("write", &self.path, &e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jetty_core::SessionId;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    fn rec(n: u64) -> SessionRecord {
        SessionRecord {
            id: SessionId::from(n),
            cwd: if n.is_multiple_of(2) {
                Some(format!("/w/{n}"))
            } else {
                None
            },
            title: format!("title {n}"),
            closed_at_unix: 1_000 + n,
            last_command: None,
            agent: None,
            profile: None,
        }
    }

    #[test]
    fn last_command_round_trips_and_old_files_load() {
        let dir = tempfile::tempdir().unwrap();
        let store = JsonSessionStore::new(dir.path());
        let mut r = rec(1);
        r.last_command = Some("ssh host".into());
        store.save(std::slice::from_ref(&r)).unwrap();
        assert_eq!(store.load().unwrap(), vec![r]);

        fs::write(
            dir.path().join("recently-closed.json"),
            r#"{"version":1,"items":[{"id":4,"cwd":null,"title":"t","closed_at_unix":9}]}"#,
        )
        .unwrap();
        assert_eq!(store.load().unwrap()[0].last_command, None);
    }

    #[test]
    fn store_reads_a_file_without_profile() {
        let dir = tempfile::tempdir().unwrap();
        let store = JsonSessionStore::new(dir.path());
        let mut r = rec(1);
        r.profile = Some("Claude Code here".into());
        store.save(std::slice::from_ref(&r)).unwrap();
        assert_eq!(store.load().unwrap(), vec![r]);

        fs::write(
            dir.path().join("recently-closed.json"),
            r#"{"version":1,"items":[{"id":4,"cwd":null,"title":"t","closed_at_unix":9}]}"#,
        )
        .unwrap();
        assert_eq!(store.load().unwrap()[0].profile, None);
    }

    #[test]
    fn an_invalid_profile_name_is_dropped_on_load_keeping_the_record() {
        let dir = tempfile::tempdir().unwrap();
        let store = JsonSessionStore::new(dir.path());
        let mut items = vec![rec(1), rec(2), rec(3), rec(4)];
        items[0].profile = Some("p".repeat(257));
        items[1].profile = Some("a\0b".into());
        items[2].profile = Some("p".repeat(256));
        store.save(&items).unwrap();
        let loaded = store.load().unwrap();
        assert_eq!(loaded.len(), 4);
        assert_eq!(loaded[0].profile, None, "over the cap");
        assert_eq!(loaded[1].profile, None, "NUL");
        assert_eq!(loaded[2].profile.as_deref(), Some("p".repeat(256).as_str()));
    }

    #[test]
    fn store_reads_v1_file_without_agent_field() {
        use jetty_core::{AdapterId, AgentSessionId, AgentSessionRef};

        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("recently-closed.json");
        fs::write(
            &file,
            r#"{"version":1,"items":[{"id":4,"cwd":null,"title":"t","closed_at_unix":9}]}"#,
        )
        .unwrap();
        let store = JsonSessionStore::new(dir.path());
        assert_eq!(store.load().unwrap()[0].agent, None);

        // Written only when known, and read back.
        let mut with = rec(1);
        with.agent = Some(AgentSessionRef {
            adapter: AdapterId::new("claude-code").expect("adapter id"),
            session: AgentSessionId::new("s-1").unwrap(),
        });
        store.save(&[with.clone(), rec(2)]).unwrap();
        let text = fs::read_to_string(&file).unwrap();
        assert_eq!(text.matches("\"agent\"").count(), 1, "{text}");
        assert_eq!(store.load().unwrap(), vec![with, rec(2)]);

        // An id core would reject drops the agent session, not the record.
        fs::write(
            &file,
            r#"{"version":1,"items":[{"id":4,"cwd":null,"title":"t","closed_at_unix":9,
               "agent":{"adapter":"Not Valid","session":"s-1"}}]}"#,
        )
        .unwrap();
        let loaded = store.load().unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].agent, None);
    }

    #[test]
    fn a_last_command_core_would_not_keep_is_dropped_on_load() {
        let dir = tempfile::tempdir().unwrap();
        let store = JsonSessionStore::new(dir.path());
        let long = "a".repeat(jetty_core::MAX_COMMAND_LEN + 1);
        let mut items = vec![rec(1), rec(2), rec(3)];
        items[0].last_command = Some(long);
        items[1].last_command = Some("rm\u{1b}[2J".into());
        items[2].last_command = Some("make test".into());
        store.save(&items).unwrap();
        let loaded = store.load().expect("a bad command does not fail the load");
        assert_eq!(loaded.len(), 3, "the sessions are kept");
        assert!(loaded[0].last_command.is_none(), "over MAX_COMMAND_LEN");
        assert!(
            loaded[1].last_command.is_none(),
            "holds a control character"
        );
        assert_eq!(loaded[2].last_command.as_deref(), Some("make test"));
    }

    #[test]
    fn store_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let store = JsonSessionStore::new(dir.path());
        let items = vec![rec(3), rec(2), rec(1)];
        store.save(&items).unwrap();
        assert_eq!(store.load().unwrap(), items);
        let mode = fs::metadata(dir.path().join("recently-closed.json"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn store_creates_missing_state_dir() {
        let dir = tempfile::tempdir().unwrap();
        let sub = dir.path().join("a/b");
        let store = JsonSessionStore::new(&sub);
        store.save(&[rec(1)]).unwrap();
        assert_eq!(store.load().unwrap(), vec![rec(1)]);
        assert_eq!(
            fs::metadata(&sub).unwrap().permissions().mode() & 0o777,
            0o700
        );
    }

    #[test]
    fn store_missing_file_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(JsonSessionStore::new(dir.path()).load().unwrap(), vec![]);
    }

    fn corrupt_case(content: &str) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("recently-closed.json");
        fs::write(&file, content).unwrap();
        let store = JsonSessionStore::new(dir.path());
        assert!(matches!(store.load(), Err(StoreError::Corrupt(_))));
        assert!(!file.exists());
        let kept: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|n| n.starts_with("recently-closed.json.corrupt-"))
            .collect();
        assert_eq!(kept.len(), 1);
        let preserved = fs::read_to_string(dir.path().join(&kept[0])).unwrap();
        assert_eq!(preserved, content);
        // Next load starts clean.
        assert_eq!(store.load().unwrap(), vec![]);
    }

    #[test]
    fn store_corrupt_file_reports_corrupt_and_is_preserved() {
        corrupt_case("{ not json");
        corrupt_case(r#"{"version": 2, "items": []}"#);
    }

    #[test]
    fn store_write_is_atomic() {
        let dir = tempfile::tempdir().unwrap();
        let store = JsonSessionStore::new(dir.path());
        store.save(&[rec(1)]).unwrap();
        store.save(&[rec(2), rec(1)]).unwrap();
        let names: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(names, vec!["recently-closed.json".to_owned()]);
        let v: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(dir.path().join("recently-closed.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(v["version"], 1);
        assert_eq!(v["items"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn load_removes_stale_temp_files() {
        let dir = tempfile::tempdir().unwrap();
        let store = JsonSessionStore::new(dir.path());
        let stale = store.path.with_file_name("recently-closed.json.1.0.tmp");
        let file = fs::File::create(&stale).unwrap();
        file.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(3600))
            .unwrap();
        drop(file);
        store.load().unwrap();
        assert!(!stale.exists());
    }
}
