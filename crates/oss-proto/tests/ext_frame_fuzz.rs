//! The `proto_ext` fuzz target's check, run on stable so CI covers it: every
//! extension-packet vector frame, and deterministic mutations of each, is
//! decoded as a sized transfer, as a datagram at the default limit and at a
//! granted limit. A frame that decodes is encoded again with the same `Via`;
//! encoding may refuse it cleanly, and otherwise its bytes must decode to the
//! same frame. Nothing may panic.
//!
//! `fuzz/fuzz_targets/proto_ext.rs` runs the same check under libFuzzer.

use oss_proto::ext::{DEFAULT_FRAME_LIMIT, Frame, MAX_DATAGRAM_RANGE, Via};
use serde_json::Value;

const VECTORS: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/vectors/extensions/extension-packet"
);

/// Mutations tried for each vector frame.
const MUTATIONS: usize = 300;

/// What the fuzz target checks for one input. Returns whether it decoded.
fn check(bytes: &[u8], via: Via) -> bool {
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

fn vias() -> [Via; 4] {
    [
        Via::Sized,
        Via::Datagram {
            max_frame: DEFAULT_FRAME_LIMIT,
        },
        Via::Datagram {
            max_frame: usize::from(*MAX_DATAGRAM_RANGE.start()),
        },
        Via::Datagram {
            max_frame: usize::from(*MAX_DATAGRAM_RANGE.end()),
        },
    ]
}

/// Every frame in the extension-packet vectors that has a `via`.
fn seeds() -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let mut files: Vec<_> = std::fs::read_dir(VECTORS)
        .expect("extension-packet vectors")
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    files.sort();
    for path in files {
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        for case in v["cases"].as_array().into_iter().flatten() {
            let input = &case["input"];
            if input.get("via").is_none() {
                continue;
            }
            if let Some(h) = input["bytes_hex"].as_str() {
                out.push(hex(h));
            }
        }
    }
    out
}

fn hex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

/// xorshift64*, so the mutations are the same on every run.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

/// One to four random edits of `seed`. Afterwards, half the time, the
/// header's length field is set to the payload actually present, so most
/// mutations reach the message decoders instead of stopping at the length
/// check.
fn mutate(seed: &[u8], rng: &mut Rng) -> Vec<u8> {
    let mut b = seed.to_vec();
    for _ in 0..=rng.below(4) {
        match rng.below(6) {
            0 if !b.is_empty() => {
                let i = rng.below(b.len());
                b[i] ^= 1 << rng.below(8);
            }
            1 if !b.is_empty() => {
                let i = rng.below(b.len());
                b[i] = rng.next() as u8;
            }
            2 if !b.is_empty() => {
                let at = rng.below(b.len() + 1);
                b.truncate(at);
            }
            3 => {
                let at = rng.below(b.len() + 1);
                for _ in 0..=rng.below(8) {
                    b.insert(at, rng.next() as u8);
                }
            }
            4 if b.len() > 8 => {
                // a count or length inside the body: an extreme value
                let i = 8 + rng.below(b.len() - 8);
                b[i] = if rng.below(2) == 0 { 0xff } else { 0 };
            }
            _ => b.extend(std::iter::repeat_n(rng.next() as u8, rng.below(64))),
        }
    }
    if b.len() >= 8 && rng.below(2) == 0 {
        let len = u16::try_from(b.len() - 8).unwrap_or(u16::MAX);
        b[6..8].copy_from_slice(&len.to_le_bytes());
    }
    b
}

#[test]
fn every_vector_frame_round_trips_as_the_fuzz_target_checks() {
    let seeds = seeds();
    assert!(seeds.len() >= 170, "only {} vector frames", seeds.len());
    let mut decoded = 0;
    for s in &seeds {
        for via in vias() {
            decoded += usize::from(check(s, via));
        }
    }
    // most vectors are frames a receiver accepts
    assert!(decoded >= 100, "only {decoded} decodes");
}

#[test]
fn mutated_vector_frames_never_panic_and_round_trip_when_they_decode() {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let (mut tried, mut decoded) = (0usize, 0usize);
    for s in &seeds() {
        for _ in 0..MUTATIONS {
            let m = mutate(s, &mut rng);
            for via in vias() {
                tried += 1;
                decoded += usize::from(check(&m, via));
            }
        }
    }
    // the mutations must reach past the header often enough to mean something
    assert!(
        decoded * 50 >= tried,
        "{decoded} of {tried} mutations decoded"
    );
}
