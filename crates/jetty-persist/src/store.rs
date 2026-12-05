//! The JSON-backed [`SessionStore`] for Recently closed.

use jetty_core::{SessionId, SessionRecord, SessionStore, StoreError};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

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
}

impl From<&SessionRecord> for RecordDto {
    fn from(r: &SessionRecord) -> Self {
        Self {
            id: r.id.get(),
            cwd: r.cwd.clone(),
            title: r.title.clone(),
            closed_at_unix: r.closed_at_unix,
        }
    }
}

impl From<RecordDto> for SessionRecord {
    fn from(r: RecordDto) -> Self {
        Self {
            id: SessionId::from(r.id),
            cwd: r.cwd,
            title: r.title,
            closed_at_unix: r.closed_at_unix,
        }
    }
}

fn io_err(context: &str, path: &Path, e: &io::Error) -> StoreError {
    StoreError::Io(format!("{context} {}: {e}", path.display()))
}

impl JsonSessionStore {
    /// Moves an unreadable file aside so it is never silently lost.
    fn quarantine(&self, why: &str) -> StoreError {
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let mut name = self.path.as_os_str().to_owned();
        name.push(format!(".corrupt-{ts}"));
        let aside = PathBuf::from(name);
        match fs::rename(&self.path, &aside) {
            Ok(()) => StoreError::Corrupt(format!("{why}; moved to {}", aside.display())),
            Err(e) => StoreError::Corrupt(format!(
                "{why}; also failed to move {} aside: {e}",
                self.path.display()
            )),
        }
    }
}

impl SessionStore for JsonSessionStore {
    fn load(&self) -> Result<Vec<SessionRecord>, StoreError> {
        let bytes = match fs::read(&self.path) {
            Ok(b) => b,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(io_err("read", &self.path, &e)),
        };
        match serde_json::from_slice::<FileDto>(&bytes) {
            Ok(f) if f.version == VERSION => {
                Ok(f.items.into_iter().map(SessionRecord::from).collect())
            }
            Ok(f) => Err(self.quarantine(&format!("unknown version {}", f.version))),
            Err(e) => Err(self.quarantine(&format!("parse error: {e}"))),
        }
    }

    fn save(&self, items: &[SessionRecord]) -> Result<(), StoreError> {
        let dir = self.path.parent().unwrap_or(Path::new("."));
        jetty_platform::create_private_dir_all(dir).map_err(|e| io_err("create", dir, &e))?;
        let dto = FileDto {
            version: VERSION,
            items: items.iter().map(RecordDto::from).collect(),
        };
        let json =
            serde_json::to_vec_pretty(&dto).map_err(|e| StoreError::Io(format!("encode: {e}")))?;
        let mut tmp = self.path.as_os_str().to_owned();
        tmp.push(".tmp");
        let tmp = PathBuf::from(tmp);
        let write = || -> io::Result<()> {
            let mut f = jetty_platform::create_private_file(&tmp)?;
            f.write_all(&json)?;
            f.sync_all()?;
            fs::rename(&tmp, &self.path)
        };
        write().map_err(|e| {
            let _ = fs::remove_file(&tmp);
            io_err("write", &self.path, &e)
        })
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
        }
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
}
