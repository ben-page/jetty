//! Headless GPU smoke test: renders a small grid to an offscreen texture and checks pixels, and
//! sends a real validation error through the window's uncaptured-error handler.
//! Needs a Vulkan/GL adapter, so it is `#[ignore]`d in CI; run with
//! `scripts/check-ignored.sh gpu`. Run without an adapter, each test fails and says the adapter
//! is missing. It draws with the font bundled for tests and reads no system font.

#![allow(clippy::pedantic, clippy::expect_used, clippy::unwrap_used)]

#[path = "support/font.rs"]
mod font;
#[path = "support/gpu.rs"]
mod gpu;

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex};

use egui_wgpu::wgpu;
use font::{TEST_FAMILY, test_font_db};
use gpu::headless_device;
use jetty_config::{ColorScheme, FontSettings};
use jetty_protocol::{Color, CursorShape, DecodedCell, Style, TerminalId, flags};
use jetty_render::{
    GridView, PaneFocus, RenderResources, RenderShared, SelRange, ValidationPolicy, ViewKey,
    uncaptured_error_handler,
};

/// The renderer key every test here draws under.
fn key() -> ViewKey {
    ViewKey::Terminal(TerminalId::from(1))
}

fn style(fg: Color, bg: Color, flags: u16) -> Style {
    let mut s = Style::default();
    s.fg = fg;
    s.bg = bg;
    s.flags = flags;
    s
}

/// The shared render state for `font` (its family replaced by the test font's), on a database
/// holding only the test font.
fn test_shared(device: &wgpu::Device, font: &FontSettings, colors: &ColorScheme) -> RenderShared {
    let db = test_font_db();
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
    let (device, queue) = headless_device();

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
    let stats = res.prepare(key(), &device, &queue, &mut grid, vp);
    assert_eq!(stats.rows_rebuilt, 3);
    assert!(grid.dirty_rows().is_empty());
    let again = res.prepare(key(), &device, &queue, &mut grid, vp);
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
        res.paint_for_test(key(), &mut pass);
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
    res.prepare(key(), device, queue, grid, [w as f32, h as f32]);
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
        res.paint_for_test(key(), &mut pass);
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
    let (device, queue) = headless_device();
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
    let (device, queue) = headless_device();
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
        key(),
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
        key(),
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
    let (device, queue) = headless_device();
    let mut font = FontSettings::default();
    font.ligatures = true;
    let shared = test_shared(&device, &font, &ColorScheme::default());
    let mut res = RenderResources::new(shared);
    let mut grid = GridView::new(4, 2);
    *cell_mut(&mut grid, 0) = cell("-", Style::default());
    *cell_mut(&mut grid, 1) = cell(">", Style::default());
    let size = [64.0, 64.0];
    let first = res.prepare(key(), &device, &queue, &mut grid, size);
    assert_eq!(first.rows_rebuilt, 2, "the first prepare builds every row");
    // Already on from the settings: turning them on again changes nothing.
    res.shared.set_ligatures(true);
    let again = res.prepare(key(), &device, &queue, &mut grid, size);
    assert_eq!(again.rows_rebuilt, 0, "ligatures were on from the start");
}

#[test]
#[ignore = "needs a GPU"]
fn italic_overhang_shows_over_the_next_cells_background() {
    let (device, queue) = headless_device();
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

/// The label of the buffer [`create_invalid_buffer`] asks for.
const INVALID_LABEL: &str = "jetty test invalid buffer";

/// Asks for a buffer wgpu rejects with a validation error: map-read usage goes only with
/// copy-dst, as the test device has no `MAPPABLE_PRIMARY_BUFFERS`.
fn create_invalid_buffer(device: &wgpu::Device) {
    let _ = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(INVALID_LABEL),
        size: 16,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::VERTEX,
        mapped_at_creation: false,
    });
}

#[test]
#[ignore = "needs a GPU"]
fn a_validation_error_reaches_the_handler_with_its_label_and_a_release_build_carries_on() {
    let (device, _queue) = headless_device();
    let seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let record = Arc::clone(&seen);
    let log = uncaptured_error_handler(ValidationPolicy::Log);
    device.on_uncaptured_error(Arc::new(move |err: wgpu::Error| {
        record.lock().unwrap().push(err.to_string());
        log(err);
    }));

    create_invalid_buffer(&device);
    let errors = seen.lock().unwrap().clone();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains(INVALID_LABEL), "{}", errors[0]);

    // The device carries on: a valid buffer brings no error.
    let _ = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("jetty test valid buffer"),
        size: 16,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    assert_eq!(seen.lock().unwrap().len(), 1);
}

#[test]
#[ignore = "needs a GPU"]
fn a_validation_error_panics_under_the_debug_policy_naming_its_label() {
    let (device, _queue) = headless_device();
    device.on_uncaptured_error(Arc::new(uncaptured_error_handler(ValidationPolicy::Panic)));
    let payload = catch_unwind(AssertUnwindSafe(|| create_invalid_buffer(&device)))
        .expect_err("the handler panics");
    let msg = payload
        .downcast_ref::<String>()
        .cloned()
        .unwrap_or_default();
    assert!(msg.contains(INVALID_LABEL), "{msg}");
}

#[test]
#[ignore = "needs a GPU"]
fn an_unfocused_grid_is_dimmed_with_a_hollow_cursor() {
    let (device, queue) = headless_device();
    let colors = ColorScheme::default();
    let mut shared = test_shared(&device, &FontSettings::default(), &colors);
    shared.set_unfocused_dim(0.5);
    let (cw, ch) = shared.cell_size();
    let mut res = RenderResources::new(shared);
    // A red cell, a full block in the foreground colour, a blank and the cursor's cell.
    let mut grid = GridView::new(4, 1);
    *cell_mut(&mut grid, 0) = cell(" ", style(Color::Default, Color::Rgb(200, 0, 0), 0));
    *cell_mut(&mut grid, 1) = cell("\u{2588}", Style::default());
    grid.cursor.col = 3;
    grid.cursor.visible = true;
    grid.cursor.shape = CursorShape::Block;
    let size = ((cw * 4.0) as u32, ch as u32);
    let read = |data: &[u8], row_bytes: u32, x: f32, y: f32| {
        let i = (y as u32 * row_bytes + x as u32 * 4) as usize;
        [data[i], data[i + 1], data[i + 2]]
    };
    let (data, rb) = draw_offscreen(&device, &queue, &mut res, &mut grid, size);
    let (red, block, blank) = (
        read(&data, rb, cw * 0.5, ch * 0.5),
        read(&data, rb, cw * 1.5, ch * 0.5),
        read(&data, rb, cw * 2.5, ch * 0.5),
    );
    let cursor_middle = read(&data, rb, cw * 3.5, ch * 0.5);
    assert_eq!(red, [200, 0, 0], "a focused grid is drawn as is");
    let bg = colors.background;
    let bgc = [bg.0, bg.1, bg.2];
    assert_eq!(blank, bgc);
    assert_ne!(
        cursor_middle, blank,
        "a focused block cursor fills its cell"
    );

    grid.focus = PaneFocus::Unfocused;
    let (data, rb) = draw_offscreen(&device, &queue, &mut res, &mut grid, size);
    let halfway = |a: [u8; 3], b: [u8; 3]| {
        let mut out = [0; 3];
        for i in 0..3 {
            out[i] = ((u16::from(a[i]) + u16::from(b[i])) / 2) as u8;
        }
        out
    };
    let near = |got: [u8; 3], want: [u8; 3]| got.iter().zip(want).all(|(g, w)| g.abs_diff(w) <= 1);
    let got = read(&data, rb, cw * 0.5, ch * 0.5);
    assert!(near(got, halfway(red, bgc)), "red dimmed halfway: {got:?}");
    let got = read(&data, rb, cw * 1.5, ch * 0.5);
    assert!(
        near(got, halfway(block, bgc)),
        "text dimmed halfway: {got:?}"
    );
    assert_eq!(
        read(&data, rb, cw * 2.5, ch * 0.5),
        bgc,
        "the background stays"
    );
    // The cursor is a hollow box: its middle shows the background, its edge does not.
    assert_eq!(read(&data, rb, cw * 3.5, ch * 0.5), bgc, "hollow");
    assert_ne!(
        read(&data, rb, cw * 3.0, ch * 0.5),
        bgc,
        "the box's left edge"
    );
}
