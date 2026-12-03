//! Extended positions, `POS_EXT` (spec page `positions-ext`, 0.1.0 draft).
//!
//! A server that granted `positions_ext` sends a peer every relayed position
//! as `POS_EXT` (extension `msg` [`POS_EXT`](super::msg::POS_EXT), a control
//! message, sent unreliably) instead of S2C `0x28`, `0x05`, `0x39` and
//! `0x3A`. One frame carries a `u32` base time and 1–255 records; a record is
//! 19 bytes, with an optional tail announced by its `flags`. See
//! `docs/protocol/positions-ext.md` for the design.
//!
//! [`PosExt::batch`] packs a tick's records into as few frames as fit a frame
//! limit. [`PosExtWriter`] does the same straight into whole encoded frames in
//! a buffer it keeps, allocating nothing once warm, for a server that relays
//! every tick. [`is_newer`] is the modulo-2^32 time order a receiver uses to
//! keep the newest record per `pid`.
//!
//! ```
//! use oss_proto::ext::pos::{PosExt, PosRecord};
//!
//! // The spec page's worked example.
//! let rec = PosRecord {
//!     energy: Some(1200),
//!     ..PosRecord::new(7, -3, 131_200, 262_144)
//! };
//! let rec = PosRecord { vx: 2000, rotation: 10, bounty: 300, ..rec };
//! let msg = PosExt { base_time: 100_000, records: vec![rec] };
//! let body = msg.encode().unwrap();
//! assert_eq!(body.len(), 4 + 1 + 19 + 2);
//! assert_eq!(PosExt::decode(&body).unwrap(), msg);
//! assert_eq!(msg.records[0].time(msg.base_time), 99_997);
//! ```

use alloc::vec::Vec;

use super::{CONTROL, ExtError, Frame, HEADER_LEN, Message, PROTO, Rd, TYPE, msg};

/// Size of the frame body's header: `base_time` and `count`.
pub const BODY_HEADER_LEN: usize = 5;
/// Size of a record without a tail.
pub const RECORD_LEN: usize = 19;
/// Largest record: the fixed part, extra data, weapon, latency and a full
/// extension.
pub const MAX_RECORD_LEN: usize = RECORD_LEN + 10 + 2 + 1 + 1 + 255;
/// Most records in one frame.
pub const MAX_RECORDS: usize = 255;
/// Largest rotation value.
pub const MAX_ROTATION: u8 = 39;
/// Range of an `x` or `y` value (`i24`, pixels × 256).
pub const COORD_RANGE: core::ops::RangeInclusive<i32> = -(1 << 23)..=(1 << 23) - 1;

/// Tail flag bits.
pub mod flag {
    /// `energy`, u16.
    pub const ENERGY: u8 = 0x01;
    /// The 10-byte extra position data.
    pub const EXTRA: u8 = 0x02;
    /// The weapon word.
    pub const WEAPON: u8 = 0x04;
    /// `latency`, u8.
    pub const LATENCY: u8 = 0x08;
    /// Bits 4–6; a set bit is malformed.
    pub const RESERVED: u8 = 0x70;
    /// A skippable `u8 len` extension.
    pub const EXT: u8 = 0x80;
}

/// One player's position in a `POS_EXT` frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PosRecord {
    /// Player id.
    pub pid: u16,
    /// Ticks relative to the frame's `base_time`; see [`PosRecord::time`].
    pub dt: i16,
    /// Pixels × 256, within [`COORD_RANGE`].
    pub x: i32,
    /// Pixels × 256, within [`COORD_RANGE`].
    pub y: i32,
    /// Pixels per 10 seconds.
    pub vx: i16,
    /// Pixels per 10 seconds.
    pub vy: i16,
    /// 0–[`MAX_ROTATION`].
    pub rotation: u8,
    /// The status bits of the original position packets.
    pub status: u8,
    /// Bounty.
    pub bounty: u16,
    /// Energy alone (flag bit 0). Never together with `extra`.
    pub energy: Option<u16>,
    /// The original packets' 10-byte extra data, which begins with energy
    /// (flag bit 1).
    pub extra: Option<[u8; 10]>,
    /// The weapon word of S2C `0x05` (flag bit 2).
    pub weapon: Option<u16>,
    /// Latency in ticks (flag bit 3).
    pub latency: Option<u8>,
    /// Extension bytes (flag bit 7), at most 255. A receiver that does not
    /// know them ignores them.
    pub ext: Option<Vec<u8>>,
}

impl PosRecord {
    /// A record with no velocity, rotation, status, bounty or tail.
    pub fn new(pid: u16, dt: i16, x: i32, y: i32) -> Self {
        Self {
            pid,
            dt,
            x,
            y,
            vx: 0,
            vy: 0,
            rotation: 0,
            status: 0,
            bounty: 0,
            energy: None,
            extra: None,
            weapon: None,
            latency: None,
            ext: None,
        }
    }

    /// The server time this position is valid at: `base_time + dt`, modulo
    /// 2^32.
    pub fn time(&self, base_time: u32) -> u32 {
        base_time.wrapping_add_signed(i32::from(self.dt))
    }

    /// The `flags` byte this record encodes with.
    pub fn flags(&self) -> u8 {
        let mut f = 0;
        for (on, bit) in [
            (self.energy.is_some(), flag::ENERGY),
            (self.extra.is_some(), flag::EXTRA),
            (self.weapon.is_some(), flag::WEAPON),
            (self.latency.is_some(), flag::LATENCY),
            (self.ext.is_some(), flag::EXT),
        ] {
            if on {
                f |= bit;
            }
        }
        f
    }

    /// Encoded size in bytes.
    pub fn encoded_len(&self) -> usize {
        RECORD_LEN
            + self.energy.map_or(0, |_| 2)
            + self.extra.map_or(0, |_| 10)
            + self.weapon.map_or(0, |_| 2)
            + self.latency.map_or(0, |_| 1)
            + self.ext.as_ref().map_or(0, |e| 1 + e.len())
    }

    fn check(&self) -> Result<(), ExtError> {
        if !COORD_RANGE.contains(&self.x) {
            return Err(ExtError::Malformed("x"));
        }
        if !COORD_RANGE.contains(&self.y) {
            return Err(ExtError::Malformed("y"));
        }
        if self.rotation > MAX_ROTATION {
            return Err(ExtError::Malformed("rotation"));
        }
        if self.energy.is_some() && self.extra.is_some() {
            return Err(ExtError::Malformed("energy with extra"));
        }
        if self.ext.as_ref().is_some_and(|e| e.len() > 255) {
            return Err(ExtError::Malformed("ext"));
        }
        Ok(())
    }

    fn encode_into(&self, out: &mut Vec<u8>) -> Result<(), ExtError> {
        self.check()?;
        out.extend_from_slice(&self.pid.to_le_bytes());
        out.extend_from_slice(&self.dt.to_le_bytes());
        out.extend_from_slice(&self.x.to_le_bytes()[..3]);
        out.extend_from_slice(&self.y.to_le_bytes()[..3]);
        out.extend_from_slice(&self.vx.to_le_bytes());
        out.extend_from_slice(&self.vy.to_le_bytes());
        out.push(self.rotation);
        out.push(self.status);
        out.extend_from_slice(&self.bounty.to_le_bytes());
        out.push(self.flags());
        if let Some(e) = self.energy {
            out.extend_from_slice(&e.to_le_bytes());
        }
        if let Some(x) = &self.extra {
            out.extend_from_slice(x);
        }
        if let Some(w) = self.weapon {
            out.extend_from_slice(&w.to_le_bytes());
        }
        if let Some(l) = self.latency {
            out.push(l);
        }
        if let Some(e) = &self.ext {
            // Length checked above.
            out.push(e.len() as u8);
            out.extend_from_slice(e);
        }
        Ok(())
    }

    fn decode_from(r: &mut Rd<'_>) -> Result<Self, ExtError> {
        let pid = r.u16()?;
        let dt = r.u16()? as i16;
        let x = i24(r.bytes(3)?);
        let y = i24(r.bytes(3)?);
        let vx = r.u16()? as i16;
        let vy = r.u16()? as i16;
        let rotation = r.u8()?;
        if rotation > MAX_ROTATION {
            return Err(ExtError::Malformed("rotation"));
        }
        let status = r.u8()?;
        let bounty = r.u16()?;
        let flags = r.u8()?;
        if flags & flag::RESERVED != 0 {
            return Err(ExtError::Malformed("reserved flag"));
        }
        if flags & (flag::ENERGY | flag::EXTRA) == flag::ENERGY | flag::EXTRA {
            return Err(ExtError::Malformed("energy with extra"));
        }
        let energy = if flags & flag::ENERGY != 0 {
            Some(r.u16()?)
        } else {
            None
        };
        let extra = if flags & flag::EXTRA != 0 {
            let mut x = [0; 10];
            x.copy_from_slice(r.bytes(10)?);
            Some(x)
        } else {
            None
        };
        let weapon = if flags & flag::WEAPON != 0 {
            Some(r.u16()?)
        } else {
            None
        };
        let latency = if flags & flag::LATENCY != 0 {
            Some(r.u8()?)
        } else {
            None
        };
        let ext = if flags & flag::EXT != 0 {
            let n = usize::from(r.u8()?);
            Some(r.bytes(n)?.to_vec())
        } else {
            None
        };
        Ok(Self {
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
        })
    }
}

fn i24(b: &[u8]) -> i32 {
    // Sign-extend from bit 23.
    i32::from_le_bytes([b[0], b[1], b[2], 0]) << 8 >> 8
}

/// A `POS_EXT` frame body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PosExt {
    /// Server time in ticks (1/100 s).
    pub base_time: u32,
    /// 1–[`MAX_RECORDS`] records.
    pub records: Vec<PosRecord>,
}

impl PosExt {
    /// Decodes a frame body. Bytes after the last record are ignored. Errors
    /// are [`ExtError::Truncated`] (the body ends inside `base_time`, `count`
    /// or a record) and [`ExtError::Malformed`] (`count` 0, a rotation over
    /// 39, a reserved flag bit, or energy with extra data). Any error drops
    /// the whole frame. Never panics, and allocates nothing beyond what the
    /// body's bytes can hold.
    pub fn decode(body: &[u8]) -> Result<Self, ExtError> {
        let mut r = Rd::new(body);
        let b = r.bytes(4)?;
        let base_time = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
        let count = usize::from(r.u8()?);
        if count == 0 {
            return Err(ExtError::Malformed("count"));
        }
        let room = body.len().saturating_sub(BODY_HEADER_LEN) / RECORD_LEN;
        let mut records = Vec::with_capacity(count.min(room));
        for _ in 0..count {
            records.push(PosRecord::decode_from(&mut r)?);
        }
        Ok(Self { base_time, records })
    }

    /// Encodes the frame body, refusing what [`PosExt::decode`] would refuse
    /// and what the wire cannot hold: no records or more than
    /// [`MAX_RECORDS`], a coordinate outside [`COORD_RANGE`], a rotation over
    /// 39, energy with extra data, or more than 255 extension bytes.
    pub fn encode(&self) -> Result<Vec<u8>, ExtError> {
        let n = self.records.len();
        if n == 0 || n > MAX_RECORDS {
            return Err(ExtError::Malformed("count"));
        }
        let mut out = Vec::with_capacity(self.encoded_len());
        out.extend_from_slice(&self.base_time.to_le_bytes());
        out.push(n as u8);
        for rec in &self.records {
            rec.encode_into(&mut out)?;
        }
        Ok(out)
    }

    /// Encoded body size in bytes.
    pub fn encoded_len(&self) -> usize {
        BODY_HEADER_LEN
            + self
                .records
                .iter()
                .map(PosRecord::encoded_len)
                .sum::<usize>()
    }

    /// Packs records, in order, into as few `POS_EXT` messages as fit: each
    /// holds at most [`MAX_RECORDS`] records, and each, sent as a control
    /// frame, is at most `max_frame` bytes with the extension header
    /// included. Use the session's datagram frame limit as `max_frame`.
    ///
    /// Fails with [`ExtError::Oversize`] if one record alone does not fit,
    /// and with [`ExtError::Malformed`] for a record [`PosExt::encode`]
    /// would refuse. No records gives no messages.
    pub fn batch(
        base_time: u32,
        records: impl IntoIterator<Item = PosRecord>,
        max_frame: usize,
    ) -> Result<Vec<PosExt>, ExtError> {
        let budget = max_frame
            .checked_sub(HEADER_LEN + BODY_HEADER_LEN)
            .ok_or(ExtError::Oversize)?;
        let mut out: Vec<PosExt> = Vec::new();
        let mut used = 0;
        for rec in records {
            rec.check()?;
            let len = rec.encoded_len();
            if len > budget {
                return Err(ExtError::Oversize);
            }
            match out.last_mut() {
                Some(cur) if used + len <= budget && cur.records.len() < MAX_RECORDS => {
                    used += len;
                    cur.records.push(rec);
                }
                _ => {
                    used = len;
                    out.push(PosExt {
                        base_time,
                        records: alloc::vec![rec],
                    });
                }
            }
        }
        Ok(out)
    }

    /// This message as a control [`Frame`].
    pub fn into_frame(self) -> Frame {
        Frame::control(Message::PosExt(self))
    }
}

/// Writes `POS_EXT` frames, extension header included, into a buffer it keeps
/// and reuses, so relaying positions every tick allocates nothing once the
/// buffer has grown to one frame.
///
/// Records go into the open frame with [`push`](Self::push) while they
/// [`fit`](Self::fits). [`finish`](Self::finish) closes the frame and lends its
/// bytes, ready to send as a datagram; the next push opens a new one. Frames
/// are split exactly as [`PosExt::batch`] splits them (at the frame limit and
/// at [`MAX_RECORDS`]), and each is byte-for-byte what [`Frame::encode`] gives
/// for that [`PosExt`] as a control frame.
///
/// ```
/// use oss_proto::ext::pos::{PosExtWriter, PosRecord};
///
/// let mut w = PosExtWriter::new(480).unwrap();
/// w.set_base_time(100_000);
/// let mut sent = Vec::new();
/// for pid in 0..30 {
///     let rec = PosRecord::new(pid, 0, 0, 0);
///     if !w.fits(&rec) {
///         sent.push(w.finish().unwrap().len());
///     }
///     w.push(&rec).unwrap();
/// }
/// sent.extend(w.finish().map(|f| f.len()));
/// // 24 records of 19 bytes fill a 480-byte frame; 6 are left for a second.
/// assert_eq!(sent, [8 + 5 + 24 * 19, 8 + 5 + 6 * 19]);
/// ```
///
/// [`write_all`](Self::write_all) runs that loop for a whole tick.
#[derive(Debug, Clone)]
pub struct PosExtWriter {
    buf: Vec<u8>,
    base_time: u32,
    /// Bytes of records one frame may hold.
    budget: usize,
    /// Records in the open frame; 0 when none is open.
    count: usize,
}

/// Where `base_time` and `count` sit in a frame.
const BASE_AT: usize = HEADER_LEN;
const COUNT_AT: usize = HEADER_LEN + 4;

impl PosExtWriter {
    /// A writer for frames of at most `max_frame` bytes, header included: the
    /// session's datagram frame limit. Allocates one frame's worth of buffer.
    /// Fails with [`ExtError::Oversize`] if not even an empty frame fits.
    pub fn new(max_frame: usize) -> Result<Self, ExtError> {
        let mut w = Self {
            buf: Vec::new(),
            base_time: 0,
            budget: 0,
            count: 0,
        };
        w.set_max_frame(max_frame)?;
        w.buf
            .reserve(max_frame.min(HEADER_LEN + usize::from(u16::MAX)));
        Ok(w)
    }

    /// Changes the frame limit (as when the session's grant changes), for the
    /// next frame opened. Discards an open frame that was not finished.
    pub fn set_max_frame(&mut self, max_frame: usize) -> Result<(), ExtError> {
        let budget = max_frame
            .checked_sub(HEADER_LEN + BODY_HEADER_LEN)
            .ok_or(ExtError::Oversize)?;
        // The header's length field is a u16.
        self.budget = budget.min(usize::from(u16::MAX) - BODY_HEADER_LEN);
        self.count = 0;
        Ok(())
    }

    /// Sets the base time of the open frame and of every frame after it.
    pub fn set_base_time(&mut self, base_time: u32) {
        self.base_time = base_time;
        if self.count > 0 {
            self.buf[BASE_AT..BASE_AT + 4].copy_from_slice(&base_time.to_le_bytes());
        }
    }

    /// Whether `rec` fits in the open frame, or in an empty one when none is
    /// open. A record too big for any frame never fits; [`push`](Self::push)
    /// refuses it.
    pub fn fits(&self, rec: &PosRecord) -> bool {
        self.fits_len(rec.encoded_len())
    }

    fn fits_len(&self, len: usize) -> bool {
        let used = self.buf.len().saturating_sub(COUNT_AT + 1);
        let used = if self.count == 0 { 0 } else { used };
        self.count < MAX_RECORDS && used + len <= self.budget
    }

    /// Starts a frame if none is open.
    fn open(&mut self) {
        if self.count == 0 {
            self.buf.clear();
            self.buf.extend_from_slice(&[TYPE, PROTO, msg::POS_EXT, 0]);
            self.buf.extend_from_slice(&CONTROL.to_le_bytes());
            self.buf.extend_from_slice(&[0, 0]);
            self.buf.extend_from_slice(&self.base_time.to_le_bytes());
            self.buf.push(0);
        }
    }

    /// Adds `rec` to the open frame, opening one if none is. Fails, writing
    /// nothing, with [`ExtError::Malformed`] for a record [`PosExt::encode`]
    /// would refuse, and with [`ExtError::Oversize`] if it does not
    /// [`fit`](Self::fits): [`finish`](Self::finish) the frame first.
    pub fn push(&mut self, rec: &PosRecord) -> Result<(), ExtError> {
        rec.check()?;
        if !self.fits(rec) {
            return Err(ExtError::Oversize);
        }
        self.open();
        rec.encode_into(&mut self.buf)?;
        self.count += 1;
        Ok(())
    }

    /// Closes the open frame and lends its encoded bytes, or `None` if no
    /// record was pushed since the last frame. The bytes stay valid until the
    /// writer is next changed.
    pub fn finish(&mut self) -> Option<&[u8]> {
        if self.count == 0 {
            return None;
        }
        // Both fit: count <= MAX_RECORDS and the body <= u16::MAX by budget.
        self.buf[COUNT_AT] = self.count as u8;
        let body = (self.buf.len() - HEADER_LEN) as u16;
        self.buf[6..8].copy_from_slice(&body.to_le_bytes());
        self.count = 0;
        Some(&self.buf)
    }

    /// Writes `records` as frames, handing each finished frame to `send`, in
    /// order. Discards an open frame that was not finished first.
    ///
    /// Errors as [`push`](Self::push) does for a malformed record or one too
    /// big for any frame. Unlike [`PosExt::batch`], frames before the bad
    /// record have already been handed on; the rest are not.
    pub fn write_all<'r>(
        &mut self,
        records: impl IntoIterator<Item = &'r PosRecord>,
        mut send: impl FnMut(&[u8]),
    ) -> Result<(), ExtError> {
        self.count = 0;
        for rec in records {
            if !self.fits(rec) && self.count > 0 {
                send(self.finish().unwrap_or_default());
            }
            self.push(rec)?;
        }
        if let Some(frame) = self.finish() {
            send(frame);
        }
        Ok(())
    }

    /// As [`write_all`](Self::write_all), for records encoded once in
    /// `store`, taken in the order of `indexes`: the bytes are copied, not
    /// encoded again. A server sending the same update to many recipients
    /// encodes it once this way, as the original position packets are.
    /// Gives the same frames as `write_all` with the same records.
    ///
    /// Errors with [`ExtError::Oversize`] for a record too big for any
    /// frame; frames before it have already been handed on. Panics if an
    /// index is not one `store` gave.
    pub fn write_all_encoded(
        &mut self,
        store: &EncodedRecords,
        indexes: impl IntoIterator<Item = usize>,
        mut send: impl FnMut(&[u8]),
    ) -> Result<(), ExtError> {
        self.count = 0;
        for i in indexes {
            let rec = store.get(i);
            if !self.fits_len(rec.len()) {
                if self.count == 0 {
                    return Err(ExtError::Oversize);
                }
                send(self.finish().unwrap_or_default());
                if !self.fits_len(rec.len()) {
                    return Err(ExtError::Oversize);
                }
            }
            self.open();
            self.buf.extend_from_slice(rec);
            self.count += 1;
        }
        if let Some(frame) = self.finish() {
            send(frame);
        }
        Ok(())
    }
}

/// Records encoded once, each checked as [`PosExtWriter::push`] checks it,
/// for [`PosExtWriter::write_all_encoded`] to copy into many recipients'
/// frames. Keeps its buffers when [`clear`](Self::clear)ed, so reusing one
/// allocates nothing once warm.
///
/// ```
/// use oss_proto::ext::pos::{EncodedRecords, PosExtWriter, PosRecord};
///
/// let mut store = EncodedRecords::default();
/// let a = store.push(&PosRecord::new(1, 0, 256, 256)).unwrap();
/// let b = store.push(&PosRecord::new(2, 0, 512, 512)).unwrap();
///
/// let mut w = PosExtWriter::new(480).unwrap();
/// let mut frames = Vec::new();
/// w.write_all_encoded(&store, [b, a], |f| frames.push(f.to_vec())).unwrap();
/// assert_eq!(frames.len(), 1);
/// assert_eq!(frames[0].len(), 8 + 5 + 2 * 19);
/// ```
#[derive(Debug, Clone, Default)]
pub struct EncodedRecords {
    bytes: Vec<u8>,
    /// Where each record ends in `bytes`.
    ends: Vec<usize>,
}

impl EncodedRecords {
    /// Encodes `rec` and returns its index. Fails, storing nothing, with
    /// [`ExtError::Malformed`] for a record [`PosExt::encode`] would refuse.
    pub fn push(&mut self, rec: &PosRecord) -> Result<usize, ExtError> {
        let start = self.bytes.len();
        if let Err(e) = rec.encode_into(&mut self.bytes) {
            self.bytes.truncate(start);
            return Err(e);
        }
        self.ends.push(self.bytes.len());
        Ok(self.ends.len() - 1)
    }

    /// The encoded bytes of record `i`. Panics if `i` is out of range.
    pub fn get(&self, i: usize) -> &[u8] {
        let start = if i == 0 { 0 } else { self.ends[i - 1] };
        &self.bytes[start..self.ends[i]]
    }

    /// How many records are stored.
    pub fn len(&self) -> usize {
        self.ends.len()
    }

    /// Whether none are.
    pub fn is_empty(&self) -> bool {
        self.ends.is_empty()
    }

    /// Forgets every record, keeping the buffers.
    pub fn clear(&mut self) {
        self.bytes.clear();
        self.ends.clear();
    }
}

/// True when server time `t` is newer than `than`, comparing modulo 2^32 (a
/// difference of 2^31 or more counts as older). A receiver keeps, per `pid`,
/// the record for which this holds.
pub fn is_newer(t: u32, than: u32) -> bool {
    (t.wrapping_sub(than) as i32) > 0
}

#[cfg(test)]
mod tests {
    use super::super::{Via, msg};
    use super::*;

    fn full() -> PosRecord {
        PosRecord {
            pid: 0xBEEF,
            dt: i16::MIN,
            x: *COORD_RANGE.start(),
            y: *COORD_RANGE.end(),
            vx: -1,
            vy: i16::MAX,
            rotation: 39,
            status: 0xFF,
            bounty: 0xFFFF,
            energy: None,
            extra: Some([1, 2, 3, 4, 5, 6, 7, 8, 9, 10]),
            weapon: Some(0x1234),
            latency: Some(200),
            ext: Some(alloc::vec![0xAA; 255]),
        }
    }

    #[test]
    fn worked_example() {
        let body = [
            0xa0, 0x86, 0x01, 0x00, 0x01, 0x07, 0x00, 0xfd, 0xff, 0x80, 0x00, 0x02, 0x00, 0x00,
            0x04, 0xd0, 0x07, 0x00, 0x00, 0x0a, 0x00, 0x2c, 0x01, 0x01, 0xb0, 0x04,
        ];
        let m = PosExt::decode(&body).unwrap();
        assert_eq!(m.base_time, 100_000);
        let r = &m.records[0];
        assert_eq!((r.pid, r.dt, r.x, r.y), (7, -3, 131_200, 262_144));
        assert_eq!((r.vx, r.vy, r.rotation, r.bounty), (2000, 0, 10, 300));
        assert_eq!(r.energy, Some(1200));
        assert_eq!(m.encode().unwrap(), body);
    }

    #[test]
    fn round_trips_every_tail() {
        let mut recs = alloc::vec![full(), PosRecord::new(1, 0, 0, 0)];
        recs.push(PosRecord {
            energy: Some(5),
            ..PosRecord::new(2, 5, -256, 256)
        });
        recs.push(PosRecord {
            ext: Some(Vec::new()),
            ..PosRecord::new(3, 0, -1, 1)
        });
        let m = PosExt {
            base_time: u32::MAX,
            records: recs,
        };
        let body = m.encode().unwrap();
        assert_eq!(body.len(), m.encoded_len());
        assert_eq!(full().encoded_len(), MAX_RECORD_LEN);
        assert_eq!(PosExt::decode(&body).unwrap(), m);
        // Through the extension frame too.
        let frame = m.clone().into_frame();
        let bytes = frame.encode(Via::Sized).unwrap();
        assert_eq!(bytes[2], msg::POS_EXT);
        assert_eq!(Frame::decode(&bytes, Via::Sized).unwrap(), frame);
    }

    #[test]
    fn decode_errors() {
        let good = PosExt {
            base_time: 1,
            records: alloc::vec![PosRecord::new(1, 0, 0, 0)],
        }
        .encode()
        .unwrap();
        // Count zero.
        let mut b = good.clone();
        b[4] = 0;
        assert_eq!(PosExt::decode(&b), Err(ExtError::Malformed("count")));
        // Count says two, one present.
        let mut b = good.clone();
        b[4] = 2;
        assert_eq!(PosExt::decode(&b), Err(ExtError::Truncated));
        // Rotation 40.
        let mut b = good.clone();
        b[5 + 14] = 40;
        assert_eq!(PosExt::decode(&b), Err(ExtError::Malformed("rotation")));
        // Each reserved bit.
        for bit in [0x10, 0x20, 0x40] {
            let mut b = good.clone();
            b[5 + 18] = bit;
            assert!(matches!(PosExt::decode(&b), Err(ExtError::Malformed(_))));
        }
        // Energy with extra, even with the tail present.
        let mut b = good.clone();
        b[5 + 18] = 0x03;
        b.extend_from_slice(&[0; 12]);
        assert!(matches!(PosExt::decode(&b), Err(ExtError::Malformed(_))));
        // A flagged tail that is missing.
        let mut b = good.clone();
        b[5 + 18] = flag::EXT;
        assert_eq!(PosExt::decode(&b), Err(ExtError::Truncated));
        // Trailing bytes are ignored.
        let mut b = good.clone();
        b.push(0x99);
        assert!(PosExt::decode(&b).is_ok());
    }

    #[test]
    fn encode_refuses_what_decode_refuses() {
        let bad = |r: PosRecord| {
            PosExt {
                base_time: 0,
                records: alloc::vec![r],
            }
            .encode()
        };
        let r = PosRecord::new(1, 0, 0, 0);
        assert!(
            bad(PosRecord {
                rotation: 40,
                ..r.clone()
            })
            .is_err()
        );
        assert!(
            bad(PosRecord {
                x: 1 << 23,
                ..r.clone()
            })
            .is_err()
        );
        assert!(
            bad(PosRecord {
                y: -(1 << 23) - 1,
                ..r.clone()
            })
            .is_err()
        );
        assert!(
            bad(PosRecord {
                ext: Some(alloc::vec![0; 256]),
                ..r.clone()
            })
            .is_err()
        );
        assert!(
            bad(PosRecord {
                energy: Some(1),
                extra: Some([0; 10]),
                ..r.clone()
            })
            .is_err()
        );
        assert!(
            PosExt {
                base_time: 0,
                records: Vec::new()
            }
            .encode()
            .is_err()
        );
        let many = PosExt {
            base_time: 0,
            records: alloc::vec![r; 256],
        };
        assert_eq!(many.encode(), Err(ExtError::Malformed("count")));
    }

    #[test]
    fn batch_fits_the_frame_limit() {
        let recs: Vec<_> = (0..100).map(|i| PosRecord::new(i, 0, 0, 0)).collect();
        let frames = PosExt::batch(7, recs.clone(), 480).unwrap();
        // (480 - 8 - 5) / 19 = 24 records a frame.
        assert_eq!(
            frames.iter().map(|f| f.records.len()).collect::<Vec<_>>(),
            [24, 24, 24, 24, 4]
        );
        let mut back = Vec::new();
        for f in frames {
            let bytes = f.clone().into_frame().encode(Via::DATAGRAM).unwrap();
            assert!(bytes.len() <= 480);
            back.extend(f.records);
        }
        assert_eq!(back, recs);
        // A huge limit still caps the count.
        let many: Vec<_> = (0..300).map(|i| PosRecord::new(i, 0, 0, 0)).collect();
        let frames = PosExt::batch(0, many, 1 << 20).unwrap();
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].records.len(), 255);
        // Nothing in, nothing out; a record too big for the limit is refused.
        assert!(PosExt::batch(0, [], 480).unwrap().is_empty());
        assert_eq!(PosExt::batch(0, [full()], 280), Err(ExtError::Oversize));
        assert_eq!(PosExt::batch(0, [full()], 4), Err(ExtError::Oversize));
        assert!(PosExt::batch(0, [full()], 480).is_ok());
    }

    #[test]
    fn time_and_order_wrap() {
        let r = PosRecord::new(1, -3, 0, 0);
        assert_eq!(r.time(1), u32::MAX - 1);
        assert!(is_newer(1, u32::MAX));
        assert!(!is_newer(u32::MAX, 1));
        assert!(!is_newer(5, 5));
        assert!(!is_newer(0x8000_0000, 0));
    }

    #[test]
    fn decoding_never_panics_on_any_prefix_or_flip() {
        let body = PosExt {
            base_time: 9,
            records: alloc::vec![full(), PosRecord::new(1, 0, 0, 0)],
        }
        .encode()
        .unwrap();
        for n in 0..=body.len() {
            let _ = PosExt::decode(&body[..n]);
        }
        for i in 0..body.len() {
            for v in [0x00, 0xFF, 0x80, 0x7F] {
                let mut b = body.clone();
                b[i] = v;
                let _ = PosExt::decode(&b);
            }
        }
    }

    /// A mix of tails and sizes, so frames split at different points.
    fn varied(n: u16) -> Vec<PosRecord> {
        (0..n)
            .map(|i| {
                let mut r = PosRecord::new(i, -(i as i16), i32::from(i) * 300, -2_000);
                r.rotation = (i % 40) as u8;
                r.bounty = i * 7;
                match i % 5 {
                    0 => r.energy = Some(i),
                    1 => r.extra = Some([i as u8; 10]),
                    2 => r.weapon = Some(0x1234),
                    3 => r.ext = Some(alloc::vec![9; usize::from(i % 30)]),
                    _ => {}
                }
                if i % 3 == 0 {
                    r.latency = Some(i as u8);
                }
                r
            })
            .collect()
    }

    /// Written once and copied, records give exactly the frames that
    /// encoding each one gives, at any frame limit and in any order.
    #[test]
    fn encoded_records_give_the_same_frames() {
        let recs = varied(300);
        let mut store = EncodedRecords::default();
        for r in &recs {
            store.push(r).unwrap();
        }
        assert_eq!(store.len(), recs.len());
        // reversed, with repeats: a recipient's own order of shared updates
        let order: Vec<usize> = (0..recs.len()).rev().chain([5, 5, 0]).collect();
        for max_frame in [100, 200, 480, 1400, 70_000] {
            let mut a = PosExtWriter::new(max_frame).unwrap();
            let mut b = PosExtWriter::new(max_frame).unwrap();
            a.set_base_time(77);
            b.set_base_time(77);
            let (mut fa, mut fb) = (Vec::new(), Vec::new());
            a.write_all(order.iter().map(|&i| &recs[i]), |f| fa.push(f.to_vec()))
                .unwrap();
            b.write_all_encoded(&store, order.iter().copied(), |f| fb.push(f.to_vec()))
                .unwrap();
            assert!(fa.len() > 1 || max_frame == 70_000, "{max_frame}: splits");
            assert_eq!(fa, fb, "max_frame {max_frame}");
        }
    }

    #[test]
    fn encoded_records_refuse_what_push_refuses() {
        let mut store = EncodedRecords::default();
        let mut bad = PosRecord::new(1, 0, 0, 0);
        bad.rotation = MAX_ROTATION + 1;
        assert!(matches!(store.push(&bad), Err(ExtError::Malformed(_))));
        assert!(store.is_empty(), "nothing stored on error");
        let i = store.push(&PosRecord::new(2, 0, 0, 0)).unwrap();
        assert_eq!((i, store.get(i).len()), (0, RECORD_LEN));

        // a record too big for any frame of this limit
        let mut big = PosRecord::new(3, 0, 0, 0);
        big.extra = Some([0; 10]);
        let j = store.push(&big).unwrap();
        let mut w = PosExtWriter::new(HEADER_LEN + BODY_HEADER_LEN + RECORD_LEN).unwrap();
        let mut sent = 0;
        assert_eq!(
            w.write_all_encoded(&store, [i, j, i], |_| sent += 1),
            Err(ExtError::Oversize)
        );
        assert_eq!(sent, 1, "the frame before it was handed on");

        store.clear();
        assert!(store.is_empty());
    }
}
