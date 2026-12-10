//! How panes are drawn (`[panes]`).

use serde::Deserialize;

/// The default `[panes] unfocused_dim`: mild, so an agent's output stays easy to watch beside
/// the pane you type in.
pub const DEFAULT_UNFOCUSED_DIM: f32 = 0.2;

/// The lowest `[panes] unfocused_dim`: no dimming.
pub(crate) const MIN_UNFOCUSED_DIM: f64 = 0.0;
/// The highest `[panes] unfocused_dim` (exact in binary, so the file's value loads).
pub(crate) const MAX_UNFOCUSED_DIM: f64 = 0.75;

/// How panes are drawn (`[panes]`).
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[non_exhaustive]
pub struct PaneSettings {
    /// With more than one pane shown, how far the panes without the keyboard are dimmed toward
    /// the background, from 0.0 (off) to 0.75. Default [`DEFAULT_UNFOCUSED_DIM`].
    pub unfocused_dim: f32,
}

impl Default for PaneSettings {
    fn default() -> Self {
        Self {
            unfocused_dim: DEFAULT_UNFOCUSED_DIM,
        }
    }
}

impl PaneSettings {
    /// Why `unfocused_dim` breaks its range, if it does (NaN included).
    pub(crate) fn unfocused_dim_problem(&self) -> Option<String> {
        (!(MIN_UNFOCUSED_DIM..=MAX_UNFOCUSED_DIM).contains(&f64::from(self.unfocused_dim))).then(|| {
            format!(
                "panes.unfocused_dim {} is out of range {MIN_UNFOCUSED_DIM:?}..={MAX_UNFOCUSED_DIM:?}",
                self.unfocused_dim
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use crate::schema::settings::parse;
    use crate::{ConfigError, Settings};

    /// The settings `text` loads to, and its errors.
    fn loaded(text: &str) -> (Settings, Vec<ConfigError>) {
        let l = parse(Path::new("config.toml"), text, &Settings::default());
        (l.settings, l.errors)
    }

    #[test]
    fn unfocused_dim_loads_within_its_range() {
        assert_eq!(loaded("").0.panes.unfocused_dim, 0.2);
        for ok in ["0.0", "0.75"] {
            let (s, errors) = loaded(&format!("[panes]\nunfocused_dim = {ok}\n"));
            assert!(errors.is_empty(), "{ok}: {errors:?}");
            assert_eq!(s.panes.unfocused_dim.to_string(), ok.trim_end_matches(".0"));
        }
        for bad in ["0.8", "-0.1"] {
            let (s, errors) = loaded(&format!("[panes]\nunfocused_dim = {bad}\n"));
            let text = format!("{errors:?}");
            assert!(text.contains("panes.unfocused_dim"), "{bad}: {text}");
            assert_eq!(s.panes.unfocused_dim, 0.2, "{bad}: the default is kept");
        }
        assert!(!loaded("[panes]\ndim = 0.1\n").1.is_empty());
    }
}
