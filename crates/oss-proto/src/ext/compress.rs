//! `COMPRESSED`: large reliable packets sent compressed with zstd once
//! `compress` is granted (spec page `compression` 0.1.0, draft).
//!
//! A sender wraps a reliable game packet of at least [`MIN_LEN`] bytes in one
//! [`Message::Compressed`](super::Message::Compressed) frame; the receiver
//! decompresses it and handles the packet inside as if it had arrived reliably
//! at that point. Positions, maps, pack archives, `CAPS`/`CAPS_ACK` and
//! `COMPRESSED` itself are never compressed ([`never_compressed`]). Peers
//! without the grant never see one.
//!
//! The frame-header and sending rules here need no decoder. [`decompress`] and
//! [`compress`] use the pure-Rust `ruzstd` decoder and encoder, behind the
//! `zstd` feature (on by default; `no_std` either way).
//!
//! A zstd frame is untrusted input. [`decompress`] checks the frame header and
//! every block's header before decoding, bounds the output by `raw_len` (at most
//! [`MAX_RAW`]) and the decoder's window by [`MAX_WINDOW`], so a bomb is refused
//! as soon as its output passes `raw_len`.

use super::{ExtError, msg};

/// The `0x40` extension frame's type byte, as an inner packet's type.
const EXT_TYPE: u8 = super::TYPE;

/// The smallest packet a sender compresses, uncompressed, in bytes.
pub const MIN_LEN: usize = 1024;

/// The largest `raw_len`: 16 MiB.
pub const MAX_RAW: u32 = 16 * 1024 * 1024;

/// The largest zstd window a receiver accepts: 8 MiB.
pub const MAX_WINDOW: u64 = 8 * 1024 * 1024;

/// The zstd frame magic number, little-endian.
pub const ZSTD_MAGIC: [u8; 4] = [0x28, 0xb5, 0x2f, 0xfd];

/// The largest zstd block, decompressed (RFC 8878).
#[cfg(feature = "zstd")]
const BLOCK_MAX: u64 = 128 * 1024;

/// Which way a packet travels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dir {
    /// Server to client.
    S2C,
    /// Client to server.
    C2S,
}

/// Whether a packet of type `ty` (with extension `msg` `ext_msg` when `ty` is
/// the extension type) is never compressed in direction `dir`: core packets,
/// positions, the map file, pack archives, `CAPS`/`CAPS_ACK` and `COMPRESSED`.
pub fn never_compressed(dir: Dir, ty: u8, ext_msg: Option<u8>) -> bool {
    if ty == 0x00 {
        return true;
    }
    if ty == EXT_TYPE {
        return match ext_msg {
            Some(msg::CAPS | msg::CAPS_ACK | msg::COMPRESSED) => true,
            Some(msg::PACK_BLOB | msg::POS_EXT) => dir == Dir::S2C,
            _ => false,
        };
    }
    match dir {
        Dir::C2S => ty == 0x03,
        Dir::S2C => matches!(ty, 0x05 | 0x28 | 0x39 | 0x3A | 0x2A),
    }
}

/// Whether a sender may compress a packet of type `ty` (and extension `msg`
/// `ext_msg`), `len` bytes long: `compress` granted, sent reliably, at least
/// [`MIN_LEN`] bytes, and not [`never_compressed`].
pub fn may_compress_parts(
    dir: Dir,
    granted: bool,
    reliable: bool,
    ty: u8,
    ext_msg: Option<u8>,
    len: usize,
) -> bool {
    granted && reliable && len >= MIN_LEN && !never_compressed(dir, ty, ext_msg)
}

/// [`may_compress_parts`] for a whole packet.
pub fn may_compress(dir: Dir, granted: bool, reliable: bool, packet: &[u8]) -> bool {
    let Some(&ty) = packet.first() else {
        return false;
    };
    may_compress_parts(dir, granted, reliable, ty, ext_msg(packet), packet.len())
}

/// An extension frame's `msg` byte, when `packet` is one and has it.
fn ext_msg(packet: &[u8]) -> Option<u8> {
    (packet.first() == Some(&EXT_TYPE))
        .then(|| packet.get(2).copied())
        .flatten()
}

/// A `COMPRESSED` body, split into its fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Body<'a> {
    /// The algorithm id ([`compression::ZSTD`](super::compression::ZSTD)).
    pub algorithm: u8,
    /// The length of the packet inside.
    pub raw_len: u32,
    /// The zstd frame.
    pub data: &'a [u8],
}

impl<'a> Body<'a> {
    /// Splits a body and checks its fixed fields against the `granted`
    /// algorithm (decoding steps 2–4).
    pub fn split(body: &'a [u8], granted: u8) -> Result<Self, ExtError> {
        let [algorithm, a, b, c, d, data @ ..] = body else {
            return Err(ExtError::Truncated);
        };
        if *algorithm != granted {
            return Err(ExtError::Malformed(
                "COMPRESSED algorithm is not the granted one",
            ));
        }
        let raw_len = u32::from_le_bytes([*a, *b, *c, *d]);
        if raw_len == 0 {
            return Err(ExtError::Malformed("COMPRESSED raw_len is 0"));
        }
        if raw_len > MAX_RAW {
            return Err(ExtError::Oversize);
        }
        Ok(Self {
            algorithm: *algorithm,
            raw_len,
            data,
        })
    }
}

/// A zstd frame header that passed the page's limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameHeader {
    /// Header length in bytes, magic included.
    pub len: usize,
    /// Window size (the content size for a single-segment frame).
    pub window: u64,
    /// Content size, when the header gives one.
    pub content_size: Option<u64>,
    /// Whether a 4-byte content checksum follows the last block.
    pub checksum: bool,
}

impl FrameHeader {
    /// Reads a zstd frame header and checks it against the page's limits for a
    /// packet of `raw_len` bytes (decoding step 5).
    pub fn parse(data: &[u8], raw_len: u32) -> Result<Self, ExtError> {
        let magic = data.get(..4).ok_or(ExtError::Truncated)?;
        if magic != ZSTD_MAGIC {
            return Err(ExtError::Malformed("not a zstd frame"));
        }
        let fhd = *data.get(4).ok_or(ExtError::Truncated)?;
        let fcs_flag = fhd >> 6;
        let single_segment = fhd & 0x20 != 0;
        let checksum = fhd & 0x04 != 0;
        let dict_len = [0, 1, 2, 4][usize::from(fhd & 0x03)];
        let fcs_len = match fcs_flag {
            0 => usize::from(single_segment),
            1 => 2,
            2 => 4,
            _ => 8,
        };
        let wd_len = usize::from(!single_segment);
        let len = 5 + wd_len + dict_len + fcs_len;
        let header = data.get(..len).ok_or(ExtError::Truncated)?;

        if fhd & 0x08 != 0 {
            return Err(ExtError::Malformed("zstd frame header reserved bit set"));
        }
        let mut at = 5;
        let window_desc = (!single_segment).then(|| header[at]);
        at += wd_len;
        let dict_id = le(&header[at..at + dict_len]);
        at += dict_len;
        if dict_id != 0 {
            return Err(ExtError::Malformed("zstd frame needs a dictionary"));
        }
        let content_size = (fcs_len > 0).then(|| {
            let v = le(&header[at..at + fcs_len]);
            if fcs_len == 2 { v + 256 } else { v }
        });
        let window = match window_desc {
            Some(wd) => {
                let base = 1u64 << (10 + (wd >> 3));
                base + (base / 8) * u64::from(wd & 0x07)
            }
            // A single-segment frame always has a content size.
            None => content_size.unwrap_or(0),
        };
        if window > MAX_WINDOW {
            return Err(ExtError::Malformed("zstd window over 8 MiB"));
        }
        if content_size.is_some_and(|c| c != u64::from(raw_len)) {
            return Err(ExtError::Malformed("zstd content size is not raw_len"));
        }
        Ok(Self {
            len,
            window,
            content_size,
            checksum,
        })
    }

    /// The largest block this frame may hold, decompressed.
    #[cfg(feature = "zstd")]
    fn block_max(&self) -> u64 {
        self.window.min(BLOCK_MAX)
    }
}

fn le(bytes: &[u8]) -> u64 {
    bytes.iter().rev().fold(0, |v, &b| (v << 8) | u64::from(b))
}

#[cfg(feature = "zstd")]
/// The blocks of a frame, checked without decoding them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Walk {
    /// Where the frame ends (after its checksum), from the start of `data`.
    end: usize,
    /// A structural error at block `.0` (the walk stopped there), if any.
    error: Option<(usize, ExtError)>,
    /// The frame was cut inside the checksum after its last block.
    checksum_cut: bool,
}

#[cfg(feature = "zstd")]
/// Walks the block headers after `header`, in order, stopping at the first
/// block that is cut short, of the reserved type, larger than the frame allows,
/// or whose known size (raw and RLE blocks) takes the output past `raw_len`.
fn walk(data: &[u8], header: &FrameHeader, raw_len: u32) -> Walk {
    let mut at = header.len;
    let mut out: u64 = 0;
    let mut index = 0;
    loop {
        let fail = |e| Walk {
            end: at,
            error: Some((index, e)),
            checksum_cut: false,
        };
        let Some(h) = data.get(at..at + 3) else {
            return fail(ExtError::Truncated);
        };
        let h = le(h);
        let last = h & 1 != 0;
        let kind = (h >> 1) & 3;
        let size = h >> 3;
        if kind == 3 {
            return fail(ExtError::Malformed("zstd block of the reserved type"));
        }
        if size > header.block_max() {
            return fail(ExtError::Malformed("zstd block over the block size limit"));
        }
        // An RLE block's size is its output; its content is one byte.
        let content = if kind == 1 { 1 } else { size as usize };
        if data.len() - (at + 3) < content {
            return fail(ExtError::Truncated);
        }
        if kind != 2 {
            out += size;
            if out > u64::from(raw_len) {
                return fail(ExtError::Oversize);
            }
        }
        at += 3 + content;
        index += 1;
        if last {
            if header.checksum {
                if data.len() - at < 4 {
                    return Walk {
                        end: at,
                        error: Some((index, ExtError::Truncated)),
                        checksum_cut: true,
                    };
                }
                at += 4;
            }
            return Walk {
                end: at,
                error: None,
                checksum_cut: false,
            };
        }
    }
}

/// Checks that `packet` may travel compressed in direction `dir` (decoding
/// step 8): not a core packet and not one that is [`never_compressed`].
pub fn check_inner(dir: Dir, packet: &[u8]) -> Result<(), ExtError> {
    let Some(&ty) = packet.first() else {
        return Err(ExtError::Malformed("COMPRESSED holds no packet"));
    };
    if never_compressed(dir, ty, ext_msg(packet)) {
        return Err(ExtError::Malformed(
            "COMPRESSED holds a packet that is never compressed",
        ));
    }
    Ok(())
}

#[cfg(feature = "zstd")]
pub use codec::{compress, decompress};

#[cfg(feature = "zstd")]
mod codec {
    use alloc::vec::Vec;

    use ruzstd::decoding::{BlockDecodingStrategy, FrameDecoder};
    use ruzstd::encoding::{CompressionLevel, compress_to_vec};

    use super::{Body, Dir, ExtError, FrameHeader, MAX_WINDOW, check_inner, may_compress, walk};
    use crate::ext::{Frame, Message, compression};

    /// Decodes a `COMPRESSED` body that travelled in direction `dir`, in a
    /// session that granted `granted` (`None`: `compress` not granted). Returns
    /// the packet inside, or `None` when the frame is to be ignored (no grant).
    /// Every error means the frame is dropped and nothing inside is handled.
    pub fn decompress(
        dir: Dir,
        granted: Option<u8>,
        body: &[u8],
    ) -> Result<Option<Vec<u8>>, ExtError> {
        let Some(granted) = granted else {
            return Ok(None);
        };
        let b = Body::split(body, granted)?;
        let header = FrameHeader::parse(b.data, b.raw_len)?;
        let w = walk(b.data, &header, b.raw_len);
        let raw_len = b.raw_len as usize;

        let mut fd = FrameDecoder::new();
        fd.set_max_window_size(MAX_WINDOW);
        // ruzstd reads the checksum as part of the last block, so a frame cut
        // inside its checksum gets four placeholder bytes here: the blocks still
        // decide first, and the cut is reported once they have all decoded.
        let cut_checksum = w.checksum_cut;
        let padded;
        let mut src: &[u8] = if cut_checksum {
            padded = [&b.data[..w.end], &[0; 4][..]].concat();
            &padded[..]
        } else {
            &b.data[..w.end]
        };
        fd.init(&mut src)
            .map_err(|_| ExtError::Malformed("zstd frame header"))?;
        // Never more than raw_len: reserved once, and a chunk that would pass
        // it is refused before it is appended.
        let mut out = Vec::with_capacity(raw_len);
        let mut index = 0;
        loop {
            // A structural error decides once decoding reaches its block.
            if let Some((at, e)) = w.error
                && at == index
            {
                return Err(e);
            }
            let finished = fd
                .decode_blocks(&mut src, BlockDecodingStrategy::UptoBlocks(1))
                .map_err(|_| ExtError::Malformed("zstd block cannot be decoded"))?;
            index += 1;
            if let Some(chunk) = fd.collect() {
                if out.len() + chunk.len() > raw_len {
                    return Err(ExtError::Oversize);
                }
                out.extend_from_slice(&chunk);
            }
            if finished {
                break;
            }
        }
        if let Some((_, e)) = w.error {
            // Only a cut inside the checksum is found after the last block.
            return Err(e);
        }
        if out.len() < raw_len {
            return Err(ExtError::LengthMismatch);
        }
        if header.checksum && fd.get_checksum_from_data() != fd.get_calculated_checksum() {
            return Err(ExtError::Malformed("zstd checksum does not match"));
        }
        if w.end != b.data.len() {
            return Err(ExtError::LengthMismatch);
        }
        check_inner(dir, &out)?;
        Ok(Some(out))
    }

    /// The `COMPRESSED` frame for `packet`, a reliable packet about to be sent
    /// in direction `dir` to a peer granted zstd, when the rules allow it and
    /// compressing makes it shorter; otherwise `None` (send it as it is).
    pub fn compress(dir: Dir, packet: &[u8]) -> Option<Frame> {
        if !may_compress(dir, true, true, packet) {
            return None;
        }
        let raw_len = u32::try_from(packet.len())
            .ok()
            .filter(|&n| n <= super::MAX_RAW)?;
        let data = compress_to_vec(packet, CompressionLevel::Fastest);
        // The encoder must stay inside the limits a receiver enforces.
        FrameHeader::parse(&data, raw_len).ok()?;
        let mut body = Vec::with_capacity(5 + data.len());
        body.push(compression::ZSTD);
        body.extend_from_slice(&raw_len.to_le_bytes());
        body.extend_from_slice(&data);
        // A body past the 16-bit length field uses the long form (sized transfer).
        let long = body.len() > usize::from(u16::MAX);
        let frame = Frame {
            long,
            ..Frame::control(Message::Compressed(body))
        };
        // Header (8) plus body: shorter than sending the packet itself.
        (8 + 5 + data.len() < packet.len()).then_some(frame)
    }
}

#[cfg(all(test, feature = "zstd"))]
mod tests {
    use alloc::vec;
    use alloc::vec::Vec;
    use core::fmt::Write as _;

    use super::*;
    use crate::ext::{Frame, Message, Via, compression::ZSTD};

    /// A reliable S2C `DATA` frame of about `n` bytes of invented, repetitive text.
    fn data_packet(n: usize) -> Vec<u8> {
        let mut text = alloc::string::String::new();
        let mut i = 0;
        while text.len() < n {
            let _ = writeln!(text, "Outpost {i:03}: cargo bay open, 3 ships waiting.");
            i += 1;
        }
        Frame {
            pack_idx: 0,
            long: n > 60_000,
            message: Message::Data(text.into_bytes()),
        }
        .encode(Via::Sized)
        .unwrap()
    }

    fn body_of(frame: &Frame) -> &[u8] {
        let Message::Compressed(b) = &frame.message else {
            panic!("not COMPRESSED")
        };
        b
    }

    #[test]
    fn large_reliables_shrink_and_round_trip() {
        for n in [1024, 4000, 60_000, 1 << 20] {
            let packet = data_packet(n);
            let frame = compress(Dir::S2C, &packet).expect("compressible");
            let wire = frame.encode(Via::Sized).unwrap();
            assert!(
                wire.len() * 4 < packet.len(),
                "{n}: {} -> {}",
                packet.len(),
                wire.len()
            );
            let back = Frame::decode(&wire, Via::Sized).unwrap();
            assert_eq!(
                decompress(Dir::S2C, Some(ZSTD), body_of(&back)).unwrap(),
                Some(packet)
            );
        }
    }

    #[test]
    fn incompressible_and_small_packets_are_sent_as_they_are() {
        let mut x = 0x1234_5678u32;
        let noise: Vec<u8> = (0..3000)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                x as u8
            })
            .collect();
        let mut packet = vec![0x0A];
        packet.extend_from_slice(&noise);
        assert_eq!(compress(Dir::S2C, &packet), None);
        assert_eq!(compress(Dir::S2C, &data_packet(1000)[..1000]), None);
    }

    #[test]
    fn positions_maps_and_handshake_are_never_compressed() {
        let big = |ty: u8| {
            let mut p = vec![ty];
            p.resize(5000, 0);
            p
        };
        assert_eq!(compress(Dir::C2S, &big(0x03)), None);
        for ty in [0x05, 0x28, 0x39, 0x3A, 0x2A, 0x00] {
            assert_eq!(compress(Dir::S2C, &big(ty)), None, "0x{ty:02X}");
        }
        // S2C 0x03 is not a position.
        assert!(compress(Dir::S2C, &big(0x03)).is_some());
        for m in [
            msg::CAPS,
            msg::CAPS_ACK,
            msg::COMPRESSED,
            msg::PACK_BLOB,
            msg::POS_EXT,
        ] {
            let mut p = vec![EXT_TYPE, 0x01, m, 0, 0xff, 0xff, 0, 0];
            p.resize(5000, 0);
            assert_eq!(compress(Dir::S2C, &p), None, "msg 0x{m:02X}");
        }
    }

    #[test]
    fn peers_without_the_grant_are_unaffected() {
        let packet = data_packet(4000);
        assert!(!may_compress(Dir::S2C, false, true, &packet));
        let frame = compress(Dir::S2C, &packet).unwrap();
        assert_eq!(decompress(Dir::S2C, None, body_of(&frame)), Ok(None));
    }

    /// RLE blocks of 128 KiB, `blocks` of them, in a frame with a 128 KiB window.
    fn rle_bomb(raw_len: u32, blocks: usize) -> Vec<u8> {
        let mut b = vec![ZSTD];
        b.extend_from_slice(&raw_len.to_le_bytes());
        b.extend_from_slice(&ZSTD_MAGIC);
        b.extend_from_slice(&[0x00, 0x38]);
        for i in 0..blocks {
            let h = ((128u32 * 1024) << 3) | (1 << 1) | u32::from(i + 1 == blocks);
            b.extend_from_slice(&h.to_le_bytes()[..3]);
            b.push(0);
        }
        b
    }

    #[test]
    fn a_bomb_is_refused_when_its_output_passes_raw_len() {
        // 129 blocks of 128 KiB: 16 MiB + 128 KiB from about 500 bytes.
        let body = rle_bomb(MAX_RAW, 129);
        assert!(body.len() < 600);
        assert_eq!(
            decompress(Dir::S2C, Some(ZSTD), &body),
            Err(ExtError::Oversize)
        );
        // Exactly 16 MiB is accepted (and is a position-free inner packet of zeros,
        // so it is refused as a core packet, after decoding).
        let body = rle_bomb(MAX_RAW, 128);
        assert!(matches!(
            decompress(Dir::S2C, Some(ZSTD), &body),
            Err(ExtError::Malformed(_))
        ));
    }

    #[test]
    fn a_cut_inside_the_checksum_is_truncated() {
        let frame = compress(Dir::S2C, &data_packet(4000)).unwrap();
        let body = body_of(&frame);
        let h = FrameHeader::parse(
            &body[5..],
            u32::from_le_bytes(body[1..5].try_into().unwrap()),
        )
        .unwrap();
        assert!(h.checksum);
        assert_eq!(
            decompress(Dir::S2C, Some(ZSTD), &body[..body.len() - 2]),
            Err(ExtError::Truncated)
        );
    }

    #[test]
    fn every_single_byte_change_is_handled_without_panicking() {
        let packet = data_packet(3000);
        let frame = compress(Dir::S2C, &packet).unwrap();
        let body = body_of(&frame).to_vec();
        for i in 0..body.len() {
            for flip in [0x01, 0x80, 0xff] {
                let mut b = body.clone();
                b[i] ^= flip;
                if let Ok(Some(out)) = decompress(Dir::S2C, Some(ZSTD), &b) {
                    assert_eq!(out.len(), packet.len(), "byte {i} ^ {flip:#x}");
                }
            }
            let _ = decompress(Dir::S2C, Some(ZSTD), &body[..i]);
        }
    }
}
