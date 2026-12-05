//! eframe app: one terminal filling the window, with a minimal egui top bar.

use crate::grid::GridMirror;
use crate::input::key_to_bytes;
use crate::link::{Link, LinkMode};
use crate::metrics::{FrameSample, Metrics};
use crate::render::{TermPaintCallback, TermRenderer};
use egui::Event;
use spike_proto::{ClientMsg, ServerMsg};
use std::time::Instant;

pub struct TermApp {
    link: Link,
    grid: GridMirror,
    label: String,
    sent_dims: (u16, u16),
    started: Instant,
    /// `(path, after)`: save a PNG of this window once `after` has elapsed (for unattended checks).
    screenshot: Option<(std::path::PathBuf, std::time::Duration)>,
    metrics: Option<(std::path::PathBuf, Metrics)>,
    /// Input to send once, after the first snapshot (lets benchmarks start the shell's work).
    send_on_start: Option<Vec<u8>>,
    /// Time of the oldest key event not yet reflected on screen.
    pending_key: Option<Instant>,
    /// Set when an update received after `pending_key` was applied this frame.
    key_satisfied: bool,
    sample: FrameSample,
}

impl TermApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        mode: LinkMode,
        shape_rows: bool,
    ) -> std::io::Result<Self> {
        let label = match &mode {
            LinkMode::Socket(name) => format!("spike — socket {name}"),
            LinkMode::InProc { .. } => "spike — in-process".to_string(),
        };
        let ctx = cc.egui_ctx.clone();
        let link = Link::open(mode, 80, 24, move || ctx.request_repaint())?;
        let rs = cc
            .wgpu_render_state
            .as_ref()
            .ok_or_else(|| std::io::Error::other("wgpu renderer required"))?;
        let font_px = 14.0 * cc.egui_ctx.pixels_per_point();
        let renderer = TermRenderer::new(&rs.device, rs.target_format, font_px, shape_rows);
        rs.renderer.write().callback_resources.insert(renderer);
        Ok(Self {
            link,
            grid: GridMirror::new(),
            label,
            sent_dims: (80, 24),
            started: Instant::now(),
            screenshot: None,
            metrics: None,
            send_on_start: None,
            pending_key: None,
            key_satisfied: false,
            sample: FrameSample::default(),
        })
    }

    pub fn with_metrics(mut self, path: std::path::PathBuf) -> Self {
        self.metrics = Some((path, Metrics::default()));
        self
    }

    pub fn with_send_on_start(mut self, bytes: Vec<u8>) -> Self {
        self.send_on_start = Some(bytes);
        self
    }

    pub fn with_screenshot(mut self, path: std::path::PathBuf, after: std::time::Duration) -> Self {
        self.screenshot = Some((path, after));
        self
    }

    fn drain_link(&mut self) {
        while let Some((msg, received)) = self.link.try_recv() {
            self.grid.apply(&msg);
            match msg {
                ServerMsg::Update {
                    seq, sent_at_us, ..
                } => {
                    self.link.send(ClientMsg::Ack { seq });
                    let transit = spike_proto::now_us().saturating_sub(sent_at_us) as u32;
                    self.sample.msg_transit_us = self.sample.msg_transit_us.max(transit);
                    if self.pending_key.is_some_and(|k| received > k) {
                        self.key_satisfied = true;
                    }
                }
                ServerMsg::Snapshot { .. } => {
                    if let Some(bytes) = self.send_on_start.take() {
                        self.link.send(ClientMsg::Input(bytes));
                    }
                }
                ServerMsg::Exited => {}
            }
        }
    }

    fn forward_input(&mut self, ui: &egui::Ui) {
        let events = ui.input(|i| i.events.clone());
        for ev in events {
            let bytes = match ev {
                Event::Text(t) => Some(t.into_bytes()),
                Event::Paste(t) => Some(t.into_bytes()),
                Event::Copy => Some(vec![0x03]),
                Event::Cut => Some(vec![0x18]),
                Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => key_to_bytes(key, modifiers),
                _ => None,
            };
            if let Some(b) = bytes {
                self.link.send(ClientMsg::Input(b));
                self.pending_key.get_or_insert_with(Instant::now);
            }
        }
    }
}

impl TermApp {
    fn finish_sample(&mut self, frame_start: Instant) {
        let mut sample = std::mem::take(&mut self.sample);
        if self.key_satisfied {
            if let Some(k) = self.pending_key.take() {
                sample.key_to_frame_us = Some(k.elapsed().as_micros() as u32);
            }
            self.key_satisfied = false;
        }
        sample.egui_ui_us = frame_start.elapsed().as_micros() as u32;
        if let Some((_, m)) = self.metrics.as_mut() {
            m.record(sample);
        }
    }

    fn write_metrics(&mut self) {
        if let Some((path, m)) = self.metrics.take()
            && let Err(e) = m.write_csv(&path)
        {
            eprintln!("metrics: {e}");
        }
    }

    fn maybe_screenshot(&mut self, ctx: &egui::Context) {
        let Some((_, after)) = &self.screenshot else {
            return;
        };
        let remaining = after.saturating_sub(self.started.elapsed());
        if !remaining.is_zero() {
            ctx.request_repaint_after(remaining);
            return;
        }
        let Some((path, _)) = self.screenshot.take() else {
            return;
        };
        ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(
            egui::ScreenshotCallback::new(move |img| {
                if let Err(e) = save_png(&path, &img) {
                    eprintln!("screenshot failed: {e}");
                }
            }),
        ));
        ctx.request_repaint();
    }
}

fn save_png(path: &std::path::Path, img: &egui::ColorImage) -> std::io::Result<()> {
    let file = std::io::BufWriter::new(std::fs::File::create(path)?);
    let mut enc = png::Encoder::new(file, img.resolution()[0] as u32, img.resolution()[1] as u32);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut w = enc.write_header().map_err(std::io::Error::other)?;
    w.write_image_data(img.as_raw())
        .map_err(std::io::Error::other)
}

impl eframe::App for TermApp {
    fn on_exit(&mut self) {
        self.write_metrics();
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let frame_start = Instant::now();
        self.drain_link();
        if self.grid.exited {
            self.write_metrics();
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        self.forward_input(ui);
        egui::Panel::top("top").show(ui, |ui| {
            ui.label(&self.label);
        });
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| {
                let rect = ui.available_rect_before_wrap();
                ui.allocate_rect(rect, egui::Sense::click());
                let ppp = ui.ctx().pixels_per_point();
                let viewport_px = [rect.width() * ppp, rect.height() * ppp];
                let Some(rs) = frame.wgpu_render_state() else {
                    return;
                };
                let mut renderer = rs.renderer.write();
                let Some(term) = renderer.callback_resources.get_mut::<TermRenderer>() else {
                    return;
                };
                let (cw, ch) = term.cell_size();
                let dims = (
                    ((viewport_px[0] / cw) as u16).max(1),
                    ((viewport_px[1] / ch) as u16).max(1),
                );
                if dims != self.sent_dims {
                    self.sent_dims = dims;
                    self.link.send(ClientMsg::Resize {
                        cols: dims.0,
                        rows: dims.1,
                    });
                }
                let stats = term.prepare(&rs.device, &rs.queue, &mut self.grid, viewport_px);
                self.sample.render_prepare_us = stats.elapsed.as_micros() as u32;
                self.sample.rows_rebuilt = stats.rows_rebuilt;
                drop(renderer);
                ui.painter().add(egui_wgpu::Callback::new_paint_callback(
                    rect,
                    TermPaintCallback,
                ));
            });
        self.finish_sample(frame_start);
        self.maybe_screenshot(ui.ctx());
    }
}
