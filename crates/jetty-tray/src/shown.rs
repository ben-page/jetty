//! The record of the notifications on screen, so the next helper closes what this one left (issue #357).
//!
//! A helper that ends abnormally (a crash, a lost bus connection) leaves its notifications on screen, and the helper
//! the server starts next does not know their ids: a click on one does nothing and nothing withdraws it. So every
//! notification shown is recorded, with the server that gave its id, and forgotten when it is closed; the next
//! helper's first call (at its start) closes whatever the record still names, each at its own server, and clears it.
//!
//! [`RecordingNotifier`] wraps the real [`Notifier`] and keeps the [`ShownRecord`]; [`FileShown`] keeps the record in
//! the folder the binary names, one file per helper process: two helpers overlap at a server handover (the old one
//! still closing while the new one shows), and each writes only its own file, so neither erases the other's entries
//! (issue #359).

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::TrayError;
use crate::model::{Notification, Shown};
use crate::ports::{Notifier, ShownStore};

/// The most notifications recorded; the oldest are dropped first.
const MAX_ENTRIES: usize = 128;
/// The longest record file read (and written); anything longer is not ours.
const MAX_FILE: usize = 16 * 1024;
/// The most names in the record folder looked at; more are not ours.
const MAX_FILES: usize = 256;
/// The suffix of a record file being written.
const TMP: &str = ".tmp";

/// One process for the life of the machine: its pid and when it started (in clock ticks since boot).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ProcessKey {
    /// The process id.
    pub pid: u32,
    /// When the process started; a reused pid has a later start.
    pub started: u64,
}

impl ProcessKey {
    /// The record file name of this process: `<pid>-<started>`.
    fn file_name(self) -> String {
        format!("{}-{}", self.pid, self.started)
    }

    /// The process a record file name names, and whether the file is one being written (`<pid>-<started>.tmp`).
    fn of_file(name: &str) -> Option<(Self, bool)> {
        let (key, tmp) = match name.strip_suffix(TMP) {
            Some(key) => (key, true),
            None => (name, false),
        };
        let (pid, started) = key.split_once('-')?;
        let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        if !digits(pid) || !digits(started) {
            return None;
        }
        let key = Self {
            pid: pid.parse().ok()?,
            started: started.parse().ok()?,
        };
        Some((key, tmp))
    }
}

/// The record kept in a folder, one file per helper process: the [`ShownStore`] the binary supplies. Each file is
/// one `<server> <id>` per line, oldest first, named by its process ([`ProcessKey`]).
pub struct FileShown {
    dir: PathBuf,
    /// This process: it writes only its own file.
    me: ProcessKey,
    /// Whether a process is still running; the records of the others are taken over.
    alive: Box<dyn Fn(ProcessKey) -> bool + Send>,
}

impl std::fmt::Debug for FileShown {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FileShown")
            .field("dir", &self.dir)
            .field("me", &self.me)
            .finish_non_exhaustive()
    }
}

impl FileShown {
    /// The store of process `me` in the folder `dir`; `alive` tells whether a process still runs.
    pub fn new(
        dir: impl Into<PathBuf>,
        me: ProcessKey,
        alive: impl Fn(ProcessKey) -> bool + Send + 'static,
    ) -> Self {
        Self {
            dir: dir.into(),
            me,
            alive: Box::new(alive),
        }
    }

    fn own_file(&self) -> PathBuf {
        self.dir.join(self.me.file_name())
    }

    /// The files of helpers that are gone, the oldest helper's first (a file being written last among its own):
    /// each its path and whether it is a record (not one being written). Names that are not a helper's file, and
    /// anything but a plain file, are left alone.
    fn dead_files(&self) -> Vec<(PathBuf, bool)> {
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        let mut dead: Vec<(ProcessKey, bool, PathBuf)> = entries
            .take(MAX_FILES)
            .filter_map(Result::ok)
            .filter_map(|e| {
                let (key, tmp) = ProcessKey::of_file(e.file_name().to_str()?)?;
                let plain = e.file_type().is_ok_and(|t| t.is_file());
                (plain && key != self.me && !(self.alive)(key)).then(|| (key, tmp, e.path()))
            })
            .collect();
        dead.sort_by_key(|(key, tmp, _)| (key.started, key.pid, *tmp));
        dead.into_iter().map(|(_, tmp, p)| (p, !tmp)).collect()
    }
}

/// The entries of the record file at `path`; none when it is unreadable or too long. Lines that are not
/// `<server> <id>` (a server without whitespace, an id that fits `u32`) are skipped.
fn read_record(path: &Path) -> Vec<(u32, String)> {
    let text = match std::fs::metadata(path) {
        Ok(m) if m.len() <= MAX_FILE as u64 => std::fs::read_to_string(path).unwrap_or_default(),
        Ok(_) => {
            tracing::warn!(path = %path.display(), "a tray notification record is too long; ignoring it");
            String::new()
        }
        Err(_) => String::new(),
    };
    text.lines().filter_map(parse_line).collect()
}

impl ShownStore for FileShown {
    /// The entries recorded by helpers that are gone, the oldest helper's (by start) first, taken over: saved as this process's own
    /// record, then their files deleted, so a crash at any point leaves them to the helper after. A dead helper's
    /// files are kept when its entries could not be saved. Two helpers starting together may both take a record
    /// over; each then closes it, which is harmless.
    fn load(&self) -> Vec<(u32, String)> {
        let dead = self.dead_files();
        let taken: Vec<_> = dead
            .iter()
            .filter(|(_, record)| *record)
            .flat_map(|(path, _)| read_record(path))
            .collect();
        if !taken.is_empty()
            && let Err(e) = self.save(&taken)
        {
            tracing::warn!(error = %e, "a dead tray helper's notification record could not be taken over");
            return taken;
        }
        for (path, _) in &dead {
            if let Err(e) = std::fs::remove_file(path) {
                tracing::debug!(error = %e, path = %path.display(), "a dead tray helper's record was not deleted");
            }
        }
        taken
    }

    /// Records `shown` in this process's file, creating the folder (private): written to a temporary file beside
    /// it, then renamed over it, so a crash never leaves half a file. An empty record deletes the file. An entry
    /// whose server the format cannot hold (empty, or with whitespace) is left out, and the oldest entries are
    /// left out as needed to keep the file short enough to be read back.
    ///
    /// # Errors
    /// [`TrayError::Io`] when the folder, the temporary file, the rename or the delete fails.
    fn save(&self, shown: &[(u32, String)]) -> Result<(), TrayError> {
        let path = self.own_file();
        let mut lines: VecDeque<String> = shown
            .iter()
            .filter(|(_, server)| representable(server))
            .map(|(id, server)| format!("{server} {id}\n"))
            .collect();
        let mut len: usize = lines.iter().map(String::len).sum();
        while len > MAX_FILE {
            len -= lines.pop_front().map_or(0, |l| l.len());
        }
        if lines.is_empty() {
            return match std::fs::remove_file(&path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
                _ => Ok(()),
            };
        }
        let text: String = lines.into_iter().collect();
        jetty_platform::create_private_dir_all(&self.dir)?;
        // One name per process is enough: every save goes through the record's lock.
        let tmp = self.dir.join(format!("{}{TMP}", self.me.file_name()));
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, &path).inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })?;
        Ok(())
    }
}

/// Whether the record file can hold `server`: it is the line's first word.
fn representable(server: &str) -> bool {
    !server.is_empty() && !server.contains(char::is_whitespace)
}

/// The entry a record line names, if it is `<server> <id>`.
fn parse_line(line: &str) -> Option<(u32, String)> {
    let (server, id) = line.split_once(' ')?;
    if !representable(server) || !id.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((id.parse().ok()?, server.to_owned()))
}

/// The record of the notifications on screen, shared by every [`RecordingNotifier`] on it (its clones are the same
/// record): a retired client's worker may still be closing while the new client's shows.
#[derive(Clone)]
pub struct ShownRecord {
    state: Arc<Mutex<RecordState>>,
}

/// What the record's lock guards.
struct RecordState {
    store: Box<dyn ShownStore>,
    /// The notifications on screen, oldest first: each its id and the server that gave it.
    shown: VecDeque<(u32, String)>,
    /// Whether the entries read at the start have been taken to close.
    cleaned: bool,
}

impl std::fmt::Debug for ShownRecord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let state = self.lock();
        f.debug_struct("ShownRecord")
            .field("shown", &state.shown)
            .field("cleaned", &state.cleaned)
            .finish_non_exhaustive()
    }
}

impl ShownRecord {
    /// The record kept by `store`, starting from what it holds (the newest 128): those are what a
    /// previous helper left on screen, closed by the first notification call through any notifier on the record.
    pub fn new(store: Box<dyn ShownStore>) -> Self {
        let mut shown: VecDeque<_> = store.load().into();
        while shown.len() > MAX_ENTRIES {
            shown.pop_front();
        }
        Self {
            state: Arc::new(Mutex::new(RecordState {
                store,
                shown,
                cleaned: false,
            })),
        }
    }

    /// Forgets the notification `id` that `server` gave (it closed); nothing if the record does not name it.
    pub fn forget(&self, id: u32, server: &str) {
        let mut state = self.lock();
        let before = state.shown.len();
        state.shown.retain(|(i, s)| !(*i == id && s == server));
        if state.shown.len() != before {
            state.save();
        }
    }

    /// Records the notification `id` that `server` gave, dropping the oldest beyond [`MAX_ENTRIES`].
    fn remember(&self, id: u32, server: &str) {
        let mut state = self.lock();
        state.shown.retain(|(i, s)| !(*i == id && s == server));
        state.shown.push_back((id, server.to_owned()));
        while state.shown.len() > MAX_ENTRIES {
            state.shown.pop_front();
        }
        state.save();
    }

    /// The entries the previous helper left, taken out of the record, the first time it is asked; empty after.
    fn take_left_over(&self) -> Vec<(u32, String)> {
        let mut state = self.lock();
        if state.cleaned {
            return Vec::new();
        }
        state.cleaned = true;
        let left: Vec<_> = state.shown.drain(..).collect();
        if !left.is_empty() {
            state.save();
        }
        left
    }

    fn lock(&self) -> MutexGuard<'_, RecordState> {
        // A panic while the lock was held leaves the entries a valid list (each change is one step, the save
        // reads them only), so the record carries on rather than taking the notifier down with it.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl RecordState {
    /// Saves the entries; a failure is logged (the record is a best effort, never a reason to fail a call).
    fn save(&self) {
        let shown: Vec<_> = self.shown.iter().cloned().collect();
        if let Err(e) = self.store.save(&shown) {
            tracing::warn!(error = %e, "the tray's notification record could not be saved");
        }
    }
}

/// A `Notifier` that keeps a [`ShownRecord`] of what `inner` shows: a show is recorded, a close forgets it. Its
/// first call (the first through any notifier on the record; the worker's first is `body_markup`, at every client
/// start) first closes what the record held at the start, each at its own server.
///
/// The record's lock is never held across a call to `inner`, which may block for seconds.
#[derive(Debug)]
pub struct RecordingNotifier<N: Notifier> {
    inner: N,
    record: ShownRecord,
}

impl<N: Notifier> RecordingNotifier<N> {
    /// A notifier that shows and closes through `inner` and keeps `record`.
    pub fn new(inner: N, record: ShownRecord) -> Self {
        Self { inner, record }
    }

    /// Closes what the previous helper left on screen, once per record; a failure is logged (the server may have
    /// gone, or the user closed it).
    fn close_left_over(&self) {
        for (id, server) in self.record.take_left_over() {
            if let Err(e) = self.inner.close(id, &server) {
                tracing::debug!(error = %e, id, server, "a notification left on screen could not be closed");
            }
        }
    }
}

impl<N: Notifier> Notifier for RecordingNotifier<N> {
    fn body_markup(&self) -> Result<bool, TrayError> {
        self.close_left_over();
        self.inner.body_markup()
    }

    fn notify(&self, n: &Notification) -> Result<Shown, TrayError> {
        self.close_left_over();
        let shown = self.inner.notify(n)?;
        self.record.remember(shown.id, &shown.server);
        Ok(shown)
    }

    /// Closes the notification and forgets it whether or not the call succeeds; forgotten after the call, so a
    /// helper that dies during it leaves the next one the id.
    fn close(&self, id: u32, server: &str) -> Result<(), TrayError> {
        self.close_left_over();
        let result = self.inner.close(id, server);
        self.record.forget(id, server);
        result
    }
}

/// A notifier that is recorded when the helper has a [`ShownRecord`] and is `inner` as it is when it has none.
#[derive(Debug)]
pub enum MaybeRecording<N: Notifier> {
    /// Shows are recorded.
    Recording(RecordingNotifier<N>),
    /// No record: calls go straight to the notifier.
    Plain(N),
}

impl<N: Notifier> MaybeRecording<N> {
    /// `inner`, recording into `record` when there is one.
    pub fn new(inner: N, record: Option<&ShownRecord>) -> Self {
        match record {
            Some(r) => Self::Recording(RecordingNotifier::new(inner, r.clone())),
            None => Self::Plain(inner),
        }
    }
}

impl<N: Notifier> Notifier for MaybeRecording<N> {
    fn body_markup(&self) -> Result<bool, TrayError> {
        match self {
            Self::Recording(n) => n.body_markup(),
            Self::Plain(n) => n.body_markup(),
        }
    }

    fn notify(&self, n: &Notification) -> Result<Shown, TrayError> {
        match self {
            Self::Recording(r) => r.notify(n),
            Self::Plain(p) => p.notify(n),
        }
    }

    fn close(&self, id: u32, server: &str) -> Result<(), TrayError> {
        match self {
            Self::Recording(n) => n.close(id, server),
            Self::Plain(n) => n.close(id, server),
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::TrayError;
    use crate::model::{Notification, Shown};
    use crate::ports::{Notifier, ShownStore};

    /// A store in memory; its clones share the entries.
    #[derive(Clone, Default)]
    struct MemStore(Arc<Mutex<Vec<(u32, String)>>>);

    impl MemStore {
        fn with(entries: &[(u32, &str)]) -> Self {
            let s = Self::default();
            *s.0.lock().unwrap() = entries.iter().map(|&(i, s)| (i, s.to_owned())).collect();
            s
        }

        fn entries(&self) -> Vec<(u32, String)> {
            self.0.lock().unwrap().clone()
        }
    }

    impl ShownStore for MemStore {
        fn load(&self) -> Vec<(u32, String)> {
            self.entries()
        }

        fn save(&self, shown: &[(u32, String)]) -> Result<(), TrayError> {
            *self.0.lock().unwrap() = shown.to_vec();
            Ok(())
        }
    }

    /// A store whose saves always fail.
    struct BrokenStore;

    impl ShownStore for BrokenStore {
        fn load(&self) -> Vec<(u32, String)> {
            vec![(3, ":1.5".into())]
        }

        fn save(&self, _: &[(u32, String)]) -> Result<(), TrayError> {
            Err(std::io::Error::other("disk full").into())
        }
    }

    /// A call the fake notifier saw.
    #[derive(Debug, Clone, PartialEq, Eq)]
    enum Call {
        Notify,
        Close(u32, String),
    }

    /// A notification service that logs its calls on `calls` (shared with its clones' logs when given one) and
    /// answers each show with the next id from `server`; `close` fails when `close_fails`.
    struct FakeNotifier {
        calls: Arc<Mutex<Vec<Call>>>,
        next: Arc<Mutex<u32>>,
        server: String,
        close_fails: bool,
    }

    impl FakeNotifier {
        fn new(server: &str) -> Self {
            Self {
                calls: Arc::default(),
                next: Arc::new(Mutex::new(100)),
                server: server.into(),
                close_fails: false,
            }
        }

        /// Another fake from `server` sharing this one's log and ids.
        fn sibling(&self, server: &str) -> Self {
            Self {
                calls: Arc::clone(&self.calls),
                next: Arc::clone(&self.next),
                server: server.into(),
                close_fails: false,
            }
        }

        fn calls(&self) -> Vec<Call> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl Notifier for FakeNotifier {
        fn body_markup(&self) -> Result<bool, TrayError> {
            Ok(true)
        }

        fn notify(&self, _: &Notification) -> Result<Shown, TrayError> {
            self.calls.lock().unwrap().push(Call::Notify);
            let mut next = self.next.lock().unwrap();
            *next += 1;
            Ok(Shown {
                id: *next,
                server: self.server.clone(),
            })
        }

        fn close(&self, id: u32, server: &str) -> Result<(), TrayError> {
            self.calls
                .lock()
                .unwrap()
                .push(Call::Close(id, server.into()));
            if self.close_fails {
                Err(std::io::Error::other("gone").into())
            } else {
                Ok(())
            }
        }
    }

    fn note() -> Notification {
        Notification {
            summary: "s".into(),
            body: "b".into(),
            urgency: 1,
            expiry: crate::model::Expiry::ServiceDefault,
        }
    }

    fn close(id: u32, server: &str) -> Call {
        Call::Close(id, server.into())
    }

    fn entry(id: u32, server: &str) -> (u32, String) {
        (id, server.into())
    }

    #[test]
    fn body_markup_closes_the_recorded_notifications_first() {
        let store = MemStore::with(&[(3, ":1.5")]);
        let fake = FakeNotifier::new(":1.5");
        let log = fake.sibling(":1.5");
        let n = RecordingNotifier::new(fake, ShownRecord::new(Box::new(store.clone())));
        assert!(n.body_markup().unwrap(), "body_markup passes through");
        assert_eq!(log.calls(), [close(3, ":1.5")], "the start cleans up");
        assert_eq!(store.entries(), [], "the record is cleared");
        let shown = n.notify(&note()).unwrap();
        assert_eq!(shown.id, 101);
        assert_eq!(
            log.calls(),
            [close(3, ":1.5"), Call::Notify],
            "once per record"
        );
        assert_eq!(
            store.entries(),
            [entry(101, ":1.5")],
            "the old entry is gone"
        );
        n.notify(&note()).unwrap();
        assert_eq!(
            log.calls(),
            [close(3, ":1.5"), Call::Notify, Call::Notify],
            "the cleanup runs once"
        );

        // A close as the first call cleans up first too.
        let store = MemStore::with(&[(3, ":1.5"), (4, ":1.6")]);
        let fake = FakeNotifier::new(":1.5");
        let log = fake.sibling(":1.5");
        let n = RecordingNotifier::new(fake, ShownRecord::new(Box::new(store.clone())));
        n.close(9, ":1.5").unwrap();
        assert_eq!(
            log.calls(),
            [close(3, ":1.5"), close(4, ":1.6"), close(9, ":1.5")]
        );
        assert_eq!(store.entries(), []);
    }

    #[test]
    fn a_recorded_notification_is_closed_at_its_own_server() {
        let store = MemStore::with(&[(3, ":1.5")]);
        let fake = FakeNotifier::new(":1.9");
        let log = fake.sibling(":1.9");
        let n = RecordingNotifier::new(fake, ShownRecord::new(Box::new(store.clone())));
        let shown = n.notify(&note()).unwrap();
        assert_eq!(shown.server, ":1.9");
        assert_eq!(log.calls(), [close(3, ":1.5"), Call::Notify]);
        assert_eq!(store.entries(), [entry(101, ":1.9")]);
    }

    #[test]
    fn a_show_is_recorded_and_a_close_forgets_it() {
        let store = MemStore::default();
        let record = ShownRecord::new(Box::new(store.clone()));
        let mut fake = FakeNotifier::new(":1.5");
        fake.close_fails = true;
        let n = RecordingNotifier::new(fake, record.clone());
        let a = n.notify(&note()).unwrap();
        let b = n.notify(&note()).unwrap();
        let c = n.notify(&note()).unwrap();
        assert_eq!(
            store.entries(),
            [
                entry(a.id, ":1.5"),
                entry(b.id, ":1.5"),
                entry(c.id, ":1.5")
            ]
        );
        // The same id at another server is another notification.
        n.close(a.id, ":1.6").unwrap_err();
        assert_eq!(store.entries().len(), 3);
        // A failed close forgets it all the same.
        n.close(a.id, ":1.5").unwrap_err();
        assert_eq!(store.entries(), [entry(b.id, ":1.5"), entry(c.id, ":1.5")]);
        // The record forgets one the service learned closed.
        record.forget(c.id, ":1.5");
        assert_eq!(store.entries(), [entry(b.id, ":1.5")]);
        record.forget(c.id, ":1.5");
        assert_eq!(store.entries(), [entry(b.id, ":1.5")]);
    }

    #[test]
    fn without_a_record_calls_pass_straight_through() {
        let store = MemStore::with(&[(3, ":1.5")]);
        let fake = FakeNotifier::new(":1.5");
        let log = fake.sibling(":1.5");
        let n = MaybeRecording::new(fake, None);
        n.notify(&note()).unwrap();
        n.close(9, ":1.5").unwrap();
        assert_eq!(log.calls(), [Call::Notify, close(9, ":1.5")]);
        assert_eq!(store.entries(), [entry(3, ":1.5")], "no record is touched");
        let record = ShownRecord::new(Box::new(store.clone()));
        let fake = FakeNotifier::new(":1.5");
        let log = fake.sibling(":1.5");
        let n = MaybeRecording::new(fake, Some(&record));
        n.notify(&note()).unwrap();
        assert_eq!(log.calls(), [close(3, ":1.5"), Call::Notify]);
    }

    #[test]
    fn a_save_error_does_not_fail_the_call() {
        let fake = FakeNotifier::new(":1.5");
        let log = fake.sibling(":1.5");
        let n = RecordingNotifier::new(fake, ShownRecord::new(Box::new(BrokenStore)));
        let shown = n.notify(&note()).unwrap();
        n.close(shown.id, &shown.server).unwrap();
        assert_eq!(
            log.calls(),
            [close(3, ":1.5"), Call::Notify, close(shown.id, ":1.5")]
        );
    }

    #[test]
    fn cleanup_runs_once_per_record() {
        let store = MemStore::with(&[(3, ":1.5")]);
        let record = ShownRecord::new(Box::new(store.clone()));
        let first = FakeNotifier::new(":1.5");
        let log = first.sibling(":1.5");
        let second = first.sibling(":1.5");
        let old = RecordingNotifier::new(first, record.clone());
        let new = RecordingNotifier::new(second, record);
        old.close(7, ":1.5").unwrap();
        new.notify(&note()).unwrap();
        old.notify(&note()).unwrap();
        assert_eq!(
            log.calls(),
            [
                close(3, ":1.5"),
                close(7, ":1.5"),
                Call::Notify,
                Call::Notify
            ]
        );
    }

    #[test]
    fn two_notifiers_share_one_record() {
        let store = MemStore::default();
        let record = ShownRecord::new(Box::new(store.clone()));
        let a_fake = FakeNotifier::new(":1.5");
        let b_fake = a_fake.sibling(":1.6");
        let a = RecordingNotifier::new(a_fake, record.clone());
        let b = RecordingNotifier::new(b_fake, record);
        let one = a.notify(&note()).unwrap();
        let two = b.notify(&note()).unwrap();
        assert_eq!(
            store.entries(),
            [entry(one.id, ":1.5"), entry(two.id, ":1.6")]
        );
        // One's close forgets what the other showed.
        b.close(one.id, ":1.5").unwrap();
        assert_eq!(store.entries(), [entry(two.id, ":1.6")]);
    }

    #[test]
    fn the_record_keeps_at_most_128() {
        let initial: Vec<(u32, String)> = (1..=200).map(|i| entry(i, ":1.1")).collect();
        let store = MemStore(Arc::new(Mutex::new(initial)));
        let fake = FakeNotifier::new(":1.5");
        let log = fake.sibling(":1.5");
        let n = RecordingNotifier::new(fake, ShownRecord::new(Box::new(store.clone())));
        for _ in 0..130 {
            n.notify(&note()).unwrap();
        }
        let closes: Vec<_> = log
            .calls()
            .into_iter()
            .filter(|c| matches!(c, Call::Close(..)))
            .collect();
        let newest: Vec<_> = (73..=200).map(|i| close(i, ":1.1")).collect();
        assert_eq!(closes, newest, "a record read is cut to its newest 128");
        let kept: Vec<_> = (103..=230).map(|i| entry(i, ":1.5")).collect();
        assert_eq!(store.entries(), kept, "the oldest are dropped");
    }

    /// A helper process for the file tests: pid `pid`, started at tick `pid * 10`.
    fn helper(pid: u32) -> ProcessKey {
        ProcessKey {
            pid,
            started: u64::from(pid) * 10,
        }
    }

    /// The processes alive, shared with the stores' liveness checks.
    #[derive(Clone, Default)]
    struct Alive(Arc<Mutex<Vec<ProcessKey>>>);

    impl Alive {
        fn of(pids: &[u32]) -> Self {
            let a = Self::default();
            *a.0.lock().unwrap() = pids.iter().map(|&p| helper(p)).collect();
            a
        }

        fn end(&self, pid: u32) {
            self.0.lock().unwrap().retain(|k| *k != helper(pid));
        }

        /// The store of helper `pid` in `dir`, which sees these processes alive.
        fn store(&self, dir: &Path, pid: u32) -> FileShown {
            let alive = self.clone();
            FileShown::new(dir, helper(pid), move |k| {
                alive.0.lock().unwrap().contains(&k)
            })
        }
    }

    /// The names in `dir`, sorted; none when it is missing.
    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn file_shown_keeps_one_file_per_helper() {
        let tmp = tempfile::tempdir().unwrap();
        // The folder may not exist yet.
        let dir = tmp.path().join("jetty").join("tray-shown");
        let alive = Alive::of(&[1]);
        let store = alive.store(&dir, 1);
        assert_eq!(store.load(), [], "a missing folder is an empty record");
        let shown = vec![entry(3, ":1.5"), entry(u32::MAX, ":1.12"), entry(0, ":1.5")];
        store.save(&shown).unwrap();
        assert_eq!(names(&dir), ["1-10"], "no temporary file is left behind");
        assert_eq!(
            std::fs::read_to_string(dir.join("1-10")).unwrap(),
            ":1.5 3\n:1.12 4294967295\n:1.5 0\n"
        );
        assert_eq!(store.load(), [], "its own record is not left over");
        store.save(&[]).unwrap();
        assert_eq!(
            names(&dir),
            Vec::<String>::new(),
            "an empty record is no file"
        );
        // A server the format cannot hold is not written.
        store
            .save(&[
                entry(1, ""),
                entry(2, "a b"),
                entry(3, "a\nb"),
                entry(4, ":1.5"),
            ])
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join("1-10")).unwrap(),
            ":1.5 4\n"
        );
        // What is written is always short enough to be read back: the newest entries are kept.
        let long = "x".repeat(255);
        let many: Vec<_> = (0..128).map(|i| entry(i, &long)).collect();
        store.save(&many).unwrap();
        assert!(std::fs::metadata(dir.join("1-10")).unwrap().len() <= 16 * 1024);
        alive.end(1);
        let back = alive.store(&dir, 2).load();
        assert!(!back.is_empty() && back.len() < 128, "{}", back.len());
        assert_eq!(back.last(), many.last());
    }

    #[test]
    fn helpers_overlapping_at_a_handover_keep_each_others_entries() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let alive = Alive::of(&[1, 2]);
        // The old helper (1) is still closing its notifications while the new one (2) starts and shows.
        let old = alive.store(dir, 1);
        old.save(&[entry(1, ":1.1"), entry(2, ":1.1")]).unwrap();
        let new = alive.store(dir, 2);
        assert_eq!(new.load(), [], "a live helper's record is left to it");
        new.save(&[entry(1, ":1.2")]).unwrap();
        old.save(&[entry(2, ":1.1")]).unwrap();
        old.save(&[]).unwrap();
        alive.end(1);
        // The new helper crashes: the next one closes what it showed, and only that.
        alive.end(2);
        assert_eq!(alive.store(dir, 3).load(), [entry(1, ":1.2")]);
    }

    #[test]
    fn a_dead_helpers_record_is_taken_over_before_it_is_deleted() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let alive = Alive::of(&[1, 2, 4]);
        alive
            .store(dir, 1)
            .save(&[entry(3, ":1.5"), entry(4, ":1.6")])
            .unwrap();
        alive.store(dir, 2).save(&[entry(5, ":1.5")]).unwrap();
        alive.store(dir, 4).save(&[entry(9, ":1.7")]).unwrap();
        // A dead helper's half-written file.
        std::fs::write(dir.join("2-20.tmp"), ":1.5 6\n").unwrap();
        alive.end(1);
        alive.end(2);
        let next = alive.store(dir, 3);
        assert_eq!(
            next.load(),
            [entry(3, ":1.5"), entry(4, ":1.6"), entry(5, ":1.5")],
            "oldest helper first, each in its order; the live helper's are not taken"
        );
        assert_eq!(
            names(dir),
            ["3-30", "4-40"],
            "the dead helpers' files are gone"
        );
        // Taken over: if this helper (3) dies before closing them, the one after it still has them.
        assert_eq!(
            alive.store(dir, 5).load(),
            [entry(3, ":1.5"), entry(4, ":1.6"), entry(5, ":1.5")]
        );
    }

    #[test]
    fn dead_helpers_are_taken_over_oldest_first_by_start() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        // pid 7 started before pid 2 (pids wrap).
        let older = ProcessKey {
            pid: 7,
            started: 10,
        };
        let newer = ProcessKey {
            pid: 2,
            started: 50,
        };
        FileShown::new(dir, newer, |_| true)
            .save(&[entry(2, ":1.2")])
            .unwrap();
        FileShown::new(dir, older, |_| true)
            .save(&[entry(1, ":1.1")])
            .unwrap();
        assert_eq!(
            FileShown::new(dir, helper(9), |_| false).load(),
            [entry(1, ":1.1"), entry(2, ":1.2")]
        );
    }

    #[test]
    fn a_dead_helpers_record_is_kept_when_it_cannot_be_taken_over() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let alive = Alive::of(&[]);
        alive.store(dir, 1).save(&[entry(3, ":1.5")]).unwrap();
        // The new helper's own record cannot be written.
        std::fs::create_dir(dir.join("2-20")).unwrap();
        assert_eq!(alive.store(dir, 2).load(), [entry(3, ":1.5")]);
        assert!(dir.join("1-10").is_file(), "left for the helper after");
    }

    #[test]
    fn a_bad_record_file_is_ignored() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let alive = Alive::of(&[]);
        std::fs::write(
            dir.join("1-10"),
            ":1.5 3\ngarbage\n:1.5 -1\n:1.5 4294967296\n 7\n:1.5 x\n\n:1.6  8\n:1.7 9 \n:1.8 10\n",
        )
        .unwrap();
        assert_eq!(
            alive.store(dir, 9).load(),
            [entry(3, ":1.5"), entry(10, ":1.8")]
        );
        std::fs::write(dir.join("1-10"), ":1.5 3\n".repeat(3000)).unwrap();
        assert_eq!(
            alive.store(dir, 9).load(),
            [],
            "a file this long is not a record"
        );
        assert!(!dir.join("1-10").exists(), "and it is deleted");
        // Names that are not a helper's, and a folder with a helper's name, are not touched.
        for name in ["notes", "1-", "-10", "1-10-2", "x-10", "1-10.bak", "+1-10"] {
            std::fs::write(dir.join(name), ":1.5 3\n").unwrap();
        }
        std::fs::create_dir(dir.join("2-20")).unwrap();
        assert_eq!(alive.store(dir, 9).load(), []);
        assert_eq!(
            names(dir),
            [
                "+1-10", "-10", "1-", "1-10-2", "1-10.bak", "2-20", "9-90", "notes", "x-10"
            ]
        );
    }
}
