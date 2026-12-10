//! The JSON-backed [`LayoutStore`]: the saved workspace layouts (ADR-0032).

use jetty_core::{
    AdapterId, AgentSessionId, LayoutStore, RepoId, SavedAgent, SavedLayout, SavedPane, SavedTab,
    SavedTerminal, SavedWorkspace, SplitDir, StoreError,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;

use crate::store::{MAX_PROFILE_NAME, is_valid_profile_name, keep, text_if};
use crate::versioned::{JsonFormat, VersionedJsonFile, no_older_version};

/// Stores the saved workspace layouts in `<dir>/layouts.json`
/// (`{"version":1,"workspaces":[…]}`; the shared rules of `versioned` apply: a newer file is left alone, an
/// unreadable one is moved aside).
pub struct JsonLayoutStore {
    file: VersionedJsonFile<LayoutFormat>,
}

impl JsonLayoutStore {
    /// A store keeping its file in `dir`.
    #[must_use]
    pub fn new(dir: &Path) -> Self {
        Self {
            file: VersionedJsonFile::new(dir.join(FILE_NAME)),
        }
    }
}

const FILE_NAME: &str = "layouts.json";

/// `layouts.json`, at version 1.
struct LayoutFormat;

impl JsonFormat for LayoutFormat {
    const VERSION: u32 = 1;
    type Body = BodyDto;

    fn migrate(from: u32, _body: Value) -> Result<Value, serde_json::Error> {
        // Version 1 is the first: no older version exists.
        Err(no_older_version(from))
    }
}

#[derive(Serialize, Deserialize)]
struct BodyDto {
    workspaces: Vec<WorkspaceDto>,
}

#[derive(Serialize, Deserialize)]
struct WorkspaceDto {
    name: String,
    #[serde(default)]
    renamed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    repo: Option<String>,
    tabs: Vec<TabDto>,
    #[serde(default)]
    active_tab: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    scratch: Option<TerminalDto>,
}

#[derive(Serialize, Deserialize)]
struct TabDto {
    tree: PaneDto,
    #[serde(default)]
    focused: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    custom_title: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum PaneDto {
    Leaf(TerminalDto),
    Split {
        dir: DirDto,
        ratio: f32,
        a: Box<PaneDto>,
        b: Box<PaneDto>,
    },
}

#[derive(Serialize, Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum DirDto {
    Right,
    Down,
}

#[derive(Serialize, Deserialize)]
struct TerminalDto {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cwd: Option<String>,
    #[serde(default)]
    title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    profile: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    command: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    agent: Option<AgentDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    running: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    held: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct AgentDto {
    adapter: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    session: Option<String>,
}

impl From<&SavedWorkspace> for WorkspaceDto {
    fn from(w: &SavedWorkspace) -> Self {
        Self {
            name: w.name.clone(),
            renamed: w.renamed,
            repo: w.repo.as_ref().map(|r| r.as_str().to_owned()),
            tabs: w.tabs.iter().map(TabDto::from).collect(),
            active_tab: w.active_tab,
            scratch: w.scratch.as_ref().map(TerminalDto::from),
        }
    }
}

impl From<&SavedTab> for TabDto {
    fn from(t: &SavedTab) -> Self {
        Self {
            tree: PaneDto::from(&t.tree),
            focused: t.focused,
            custom_title: t.custom_title.clone(),
        }
    }
}

impl From<&SavedPane> for PaneDto {
    fn from(p: &SavedPane) -> Self {
        match p {
            SavedPane::Leaf(t) => Self::Leaf(TerminalDto::from(t)),
            SavedPane::Split { dir, ratio, a, b } => Self::Split {
                dir: match dir {
                    SplitDir::Right => DirDto::Right,
                    SplitDir::Down => DirDto::Down,
                },
                // JSON has no NaN or infinity: a ratio the model never holds is saved as an even split.
                ratio: if ratio.is_finite() { *ratio } else { 0.5 },
                a: Box::new(Self::from(a.as_ref())),
                b: Box::new(Self::from(b.as_ref())),
            },
        }
    }
}

impl From<&SavedTerminal> for TerminalDto {
    fn from(t: &SavedTerminal) -> Self {
        Self {
            cwd: t.cwd.clone(),
            title: t.title.clone(),
            profile: t.profile.clone(),
            command: t.command.clone(),
            agent: t.agent.as_ref().map(|a| AgentDto {
                adapter: a.adapter.as_str().to_owned(),
                session: a.session.as_ref().map(|s| s.as_str().to_owned()),
            }),
            running: t.running.clone(),
            held: t.held.clone(),
        }
    }
}

/// `s` cut to [`MAX_PROFILE_NAME`] characters (the wire's `MAX_TITLE`), without NULs.
fn display_text(s: &str) -> String {
    let clean: String = s.chars().filter(|c| *c != '\0').collect();
    match clean.char_indices().nth(MAX_PROFILE_NAME) {
        Some((i, _)) => clean[..i].to_owned(),
        None => clean,
    }
}

/// A loaded workspace. What core or the wire would refuse is dropped (and logged, naming the field, never its text) or
/// cut, never the terminal: a command that is not valid command text, an agent whose ids core rejects, a profile name
/// the wire refuses; titles are cut to the wire's cap.
impl From<WorkspaceDto> for SavedWorkspace {
    fn from(w: WorkspaceDto) -> Self {
        Self {
            name: display_text(&w.name),
            renamed: w.renamed,
            repo: w.repo.map(RepoId::new),
            tabs: w.tabs.into_iter().map(SavedTab::from).collect(),
            active_tab: w.active_tab,
            scratch: w.scratch.map(SavedTerminal::from),
        }
    }
}

impl From<TabDto> for SavedTab {
    fn from(t: TabDto) -> Self {
        Self {
            tree: SavedPane::from(t.tree),
            focused: t.focused,
            custom_title: t.custom_title.as_deref().map(display_text),
        }
    }
}

impl From<PaneDto> for SavedPane {
    fn from(p: PaneDto) -> Self {
        match p {
            PaneDto::Leaf(t) => Self::Leaf(SavedTerminal::from(t)),
            PaneDto::Split { dir, ratio, a, b } => Self::Split {
                dir: match dir {
                    DirDto::Right => SplitDir::Right,
                    DirDto::Down => SplitDir::Down,
                },
                ratio,
                a: Box::new(Self::from(*a)),
                b: Box::new(Self::from(*b)),
            },
        }
    }
}

impl From<TerminalDto> for SavedTerminal {
    fn from(t: TerminalDto) -> Self {
        let dropped = |field: &'static str| {
            tracing::warn!(field, "dropped a stored layout value core rejects");
        };
        let command_ok = || text_if(jetty_core::is_valid_command_text);
        Self {
            cwd: keep(t.cwd, text_if(|c| !c.contains('\0')), || dropped("cwd")),
            title: display_text(&t.title),
            profile: keep(t.profile, text_if(is_valid_profile_name), || {
                dropped("profile");
            }),
            command: keep(
                Some(t.command),
                |argv: Vec<String>| (!argv.iter().any(|a| a.contains('\0'))).then_some(argv),
                || dropped("command"),
            )
            .unwrap_or_default(),
            agent: keep(
                t.agent,
                |a| {
                    Some(SavedAgent {
                        adapter: AdapterId::new(&a.adapter).ok()?,
                        session: keep(
                            a.session,
                            |s| AgentSessionId::new(&s).ok(),
                            || {
                                dropped("agent session");
                            },
                        ),
                    })
                },
                || dropped("agent"),
            ),
            running: keep(t.running, command_ok(), || dropped("running")),
            held: keep(t.held, command_ok(), || dropped("held")),
        }
    }
}

impl LayoutStore for JsonLayoutStore {
    fn load(&self) -> Result<SavedLayout, StoreError> {
        Ok(self
            .file
            .load()?
            .map_or_else(SavedLayout::default, |b| SavedLayout {
                workspaces: b.workspaces.into_iter().map(SavedWorkspace::from).collect(),
            }))
    }

    fn save(&self, layout: &SavedLayout) -> Result<(), StoreError> {
        self.file.save(&BodyDto {
            workspaces: layout.workspaces.iter().map(WorkspaceDto::from).collect(),
        })
    }
}

#[cfg(test)]
mod tests;
