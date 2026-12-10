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

use crate::atlas::{Atlas, Rect};
use crate::color::Palette;
use crate::grid::{
    FG_SLOTS_PER_CELL, GridView, Instance, RowCtx, RowLayers, RowSearch, SLOTS_PER_CELL, build_row,
    cursor_instance, cursor_shape_of, premul,
};
use crate::ligature::LigaturePlanner;
use bytemuck::{Pod, Zeroable};
use egui_wgpu::wgpu;
use jetty_config::{ColorScheme, CursorStyle, FontSettings, Rgb};
use jetty_protocol::{CursorShape, TerminalId, flags};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

const INSTANCE_SIZE: u64 = std::mem::size_of::<Instance>() as u64;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Uniforms {
    viewport: [f32; 2],
    _pad: [f32; 2],
}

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

/// State shared by every terminal of one window: pipeline, sampler, atlas texture and CPU atlas.
pub struct RenderShared {
    pipeline: wgpu::RenderPipeline,
    uniform_bgl: wgpu::BindGroupLayout,
    atlas_bgl: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    texture: wgpu::Texture,
    atlas_bg: wgpu::BindGroup,
    atlas: Atlas,
    palette: Palette,
    /// The shape drawn for a cursor the program left unset.
    cursor_shape: CursorShape,
    /// How opaque the default background is, 0.1 to 1.0.
    opacity: f32,
    color_epoch: u64,
    /// The ligature planner while `[font] ligatures` is on.
    ligatures: Option<LigaturePlanner>,
    pending: Vec<Rect>,
}

fn bgl_entry(
    binding: u32,
    vis: wgpu::ShaderStages,
    ty: wgpu::BindingType,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: vis,
        ty,
        count: None,
    }
}

impl RenderShared {
    /// Builds the pipeline for `format` and an atlas on the system's fonts for
    /// `fonts`/`emoji_font` at `scale` (pixels per point), with ligatures on when
    /// `fonts.ligatures` says so.
    #[must_use]
    pub fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        fonts: &FontSettings,
        emoji_font: &str,
        colors: &ColorScheme,
        scale: f32,
    ) -> Self {
        let atlas = Atlas::new(fonts, emoji_font, scale);
        Self::with_atlas(device, format, atlas, fonts.ligatures, colors)
    }

    /// As [`RenderShared::new`], with an atlas that draws with the faces in `db` alone
    /// ([`Atlas::with_font_db`]).
    #[must_use]
    pub fn with_font_db(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        db: cosmic_text::fontdb::Database,
        fonts: &FontSettings,
        emoji_font: &str,
        colors: &ColorScheme,
        scale: f32,
    ) -> Self {
        let atlas = Atlas::with_font_db(db, fonts, emoji_font, scale);
        Self::with_atlas(device, format, atlas, fonts.ligatures, colors)
    }

    fn with_atlas(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        mut atlas: Atlas,
        ligatures: bool,
        colors: &ColorScheme,
    ) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("jetty_term_shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shader.wgsl").into()),
        });
        let both = wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT;
        let atlas_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("jetty_atlas_bgl"),
            entries: &[
                bgl_entry(
                    0,
                    both,
                    wgpu::BindingType::Texture {
                        multisampled: false,
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                    },
                ),
                bgl_entry(
                    1,
                    wgpu::ShaderStages::FRAGMENT,
                    wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                ),
            ],
        });
        let uniform_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("jetty_uniform_bgl"),
            entries: &[bgl_entry(
                0,
                wgpu::ShaderStages::VERTEX,
                wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
            )],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("jetty_term_layout"),
            bind_group_layouts: &[Some(&atlas_bgl), Some(&uniform_bgl)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("jetty_term_pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: INSTANCE_SIZE,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Float32x4, 3 => Unorm8x4, 4 => Uint32],
                })],
            },
            primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleStrip, ..Default::default() },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("jetty_atlas_sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let _ = atlas.sheet.take_resized();
        let (texture, atlas_bg) =
            Self::make_texture(device, &atlas_bgl, &sampler, atlas.sheet.size);
        Self {
            pipeline,
            uniform_bgl,
            atlas_bgl,
            sampler,
            texture,
            atlas_bg,
            atlas,
            palette: Palette::new(colors),
            cursor_shape: CursorShape::Block,
            opacity: 1.0,
            color_epoch: 0,
            ligatures: ligatures.then(LigaturePlanner::new),
            pending: Vec::new(),
        }
    }

    fn make_texture(
        device: &wgpu::Device,
        bgl: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        size: u32,
    ) -> (wgpu::Texture, wgpu::BindGroup) {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("jetty_atlas"),
            size: wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("jetty_atlas_bg"),
            layout: bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
            ],
        });
        (texture, bg)
    }

    /// Cell size in physical pixels (whole numbers).
    #[must_use]
    pub fn cell_size(&self) -> (f32, f32) {
        (self.atlas.metrics.w, self.atlas.metrics.h)
    }

    /// Applies a new color scheme; all grids rebuild on their next `prepare`.
    pub fn set_colors(&mut self, c: &ColorScheme) {
        self.palette = Palette::new(c);
        self.color_epoch += 1;
    }

    /// Applies the configured cursor style (the shape drawn when the program chose none); all
    /// grids rebuild on their next `prepare` when it changed.
    pub fn set_cursor_style(&mut self, style: CursorStyle) {
        let shape = cursor_shape_of(style);
        if shape != self.cursor_shape {
            self.cursor_shape = shape;
            self.color_epoch += 1;
        }
    }

    /// Applies the background opacity (clamped to 0.0..=1.0; settings keep it in 0.1..=1.0); all
    /// grids rebuild on their next `prepare` when it changed. Only the default background takes
    /// it: cells with a background of their own stay opaque.
    pub fn set_opacity(&mut self, opacity: f32) {
        let opacity = if opacity.is_nan() {
            1.0
        } else {
            opacity.clamp(0.0, 1.0)
        };
        if opacity.to_bits() != self.opacity.to_bits() {
            self.opacity = opacity;
            self.color_epoch += 1;
        }
    }

    /// Applies a new font/scale and fallback list (also use on pixels-per-point changes); the
    /// cell size may change, so re-query [`cell_size`](Self::cell_size) and resize terminals.
    pub fn set_font(&mut self, f: &FontSettings, scale: f32) {
        self.atlas.set_font(f, scale);
        if let Some(planner) = &mut self.ligatures {
            planner.clear();
        }
    }

    /// Turns programming ligatures on or off (`[font] ligatures`); all grids rebuild on their
    /// next `prepare` when it changed. Off drops the planner and its cache.
    pub fn set_ligatures(&mut self, on: bool) {
        if on != self.ligatures.is_some() {
            self.ligatures = on.then(LigaturePlanner::new);
            self.color_epoch += 1;
        }
    }

    /// Applies a new emoji font; all grids rebuild on their next `prepare` when the name changed.
    pub fn set_emoji_font(&mut self, emoji: &str) {
        self.atlas.set_emoji_font(emoji);
    }

    /// The installed font families (see [`Atlas::font_families`]).
    #[must_use]
    pub fn font_families(&self) -> crate::atlas::FontFamilies {
        self.atlas.font_families()
    }

    /// Changes when anything cached in instances became invalid.
    fn epoch(&self) -> u64 {
        self.atlas.epoch() + self.color_epoch
    }

    /// Recreates the texture after growth and uploads the dirty sub-rects.
    fn sync_atlas(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        if self.atlas.sheet.take_resized() {
            let (t, bg) = Self::make_texture(
                device,
                &self.atlas_bgl,
                &self.sampler,
                self.atlas.sheet.size,
            );
            self.texture = t;
            self.atlas_bg = bg;
        }
        self.atlas.sheet.take_dirty(&mut self.pending);
        let size = self.atlas.sheet.size;
        for r in self.pending.drain(..) {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: r.x,
                        y: r.y,
                        z: 0,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                self.atlas.sheet.pixels(),
                wgpu::TexelCopyBufferLayout {
                    offset: (u64::from(r.y) * u64::from(size) + u64::from(r.x)) * 4,
                    bytes_per_row: Some(4 * size),
                    rows_per_image: None,
                },
                wgpu::Extent3d {
                    width: r.w,
                    height: r.h,
                    depth_or_array_layers: 1,
                },
            );
        }
    }
}

/// Per-terminal GPU state: the instance buffer with the fixed slot layout `[0]` clear, then the
/// background layer `[1 + cell]`, then the foreground layer
/// `[1 + cells + FG_SLOTS_PER_CELL * cell ..]` (`cell = row * cols + col`), last: cursor. It is
/// drawn in buffer order, so every background is below every glyph.
pub struct GridRenderer {
    instances: wgpu::Buffer,
    capacity: u64,
    uniforms: wgpu::Buffer,
    uniform_bg: Option<wgpu::BindGroup>,
    dims: (u16, u16),
    viewport_px: [f32; 2],
    seen_epoch: Option<u64>,
    last_selection: Option<crate::grid::SelRange>,
    /// The search highlights last built, tracked like `last_selection` (reused).
    last_search_current: Option<crate::grid::SelRange>,
    last_search_matches: Vec<crate::grid::SelRange>,
    /// One row's other-match columns, rebuilt per row (reused).
    row_matches: Vec<(u16, u16)>,
    last_cursor: Option<(jetty_protocol::CursorView, bool)>,
    scratch: RowLayers,
    count: u32,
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

impl GridRenderer {
    /// An empty renderer; buffers grow on the first `prepare`.
    #[must_use]
    pub fn new(device: &wgpu::Device) -> Self {
        Self {
            instances: make_instances(device, 1),
            capacity: 1,
            uniforms: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("jetty_uniforms"),
                size: std::mem::size_of::<Uniforms>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            uniform_bg: None,
            dims: (0, 0),
            viewport_px: [0.0; 2],
            seen_epoch: None,
            last_selection: None,
            last_search_current: None,
            last_search_matches: Vec::new(),
            row_matches: Vec::new(),
            last_cursor: None,
            scratch: RowLayers::default(),
            count: 0,
        }
    }

    /// Rebuilds and uploads `grid.dirty_rows` (all rows after a resize, viewport change, atlas
    /// eviction, or color/font change; selection changes mark their own rows), uploads new atlas
    /// rects, and drains `dirty_rows`. `viewport_px` is the paint rect's size in physical px.
    pub fn prepare(
        &mut self,
        shared: &mut RenderShared,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        grid: &mut GridView,
        viewport_px: [f32; 2],
    ) -> PrepareStats {
        let start = Instant::now();
        let mut stats = PrepareStats::default();
        let (cols, rows) = (grid.cols, grid.rows);
        if cols == 0 || rows == 0 || !grid.is_consistent() {
            if cols != 0 && rows != 0 {
                tracing::debug!(
                    cells = grid.cells.len(),
                    cols,
                    rows,
                    "grid cells do not match cols * rows; drawing nothing"
                );
            }
            // Force a full rebuild once the grid is consistent again.
            self.seen_epoch = None;
            self.count = 0;
            grid.dirty_rows.clear();
            return stats;
        }
        let n = u64::from(cols) * u64::from(rows);
        let total = 2 + n * SLOTS_PER_CELL as u64;
        let mut full = self.seen_epoch != Some(shared.epoch())
            || self.dims != (cols, rows)
            || self.viewport_px.map(f32::to_bits) != viewport_px.map(f32::to_bits);
        if total > self.capacity {
            self.capacity = total.next_power_of_two();
            self.instances = make_instances(device, self.capacity);
            full = true;
        }
        if self.uniform_bg.is_none() {
            self.uniform_bg = Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("jetty_uniform_bg"),
                layout: &shared.uniform_bgl,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.uniforms.as_entire_binding(),
                }],
            }));
        }
        if full {
            self.dims = (cols, rows);
            self.viewport_px = viewport_px;
            self.last_cursor = None;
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
                color: clear_color(shared.palette.background, shared.opacity),
                ..Instance::default()
            };
            queue.write_buffer(&self.instances, 0, bytemuck::bytes_of(&clear));
            grid.dirty_rows.clear();
            grid.dirty_rows.extend(0..rows);
        }
        if grid.selection != self.last_selection {
            for s in [self.last_selection, grid.selection].into_iter().flatten() {
                grid.dirty_rows.extend(s.start.0..=s.end.0.min(rows - 1));
            }
            self.last_selection = grid.selection;
        }
        if grid.search_current != self.last_search_current
            || grid.search_matches != self.last_search_matches
        {
            let old = self
                .last_search_current
                .iter()
                .chain(&self.last_search_matches);
            let new = grid.search_current.iter().chain(&grid.search_matches);
            for s in old.chain(new) {
                grid.dirty_rows.extend(s.start.0..=s.end.0.min(rows - 1));
            }
            self.last_search_current = grid.search_current;
            self.last_search_matches.clone_from(&grid.search_matches);
        }
        grid.dirty_rows.sort_unstable();
        grid.dirty_rows.dedup();

        let epoch = shared.epoch();
        self.rebuild_rows(shared, queue, grid, false, &mut stats);
        let after = shared.epoch();
        let settled = after == epoch
            || until_stable(after, || {
                // The atlas was evicted mid-build: rows built earlier point at dead rects.
                self.rebuild_rows(shared, queue, grid, true, &mut stats);
                shared.epoch()
            });
        if settled {
            self.seen_epoch = Some(shared.epoch());
        } else {
            tracing::debug!("atlas kept evicting within one frame; rebuilding in full next frame");
            self.seen_epoch = None;
        }
        grid.dirty_rows.clear();

        let wide = grid.cursor.col < cols
            && grid.cursor.row < rows
            && grid
                .row(grid.cursor.row)
                .get(usize::from(grid.cursor.col))
                .is_some_and(|c| c.style.flags & flags::WIDE != 0);
        if self.last_cursor != Some((grid.cursor, wide)) {
            self.last_cursor = Some((grid.cursor, wide));
            let inst = cursor_instance(
                grid.cursor,
                shared.cursor_shape,
                cols,
                rows,
                wide,
                &shared.atlas.metrics,
                &shared.palette,
            );
            queue.write_buffer(
                &self.instances,
                (1 + n * SLOTS_PER_CELL as u64) * INSTANCE_SIZE,
                bytemuck::bytes_of(&inst),
            );
        }
        stats.glyphs_rasterized = shared.atlas.take_rasterized();
        shared.sync_atlas(device, queue);
        self.count = u32::try_from(total).unwrap_or(u32::MAX);
        stats.elapsed = start.elapsed();
        stats
    }

    fn rebuild_rows(
        &mut self,
        shared: &mut RenderShared,
        queue: &wgpu::Queue,
        grid: &GridView,
        all: bool,
        stats: &mut PrepareStats,
    ) {
        let cols = usize::from(grid.cols);
        let cells = cols * usize::from(grid.rows);
        let mut ctx = RowCtx {
            atlas: &mut shared.atlas,
            palette: &shared.palette,
            ligatures: shared.ligatures.as_mut(),
        };
        let list: &mut dyn Iterator<Item = u16> = if all {
            &mut (0..grid.rows)
        } else {
            &mut grid.dirty_rows.iter().copied()
        };
        for r in list {
            if r >= grid.rows {
                continue;
            }
            self.scratch.clear();
            let sel = grid.selection.and_then(|s| s.cols_on_row(r, grid.cols));
            self.row_matches.clear();
            if !grid.search_matches.is_empty() {
                self.row_matches.extend(
                    grid.search_matches
                        .iter()
                        .filter_map(|m| m.cols_on_row(r, grid.cols)),
                );
            }
            let search = RowSearch {
                current: grid
                    .search_current
                    .and_then(|s| s.cols_on_row(r, grid.cols)),
                others: &self.row_matches,
            };
            build_row(&mut ctx, grid.row(r), r, sel, search, &mut self.scratch);
            let first = usize::from(r) * cols;
            let bg_at = (1 + first) as u64 * INSTANCE_SIZE;
            let fg_at = (1 + cells + first * FG_SLOTS_PER_CELL) as u64 * INSTANCE_SIZE;
            queue.write_buffer(
                &self.instances,
                bg_at,
                bytemuck::cast_slice(&self.scratch.bg),
            );
            queue.write_buffer(
                &self.instances,
                fg_at,
                bytemuck::cast_slice(&self.scratch.fg),
            );
            stats.rows_rebuilt += 1;
        }
    }

    /// Draws the grid into the egui pass.
    pub fn paint(&self, shared: &RenderShared, pass: &mut wgpu::RenderPass<'static>) {
        let Some(uniform_bg) = &self.uniform_bg else {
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
            self.instances
                .slice(..u64::from(self.count) * INSTANCE_SIZE),
        );
        pass.draw(0..4, 0..self.count);
    }
}

/// When a frame's terminals were painted, for the client's latency trace: the app installs one in
/// [`RenderResources`] and reads it on its next frame.
///
/// [`TermCallback::paint`] runs after tessellation, just before egui-wgpu submits the frame. Each
/// paint stores the clock's time over the one before, so the frame's *last* terminal paint counts:
/// the moment the frame's terminal draws are all recorded, the nearest to the submit, so what
/// follows it is submit, GPU, present and the compositor. The clock is injected; this crate reads
/// none and logs nothing. Without a clock (off), a paint costs one check and stores nothing.
pub struct PaintStamp {
    clock: Option<fn() -> u64>,
    /// The last paint's time since the last [`take`](Self::take); 0 when none.
    at: AtomicU64,
}

impl PaintStamp {
    /// Stamps paints with `clock`, or nothing when it is `None`.
    #[must_use]
    pub fn new(clock: Option<fn() -> u64>) -> Self {
        Self {
            clock,
            at: AtomicU64::new(0),
        }
    }

    /// Stamps nothing.
    #[must_use]
    pub fn off() -> Self {
        Self::new(None)
    }

    /// A terminal was painted now: keeps the clock's time, over any earlier paint's.
    pub fn stamp(&self) {
        if let Some(clock) = self.clock {
            self.at.store(clock(), Ordering::Relaxed);
        }
    }

    /// The last paint's time since the previous call, if any terminal was painted.
    pub fn take(&self) -> Option<u64> {
        // A lone value guarding no other data, read on the thread that paints: relaxed is enough.
        Some(self.at.swap(0, Ordering::Relaxed)).filter(|&at| at != 0)
    }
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
mod paint_stamp_tests {
    use super::*;

    /// A clock that counts its reads: 1, 2, 3...
    fn counting_clock() -> u64 {
        static READS: AtomicU64 = AtomicU64::new(0);
        READS.fetch_add(1, Ordering::Relaxed) + 1
    }

    #[test]
    fn the_paint_stamp_is_stored_only_when_on() {
        let off = PaintStamp::off();
        off.stamp();
        off.stamp();
        assert_eq!(off.take(), None);

        let on = PaintStamp::new(Some(counting_clock));
        assert_eq!(on.take(), None, "no paint yet");
        // Two terminals painted in one frame: the last paint counts, once.
        on.stamp();
        let first = on.take().unwrap();
        on.stamp();
        on.stamp();
        assert_eq!(on.take(), Some(first + 2));
        assert_eq!(on.take(), None, "a frame that painted nothing has no stamp");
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
