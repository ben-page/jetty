//! wgpu terminal grid renderer, drawn inside an egui paint callback.
//!
//! Instance buffer layout (fixed slots, so dirty rows upload only their own range):
//! `[0]` full-area background, `[1, 1+n)` cell backgrounds, `[1+n, 1+2n)` cell glyphs,
//! `[1+2n]` cursor, where `n = cols * rows`. Empty slots are zero-size quads.

pub mod atlas;

use crate::grid::GridMirror;
use atlas::{ATLAS_SIZE, Atlas};
use bytemuck::{Pod, Zeroable};
use eframe::wgpu;
use spike_proto::{Cell, Rgb, flags};
use std::time::{Duration, Instant};

const DEFAULT_BG: Rgb = Rgb(0x18, 0x18, 0x18);

#[repr(C)]
#[derive(Clone, Copy, Default, Pod, Zeroable)]
struct Instance {
    pos: [f32; 2],
    size: [f32; 2],
    uv: [f32; 4],
    color: [f32; 4],
    kind: u32,
    _pad: [u32; 3],
}

const KIND_FILL: u32 = 0;
const KIND_MASK: u32 = 1;
const KIND_COLOR: u32 = 2;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Uniforms {
    viewport: [f32; 2],
    _pad: [f32; 2],
}

/// CPU-side timings for one `prepare` call.
#[derive(Clone, Copy, Debug, Default)]
pub struct PrepareStats {
    pub rows_rebuilt: u32,
    pub shaped_glyphs: u32,
    pub elapsed: Duration,
}

pub struct TermRenderer {
    pipeline: wgpu::RenderPipeline,
    bind_group: wgpu::BindGroup,
    uniforms: wgpu::Buffer,
    atlas_texture: wgpu::Texture,
    instances: wgpu::Buffer,
    capacity: u64,
    atlas: Atlas,
    shape_rows: bool,
    grid_dims: (u16, u16),
    viewport_px: [f32; 2],
    last_cursor: Option<(u16, u16, bool)>,
    scratch: Vec<Instance>,
}

fn rgba(c: Rgb, alpha: f32) -> [f32; 4] {
    [
        c.0 as f32 / 255.0 * alpha,
        c.1 as f32 / 255.0 * alpha,
        c.2 as f32 / 255.0 * alpha,
        alpha,
    ]
}

impl TermRenderer {
    pub fn new(
        device: &wgpu::Device,
        target_format: wgpu::TextureFormat,
        font_px: f32,
        shape_rows: bool,
    ) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("term_shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shader.wgsl").into()),
        });
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("term_bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let uniforms = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("term_uniforms"),
            size: std::mem::size_of::<Uniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let atlas_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("term_atlas"),
            size: wgpu::Extent3d {
                width: ATLAS_SIZE,
                height: ATLAS_SIZE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("term_sampler"),
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });
        let view = atlas_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("term_bg"),
            layout: &bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniforms.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("term_layout"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("term_pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<Instance>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Float32x4, 3 => Float32x4, 4 => Uint32],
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
                    format: target_format,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let capacity = 1;
        let instances = Self::make_instance_buffer(device, capacity);
        Self {
            pipeline,
            bind_group,
            uniforms,
            atlas_texture,
            instances,
            capacity,
            atlas: Atlas::new(font_px),
            shape_rows,
            grid_dims: (0, 0),
            viewport_px: [1.0, 1.0],
            last_cursor: None,
            scratch: Vec::new(),
        }
    }

    fn make_instance_buffer(device: &wgpu::Device, count: u64) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("term_instances"),
            size: count * std::mem::size_of::<Instance>() as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    /// Cell size in physical pixels.
    pub fn cell_size(&self) -> (f32, f32) {
        (self.atlas.cell_w, self.atlas.cell_h)
    }

    fn slots(&self) -> u64 {
        2 * self.grid_dims.0 as u64 * self.grid_dims.1 as u64 + 2
    }

    /// Rebuilds instances for dirty rows only and uploads the changed buffer ranges.
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        grid: &mut GridMirror,
        viewport_px: [f32; 2],
    ) -> PrepareStats {
        let start = Instant::now();
        let mut stats = PrepareStats::default();
        let dims = (grid.cols, grid.rows);
        let inst_size = std::mem::size_of::<Instance>() as u64;
        if dims != self.grid_dims || viewport_px != self.viewport_px {
            self.grid_dims = dims;
            self.viewport_px = viewport_px;
            if self.slots() > self.capacity {
                self.capacity = self.slots().next_power_of_two();
                self.instances = Self::make_instance_buffer(device, self.capacity);
            }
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
                color: rgba(DEFAULT_BG, 1.0),
                kind: KIND_FILL,
                ..Default::default()
            };
            queue.write_buffer(&self.instances, 0, bytemuck::bytes_of(&clear));
            grid.dirty_rows.clear();
            grid.dirty_rows.extend(0..grid.rows);
            self.last_cursor = None;
        }
        grid.dirty_rows.sort_unstable();
        grid.dirty_rows.dedup();
        let (cols, rows) = (grid.cols as usize, grid.rows as usize);
        let n = (cols * rows) as u64;
        let (cw, ch) = self.cell_size();
        for &r in &grid.dirty_rows {
            let r = r as usize;
            if r >= rows {
                continue;
            }
            let cells = grid.row(r as u16);
            if self.shape_rows {
                let text: String = cells.iter().map(|c| c.ch).collect();
                stats.shaped_glyphs += self.atlas.shape_row(&text) as u32;
            }
            self.scratch.clear();
            for (c, cell) in cells.iter().enumerate() {
                self.scratch.push(bg_instance(cell, c, r, cw, ch));
            }
            for (c, cell) in cells.iter().enumerate() {
                let inst = self.glyph_instance(cell, c, r, cw, ch);
                self.scratch.push(inst);
            }
            let bg_off = (1 + (r * cols) as u64) * inst_size;
            let fg_off = (1 + n + (r * cols) as u64) * inst_size;
            queue.write_buffer(
                &self.instances,
                bg_off,
                bytemuck::cast_slice(&self.scratch[..cols]),
            );
            queue.write_buffer(
                &self.instances,
                fg_off,
                bytemuck::cast_slice(&self.scratch[cols..]),
            );
            stats.rows_rebuilt += 1;
        }
        grid.dirty_rows.clear();
        let cur = (grid.cursor.row, grid.cursor.col, grid.cursor.visible);
        if self.last_cursor != Some(cur) {
            self.last_cursor = Some(cur);
            let inst = if cur.2 {
                Instance {
                    pos: [cur.1 as f32 * cw, cur.0 as f32 * ch],
                    size: [cw, ch],
                    color: rgba(Rgb(0xd8, 0xd8, 0xd8), 0.5),
                    kind: KIND_FILL,
                    ..Default::default()
                }
            } else {
                Instance::default()
            };
            queue.write_buffer(
                &self.instances,
                (1 + 2 * n) * inst_size,
                bytemuck::bytes_of(&inst),
            );
        }
        if self.atlas.dirty {
            self.atlas.dirty = false;
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.atlas_texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                &self.atlas.pixels,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(4 * ATLAS_SIZE),
                    rows_per_image: Some(ATLAS_SIZE),
                },
                wgpu::Extent3d {
                    width: ATLAS_SIZE,
                    height: ATLAS_SIZE,
                    depth_or_array_layers: 1,
                },
            );
        }
        stats.elapsed = start.elapsed();
        stats
    }

    fn glyph_instance(&mut self, cell: &Cell, c: usize, r: usize, cw: f32, ch: f32) -> Instance {
        if cell.flags & flags::WIDE_SPACER != 0 {
            return Instance::default();
        }
        let fg = if cell.flags & flags::INVERSE != 0 {
            cell.bg
        } else {
            cell.fg
        };
        match self.atlas.get(
            cell.ch,
            cell.flags & flags::BOLD != 0,
            cell.flags & flags::ITALIC != 0,
        ) {
            Some(g) if g.color => {
                // Color glyphs (emoji) are scaled to fit their cells, centered.
                let cells = if cell.flags & flags::WIDE != 0 {
                    2.0
                } else {
                    1.0
                };
                let scale = (cw * cells / g.size[0]).min(ch / g.size[1]).min(1.0);
                let size = [g.size[0] * scale, g.size[1] * scale];
                Instance {
                    pos: [
                        c as f32 * cw + (cw * cells - size[0]) / 2.0,
                        r as f32 * ch + (ch - size[1]) / 2.0,
                    ],
                    size,
                    uv: g.uv,
                    color: rgba(fg, 1.0),
                    kind: KIND_COLOR,
                    _pad: [0; 3],
                }
            }
            Some(g) => Instance {
                pos: [c as f32 * cw + g.offset[0], r as f32 * ch + g.offset[1]],
                size: g.size,
                uv: g.uv,
                color: rgba(fg, 1.0),
                kind: KIND_MASK,
                _pad: [0; 3],
            },
            None => Instance::default(),
        }
    }

    pub fn paint(&self, pass: &mut wgpu::RenderPass<'static>) {
        if self.grid_dims.0 == 0 {
            return;
        }
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.set_vertex_buffer(
            0,
            self.instances
                .slice(..self.slots() * std::mem::size_of::<Instance>() as u64),
        );
        pass.draw(0..4, 0..self.slots() as u32);
    }
}

fn bg_instance(cell: &Cell, c: usize, r: usize, cw: f32, ch: f32) -> Instance {
    let bg = if cell.flags & flags::INVERSE != 0 {
        cell.fg
    } else {
        cell.bg
    };
    if bg == DEFAULT_BG {
        return Instance::default();
    }
    let wide = if cell.flags & flags::WIDE != 0 {
        2.0
    } else {
        1.0
    };
    Instance {
        pos: [c as f32 * cw, r as f32 * ch],
        size: [cw * wide, ch],
        color: rgba(bg, 1.0),
        kind: KIND_FILL,
        ..Default::default()
    }
}

/// Paint callback: the renderer lives in egui-wgpu's `CallbackResources`.
pub struct TermPaintCallback;

impl egui_wgpu::CallbackTrait for TermPaintCallback {
    fn paint(
        &self,
        _info: egui::PaintCallbackInfo,
        pass: &mut wgpu::RenderPass<'static>,
        resources: &egui_wgpu::CallbackResources,
    ) {
        if let Some(r) = resources.get::<TermRenderer>() {
            r.paint(pass);
        }
    }
}
