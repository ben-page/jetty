//! Sequence-level behavior through the public API: replies, modes, keyboard, titles, events, updates and resets.

#[path = "../support/common.rs"]
mod shared;

mod keyboard;
mod marks_cwd;
mod modes;
mod osc;
mod replies;
mod reset;
mod support;
mod sync;
mod titles;
