//! Parse throughput of rio-vt on each Plan B payload, the baseline beside `vt-diff`'s `feed` bench of jetty-vt.
//!
//! Ids are compared across fixes, so do not rename them.

#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)]

use std::hint::black_box;

use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use vt_diff::measure::{Feeder, payloads};
use vt_reference::reference::EngineKind;

fn feed(c: &mut Criterion) {
    for (name, payload) in payloads() {
        let mut group = c.benchmark_group(format!("feed/{name}"));
        group.throughput(Throughput::Bytes(payload.len() as u64));
        let mut feeder = Feeder::new(&EngineKind::Rio);
        feeder.feed(&payload);
        group.bench_function(EngineKind::Rio.name(), |b| {
            b.iter(|| feeder.feed(black_box(&payload)));
        });
        group.finish();
    }
}

criterion_group!(benches, feed);
criterion_main!(benches);
