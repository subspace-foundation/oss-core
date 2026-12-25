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
//! The input's reading and the check live in
//! `crates/oss-proto/tests/ext_round_trip/mod.rs`, shared with
//! `crates/oss-proto/tests/ext_frame_fuzz.rs`, which runs them on stable over
//! the extension-packet vectors and mutations of them, so CI covers them and
//! the two cannot drift.

use libfuzzer_sys::fuzz_target;

#[path = "../../crates/oss-proto/tests/ext_round_trip/mod.rs"]
mod ext_round_trip;

fuzz_target!(|data: &[u8]| {
    if let Some((via, bytes)) = ext_round_trip::via_of(data) {
        ext_round_trip::check(bytes, via);
    }
});
