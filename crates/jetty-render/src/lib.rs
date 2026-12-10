//! wgpu terminal-grid renderer drawn inside egui via `egui_wgpu` paint callbacks.
#![forbid(unsafe_code)]
#![warn(unreachable_pub)]
// Pixel and cell arithmetic: every value is bounded (grid <= 1000 cells per axis, atlas <= 4096
// texels, glyph bitmaps a few hundred px), so these numeric casts cannot truncate in practice,
// and graphics math reads best with short names.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::many_single_char_names,
    clippy::similar_names
)]

mod atlas;
mod boxdraw;
mod color;
mod emoji;
mod fallback;
mod families;
mod gpu_errors;
mod grid;
mod ligature;
mod pipeline;
mod raster;
mod sheet;

// What other crates use, and nothing else (standards §2).
pub use families::FontFamilies;
pub use gpu_errors::{ValidationPolicy, device_lost_callback, uncaptured_error_handler};
pub use grid::{GridView, LinkLook, PaneFocus, SelRange};
pub use pipeline::{
    PaintStamp, PrepareStats, RenderResources, RenderShared, TermCallback, ViewKey,
};

// Hooks for the benches and the GPU tests; not part of the API.
#[doc(hidden)]
pub use pipeline::RowBench;
