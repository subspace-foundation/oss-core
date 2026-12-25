//! The `proto_ext` fuzz target's check, run on stable so CI covers it: every
//! extension-packet vector frame, and deterministic mutations of each, is
//! decoded as a sized transfer, as a datagram at the default limit and at a
//! granted limit. A frame that decodes is encoded again with the same `Via`;
//! encoding may refuse it cleanly, and otherwise its bytes must decode to the
//! same frame. Nothing may panic.
//!
//! The input's reading and the check are [`ext_round_trip`]'s, which
//! `fuzz/fuzz_targets/proto_ext.rs` runs under libFuzzer, so the two cannot
//! drift.

mod ext_round_trip;

use ext_round_trip::{check, via_of};
use serde_json::Value;

const VECTORS: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/vectors/extensions/extension-packet"
);

/// Mutations tried for each vector frame.
const MUTATIONS: usize = 300;

/// The fuzz input prefixes tried for each frame: a sized transfer, a
/// datagram at the default limit, and at the lowest and highest granted
/// limits.
const PREFIXES: [&[u8]; 4] = [&[0], &[1], &[2, 0], &[2, 255]];

/// Runs the fuzz target on `frame` behind each of [`PREFIXES`], as libFuzzer
/// would. Returns how many decoded.
fn run(frame: &[u8]) -> usize {
    PREFIXES
        .iter()
        .map(|p| {
            let input = [*p, frame].concat();
            let (via, bytes) = via_of(&input).expect("a prefixed input says its via");
            usize::from(check(bytes, via))
        })
        .sum()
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
    let decoded: usize = seeds.iter().map(|s| run(s)).sum();
    // most vectors are frames a receiver accepts
    assert!(decoded >= 100, "only {decoded} decodes");
}

#[test]
fn mutated_vector_frames_never_panic_and_round_trip_when_they_decode() {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let (mut tried, mut decoded, mut same) = (0usize, 0usize, 0usize);
    for s in &seeds() {
        for _ in 0..MUTATIONS {
            let m = mutate(s, &mut rng);
            same += usize::from(m == *s);
            tried += PREFIXES.len();
            decoded += run(&m);
        }
    }
    // the mutations must change their input: an edit that undoes another,
    // or a length fix that restores the seed, leaves a few unchanged
    let mutants = tried / PREFIXES.len();
    assert!(
        same * 20 <= mutants,
        "{same} of {mutants} mutations left the seed unchanged"
    );
    // the mutations must reach past the header often enough to mean something
    assert!(
        decoded * 50 >= tried,
        "{decoded} of {tried} mutations decoded"
    );
}
