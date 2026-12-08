//! Parse throughput of rio-vt and `jetty-vt` on each Plan B payload, for before and after baselines of a fix.
//!
//! Ids are compared across fixes, so do not rename them.

#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)]

use std::hint::black_box;

use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use vt_diff::conformance::EngineKind;
use vt_diff::measure::{Feeder, payloads};

fn feed(c: &mut Criterion) {
    for (name, payload) in payloads() {
        let mut group = c.benchmark_group(format!("feed/{name}"));
        group.throughput(Throughput::Bytes(payload.len() as u64));
        for kind in [EngineKind::Rio, EngineKind::JettyVt] {
            let mut feeder = Feeder::new(kind);
            feeder.feed(&payload);
            group.bench_function(kind.name(), |b| b.iter(|| feeder.feed(black_box(&payload))));
        }
        group.finish();
    }
}

criterion_group!(benches, feed);
criterion_main!(benches);
