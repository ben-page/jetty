//! Loading: the pure [`parse`] of a file's text, and [`load`], which reads
//! the file.

use std::io;
use std::ops::Range;
use std::path::Path;

use serde::de::DeserializeOwned;
use toml::Spanned;
use toml::de::{DeTable, DeValue, ValueDeserializer};

use super::error::{ConfigError, Problem, Seg};
use super::sections::{
    Check, Pair, Settings, Tied, emoji_font_or_default, emoji_font_problems, no_rules,
    scrollback_problems, shell_problems, tidy_font,
};
use crate::profiles::{self, Profile};

/// What a load gives: the settings to run on and every error in the file.
#[derive(Debug)]
#[non_exhaustive]
pub struct Loaded {
    /// The settings: each key from the file, or its earlier value when it
    /// failed. They always pass every whole-file rule.
    pub settings: Settings,
    /// Every error, in file order.
    pub errors: Vec<ConfigError>,
}

impl Loaded {
    /// A load's result.
    #[must_use]
    pub fn new(settings: Settings, errors: Vec<ConfigError>) -> Self {
        Self { settings, errors }
    }
}

// ---- Loading: one bad key costs only itself ----
//
// The file is parsed as TOML once; then each top-level key is read by itself.
// A key that does not deserialize, or breaks a rule of its own, keeps the
// caller's base value and reports every rule it breaks (serde stops at its
// first error, so a key that does not deserialize reports one). Then the
// whole-file rules tie keys in pairs; a pair that does not fit falls back
// until it does, in the end to the defaults.

/// Converts a byte offset into 1-based (line, column) with columns counted in chars.
pub(crate) fn line_col(src: &str, offset: usize) -> (usize, usize) {
    let offset = offset.min(src.len());
    let before = src.get(..offset).unwrap_or(src);
    let line = before.matches('\n').count() + 1;
    let col = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
    (line, col)
}

/// Where a key's value came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    /// The key is not in the file.
    Default,
    /// The file's value loaded.
    File,
    /// The file's value failed: the base value (or, if that breaks a rule of
    /// its own, the default).
    Kept,
}

/// A top-level key as the file has it.
struct Entry<'a> {
    name: &'static str,
    key_span: Range<usize>,
    value: Spanned<DeValue<'a>>,
}

impl Entry<'_> {
    /// The byte offset of `at` below this key: the deepest step the file
    /// has, else the key itself. A table's own place is its key.
    fn offset(&self, at: &[Seg]) -> usize {
        let mut cur = &self.value;
        let mut found = (at.is_empty() && !cur.get_ref().is_table()).then(|| cur.span());
        for seg in at {
            let next = match seg {
                Seg::Key(k) => cur.get_ref().get(k.as_str()),
                Seg::Index(i) => cur.get_ref().get(*i),
            };
            let Some(next) = next else { break };
            cur = next;
            found = Some(cur.span());
        }
        found.unwrap_or_else(|| self.key_span.clone()).start
    }
}

/// One load in progress.
struct Loader<'a> {
    path: &'a Path,
    text: &'a str,
    base: &'a Settings,
    defaults: &'a Settings,
    out: Settings,
    /// Each error with its byte offset, for file order.
    errors: Vec<(usize, ConfigError)>,
    /// Where each tied key's value came from, by [`Tied`].
    sources: [Source; 3],
    /// The file's entry for each tied key, by [`Tied`].
    tied: [Option<Entry<'a>>; 3],
}

/// The value of a key that failed: `base`, unless that breaks a rule of its
/// own, then `default`.
fn kept<T: Clone>(base: &T, default: &T, rules: impl Fn(&T) -> Vec<Problem>) -> (T, Source) {
    let pick = if rules(base).is_empty() {
        base
    } else {
        default
    };
    (pick.clone(), Source::Kept)
}

/// One fall-back step for `slot`: from the file's value to the kept one
/// (`from_file`), else to the default.
fn step<T: Clone>(
    slot: &mut T,
    base: &T,
    default: &T,
    from_file: bool,
    rules: impl Fn(&T) -> Vec<Problem>,
) -> Source {
    if from_file {
        let (v, source) = kept(base, default, rules);
        *slot = v;
        source
    } else {
        slot.clone_from(default);
        Source::Default
    }
}

impl<'a> Loader<'a> {
    fn new(path: &'a Path, text: &'a str, base: &'a Settings, defaults: &'a Settings) -> Self {
        Self {
            path,
            text,
            base,
            defaults,
            out: defaults.clone(),
            errors: Vec::new(),
            sources: [Source::Default; 3],
            tied: [None, None, None],
        }
    }

    /// Records an error at byte `offset`.
    fn error(&mut self, offset: usize, make: impl FnOnce(usize, usize) -> ConfigError) {
        let (line, col) = line_col(self.text, offset);
        self.errors.push((offset, make(line, col)));
    }

    /// Records a rule `entry`'s value breaks.
    fn invalid(&mut self, entry: &Entry<'_>, p: Problem) {
        let path = self.path.to_owned();
        let key = Some(entry.name.to_owned());
        self.error(entry.offset(&p.at), |line, col| ConfigError::Invalid {
            path,
            line,
            col,
            key,
            message: p.message,
        });
    }

    /// Reads one top-level key into the result.
    fn key(&mut self, name: &str, key_span: Range<usize>, value: Spanned<DeValue<'a>>) {
        let (b, d) = (self.base, self.defaults);
        macro_rules! take {
            ($field:ident) => {
                take!($field, Check::problems)
            };
            ($field:ident, $rules:expr) => {
                take!($field, $rules, std::convert::identity)
            };
            ($field:ident, $rules:expr, $tidy:expr) => {{
                let e = Entry {
                    name: stringify!($field),
                    key_span,
                    value,
                };
                self.out.$field = self.take(&e, &b.$field, &d.$field, $rules, $tidy).0;
            }};
        }
        macro_rules! tie {
            ($field:ident, $tied:expr, $rules:expr) => {{
                let e = Entry {
                    name: stringify!($field),
                    key_span,
                    value,
                };
                let (v, source) =
                    self.take(&e, &b.$field, &d.$field, $rules, std::convert::identity);
                self.out.$field = v;
                self.sources[$tied as usize] = source;
                self.tied[$tied as usize] = Some(e);
            }};
        }
        match name {
            "font" => take!(font, Check::problems, tidy_font),
            "colors" => take!(colors),
            "tabs" => take!(tabs),
            "cursor" => take!(cursor),
            "keyboard" => take!(keyboard),
            "scrollback_lines" => take!(scrollback_lines, scrollback_problems),
            "emoji_font" => take!(emoji_font, emoji_font_problems, emoji_font_or_default),
            "keys" => tie!(keys, Tied::Keys, Check::problems),
            "shell" => take!(shell, shell_problems),
            "profiles" => tie!(profiles, Tied::Profiles, |p: &Vec<Profile>| {
                profiles::problems(p)
            }),
            "default_profile" => tie!(default_profile, Tied::DefaultProfile, no_rules),
            "shell_integration" => take!(shell_integration),
            "menus" => take!(menus),
            "window" => take!(window),
            "new_terminal" => take!(new_terminal, no_rules),
            "workspaces" => take!(workspaces),
            "status" => take!(status),
            "activity_panel" => take!(activity_panel),
            "overview" => take!(overview),
            "notifications" => take!(notifications),
            "tray" => take!(tray),
            unknown => {
                let path = self.path.to_owned();
                let key = Some(unknown.to_owned());
                let message = format!("unknown setting `{unknown}`; it is ignored");
                self.error(key_span.start, |line, col| ConfigError::Parse {
                    path,
                    line,
                    col,
                    key,
                    message,
                });
            }
        }
    }

    /// The file's value for `entry` as `tidy` stores it, or the kept value
    /// when it does not deserialize or breaks a rule (each rule broken is an
    /// error).
    fn take<T: DeserializeOwned + Clone>(
        &mut self,
        entry: &Entry<'a>,
        base: &T,
        default: &T,
        rules: impl Fn(&T) -> Vec<Problem>,
        tidy: impl Fn(T) -> T,
    ) -> (T, Source) {
        match T::deserialize(ValueDeserializer::from(entry.value.clone())) {
            Ok(v) => {
                let v = tidy(v);
                let problems = rules(&v);
                if problems.is_empty() {
                    return (v, Source::File);
                }
                for p in problems {
                    self.invalid(entry, p);
                }
            }
            Err(e) => {
                let offset = e.span().map_or(entry.key_span.start, |s| s.start);
                let path = self.path.to_owned();
                let key = Some(entry.name.to_owned());
                let message = e.message().to_owned();
                self.error(offset, |line, col| ConfigError::Parse {
                    path,
                    line,
                    col,
                    key,
                    message,
                });
            }
        }
        kept(base, default, rules)
    }

    /// Falls back `key`: from the file's value to its kept value, else to
    /// its default.
    fn fall_back(&mut self, key: Tied) {
        let (b, d) = (self.base, self.defaults);
        let i = key as usize;
        let from_file = self.sources[i] == Source::File;
        self.sources[i] = match key {
            Tied::Keys => step(
                &mut self.out.keys,
                &b.keys,
                &d.keys,
                from_file,
                Check::problems,
            ),
            Tied::Profiles => step(
                &mut self.out.profiles,
                &b.profiles,
                &d.profiles,
                from_file,
                |p: &Vec<Profile>| profiles::problems(p),
            ),
            Tied::DefaultProfile => step(
                &mut self.out.default_profile,
                &b.default_profile,
                &d.default_profile,
                from_file,
                no_rules,
            ),
        };
    }

    /// Applies the whole-file rules. When a pair does not fit: the second key
    /// is the error when it came from the file; else the first, when it came
    /// from the file, falls back too; else the second takes its default,
    /// which always fits. Each pass moves one key from the file to its kept
    /// value or from that to its default, so it ends.
    fn settle(&mut self) {
        for _ in 0..=2 * Tied::ALL.len() {
            let Some((pair, problem)) = Pair::ALL
                .iter()
                .find_map(|r| r.check(&self.out).map(|p| (*r, p)))
            else {
                return;
            };
            let (first, second) = pair.keys();
            if self.sources[second as usize] == Source::File {
                if let Some(e) = self.tied[second as usize].take() {
                    self.invalid(&e, problem);
                    self.tied[second as usize] = Some(e);
                }
                self.fall_back(second);
            } else if self.sources[first as usize] == Source::File {
                if let Some(e) = self.tied[first as usize].take() {
                    let p = Problem::new(format!(
                        "{} is not applied while {} has an error: {}",
                        first.name(),
                        second.name(),
                        problem.message
                    ));
                    self.invalid(&e, p);
                    self.tied[first as usize] = Some(e);
                }
                self.fall_back(first);
            } else {
                self.fall_back(second);
            }
        }
        // Not reached: the passes above always settle. The result must pass
        // the strict check whatever happens.
        if self.out.validate().is_err() {
            self.out.keys.clone_from(&self.defaults.keys);
            self.out.profiles.clone_from(&self.defaults.profiles);
            self.out
                .default_profile
                .clone_from(&self.defaults.default_profile);
        }
    }

    fn finish(mut self) -> Loaded {
        self.errors.sort_by_key(|(offset, _)| *offset);
        Loaded::new(self.out, self.errors.into_iter().map(|(_, e)| e).collect())
    }
}

/// Reads settings text over `base`; `path` is used only in error text.
///
/// Each top-level key is read by itself: one that fails keeps `base`'s
/// value, one missing from the file takes its default. Text that is not TOML
/// gives `base` unchanged and one error.
pub(crate) fn parse(path: &Path, text: &str, base: &Settings) -> Loaded {
    let doc = match DeTable::parse(text) {
        Ok(doc) => doc.into_inner(),
        Err(e) => {
            let (line, col) = e.span().map_or((1, 1), |s| line_col(text, s.start));
            let error = ConfigError::Parse {
                path: path.to_owned(),
                line,
                col,
                key: None,
                message: e.message().to_owned(),
            };
            return Loaded::new(base.clone(), vec![error]);
        }
    };
    let defaults = Settings::default();
    let mut loader = Loader::new(path, text, base, &defaults);
    for (key, value) in doc {
        let span = key.span();
        loader.key(key.get_ref(), span, value);
    }
    loader.settle();
    loader.finish()
}

/// Loads settings from `path` over `base`, the settings in use (the defaults
/// at start).
///
/// Each top-level key is read by itself. One that does not parse, or breaks
/// its range or consistency rules, keeps `base`'s value; every other key
/// loads. A key missing from the file takes its default, never `base`'s. A
/// missing file is all defaults and no error. A file that is not TOML, or
/// cannot be read, gives `base` unchanged and one error. The settings always
/// pass every whole-file rule (bindings resolve, profile shortcuts do not
/// clash with actions, `default_profile` names a profile).
///
/// Every error is returned, in file order, each with its line and column
/// and the top-level key it cost ([`ConfigError::key`]).
pub fn load(path: &Path, base: &Settings) -> Loaded {
    match std::fs::read_to_string(path) {
        Ok(text) => parse(path, &text, base),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            Loaded::new(Settings::default(), Vec::new())
        }
        Err(source) => Loaded::new(
            base.clone(),
            vec![ConfigError::Io {
                path: path.to_owned(),
                source,
            }],
        ),
    }
}

/// The strict reading the tests use: the first error, else the settings.
#[cfg(test)]
pub(crate) fn load_strict(path: &Path) -> Result<Settings, ConfigError> {
    let loaded = load(path, &Settings::default());
    match loaded.errors.into_iter().next() {
        Some(e) => Err(e),
        None => Ok(loaded.settings),
    }
}
