//! Bounded framing.
//!
//! Stream frames are `u32 little-endian length ‖ postcard payload`. Every
//! channel has a hard size limit that is checked against the declared length
//! *before* any payload is buffered, so a malicious peer cannot make us
//! allocate more than the limit. Payloads must decode exactly: trailing bytes
//! are rejected as malformed.
//!
//! Datagrams carry a bare postcard payload (QUIC already delimits them).

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Bytes in the length prefix of a stream frame.
pub const LENGTH_PREFIX: usize = 4;

/// Per-channel payload size limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameLimit(pub usize);

impl FrameLimit {
    /// Control messages are small; 64 KiB leaves room for future topology
    /// descriptions without permitting abuse.
    pub const CONTROL: FrameLimit = FrameLimit(64 * 1024);
    /// The largest `InputFrame` is under 32 bytes.
    pub const INPUT: FrameLimit = FrameLimit(64);
    /// The largest `MotionDatagram` is under 32 bytes.
    pub const MOTION: FrameLimit = FrameLimit(64);
}

#[derive(Debug, Error)]
pub enum EncodeError {
    #[error("encoded payload of {len} bytes exceeds limit of {limit}")]
    Oversized { len: usize, limit: usize },
    #[error("serialization failed: {0}")]
    Serialize(#[from] postcard::Error),
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum DecodeError {
    #[error("declared payload of {declared} bytes exceeds limit of {limit}")]
    Oversized { declared: usize, limit: usize },
    #[error("malformed payload: {0}")]
    Malformed(postcard::Error),
    #[error("{0} trailing bytes after payload")]
    TrailingBytes(usize),
}

/// Append one length-prefixed frame to `out`.
pub fn encode_frame<T: Serialize>(
    msg: &T,
    limit: FrameLimit,
    out: &mut Vec<u8>,
) -> Result<(), EncodeError> {
    let start = out.len();
    out.extend_from_slice(&[0; LENGTH_PREFIX]);
    if let Err(e) = postcard::to_io(msg, &mut *out) {
        out.truncate(start);
        return Err(e.into());
    }
    let len = out.len() - start - LENGTH_PREFIX;
    if len > limit.0 {
        out.truncate(start);
        return Err(EncodeError::Oversized {
            len,
            limit: limit.0,
        });
    }
    // `len <= limit <= u32::MAX` for every defined limit.
    let prefix = u32::try_from(len).map_err(|_| EncodeError::Oversized {
        len,
        limit: limit.0,
    })?;
    out[start..start + LENGTH_PREFIX].copy_from_slice(&prefix.to_le_bytes());
    Ok(())
}

/// Try to decode one frame from the front of `buf`.
///
/// Returns `Ok(None)` if more bytes are needed, otherwise the message and the
/// number of bytes consumed. An oversized declared length is reported as soon
/// as the 4-byte prefix is available.
pub fn decode_frame<'a, T: Deserialize<'a>>(
    buf: &'a [u8],
    limit: FrameLimit,
) -> Result<Option<(T, usize)>, DecodeError> {
    let Some(prefix) = buf.get(..LENGTH_PREFIX) else {
        return Ok(None);
    };
    let mut len_bytes = [0u8; LENGTH_PREFIX];
    len_bytes.copy_from_slice(prefix);
    let declared = u32::from_le_bytes(len_bytes) as usize;
    if declared > limit.0 {
        return Err(DecodeError::Oversized {
            declared,
            limit: limit.0,
        });
    }
    let end = LENGTH_PREFIX + declared;
    let Some(payload) = buf.get(LENGTH_PREFIX..end) else {
        return Ok(None);
    };
    let msg = decode_exact(payload)?;
    Ok(Some((msg, end)))
}

/// Encode a datagram payload into a caller-provided buffer without
/// allocating. Returns the used prefix of `buf`.
pub fn encode_datagram<'b, T: Serialize>(
    msg: &T,
    limit: FrameLimit,
    buf: &'b mut [u8],
) -> Result<&'b [u8], EncodeError> {
    let used = postcard::to_slice(msg, buf)?;
    if used.len() > limit.0 {
        return Err(EncodeError::Oversized {
            len: used.len(),
            limit: limit.0,
        });
    }
    Ok(used)
}

/// Decode a datagram payload.
pub fn decode_datagram<'a, T: Deserialize<'a>>(
    buf: &'a [u8],
    limit: FrameLimit,
) -> Result<T, DecodeError> {
    if buf.len() > limit.0 {
        return Err(DecodeError::Oversized {
            declared: buf.len(),
            limit: limit.0,
        });
    }
    decode_exact(buf)
}

fn decode_exact<'a, T: Deserialize<'a>>(payload: &'a [u8]) -> Result<T, DecodeError> {
    let (msg, rest) = postcard::take_from_bytes(payload).map_err(DecodeError::Malformed)?;
    if rest.is_empty() {
        Ok(msg)
    } else {
        Err(DecodeError::TrailingBytes(rest.len()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::message::{ControlMessage, InputEvent, InputFrame, MotionDatagram};
    use crate::types::{Epoch, HidUsage, MouseButton, Point, Seq};

    fn frame(event: InputEvent) -> InputFrame {
        InputFrame {
            epoch: Epoch(3),
            seq: Seq(41),
            event,
        }
    }

    #[test]
    fn roundtrip_stream_frames_back_to_back() {
        let a = frame(InputEvent::Key {
            usage: HidUsage(0x04),
            pressed: true,
        });
        let b = frame(InputEvent::Button {
            button: MouseButton::Left,
            pressed: false,
            at: Point::new(-1920, 1079),
        });
        let mut buf = Vec::new();
        encode_frame(&a, FrameLimit::INPUT, &mut buf).unwrap();
        encode_frame(&b, FrameLimit::INPUT, &mut buf).unwrap();

        let (got_a, n): (InputFrame, _) = decode_frame(&buf, FrameLimit::INPUT).unwrap().unwrap();
        let (got_b, m): (InputFrame, _) =
            decode_frame(&buf[n..], FrameLimit::INPUT).unwrap().unwrap();
        assert_eq!((got_a, got_b), (a, b));
        assert_eq!(n + m, buf.len());
    }

    #[test]
    fn partial_frames_need_more_bytes() {
        let mut buf = Vec::new();
        encode_frame(&ControlMessage::Goodbye, FrameLimit::CONTROL, &mut buf).unwrap();
        for cut in 0..buf.len() {
            let r: Result<Option<(ControlMessage, usize)>, _> =
                decode_frame(&buf[..cut], FrameLimit::CONTROL);
            assert_eq!(r, Ok(None), "cut at {cut}");
        }
    }

    #[test]
    fn oversized_declared_length_rejected_before_payload_arrives() {
        let buf = (FrameLimit::INPUT.0 as u32 + 1).to_le_bytes();
        let r: Result<Option<(InputFrame, usize)>, _> = decode_frame(&buf, FrameLimit::INPUT);
        assert!(matches!(r, Err(DecodeError::Oversized { .. })));
    }

    #[test]
    fn oversized_encode_is_refused_and_buffer_untouched() {
        let mut buf = vec![0xAA];
        let huge = ControlMessage::Hello(crate::message::Hello {
            versions: crate::version::VersionRange::LOCAL,
            device_name: "x".repeat(200),
        });
        let r = encode_frame(&huge, FrameLimit::INPUT, &mut buf);
        assert!(matches!(r, Err(EncodeError::Oversized { .. })));
        assert_eq!(buf, vec![0xAA]);
    }

    #[test]
    fn trailing_bytes_rejected() {
        let mut buf = Vec::new();
        encode_frame(&ControlMessage::Goodbye, FrameLimit::CONTROL, &mut buf).unwrap();
        // Grow the declared length by one and append a junk byte.
        let declared = u32::from_le_bytes(buf[..4].try_into().unwrap()) + 1;
        buf[..4].copy_from_slice(&declared.to_le_bytes());
        buf.push(0);
        let r: Result<Option<(ControlMessage, usize)>, _> = decode_frame(&buf, FrameLimit::CONTROL);
        assert_eq!(r.unwrap_err(), DecodeError::TrailingBytes(1));
    }

    #[test]
    fn unknown_variant_is_malformed() {
        // Variant index 200 does not exist in ControlMessage.
        let buf = [1, 0, 0, 0, 200];
        let r: Result<Option<(ControlMessage, usize)>, _> = decode_frame(&buf, FrameLimit::CONTROL);
        assert!(matches!(r, Err(DecodeError::Malformed(_))));
    }

    #[test]
    fn datagram_roundtrip_without_allocation() {
        let d = MotionDatagram {
            epoch: Epoch(9),
            seq: Seq(u32::MAX),
            pos: Point::new(i32::MIN, i32::MAX),
        };
        let mut buf = [0u8; 64];
        let bytes = encode_datagram(&d, FrameLimit::MOTION, &mut buf).unwrap();
        assert!(
            bytes.len() <= 32,
            "worst-case motion datagram is {} B",
            bytes.len()
        );
        let back: MotionDatagram = decode_datagram(bytes, FrameLimit::MOTION).unwrap();
        assert_eq!(back, d);
    }
}
