//! Attribution: cost of vtebench's "scrolling" payload in TermCore alone, by chunk size and update cadence.
use spike_server::core::TermCore;
use std::time::Instant;

fn main() {
    let data = "y\n".repeat(1 << 19).into_bytes(); // 1 MiB, like one vtebench sample
    for chunk in [4096usize, 65536] {
        for update_every in [0usize, 1, 16] {
            let mut core = TermCore::new(103, 28);
            let start = Instant::now();
            for (i, c) in data.chunks(chunk).enumerate() {
                core.feed(c);
                if update_every > 0 && i % update_every == 0 {
                    std::hint::black_box(core.take_update(i as u64));
                }
            }
            println!(
                "chunk={chunk:6} update_every={update_every:2}: {:6.1} ms per MiB",
                start.elapsed().as_secs_f64() * 1e3
            );
        }
    }
}
