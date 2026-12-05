//! Per-frame timing samples, written as CSV on exit.

use std::io::{self, Write};
use std::path::Path;

#[derive(Clone, Copy, Debug, Default)]
pub struct FrameSample {
    /// Whole `App::ui` call (egui layout + our prepare).
    pub egui_ui_us: u32,
    /// `TermRenderer::prepare` (instance rebuild + uploads).
    pub render_prepare_us: u32,
    pub rows_rebuilt: u32,
    /// Max server-send → client-apply latency among messages applied this frame.
    pub msg_transit_us: u32,
    /// Key event → end of the first frame that applied an update received after the key.
    pub key_to_frame_us: Option<u32>,
}

#[derive(Default)]
pub struct Metrics {
    samples: Vec<FrameSample>,
}

impl Metrics {
    pub fn record(&mut self, s: FrameSample) {
        self.samples.push(s);
    }

    pub fn write_csv(&self, path: &Path) -> io::Result<()> {
        let mut f = io::BufWriter::new(std::fs::File::create(path)?);
        writeln!(
            f,
            "egui_ui_us,render_prepare_us,rows_rebuilt,msg_transit_us,key_to_frame_us"
        )?;
        for s in &self.samples {
            let k = s.key_to_frame_us.map(|v| v.to_string()).unwrap_or_default();
            writeln!(
                f,
                "{},{},{},{},{}",
                s.egui_ui_us, s.render_prepare_us, s.rows_rebuilt, s.msg_transit_us, k
            )?;
        }
        f.flush()
    }
}
