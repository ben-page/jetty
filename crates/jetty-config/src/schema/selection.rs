//! Mouse and keyboard selection (`[selection]`).

use serde::Deserialize;

/// The default `[selection] word_chars`: Konsole's and kitty's set, so a
/// double click takes a whole URL with its query string, a path, an e-mail
/// address or `--flag=value`.
pub const DEFAULT_WORD_CHARS: &str = ":@-./_~?&=%+#";

/// The longest `[selection] word_chars`, in bytes: what a word-span request
/// may carry.
pub const MAX_WORD_CHARS_BYTES: usize = 256;

/// How selections find words (`[selection]`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[non_exhaustive]
pub struct SelectionSettings {
    /// The characters besides letters and digits that belong to a word, for
    /// double-click and select mode's word moves. At most
    /// [`MAX_WORD_CHARS_BYTES`] bytes. Default [`DEFAULT_WORD_CHARS`].
    pub word_chars: String,
}

impl Default for SelectionSettings {
    fn default() -> Self {
        Self {
            word_chars: DEFAULT_WORD_CHARS.to_owned(),
        }
    }
}

impl SelectionSettings {
    /// Whether `c` belongs to a word: a letter or digit, or one of
    /// `word_chars` (the rule the server's word spans use).
    #[must_use]
    pub fn is_word_char(&self, c: char) -> bool {
        c.is_alphanumeric() || self.word_chars.contains(c)
    }

    /// Why `word_chars` breaks its limit, if it does: longer than
    /// [`MAX_WORD_CHARS_BYTES`], which a word-span request cannot carry.
    pub(crate) fn word_chars_problem(&self) -> Option<String> {
        (self.word_chars.len() > MAX_WORD_CHARS_BYTES).then(|| {
            format!(
                "selection.word_chars is {} bytes; at most {MAX_WORD_CHARS_BYTES} are allowed",
                self.word_chars.len()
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
    fn the_default_joins_urls_and_flags() {
        let s = SelectionSettings::default();
        assert_eq!(s.word_chars, ":@-./_~?&=%+#");
        let word = |text: &str| text.chars().all(|c| s.is_word_char(c));
        assert!(word("https://example.com/a?b=c&d=%20#top"));
        assert!(word("--flag=value"));
        assert!(word("user@host:~/src/a+b.rs"));
        for c in [' ', ',', '(', ')', '"', '\'', '|', ';', '<', '>', '[', ']'] {
            assert!(!s.is_word_char(c), "{c:?}");
        }
    }

    #[test]
    fn word_chars_load_and_are_capped() {
        let (s, errors) = loaded("[selection]\nword_chars = \"_-\"\n");
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(s.selection.word_chars, "_-");
        let (s, _) = loaded("[selection]\nword_chars = \"\"\n");
        assert!(s.selection.is_word_char('a') && !s.selection.is_word_char('_'));
        let at_cap = format!(
            "[selection]\nword_chars = \"{}\"\n",
            "-".repeat(MAX_WORD_CHARS_BYTES)
        );
        assert!(loaded(&at_cap).1.is_empty());
        let over = format!(
            "[selection]\nword_chars = \"{}\"\n",
            "-".repeat(MAX_WORD_CHARS_BYTES + 1)
        );
        let (s, errors) = loaded(&over);
        let text = format!("{errors:?}");
        assert!(text.contains("selection.word_chars"), "{text}");
        assert_eq!(
            s.selection,
            SelectionSettings::default(),
            "the default is kept"
        );
        assert!(!loaded("[selection]\nwords = \"x\"\n").1.is_empty());
    }
}
