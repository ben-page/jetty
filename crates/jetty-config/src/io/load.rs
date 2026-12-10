//! The file's load: [`parse`] over the text read from disk.

use std::io;
use std::path::Path;

use crate::ConfigError;
use crate::schema::{Loaded, Settings, parse};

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
