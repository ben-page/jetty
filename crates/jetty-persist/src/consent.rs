//! The JSON-backed [`ConsentStore`].

use crate::versioned::{JsonFormat, VersionedJsonFile, no_older_version};
use jetty_core::agent::AdapterId;
use jetty_core::{ConsentState, ConsentStore, StoreError};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;

const FILE_NAME: &str = "agent-consent.json";

/// Stores the user's answers about agents' global integrations in `<dir>/agent-consent.json`
/// (`{"version":1,"items":[{"adapter":"claude-code","state":"never"}]}`). A missing file loads
/// empty; an unreadable one is moved aside and reported as [`StoreError::Corrupt`]. An answer whose
/// adapter id core rejects is dropped and logged; the other answers load.
pub struct JsonConsentStore {
    file: VersionedJsonFile<ConsentFormat>,
}

impl JsonConsentStore {
    /// A store keeping its file in `dir`.
    #[must_use]
    pub fn new(dir: &Path) -> Self {
        Self {
            file: VersionedJsonFile::new(dir.join(FILE_NAME)),
        }
    }
}

/// `agent-consent.json`, at version 1.
struct ConsentFormat;

impl JsonFormat for ConsentFormat {
    const VERSION: u32 = 1;
    type Body = BodyDto;

    fn migrate(from: u32, _body: Value) -> Result<Value, serde_json::Error> {
        // Version 1 is the first: no older version exists.
        Err(no_older_version(from))
    }
}

#[derive(Serialize, Deserialize)]
struct BodyDto {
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

/// Most characters of a rejected adapter id written to the log.
const LOGGED_ID_CHARS: usize = 64;

impl ItemDto {
    /// The answer, if core accepts its adapter id; a rejected one is logged and dropped.
    fn into_core(self) -> Option<(AdapterId, ConsentState)> {
        match AdapterId::new(&self.adapter) {
            Ok(id) => Some((id, self.state.into())),
            Err(e) => {
                // File text: Debug-quoted (it may hold control characters) and capped.
                let shown: String = self.adapter.chars().take(LOGGED_ID_CHARS).collect();
                tracing::warn!(
                    adapter = ?shown,
                    adapter_bytes = self.adapter.len(),
                    error = %e,
                    "dropped a stored consent answer core rejects"
                );
                None
            }
        }
    }
}

impl ConsentStore for JsonConsentStore {
    fn load(&self) -> Result<Vec<(AdapterId, ConsentState)>, StoreError> {
        Ok(self.file.load()?.map_or_else(Vec::new, |b| {
            b.items.into_iter().filter_map(ItemDto::into_core).collect()
        }))
    }

    fn save(&self, items: &[(AdapterId, ConsentState)]) -> Result<(), StoreError> {
        self.file.save(&BodyDto {
            items: items
                .iter()
                .map(|(adapter, state)| ItemDto {
                    adapter: adapter.as_str().to_owned(),
                    state: (*state).into(),
                })
                .collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jetty_core::agent::AdapterId;
    use jetty_core::{ConsentState, ConsentStore, StoreError};
    use std::fs;

    #[test]
    fn the_json_consent_store_meets_the_store_contract() {
        use jetty_core::ports::store_conformance::{Retention, consent_store_conformance};
        let mut dirs = Vec::new();
        consent_store_conformance(
            || {
                let dir = tempfile::tempdir().unwrap();
                let store = JsonConsentStore::new(dir.path());
                dirs.push(dir);
                store
            },
            Retention::Keeps,
        );
    }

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

        // A newer file is not corrupt: reported, and neither moved nor rewritten.
        let newer = r#"{"version": 2, "items": []}"#;
        fs::write(&file, newer).unwrap();
        let loaded = store.load();
        assert!(
            matches!(
                loaded,
                Err(StoreError::Newer {
                    found: 2,
                    supported: 1,
                    ..
                })
            ),
            "load reports it: {loaded:?}"
        );
        assert!(
            matches!(store.save(&items), Err(StoreError::Newer { .. })),
            "save refuses it"
        );
        assert_eq!(fs::read_to_string(&file).unwrap(), newer);
        assert_eq!(
            fs::read_dir(dir.path()).unwrap().count(),
            1,
            "no .corrupt- file"
        );

        // An adapter id core rejects drops that answer; the file is kept.
        let bad_id = r#"{"version": 1, "items": [{"adapter": "Bad Id", "state": "never"}]}"#;
        fs::write(&file, bad_id).unwrap();
        assert_eq!(store.load().unwrap(), Vec::new(), "Bad Id");
        assert_eq!(fs::read_to_string(&file).unwrap(), bad_id, "Bad Id");
        fs::remove_file(&file).unwrap();

        for content in [
            "{ not json",
            r#"{"version": 0, "items": []}"#,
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

    #[test]
    fn one_bad_adapter_id_drops_that_answer_only() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("agent-consent.json");
        let content = r#"{"version": 1, "items": [
            {"adapter": "claude-code", "state": "never"},
            {"adapter": "Bad Id", "state": "added"},
            {"adapter": "codex", "state": "added"}
        ]}"#;
        fs::write(&file, content).unwrap();
        let store = JsonConsentStore::new(dir.path());
        assert_eq!(
            store.load().unwrap(),
            vec![
                (AdapterId::claude_code(), ConsentState::Never),
                (AdapterId::new("codex").unwrap(), ConsentState::Added),
            ]
        );
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            content,
            "load changes nothing"
        );
        assert_eq!(
            fs::read_dir(dir.path()).unwrap().count(),
            1,
            "no .corrupt- file"
        );
    }

    #[test]
    fn consent_load_removes_stale_temp_files() {
        let dir = tempfile::tempdir().unwrap();
        let store = JsonConsentStore::new(dir.path());
        let stale = dir.path().join("agent-consent.json.1.0.tmp");
        let file = fs::File::create(&stale).unwrap();
        file.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(3600))
            .unwrap();
        drop(file);
        store.load().unwrap();
        assert!(!stale.exists());
    }
}
