//! The reference engines' adapters: `alacritty_terminal` and `rio-vt` behind `vt-diff`'s [`Engine`] trait.
//!
//! [`Engine`]: vt_diff::engine::Engine

mod alacritty;
mod output;
mod rio;

pub use alacritty::Alacritty;
pub use rio::Rio;
