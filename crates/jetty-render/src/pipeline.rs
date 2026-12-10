//! wgpu glue: the shared pipeline and atlas texture ([`RenderShared`]), per-terminal instance
//! buffers ([`GridRenderer`]) and the egui paint callback ([`TermCallback`]).
//!
//! # Threading and ownership contract
//!
//! Everything here runs on the UI thread. The window's [`RenderResources`] lives in egui-wgpu's
//! `CallbackResources` (inside `RenderState::renderer`'s lock). Each frame the app:
//! 1. applies server updates to its own [`GridView`]s *in place* (no clone of the cells);
//! 2. locks `render_state.renderer.write()`, takes `RenderResources`, and calls
//!    [`RenderResources::prepare`] for each visible terminal, which rebuilds and uploads only
//!    the `dirty_rows` (everything on resize, viewport change, atlas eviction, color or font
//!    change) plus new atlas sub-rects, then drains `dirty_rows`;
//! 3. adds `egui_wgpu::Callback::new_paint_callback(rect, TermCallback { term })`.
//!
//! [`TermCallback::paint`] runs later under egui-wgpu's read lock and only issues draw calls.
//! egui sets the viewport to the callback rect, so the `viewport_px` passed to `prepare` must be
//! that rect's size in physical pixels.
//!
//! # Layout
//!
//! The GPU handles are kept apart from the CPU state, so what a frame rebuilds is decided and
//! tested without a device: `RenderShared` (in `gpu`) holds the window's GPU objects beside its
//! `CpuState` (`cpu`: atlas, palette, cursor shape, opacity, ligatures, settings epoch), and
//! `GridRenderer` (`renderer`) holds one terminal's buffers beside its `FrameMemory` (`frame`),
//! whose `plan` answers which rows a frame rebuilds.

mod cpu;
mod frame;
mod gpu;
mod paint_stamp;
mod renderer;

pub use gpu::RenderShared;
pub use paint_stamp::PaintStamp;
pub use renderer::GridRenderer;

use crate::grid::{GridView, Instance};
use egui_wgpu::wgpu;
use jetty_protocol::TerminalId;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

const INSTANCE_SIZE: u64 = std::mem::size_of::<Instance>() as u64;

/// CPU-side timings and counts for one `prepare` call.
#[derive(Clone, Copy, Debug, Default)]
pub struct PrepareStats {
    /// Rows whose instances were rebuilt.
    pub rows_rebuilt: u32,
    /// Glyphs newly rasterized into the atlas.
    pub glyphs_rasterized: u32,
    /// Time spent in `prepare`.
    pub elapsed: Duration,
}

/// What the app stores in egui-wgpu's `CallbackResources`: the window's [`RenderShared`] and one
/// [`GridRenderer`] per terminal.
pub struct RenderResources {
    /// Shared pipeline and atlas.
    pub shared: RenderShared,
    renderers: HashMap<TerminalId, GridRenderer>,
    /// Stamped by every terminal paint (off unless the app installs one).
    paint_stamp: Arc<PaintStamp>,
}

impl RenderResources {
    /// Wraps `shared` with no terminals yet.
    #[must_use]
    pub fn new(shared: RenderShared) -> Self {
        Self {
            shared,
            renderers: HashMap::new(),
            paint_stamp: Arc::new(PaintStamp::off()),
        }
    }

    /// Every terminal paint from now on stamps `stamp`.
    pub fn set_paint_stamp(&mut self, stamp: Arc<PaintStamp>) {
        self.paint_stamp = stamp;
    }

    /// Prepares `term`'s renderer (created on first use); see [`GridRenderer::prepare`].
    pub fn prepare(
        &mut self,
        term: TerminalId,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        grid: &mut GridView,
        viewport_px: [f32; 2],
    ) -> PrepareStats {
        let r = self
            .renderers
            .entry(term)
            .or_insert_with(|| GridRenderer::new(device));
        r.prepare(&mut self.shared, device, queue, grid, viewport_px)
    }

    /// Drops the GPU state of a closed terminal.
    pub fn remove(&mut self, term: TerminalId) {
        self.renderers.remove(&term);
    }
}

/// Paint callback for one terminal; the renderer is looked up in [`RenderResources`].
pub struct TermCallback {
    /// Terminal to draw.
    pub term: TerminalId,
}

impl egui_wgpu::CallbackTrait for TermCallback {
    fn paint(
        &self,
        _info: egui::PaintCallbackInfo,
        pass: &mut wgpu::RenderPass<'static>,
        resources: &egui_wgpu::CallbackResources,
    ) {
        if let Some(res) = resources.get::<RenderResources>()
            && let Some(r) = res.renderers.get(&self.term)
        {
            r.paint(&res.shared, pass);
            res.paint_stamp.stamp();
        }
    }
}

impl RenderResources {
    /// Paints `term` without egui (used by the offscreen smoke test).
    #[doc(hidden)]
    pub fn paint_for_test(&self, term: TerminalId, pass: &mut wgpu::RenderPass<'static>) {
        if let Some(r) = self.renderers.get(&term) {
            r.paint(&self.shared, pass);
        }
    }
}

/// Most full rebuild passes one `prepare` runs after an atlas eviction.
const MAX_REBUILD_PASSES: usize = 4;

/// Runs `pass` (a rebuild returning the atlas epoch it ended at) until the epoch stops changing,
/// at most [`MAX_REBUILD_PASSES`] times. `start` is the epoch before the first pass. `false`
/// means it never settled.
fn until_stable(start: u64, mut pass: impl FnMut() -> u64) -> bool {
    let mut before = start;
    for _ in 0..MAX_REBUILD_PASSES {
        let after = pass();
        if after == before {
            return true;
        }
        before = after;
    }
    false
}

#[cfg(test)]
mod until_stable_tests {
    use super::*;

    #[test]
    fn until_stable_retries_until_the_epoch_holds() {
        let mut seq = [1u64, 2, 2].into_iter();
        let mut calls = 0;
        let ok = until_stable(0, || {
            calls += 1;
            seq.next().unwrap()
        });
        assert!(ok);
        assert_eq!(calls, 3);
    }

    #[test]
    fn until_stable_gives_up_after_the_bound() {
        let mut calls = 0u64;
        let ok = until_stable(0, || {
            calls += 1;
            calls
        });
        assert!(!ok);
        assert_eq!(calls, MAX_REBUILD_PASSES as u64);
    }
}
