//! Headless GPU smoke test: renders a small grid to an offscreen texture and checks pixels.
//! Needs a Vulkan/GL adapter, so it is `#[ignore]`d in CI; run with
//! `scripts/check-ignored.sh gpu`. It draws with the font bundled for tests and reads no system
//! font.

#![allow(clippy::pedantic, clippy::expect_used, clippy::unwrap_used)]

use egui_wgpu::wgpu;
use jetty_config::{ColorScheme, FontSettings};
use jetty_protocol::{Color, CursorShape, DecodedCell, Style, TerminalId, flags};
use jetty_render::grid::{GridView, SelRange};
use jetty_render::pipeline::{RenderResources, RenderShared};
use std::future::Future;
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};

struct ThreadWaker(std::thread::Thread);
impl Wake for ThreadWaker {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

fn block_on<F: Future>(f: F) -> F::Output {
    let mut f = Box::pin(f);
    let waker = Waker::from(Arc::new(ThreadWaker(std::thread::current())));
    let mut cx = Context::from_waker(&waker);
    loop {
        if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return v;
        }
        std::thread::park();
    }
}

fn style(fg: Color, bg: Color, flags: u16) -> Style {
    let mut s = Style::default();
    s.fg = fg;
    s.bg = bg;
    s.flags = flags;
    s
}

/// The font bundled for tests (`testdata/fonts/`, ADR-0024) and its family.
const TEST_FONT: &[u8] = include_bytes!("../testdata/fonts/LiberationMono-Regular.ttf");
const TEST_FAMILY: &str = "Liberation Mono";

/// The shared render state for `font` (its family replaced by the test font's), on a database
/// holding only the test font.
fn test_shared(device: &wgpu::Device, font: &FontSettings, colors: &ColorScheme) -> RenderShared {
    let mut db = cosmic_text::fontdb::Database::new();
    db.load_font_data(TEST_FONT.to_vec());
    let mut font = font.clone();
    font.family = Some(TEST_FAMILY.to_owned());
    RenderShared::with_font_db(
        device,
        wgpu::TextureFormat::Rgba8Unorm,
        db,
        &font,
        "Noto Color Emoji",
        colors,
        1.0,
    )
}

/// The cell at row-major index `i`; `GridView` marks its row.
fn cell_mut(grid: &mut GridView, i: usize) -> &mut DecodedCell {
    let cols = usize::from(grid.cols());
    &mut grid.row_mut(u16::try_from(i / cols).unwrap())[i % cols]
}

fn cell(text: &str, style: Style) -> DecodedCell {
    DecodedCell {
        text: text.to_owned(),
        style,
        wide_spacer: false,
    }
}

#[test]
#[ignore = "needs a GPU"]
fn renders_grid_offscreen() {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
        .expect("adapter");
    let (device, queue) =
        block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).expect("device");

    let colors = ColorScheme::default();
    let shared = test_shared(&device, &FontSettings::default(), &colors);
    let (cw, ch) = shared.cell_size();
    let mut res = RenderResources::new(shared);
    let mut grid = GridView::new(6, 3);
    let red = style(Color::Default, Color::Rgb(200, 0, 0), 0);
    *cell_mut(&mut grid, 0) = cell("A", Style::default());
    *cell_mut(&mut grid, 1) = cell(" ", red);
    *cell_mut(&mut grid, 2) = cell("\u{2588}", Style::default());
    *cell_mut(&mut grid, 3) = cell("\u{2500}", Style::default());
    *cell_mut(&mut grid, 4) = cell(
        "\u{1F600}",
        style(Color::Default, Color::Default, flags::WIDE),
    );
    cell_mut(&mut grid, 5).wide_spacer = true;
    *cell_mut(&mut grid, 6) = cell("x", style(Color::Default, Color::Default, flags::UNDERLINE));
    grid.cursor.row = 2;
    grid.cursor.col = 5;
    grid.cursor.visible = true;
    grid.cursor.shape = CursorShape::Block;
    grid.selection = Some(SelRange {
        start: (1, 3),
        end: (1, 3),
        block: false,
    });
    let (w, h) = ((cw * 6.0) as u32, (ch * 3.0) as u32);
    let vp = [w as f32, h as f32];
    let stats = res.prepare(TerminalId::from(1), &device, &queue, &mut grid, vp);
    assert_eq!(stats.rows_rebuilt, 3);
    assert!(grid.dirty_rows().is_empty());
    let again = res.prepare(TerminalId::from(1), &device, &queue, &mut grid, vp);
    assert_eq!(again.rows_rebuilt, 0, "nothing dirty, nothing rebuilt");

    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = tex.create_view(&Default::default());
    let row_bytes = (w * 4).next_multiple_of(256);
    let buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: u64::from(row_bytes * h),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut enc = device.create_command_encoder(&Default::default());
    {
        let mut pass = enc
            .begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            })
            .forget_lifetime();
        res.paint_for_test(TerminalId::from(1), &mut pass);
    }
    enc.copy_texture_to_buffer(
        tex.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buf,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row_bytes),
                rows_per_image: None,
            },
        },
        wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
    );
    queue.submit([enc.finish()]);
    buf.slice(..)
        .map_async(wgpu::MapMode::Read, |r| r.expect("map"));
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("poll");
    let data = buf.slice(..).get_mapped_range().expect("range");
    let px = |x: f32, y: f32| {
        let i = (y as u32 * row_bytes + x as u32 * 4) as usize;
        [data[i], data[i + 1], data[i + 2], data[i + 3]]
    };
    let bg = colors.background;
    assert_eq!(
        px(cw * 0.5, ch * 2.5)[..3],
        [bg.0, bg.1, bg.2],
        "empty cell shows scheme background"
    );
    assert_eq!(px(cw * 1.5, ch * 0.5)[..3], [200, 0, 0], "explicit bg cell");
    let fg = colors.foreground;
    assert_eq!(
        px(cw * 2.5, ch * 0.5)[..3],
        [fg.0, fg.1, fg.2],
        "full block fills the cell"
    );
    assert_eq!(
        px(cw * 2.0, ch * 0.5)[..3],
        [fg.0, fg.1, fg.2],
        "no gap at the left edge"
    );
    assert_ne!(
        px(cw * 3.5, ch * 0.5)[..3],
        [bg.0, bg.1, bg.2],
        "horizontal line crosses mid-height"
    );
    assert_ne!(
        px(cw * 3.0, ch * 0.5)[..3],
        [bg.0, bg.1, bg.2],
        "line reaches the cell edge"
    );
    let sel = colors.selection;
    assert_ne!(
        px(cw * 3.5, ch * 1.9)[..3],
        [bg.0, bg.1, bg.2],
        "selected cell tinted (sel {sel:?})"
    );
    let mut lit = 0;
    for y in 0..ch as u32 {
        for x in 0..cw as u32 {
            if px(x as f32, y as f32)[..3] != [bg.0, bg.1, bg.2] {
                lit += 1;
            }
        }
    }
    assert!(lit > 5, "glyph 'A' drew pixels");
    if let Ok(path) = std::env::var("JETTY_SMOKE_DUMP") {
        let mut ppm = format!("P6 {w} {h} 255\n").into_bytes();
        for y in 0..h {
            for x in 0..w {
                ppm.extend_from_slice(&px(x as f32, y as f32)[..3]);
            }
        }
        std::fs::write(path, ppm).expect("dump");
    }
}

/// Prepares `grid` and draws it offscreen; returns the pixels (RGBA rows of `row_bytes`).
fn draw_offscreen(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    res: &mut RenderResources,
    grid: &mut GridView,
    (w, h): (u32, u32),
) -> (Vec<u8>, u32) {
    res.prepare(
        TerminalId::from(1),
        device,
        queue,
        grid,
        [w as f32, h as f32],
    );
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = tex.create_view(&Default::default());
    let row_bytes = (w * 4).next_multiple_of(256);
    let buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: u64::from(row_bytes * h),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut enc = device.create_command_encoder(&Default::default());
    {
        let mut pass = enc
            .begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            })
            .forget_lifetime();
        res.paint_for_test(TerminalId::from(1), &mut pass);
    }
    enc.copy_texture_to_buffer(
        tex.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buf,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row_bytes),
                rows_per_image: None,
            },
        },
        wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
    );
    queue.submit([enc.finish()]);
    buf.slice(..)
        .map_async(wgpu::MapMode::Read, |r| r.expect("map"));
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("poll");
    let data = buf.slice(..).get_mapped_range().expect("range").to_vec();
    (data, row_bytes)
}

#[test]
#[ignore = "needs a GPU"]
fn search_match_tints_its_cells() {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
        .expect("adapter");
    let (device, queue) =
        block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).expect("device");
    let colors = ColorScheme::default();
    let shared = test_shared(&device, &FontSettings::default(), &colors);
    let (cw, ch) = shared.cell_size();
    let mut res = RenderResources::new(shared);
    // Blank cells: only the backgrounds differ.
    let mut grid = GridView::new(4, 3);
    let one = |row, col| SelRange {
        start: (row, col),
        end: (row, col),
        block: false,
    };
    grid.selection = Some(one(0, 1));
    grid.search_current = Some(one(1, 1));
    grid.search_matches = vec![one(1, 1), one(2, 1), one(0, 1)];
    let size = ((cw * 4.0) as u32, (ch * 3.0) as u32);
    let (data, row_bytes) = draw_offscreen(&device, &queue, &mut res, &mut grid, size);
    let px = |col: f32, row: f32| {
        let (x, y) = ((cw * (col + 0.5)) as u32, (ch * (row + 0.5)) as u32);
        let i = (y * row_bytes + x * 4) as usize;
        [data[i], data[i + 1], data[i + 2]]
    };
    let bg = colors.background;
    let plain = px(0.0, 1.0);
    let selected = px(1.0, 0.0);
    let current = px(1.0, 1.0);
    let other = px(1.0, 2.0);
    assert_eq!(plain, [bg.0, bg.1, bg.2], "no highlight");
    for (what, c) in [
        ("selection", selected),
        ("current match", current),
        ("other match", other),
    ] {
        assert_ne!(c, plain, "{what} tinted");
    }
    assert_ne!(current, other, "the current match stands out");
    assert_ne!(current, selected, "a match is not a selection");
    assert_ne!(other, selected, "a match is not a selection");

    // Closing the bar clears the tint (the rows are rebuilt).
    grid.search_current = None;
    grid.search_matches.clear();
    let (data, row_bytes) = draw_offscreen(&device, &queue, &mut res, &mut grid, size);
    let i = ((ch * 1.5) as u32 * row_bytes + (cw * 1.5) as u32 * 4) as usize;
    assert_eq!(&data[i..i + 3], &[bg.0, bg.1, bg.2], "highlight cleared");
}

#[test]
#[ignore = "needs a GPU"]
fn ligatures_rebuild_and_leave_unjoined_text_identical() {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
        .expect("adapter");
    let (device, queue) =
        block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).expect("device");
    // The test font has no programming ligatures: turning them on must not change a pixel.
    let colors = ColorScheme::default();
    let shared = test_shared(&device, &FontSettings::default(), &colors);
    let (cw, ch) = shared.cell_size();
    let mut res = RenderResources::new(shared);
    let text = "a->b != c :: d === e <= f";
    let cols = text.chars().count() as u16;
    let mut grid = GridView::new(cols, 2);
    for (i, c) in text.chars().enumerate() {
        *cell_mut(&mut grid, i) = cell(&c.to_string(), Style::default());
    }
    grid.selection = Some(SelRange {
        start: (0, 1),
        end: (0, 2),
        block: false,
    });
    let size = ((cw * f32::from(cols)) as u32, (ch * 2.0) as u32);
    let (off, _) = draw_offscreen(&device, &queue, &mut res, &mut grid, size);

    res.shared.set_ligatures(true);
    let stats = res.prepare(
        TerminalId::from(1),
        &device,
        &queue,
        &mut grid,
        [size.0 as f32, size.1 as f32],
    );
    assert_eq!(
        stats.rows_rebuilt, 2,
        "turning ligatures on rebuilds every row"
    );
    res.shared.set_ligatures(true);
    let stats = res.prepare(
        TerminalId::from(1),
        &device,
        &queue,
        &mut grid,
        [size.0 as f32, size.1 as f32],
    );
    assert_eq!(stats.rows_rebuilt, 0, "the same setting changes nothing");
    for r in 0..2 {
        grid.row_mut(r);
    }
    let (on, _) = draw_offscreen(&device, &queue, &mut res, &mut grid, size);
    assert!(
        off == on,
        "a font without ligatures draws exactly as with them off"
    );

    res.shared.set_ligatures(false);
    let (back, _) = draw_offscreen(&device, &queue, &mut res, &mut grid, size);
    assert!(back == off, "and turning them off again changes nothing");
}

#[test]
#[ignore = "needs a GPU"]
fn ligatures_on_in_the_settings_start_on() {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
        .expect("adapter");
    let (device, queue) =
        block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).expect("device");
    let mut font = FontSettings::default();
    font.ligatures = true;
    let shared = test_shared(&device, &font, &ColorScheme::default());
    let mut res = RenderResources::new(shared);
    let mut grid = GridView::new(4, 2);
    *cell_mut(&mut grid, 0) = cell("-", Style::default());
    *cell_mut(&mut grid, 1) = cell(">", Style::default());
    let size = [64.0, 64.0];
    let id = TerminalId::from(1);
    let first = res.prepare(id, &device, &queue, &mut grid, size);
    assert_eq!(first.rows_rebuilt, 2, "the first prepare builds every row");
    // Already on from the settings: turning them on again changes nothing.
    res.shared.set_ligatures(true);
    let again = res.prepare(id, &device, &queue, &mut grid, size);
    assert_eq!(again.rows_rebuilt, 0, "ligatures were on from the start");
}

#[test]
#[ignore = "needs a GPU"]
fn italic_overhang_shows_over_the_next_cells_background() {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
        .expect("adapter");
    let (device, queue) =
        block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).expect("device");
    let colors = ColorScheme::default();
    let shared = test_shared(&device, &FontSettings::default(), &colors);
    let (cw, ch) = shared.cell_size();
    let mut res = RenderResources::new(shared);
    let bg = colors.background;
    let blue = [0, 0, 200];
    let italic = style(Color::Default, Color::Default, flags::ITALIC);
    let on_blue = style(Color::Default, Color::Rgb(0, 0, 200), 0);
    // Row 0: an italic letter, then a default-background cell (its overhang shows there).
    // Row 1: the same letter, then a blue cell, which must not cover the overhang. The test font
    // has no italic face; its synthetic italic leans the regular one.
    let candidates = ["d", "f", "l", "b"];
    for letter in candidates {
        let mut grid = GridView::new(2, 2);
        *cell_mut(&mut grid, 0) = cell(letter, italic);
        *cell_mut(&mut grid, 2) = cell(letter, italic);
        *cell_mut(&mut grid, 3) = cell(" ", on_blue);
        let size = ((cw * 2.0) as u32, (ch * 2.0) as u32);
        let (data, row_bytes) = draw_offscreen(&device, &queue, &mut res, &mut grid, size);
        let px = |x: u32, y: u32| {
            let i = (y * row_bytes + x * 4) as usize;
            [data[i], data[i + 1], data[i + 2]]
        };
        let spill: Vec<(u32, u32)> = (cw.ceil() as u32..size.0)
            .flat_map(|x| (0..ch as u32).map(move |y| (x, y)))
            .filter(|&(x, y)| px(x, y) != [bg.0, bg.1, bg.2])
            .collect();
        if spill.is_empty() {
            continue;
        }
        let covered: Vec<_> = spill
            .iter()
            .filter(|&&(x, y)| px(x, y + ch as u32) == blue)
            .collect();
        assert!(
            covered.is_empty(),
            "italic {letter:?}: {} of {} overhang pixels are hidden under the next cell's \
             background: {covered:?}",
            covered.len(),
            spill.len()
        );
        return;
    }
    panic!("no candidate italic glyph ({candidates:?}) overhangs its cell in {TEST_FAMILY:?}");
}
