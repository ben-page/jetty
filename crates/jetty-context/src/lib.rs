//! Context providers for Jetty's server: what a terminal's folder belongs to.
//!
//! Today that is git ([`GitProvider`]): the repo (through git's common dir,
//! so every worktree of a repo shares one id), the worktree and the branch.
//! Providers implement `jetty_core::ContextProvider`, may block on I/O, and
//! run only on the context host's thread, never on a PTY reader or the router.
//!
//! This crate depends on `jetty-core` and `jetty-platform` only. It must not
//! depend on the GUI, the wire protocol, the server or any other adapter.
#![forbid(unsafe_code)]

mod git;

pub use git::{GitConfig, GitProvider};
