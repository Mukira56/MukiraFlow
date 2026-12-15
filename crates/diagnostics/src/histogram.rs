//! Lock-free log-linear latency histogram.
//!
//! Designed for recording on latency-critical threads:
//!
//! * `record` is a handful of integer ops and two relaxed atomic RMWs — no
//!   locks, no allocation, no syscalls;
//! * memory is fixed at construction (704 buckets × 8 bytes ≈ 5.5 KiB);
//! * values are microseconds. Values below 64 µs are exact; above that,
//!   each power of two is split into 32 sub-buckets, so the reported
//!   percentile is within +3.2 % of the true value. Values above ~67 s
//!   saturate into the last bucket.
//!
//! Snapshots read buckets one by one without stopping writers, so a snapshot
//! taken under load may be off by the few samples recorded while it was
//! being read. That is acceptable for diagnostics.

use std::sync::atomic::{AtomicU64, Ordering};

use serde::Serialize;

const SUB_BITS: u32 = 5;
const SUB_COUNT: usize = 1 << SUB_BITS; // 32
const LINEAR_LIMIT: u64 = 2 * SUB_COUNT as u64; // 64: exact region
const MAX_MSB: u32 = 25; // values up to 2^26 - 1 µs (~67 s)
const BUCKETS: usize = LINEAR_LIMIT as usize + (MAX_MSB as usize - 5) * SUB_COUNT; // 704

#[derive(Debug)]
pub struct LatencyHistogram {
    buckets: Box<[AtomicU64]>,
    max: AtomicU64,
    sum: AtomicU64,
}

impl Default for LatencyHistogram {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct HistogramSnapshot {
    pub count: u64,
    pub mean_us: u64,
    pub p50_us: u64,
    pub p95_us: u64,
    pub p99_us: u64,
    pub p999_us: u64,
    pub max_us: u64,
}

fn index_of(v: u64) -> usize {
    if v < LINEAR_LIMIT {
        return v as usize;
    }
    let msb = 63 - v.leading_zeros();
    if msb > MAX_MSB {
        return BUCKETS - 1;
    }
    let shift = msb - SUB_BITS;
    let sub = (v >> shift) as usize - SUB_COUNT; // 0..32
    LINEAR_LIMIT as usize + (msb as usize - 6) * SUB_COUNT + sub
}

/// Highest value that maps to bucket `i`.
fn upper_bound(i: usize) -> u64 {
    if i < LINEAR_LIMIT as usize {
        return i as u64;
    }
    let k = i - LINEAR_LIMIT as usize;
    let msb = (k / SUB_COUNT) as u32 + 6;
    let sub = (k % SUB_COUNT + SUB_COUNT) as u64;
    ((sub + 1) << (msb - SUB_BITS)) - 1
}

impl LatencyHistogram {
    pub fn new() -> Self {
        Self {
            buckets: (0..BUCKETS).map(|_| AtomicU64::new(0)).collect(),
            max: AtomicU64::new(0),
            sum: AtomicU64::new(0),
        }
    }

    #[inline]
    pub fn record(&self, micros: u64) {
        self.buckets[index_of(micros)].fetch_add(1, Ordering::Relaxed);
        self.max.fetch_max(micros, Ordering::Relaxed);
        self.sum.fetch_add(micros, Ordering::Relaxed);
    }

    #[inline]
    pub fn record_duration(&self, d: std::time::Duration) {
        self.record(u64::try_from(d.as_micros()).unwrap_or(u64::MAX));
    }

    pub fn reset(&self) {
        for b in self.buckets.iter() {
            b.store(0, Ordering::Relaxed);
        }
        self.max.store(0, Ordering::Relaxed);
        self.sum.store(0, Ordering::Relaxed);
    }

    pub fn snapshot(&self) -> HistogramSnapshot {
        let counts: Vec<u64> = self
            .buckets
            .iter()
            .map(|b| b.load(Ordering::Relaxed))
            .collect();
        let count: u64 = counts.iter().sum();
        let max = self.max.load(Ordering::Relaxed);
        let pct = |p: f64| -> u64 {
            if count == 0 {
                return 0;
            }
            // Rank of the sample at percentile p (1-based, nearest-rank).
            let rank = ((p * count as f64).ceil() as u64).clamp(1, count);
            let mut seen = 0;
            for (i, c) in counts.iter().enumerate() {
                seen += c;
                if seen >= rank {
                    return upper_bound(i).min(max);
                }
            }
            max
        };
        HistogramSnapshot {
            count,
            mean_us: self
                .sum
                .load(Ordering::Relaxed)
                .checked_div(count)
                .unwrap_or(0),
            p50_us: pct(0.50),
            p95_us: pct(0.95),
            p99_us: pct(0.99),
            p999_us: pct(0.999),
            max_us: max,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bucket_mapping_is_monotonic_and_contiguous() {
        let mut prev = 0;
        for v in 0..(1u64 << 20) {
            let i = index_of(v);
            assert!(i == prev || i == prev + 1, "gap at {v}");
            assert!(v <= upper_bound(i), "{v} above bound of bucket {i}");
            prev = i;
        }
        assert_eq!(index_of(u64::MAX), BUCKETS - 1);
        assert_eq!(index_of((1 << 26) - 1), BUCKETS - 1);
    }

    #[test]
    fn relative_error_bounded() {
        for v in [64u64, 100, 1000, 9_999, 123_456, 10_000_000] {
            let ub = upper_bound(index_of(v));
            let err = (ub - v) as f64 / v as f64;
            assert!(err <= 1.0 / 32.0 + 1e-9, "v={v} ub={ub} err={err}");
        }
    }

    #[test]
    fn empty_snapshot_is_zero() {
        let h = LatencyHistogram::new();
        assert_eq!(h.snapshot().count, 0);
        assert_eq!(h.snapshot().p99_us, 0);
    }

    #[test]
    fn exact_percentiles_in_linear_region() {
        let h = LatencyHistogram::new();
        for v in 1..=60 {
            h.record(v);
        }
        let s = h.snapshot();
        assert_eq!(s.count, 60);
        assert_eq!(s.p50_us, 30);
        assert_eq!(s.p95_us, 57);
        assert_eq!(s.max_us, 60);
        assert_eq!(s.mean_us, 30); // 1830 / 60 = 30.5 truncated
    }

    #[test]
    fn tail_percentiles_reflect_outliers() {
        let h = LatencyHistogram::new();
        for _ in 0..990 {
            h.record(800); // 0.8 ms typical
        }
        for _ in 0..10 {
            h.record(25_000); // 25 ms spikes
        }
        let s = h.snapshot();
        assert!(s.p50_us >= 800 && s.p50_us <= 826, "{s:?}");
        assert!(s.p95_us <= 826, "{s:?}");
        assert!(s.p999_us >= 25_000, "{s:?}");
        assert_eq!(s.max_us, 25_000);
    }

    #[test]
    fn concurrent_recording_loses_nothing() {
        let h = std::sync::Arc::new(LatencyHistogram::new());
        let threads: Vec<_> = (0..4)
            .map(|t| {
                let h = h.clone();
                std::thread::spawn(move || {
                    for i in 0..10_000u64 {
                        h.record(i % 5000 + t);
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        assert_eq!(h.snapshot().count, 40_000);
    }

    #[test]
    fn reset_clears() {
        let h = LatencyHistogram::new();
        h.record(5);
        h.reset();
        assert_eq!(h.snapshot().count, 0);
        assert_eq!(h.snapshot().max_us, 0);
    }
}
