//! File descriptors, `/proc` and private files.

use std::fs::{File, OpenOptions};
use std::io::{self, Read};
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::time::{Duration, Instant};

use rustix::event::{EventfdFlags, PollFd, PollFlags, Timespec, eventfd, poll};
use rustix::fs::{AtFlags, Mode, OFlags};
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

/// A one-shot wake-up that another thread's [`poll_writable_or_woken`] waits on, backed by an
/// `eventfd` (close-on-exec). Once woken it stays woken: a wake before the wait is not lost,
/// and every later wait sees it at once.
#[derive(Debug)]
pub struct Waker(OwnedFd);

impl Waker {
    /// A waker that has not been woken.
    ///
    /// # Errors
    /// The kernel refused the `eventfd` (for example, too many open files).
    pub fn new() -> io::Result<Self> {
        Ok(Self(eventfd(
            0,
            EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK,
        )?))
    }

    /// Wakes every wait, now and later. Idempotent, never blocks, safe from any thread.
    pub fn wake(&self) {
        loop {
            // Adding 1 to the counter makes the eventfd readable for good: nothing reads it.
            // EAGAIN (the counter is full) means it is already woken; nothing else can fail
            // for an 8-byte write to an eventfd we own.
            match rustix::io::write(&self.0, &1u64.to_ne_bytes()) {
                Err(Errno::INTR) => {}
                _ => return,
            }
        }
    }

    /// True once [`wake`](Self::wake) has been called.
    #[cfg(test)]
    fn is_woken(&self) -> bool {
        matches!(poll_readable(&self.0, Some(Duration::ZERO)), Ok(true))
    }
}

/// What a [`poll_writable_or_woken`] saw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Writable {
    /// The descriptor can be written (or hung up / errored, so a write reports it).
    Ready,
    /// The waker was woken; this wins over `Ready` when both hold.
    Woken,
    /// The timeout passed with neither.
    TimedOut,
}

/// Waits until `fd` is writable or `waker` has been woken, or `timeout` passes (`None` waits
/// forever). EINTR is retried with the remaining time.
///
/// # Errors
/// Any other `poll` failure.
pub fn poll_writable_or_woken(
    fd: impl AsFd,
    waker: &Waker,
    timeout: Option<Duration>,
) -> io::Result<Writable> {
    let deadline = deadline_after(timeout);
    loop {
        let ts = timespec_until(deadline);
        let mut fds = [
            PollFd::new(&fd, PollFlags::OUT),
            PollFd::new(&waker.0, PollFlags::IN),
        ];
        match poll(&mut fds, ts.as_ref()) {
            Ok(_) if !fds[1].revents().is_empty() => return Ok(Writable::Woken),
            Ok(_) if !fds[0].revents().is_empty() => return Ok(Writable::Ready),
            Ok(_) => return Ok(Writable::TimedOut),
            Err(Errno::INTR) => {}
            Err(e) => return Err(e.into()),
        }
    }
}

/// Sets `O_NONBLOCK` on `fd`'s open file description, so every descriptor duplicated from it
/// (or it from) becomes non-blocking too.
///
/// # Errors
/// Reading or setting the file status flags failed.
pub fn set_nonblocking(fd: impl AsFd) -> io::Result<()> {
    let flags = rustix::fs::fcntl_getfl(&fd)?;
    Ok(rustix::fs::fcntl_setfl(&fd, flags | OFlags::NONBLOCK)?)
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

/// What the kernel appends to the `/proc/<pid>/cwd` text of a removed folder.
const DELETED_SUFFIX: &str = " (deleted)";
/// Most bytes read from a one-line `/proc/<pid>` file (`comm`, `stat`); both are far shorter.
pub(crate) const PROC_LINE_MAX_BYTES: u64 = 4096;

/// Opens the folder `/proc/<pid>`. Files read relative to it all describe the process that held
/// `pid` when it was opened: once that process is reaped, reads fail rather than reaching a later
/// process that reuses the pid.
fn open_proc_dir(pid: u32) -> Option<OwnedFd> {
    open_proc_dir_in(Path::new("/proc"), pid)
}

/// Opens the folder `<root>/<pid>` of a tree laid out as `/proc`, as [`open_proc_dir`] does.
pub(crate) fn open_proc_dir_in(root: &Path, pid: u32) -> Option<OwnedFd> {
    rustix::fs::open(
        root.join(pid.to_string()),
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .ok()
}

/// At most `max` bytes of the file `name` in the open `/proc/<pid>` folder `dir`.
pub(crate) fn read_proc_file(dir: &OwnedFd, name: &str, max: u64) -> Option<Vec<u8>> {
    let fd = rustix::fs::openat(dir, name, OFlags::RDONLY | OFlags::CLOEXEC, Mode::empty()).ok()?;
    let mut raw = Vec::new();
    File::from(fd).take(max).read_to_end(&mut raw).ok()?;
    Some(raw)
}

/// The working directory of process `pid`, from `/proc/<pid>/cwd`. `None` if the process is gone,
/// the path is not UTF-8, or the folder was removed.
///
/// The kernel reports a removed folder as its old path followed by ` (deleted)`, and a live folder
/// may carry that name too. So for a text ending in ` (deleted)` the folder itself is asked, through
/// `/proc/<pid>/cwd` rather than by walking the path: a removed folder has no links left
/// (`st_nlink == 0`), a live one keeps its text.
#[must_use]
pub fn proc_cwd(pid: u32) -> Option<String> {
    let dir = open_proc_dir(pid)?;
    let text = rustix::fs::readlinkat(&dir, "cwd", Vec::new())
        .ok()?
        .into_string()
        .ok()?;
    if !text.ends_with(DELETED_SUFFIX) {
        return Some(text);
    }
    let cwd = rustix::fs::statat(&dir, "cwd", AtFlags::empty()).ok()?;
    (cwd.st_nlink != 0).then_some(text)
}

/// The name of process `pid` (`/proc/<pid>/comm`: the executable's file
/// name, cut to 15 bytes by the kernel, unless the process renamed itself).
/// `None` if the process is gone or the name is unreadable.
#[must_use]
pub fn process_name(pid: u32) -> Option<String> {
    read_comm(&open_proc_dir(pid)?)
}

/// The process name from `comm` in the open `/proc/<pid>` folder `dir`.
pub(crate) fn read_comm(dir: &OwnedFd) -> Option<String> {
    let comm = String::from_utf8(read_proc_file(dir, "comm", PROC_LINE_MAX_BYTES)?).ok()?;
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
    /// The executable's path (`/proc/<pid>/exe`), if readable and UTF-8.
    pub exe: Option<String>,
}

/// Most bytes of `/proc/<pid>/cmdline` read.
pub(crate) const CMDLINE_MAX_BYTES: u64 = 64 * 1024;
/// Most arguments kept from the command line.
const CMDLINE_MAX_ARGS: usize = 256;

/// The identity of process `pid` ([`ProcFs::identity`](crate::ProcFs::identity) on the system's
/// `/proc`).
#[must_use]
pub fn proc_identity(pid: u32) -> Option<ProcIdentity> {
    crate::ProcFs::system().identity(pid)
}

/// Splits a raw `/proc/<pid>/cmdline` into at most 256 arguments, replacing
/// invalid UTF-8. Arguments are NUL-terminated; an empty command line has none.
pub(crate) fn parse_cmdline(raw: &[u8]) -> Vec<String> {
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

/// Field `n` (counted from 1, `n` at least 3) of a `/proc/<pid>/stat` line, such as 5 (the
/// process group) or 22 (the start time). The name (field 2) may contain spaces and parentheses,
/// so the fields are counted from the last `)`; the field after it is field 3.
pub(crate) fn parse_stat_field<T: std::str::FromStr>(stat: &str, n: usize) -> Option<T> {
    let after = &stat[stat.rfind(')')? + 1..];
    after
        .split_whitespace()
        .nth(n.checked_sub(3)?)?
        .parse()
        .ok()
}

/// Creates (or empties) `path` for writing with mode 0600. A symlink in the last component is
/// refused (`ELOOP`), never followed; an existing file owned by another user is refused; an
/// existing file of ours is set to mode 0600 and only then emptied, all through the open handle.
///
/// # Errors
/// Any I/O error from opening, checking, setting the mode of or emptying the file; a symlink
/// fails with `ELOOP` and another user's file with `PermissionDenied`, both before any change.
pub fn create_private_file(path: &Path) -> io::Result<File> {
    let file = open_private(path)?;
    file.set_len(0)?;
    Ok(file)
}

/// Opens (creating with mode 0600) `path` for writing without emptying it, as
/// [`create_private_file`] does: a symlink and another user's file are refused, and an existing
/// file is set to mode 0600.
pub(crate) fn open_private_no_truncate(path: &Path) -> io::Result<File> {
    open_private(path)
}

/// Opens `path` for writing with `O_NOFOLLOW` and without `O_TRUNC`, creating it with mode 0600;
/// then, through the opened handle (so the file checked is the file written), refuses a file
/// owned by another user (`fstat`) and resets an existing file's mode to 0600 (`fchmod`).
fn open_private(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(OFlags::NOFOLLOW.bits().cast_signed())
        .open(path)?;
    let meta = file.metadata()?;
    if meta.uid() != crate::own_euid() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "the file is owned by another user",
        ));
    }
    if meta.mode() & 0o7777 != 0o600 {
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(file)
}

/// Opens `path` for reading without following a symlink in its last component (`O_NOFOLLOW`)
/// and without waiting for a writer if it is a FIFO (`O_NONBLOCK`, which changes nothing for a
/// regular file). Used for files another program writes, so a planted symlink cannot redirect a
/// watch and a planted FIFO cannot stall the reader.
///
/// # Errors
/// Any I/O error from opening the file; a symlink fails with `ELOOP`.
pub fn open_read_no_follow(path: &Path) -> io::Result<File> {
    let flags = OFlags::NOFOLLOW | OFlags::NONBLOCK;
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
        .custom_flags(OFlags::NONBLOCK.bits().cast_signed())
        .open(path)
}

/// Opens `path` for reading, following symlinks, only if it is a regular file: opened with `O_NONBLOCK`
/// (a FIFO with no writer opens at once instead of blocking) and `O_NOCTTY` (a terminal device never
/// becomes ours), then checked with one `fstat` of the open file, so a file swapped for a FIFO or a
/// device after an earlier check is still refused. `O_NONBLOCK` stays set: it changes nothing for reads
/// of a regular file.
///
/// # Errors
/// Any I/O error from opening the file; `InvalidInput` if it is not a regular file.
pub fn open_regular(path: &Path) -> io::Result<File> {
    use std::os::unix::fs::FileTypeExt;
    let flags = rustix::fs::OFlags::NONBLOCK | rustix::fs::OFlags::NOCTTY;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(flags.bits().cast_signed())
        .open(path)?;
    let kind = file.metadata()?.file_type();
    if kind.is_file() {
        Ok(file)
    } else {
        debug_assert!(
            kind.is_dir()
                || kind.is_fifo()
                || kind.is_char_device()
                || kind.is_block_device()
                || kind.is_socket()
                || kind.is_symlink()
        );
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a regular file",
        ))
    }
}

/// The permission bits of `meta` (`st_mode`: the file type and the `0o7777` permissions).
#[must_use]
pub fn mode_bits(meta: &std::fs::Metadata) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode()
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
/// The leaf `path` is then opened and checked through that one handle (no check on the path, then
/// use). A real folder is opened without following a symlink. A leaf that is a symlink is followed
/// only if the link itself is owned by the effective user (a dotfile manager makes one); its target
/// folder is then checked through the handle like a real leaf. Either way the folder must be owned
/// by the effective user, and an existing folder with other permission bits is set to mode 0700
/// (older builds made state folders 0755). Only the leaf is checked: parent folders that already
/// existed are followed (a symlinked parent included) and left as they are.
///
/// # Errors
/// Any I/O error from creating, opening or setting the mode of the folders. `PermissionDenied`
/// when the leaf is a symlink owned by another user, or when the folder (the target, for a
/// symlink) is owned by another user. `AlreadyExists` when a file is in the leaf's place, a
/// symlink dangles or a symlink points at a file.
pub fn create_private_dir_all(path: &Path) -> io::Result<()> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)?;
    let mut flags = OFlags::DIRECTORY;
    let link = std::fs::symlink_metadata(path)?;
    if link.file_type().is_symlink() {
        if link.uid() != crate::own_euid() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "the symlink is owned by another user",
            ));
        }
    } else {
        flags |= OFlags::NOFOLLOW;
    }
    let dir = OpenOptions::new()
        .read(true)
        .custom_flags(flags.bits().cast_signed())
        .open(path)?;
    let meta = dir.metadata()?;
    if meta.uid() != crate::own_euid() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "the folder is owned by another user",
        ));
    }
    if meta.mode() & 0o7777 != 0o700 {
        dir.set_permissions(std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::os::unix::fs::{FileTypeExt, PermissionsExt};

    #[test]
    fn open_regular_takes_files_and_refuses_fifos_devices_and_folders() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join("f");
        std::fs::write(&file, b"hi").expect("write");
        assert!(open_regular(&file).is_ok());
        let fifo = dir.path().join("fifo");
        rustix::fs::mknodat(
            rustix::fs::CWD,
            &fifo,
            rustix::fs::FileType::Fifo,
            rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR,
            0,
        )
        .expect("mkfifo");
        for bad in [fifo.as_path(), Path::new("/dev/zero"), dir.path()] {
            let err = open_regular(bad).expect_err("not regular");
            assert_eq!(err.kind(), io::ErrorKind::InvalidInput, "{bad:?}");
        }
        assert_eq!(
            open_regular(&dir.path().join("none"))
                .expect_err("missing")
                .kind(),
            io::ErrorKind::NotFound
        );
    }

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
        assert_eq!(parse_stat_field::<u64>(stat, 22), Some(424_242));
        assert_eq!(parse_stat_field::<u32>(stat, 5), Some(2));
        assert_eq!(parse_stat_field::<u64>("123 (a", 22), None);
        assert_eq!(parse_stat_field::<u64>("123 (a) S 1", 22), None);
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

    /// A pipe whose write end is non-blocking and full: writing more would block.
    fn full_pipe() -> (OwnedFd, File) {
        let (r, w) = rustix::pipe::pipe().unwrap();
        set_nonblocking(&w).unwrap();
        let mut w = File::from(w);
        let chunk = [0u8; 4096];
        loop {
            match w.write(&chunk) {
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return (r, w),
                Err(e) => panic!("filling the pipe: {e}"),
            }
        }
    }

    #[test]
    fn set_nonblocking_makes_an_empty_read_would_block() {
        let (r, _w) = rustix::pipe::pipe().unwrap();
        set_nonblocking(&r).unwrap();
        assert!(
            rustix::fs::fcntl_getfl(&r)
                .unwrap()
                .contains(OFlags::NONBLOCK)
        );
        let err = File::from(r).read(&mut [0u8; 1]).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::WouldBlock);
    }

    #[test]
    fn poll_writable_or_woken_reports_writable() {
        let (_r, w) = rustix::pipe::pipe().unwrap();
        let waker = Waker::new().unwrap();
        assert!(!waker.is_woken());
        assert_eq!(
            poll_writable_or_woken(&w, &waker, Some(Duration::ZERO)).unwrap(),
            Writable::Ready
        );
        assert_eq!(
            poll_writable_or_woken(&w, &waker, None).unwrap(),
            Writable::Ready
        );
    }

    #[test]
    fn poll_writable_or_woken_times_out_on_a_full_pipe() {
        let (_r, w) = full_pipe();
        let waker = Waker::new().unwrap();
        assert_eq!(
            poll_writable_or_woken(&w, &waker, Some(Duration::ZERO)).unwrap(),
            Writable::TimedOut
        );
        let start = Instant::now();
        assert_eq!(
            poll_writable_or_woken(&w, &waker, Some(Duration::from_millis(20))).unwrap(),
            Writable::TimedOut
        );
        assert!(start.elapsed() >= Duration::from_millis(20));
    }

    #[test]
    fn poll_writable_or_woken_reports_a_wake_from_another_thread() {
        let (_r, w) = full_pipe();
        let waker = std::sync::Arc::new(Waker::new().unwrap());
        let waking = std::thread::spawn({
            let waker = std::sync::Arc::clone(&waker);
            move || waker.wake()
        });
        // The wake comes before or during the wait; the timeout only bounds a lost wake.
        assert_eq!(
            poll_writable_or_woken(&w, &waker, Some(Duration::from_secs(10))).unwrap(),
            Writable::Woken
        );
        waking.join().unwrap();
    }

    #[test]
    fn a_wake_before_the_wait_is_not_lost_and_stays() {
        let (_r, w) = full_pipe();
        let waker = Waker::new().unwrap();
        waker.wake();
        waker.wake(); // idempotent
        assert!(waker.is_woken());
        for _ in 0..2 {
            assert_eq!(
                poll_writable_or_woken(&w, &waker, Some(Duration::ZERO)).unwrap(),
                Writable::Woken
            );
        }
    }

    #[test]
    fn woken_wins_over_writable() {
        let (_r, w) = rustix::pipe::pipe().unwrap();
        let waker = Waker::new().unwrap();
        waker.wake();
        assert_eq!(
            poll_writable_or_woken(&w, &waker, Some(Duration::ZERO)).unwrap(),
            Writable::Woken
        );
    }

    #[test]
    fn a_waker_is_close_on_exec() {
        let waker = Waker::new().unwrap();
        let flags = rustix::io::fcntl_getfd(&waker.0).unwrap();
        assert!(flags.contains(rustix::io::FdFlags::CLOEXEC));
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
        let cwd = std::env::current_dir().unwrap();
        assert_eq!(proc_cwd(std::process::id()).as_deref(), cwd.to_str());
        assert_eq!(proc_cwd(u32::MAX), None);
    }

    /// A `sleep` child, killed and reaped on drop so a failing assertion leaves none behind.
    struct Sleeper(std::process::Child);
    impl Sleeper {
        fn in_dir(dir: &Path) -> Self {
            // `spawn` returns after the exec, so the child's folder is already `dir`.
            Self(
                std::process::Command::new("sleep")
                    .arg("30")
                    .current_dir(dir)
                    .spawn()
                    .expect("spawn sleep"),
            )
        }
        fn pid(&self) -> u32 {
            self.0.id()
        }
    }
    impl Drop for Sleeper {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[test]
    fn proc_cwd_of_a_removed_folder_is_none() {
        let dir = tempfile::tempdir().expect("tempdir");
        let gone = dir.path().join("gone");
        std::fs::create_dir(&gone).expect("mkdir");
        let child = Sleeper::in_dir(&gone);
        assert_eq!(proc_cwd(child.pid()).as_deref(), gone.to_str());
        std::fs::remove_dir(&gone).expect("rmdir");
        assert_eq!(proc_cwd(child.pid()), None);
    }

    #[test]
    fn proc_cwd_keeps_a_live_folder_named_deleted() {
        let dir = tempfile::tempdir().expect("tempdir");
        let live = dir.path().join("x (deleted)");
        std::fs::create_dir(&live).expect("mkdir");
        let child = Sleeper::in_dir(&live);
        assert_eq!(proc_cwd(child.pid()).as_deref(), live.to_str());

        // A removed `y` whose text names a live `y (deleted)` beside it is still removed.
        let gone = dir.path().join("y");
        std::fs::create_dir(&gone).expect("mkdir");
        let removed = Sleeper::in_dir(&gone);
        std::fs::remove_dir(&gone).expect("rmdir");
        std::fs::create_dir(dir.path().join("y (deleted)")).expect("mkdir");
        assert_eq!(proc_cwd(removed.pid()), None);

        // A removed folder whose own name ends in ` (deleted)` reads `… (deleted) (deleted)`.
        drop(child);
        let again = Sleeper::in_dir(&live);
        std::fs::remove_dir(&live).expect("rmdir");
        assert_eq!(proc_cwd(again.pid()), None);
    }

    /// Restores mode 0700 on a folder on drop, so a failing test leaves a removable tempdir.
    struct Reopen<'a>(&'a Path);
    impl Drop for Reopen<'_> {
        fn drop(&mut self) {
            let _ = std::fs::set_permissions(self.0, std::fs::Permissions::from_mode(0o700));
        }
    }

    #[test]
    fn proc_cwd_keeps_a_live_folder_named_deleted_that_its_path_cannot_reach() {
        if crate::own_euid() == 0 {
            eprintln!("skipped: root walks a mode-0 folder, so the path stays reachable");
            return;
        }
        let dir = tempfile::tempdir().expect("tempdir");
        let locked = dir.path().join("locked");
        let live = locked.join("x (deleted)");
        std::fs::create_dir_all(&live).expect("mkdir");
        let child = Sleeper::in_dir(&live);
        // The path no longer resolves for anyone but root; the folder is still live.
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).expect("chmod");
        let _reopen = Reopen(&locked);
        assert_eq!(proc_cwd(child.pid()).as_deref(), live.to_str());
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

    /// The permission bits of `path`, without following a symlink.
    fn mode_of(path: &Path) -> u32 {
        std::fs::symlink_metadata(path)
            .expect("metadata")
            .permissions()
            .mode()
            & 0o7777
    }

    #[test]
    fn an_existing_wide_file_becomes_0600() {
        let dir = tempfile::tempdir().expect("tempdir");
        let p = dir.path().join("f");
        std::fs::write(&p, b"old").expect("write");
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).expect("chmod");
        drop(create_private_file(&p).expect("create"));
        assert_eq!(mode_of(&p), 0o600);
        assert_eq!(std::fs::read(&p).expect("read"), b"", "truncated");
    }

    #[test]
    fn another_users_private_file_is_refused_before_any_change() {
        // `/dev/null` belongs to root and anyone may write it; as root the check cannot be shown.
        // NOT MEASURED here: that another user's regular file keeps its content (needs root to
        // set up).
        if rustix::process::geteuid().is_root() {
            return;
        }
        let err = create_private_file(Path::new("/dev/null")).expect_err("root's file is refused");
        assert!(
            err.to_string().contains("another user"),
            "refused by the owner check, not by a failed chmod: {err}"
        );
    }

    #[test]
    fn a_symlinked_private_file_is_refused() {
        let dir = tempfile::tempdir().expect("tempdir");
        let target = dir.path().join("target");
        std::fs::write(&target, b"keep").expect("write");
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o644)).expect("chmod");
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&target, &link).expect("symlink");
        assert!(create_private_file(&link).is_err(), "a symlink is refused");
        // A dangling symlink is refused too, so nothing is created through it.
        let dangling = dir.path().join("dangling");
        std::os::unix::fs::symlink(dir.path().join("missing"), &dangling).expect("symlink");
        assert!(create_private_file(&dangling).is_err());
        assert!(!dir.path().join("missing").exists());
        // The target is neither truncated nor re-moded.
        assert_eq!(std::fs::read(&target).expect("read"), b"keep");
        assert_eq!(mode_of(&target), 0o644);
    }

    #[test]
    fn an_existing_wide_leaf_folder_becomes_0700() {
        let dir = tempfile::tempdir().expect("tempdir");
        let parent = dir.path().join("parent");
        let leaf = parent.join("leaf");
        std::fs::create_dir_all(&leaf).expect("mkdir");
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        std::fs::set_permissions(&leaf, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        create_private_dir_all(&leaf).expect("an existing leaf is accepted");
        assert_eq!(mode_of(&leaf), 0o700);
        // A wide parent folder is left alone: only the leaf is ours to fix.
        assert_eq!(mode_of(&parent), 0o755);
        // Missing folders are created 0700, parents included.
        let fresh = dir.path().join("a/b");
        create_private_dir_all(&fresh).expect("create");
        assert_eq!(mode_of(&fresh), 0o700);
        assert_eq!(mode_of(&dir.path().join("a")), 0o700);
    }

    #[test]
    fn a_symlink_the_user_owns_to_a_folder_the_user_owns_is_followed() {
        let dir = tempfile::tempdir().expect("tempdir");
        let real = dir.path().join("real");
        std::fs::create_dir(&real).expect("mkdir");
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&real, &link).expect("symlink");
        create_private_dir_all(&link).expect("an owned symlink to an owned folder is accepted");
        assert_eq!(mode_of(&real), 0o700, "the target ends up private");
        assert!(
            std::fs::symlink_metadata(&link)
                .expect("lstat")
                .file_type()
                .is_symlink(),
            "the link itself is left in place"
        );
        // A file where the leaf should be is refused.
        let file = dir.path().join("file");
        std::fs::write(&file, b"").expect("write");
        assert!(create_private_dir_all(&file).is_err());
    }

    #[test]
    fn a_symlink_to_another_users_folder_is_refused() {
        // `/` belongs to root; as root the check cannot be shown (and must not chmod `/`).
        if rustix::process::geteuid().is_root() {
            return;
        }
        let dir = tempfile::tempdir().expect("tempdir");
        let link = dir.path().join("link");
        std::os::unix::fs::symlink("/", &link).expect("symlink");
        let err = create_private_dir_all(&link).expect_err("root's folder is refused");
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        // A symlink owned by another user cannot be made without root, so the link-owner
        // refusal (the same PermissionDenied, from the lstat uid) has no test here.
    }

    #[test]
    fn a_dangling_symlink_and_a_symlink_to_a_file_fail() {
        let dir = tempfile::tempdir().expect("tempdir");
        let dangling = dir.path().join("dangling");
        std::os::unix::fs::symlink(dir.path().join("missing"), &dangling).expect("symlink");
        let err = create_private_dir_all(&dangling).expect_err("a dangling link fails");
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert!(
            !dir.path().join("missing").exists(),
            "nothing is created through it"
        );
        let file = dir.path().join("file");
        std::fs::write(&file, b"").expect("write");
        let to_file = dir.path().join("to-file");
        std::os::unix::fs::symlink(&file, &to_file).expect("symlink");
        let err = create_private_dir_all(&to_file).expect_err("a link to a file fails");
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
    }

    #[test]
    fn another_users_leaf_folder_is_refused() {
        // `/` belongs to root; as root the check cannot be shown (and must not chmod `/`).
        if rustix::process::geteuid().is_root() {
            return;
        }
        let err = create_private_dir_all(Path::new("/")).expect_err("root's folder is refused");
        assert!(
            err.to_string().contains("another user"),
            "refused by the owner check, not by a failed chmod: {err}"
        );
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
