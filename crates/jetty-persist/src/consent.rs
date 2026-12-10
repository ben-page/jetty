//! The JSON-backed [`ConsentStore`].

use crate::atomic::{io_err, quarantine, write_atomic};
use jetty_core::agent::AdapterId;
use jetty_core::{ConsentState, ConsentStore, StoreError};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

const FILE_NAME: &str = "agent-consent.json";
const VERSION: u32 = 1;

/// Stores the user's answers about agents' global integrations in `<dir>/agent-consent.json`
/// (`{"version":1,"items":[{"adapter":"claude-code","state":"never"}]}`). A missing file loads
/// empty; an unreadable one is moved aside and reported as [`StoreError::Corrupt`].
pub struct JsonConsentStore {
    path: PathBuf,
}

impl JsonConsentStore {
    /// A store keeping its file in `dir`.
    #[must_use]
    pub fn new(dir: &Path) -> Self {
        Self {
            path: dir.join(FILE_NAME),
        }
    }
}

#[derive(Serialize, Deserialize)]
struct FileDto {
    version: u32,
    items: Vec<ItemDto>,
}

#[derive(Serialize, Deserialize)]
struct ItemDto {
    adapter: String,
    state: StateDto,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum StateDto {
    Added,
    Never,
}

impl From<ConsentState> for StateDto {
    fn from(s: ConsentState) -> Self {
        match s {
            ConsentState::Added => Self::Added,
            ConsentState::Never => Self::Never,
        }
    }
}

impl From<StateDto> for ConsentState {
    fn from(s: StateDto) -> Self {
        match s {
            StateDto::Added => Self::Added,
            StateDto::Never => Self::Never,
        }
    }
}

impl ConsentStore for JsonConsentStore {
    fn load(&self) -> Result<Vec<(AdapterId, ConsentState)>, StoreError> {
        let bytes = match fs::read(&self.path) {
            Ok(b) => b,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(io_err("read", &self.path, &e)),
        };
        let file = match serde_json::from_slice::<FileDto>(&bytes) {
            Ok(f) if f.version == VERSION => f,
            Ok(f) => {
                return Err(quarantine(
                    &self.path,
                    &format!("unknown version {}", f.version),
                ));
            }
            Err(e) => return Err(quarantine(&self.path, &format!("parse error: {e}"))),
        };
        file.items
            .into_iter()
            .map(|i| AdapterId::new(&i.adapter).map(|id| (id, i.state.into())))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| quarantine(&self.path, &e.to_string()))
    }

    fn save(&self, items: &[(AdapterId, ConsentState)]) -> Result<(), StoreError> {
        let dir = self.path.parent().unwrap_or(Path::new("."));
        jetty_platform::create_private_dir_all(dir).map_err(|e| io_err("create", dir, &e))?;
        let dto = FileDto {
            version: VERSION,
            items: items
                .iter()
                .map(|(adapter, state)| ItemDto {
                    adapter: adapter.as_str().to_owned(),
                    state: (*state).into(),
                })
                .collect(),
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
    use jetty_core::agent::AdapterId;
    use jetty_core::{ConsentState, ConsentStore, StoreError};
    use std::fs;

    #[test]
    fn consent_store_round_trips_and_quarantines_corrupt() {
        let dir = tempfile::tempdir().unwrap();
        let store = JsonConsentStore::new(dir.path());
        assert_eq!(store.load().unwrap(), Vec::new(), "missing loads empty");

        let items = vec![
            (
                AdapterId::new("claude-code").expect("adapter id"),
                ConsentState::Never,
            ),
            (AdapterId::new("codex").unwrap(), ConsentState::Added),
        ];
        store.save(&items).unwrap();
        assert_eq!(store.load().unwrap(), items);
        let file = dir.path().join("agent-consent.json");
        let v: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        assert_eq!(
            v,
            serde_json::json!({"version": 1, "items": [
                {"adapter": "claude-code", "state": "never"},
                {"adapter": "codex", "state": "added"},
            ]})
        );

        for content in [
            "{ not json",
            r#"{"version": 2, "items": []}"#,
            r#"{"version": 1, "items": [{"adapter": "Bad Id", "state": "never"}]}"#,
            r#"{"version": 1, "items": [{"adapter": "claude-code", "state": "maybe"}]}"#,
        ] {
            fs::write(&file, content).unwrap();
            assert!(
                matches!(store.load(), Err(StoreError::Corrupt(_))),
                "{content}"
            );
            assert!(!file.exists(), "{content}");
            let kept: Vec<_> = fs::read_dir(dir.path())
                .unwrap()
                .map(|e| e.unwrap().path())
                .filter(|p| {
                    p.file_name()
                        .unwrap()
                        .to_string_lossy()
                        .starts_with("agent-consent.json.corrupt-")
                })
                .collect();
            assert_eq!(kept.len(), 1, "{content}");
            assert_eq!(fs::read_to_string(&kept[0]).unwrap(), content);
            fs::remove_file(&kept[0]).unwrap();
            assert_eq!(store.load().unwrap(), Vec::new());
        }
    }
}
