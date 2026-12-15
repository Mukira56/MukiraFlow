//! Cost of recording a latency sample on the hot path.

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use mf_diagnostics::LatencyHistogram;

fn bench(c: &mut Criterion) {
    let h = LatencyHistogram::new();
    let mut v = 0u64;
    c.bench_function("histogram_record", |b| {
        b.iter(|| {
            v = (v + 7919) % 50_000;
            h.record(black_box(v));
        })
    });
    for _ in 0..100_000 {
        h.record(v % 20_000);
        v += 13;
    }
    c.bench_function("histogram_snapshot", |b| b.iter(|| h.snapshot()));
}

criterion_group!(benches, bench);
criterion_main!(benches);
