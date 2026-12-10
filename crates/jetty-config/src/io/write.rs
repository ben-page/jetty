//! Writing setting edits back to the config file, batched, atomically and
//! comment-preserving: the lock, the read, the pure [`edit_text`] and the
//! atomic replace.

use std::ffi::OsString;
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::ConfigError;
use crate::schema::{SettingChange, SettingEdit, edit_text};

/// Sets one value in the config file; see [`write_settings`].
///
/// # Errors
/// As [`write_settings`].
pub fn write_setting(path: &Path, change: &SettingChange) -> Result<(), ConfigError> {
    write_settings(path, &[change.edit()])
}

/// Applies every edit in one read, one check and one atomic write, keeping
/// everything else byte for byte.
///
/// A missing file is an empty document. The file is replaced atomically (a
/// temp file in the target's directory, then `rename`); a symlinked config
/// file stays a link and its target changes, but a hard-linked file is replaced
/// by a new inode (the hard link stops being shared). The edit itself is
/// [`edit_text`]; if it is refused, nothing is written.
///
/// Two writers keep both edits. Every Jetty writer (each window's process and
/// the tray) holds the config file's lock from the read to the rename: a
/// hidden `.<name>.jetty-lock` beside the file that is replaced (a symlink's
/// target), created when missing and never deleted. The wait for it is
/// bounded by 2 s. Where the lock cannot be taken for a reason other than
/// another writer (a file system without locks), the write goes on unlocked,
/// guarded by the re-read alone. A program that does not take the lock (an
/// editor) can still save between the read and the rename: the file is read
/// again just before the rename, and if it changed the edits are applied to
/// the new text (a deleted file is an empty document again), up to three
/// times; then the write fails and nothing is written.
///
/// It blocks the calling thread for the lock wait and the file work.
///
/// # Errors
/// As [`edit_text`], and [`ConfigError::Io`] if reading or writing fails, the
/// lock is not free within the bound, or the file changes on every attempt.
pub fn write_settings(path: &Path, edits: &[SettingEdit]) -> Result<(), ConfigError> {
    write_settings_with(path, edits, LOCK_WAIT, || {})
}

/// The longest a writer waits for another writer's lock. A writer holds it
/// for a read, two parses and a temp write with `fsync`: milliseconds, or a
/// few hundred on a slow disk. Writers are people saving settings (a window's
/// Save, a menu choice, the tray), so more than two queue rarely; 2 s covers
/// several slow ones, and is short enough that a writer that hangs while
/// holding the lock costs a Save a short, visible wait, not a stuck thread.
const LOCK_WAIT: Duration = Duration::from_secs(2);

/// How often a waiting writer tries the lock again: short against a hold of
/// milliseconds, and 200 tries at most in [`LOCK_WAIT`].
const LOCK_POLL: Duration = Duration::from_millis(10);

/// How many times the edits are applied to a fresh text before the write
/// gives up. Each retry means another program saved inside the few
/// milliseconds between a read and the rename; three in a row means something
/// rewrites the file continuously, and a visible error beats spinning.
const ATTEMPTS: usize = 3;

/// [`write_settings`], with the lock's bound and a step (`between`) run after
/// each read and before the re-read: the tests' seam. Production passes
/// [`LOCK_WAIT`] and a no-op.
fn write_settings_with(
    path: &Path,
    edits: &[SettingEdit],
    lock_wait: Duration,
    mut between: impl FnMut(),
) -> Result<(), ConfigError> {
    let io_err = |source| ConfigError::Io {
        path: path.to_owned(),
        source,
    };
    // Released when dropped, on every return.
    let _lock = lock(path, lock_wait).map_err(io_err)?;
    let mut text = read_text(path).map_err(io_err)?;
    for _ in 0..ATTEMPTS {
        let out = edit_text(path, &text, edits)?;
        if out == text {
            return Ok(());
        }
        between();
        let now = read_text(path).map_err(io_err)?;
        if now == text {
            // A program that does not take the lock can still save between
            // this read and the rename (the temp write and its `fsync`); its
            // save is then lost. Accepted: the gap is that write, not the
            // whole edit.
            return replace_file(path, out.as_bytes()).map_err(io_err);
        }
        text = now;
    }
    Err(io_err(io::Error::new(
        io::ErrorKind::ResourceBusy,
        "the config file changed during every attempt to save settings; nothing was saved",
    )))
}

/// The config file's text; a missing file is empty.
fn read_text(path: &Path) -> io::Result<String> {
    match fs::read_to_string(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        other => other,
    }
}

/// Takes the lock of the config file at `path`, waiting up to `wait` for
/// another writer to let go; the lock is held until the returned file is
/// dropped.
///
/// Only contention waits. When the lock cannot be taken for any other reason
/// (the lock file cannot be resolved, created or opened, or locking fails:
/// `ENOLCK` on a mount without lock support, `Unsupported`, anything else),
/// it gives `None` and the write goes on unlocked, guarded only by the re-read
/// before the rename, as a file system without locks allows. A directory that
/// cannot be written then fails in the replace, with its own error.
///
/// # Errors
/// `TimedOut` if another writer still holds the lock after `wait`.
fn lock(path: &Path, wait: Duration) -> io::Result<Option<fs::File>> {
    let Some(file) = open_lock(path) else {
        return Ok(None);
    };
    let deadline = Instant::now() + wait;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(Some(file)),
            Err(fs::TryLockError::WouldBlock) => {}
            Err(fs::TryLockError::Error(_)) => return Ok(None),
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!(
                    "another Jetty window or the tray is still saving settings after {} s; \
                     nothing was saved",
                    wait.as_secs_f32()
                ),
            ));
        }
        std::thread::sleep(LOCK_POLL.min(left));
    }
}

/// The lock file of the config file at `path`, created if missing; `None` if
/// it cannot be resolved, created or opened.
fn open_lock(path: &Path) -> Option<fs::File> {
    let lock = lock_path(path).ok()?;
    fs::create_dir_all(dir_of(&lock)).ok()?;
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create(true).truncate(false);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    opts.open(&lock).ok()
}

/// The lock file of the config file at `path`: `.<name>.jetty-lock` beside
/// the file that is replaced (a symlink's target), a name the watcher's
/// file-name filter cannot mistake for the config file.
pub(crate) fn lock_path(path: &Path) -> io::Result<PathBuf> {
    let target = target_of(path)?;
    let name = target
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no file name"))?;
    let mut lock = OsString::from(".");
    lock.push(name);
    lock.push(".jetty-lock");
    Ok(dir_of(&target).join(lock))
}

/// The file a write to `path` replaces: a symlink's target, else `path`.
fn target_of(path: &Path) -> io::Result<PathBuf> {
    if fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        fs::canonicalize(path)
    } else {
        Ok(path.to_owned())
    }
}

/// The directory holding `file` (`.` for a bare name).
fn dir_of(file: &Path) -> PathBuf {
    match file.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_owned(),
        _ => PathBuf::from("."),
    }
}

/// Writes `bytes` to `path` (or the file a symlink there points to) through a
/// temp file in the same directory and a `rename`, keeping the permission bits.
fn replace_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let target = target_of(path)?;
    let dir = dir_of(&target);
    fs::create_dir_all(&dir)?;
    let name = target
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no file name"))?;
    // A name the watcher's file-name filter cannot mistake for the config file.
    let mut tmp_name = OsString::from(".");
    tmp_name.push(name);
    tmp_name.push(format!(
        ".jetty-write-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let tmp = dir.join(tmp_name);
    let result = write_temp(&tmp, bytes, fs::metadata(&target).ok())
        .and_then(|()| fs::rename(&tmp, &target));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn write_temp(tmp: &Path, bytes: &[u8], existing: Option<fs::Metadata>) -> io::Result<()> {
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    let mut f = opts.open(tmp)?;
    if let Some(m) = existing {
        f.set_permissions(m.permissions())?;
    }
    f.write_all(bytes)?;
    f.sync_all()
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::time::Instant;

    use super::*;
    use crate::schema::test_support::{edit, loaded, scroll};
    use crate::schema::{COMMENTED, SettingValue};

    fn file(dir: &tempfile::TempDir, text: &str) -> PathBuf {
        let p = dir.path().join("config.toml");
        fs::write(&p, text).unwrap();
        p
    }

    /// The names in `dir`, sorted.
    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    /// What a write leaves beside `config.toml`: the file and its lock.
    const LEFT: [&str; 2] = [".config.toml.jetty-lock", "config.toml"];

    #[test]
    fn the_write_settings_doc_states_the_constants() {
        // The doc is the `///` lines above `write_settings`, joined with
        // spaces so a phrase wrapped across lines still matches.
        let src = include_str!("write.rs");
        let end = src.find("pub fn write_settings(").unwrap();
        let doc = src[..end]
            .lines()
            .rev()
            .skip(1)
            .take_while(|l| l.starts_with("///"))
            .map(|l| l.trim_start_matches("///").trim())
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<Vec<_>>()
            .join(" ");
        let words = ["zero", "one", "two", "three", "four", "five"];
        for needle in [
            format!("bounded by {} s", LOCK_WAIT.as_secs()),
            format!("up to {} times", words[ATTEMPTS]),
        ] {
            assert!(doc.contains(&needle), "the doc lacks {needle:?}: {doc}");
        }
    }

    #[test]
    fn write_creates_missing_file_and_table() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("sub").join("config.toml");
        write_setting(&p, &scroll()).unwrap();
        assert_eq!(
            fs::read_to_string(&p).unwrap(),
            "[tabs]\nstyle = \"scroll\"\n"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&p).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
    }

    #[test]
    fn write_keeps_permission_bits_of_an_existing_file() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dir = tempfile::tempdir().unwrap();
            let p = file(&dir, "");
            fs::set_permissions(&p, fs::Permissions::from_mode(0o644)).unwrap();
            write_setting(&p, &scroll()).unwrap();
            assert_eq!(
                fs::metadata(&p).unwrap().permissions().mode() & 0o777,
                0o644
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn write_follows_symlink_and_keeps_it() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real");
        fs::create_dir(&real).unwrap();
        let target = real.join("jetty.toml");
        fs::write(&target, "[tabs]\nstyle = \"wrap\"\n").unwrap();
        let link = dir.path().join("config.toml");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        write_setting(&link, &scroll()).unwrap();
        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(
            fs::read_to_string(&target).unwrap(),
            "[tabs]\nstyle = \"scroll\"\n"
        );
        // No temp file is left behind, and the lock sits beside the target.
        assert_eq!(names(&real), [".jetty.toml.jetty-lock", "jetty.toml"]);
        assert_eq!(names(dir.path()), ["config.toml", "real"]);
    }

    #[test]
    fn write_refuses_a_file_that_does_not_parse() {
        let dir = tempfile::tempdir().unwrap();
        let p = file(&dir, "[font\nsize_px = \n");
        let err = write_setting(&p, &scroll()).unwrap_err();
        assert!(matches!(err, ConfigError::Parse { .. }), "{err:?}");
        assert_eq!(fs::read_to_string(&p).unwrap(), "[font\nsize_px = \n");
    }

    #[test]
    fn write_refuses_a_result_the_loader_rejects() {
        let dir = tempfile::tempdir().unwrap();
        let p = file(&dir, "");
        let err = write_setting(&p, &SettingChange::FontSize(500.0)).unwrap_err();
        assert!(matches!(err, ConfigError::Invalid { .. }), "{err:?}");
        assert_eq!(fs::read_to_string(&p).unwrap(), "");
        assert_eq!(names(dir.path()), LEFT);
    }

    /// `edits` written to `p`, with `between` run after each read.
    fn write_between(
        p: &Path,
        edits: &[SettingEdit],
        between: impl FnMut(),
    ) -> Result<(), ConfigError> {
        write_settings_with(p, edits, LOCK_WAIT, between)
    }

    /// `step`, run on the first call only.
    fn once(mut step: impl FnMut()) -> impl FnMut() {
        let mut done = false;
        move || {
            if !done {
                done = true;
                step();
            }
        }
    }

    #[test]
    fn a_save_landing_mid_write_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let size = || [edit("font.size_px", Some(SettingValue::Float(16.0)))];
        let read = |p: &Path| fs::read_to_string(p).unwrap();

        // Another program saves another key between the read and the replace.
        let p = file(&dir, COMMENTED);
        let theirs =
            "# mine\nscrollback_lines = 700 # lines\n\n[font]\nfamily = \"Fira Code\" # good\n";
        write_between(&p, &size(), once(|| fs::write(&p, theirs).unwrap())).unwrap();
        assert_eq!(read(&p), format!("{theirs}size_px = 16.0\n"));
        assert_eq!(names(dir.path()), LEFT);

        // It saves the same key: the Jetty edit wins, its other keys stay.
        let p = file(&dir, COMMENTED);
        let theirs = "[font]\nsize_px = 12.0 # theirs\n\n[tabs]\nstyle = \"wrap\"\n";
        write_between(&p, &size(), once(|| fs::write(&p, theirs).unwrap())).unwrap();
        assert_eq!(
            read(&p),
            "[font]\nsize_px = 16.0 # theirs\n\n[tabs]\nstyle = \"wrap\"\n"
        );

        // It leaves a file that is not TOML: refused, and the file is theirs.
        let p = file(&dir, COMMENTED);
        let err =
            write_between(&p, &size(), once(|| fs::write(&p, "[font\n").unwrap())).unwrap_err();
        assert!(matches!(err, ConfigError::Parse { .. }), "{err:?}");
        assert_eq!(read(&p), "[font\n");
        assert_eq!(names(dir.path()), LEFT);

        // It deletes the file: the edits apply to the empty document.
        let p = file(&dir, COMMENTED);
        write_between(&p, &size(), once(|| fs::remove_file(&p).unwrap())).unwrap();
        assert_eq!(read(&p), "[font]\nsize_px = 16.0\n");

        // It changes the file on every attempt: an error, and nothing written.
        let p = file(&dir, COMMENTED);
        let mut n = 0;
        let err = write_between(&p, &size(), || {
            n += 1;
            fs::write(&p, format!("scrollback_lines = {n}\n")).unwrap();
        })
        .unwrap_err();
        assert!(
            matches!(&err, ConfigError::Io { path, source }
                if path == &p && source.kind() == io::ErrorKind::ResourceBusy),
            "{err:?}"
        );
        assert_eq!(n, ATTEMPTS);
        assert_eq!(read(&p), format!("scrollback_lines = {ATTEMPTS}\n"));
        assert_eq!(names(dir.path()), LEFT);
    }

    #[test]
    fn two_writers_keep_both_edits() {
        const ROUNDS: u32 = 10;
        type Value = fn(u32) -> SettingValue;
        let keys: [(&'static str, Value); 4] = [
            ("scrollback_lines", |i| {
                SettingValue::Int(1000 + i64::from(i))
            }),
            ("font.size_px", |i| SettingValue::Float(10.0 + f64::from(i))),
            ("activity_panel.width_px", |i| {
                SettingValue::Float(200.0 + f64::from(i))
            }),
            ("window.opacity", |i| {
                SettingValue::Float(f64::from(50 + i) / 100.0)
            }),
        ];
        let dir = tempfile::tempdir().unwrap();
        let p = file(&dir, COMMENTED);
        // Each thread stands for one Jetty process writing its own key. The
        // lock is not fair (a writer that lets go often takes it straight
        // back), so the last thread may wait out every other write, each with
        // an `fsync`. This test's claim is that no edit is lost; a bound well
        // above `LOCK_WAIT` keeps a slow disk from turning it into a timeout.
        // The bound itself is `a_held_lock_ends_in_an_error`'s.
        std::thread::scope(|s| {
            for (key, value) in keys {
                let p = &p;
                s.spawn(move || {
                    for i in 1..=ROUNDS {
                        let edits = [edit(key, Some(value(i)))];
                        write_settings_with(p, &edits, Duration::from_secs(30), || {}).unwrap();
                    }
                });
            }
        });
        let text = fs::read_to_string(&p).unwrap();
        let s = loaded(&text);
        assert_eq!(s.scrollback_lines, 1010, "{text}");
        assert!((s.font.size_px - 20.0).abs() < 1e-4, "{text}");
        assert!((s.activity_panel.width_px - 210.0).abs() < 1e-4, "{text}");
        assert!((s.window.opacity - 0.6).abs() < 1e-4, "{text}");
        assert!(text.starts_with("# mine\n"), "{text}");
        assert_eq!(names(dir.path()), LEFT);
    }

    #[test]
    fn a_held_lock_ends_in_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let p = file(&dir, COMMENTED);
        let lock = lock_path(&p).unwrap();
        assert_eq!(lock, dir.path().join(".config.toml.jetty-lock"));
        let held = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&lock)
            .unwrap();
        held.lock().unwrap();

        // A short bound keeps the test short; the production one is LOCK_WAIT.
        let wait = Duration::from_millis(200);
        let start = Instant::now();
        let err = write_settings_with(&p, &[scroll().edit()], wait, || {}).unwrap_err();
        assert!(start.elapsed() >= wait);
        assert!(
            matches!(&err, ConfigError::Io { path, source }
                if path == &p && source.kind() == io::ErrorKind::TimedOut),
            "{err:?}"
        );
        assert!(err.to_string().contains("saving settings"), "{err}");
        assert_eq!(fs::read_to_string(&p).unwrap(), COMMENTED);

        // The holder lets go inside the bound: the write waits, then lands.
        let start = Instant::now();
        let holder = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            drop(held);
        });
        write_settings(&p, &[scroll().edit()]).unwrap();
        assert!(start.elapsed() >= Duration::from_millis(100));
        holder.join().unwrap();
        assert!(
            fs::read_to_string(&p)
                .unwrap()
                .contains("style = \"scroll\"")
        );
        // The lock file is left in place.
        assert_eq!(names(dir.path()), LEFT);
    }

    #[test]
    fn a_lock_that_cannot_be_taken_still_saves() {
        // A directory where the lock file goes: the lock cannot be opened, as
        // on a file system without locks. The write goes on unlocked,
        // guarded by the re-read.
        let dir = tempfile::tempdir().unwrap();
        let p = file(&dir, COMMENTED);
        fs::create_dir(lock_path(&p).unwrap()).unwrap();
        write_setting(&p, &scroll()).unwrap();
        assert_eq!(
            fs::read_to_string(&p).unwrap(),
            format!("{COMMENTED}\n[tabs]\nstyle = \"scroll\"\n")
        );
        // The re-read still keeps another program's save.
        let theirs = "scrollback_lines = 700\n";
        let size = [edit("font.size_px", Some(SettingValue::Float(16.0)))];
        write_between(&p, &size, once(|| fs::write(&p, theirs).unwrap())).unwrap();
        assert_eq!(
            fs::read_to_string(&p).unwrap(),
            format!("{theirs}\n[font]\nsize_px = 16.0\n")
        );
        assert!(lock_path(&p).unwrap().is_dir());
        assert_eq!(names(dir.path()), LEFT);
    }

    #[test]
    fn write_saves_beside_an_error_elsewhere_and_keeps_its_text() {
        let dir = tempfile::tempdir().unwrap();
        let text = "[keys]\nnew_tab = \"ctrl+\" # bad\n";
        let p = file(&dir, text);
        write_setting(&p, &scroll()).unwrap();
        assert_eq!(
            fs::read_to_string(&p).unwrap(),
            format!("{text}\n[tabs]\nstyle = \"scroll\"\n")
        );
    }

    #[test]
    fn a_failing_batch_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let p = file(&dir, COMMENTED);
        let err = write_settings(
            &p,
            &[
                edit("font.size_px", Some(SettingValue::Float(16.0))),
                edit("default_profile", Some(SettingValue::Str("nope".into()))),
            ],
        )
        .unwrap_err();
        assert!(matches!(err, ConfigError::Invalid { .. }), "{err:?}");
        assert_eq!(fs::read_to_string(&p).unwrap(), COMMENTED);
        assert_eq!(names(dir.path()), LEFT);
    }

    #[test]
    fn removing_a_missing_key_does_not_rewrite_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let p = file(&dir, COMMENTED);
        #[cfg(unix)]
        let inode = std::os::unix::fs::MetadataExt::ino(&fs::metadata(&p).unwrap());
        write_settings(
            &p,
            &[edit("font.size_px", None), edit("nothing.here", None)],
        )
        .unwrap();
        write_settings(&p, &[edit("emoji_font", None)]).unwrap();
        assert_eq!(fs::read_to_string(&p).unwrap(), COMMENTED);
        // A rewrite renames a temp file over the config file: a new inode.
        #[cfg(unix)]
        assert_eq!(
            std::os::unix::fs::MetadataExt::ino(&fs::metadata(&p).unwrap()),
            inode,
            "the file was rewritten"
        );
    }

    #[test]
    fn a_missing_file_is_an_empty_document() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("config.toml");
        write_settings(&p, &[edit("scrollback_lines", None)]).unwrap();
        assert!(!p.exists(), "a no-op edit creates no file");
    }
}
