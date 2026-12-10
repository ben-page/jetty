//! wgpu terminal-grid renderer drawn inside egui via `egui_wgpu` paint callbacks.
#![forbid(unsafe_code)]
// Pixel and cell arithmetic: every value is bounded (grid <= 1000 cells per axis, atlas <= 4096
// texels, glyph bitmaps a few hundred px), so these numeric casts cannot truncate in practice,
// and graphics math reads best with short names.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::many_single_char_names,
    clippy::similar_names,
    clippy::too_many_lines
)]

pub mod atlas;
pub mod boxdraw;
pub mod color;
pub mod emoji;
mod fallback;
mod families;
pub mod grid;
pub mod ligature;
pub mod pipeline;
mod raster;
mod sheet;
