//! `CUE` (S2C, `0x21`, pack-cues 0.1.0): the zone asks the client to play,
//! loop or stop one sound or music track from a pack's own `sounds/`. It
//! travels on that pack's `pack_idx`, only after `pack_cues` was granted.
//! How a client plays it (the pack's sound and music limits, the player's
//! levels, a name the pack lacks) is the client's; this is the message.

use alloc::string::String;
use alloc::vec::Vec;

use super::{ExtError, Rd};

/// What a [`Cue`] does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CueOp {
    /// Play it once.
    Play,
    /// Play it again and again.
    Loop,
    /// Stop it.
    Stop,
}

/// Which of a pack's audio a [`Cue`] names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CueKind {
    /// One of the pack's sounds, keyed by its name.
    Sound,
    /// The pack's music track (a pack has one).
    Music,
}

/// The longest cue name, in bytes.
pub const CUE_NAME_MAX: usize = 64;

/// Whether `name` is a cue name: 1–[`CUE_NAME_MAX`] bytes of `a`–`z`,
/// `0`–`9`, `_` and `-`, or empty for a music `stop` only.
pub fn cue_name_ok(name: &[u8], op: CueOp, kind: CueKind) -> bool {
    if name.is_empty() {
        return op == CueOp::Stop && kind == CueKind::Music;
    }
    name.len() <= CUE_NAME_MAX
        && name
            .iter()
            .all(|&c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_' || c == b'-')
}

/// `CUE` (S2C, `0x21`): play, loop or stop `sounds/<name>` of the pack on
/// whose `pack_idx` it comes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cue {
    /// Wire version, currently zero.
    pub version: u8,
    /// Play, loop or stop.
    pub op: CueOp,
    /// A sound or the music track.
    pub kind: CueKind,
    /// The sound's path in the pack's `sounds/`, without `sounds/` and its
    /// extension: see [`cue_name_ok`].
    pub name: String,
}

impl Cue {
    /// Reads a `CUE` body (the bytes after the extension header), as a
    /// frame's decoding does: bytes after the name are ignored.
    pub fn decode(body: &[u8]) -> Result<Self, ExtError> {
        Self::read(&mut Rd::new(body))
    }

    /// Writes this cue's body, refusing what [`Cue::decode`] would refuse.
    pub fn encode(&self) -> Result<Vec<u8>, ExtError> {
        let mut out = Vec::new();
        self.write(&mut out)?;
        Ok(out)
    }

    pub(super) fn check(&self) -> Result<(), ExtError> {
        if self.version != 0 {
            return Err(ExtError::Malformed("version"));
        }
        if !cue_name_ok(self.name.as_bytes(), self.op, self.kind) {
            return Err(ExtError::Malformed("name"));
        }
        Ok(())
    }

    /// Reads a body, each field checked as it is read, so a bad value is
    /// `malformed` even in a body too short for the rest.
    pub(super) fn read(r: &mut Rd<'_>) -> Result<Self, ExtError> {
        let version = r.u8()?;
        if version != 0 {
            return Err(ExtError::Malformed("version"));
        }
        let op = match r.u8()? {
            0 => CueOp::Play,
            1 => CueOp::Loop,
            2 => CueOp::Stop,
            _ => return Err(ExtError::Malformed("op")),
        };
        let kind = match r.u8()? {
            0 => CueKind::Sound,
            1 => CueKind::Music,
            _ => return Err(ExtError::Malformed("kind")),
        };
        let len = usize::from(r.u8()?);
        if len > CUE_NAME_MAX {
            return Err(ExtError::Malformed("name_len"));
        }
        let raw = r.bytes(len)?;
        if !cue_name_ok(raw, op, kind) {
            return Err(ExtError::Malformed("name"));
        }
        // Checked as ASCII above.
        let name = raw.iter().map(|&c| char::from(c)).collect();
        Ok(Self {
            version,
            op,
            kind,
            name,
        })
    }

    pub(super) fn write(&self, out: &mut Vec<u8>) -> Result<(), ExtError> {
        self.check()?;
        out.push(self.version);
        out.push(match self.op {
            CueOp::Play => 0,
            CueOp::Loop => 1,
            CueOp::Stop => 2,
        });
        out.push(match self.kind {
            CueKind::Sound => 0,
            CueKind::Music => 1,
        });
        // At most CUE_NAME_MAX, checked above.
        out.push(self.name.len() as u8);
        out.extend_from_slice(self.name.as_bytes());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ext::{CONTROL, Frame, Message, Via};
    use alloc::vec;

    fn cue(op: CueOp, kind: CueKind, name: &str) -> Frame {
        Frame {
            pack_idx: 3,
            long: false,
            message: Message::Cue(Cue {
                version: 0,
                op,
                kind,
                name: name.into(),
            }),
        }
    }

    #[test]
    fn every_op_and_kind_round_trips() {
        for op in [CueOp::Play, CueOp::Loop, CueOp::Stop] {
            for kind in [CueKind::Sound, CueKind::Music] {
                let f = cue(op, kind, "vesper-1");
                let bytes = f.encode(Via::DATAGRAM).unwrap();
                assert_eq!(Frame::decode(&bytes, Via::DATAGRAM).unwrap(), f);
            }
        }
    }

    #[test]
    fn the_pages_example_body() {
        // loop the music track "vesper-1", on pack_idx 3
        let bytes = cue(CueOp::Loop, CueKind::Music, "vesper-1")
            .encode(Via::DATAGRAM)
            .unwrap();
        let body = [
            0x00, 0x01, 0x01, 0x08, b'v', b'e', b's', b'p', b'e', b'r', b'-', b'1',
        ];
        assert_eq!(&bytes[..6], &[0x40, 0x01, 0x21, 0x00, 0x03, 0x00]);
        assert_eq!(&bytes[6..8], &(body.len() as u16).to_le_bytes());
        assert_eq!(&bytes[8..], &body);
    }

    #[test]
    fn names_are_checked() {
        let max = "a".repeat(CUE_NAME_MAX);
        let over = "a".repeat(CUE_NAME_MAX + 1);
        for (op, kind, name, ok) in [
            (CueOp::Play, CueKind::Sound, max.as_str(), true),
            (CueOp::Play, CueKind::Sound, "a_b-9", true),
            (CueOp::Stop, CueKind::Music, "", true),
            (CueOp::Stop, CueKind::Sound, "", false),
            (CueOp::Play, CueKind::Music, "", false),
            (CueOp::Loop, CueKind::Music, "", false),
            (CueOp::Play, CueKind::Sound, over.as_str(), false),
            (CueOp::Play, CueKind::Sound, "Vesper", false),
            (CueOp::Play, CueKind::Sound, "music/one", false),
            (CueOp::Play, CueKind::Sound, "one.ogg", false),
        ] {
            let got = cue(op, kind, name).encode(Via::DATAGRAM);
            assert_eq!(got.is_ok(), ok, "{op:?} {kind:?} {name:?}");
            if !ok {
                assert_eq!(got, Err(ExtError::Malformed("name")));
            }
        }
    }

    /// A frame around `body` on pack_idx 3.
    fn framed(body: &[u8]) -> Vec<u8> {
        let mut b = vec![0x40, 0x01, 0x21, 0x00, 0x03, 0x00];
        b.extend_from_slice(&(body.len() as u16).to_le_bytes());
        b.extend_from_slice(body);
        b
    }

    #[test]
    fn bad_bodies_are_malformed_or_truncated() {
        for (body, want) in [
            (
                &[0x01, 0x00, 0x00, 0x01, b'a'][..],
                ExtError::Malformed("version"),
            ),
            (
                &[0x00, 0x03, 0x00, 0x01, b'a'][..],
                ExtError::Malformed("op"),
            ),
            (
                &[0x00, 0x00, 0x02, 0x01, b'a'][..],
                ExtError::Malformed("kind"),
            ),
            (&[0x00, 0x00, 0x00, 65][..], ExtError::Malformed("name_len")),
            (
                &[0x00, 0x00, 0x00, 0x01, b'A'][..],
                ExtError::Malformed("name"),
            ),
            (&[0x00, 0x00, 0x00, 0x00][..], ExtError::Malformed("name")),
            // a bad op is malformed even in a body too short for the rest
            (&[0x00, 0x09][..], ExtError::Malformed("op")),
            (&[0x00, 0x00, 0x00][..], ExtError::Truncated),
            (&[0x00, 0x00, 0x00, 0x03, b'a'][..], ExtError::Truncated),
        ] {
            assert_eq!(
                Frame::decode(&framed(body), Via::DATAGRAM),
                Err(want),
                "{body:?}"
            );
        }
        // bytes after the name are ignored
        let f = Frame::decode(&framed(&[0x00, 0x02, 0x01, 0x00, 0xEE]), Via::DATAGRAM).unwrap();
        assert_eq!(f, cue(CueOp::Stop, CueKind::Music, ""));
    }

    #[test]
    fn a_cue_travels_on_a_packs_index_never_on_control() {
        let mut f = cue(CueOp::Play, CueKind::Sound, "chime");
        f.pack_idx = CONTROL;
        assert_eq!(f.encode(Via::DATAGRAM), Err(ExtError::BadPackIdx));
        let mut bytes = framed(&[0x00, 0x00, 0x00, 0x01, b'a']);
        bytes[4..6].copy_from_slice(&CONTROL.to_le_bytes());
        assert_eq!(
            Frame::decode(&bytes, Via::DATAGRAM),
            Err(ExtError::BadPackIdx)
        );
    }
}
