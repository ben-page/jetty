//! The window's GPU objects (pipeline, layouts, sampler, atlas texture) beside its
//! [`CpuState`].

use super::INSTANCE_SIZE;
use super::cpu::CpuState;
use crate::atlas::{Atlas, FontFamilies, Rect};
use egui_wgpu::wgpu;
use jetty_config::{ColorScheme, CursorStyle, FontSettings, Rgb};

/// State shared by every terminal of one window: pipeline, sampler, atlas texture and CPU atlas.
pub struct RenderShared {
    pub(super) pipeline: wgpu::RenderPipeline,
    pub(super) uniform_bgl: wgpu::BindGroupLayout,
    atlas_bgl: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    texture: wgpu::Texture,
    pub(super) atlas_bg: wgpu::BindGroup,
    /// Atlas rects waiting for upload (reused).
    pending: Vec<Rect>,
    pub(super) cpu: CpuState,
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

/// The atlas layout (texture and sampler) and the uniform layout.
fn bind_group_layouts(device: &wgpu::Device) -> (wgpu::BindGroupLayout, wgpu::BindGroupLayout) {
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
        // The vertex stage reads the viewport, the fragment stage the dim.
        entries: &[bgl_entry(
            0,
            both,
            wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
        )],
    });
    (atlas_bgl, uniform_bgl)
}

/// The instanced quad pipeline drawing into `format`.
fn make_pipeline(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    atlas_bgl: &wgpu::BindGroupLayout,
    uniform_bgl: &wgpu::BindGroupLayout,
) -> wgpu::RenderPipeline {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("jetty_term_shader"),
        source: wgpu::ShaderSource::Wgsl(include_str!("../shader.wgsl").into()),
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("jetty_term_layout"),
        bind_group_layouts: &[Some(atlas_bgl), Some(uniform_bgl)],
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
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
    })
}

impl RenderShared {
    /// Builds the pipeline for `format` and an atlas on the system's fonts for
    /// `fonts`/`emoji_font` at `scale` (pixels per point), with ligatures on when
    /// `fonts.ligatures` says so.
    ///
    /// `system_monospace` is called once, here, whether or not `fonts.family` is set, for the
    /// families the system names for `monospace`, in the order to try them (empty: no answer);
    /// the answer is kept for this value's life. An unset family, here or after
    /// [`RenderShared::set_font`] clears it, asks for the first of them that is installed, else
    /// for "Noto Sans Mono".
    #[must_use]
    pub fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        fonts: &FontSettings,
        emoji_font: &str,
        colors: &ColorScheme,
        scale: f32,
        system_monospace: impl FnOnce() -> Vec<String>,
    ) -> Self {
        let atlas = Atlas::new(fonts, emoji_font, scale, system_monospace);
        Self::with_atlas(device, format, atlas, fonts.ligatures, colors)
    }

    /// As [`RenderShared::new`], with an atlas that draws with the faces in `db` alone
    /// ([`Atlas::with_font_db`]). A hook for the GPU tests (`tests/gpu_smoke.rs`), which draw
    /// with the font bundled for tests; not part of the API.
    #[doc(hidden)]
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
        let (atlas_bgl, uniform_bgl) = bind_group_layouts(device);
        let pipeline = make_pipeline(device, format, &atlas_bgl, &uniform_bgl);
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
            pending: Vec::new(),
            cpu: CpuState::new(atlas, ligatures, colors),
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
        let m = self.cpu.metrics();
        (m.w, m.h)
    }

    /// Applies a new color scheme; all grids rebuild on their next `prepare` when it changed.
    pub fn set_colors(&mut self, c: &ColorScheme) {
        self.cpu.set_colors(c);
    }

    /// Applies the link colours: `hover` underlines the link under the pointer, `armed` draws an
    /// armed link's text and underline. They outlast [`set_colors`](Self::set_colors); all grids
    /// rebuild on their next `prepare` when they changed.
    pub fn set_link_colors(&mut self, hover: Rgb, armed: Rgb) {
        self.cpu.set_link_colors(hover, armed);
    }

    /// Applies the configured cursor style (the shape drawn when the program chose none); all
    /// grids rebuild on their next `prepare` when it changed.
    pub fn set_cursor_style(&mut self, style: CursorStyle) {
        self.cpu.set_cursor_style(style);
    }

    /// Applies the background opacity (clamped to 0.0..=1.0; settings keep it in 0.1..=1.0); all
    /// grids rebuild on their next `prepare` when it changed. Only the default background takes
    /// it: cells with a background of their own stay opaque.
    pub fn set_opacity(&mut self, opacity: f32) {
        self.cpu.set_opacity(opacity);
    }

    /// Sets how far a grid whose [`GridView::focus`](crate::grid::GridView::focus) is
    /// [`PaneFocus::Unfocused`](crate::grid::PaneFocus::Unfocused) is dimmed toward the default
    /// background (clamped to 0.0..=1.0; 0 turns dimming off). Grids pick it up on their next
    /// `prepare` with no rebuild: it is a uniform.
    pub fn set_unfocused_dim(&mut self, dim: f32) {
        self.cpu.set_unfocused_dim(dim);
    }

    /// Applies a new font/scale and fallback list (also use on pixels-per-point changes); the
    /// cell size may change, so re-query [`cell_size`](Self::cell_size) and resize terminals.
    pub fn set_font(&mut self, f: &FontSettings, scale: f32) {
        self.cpu.set_font(f, scale);
    }

    /// Turns programming ligatures on or off (`[font] ligatures`); all grids rebuild on their
    /// next `prepare` when it changed. Off drops the planner and its cache.
    pub fn set_ligatures(&mut self, on: bool) {
        self.cpu.set_ligatures(on);
    }

    /// Applies a new emoji font; all grids rebuild on their next `prepare` when the name changed.
    pub fn set_emoji_font(&mut self, emoji: &str) {
        self.cpu.set_emoji_font(emoji);
    }

    /// The installed font families, read from the font database already in memory (no file
    /// I/O): each face's first family name.
    #[must_use]
    pub fn font_families(&self) -> FontFamilies {
        self.cpu.font_families()
    }

    /// Recreates the texture after growth and uploads the dirty sub-rects.
    pub(super) fn sync_atlas(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        let sheet = &mut self.cpu.atlas_mut().sheet;
        if sheet.take_resized() {
            let (t, bg) = Self::make_texture(device, &self.atlas_bgl, &self.sampler, sheet.size);
            self.texture = t;
            self.atlas_bg = bg;
        }
        sheet.take_dirty(&mut self.pending);
        let size = sheet.size;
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
                sheet.pixels(),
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
