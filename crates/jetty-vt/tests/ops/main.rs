//! Behavior of the grid operations through the public API, one module per operation family.

#[path = "../support/common.rs"]
mod shared;

mod charset;
mod common;
mod cursor;
mod edit;
mod erase;
mod save;
mod scroll;
mod sgr;
mod styles;
mod tabs;
