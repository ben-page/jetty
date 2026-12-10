//! Linux OS integration for Jetty: paths, the server socket, fd polling,
//! random nonces, the monotonic clock, the system's monospace font (with feature `desktop-settings`, the
//! desktop's setting read from the XDG settings portal through `jetty-dbus`).
//!
//! This crate is the product library crates' home for system calls of their
//! own and for `unsafe` code (a tool may make its own, as
//! `tools/jetty-latency-probe` does through `rustix`). System calls go through
//! `rustix` and peer credentials through `interprocess`; local time goes
//! through the C library (`nix::libc`). Other crates use std's Unix extensions
//! (`std::os::unix`) for what std already wraps, for example `jetty-pty` for
//! the bytes of OS strings (and spawns through `portable-pty`), `jetty-config`
//! for file modes and `jetty-dbus` for its Unix socket. The `unsafe` items
//! are [`dup_master_fd`], the `localtime_r`/`mktime` calls behind
//! [`next_local_midnight`] and, with feature `wayland`, the two
//! foreign-pointer adoptions behind `WaylandSession::new` (eframe's
//! `wl_display` and the window's `wl_surface`) and the libxkbcommon calls of
//! the key tap's xkb wrapper, each documented at its definition.
//! `WaylandSession` is the window's Wayland connection with two capabilities:
//! activation (tokens, raising) and the key tap (keypad keys and the full
//! modifier set, through libxkbcommon loaded at run time).
#![deny(unsafe_code)]

mod clock;
#[cfg(all(target_os = "linux", feature = "desktop-settings"))]
mod desktop;
mod editors;
mod font;
mod host;
mod keys;
mod localtime;
mod lock;
mod open;
mod paths;
mod proc;
mod procfs;
mod random;
mod socket;
mod stdio;
mod user;
#[cfg(feature = "wayland")]
mod wayland;
#[cfg(feature = "wayland")]
mod xkb;

pub use clock::monotonic_ns;
pub use editors::{EditorEnv, EditorSetting, OpenPlan, plan_open};
pub use font::MonospaceFamilies;
pub use host::host_name;
pub use keys::{KeyAction, KeyMods, KeyRecord, KeyTap, KeypadKey, MAX_KEY_RECORDS, NoKeyTap};
pub use localtime::next_local_midnight;
pub use lock::{ServerLock, StateLock, lock_server, lock_state};
pub use open::{Desktop, DesktopApp, XdgDesktop};
pub use paths::{
    APP_ID, PlatformError, config_path, config_path_from, home_dir, home_dir_from, runtime_dir,
    runtime_dir_in, socket_path, socket_path_in, state_dir, state_dir_from,
};
pub use proc::{
    PidFd, ProcIdentity, Ready, Signal, Waker, Writable, create_new_private_file,
    create_private_dir_all, create_private_file, dup_master_fd, file_change_time, file_identity,
    lower_thread_priority, mode_bits, open_read_no_follow, open_read_nonblocking, open_regular,
    poll_pty_and_child, poll_readable, poll_writable_or_woken, proc_cwd, proc_identity,
    process_name, set_nonblocking, utf8_entry_names,
};
pub use procfs::{MAX_GROUP_MEMBERS, ProcFs};
pub use random::random_nonce;
pub use socket::{
    accept, connect, connect_at, listen, listen_at, own_euid, peer_is_us, peer_pid,
    set_read_timeout, shutdown_listener, shutdown_stream, shutdown_stream_write,
};
pub use stdio::redirect_stdout_stderr;
pub use user::{login_shell, passwd_home};
#[cfg(feature = "wayland")]
pub use wayland::{MAX_ACTIVATION_TOKEN, WaylandSession};

/// The server's listening socket and a connected byte stream. Re-exported so
/// other crates need no direct dependency on the transport crate; `&Stream`
/// implements `Read` and `Write`.
pub use interprocess::local_socket::{Listener, Stream};

/// The contract suites for this crate's ports, for adapter crates' own tests.
#[cfg(any(test, feature = "conformance"))]
pub mod conformance {
    pub use crate::keys::conformance::key_tap_conformance;
}
