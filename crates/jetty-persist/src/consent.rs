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
mod tests;
