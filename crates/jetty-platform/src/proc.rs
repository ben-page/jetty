//! File descriptors, `/proc` and private files.

use std::fs::{File, OpenOptions};
use std::io;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::Path;
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;
use rustix::process::{Pid, PidfdFlags, Signal as RxSignal, pidfd_open, pidfd_send_signal};

fn timespec_until(deadline: Option<Instant>) -> Option<Timespec> {
    deadline.map(|d| {
        let left = d.saturating_duration_since(Instant::now());
        Timespec {
            tv_sec: i64::try_from(left.as_secs()).unwrap_or(i64::MAX),
            tv_nsec: i64::from(left.subsec_nanos()),
        }
    })
}

/// A deadline `timeout` from now; `None` (wait forever) if it is `None` or
/// does not fit in an `Instant`.
fn deadline_after(timeout: Option<Duration>) -> Option<Instant> {
    timeout.and_then(|t| Instant::now().checked_add(t))
}

/// Waits until `fd` is readable (or hung up / errored, so a following read
/// reports it). `None` blocks; `Some(Duration::ZERO)` checks right now.
/// Returns `Ok(false)` on timeout. Interrupted waits (EINTR) are retried with
/// the remaining time.
///
/// # Errors
/// Any other `poll` failure.
pub fn poll_readable(fd: impl AsFd, timeout: Option<Duration>) -> io::Result<bool> {
    let deadline = deadline_after(timeout);
    loop {
        let ts = timespec_until(deadline);
        let mut fds = [PollFd::new(&fd, PollFlags::IN)];
        match poll(&mut fds, ts.as_ref()) {
            Ok(n) => return Ok(n > 0),
            Err(Errno::INTR) => {}
            Err(e) => return Err(e.into()),
        }
    }
}

/// Lowers the calling thread's scheduling priority to nice value `nice`.
///
/// On Linux the nice value belongs to the thread, so only the calling thread
/// changes, and every process it spawns from then on inherits the value. A
/// thread that already runs at `nice` or lower priority is left alone: this
/// never raises a priority (which would need privileges). Other platforms have
/// no implementation yet and do nothing.
///
/// # Errors
/// Reading or setting the priority failed.
#[cfg(target_os = "linux")]
pub fn lower_thread_priority(nice: i32) -> io::Result<()> {
    use rustix::process::{getpriority_process, setpriority_process};
    if getpriority_process(None)? >= nice {
        return Ok(());
    }
    Ok(setpriority_process(None, nice)?)
}

/// Lowers the calling thread's scheduling priority to nice value `nice`.
///
/// Not implemented on this platform yet: it does nothing.
///
/// # Errors
/// Never.
#[cfg(not(target_os = "linux"))]
pub fn lower_thread_priority(_nice: i32) -> io::Result<()> {
    Ok(())
}

/// Signals [`PidFd::send_signal`] can deliver.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Signal {
    /// `SIGHUP`: the terminal went away.
    Hup,
    /// `SIGKILL`: cannot be caught or ignored.
    Kill,
    /// `SIGTERM`: asks the process to end.
    Term,
}

/// A handle on a process that stays valid (and cannot be confused with a
/// recycled pid) for as long as the process has not been reaped by its
/// parent. Close-on-exec. Becomes readable when the process exits.
///
/// Open it for a child before reaping it, or for any other process (such as
/// a socket's peer, see [`peer_pid`](crate::peer_pid)) right after learning
/// its pid: signals sent through it never reach a later process that reuses
/// the pid.
#[derive(Debug)]
pub struct PidFd(OwnedFd);

impl PidFd {
    /// Opens a handle on process `pid`. Call it while the process is still
    /// unreaped.
    ///
    /// # Errors
    /// `pid` is invalid, the process is gone, or the kernel lacks `pidfd_open`.
    pub fn open(pid: u32) -> io::Result<Self> {
        let pid = i32::try_from(pid)
            .ok()
            .and_then(Pid::from_raw)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid pid"))?;
        Ok(Self(pidfd_open(pid, PidfdFlags::empty())?))
    }

    /// Sends `sig` to the process. A process that already exited is not an
    /// error.
    ///
    /// # Errors
    /// Any failure other than the process being gone.
    pub fn send_signal(&self, sig: Signal) -> io::Result<()> {
        let sig = match sig {
            Signal::Hup => RxSignal::HUP,
            Signal::Kill => RxSignal::KILL,
            Signal::Term => RxSignal::TERM,
        };
        match pidfd_send_signal(&self.0, sig) {
            Ok(()) | Err(Errno::SRCH) => Ok(()),
            Err(e) => Err(e.into()),
        }
    }

    /// Waits up to `timeout` for the process to exit; `Ok(true)` once it
    /// has (it may not be reaped yet), `Ok(false)` on timeout.
    ///
    /// # Errors
    /// The `poll` failed.
    pub fn wait_exit(&self, timeout: Duration) -> io::Result<bool> {
        poll_readable(&self.0, Some(timeout))
    }

    /// True once the process has exited (it may not be reaped yet).
    #[must_use]
    pub fn has_exited(&self) -> bool {
        matches!(poll_readable(&self.0, Some(Duration::ZERO)), Ok(true))
    }
}

impl AsFd for PidFd {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}

/// Which of the polled descriptors are ready.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ready {
    /// The PTY has data, or hung up / errored (a read will report it).
    pub pty: bool,
    /// The child has exited.
    pub child: bool,
}

/// Waits until `pty` is readable or `child` has exited, or `timeout` passes
/// (`None` waits forever; both fields false means timeout). EINTR is retried
/// with the remaining time.
///
/// # Errors
/// Any other `poll` failure.
pub fn poll_pty_and_child(
    pty: impl AsFd,
    child: &PidFd,
    timeout: Option<Duration>,
) -> io::Result<Ready> {
    let deadline = deadline_after(timeout);
    loop {
        let ts = timespec_until(deadline);
        let mut fds = [
            PollFd::new(&pty, PollFlags::IN),
            PollFd::new(child, PollFlags::IN),
        ];
        match poll(&mut fds, ts.as_ref()) {
            Ok(_) => {
                return Ok(Ready {
                    pty: !fds[0].revents().is_empty(),
                    child: !fds[1].revents().is_empty(),
                });
            }
            Err(Errno::INTR) => {}
            Err(e) => return Err(e.into()),
        }
    }
}

/// Duplicates the PTY master's file descriptor into an independently owned
/// one. The duplicate is close-on-exec, so subprocesses never inherit it.
///
/// `portable-pty` exposes its master only as a raw fd; this lets callers hold
/// their own handle (and poll it) without touching the original.
///
/// # Errors
/// The master reports no raw fd, or `dup` fails.
#[allow(unsafe_code)]
pub fn dup_master_fd(master: &dyn portable_pty::MasterPty) -> io::Result<OwnedFd> {
    let raw = master
        .as_raw_fd()
        .ok_or_else(|| io::Error::other("pty master has no raw fd"))?;
    // SAFETY: `master` is borrowed for the whole call and (for portable-pty's
    // native master, which is what `as_raw_fd` is meant to describe; the trait
    // itself is safe to implement) owns `raw`, so the descriptor stays open
    // while it is duplicated; the borrow does not outlive this function, and
    // the result is a fresh duplicate that owns its own descriptor.
    let borrowed = unsafe { BorrowedFd::borrow_raw(raw) };
    Ok(rustix::io::fcntl_dupfd_cloexec(borrowed, 0)?)
}

/// The working directory of process `pid`, from `/proc/<pid>/cwd`.
#[must_use]
pub fn proc_cwd(pid: i32) -> Option<String> {
    std::fs::read_link(format!("/proc/{pid}/cwd"))
        .ok()
        .and_then(|p| p.into_os_string().into_string().ok())
}

/// The name of process `pid` (`/proc/<pid>/comm`: the executable's file
/// name, cut to 15 bytes by the kernel, unless the process renamed itself).
/// `None` if the process is gone or the name is unreadable.
#[must_use]
pub fn process_name(pid: u32) -> Option<String> {
    let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
    Some(comm.trim_end_matches('\n').to_owned())
}

/// What identifies a process: enough to recognise a program and to tell a
/// process from a later one that reused its pid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcIdentity {
    /// The process name, as [`process_name`] reports it.
    pub name: String,
    /// The command line (`/proc/<pid>/cmdline`), at most 256 arguments from
    /// the first 64 KiB, invalid UTF-8 replaced. Empty for a process that
    /// hides its command line (kernel threads, zombies).
    pub argv: Vec<String>,
    /// When the process started, in clock ticks since boot (`/proc/<pid>/stat`
    /// field 22). Together with the pid it names one process for the life of
    /// the machine.
    pub start_ticks: u64,
}

/// Most bytes of `/proc/<pid>/cmdline` read.
const CMDLINE_MAX_BYTES: u64 = 64 * 1024;
/// Most arguments kept from the command line.
const CMDLINE_MAX_ARGS: usize = 256;

/// The identity of process `pid`. `None` if the process is gone or any of
/// its `/proc` files is unreadable or malformed. Reads three small files, so
/// call it from a thread that may block briefly, not per frame.
#[must_use]
pub fn proc_identity(pid: u32) -> Option<ProcIdentity> {
    use std::io::Read;
    let name = process_name(pid)?;
    let mut raw = Vec::new();
    File::open(format!("/proc/{pid}/cmdline"))
        .ok()?
        .take(CMDLINE_MAX_BYTES)
        .read_to_end(&mut raw)
        .ok()?;
    let argv = parse_cmdline(&raw);
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let start_ticks = parse_start_ticks(&stat)?;
    Some(ProcIdentity {
        name,
        argv,
        start_ticks,
    })
}

/// Splits a raw `/proc/<pid>/cmdline` into at most 256 arguments, replacing
/// invalid UTF-8. Arguments are NUL-terminated; an empty command line has none.
fn parse_cmdline(raw: &[u8]) -> Vec<String> {
    if raw.is_empty() {
        return Vec::new();
    }
    raw.strip_suffix(&[0])
        .unwrap_or(raw)
        .split(|&b| b == 0)
        .take(CMDLINE_MAX_ARGS)
        .map(|a| String::from_utf8_lossy(a).into_owned())
        .collect()
}

/// Field 22 (start time) of a `/proc/<pid>/stat` line. The name (field 2) may
/// contain spaces and parentheses, so the fields are counted from the last
/// `)`; the field after it is field 3.
fn parse_start_ticks(stat: &str) -> Option<u64> {
    let after = &stat[stat.rfind(')')? + 1..];
    after.split_whitespace().nth(22 - 3)?.parse().ok()
}

/// Creates (or truncates) `path` for writing with mode 0600.
///
/// # Errors
/// Any I/O error from opening the file.
pub fn create_private_file(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
}

/// Opens (creating with mode 0600) `path` for writing without truncating it.
pub(crate) fn open_private_no_truncate(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(path)
}

/// Opens `path` for reading without following a symlink in its last component (`O_NOFOLLOW`)
/// and without waiting for a writer if it is a FIFO (`O_NONBLOCK`, which changes nothing for a
/// regular file). Used for files another program writes, so a planted symlink cannot redirect a
/// watch and a planted FIFO cannot stall the reader.
///
/// # Errors
/// Any I/O error from opening the file; a symlink fails with `ELOOP`.
pub fn open_read_no_follow(path: &Path) -> io::Result<File> {
    let flags = rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK;
    OpenOptions::new()
        .read(true)
        .custom_flags(flags.bits().cast_signed())
        .open(path)
}

/// Opens `path` for reading, following symlinks, without waiting for a writer if it is a FIFO
/// (`O_NONBLOCK`, which changes nothing for a regular file or a folder). Used for a file the user
/// may keep behind a symlink, so a planted FIFO cannot stall the reader; check what was opened
/// with [`File::metadata`] (one `fstat` of the open file).
///
/// # Errors
/// Any I/O error from opening the file.
pub fn open_read_nonblocking(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(rustix::fs::OFlags::NONBLOCK.bits().cast_signed())
        .open(path)
}

/// The UTF-8 entry names of the folder open as `dir`, without `.` and `..`, in no particular
/// order; a name that is not UTF-8 is skipped. Read from the open handle, so the folder listed is
/// the one that was opened and checked.
///
/// # Errors
/// Any I/O error from reading the folder (`ENOTDIR` if `dir` is not one).
pub fn utf8_entry_names(dir: File) -> io::Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in rustix::fs::Dir::new(OwnedFd::from(dir))? {
        let entry = entry?;
        if let Ok(name) = entry.file_name().to_str()
            && name != "."
            && name != ".."
        {
            names.push(name.to_owned());
        }
    }
    Ok(names)
}

/// Creates `path` for writing with mode 0600, failing if anything (a symlink included) is
/// already there.
///
/// # Errors
/// `AlreadyExists`, or any other I/O error from creating the file.
pub fn create_new_private_file(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

/// The device and inode of a file: two opens with the same identity reached the same file, so a
/// file replaced by a rename shows a new one.
#[must_use]
pub fn file_identity(meta: &std::fs::Metadata) -> (u64, u64) {
    use std::os::unix::fs::MetadataExt;
    (meta.dev(), meta.ino())
}

/// The status change time of a file as (seconds, nanoseconds): an in-place rewrite moves it even
/// when the modification time was set back.
#[must_use]
pub fn file_change_time(meta: &std::fs::Metadata) -> (i64, i64) {
    use std::os::unix::fs::MetadataExt;
    (meta.ctime(), meta.ctime_nsec())
}

/// Creates `path` and any missing parents; directories created get mode 0700.
///
/// # Errors
/// Any I/O error from creating the directories.
pub fn create_private_dir_all(path: &Path) -> io::Result<()> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::os::unix::fs::{FileTypeExt, PermissionsExt};

    #[test]
    fn nonblocking_open_follows_symlinks_and_lists_folders() {
        let dir = tempfile::tempdir().expect("tempdir");
        let fifo = dir.path().join("fifo");
        rustix::fs::mknodat(
            rustix::fs::CWD,
            &fifo,
            rustix::fs::FileType::Fifo,
            rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR,
            0,
        )
        .expect("mkfifo");
        // With no writer, a blocking open would wait forever.
        let (tx, rx) = std::sync::mpsc::channel();
        let path = fifo.clone();
        std::thread::spawn(move || {
            let kinds = [open_read_nonblocking(&path), open_read_no_follow(&path)].map(|f| {
                f.and_then(|f| f.metadata())
                    .map(|m| m.file_type().is_fifo())
            });
            let _ = tx.send(kinds.map(Result::ok));
        });
        let kinds = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("an open waited for the FIFO's writer");
        assert_eq!(kinds, [Some(true), Some(true)]);

        std::fs::write(dir.path().join("a"), b"x").expect("write");
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(dir.path().join("a"), &link).expect("symlink");
        let followed = open_read_nonblocking(&link).expect("a symlink is followed");
        assert!(followed.metadata().expect("fstat").is_file());

        let listed = open_read_nonblocking(dir.path()).expect("a folder opens");
        let mut names = utf8_entry_names(listed).expect("list");
        names.sort();
        assert_eq!(names, ["a", "fifo", "link"]);
        let file = open_read_nonblocking(&dir.path().join("a")).expect("open");
        assert!(utf8_entry_names(file).is_err(), "a file is no folder");
    }

    #[test]
    fn open_read_no_follow_refuses_symlinks_and_identity_tells_files_apart() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join("a");
        std::fs::write(&file, b"x").expect("write");
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&file, &link).expect("symlink");
        let opened = open_read_no_follow(&file).expect("a plain file opens");
        let first = file_identity(&opened.metadata().expect("metadata"));
        assert!(open_read_no_follow(&link).is_err(), "a symlink is refused");
        assert!(open_read_no_follow(&dir.path().join("missing")).is_err());

        let other = dir.path().join("b");
        std::fs::write(&other, b"y").expect("write");
        std::fs::rename(&other, &file).expect("rename");
        let replaced = open_read_no_follow(&file).expect("reopen");
        assert_ne!(
            file_identity(&replaced.metadata().expect("metadata")),
            first
        );

        let fresh = dir.path().join("fresh");
        create_new_private_file(&fresh).expect("a new file");
        assert_eq!(
            std::fs::metadata(&fresh)
                .expect("metadata")
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        assert!(
            create_new_private_file(&fresh).is_err(),
            "never reuses a file"
        );
        assert!(
            create_new_private_file(&link).is_err(),
            "never follows a symlink"
        );
    }

    #[test]
    fn file_change_time_moves_when_the_file_is_rewritten() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("f");
        std::fs::write(&path, b"a").expect("write");
        let before = file_change_time(&std::fs::metadata(&path).expect("metadata"));
        assert_ne!(before, (0, 0));
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&path, b"b").expect("rewrite");
        let after = file_change_time(&std::fs::metadata(&path).expect("metadata"));
        assert!(after > before, "{before:?} then {after:?}");
    }

    #[test]
    fn proc_identity_of_self() {
        let id = proc_identity(std::process::id()).expect("own identity");
        assert_ne!(id.name, "");
        let exe = std::env::current_exe().expect("exe");
        let exe_name = exe.file_name().expect("file name").to_string_lossy();
        assert!(
            id.argv.first().is_some_and(|a| a.ends_with(&*exe_name)),
            "argv {:?} vs {exe_name}",
            id.argv
        );
        assert!(id.start_ticks > 0);
    }

    #[test]
    fn proc_identity_parses_comm_with_parens_and_spaces() {
        let stat = "123 (a) b) S 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 424242 23 24";
        assert_eq!(parse_start_ticks(stat), Some(424_242));
        assert_eq!(parse_start_ticks("123 (a"), None);
        assert_eq!(parse_start_ticks("123 (a) S 1"), None);
    }

    #[test]
    fn parse_cmdline_splits_caps_and_decodes_lossily() {
        assert_eq!(parse_cmdline(b""), Vec::<String>::new());
        assert_eq!(parse_cmdline(b"a\0b c\0"), ["a", "b c"]);
        assert_eq!(parse_cmdline(b"a\0\0b"), ["a", "", "b"]);
        assert_eq!(parse_cmdline(b"x\xffy\0"), ["x\u{fffd}y"]);
        let many = "a\0".repeat(CMDLINE_MAX_ARGS + 50);
        assert_eq!(parse_cmdline(many.as_bytes()).len(), CMDLINE_MAX_ARGS);
    }

    #[test]
    fn proc_identity_of_missing_pid_is_none() {
        assert_eq!(proc_identity(u32::MAX - 1), None);
    }

    #[test]
    fn poll_readable_reports_data_and_timeout() {
        let (r, w) = rustix::pipe::pipe().unwrap();
        assert!(!poll_readable(&r, Some(Duration::ZERO)).unwrap());
        assert!(!poll_readable(&r, Some(Duration::from_millis(10))).unwrap());
        File::from(w).write_all(b"x").unwrap();
        assert!(poll_readable(&r, Some(Duration::ZERO)).unwrap());
        assert!(poll_readable(&r, None).unwrap());
    }

    #[test]
    fn dup_master_fd_is_independent() {
        use portable_pty::{PtySize, native_pty_system};
        use std::io::Read;
        use std::os::fd::AsRawFd;
        let pair = native_pty_system()
            .openpty(PtySize {
                rows: 24,
                cols: 80,
                pixel_width: 0,
                pixel_height: 0,
            })
            .unwrap();
        let master_raw = pair.master.as_raw_fd().unwrap();
        let dup = dup_master_fd(&*pair.master).unwrap();
        assert_ne!(dup.as_raw_fd(), master_raw);
        let flags = rustix::io::fcntl_getfd(&dup).unwrap();
        assert!(flags.contains(rustix::io::FdFlags::CLOEXEC));
        // The line discipline echoes input back out of the master; it is
        // readable through the duplicate even after the original is dropped.
        let mut writer = pair.master.take_writer().unwrap();
        drop(pair.master);
        writer.write_all(b"x").unwrap();
        let mut buf = [0u8; 1];
        File::from(dup).read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"x");
    }

    #[test]
    fn pidfd_reports_exit_and_signals() {
        use std::process::Command;
        let mut child = Command::new("sleep").arg("30").spawn().unwrap();
        let pidfd = PidFd::open(child.id()).unwrap();
        assert!(!pidfd.has_exited());
        let (r, _w) = rustix::pipe::pipe().unwrap();
        let ready = poll_pty_and_child(&r, &pidfd, Some(Duration::from_millis(20))).unwrap();
        assert_eq!(ready, Ready::default());
        pidfd.send_signal(Signal::Kill).unwrap();
        let ready = poll_pty_and_child(&r, &pidfd, Some(Duration::from_secs(5))).unwrap();
        assert!(ready.child && !ready.pty);
        assert!(pidfd.has_exited());
        child.wait().unwrap();
        // Signalling an exited (even reaped) process is not an error.
        pidfd.send_signal(Signal::Hup).unwrap();
    }

    #[test]
    fn pidfd_sends_term() {
        use std::os::unix::process::ExitStatusExt;
        use std::process::Command;
        // Killed and reaped on drop, so a failing assertion leaves no `sleep`.
        struct Guard(std::process::Child);
        impl Drop for Guard {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let mut child = Guard(Command::new("sleep").arg("30").spawn().unwrap());
        let pidfd = PidFd::open(child.0.id()).unwrap();
        assert!(!pidfd.wait_exit(Duration::from_millis(20)).unwrap());
        pidfd.send_signal(Signal::Term).unwrap();
        assert!(pidfd.wait_exit(Duration::from_secs(5)).unwrap());
        let status = child.0.wait().unwrap();
        assert_eq!(status.signal(), Some(RxSignal::TERM.as_raw()));
    }

    #[test]
    fn process_name_of_self() {
        // The kernel keeps the first 15 bytes of the executable's file name.
        let exe = std::env::current_exe().unwrap();
        let file = exe.file_name().unwrap().to_str().unwrap();
        let expected = &file.as_bytes()[..file.len().min(15)];
        let name = process_name(std::process::id()).unwrap();
        assert_eq!(name.as_bytes(), expected);
        assert_eq!(process_name(u32::MAX), None);
    }

    #[test]
    fn poll_pty_and_child_reports_pty_data() {
        let (r, w) = rustix::pipe::pipe().unwrap();
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let pidfd = PidFd::open(child.id()).unwrap();
        File::from(w).write_all(b"x").unwrap();
        let ready = poll_pty_and_child(&r, &pidfd, None).unwrap();
        assert!(ready.pty && !ready.child);
        child.kill().unwrap();
        child.wait().unwrap();
    }

    #[test]
    fn proc_cwd_of_self() {
        let pid = i32::try_from(std::process::id()).unwrap();
        let cwd = std::env::current_dir().unwrap();
        assert_eq!(proc_cwd(pid).as_deref(), cwd.to_str());
        assert_eq!(proc_cwd(i32::MAX), None);
    }

    #[test]
    fn lower_thread_priority_affects_only_this_thread() {
        use rustix::process::getpriority_process;
        let main_before = getpriority_process(None).unwrap();
        let in_thread = std::thread::spawn(|| {
            lower_thread_priority(10).unwrap();
            getpriority_process(None).unwrap()
        })
        .join()
        .unwrap();
        // Never raises the priority of a thread that already runs lower.
        assert_eq!(in_thread, main_before.max(10));
        assert_eq!(getpriority_process(None).unwrap(), main_before);
    }

    #[test]
    fn private_file_is_0600() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("f");
        drop(create_private_file(&p).unwrap());
        let mode = std::fs::metadata(&p).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}
