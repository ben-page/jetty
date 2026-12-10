//! `RenderResources::prepare` benches on a headless GPU device: every row dirty, and one row
//! dirty, at 200x50 with a fixed viewport. Prints `no GPU adapter; skipping` and returns when
//! the machine has no adapter. Setup and the per-iteration queue flush stay untimed.

#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)]

use std::future::Future;
use std::hint::black_box;
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};
use std::time::{Duration, Instant};

use criterion::{Criterion, criterion_group, criterion_main};
use egui_wgpu::wgpu;
use jetty_config::{ColorScheme, FontSettings};
use jetty_protocol::{Color, DecodedCell, Style, TerminalId, flags};
use jetty_render::grid::GridView;
use jetty_render::pipeline::{RenderResources, RenderShared};

const COLS: u16 = 200;
const ROWS: u16 = 50;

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

fn mixed_grid() -> GridView {
    let mut grid = GridView::new(COLS, ROWS);
    for r in 0..ROWS {
        for (c, cell) in grid.row_mut(r).iter_mut().enumerate() {
            let i = usize::from(r) * usize::from(COLS) + c;
            let mut style = Style::default();
            match (i / 8) % 4 {
                0 => {}
                1 => style.fg = Color::Indexed(u8::try_from(i % 256).unwrap()),
                2 => {
                    style.fg = Color::Rgb(200, 120, 20);
                    style.bg = Color::Indexed(4);
                    style.flags = flags::BOLD;
                }
                _ => {
                    style.bg = Color::Rgb(10, 10, 60);
                    style.flags = flags::UNDERLINE;
                }
            }
            *cell = DecodedCell {
                text: char::from(b'a' + u8::try_from(i % 26).unwrap()).to_string(),
                style,
                wide_spacer: false,
            };
        }
    }
    grid
}

fn prepare(c: &mut Criterion) {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let Ok(adapter) = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
    else {
        println!("no GPU adapter; skipping");
        return;
    };
    let Ok((device, queue)) = block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
    else {
        println!("no GPU adapter; skipping");
        return;
    };
    let shared = RenderShared::new(
        &device,
        wgpu::TextureFormat::Rgba8Unorm,
        &FontSettings::default(),
        "Noto Color Emoji",
        &ColorScheme::default(),
        1.0,
    );
    let (cw, ch) = shared.cell_size();
    let vp = [cw * f32::from(COLS), ch * f32::from(ROWS)];
    let mut res = RenderResources::new(shared);
    let term = TerminalId::from(1);
    let mut grid = mixed_grid();
    // Warm the atlas and buffers before timing.
    res.prepare(term, &device, &queue, &mut grid, vp);

    let mut group = c.benchmark_group("prepare");
    for (name, all_rows) in [("full_200x50", true), ("one_row_200x50", false)] {
        group.bench_function(name, |b| {
            b.iter_custom(|iters| {
                let mut total = Duration::ZERO;
                for _ in 0..iters {
                    grid.mark_clean();
                    if all_rows {
                        for r in 0..ROWS {
                            grid.row_mut(r);
                        }
                    } else {
                        grid.row_mut(ROWS / 2);
                    }
                    let start = Instant::now();
                    let stats = res.prepare(term, &device, &queue, &mut grid, black_box(vp));
                    total += start.elapsed();
                    black_box(stats);
                    // Untimed: flush queued uploads so they do not pile up across iterations.
                    queue.submit([]);
                    let _ = device.poll(wgpu::PollType::Poll);
                }
                total
            });
        });
    }
    group.finish();
}

criterion_group!(benches, prepare);
criterion_main!(benches);
