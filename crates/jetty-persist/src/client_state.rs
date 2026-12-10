//! The JSON-backed [`ClientStateStore`].

use crate::versioned::{JsonFormat, VersionedJsonFile, no_older_version};
use jetty_core::{ClientState, ClientStateStore, OverviewGrouping, OverviewLayout, StoreError};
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

/// `client-state.json`: `{"version":1,"scratch_height":<fraction>,"overview":{"group":"status"|"workspace",
/// "quiet_folded":<bool>,"closed_folded":<bool>}}`; `overview` is absent in a file written before it.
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
    /// Absent in a file written before it: the default layout.
    #[serde(default)]
    overview: OverviewDto,
}

/// [`OverviewLayout`] on disk.
#[derive(Serialize, Deserialize)]
struct OverviewDto {
    group: GroupingDto,
    quiet_folded: bool,
    closed_folded: bool,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum GroupingDto {
    Status,
    Workspace,
}

impl Default for OverviewDto {
    fn default() -> Self {
        Self::from(OverviewLayout::default())
    }
}

impl From<OverviewLayout> for OverviewDto {
    fn from(l: OverviewLayout) -> Self {
        Self {
            group: match l.group {
                OverviewGrouping::Status => GroupingDto::Status,
                OverviewGrouping::Workspace => GroupingDto::Workspace,
            },
            quiet_folded: l.quiet_folded,
            closed_folded: l.closed_folded,
        }
    }
}

impl From<OverviewDto> for OverviewLayout {
    fn from(d: OverviewDto) -> Self {
        Self {
            group: match d.group {
                GroupingDto::Status => OverviewGrouping::Status,
                GroupingDto::Workspace => OverviewGrouping::Workspace,
            },
            quiet_folded: d.quiet_folded,
            closed_folded: d.closed_folded,
        }
    }
}

impl ClientStateStore for JsonClientStateStore {
    fn load(&self) -> Result<ClientState, StoreError> {
        Ok(self.file.load()?.map_or_else(ClientState::default, |b| {
            let mut state = ClientState::default().with_scratch_height(b.scratch_height);
            state.overview = b.overview.into();
            state
        }))
    }

    fn save(&self, state: &ClientState) -> Result<(), StoreError> {
        self.file.save(&BodyDto {
            scratch_height: state.scratch_height,
            overview: state.overview.into(),
        })
    }
}

#[cfg(test)]
mod tests;
