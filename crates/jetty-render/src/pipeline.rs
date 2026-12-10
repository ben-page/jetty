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
//!    change) plus new atlas sub-rects, then drains `dirty_rows`. The pass runs inside
//!    [`RenderResources::prepare_until_current`], which runs it again when an atlas eviction
//!    during it left a terminal prepared earlier pointing at dead rects;
//! 3. adds `egui_wgpu::Callback::new_paint_callback(rect, TermCallback { key })`.
//!
//! Renderers are kept under a [`ViewKey`]: a terminal's pane, or the Overview's preview, which
//! keeps a renderer of its own even while the window shows the same terminal in a pane.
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

pub use cpu::RowBench;
pub use gpu::RenderShared;
pub use paint_stamp::PaintStamp;
use renderer::GridRenderer;

use crate::grid::{GridView, Instance};
use egui_wgpu::wgpu;
use frame::FrameMemory;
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

/// What a renderer is kept under: a terminal's pane, or the Overview's preview. The preview is a
/// variant of its own, so no terminal id, the largest included, can equal it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ViewKey {
    /// The pane that draws this terminal.
    Terminal(TerminalId),
    /// The Overview's live preview, apart from any pane: a window that previews one of its own
    /// terminals draws it at the preview's size and at the pane's.
    OverviewPreview,
}

impl ViewKey {
    /// The terminal of a pane's key; `None` for the preview.
    #[must_use]
    pub fn terminal(self) -> Option<TerminalId> {
        match self {
            Self::Terminal(t) => Some(t),
            Self::OverviewPreview => None,
        }
    }
}

/// What the app stores in egui-wgpu's `CallbackResources`: the window's [`RenderShared`] and one
/// renderer per [`ViewKey`].
pub struct RenderResources {
    /// Shared pipeline and atlas.
    pub shared: RenderShared,
    renderers: HashMap<ViewKey, GridRenderer>,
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

    /// Prepares `key`'s renderer (created on first use): rebuilds and uploads `grid`'s dirty
    /// rows (every row after a resize, viewport change, atlas eviction, or colour or font
    /// change), uploads new atlas rects, and drains the dirty rows. `viewport_px` is the paint
    /// rect's size in physical px.
    pub fn prepare(
        &mut self,
        key: ViewKey,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        grid: &mut GridView,
        viewport_px: [f32; 2],
    ) -> PrepareStats {
        let r = self
            .renderers
            .entry(key)
            .or_insert_with(|| GridRenderer::new(device));
        r.prepare(&mut self.shared, device, queue, grid, viewport_px)
    }

    /// Drops the GPU state kept under `key` (a closed terminal, a closed preview).
    pub fn remove(&mut self, key: ViewKey) {
        self.renderers.remove(&key);
    }

    /// Whether a renderer prepared since the last call is behind the shared epoch: an atlas
    /// eviction (or a font or settings change) after it built its rows left it pointing at
    /// rects that may be dead, so painting it now would draw the wrong glyphs. Read from CPU
    /// values alone; clears the record. A renderer not prepared since (a hidden terminal) is
    /// not counted: its next `prepare` rebuilds it in full.
    pub fn any_prepared_behind(&mut self) -> bool {
        let epoch = self.shared.cpu.epoch();
        any_behind(self.renderers.values_mut().map(|r| &mut r.frame), epoch)
    }

    /// Runs `pass`, which prepares every terminal the frame paints, then runs it again while
    /// [`any_prepared_behind`](Self::any_prepared_behind) says a renderer it prepared is
    /// behind, at most `MAX_REBUILD_PASSES` passes in all. `false`: still behind after the
    /// last pass (the atlas evicts on every pass); request a repaint, and the next frame
    /// rebuilds it. Allocates nothing.
    pub fn prepare_until_current(&mut self, mut pass: impl FnMut(&mut Self)) -> bool {
        until_current(|| {
            pass(self);
            !self.any_prepared_behind()
        })
    }
}

/// Paint callback for one view; its renderer is looked up in [`RenderResources`].
pub struct TermCallback {
    /// The view to draw.
    pub key: ViewKey,
}

impl egui_wgpu::CallbackTrait for TermCallback {
    fn paint(
        &self,
        _info: egui::PaintCallbackInfo,
        pass: &mut wgpu::RenderPass<'static>,
        resources: &egui_wgpu::CallbackResources,
    ) {
        if let Some(res) = resources.get::<RenderResources>()
            && let Some(r) = res.renderers.get(&self.key)
        {
            r.paint(&res.shared, pass);
            res.paint_stamp.stamp();
        }
    }
}

impl RenderResources {
    /// Paints `key` without egui (used by the offscreen smoke test).
    #[doc(hidden)]
    pub fn paint_for_test(&self, key: ViewKey, pass: &mut wgpu::RenderPass<'static>) {
        if let Some(r) = self.renderers.get(&key) {
            r.paint(&self.shared, pass);
        }
    }
}

/// Most full rebuild passes one `prepare` runs after an atlas eviction, and most prepare passes
/// [`RenderResources::prepare_until_current`] runs in one frame.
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

/// Whether any of `frames` planned since the last check is behind `epoch`
/// ([`FrameMemory::take_behind`]). Reads every one, so each one's mark is cleared.
fn any_behind<'a>(frames: impl Iterator<Item = &'a mut FrameMemory>, epoch: u64) -> bool {
    frames.fold(false, |behind, f| f.take_behind(epoch) | behind)
}

/// Runs `pass` (a prepare pass returning whether every renderer it prepared is current) until
/// it returns `true`, at most [`MAX_REBUILD_PASSES`] times. `false` means it never did.
fn until_current(mut pass: impl FnMut() -> bool) -> bool {
    (0..MAX_REBUILD_PASSES).any(|_| pass())
}

#[cfg(test)]
mod eviction_tests;

#[cfg(test)]
mod view_key_tests {
    use super::ViewKey;
    use jetty_protocol::TerminalId;
    use std::collections::HashMap;

    #[test]
    fn the_preview_key_equals_no_terminal_key() {
        // The first ids the server hands out, and the largest id a terminal can have.
        for id in [0, 1, 2, u64::MAX - 1, u64::MAX] {
            let t = TerminalId::from(id);
            assert_ne!(
                ViewKey::OverviewPreview,
                ViewKey::Terminal(t),
                "terminal {id}"
            );
            assert_eq!(ViewKey::Terminal(t).terminal(), Some(t));
        }
        assert_eq!(ViewKey::OverviewPreview.terminal(), None);
        // A window previewing a terminal it also shows in a pane keeps two renderers, and
        // dropping the preview's leaves the pane's.
        let t = TerminalId::from(u64::MAX);
        let mut renderers = HashMap::new();
        renderers.insert(ViewKey::Terminal(t), "pane");
        renderers.insert(ViewKey::OverviewPreview, "preview");
        assert_eq!(renderers.len(), 2);
        renderers.remove(&ViewKey::OverviewPreview);
        assert_eq!(renderers.get(&ViewKey::Terminal(t)), Some(&"pane"));
    }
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

#[cfg(test)]
mod shader_tests {
    use egui_wgpu::wgpu::naga::{
        Expression,
        front::wgsl,
        valid::{Capabilities, ValidationFlags, Validator},
    };

    /// naga disables its fragment-stage uniformity analysis (`DISABLE_UNIFORMITY_REQ_FOR_FRAGMENT_STAGE`
    /// in `valid/analyzer.rs`), so `Validator` alone cannot catch an implicit-level sample under
    /// non-uniform control flow, which Tint and WebGPU reject. This test validates the module, then
    /// rejects every sample whose level comes from derivatives.
    #[test]
    fn the_shader_passes_the_uniformity_check() {
        let module = wgsl::parse_str(include_str!("shader.wgsl")).expect("shader.wgsl parses");
        let result =
            Validator::new(ValidationFlags::all(), Capabilities::empty()).validate(&module);
        if let Err(e) = result {
            panic!(
                "shader.wgsl fails validation: {}",
                e.emit_to_string("shader.wgsl")
            );
        }
        let implicit = module
            .entry_points
            .iter()
            .map(|ep| &ep.function)
            .chain(module.functions.iter().map(|(_, f)| f))
            .flat_map(|f| f.expressions.iter())
            .filter(|(_, e)| matches!(e, Expression::ImageSample { level, .. } if level.implicit_derivatives()))
            .count();
        assert_eq!(
            implicit, 0,
            "textureSample and textureSampleBias need uniform control flow; use textureSampleLevel"
        );
    }
}
