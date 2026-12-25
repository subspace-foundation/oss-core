//! The round-trip check shared by the `proto_ext` fuzz target
//! (`fuzz/fuzz_targets/proto_ext.rs`, which includes this file by path) and
//! its stable driver (`tests/ext_frame_fuzz.rs`), so the two cannot drift.
//!
//! It depends on nothing but `oss_proto`, so it compiles in both crates.

use oss_proto::ext::{DEFAULT_FRAME_LIMIT, Frame, MAX_DATAGRAM_RANGE, Via};

/// How a fuzz input says the frame arrived, from its first byte (`% 3`): a
/// sized transfer, a datagram at the default limit, or a datagram at a
/// granted `max_datagram` limit, which the second byte places in
/// `MAX_DATAGRAM_RANGE`. Returns the `Via` and the frame's bytes, or `None`
/// for an input too short to say.
pub fn via_of(input: &[u8]) -> Option<(Via, &[u8])> {
    let (&pick, rest) = input.split_first()?;
    Some(match pick % 3 {
        0 => (Via::Sized, rest),
        1 => (
            Via::Datagram {
                max_frame: DEFAULT_FRAME_LIMIT,
            },
            rest,
        ),
        _ => {
            let (&at, rest) = rest.split_first()?;
            (
                Via::Datagram {
                    max_frame: granted(at),
                },
                rest,
            )
        }
    })
}

/// The granted frame limit that byte `at` places in `MAX_DATAGRAM_RANGE`: 0
/// is its start and 255 its end.
pub fn granted(at: u8) -> usize {
    let (lo, hi) = (
        usize::from(*MAX_DATAGRAM_RANGE.start()),
        usize::from(*MAX_DATAGRAM_RANGE.end()),
    );
    lo + usize::from(at) * (hi - lo) / 255
}

/// Decodes `bytes` as having arrived by `via`. A frame that decodes is
/// encoded again with the same `via`: encoding may refuse it cleanly, and
/// otherwise the bytes must decode to the same frame (the original bytes
/// need not come back, since the decoder may be lenient). Panics on a
/// mismatch. Returns whether `bytes` decoded.
pub fn check(bytes: &[u8], via: Via) -> bool {
    let Ok(frame) = Frame::decode(bytes, via) else {
        return false;
    };
    if let Ok(again) = frame.encode(via) {
        match Frame::decode(&again, via) {
            Ok(back) => assert_eq!(back, frame, "re-decoded frame differs; bytes {again:02x?}"),
            Err(e) => panic!(
                "re-encoded frame does not decode: {e:?}; frame {frame:?}; bytes {again:02x?}"
            ),
        }
    }
    true
}
