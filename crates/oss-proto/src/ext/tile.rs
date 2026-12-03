//! The live tile overlay, `TILE_LAYER` (spec page `tile-layer`, 0.1.0 draft).
//!
//! A server module changes an arena's overlay at run time, and the server sends
//! each change to every client granted `tile_layer` as the body of extension
//! `msg` [`TILE_LAYER`](super::msg::TILE_LAYER), a control message sent
//! reliably. The frame itself carries the body opaquely
//! ([`Message::TileLayer`]); [`TileLayer::decode`] reads it.
//!
//! The overlay has one cell per map tile position. A cell holds 0 (no
//! overlay: the map tile applies), a wall tile `1`–`160`, or the safe-zone
//! tile `171`. The *effective* tile of a position is its overlay value when
//! that is not 0, and otherwise the map tile ([`Overlay::effective`]). The
//! downloaded map and its checksum never change.
//!
//! A message is applied whole or not at all: [`TileLayer::decode`] checks the
//! whole body before anything is applied, so a body with any fault changes
//! nothing ([`Overlay::apply_body`]). See `docs/protocol/tile-layer.md`.
//!
//! ```
//! use oss_proto::ext::tile::{Overlay, TileChange, TileLayer};
//!
//! // The spec page's worked example: wall tile 5 at (512, 300), clear (513, 300).
//! let msg = TileLayer::Set(vec![
//!     TileChange { x: 512, y: 300, tile: 5 },
//!     TileChange { x: 513, y: 300, tile: 0 },
//! ]);
//! let body = msg.encode().unwrap();
//! assert_eq!(body, [0x01, 0x02, 0x00, 0x00, 0x02, 0x2c, 0x01, 0x05, 0x01, 0x02, 0x2c, 0x01, 0x00]);
//!
//! let mut overlay = Overlay::new();
//! overlay.apply_body(&body).unwrap();
//! assert_eq!(overlay.effective(512, 300, 0), 5);
//! assert_eq!(overlay.effective(513, 300, 3), 3, "a clear cell shows the map tile");
//! assert_eq!(overlay.cells(), 1);
//! ```

use alloc::vec;
use alloc::vec::Vec;

use super::{ExtError, Frame, HEADER_LEN, Message, Rd};

/// Map width and height in tiles; coordinates run from 0 to `MAP_SIZE - 1`.
pub const MAP_SIZE: u16 = 1024;
/// Highest wall tile value.
pub const MAX_WALL: u8 = 160;
/// The safe-zone tile.
pub const SAFE_TILE: u8 = 171;
/// Size of a `SET` body before its changes: `kind` and `count`.
pub const SET_HEADER_LEN: usize = 3;
/// Size of one `SET` change.
pub const CHANGE_LEN: usize = 5;
/// Size of a `FILL` body.
pub const FILL_LEN: usize = 10;
/// Most changes in one `SET`.
pub const MAX_CHANGES: usize = u16::MAX as usize;

const CELLS: usize = MAP_SIZE as usize * MAP_SIZE as usize;

/// `kind` values.
pub mod kind {
    /// Set individual cells.
    pub const SET: u8 = 1;
    /// Set every cell of a rectangle.
    pub const FILL: u8 = 2;
    /// Clear the whole overlay.
    pub const RESET: u8 = 3;
}

/// True for a value an overlay cell may hold: 0, a wall `1`–`160`, or the
/// safe-zone tile `171`.
pub fn is_tile(v: u8) -> bool {
    v <= MAX_WALL || v == SAFE_TILE
}

/// One cell change of a `SET`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TileChange {
    /// Column, 0–1023.
    pub x: u16,
    /// Row, 0–1023.
    pub y: u16,
    /// The new value; 0 clears the cell.
    pub tile: u8,
}

/// A `TILE_LAYER` message body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TileLayer {
    /// `SET`: 1–65535 changes, applied in order.
    Set(Vec<TileChange>),
    /// `FILL`: every cell of a rectangle inside the map gets `tile`.
    Fill {
        /// Left column.
        x: u16,
        /// Top row.
        y: u16,
        /// Width in tiles, 1–1024.
        w: u16,
        /// Height in tiles, 1–1024.
        h: u16,
        /// The value.
        tile: u8,
    },
    /// `RESET`: every cell becomes 0.
    Reset,
}

fn coord(v: u16, field: &'static str) -> Result<u16, ExtError> {
    if v < MAP_SIZE {
        Ok(v)
    } else {
        Err(ExtError::Malformed(field))
    }
}

fn tile(v: u8) -> Result<u8, ExtError> {
    if is_tile(v) {
        Ok(v)
    } else {
        Err(ExtError::Malformed("tile"))
    }
}

fn check_fill(x: u16, y: u16, w: u16, h: u16, t: u8) -> Result<(), ExtError> {
    coord(x, "x")?;
    coord(y, "y")?;
    if w == 0 || w > MAP_SIZE {
        return Err(ExtError::Malformed("w"));
    }
    if h == 0 || h > MAP_SIZE {
        return Err(ExtError::Malformed("h"));
    }
    if x + w > MAP_SIZE {
        return Err(ExtError::Malformed("fill leaves the map"));
    }
    if y + h > MAP_SIZE {
        return Err(ExtError::Malformed("fill leaves the map"));
    }
    tile(t)?;
    Ok(())
}

impl TileLayer {
    /// Decodes a message body. Bytes after the last field are ignored.
    ///
    /// Errors: [`ExtError::Truncated`] when the body ends early (for a `SET`,
    /// checked against `count` before any change is read),
    /// [`ExtError::UnknownKind`], and [`ExtError::Malformed`] for a field out
    /// of range. Any error refuses the whole message. Never allocates more than
    /// the body's bytes can hold.
    pub fn decode(body: &[u8]) -> Result<Self, ExtError> {
        let mut r = Rd::new(body);
        match r.u8()? {
            kind::SET => {
                let count = r.u16()? as usize;
                if count == 0 {
                    return Err(ExtError::Malformed("count"));
                }
                let raw = r.bytes(count * CHANGE_LEN)?;
                let mut changes = Vec::with_capacity(count);
                for c in raw.as_chunks::<CHANGE_LEN>().0 {
                    changes.push(TileChange {
                        x: coord(u16::from_le_bytes([c[0], c[1]]), "x")?,
                        y: coord(u16::from_le_bytes([c[2], c[3]]), "y")?,
                        tile: tile(c[4])?,
                    });
                }
                Ok(Self::Set(changes))
            }
            kind::FILL => {
                let (x, y, w, h, t) = (r.u16()?, r.u16()?, r.u16()?, r.u16()?, r.u8()?);
                check_fill(x, y, w, h, t)?;
                Ok(Self::Fill {
                    x,
                    y,
                    w,
                    h,
                    tile: t,
                })
            }
            kind::RESET => Ok(Self::Reset),
            other => Err(ExtError::UnknownKind(other)),
        }
    }

    /// Encodes the body. Refuses ([`ExtError::Malformed`]) what
    /// [`decode`](Self::decode) would refuse: an empty `SET` or one over
    /// 65535 changes, a coordinate, size or tile value out of range, or a
    /// `FILL` that leaves the map.
    pub fn encode(&self) -> Result<Vec<u8>, ExtError> {
        match self {
            Self::Set(changes) => {
                if changes.is_empty() || changes.len() > MAX_CHANGES {
                    return Err(ExtError::Malformed("count"));
                }
                let mut out = Vec::with_capacity(SET_HEADER_LEN + changes.len() * CHANGE_LEN);
                out.push(kind::SET);
                out.extend_from_slice(&(changes.len() as u16).to_le_bytes());
                for c in changes {
                    out.extend_from_slice(&coord(c.x, "x")?.to_le_bytes());
                    out.extend_from_slice(&coord(c.y, "y")?.to_le_bytes());
                    out.push(tile(c.tile)?);
                }
                Ok(out)
            }
            &Self::Fill { x, y, w, h, tile } => {
                check_fill(x, y, w, h, tile)?;
                let mut out = Vec::with_capacity(FILL_LEN);
                out.push(kind::FILL);
                for v in [x, y, w, h] {
                    out.extend_from_slice(&v.to_le_bytes());
                }
                out.push(tile);
                Ok(out)
            }
            Self::Reset => Ok(vec![kind::RESET]),
        }
    }

    /// The message as a control frame, ready for [`Frame::encode`].
    pub fn frame(&self) -> Result<Frame, ExtError> {
        Ok(Frame::control(Message::TileLayer(self.encode()?)))
    }

    /// Most `SET` changes whose frame, header included, fits `max_frame`
    /// bytes: 93 at the default frame limit. Never more than 65535, and 0 when
    /// not even one fits.
    pub fn changes_per_frame(max_frame: usize) -> usize {
        (max_frame.saturating_sub(HEADER_LEN + SET_HEADER_LEN) / CHANGE_LEN).min(MAX_CHANGES)
    }

    /// Splits `changes` in order into `SET` messages whose frames each fit
    /// `max_frame`. Order is kept, so applying the messages in turn gives the
    /// same overlay as applying `changes` one by one. Empty when `changes`
    /// is empty, or when not even one change fits.
    pub fn sets(changes: &[TileChange], max_frame: usize) -> Vec<TileLayer> {
        match Self::changes_per_frame(max_frame) {
            0 => Vec::new(),
            per => changes
                .chunks(per)
                .map(|c| TileLayer::Set(c.to_vec()))
                .collect(),
        }
    }
}

/// An arena's overlay: one cell per map tile position, all 0 at first.
///
/// Storage is one byte per cell (1 MiB, the size of the map's own tile grid),
/// allocated on the first non-zero value, so an arena or client without an
/// overlay costs nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Overlay {
    cells: Vec<u8>,
    set: usize,
}

impl Overlay {
    /// An empty overlay.
    pub fn new() -> Self {
        Self::default()
    }

    /// The overlay value at a position; 0 outside the map.
    pub fn get(&self, x: u16, y: u16) -> u8 {
        if x >= MAP_SIZE || y >= MAP_SIZE || self.cells.is_empty() {
            return 0;
        }
        self.cells[y as usize * MAP_SIZE as usize + x as usize]
    }

    /// The effective tile at a position whose map tile is `map_tile`: the
    /// overlay value when it is not 0, and otherwise the map tile.
    pub fn effective(&self, x: u16, y: u16, map_tile: u8) -> u8 {
        match self.get(x, y) {
            0 => map_tile,
            t => t,
        }
    }

    /// Number of non-zero cells.
    pub fn cells(&self) -> usize {
        self.set
    }

    /// True when no cell is set.
    pub fn is_empty(&self) -> bool {
        self.set == 0
    }

    /// Clears every cell, as `RESET` does, and frees the storage.
    pub fn clear(&mut self) {
        self.cells = Vec::new();
        self.set = 0;
    }

    fn put(&mut self, i: usize, v: u8) {
        if self.cells.is_empty() {
            if v == 0 {
                return;
            }
            self.cells = vec![0; CELLS];
        }
        let old = core::mem::replace(&mut self.cells[i], v);
        match (old != 0, v != 0) {
            (false, true) => self.set += 1,
            (true, false) => self.set -= 1,
            _ => {}
        }
    }

    /// Applies a decoded message. Every message [`TileLayer::decode`] returns
    /// applies in full; values out of range (only possible in a message built
    /// by hand) are refused before any cell changes.
    pub fn apply(&mut self, msg: &TileLayer) -> Result<(), ExtError> {
        match msg {
            TileLayer::Set(changes) => {
                for c in changes {
                    coord(c.x, "x")?;
                    coord(c.y, "y")?;
                    tile(c.tile)?;
                }
                for c in changes {
                    self.put(c.y as usize * MAP_SIZE as usize + c.x as usize, c.tile);
                }
            }
            &TileLayer::Fill { x, y, w, h, tile } => {
                check_fill(x, y, w, h, tile)?;
                if tile == 0 && self.cells.is_empty() {
                    return Ok(());
                }
                for row in y..y + h {
                    let start = row as usize * MAP_SIZE as usize + x as usize;
                    for i in start..start + w as usize {
                        self.put(i, tile);
                    }
                }
            }
            TileLayer::Reset => self.clear(),
        }
        Ok(())
    }

    /// Decodes and applies a message body, whole or not at all: a body
    /// [`TileLayer::decode`] refuses changes nothing.
    pub fn apply_body(&mut self, body: &[u8]) -> Result<(), ExtError> {
        self.apply(&TileLayer::decode(body)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ext::{DEFAULT_FRAME_LIMIT, Via};

    fn set(x: u16, y: u16, tile: u8) -> TileChange {
        TileChange { x, y, tile }
    }

    #[test]
    fn tile_values() {
        let ok: Vec<u8> = (0..=255).filter(|&v| is_tile(v)).collect();
        assert_eq!(ok.len(), 162);
        assert_eq!(ok[160], 160);
        assert_eq!(ok[161], 171);
    }

    #[test]
    fn round_trips() {
        for msg in [
            TileLayer::Set(vec![set(0, 0, 1), set(1023, 1023, 171), set(5, 6, 0)]),
            TileLayer::Fill {
                x: 0,
                y: 0,
                w: 1024,
                h: 1024,
                tile: 160,
            },
            TileLayer::Reset,
        ] {
            let body = msg.encode().unwrap();
            assert_eq!(TileLayer::decode(&body).unwrap(), msg);
            let frame = msg.frame().unwrap();
            let bytes = frame.encode(Via::DATAGRAM).unwrap();
            let Message::TileLayer(back) = Frame::decode(&bytes, Via::DATAGRAM).unwrap().message
            else {
                panic!("not a TILE_LAYER frame");
            };
            assert_eq!(back, body);
        }
    }

    #[test]
    fn every_truncation_is_refused() {
        let body = TileLayer::Set(vec![set(1, 2, 3), set(4, 5, 6)])
            .encode()
            .unwrap();
        for n in 0..body.len() {
            assert_eq!(
                TileLayer::decode(&body[..n]),
                Err(ExtError::Truncated),
                "{n}"
            );
        }
        let body = TileLayer::Fill {
            x: 1,
            y: 2,
            w: 3,
            h: 4,
            tile: 5,
        }
        .encode()
        .unwrap();
        for n in 0..body.len() {
            assert_eq!(
                TileLayer::decode(&body[..n]),
                Err(ExtError::Truncated),
                "{n}"
            );
        }
    }

    #[test]
    fn a_lying_count_allocates_nothing_large() {
        // count 65535 with one change present: refused before allocating.
        assert_eq!(
            TileLayer::decode(&[1, 0xff, 0xff, 0, 0, 0, 0, 1]),
            Err(ExtError::Truncated)
        );
    }

    #[test]
    fn sets_fit_the_frame_limit() {
        assert_eq!(TileLayer::changes_per_frame(DEFAULT_FRAME_LIMIT), 93);
        assert_eq!(TileLayer::changes_per_frame(HEADER_LEN + SET_HEADER_LEN), 0);
        assert_eq!(TileLayer::changes_per_frame(usize::MAX), MAX_CHANGES);
        let changes: Vec<_> = (0..200).map(|i| set(i, 7, 1)).collect();
        let msgs = TileLayer::sets(&changes, DEFAULT_FRAME_LIMIT);
        assert_eq!(msgs.len(), 3);
        let mut joined = Vec::new();
        for m in &msgs {
            let bytes = m.frame().unwrap().encode(Via::DATAGRAM).unwrap();
            assert!(bytes.len() <= DEFAULT_FRAME_LIMIT);
            let TileLayer::Set(c) = m else { panic!() };
            joined.extend_from_slice(c);
        }
        assert_eq!(joined, changes);
        assert!(TileLayer::sets(&[], DEFAULT_FRAME_LIMIT).is_empty());
    }

    #[test]
    fn overlay_counts_cells_and_frees_on_reset() {
        let mut o = Overlay::new();
        o.apply(&TileLayer::Fill {
            x: 0,
            y: 0,
            w: 0x400,
            h: 0x400,
            tile: 0,
        })
        .unwrap();
        assert!(o.is_empty());
        assert!(
            o.cells.is_empty(),
            "clearing an empty overlay allocates nothing"
        );
        o.apply(&TileLayer::Fill {
            x: 10,
            y: 10,
            w: 10,
            h: 10,
            tile: 1,
        })
        .unwrap();
        o.apply(&TileLayer::Set(vec![
            set(10, 10, 2),
            set(10, 11, 0),
            set(0, 0, 3),
        ]))
        .unwrap();
        assert_eq!(o.cells(), 100);
        assert_eq!(o.get(10, 10), 2);
        assert_eq!(o.get(2000, 0), 0);
        o.apply(&TileLayer::Reset).unwrap();
        assert!(o.is_empty());
        assert!(o.cells.is_empty());
    }

    #[test]
    fn a_hand_built_bad_message_changes_nothing() {
        let mut o = Overlay::new();
        o.apply(&TileLayer::Set(vec![set(1, 1, 1)])).unwrap();
        let before = o.clone();
        assert!(
            o.apply(&TileLayer::Set(vec![set(2, 2, 2), set(3, 3, 200)]))
                .is_err()
        );
        assert_eq!(o, before);
        assert!(o.apply_body(&[1, 2, 0, 2, 0, 2, 0, 2, 3, 0, 3, 0]).is_err());
        assert_eq!(o, before);
    }
}
