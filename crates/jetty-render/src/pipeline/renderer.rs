//! One terminal's renderer: its GPU buffers, its [`FrameMemory`], and the `prepare` that writes
//! what the memory's plan says.

use super::cpu::CpuState;
use super::frame::{CursorCell, FrameMemory};
use super::{INSTANCE_SIZE, PrepareStats, RenderShared, until_stable};
use crate::grid::{
    FG_SLOTS_PER_CELL, GridView, Instance, RowLayers, RowSearch, SLOTS_PER_CELL, build_row,
    cursor_instance, premul,
};
use bytemuck::{Pod, Zeroable};
use egui_wgpu::wgpu;
use jetty_config::Rgb;
use std::time::Instant;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Uniforms {
    viewport: [f32; 2],
    _pad: [f32; 2],
}

/// Per-terminal GPU state: the instance buffer with the fixed slot layout `[0]` clear, then the
/// background layer `[1 + cell]`, then the foreground layer
/// `[1 + cells + FG_SLOTS_PER_CELL * cell ..]` (`cell = row * cols + col`), last: cursor. It is
/// drawn in buffer order, so every background is below every glyph.
pub(crate) struct GridRenderer {
    pub(super) frame: FrameMemory,
    buffers: GridBuffers,
    rows: RowWriter,
    /// Instances drawn; 0 draws nothing.
    count: u32,
}

/// The GPU buffers of one terminal.
struct GridBuffers {
    instances: wgpu::Buffer,
    uniforms: wgpu::Buffer,
    uniform_bg: Option<wgpu::BindGroup>,
}

/// Builds rows into reused scratch and uploads them.
#[derive(Default)]
struct RowWriter {
    scratch: RowLayers,
    /// One row's other-match columns, rebuilt per row (reused).
    row_matches: Vec<(u16, u16)>,
}

/// The clear's color. At full opacity it is the opaque default background. Below it the clear is
/// fully transparent: the host's central panel is already filled with the default background at
/// `opacity` (premultiplied) under every pane, and blending a second translucent clear over it
/// would stack the two (0.85 would show as about 0.98 inside panes).
fn clear_color(bg: Rgb, opacity: f32) -> [u8; 4] {
    if opacity >= 1.0 {
        premul(bg, 1.0)
    } else {
        [0; 4]
    }
}

fn make_instances(device: &wgpu::Device, count: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("jetty_instances"),
        size: count * INSTANCE_SIZE,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

impl GridBuffers {
    fn new(device: &wgpu::Device) -> Self {
        Self {
            instances: make_instances(device, 1),
            uniforms: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("jetty_uniforms"),
                size: std::mem::size_of::<Uniforms>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            uniform_bg: None,
        }
    }

    /// Grows the instance buffer to `grow_to` slots, if given, and binds the uniforms once.
    fn ensure(
        &mut self,
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        grow_to: Option<u64>,
    ) {
        if let Some(capacity) = grow_to {
            self.instances = make_instances(device, capacity);
        }
        if self.uniform_bg.is_none() {
            self.uniform_bg = Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("jetty_uniform_bg"),
                layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.uniforms.as_entire_binding(),
                }],
            }));
        }
    }

    /// Writes the uniforms and the clear instance of a full rebuild.
    fn write_frame_start(&self, queue: &wgpu::Queue, cpu: &CpuState, viewport_px: [f32; 2]) {
        queue.write_buffer(
            &self.uniforms,
            0,
            bytemuck::bytes_of(&Uniforms {
                viewport: viewport_px,
                _pad: [0.0; 2],
            }),
        );
        let clear = Instance {
            size: viewport_px,
            color: clear_color(cpu.palette().background, cpu.opacity()),
            ..Instance::default()
        };
        queue.write_buffer(&self.instances, 0, bytemuck::bytes_of(&clear));
    }

    /// Writes the cursor instance, the last slot of a `cols` by `rows` grid.
    fn write_cursor(
        &self,
        queue: &wgpu::Queue,
        cpu: &CpuState,
        at: CursorCell,
        (cols, rows): (u16, u16),
    ) {
        let inst = cursor_instance(
            at.cursor,
            cpu.cursor_shape(),
            (cols, rows),
            at.wide,
            at.under,
            cpu.metrics(),
            cpu.palette(),
        );
        let n = u64::from(cols) * u64::from(rows);
        queue.write_buffer(
            &self.instances,
            (1 + n * SLOTS_PER_CELL as u64) * INSTANCE_SIZE,
            bytemuck::bytes_of(&inst),
        );
    }
}

impl RowWriter {
    /// Builds and uploads `rows` of `grid` (each inside the grid); returns how many.
    fn write(
        &mut self,
        cpu: &mut CpuState,
        queue: &wgpu::Queue,
        instances: &wgpu::Buffer,
        grid: &GridView,
        rows: impl Iterator<Item = u16>,
    ) -> u32 {
        let cols = usize::from(grid.cols());
        let cells = cols * usize::from(grid.rows());
        let mut ctx = cpu.row_ctx();
        let mut built = 0;
        for r in rows {
            debug_assert!(
                r < grid.rows(),
                "row {r} outside a grid of {} rows",
                grid.rows()
            );
            self.scratch.clear();
            let sel = grid.selection.and_then(|s| s.cols_on_row(r, grid.cols()));
            self.row_matches.clear();
            if !grid.search_matches.is_empty() {
                self.row_matches.extend(
                    grid.search_matches
                        .iter()
                        .filter_map(|m| m.cols_on_row(r, grid.cols())),
                );
            }
            let search = RowSearch {
                current: grid
                    .search_current
                    .and_then(|s| s.cols_on_row(r, grid.cols())),
                others: &self.row_matches,
            };
            build_row(&mut ctx, grid.row(r), r, sel, search, &mut self.scratch);
            let first = usize::from(r) * cols;
            let bg_at = (1 + first) as u64 * INSTANCE_SIZE;
            let fg_at = (1 + cells + first * FG_SLOTS_PER_CELL) as u64 * INSTANCE_SIZE;
            queue.write_buffer(instances, bg_at, bytemuck::cast_slice(&self.scratch.bg));
            queue.write_buffer(instances, fg_at, bytemuck::cast_slice(&self.scratch.fg));
            built += 1;
        }
        built
    }
}

impl GridRenderer {
    /// An empty renderer; buffers grow on the first `prepare`.
    #[must_use]
    pub(super) fn new(device: &wgpu::Device) -> Self {
        Self {
            frame: FrameMemory::new(),
            buffers: GridBuffers::new(device),
            rows: RowWriter::default(),
            count: 0,
        }
    }

    /// Rebuilds and uploads `grid.dirty_rows` (all rows after a resize, viewport change, atlas
    /// eviction, or color/font change; selection changes mark their own rows), uploads new atlas
    /// rects, and drains `dirty_rows`. `viewport_px` is the paint rect's size in physical px.
    pub(super) fn prepare(
        &mut self,
        shared: &mut RenderShared,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        grid: &mut GridView,
        viewport_px: [f32; 2],
    ) -> PrepareStats {
        let start = Instant::now();
        let mut stats = PrepareStats::default();
        let epoch = shared.cpu.epoch();
        let Some(plan) = self
            .frame
            .plan(grid, epoch, viewport_px, shared.cpu.palette())
        else {
            self.count = 0;
            return stats;
        };
        self.buffers
            .ensure(device, &shared.uniform_bgl, plan.grow_to);
        if plan.full {
            self.buffers
                .write_frame_start(queue, &shared.cpu, viewport_px);
        }
        let (cursor, slots) = (plan.cursor, plan.slots);
        let instances = &self.buffers.instances;
        stats.rows_rebuilt += self.rows.write(
            &mut shared.cpu,
            queue,
            instances,
            grid,
            plan.rows.iter().copied(),
        );
        let after = shared.cpu.epoch();
        let settled = after == epoch
            || until_stable(after, || {
                // The atlas was evicted mid-build: rows built earlier point at dead rects.
                stats.rows_rebuilt +=
                    self.rows
                        .write(&mut shared.cpu, queue, instances, grid, 0..grid.rows());
                shared.cpu.epoch()
            });
        if !settled {
            tracing::debug!("atlas kept evicting within one frame; rebuilding in full next frame");
        }
        self.frame.settle(settled.then(|| shared.cpu.epoch()));
        if let Some(at) = cursor {
            self.buffers
                .write_cursor(queue, &shared.cpu, at, (grid.cols(), grid.rows()));
        }
        stats.glyphs_rasterized = shared.cpu.atlas_mut().take_rasterized();
        shared.sync_atlas(device, queue);
        self.count = u32::try_from(slots).unwrap_or(u32::MAX);
        stats.elapsed = start.elapsed();
        stats
    }

    /// Draws the grid into the egui pass.
    pub(super) fn paint(&self, shared: &RenderShared, pass: &mut wgpu::RenderPass<'static>) {
        let Some(uniform_bg) = &self.buffers.uniform_bg else {
            return;
        };
        if self.count == 0 {
            return;
        }
        pass.set_pipeline(&shared.pipeline);
        pass.set_bind_group(0, &shared.atlas_bg, &[]);
        pass.set_bind_group(1, uniform_bg, &[]);
        pass.set_vertex_buffer(
            0,
            self.buffers
                .instances
                .slice(..u64::from(self.count) * INSTANCE_SIZE),
        );
        pass.draw(0..4, 0..self.count);
    }
}

#[cfg(test)]
mod clear_color_tests {
    use super::*;

    /// "Over" compositing of premultiplied alpha (assumes the pipeline's
    /// `PREMULTIPLIED_ALPHA_BLENDING` blend state).
    fn over(under: f32, over: f32) -> f32 {
        over + under * (1.0 - over)
    }

    #[test]
    fn clear_is_opaque_at_full_opacity_and_empty_below() {
        let bg = jetty_config::Rgb(0x18, 0x40, 0xfe);
        // Full opacity: byte-for-byte the old opaque clear.
        assert_eq!(clear_color(bg, 1.0), [0x18, 0x40, 0xfe, 255]);
        // Below it the panel fill supplies the color; the clear adds nothing.
        assert_eq!(clear_color(bg, 0.5), [0, 0, 0, 0]);
    }

    #[test]
    fn default_background_ends_at_exactly_opacity_alpha() {
        let bg = jetty_config::Rgb(0x18, 0x18, 0x18);
        for opacity in [0.1_f32, 0.5, 0.85, 0.99, 1.0] {
            // The panel fill under the pane has alpha `opacity`; the grid clear goes over it.
            let clear_alpha = f32::from(clear_color(bg, opacity)[3]) / 255.0;
            let effective = over(opacity, clear_alpha);
            assert!(
                (effective - opacity).abs() < 1e-6,
                "{opacity}: effective {effective}"
            );
        }
    }
}
