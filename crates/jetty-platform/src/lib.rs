//! Linux OS integration for Jetty: paths, the server socket, fd polling.
//!
//! This crate is the only place that talks to the OS directly. It contains no
//! `unsafe`: system calls go through `rustix` and peer credentials through
//! `interprocess`.

mod paths;
mod proc;
mod socket;

pub use paths::{
    APP_ID, PlatformError, config_path, config_path_from, runtime_dir, runtime_dir_in, socket_path,
    socket_path_in, state_dir, state_dir_from,
};
pub use proc::{create_private_dir_all, create_private_file, poll_readable, proc_cwd};
pub use socket::{
    ServerLock, connect, connect_at, listen, listen_at, lock_server, own_euid, peer_is_us,
};
