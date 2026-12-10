//! Links (`[links]`).

use serde::Deserialize;

/// Links (`[links]`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[non_exhaustive]
pub struct LinksSettings {
    /// How a Ctrl+clicked text file opens: `"auto"` (find an editor) or a command template whose program is
    /// a plain word and whose later words may hold `{file}`, `{line}` and `{col}`. Default `"auto"`.
    pub editor: String,
}

impl Default for LinksSettings {
    fn default() -> Self {
        Self {
            editor: "auto".to_owned(),
        }
    }
}

impl LinksSettings {
    /// Why `editor` is neither `"auto"` nor a usable template, if it is not.
    pub(crate) fn editor_problem(&self) -> Option<String> {
        (self.editor != "auto"
            && !jetty_core::command_line::editor_template_is_valid(&self.editor))
        .then(|| {
            format!(
                "links.editor {:?} must be \"auto\" or a command whose program is a plain word (not a shell \
                 with -c) and whose later words include {{file}}, such as \"nvim +{{line}} {{file}}\"",
                self.editor
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::schema::settings::parse;
    use crate::{ConfigError, Settings};

    /// The settings `text` loads to, and its errors.
    fn loaded(text: &str) -> (Settings, Vec<ConfigError>) {
        let l = parse(Path::new("config.toml"), text, &Settings::default());
        (l.settings, l.errors)
    }

    #[test]
    fn links_editor_defaults_to_auto() {
        assert_eq!(Settings::default().links.editor, "auto");
        let (s, errors) = loaded("[font]\nsize_px = 15.0\n");
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(s.links.editor, "auto");
    }

    #[test]
    fn links_editor_accepts_auto_and_templates() {
        for value in ["auto", "nvim +{line} {file}", "code -g {file}:{line}:{col}"] {
            let (s, errors) = loaded(&format!("[links]\neditor = '{value}'\n"));
            assert!(errors.is_empty(), "{value:?}: {errors:?}");
            assert_eq!(s.links.editor, value);
        }
    }

    #[test]
    fn invalid_links_editor_values_are_rejected() {
        for value in [
            "nvim",
            "nvim +{line}",
            "nvim \"{file}",
            "{file}",
            "{line} {file}",
            "",
            "sh -c \"nvim {file}\"",
        ] {
            let (s, errors) = loaded(&format!("[links]\neditor = '{value}'\n"));
            match errors.as_slice() {
                [ConfigError::Invalid { message, .. }] => {
                    assert!(message.contains("links.editor"), "{message:?}");
                }
                other => panic!("should reject {value:?}, got {other:?}"),
            }
            assert_eq!(s.links, LinksSettings::default(), "the default is kept");
        }
        assert!(!loaded("[links]\nbogus = 1\n").1.is_empty());
    }
}
