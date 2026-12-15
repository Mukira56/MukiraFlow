//! Motion-datagram codec benchmark: postcard (varint) vs. a hand-rolled
//! fixed 16-byte little-endian layout. This is the evidence for ADR-0003.

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use mf_protocol::codec::{decode_datagram, decode_frame, encode_datagram, encode_frame};
use mf_protocol::{
    Epoch, FrameLimit, HidUsage, InputEvent, InputFrame, MotionDatagram, Point, Seq,
};

/// Alternative under evaluation: fixed layout, no varints.
fn fixed_encode(d: &MotionDatagram, out: &mut [u8; 16]) -> usize {
    out[0..4].copy_from_slice(&d.epoch.0.to_le_bytes());
    out[4..8].copy_from_slice(&d.seq.0.to_le_bytes());
    out[8..12].copy_from_slice(&d.pos.x.to_le_bytes());
    out[12..16].copy_from_slice(&d.pos.y.to_le_bytes());
    16
}

fn fixed_decode(b: &[u8]) -> Option<MotionDatagram> {
    let w = |i: usize| -> Option<[u8; 4]> { b.get(i..i + 4)?.try_into().ok() };
    if b.len() != 16 {
        return None;
    }
    Some(MotionDatagram {
        epoch: Epoch(u32::from_le_bytes(w(0)?)),
        seq: Seq(u32::from_le_bytes(w(4)?)),
        pos: Point::new(i32::from_le_bytes(w(8)?), i32::from_le_bytes(w(12)?)),
    })
}

fn bench_motion(c: &mut Criterion) {
    // Realistic values: small epoch, mid-session seq, 1440p-range coordinates.
    let d = MotionDatagram {
        epoch: Epoch(12),
        seq: Seq(184_321),
        pos: Point::new(2187, 911),
    };
    let mut g = c.benchmark_group("motion_datagram");

    let mut buf = [0u8; 64];
    g.bench_function("postcard_encode", |b| {
        b.iter(|| encode_datagram(black_box(&d), FrameLimit::MOTION, &mut buf).map(<[u8]>::len))
    });
    let mut buf2 = [0u8; 64];
    let enc = encode_datagram(&d, FrameLimit::MOTION, &mut buf2)
        .expect("motion datagram encodes")
        .to_vec();
    g.bench_function("postcard_decode", |b| {
        b.iter(|| decode_datagram::<MotionDatagram>(black_box(&enc), FrameLimit::MOTION))
    });

    let mut fbuf = [0u8; 16];
    g.bench_function("fixed_encode", |b| {
        b.iter(|| fixed_encode(black_box(&d), &mut fbuf))
    });
    let mut fenc = [0u8; 16];
    fixed_encode(&d, &mut fenc);
    g.bench_function("fixed_decode", |b| {
        b.iter(|| fixed_decode(black_box(&fenc)))
    });
    g.finish();

    println!("encoded size: postcard = {} B, fixed = 16 B", enc.len());
}

fn bench_input_frame(c: &mut Criterion) {
    let f = InputFrame {
        epoch: Epoch(12),
        seq: Seq(184_322),
        event: InputEvent::Key {
            usage: HidUsage(0x04),
            pressed: true,
        },
    };
    let mut out = Vec::with_capacity(64);
    c.bench_function("input_frame_encode", |b| {
        b.iter(|| {
            out.clear();
            encode_frame(black_box(&f), FrameLimit::INPUT, &mut out)
        })
    });
    let mut enc = Vec::new();
    encode_frame(&f, FrameLimit::INPUT, &mut enc).expect("input frame encodes");
    c.bench_function("input_frame_decode", |b| {
        b.iter(|| decode_frame::<InputFrame>(black_box(&enc), FrameLimit::INPUT))
    });
}

criterion_group!(benches, bench_motion, bench_input_frame);
criterion_main!(benches);
