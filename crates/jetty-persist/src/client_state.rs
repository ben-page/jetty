//! The JSON-backed [`ClientStateStore`].

use crate::versioned::{JsonFormat, VersionedJsonFile, no_older_version};
use jetty_core::{ClientState, ClientStateStore, StoreError};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;

const FILE_NAME: &str = "client-state.json";

/// Stores [`ClientState`] in `<dir>/client-state.json`.
pub struct JsonClientStateStore {
    file: VersionedJsonFile<ClientStateFormat>,
}

impl JsonClientStateStore {
    /// A store keeping its file in `dir`.
    #[must_use]
    pub fn new(dir: &Path) -> Self {
        Self {
            file: VersionedJsonFile::new(dir.join(FILE_NAME)),
        }
    }
}

/// `client-state.json`: `{"version":1,"scratch_height":<fraction>}`.
struct ClientStateFormat;

impl JsonFormat for ClientStateFormat {
    const VERSION: u32 = 1;
    type Body = BodyDto;

    fn migrate(from: u32, _body: Value) -> Result<Value, serde_json::Error> {
        // Version 1 is the first: no older version exists.
        Err(no_older_version(from))
    }
}

#[derive(Serialize, Deserialize)]
struct BodyDto {
    scratch_height: f32,
}

impl ClientStateStore for JsonClientStateStore {
    fn load(&self) -> Result<ClientState, StoreError> {
        Ok(self.file.load()?.map_or_else(ClientState::default, |b| {
            ClientState::default().with_scratch_height(b.scratch_height)
        }))
    }

    fn save(&self, state: &ClientState) -> Result<(), StoreError> {
        self.file.save(&BodyDto {
            scratch_height: state.scratch_height,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jetty_core::{ClientState, ClientStateStore, StoreError};
    use std::fs;

    #[test]
    fn the_json_client_state_store_meets_the_store_contract() {
        use jetty_core::ports::store_conformance::{Retention, client_state_store_conformance};
        let mut dirs = Vec::new();
        client_state_store_conformance(
            || {
                let dir = tempfile::tempdir().unwrap();
                let store = JsonClientStateStore::new(dir.path());
                dirs.push(dir);
                store
            },
            Retention::Keeps,
        );
    }

    #[test]
    fn client_state_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let store = JsonClientStateStore::new(dir.path());
        let state = ClientState::default().with_scratch_height(0.55);
        store.save(&state).unwrap();
        assert_eq!(store.load().unwrap(), state);
    }

    #[test]
    fn missing_client_state_loads_default() {
        let dir = tempfile::tempdir().unwrap();
        let store = JsonClientStateStore::new(dir.path());
        assert_eq!(store.load().unwrap(), ClientState::default());
    }

    #[test]
    fn corrupt_client_state_is_moved_aside() {
        for content in ["{ not json", r#"{"version": 0, "scratch_height": 0.5}"#] {
            let dir = tempfile::tempdir().unwrap();
            let file = dir.path().join("client-state.json");
            fs::write(&file, content).unwrap();
            let store = JsonClientStateStore::new(dir.path());
            assert!(matches!(store.load(), Err(StoreError::Corrupt(_))));
            assert!(!file.exists());
            let kept: Vec<_> = fs::read_dir(dir.path())
                .unwrap()
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .filter(|n| n.starts_with("client-state.json.corrupt-"))
                .collect();
            assert_eq!(kept.len(), 1);
            assert_eq!(
                fs::read_to_string(dir.path().join(&kept[0])).unwrap(),
                content
            );
            assert_eq!(store.load().unwrap(), ClientState::default());
        }

        // A newer file is not corrupt: reported, and neither moved nor rewritten.
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("client-state.json");
        let newer = r#"{"version": 2, "scratch_height": 0.5}"#;
        fs::write(&file, newer).unwrap();
        let store = JsonClientStateStore::new(dir.path());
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
            matches!(
                store.save(&ClientState::default()),
                Err(StoreError::Newer { .. })
            ),
            "save refuses it"
        );
        assert_eq!(fs::read_to_string(&file).unwrap(), newer);
        assert_eq!(
            fs::read_dir(dir.path()).unwrap().count(),
            1,
            "no .corrupt- file"
        );
    }

    #[test]
    fn loaded_height_is_clamped() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("client-state.json"),
            r#"{"version": 1, "scratch_height": 7.0}"#,
        )
        .unwrap();
        let store = JsonClientStateStore::new(dir.path());
        assert!((store.load().unwrap().scratch_height - 0.90).abs() < f32::EPSILON);
    }

    #[test]
    fn load_removes_stale_temp_files() {
        let dir = tempfile::tempdir().unwrap();
        let store = JsonClientStateStore::new(dir.path());
        let stale = dir.path().join("client-state.json.1.0.tmp");
        let file = fs::File::create(&stale).unwrap();
        file.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(3600))
            .unwrap();
        drop(file);
        store.load().unwrap();
        assert!(!stale.exists());
    }
}
