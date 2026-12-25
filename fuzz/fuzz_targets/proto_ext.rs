#![no_main]
//! Every extension frame (`oss_proto::ext`), as a datagram within a frame
//! limit drawn from the input and as a sized transfer: decode, and re-encode
//! what decodes.
//!
//! The first byte picks how the frame arrived: a sized transfer, a datagram
//! at the default limit, or a datagram at a granted `max_datagram` limit,
//! which the second byte places in 512..=1400. The rest is the frame.
//!
//! A frame that decodes is encoded again with the same `Via`. Encoding may
//! refuse it cleanly; if it doesn't, the bytes must decode to the same frame.
//! The original bytes need not come back, since the decoder may be lenient.
//!
//! `crates/oss-proto/tests/ext_frame_fuzz.rs` runs the same check on stable
//! over the extension-packet vectors and mutations of them, so CI covers it.

use libfuzzer_sys::fuzz_target;
use oss_proto::ext::{DEFAULT_FRAME_LIMIT, Frame, MAX_DATAGRAM_RANGE, Via};

fuzz_target!(|data: &[u8]| {
    let Some((&pick, rest)) = data.split_first() else {
        return;
    };
    let (via, bytes) = match pick % 3 {
        0 => (Via::Sized, rest),
        1 => (
            Via::Datagram {
                max_frame: DEFAULT_FRAME_LIMIT,
            },
            rest,
        ),
        _ => {
            let Some((&at, rest)) = rest.split_first() else {
                return;
            };
            let (lo, hi) = (
                usize::from(*MAX_DATAGRAM_RANGE.start()),
                usize::from(*MAX_DATAGRAM_RANGE.end()),
            );
            let max_frame = lo + usize::from(at) * (hi - lo) / 255;
            (Via::Datagram { max_frame }, rest)
        }
    };
    let Ok(frame) = Frame::decode(bytes, via) else {
        return;
    };
    let Ok(again) = frame.encode(via) else {
        return;
    };
    match Frame::decode(&again, via) {
        Ok(back) => assert_eq!(back, frame, "re-decoded frame differs; bytes {again:02x?}"),
        Err(e) => {
            panic!("re-encoded frame does not decode: {e:?}; frame {frame:?}; bytes {again:02x?}")
        }
    }
});
