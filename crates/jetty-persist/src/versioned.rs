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
//!   a newer one wrote. A newer build may write the file between that read and the rename (there is no
//!   file lock); the window is one save long.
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
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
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
    /// The `version` key may still be present and is ignored. A format still at version 1 keeps the
    /// default, which is never called.
    ///
    /// # Errors
    ///
    /// Returns the parse error when the body does not parse as version `from`; the file is then
    /// corrupt.
    fn migrate(from: u32, _body: Value) -> Result<Value, serde_json::Error> {
        Err(serde::de::Error::custom(format!(
            "no migration from version {from}"
        )))
    }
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

/// The version key alone. Every other key is checked as JSON and skipped, never built.
#[derive(Deserialize)]
struct Probe {
    version: Option<Value>,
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A test-only format with two versions: version 1 kept bare names, version 2 keeps items.
    struct Names;

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Body {
        items: Vec<Item>,
    }

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Item {
        name: String,
    }

    #[derive(Deserialize)]
    struct BodyV1 {
        names: Vec<String>,
    }

    impl JsonFormat for Names {
        const VERSION: u32 = 2;
        type Body = Body;

        fn migrate(from: u32, body: Value) -> Result<Value, serde_json::Error> {
            assert_eq!(from, 1, "the only step below version 2");
            let v1 = BodyV1::deserialize(body)?;
            serde_json::to_value(Body {
                items: v1.names.into_iter().map(|name| Item { name }).collect(),
            })
        }
    }

    fn file_in(dir: &Path) -> VersionedJsonFile<Names> {
        VersionedJsonFile::new(dir.join("names.json"))
    }

    fn body(names: &[&str]) -> Body {
        Body {
            items: names
                .iter()
                .map(|n| Item {
                    name: (*n).to_owned(),
                })
                .collect(),
        }
    }

    fn listing(dir: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn an_older_version_is_migrated_and_saved_as_current() {
        let dir = tempfile::tempdir().unwrap();
        let file = file_in(dir.path());
        let v1 = r#"{"version": 1, "names": ["a", "b"]}"#;
        fs::write(file.path(), v1).unwrap();

        assert_eq!(file.load().unwrap(), Some(body(&["a", "b"])));
        assert_eq!(
            fs::read_to_string(file.path()).unwrap(),
            v1,
            "load rewrites nothing"
        );

        file.save(&body(&["a", "b"])).unwrap();
        let saved: Value = serde_json::from_slice(&fs::read(file.path()).unwrap()).unwrap();
        assert_eq!(
            saved,
            json!({"version": 2, "items": [{"name": "a"}, {"name": "b"}]})
        );
        assert_eq!(file.load().unwrap(), Some(body(&["a", "b"])));
    }

    #[test]
    fn a_newer_file_is_reported_and_left_untouched() {
        for (content, found) in [
            (r#"{"version": 3, "items": []}"#, 3),
            (r#"{"version": 3, "items": "not a list"}"#, 3),
            (r#"{"version": 3}"#, 3),
            (r#"{"version": 4294967296, "items": []}"#, 4_294_967_296),
            (
                r#"{"version": 99999999999999999999999, "items": []}"#,
                u64::MAX,
            ),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let file = file_in(dir.path());
            fs::write(file.path(), content).unwrap();
            let shown = file.path().display().to_string();

            let err = file.load().unwrap_err();
            let StoreError::Newer {
                path,
                found: f,
                supported,
            } = &err
            else {
                panic!("{content}: not newer: {err:?}");
            };
            assert_eq!((*f, *supported), (found, 2), "{content}");
            assert_eq!(path, &shown, "{content}");
            assert!(err.to_string().contains(&shown), "{err}");

            let refused = file.save(&body(&["x"]));
            assert!(
                matches!(refused, Err(StoreError::Newer { .. })),
                "{content}: {refused:?}"
            );
            assert_eq!(fs::read_to_string(file.path()).unwrap(), content);
            assert_eq!(listing(dir.path()), ["names.json"], "{content}");
        }
    }

    #[test]
    fn save_refuses_a_file_that_became_newer_after_load() {
        let dir = tempfile::tempdir().unwrap();
        let file = file_in(dir.path());
        file.save(&body(&["a"])).unwrap();
        assert_eq!(file.load().unwrap(), Some(body(&["a"])));

        // A later build, sharing the file, writes its own version.
        let newer = r#"{"version": 3, "items": [{"name": "a", "colour": "red"}]}"#;
        fs::write(file.path(), newer).unwrap();

        let refused = file.save(&body(&["a", "b"]));
        assert!(
            matches!(refused, Err(StoreError::Newer { found: 3, .. })),
            "{refused:?}"
        );
        assert_eq!(fs::read_to_string(file.path()).unwrap(), newer);
        assert_eq!(listing(dir.path()), ["names.json"]);
    }

    #[test]
    fn a_file_without_a_usable_version_is_moved_aside() {
        for content in [
            "{ not json",
            "[]",
            r#"{"items": []}"#,
            r#"{"version": 0, "items": []}"#,
            r#"{"version": -1, "items": []}"#,
            r#"{"version": "1", "items": []}"#,
            r#"{"version": 1.5, "items": []}"#,
            r#"{"version": null, "items": []}"#,
            // A usable version whose body does not parse as that version.
            r#"{"version": 2, "items": "not a list"}"#,
            r#"{"version": 1, "names": "not a list"}"#,
        ] {
            let dir = tempfile::tempdir().unwrap();
            let file = file_in(dir.path());
            fs::write(file.path(), content).unwrap();

            let loaded = file.load();
            assert!(
                matches!(loaded, Err(StoreError::Corrupt(_))),
                "{content}: {loaded:?}"
            );
            let left = listing(dir.path());
            assert_eq!(left.len(), 1, "{content}: {left:?}");
            assert!(left[0].starts_with("names.json.corrupt-"), "{left:?}");
            assert_eq!(
                fs::read_to_string(dir.path().join(&left[0])).unwrap(),
                content
            );
            assert_eq!(
                file.load().unwrap(),
                None,
                "{content}: the next load is empty"
            );
        }
    }

    #[test]
    fn save_writes_over_a_missing_older_equal_or_unreadable_file() {
        for content in [
            None,
            Some(r#"{"version": 1, "names": ["old"]}"#),
            Some(r#"{"version": 2, "items": [{"name": "old"}]}"#),
            Some("{ not json"),
            Some(r#"{"version": 0, "items": []}"#),
            Some(r#"{"version": 2, "items": "not a list"}"#),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let file = file_in(dir.path());
            if let Some(c) = content {
                fs::write(file.path(), c).unwrap();
            }
            file.save(&body(&["new"])).unwrap();
            assert_eq!(file.load().unwrap(), Some(body(&["new"])), "{content:?}");
            assert_eq!(listing(dir.path()), ["names.json"], "{content:?}");
        }
    }

    #[test]
    fn a_read_error_before_save_is_returned_and_nothing_is_written() {
        let dir = tempfile::tempdir().unwrap();
        let file = file_in(dir.path());
        fs::create_dir(file.path()).unwrap();

        let err = file.save(&body(&["a"])).unwrap_err();
        assert!(
            matches!(err, StoreError::Io { action: "read", .. }),
            "{err:?}"
        );
        assert!(file.path().is_dir());
        assert_eq!(listing(dir.path()), ["names.json"]);
        assert_eq!(listing(file.path()), Vec::<String>::new());
    }

    #[test]
    fn a_missing_file_loads_as_none() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(file_in(dir.path()).load().unwrap(), None);
    }
}
