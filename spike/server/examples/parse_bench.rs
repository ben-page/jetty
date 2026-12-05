//! Headless baseline: parser + damage→update cost with no UI or IPC.
use spike_server::core::TermCore;
use std::time::Instant;

fn main() {
    let mut data = Vec::with_capacity(100 << 20);
    let mut i = 0u64;
    while data.len() < 100 << 20 {
        let color = 31 + (i % 7);
        data.extend_from_slice(format!("\x1b[{color}mline {i:08}\x1b[0m the quick brown fox jumps over the lazy dog 0123456789\r\n").as_bytes());
        i += 1;
    }
    let mut core = TermCore::new(200, 50);
    let start = Instant::now();
    let mut seq = 0;
    for chunk in data.chunks(64 * 1024) {
        core.feed(chunk);
        seq += 1;
        std::hint::black_box(core.take_update(seq));
    }
    let secs = start.elapsed().as_secs_f64();
    println!(
        "parse_bench: {:.1} MB in {:.3}s = {:.1} MB/s",
        data.len() as f64 / 1e6,
        secs,
        data.len() as f64 / 1e6 / secs
    );
}
