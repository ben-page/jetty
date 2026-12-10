//! The JSON-backed [`ClientStateStore`].

use crate::atomic::{io_err, quarantine, remove_stale_temps, write_atomic};
use jetty_core::{ClientState, ClientStateStore, StoreError};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

const FILE_NAME: &str = "client-state.json";
const VERSION: u32 = 1;

/// Stores [`ClientState`] in `<dir>/client-state.json`.
pub struct JsonClientStateStore {
    path: PathBuf,
}

impl JsonClientStateStore {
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
    scratch_height: f32,
}

impl ClientStateStore for JsonClientStateStore {
    fn load(&self) -> Result<ClientState, StoreError> {
        remove_stale_temps(&self.path, SystemTime::now());
        let bytes = match fs::read(&self.path) {
            Ok(b) => b,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(ClientState::default()),
            Err(e) => return Err(io_err("read", &self.path, &e)),
        };
        match serde_json::from_slice::<FileDto>(&bytes) {
            Ok(f) if f.version == VERSION => {
                Ok(ClientState::default().with_scratch_height(f.scratch_height))
            }
            Ok(f) => Err(quarantine(
                &self.path,
                &format!("unknown version {}", f.version),
            )),
            Err(e) => Err(quarantine(&self.path, &format!("parse error: {e}"))),
        }
    }

    fn save(&self, state: &ClientState) -> Result<(), StoreError> {
        let dir = self.path.parent().unwrap_or(Path::new("."));
        jetty_platform::create_private_dir_all(dir).map_err(|e| io_err("create", dir, &e))?;
        let dto = FileDto {
            version: VERSION,
            scratch_height: state.scratch_height,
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
    use jetty_core::{ClientState, ClientStateStore, StoreError};
    use std::fs;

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
        for content in ["{ not json", r#"{"version": 2, "scratch_height": 0.5}"#] {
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
        let stale = store.path.with_file_name("client-state.json.1.0.tmp");
        let file = fs::File::create(&stale).unwrap();
        file.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(3600))
            .unwrap();
        drop(file);
        store.load().unwrap();
        assert!(!stale.exists());
    }
}
