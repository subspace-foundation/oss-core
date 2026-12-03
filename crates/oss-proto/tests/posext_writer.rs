//! `PosExtWriter` against `PosExt::batch` + `Frame::encode`: the same frames,
//! byte for byte, over the positions-ext vectors and random records; and no
//! allocation per tick once the writer is warm.

// A global allocator wrapper needs `unsafe`; it only forwards to `System`.
#![allow(unsafe_code)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use oss_proto::ext::pos::{MAX_RECORDS, PosExt, PosExtWriter, PosRecord};
use oss_proto::ext::{ExtError, Via};
use proptest::prelude::*;
use serde_json::Value;

// ---- counting allocations on this thread ----

struct Counting;

thread_local! {
    static ALLOCS: Cell<usize> = const { Cell::new(0) };
}

// SAFETY: forwards every call to the system allocator unchanged; the counter
// is a const-initialised thread-local, which never allocates.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let _ = ALLOCS.try_with(|n| n.set(n.get() + 1));
        // SAFETY: the caller's contract is passed on as it is.
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: as above.
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let _ = ALLOCS.try_with(|n| n.set(n.get() + 1));
        // SAFETY: as above.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

fn allocs() -> usize {
    ALLOCS.with(Cell::get)
}

// ---- the reference: batch, then encode each as a control frame ----

fn reference(
    base_time: u32,
    recs: &[PosRecord],
    max_frame: usize,
) -> Result<Vec<Vec<u8>>, ExtError> {
    PosExt::batch(base_time, recs.iter().cloned(), max_frame)?
        .into_iter()
        .map(|m| m.into_frame().encode(Via::Datagram { max_frame }))
        .collect()
}

fn written(base_time: u32, recs: &[PosRecord], max_frame: usize) -> Result<Vec<Vec<u8>>, ExtError> {
    let mut w = PosExtWriter::new(max_frame)?;
    w.set_base_time(base_time);
    let mut out = Vec::new();
    w.write_all(recs, |f| out.push(f.to_vec()))?;
    Ok(out)
}

/// Frame limits to try: the default, the largest a session can grant, and
/// small ones that split every few records.
const LIMITS: [usize; 6] = [480, 1368, 512 - 32, 40, 64, 300];

fn same(base_time: u32, recs: &[PosRecord], max_frame: usize) {
    let want = reference(base_time, recs, max_frame);
    let got = written(base_time, recs, max_frame);
    match (&want, &got) {
        (Ok(w), Ok(g)) => assert_eq!(g, w, "max_frame {max_frame}"),
        // The writer may already have handed on frames before a bad record;
        // what matters is that it fails with the same error.
        (Err(w), Err(g)) => assert_eq!(g, w, "max_frame {max_frame}"),
        _ => panic!("max_frame {max_frame}: batch gave {want:?}, the writer {got:?}"),
    }
}

// ---- the vectors ----

fn hex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

fn int<T: TryFrom<i64>>(v: &Value) -> T {
    T::try_from(v.as_i64().unwrap()).ok().unwrap()
}

fn record(r: &Value) -> PosRecord {
    let opt = |k: &str| r.get(k).filter(|v| !v.is_null());
    PosRecord {
        pid: int(&r["pid"]),
        dt: int(&r["dt"]),
        x: int(&r["x"]),
        y: int(&r["y"]),
        vx: int(&r["vx"]),
        vy: int(&r["vy"]),
        rotation: int(&r["rotation"]),
        status: int(&r["status"]),
        bounty: int(&r["bounty"]),
        energy: opt("energy").map(int),
        extra: opt("extra_hex").map(|h| hex(h.as_str().unwrap()).try_into().unwrap()),
        weapon: opt("weapon").map(int),
        latency: opt("latency").map(int),
        ext: opt("ext_hex").map(|h| hex(h.as_str().unwrap())),
    }
}

/// Every record list in a vector file: encode inputs as given (valid or not),
/// and the bodies decode cases accept.
fn vector_inputs(json: &str) -> Vec<(u32, Vec<PosRecord>)> {
    let file: Value = serde_json::from_str(json).unwrap();
    let mut out = Vec::new();
    for case in file["cases"].as_array().unwrap() {
        let input = &case["input"];
        match case["op"].as_str().unwrap() {
            "encode" => out.push((
                int(&input["base_time"]),
                input["records"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(record)
                    .collect(),
            )),
            "decode" => {
                if let Ok(m) = PosExt::decode(&hex(input["bytes_hex"].as_str().unwrap())) {
                    out.push((m.base_time, m.records));
                }
            }
            other => panic!("unknown op {other}"),
        }
    }
    out
}

#[test]
fn the_vectors_encode_the_same() {
    let mut n = 0;
    for json in [
        include_str!("vectors/extensions/positions-ext/encode.json"),
        include_str!("vectors/extensions/positions-ext/decode.json"),
    ] {
        for (base_time, recs) in vector_inputs(json) {
            for limit in LIMITS {
                same(base_time, &recs, limit);
            }
            n += 1;
        }
    }
    assert!(n >= 10, "only {n} vector inputs found");
}

#[test]
fn a_single_frame_matches_the_vector_bytes() {
    // The worked example's body, under an extension header for a control
    // POS_EXT frame of that length.
    let body = hex("a0860100010700fdff800002000004d00700000a002c0101b004");
    let msg = PosExt::decode(&body).unwrap();
    let frames = written(msg.base_time, &msg.records, 480).unwrap();
    assert_eq!(frames.len(), 1);
    let (header, rest) = frames[0].split_at(8);
    assert_eq!(header, [0x40, 1, 0x13, 0, 0xFF, 0xFF, body.len() as u8, 0]);
    assert_eq!(rest, body);
}

#[test]
fn the_writer_refuses_what_batch_refuses() {
    let bad = PosRecord {
        rotation: 40,
        ..PosRecord::new(1, 0, 0, 0)
    };
    let mut w = PosExtWriter::new(480).unwrap();
    assert!(matches!(w.push(&bad), Err(ExtError::Malformed(_))));
    assert_eq!(w.finish(), None, "a refused record leaves nothing behind");
    let big = PosRecord {
        ext: Some(vec![0; 255]),
        ..PosRecord::new(1, 0, 0, 0)
    };
    // 19 + 1 + 255 bytes: fits a 480-byte frame, not a 280-byte one.
    assert!(w.fits(&big));
    let mut w = PosExtWriter::new(280).unwrap();
    assert!(!w.fits(&big));
    assert_eq!(w.push(&big), Err(ExtError::Oversize));
    assert_eq!(
        PosExt::batch(0, [big], 280).unwrap_err(),
        ExtError::Oversize
    );
    assert_eq!(PosExtWriter::new(12).unwrap_err(), ExtError::Oversize);
    // The record limit holds however large the frame.
    let many: Vec<_> = (0..600).map(|i| PosRecord::new(i, 0, 0, 0)).collect();
    let mut w = PosExtWriter::new(60_000).unwrap();
    let mut counts = Vec::new();
    w.write_all(&many, |f| counts.push(f[12])).unwrap();
    assert_eq!(counts, [255, 255, 90]);
    assert_eq!(MAX_RECORDS, 255);
}

#[test]
fn base_time_changes_reach_the_open_frame() {
    let mut w = PosExtWriter::new(480).unwrap();
    w.push(&PosRecord::new(1, 0, 0, 0)).unwrap();
    w.set_base_time(0x0102_0304);
    let f = w.finish().unwrap();
    assert_eq!(PosExt::decode(&f[8..]).unwrap().base_time, 0x0102_0304);
}

// ---- random records ----

fn any_record() -> impl Strategy<Value = PosRecord> {
    (
        (
            any::<u16>(),
            any::<i16>(),
            -(1i32 << 23)..(1 << 23),
            -(1i32 << 23)..(1 << 23),
        ),
        (
            any::<i16>(),
            any::<i16>(),
            0u8..=39,
            any::<u8>(),
            any::<u16>(),
        ),
        (
            prop_oneof![Just(None), any::<u16>().prop_map(Some)],
            prop_oneof![Just(None), any::<[u8; 10]>().prop_map(Some)],
            prop_oneof![Just(None), any::<u16>().prop_map(Some)],
            prop_oneof![Just(None), any::<u8>().prop_map(Some)],
            prop_oneof![
                4 => Just(None),
                1 => proptest::collection::vec(any::<u8>(), 0..40).prop_map(Some)
            ],
        ),
    )
        .prop_map(
            |(
                (pid, dt, x, y),
                (vx, vy, rotation, status, bounty),
                (energy, extra, weapon, latency, ext),
            )| {
                // Energy with extra data is malformed; keep most records valid.
                let energy = if extra.is_some() { None } else { energy };
                PosRecord {
                    pid,
                    dt,
                    x,
                    y,
                    vx,
                    vy,
                    rotation,
                    status,
                    bounty,
                    energy,
                    extra,
                    weapon,
                    latency,
                    ext,
                }
            },
        )
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn random_records_encode_the_same(
        base_time in any::<u32>(),
        recs in proptest::collection::vec(any_record(), 0..400),
        max_frame in 13usize..1400,
    ) {
        same(base_time, &recs, max_frame);
    }
}

// ---- allocation ----

#[test]
fn a_warm_writer_allocates_nothing() {
    // 500 players' records, some with tails, made before counting.
    let recs: Vec<PosRecord> = (0..500u16)
        .map(|i| PosRecord {
            energy: (i % 3 == 0).then_some(1000),
            weapon: (i % 5 == 0).then_some(7),
            ext: (i % 50 == 0).then(|| vec![1, 2, 3]),
            ..PosRecord::new(i, -1, i32::from(i) * 256, 4096 * 256)
        })
        .collect();
    let mut w = PosExtWriter::new(1368).unwrap();
    let mut frames = 0usize;
    let mut bytes = 0usize;
    // One tick to warm the buffer.
    w.write_all(&recs, |_| ()).unwrap();

    let before = allocs();
    for tick in 0..1000u32 {
        w.set_base_time(tick);
        w.write_all(&recs, |f| {
            frames += 1;
            bytes += f.len();
        })
        .unwrap();
    }
    let made = allocs() - before;
    assert!(frames > 1000, "{frames} frames");
    assert!(bytes > 0);
    assert_eq!(made, 0, "{made} allocations over {frames} frames");

    // The counter does count: the reference path allocates per frame.
    let before = allocs();
    let _ = reference(0, &recs, 1368).unwrap();
    assert!(allocs() - before > 1);
}
