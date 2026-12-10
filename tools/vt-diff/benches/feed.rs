//! Parse throughput of `jetty-vt` on each Plan B payload, for before and after baselines of a fix. The reference engines' arm of
//! this bench is `tools/vt-reference`'s.
//!
//! Ids are compared across fixes, so do not rename them.

#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)]

use std::hint::black_box;

use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use vt_diff::conformance::EngineUnderTest;
use vt_diff::engine::JettyVtUnderTest;
use vt_diff::measure::{Feeder, payloads};

fn feed(c: &mut Criterion) {
    for (name, payload) in payloads() {
        let mut group = c.benchmark_group(format!("feed/{name}"));
        group.throughput(Throughput::Bytes(payload.len() as u64));
        let mut feeder = Feeder::new(&JettyVtUnderTest);
        feeder.feed(&payload);
        group.bench_function(JettyVtUnderTest.name(), |b| {
            b.iter(|| feeder.feed(black_box(&payload)));
        });
        group.finish();
    }
}

criterion_group!(benches, feed);
criterion_main!(benches);
