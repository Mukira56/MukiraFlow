//! Wire-format stability and hostile-input tests.
//!
//! The golden-byte tests pin the exact encoding. If one fails, the change
//! broke compatibility with deployed peers: append a new variant/field and
//! bump the minor version instead of editing existing definitions.

use mf_protocol::codec::{decode_datagram, decode_frame, encode_datagram, encode_frame};
use mf_protocol::{
    ControlMessage, Epoch, FrameLimit, HidUsage, InputEvent, InputFrame, MotionDatagram,
    MouseButton, Point, Seq,
};
use proptest::prelude::*;

fn stream_payload<T: serde::Serialize>(msg: &T, limit: FrameLimit) -> Vec<u8> {
    let mut buf = Vec::new();
    encode_frame(msg, limit, &mut buf).expect("test message encodes");
    assert_eq!(
        u32::from_le_bytes(buf[..4].try_into().expect("4-byte prefix")) as usize,
        buf.len() - 4
    );
    buf.split_off(4)
}

#[test]
fn golden_motion_datagram() {
    let d = MotionDatagram {
        epoch: Epoch(1),
        seq: Seq(2),
        pos: Point::new(3, -1),
    };
    let mut buf = [0u8; 64];
    let bytes = encode_datagram(&d, FrameLimit::MOTION, &mut buf).unwrap();
    // varint(1) varint(2) zigzag(3)=6 zigzag(-1)=1
    assert_eq!(bytes, &[1, 2, 6, 1]);
}

#[test]
fn golden_key_frame() {
    let f = InputFrame {
        epoch: Epoch(1),
        seq: Seq(5),
        event: InputEvent::Key {
            usage: HidUsage(0x04),
            pressed: true,
        },
    };
    // epoch, seq, variant Key=2, usage=4, true
    assert_eq!(stream_payload(&f, FrameLimit::INPUT), vec![1, 5, 2, 4, 1]);
}

#[test]
fn golden_control_messages() {
    let grant = ControlMessage::Grant {
        epoch: Epoch(7),
        entry: Point::new(0, 100),
    };
    // variant Grant=2, epoch 7, x zigzag 0, y zigzag 200 = varint [0xC8, 0x01]
    assert_eq!(
        stream_payload(&grant, FrameLimit::CONTROL),
        vec![2, 7, 0, 0xC8, 0x01]
    );
    let revoke = ControlMessage::Revoke { epoch: Epoch(300) };
    // variant Revoke=5, varint(300) = [0xAC, 0x02]
    assert_eq!(
        stream_payload(&revoke, FrameLimit::CONTROL),
        vec![5, 0xAC, 0x02]
    );
    // Appended in 1.0 before release: indices 9 and 10 are fixed from now on.
    assert_eq!(
        stream_payload(&ControlMessage::PairingConfirmed, FrameLimit::CONTROL),
        vec![9]
    );
    assert_eq!(
        stream_payload(&ControlMessage::PairingRejected, FrameLimit::CONTROL),
        vec![10]
    );
    // Screen=11; i32 fields are zigzag varints: x 0, y -1080 -> 2159 = [0xEF, 0x10],
    // w 1920 -> 3840 = [0x80, 0x1E], h 1080 -> 2160 = [0xF0, 0x10]
    let screen = ControlMessage::Screen(mf_protocol::Rect::new(0, -1080, 1920, 1080));
    assert_eq!(
        stream_payload(&screen, FrameLimit::CONTROL),
        vec![11, 0, 0xEF, 0x10, 0x80, 0x1E, 0xF0, 0x10]
    );
}

#[test]
fn worst_case_input_frame_fits_limit_with_margin() {
    let f = InputFrame {
        epoch: Epoch(u32::MAX),
        seq: Seq(u32::MAX),
        event: InputEvent::Button {
            button: MouseButton::Forward,
            pressed: true,
            at: Point::new(i32::MIN, i32::MIN),
        },
    };
    let len = stream_payload(&f, FrameLimit::INPUT).len();
    assert!(
        len <= FrameLimit::INPUT.0 / 2,
        "worst-case input frame is {len} B"
    );
}

fn arb_point() -> impl Strategy<Value = Point> {
    (any::<i32>(), any::<i32>()).prop_map(|(x, y)| Point::new(x, y))
}

fn arb_event() -> impl Strategy<Value = InputEvent> {
    prop_oneof![
        (0usize..5, any::<bool>(), arb_point()).prop_map(|(b, pressed, at)| {
            InputEvent::Button {
                button: MouseButton::ALL[b],
                pressed,
                at,
            }
        }),
        (any::<i32>(), any::<i32>()).prop_map(|(dx, dy)| InputEvent::Wheel { dx, dy }),
        (any::<u16>(), any::<bool>()).prop_map(|(u, pressed)| InputEvent::Key {
            usage: HidUsage(u),
            pressed
        }),
        Just(InputEvent::ReleaseAll),
    ]
}

proptest! {
    #[test]
    fn input_frames_roundtrip(epoch in any::<u32>(), seq in any::<u32>(), event in arb_event()) {
        // Validation of untrusted values must never panic.
        let _ = event.validate();
        let f = InputFrame { epoch: Epoch(epoch), seq: Seq(seq), event };
        let mut buf = Vec::new();
        encode_frame(&f, FrameLimit::INPUT, &mut buf).unwrap();
        let (back, used): (InputFrame, usize) =
            decode_frame(&buf, FrameLimit::INPUT).unwrap().unwrap();
        prop_assert_eq!(back, f);
        prop_assert_eq!(used, buf.len());
    }

    /// Arbitrary bytes must never panic the decoder or make it consume more
    /// than it was given.
    #[test]
    fn hostile_stream_bytes_never_panic(bytes in proptest::collection::vec(any::<u8>(), 0..256)) {
        if let Ok(Some((_, used))) = decode_frame::<ControlMessage>(&bytes, FrameLimit::CONTROL) {
            prop_assert!(used <= bytes.len());
        }
        if let Ok(Some((_, used))) = decode_frame::<InputFrame>(&bytes, FrameLimit::INPUT) {
            prop_assert!(used <= bytes.len());
        }
    }

    #[test]
    fn hostile_datagram_bytes_never_panic(bytes in proptest::collection::vec(any::<u8>(), 0..128)) {
        let _ = decode_datagram::<MotionDatagram>(&bytes, FrameLimit::MOTION);
    }
}
