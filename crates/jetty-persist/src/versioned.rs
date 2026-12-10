//! One versioned JSON store file: the load and save skeleton every JSON store shares.
//!
//! A file is a JSON object whose `version` key sits beside the fields of its body
//! (`{"version":1,"items":[…]}`). The version is read before the body is interpreted:
//!
//! - **`1..=VERSION`** loads. A file below the current version passes through one
//!   [`JsonFormat::migrate`] step per version, then parses as the current body. `load` never rewrites
//!   it; the next `save` writes the current version.
//! - **A whole number above `VERSION`**, however large, is newer: `load` returns
//!   [`StoreError::Newer`], and the file is neither moved nor rewritten. `save` reads the version on
//!   disk first and refuses a newer file with the same error, so an older build never saves over what
//!   a newer one wrote. Nothing locks the file itself (the server's `state.lock` keeps a second server
//!   out of the folder, #299): another process may write it between that read and the rename; the
//!   window is one save long.
//! - **No version**, a version that is not a whole number of 1 or more, or a body that does not parse
//!   as its own version: `load` moves the file aside (`<name>.corrupt-<secs>`) and returns
//!   [`StoreError::Corrupt`]; the next `load` finds no file. `save` writes over such a file.
//!
//! `load` also removes the stale temp files of crashed saves.
//!
//! # Leniency
//!
//! One policy for every store: a body that does not parse as its version's format is corrupt, and the
//! whole file is moved aside. A value that parses but that core rejects (an adapter id, a command
//! text, a profile name) drops the smallest unit that holds it, a field or one list item, keeps the
//! rest, and is logged at `warn`. The file itself is left as it is until the next `save`.
//!
//! # Changing a format
//!
//! Every change to a store's format bumps its `VERSION` and adds the migrate step from the previous
//! version, a new `#[serde(default)]` field included: without the bump, an older build would load the
//! file and save it back without the field it does not know.

use crate::atomic::{io_err, quarantine, remove_stale_temps, write_atomic};
use jetty_core::StoreError;
use serde::de::{self, DeserializeOwned, IgnoredAny, MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use std::fmt;
use std::fs;
use std::io;
use std::marker::PhantomData;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// The format of one store file.
pub(crate) trait JsonFormat {
    /// The version this build reads and writes. Versions start at 1.
    const VERSION: u32;

    /// The body of the current version: every field but `version`. It must not deny unknown
    /// fields, since the `version` key sits beside them.
    type Body: Serialize + DeserializeOwned;

    /// Turns the body of version `from` (`1 <= from < VERSION`) into the body of version `from + 1`.
    /// The `version` key may still be present and is ignored. Every format states it, so a version
    /// bump cannot forget its step; a format at version 1, which `load` never asks to migrate,
    /// returns [`no_older_version`].
    ///
    /// # Errors
    ///
    /// Returns the parse error when the body does not parse as version `from`; the file is then
    /// corrupt.
    fn migrate(from: u32, body: Value) -> Result<Value, serde_json::Error>;
}

/// The `migrate` answer of a format at version 1: there is no older version to migrate from.
pub(crate) fn no_older_version(from: u32) -> serde_json::Error {
    de::Error::custom(format!(
        "version 1 is the first: there is no version {from} to migrate from"
    ))
}

/// One store file at `path`, in format `F`.
pub(crate) struct VersionedJsonFile<F> {
    path: PathBuf,
    format: PhantomData<fn() -> F>,
}

/// The file written: the version, then the body's fields.
#[derive(Serialize)]
struct Envelope<'a, B> {
    version: u32,
    #[serde(flatten)]
    body: &'a B,
}

/// The version key of a JSON object. Every other key is checked as JSON and skipped, never built.
/// Anything but an object (an array such as `[3]` included) has no version.
struct Probe {
    version: Option<Value>,
}

impl<'de> Deserialize<'de> for Probe {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct ObjectOnly;
        impl<'de> Visitor<'de> for ObjectOnly {
            type Value = Probe;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a JSON object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Probe, A::Error> {
                let mut version = None;
                while let Some(key) = map.next_key::<String>()? {
                    if key != "version" {
                        map.next_value::<IgnoredAny>()?;
                    } else if version.is_some() {
                        return Err(de::Error::duplicate_field("version"));
                    } else {
                        version = Some(map.next_value::<Value>()?);
                    }
                }
                // `"version": null` counts as no version.
                Ok(Probe {
                    version: version.filter(|v| !v.is_null()),
                })
            }
        }
        d.deserialize_map(ObjectOnly)
    }
}

impl<F: JsonFormat> VersionedJsonFile<F> {
    /// The file at `path`.
    pub(crate) fn new(path: PathBuf) -> Self {
        Self {
            path,
            format: PhantomData,
        }
    }

    /// The file's path.
    #[cfg(test)]
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// Loads the body, migrated to the current version; `None` when there is no file.
    ///
    /// # Errors
    ///
    /// [`StoreError::Newer`] for a newer file (left untouched), [`StoreError::Corrupt`] for one that
    /// was moved aside, and [`StoreError::Io`] when it cannot be read.
    pub(crate) fn load(&self) -> Result<Option<F::Body>, StoreError> {
        remove_stale_temps(&self.path, SystemTime::now());
        let Some(bytes) = self.read()? else {
            return Ok(None);
        };
        let version = match version_of(&bytes) {
            Ok(v) => v,
            Err(why) => return Err(quarantine(&self.path, &why)),
        };
        if version > u64::from(F::VERSION) {
            return Err(self.newer(version));
        }
        parse::<F>(&bytes, version)
            .map(Some)
            .map_err(|why| quarantine(&self.path, &why))
    }

    /// Replaces the file with `body` at the current version, atomically.
    ///
    /// # Errors
    ///
    /// [`StoreError::Newer`] if the file on disk is newer (nothing is written), and
    /// [`StoreError::Io`] if it cannot be read, or the new file cannot be written.
    pub(crate) fn save(&self, body: &F::Body) -> Result<(), StoreError> {
        if let Some(bytes) = self.read()?
            && let Ok(version) = version_of(&bytes)
            && version > u64::from(F::VERSION)
        {
            return Err(self.newer(version));
        }
        let dir = self.path.parent().unwrap_or(Path::new("."));
        jetty_platform::create_private_dir_all(dir).map_err(|e| io_err("create", dir, e))?;
        let file = Envelope {
            version: F::VERSION,
            body,
        };
        let json = serde_json::to_vec_pretty(&file).map_err(|e| StoreError::Io {
            action: "encode",
            path: self.path.display().to_string(),
            source: Box::new(e),
        })?;
        write_atomic(&self.path, &json).map_err(|e| io_err("write", &self.path, e))
    }

    /// The file's bytes, or `None` when it does not exist.
    fn read(&self) -> Result<Option<Vec<u8>>, StoreError> {
        match fs::read(&self.path) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(io_err("read", &self.path, e)),
        }
    }

    fn newer(&self, found: u64) -> StoreError {
        StoreError::Newer {
            path: self.path.display().to_string(),
            found,
            supported: F::VERSION,
        }
    }
}

/// Parses a body of `version` (`1..=VERSION`) as the current body; the error says why not.
fn parse<F: JsonFormat>(bytes: &[u8], version: u64) -> Result<F::Body, String> {
    if version == u64::from(F::VERSION) {
        return serde_json::from_slice(bytes).map_err(|e| format!("parse error: {e}"));
    }
    let mut body: Value = serde_json::from_slice(bytes).map_err(|e| format!("parse error: {e}"))?;
    for from in (1..F::VERSION).filter(|&v| u64::from(v) >= version) {
        body = F::migrate(from, body)
            .map_err(|e| format!("cannot migrate from version {from}: {e}"))?;
    }
    F::Body::deserialize(body).map_err(|e| format!("parse error: {e}"))
}

/// The file's version: a whole number of 1 or more. The error says why there is none.
fn version_of(bytes: &[u8]) -> Result<u64, String> {
    let probe: Probe = serde_json::from_slice(bytes).map_err(|e| format!("parse error: {e}"))?;
    let value = probe.version.ok_or("no version")?;
    whole_number(&value)
        .filter(|&v| v >= 1)
        .ok_or_else(|| format!("version {value} is not a whole number of 1 or more"))
}

/// `value` as a whole number that is not negative. One too large for `u64` (JSON reads it as a float)
/// saturates at `u64::MAX`.
fn whole_number(value: &Value) -> Option<u64> {
    let n = value.as_number()?;
    if let Some(v) = n.as_u64() {
        return Some(v);
    }
    if n.is_i64() {
        return None;
    }
    let f = n.as_f64()?;
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "`as` saturates, and its result is kept only when f is whole and not negative"
    )]
    (f.is_finite() && f >= 0.0 && f.fract() == 0.0).then_some(f as u64)
}

/// The shared check that a file newer than this build is reported, refused and left as it was: writes `newer`
/// (version 2) to `dir/file_name`, then expects `load` and `save` to answer [`StoreError::Newer`] and the
/// file to be unchanged, with nothing moved aside.
#[cfg(test)]
pub(crate) fn assert_newer_file_is_left_alone<T: std::fmt::Debug>(
    dir: &std::path::Path,
    file_name: &str,
    newer: &str,
    load: impl Fn() -> Result<T, StoreError>,
    save: impl Fn() -> Result<(), StoreError>,
) {
    let file = dir.join(file_name);
    std::fs::write(&file, newer).unwrap();
    let loaded = load();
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
        matches!(save(), Err(StoreError::Newer { .. })),
        "save refuses it"
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), newer);
    assert_eq!(
        std::fs::read_dir(dir).unwrap().count(),
        1,
        "no .corrupt- file"
    );
}

#[cfg(test)]
mod tests;
