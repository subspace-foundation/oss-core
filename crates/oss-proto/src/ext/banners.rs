//! Animated banners, `BANNER_SEQ` / `BANNER_SEQ_SET` (spec page `banners`,
//! 0.1.0).
//!
//! A player's banner can be a **sequence**: 1–16 frames of the classic 12×8
//! banner (96 palette indices each), each shown for the sequence's **hold**.
//! Frame 0 is the classic banner, so a client or a zone that knows nothing
//! of sequences is unchanged. A client granted
//! [`animated_banners`](super::cap::ANIMATED_BANNERS) receives players'
//! sequences in [`Message::BannerSeq`](super::Message::BannerSeq) frames and
//! sets its own with [`Message::BannerSeqSet`](super::Message::BannerSeqSet).
//!
//! The frame carries the bodies as bytes; this module reads and writes them.
//! A sequence of more than [`MAX_PART_FRAMES`] frames travels in several
//! form-1 parts: [`split`] makes them and an [`Assembler`] puts them back
//! together. [`frame_at`] says which frame shows at a moment.
//!
//! ```
//! use oss_proto::ext::banners::{split, Assembler, BannerSeq, Shown, FRAME_LEN};
//!
//! let frames = vec![[1u8; FRAME_LEN], [2; FRAME_LEN], [3; FRAME_LEN], [4; FRAME_LEN], [5; FRAME_LEN]];
//! let parts = split(7, 1, 12, &frames).unwrap();
//! assert_eq!(parts.len(), 2);
//! let mut asm = Assembler::default();
//! for p in &parts {
//!     let body = BannerSeq::Part(p.clone()).encode().unwrap();
//!     asm.push(&BannerSeq::decode(&body).unwrap()).unwrap();
//! }
//! assert_eq!(asm.shown(7), Some(&Shown::Frames { hold: 12, frames }));
//! ```

use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use core::fmt;

use super::Rd;

/// Bytes in one frame: 12 × 8 palette indices, row by row.
pub const FRAME_LEN: usize = 96;
/// The most frames a sequence has.
pub const MAX_FRAMES: u8 = 16;
/// The most frames one form-1 message carries.
pub const MAX_PART_FRAMES: u8 = 4;
/// The shortest hold, in 10 ms units: a banner changes at most ten times a
/// second. The longest is 255.
pub const MIN_HOLD: u8 = 10;
/// The pid of a form-3 (options) message, which is about the arena.
pub const OPTIONS_PID: u16 = 0xFFFF;

/// One frame: 96 palette indices.
pub type FrameBytes = [u8; FRAME_LEN];

/// Why a body was refused. Each means "drop this message".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BannerError {
    /// The body ended before a field.
    Truncated,
    /// `form` is not one this message defines.
    UnknownForm(u8),
    /// A field outside its values, or a form this message does not take.
    Malformed(&'static str),
}

impl BannerError {
    /// The error's name in the spec and its vectors.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Truncated => "truncated",
            Self::UnknownForm(_) => "unknown_form",
            Self::Malformed(_) => "malformed",
        }
    }
}

impl fmt::Display for BannerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated => f.write_str("banner message: truncated"),
            Self::UnknownForm(n) => write!(f, "banner message: unknown form {n}"),
            Self::Malformed(what) => write!(f, "banner message: malformed {what}"),
        }
    }
}

impl core::error::Error for BannerError {}

impl From<super::ExtError> for BannerError {
    fn from(_: super::ExtError) -> Self {
        // `Rd` only fails for a short body.
        Self::Truncated
    }
}

/// Part of a sequence (form 1): frames `first` to `first + frames.len() - 1`
/// of `count`, each shown for `hold`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    /// The player (`BANNER_SEQ` only; 0 in a `BANNER_SEQ_SET`).
    pub pid: u16,
    /// Changes with every change of the sequence; wraps at 255.
    pub version: u8,
    /// 10–255, in 10 ms units.
    pub hold: u8,
    /// Frames in the whole sequence, 1–16.
    pub count: u8,
    /// The first frame this part carries.
    pub first: u8,
    /// 1–4 frames.
    pub frames: Vec<FrameBytes>,
}

impl Part {
    fn check(&self) -> Result<(), BannerError> {
        let n = self.frames.len();
        if self.hold < MIN_HOLD {
            return Err(BannerError::Malformed("hold"));
        }
        if !(1..=MAX_FRAMES).contains(&self.count) {
            return Err(BannerError::Malformed("count"));
        }
        if !(1..=usize::from(MAX_PART_FRAMES)).contains(&n) {
            return Err(BannerError::Malformed("n"));
        }
        if usize::from(self.first) + n > usize::from(self.count) {
            return Err(BannerError::Malformed("first"));
        }
        Ok(())
    }
}

/// The arena's banner options (form 3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Options {
    /// The most frames a sequence may have here, 1–16.
    pub max_frames: u8,
    /// The zone sends sequences (flag bit 0).
    pub animated: bool,
    /// Banners in chat (bit 1).
    pub chat: bool,
    /// Banners after name tags (bit 2).
    pub over_ship: bool,
}

/// A `BANNER_SEQ` body (S2C).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BannerSeq {
    /// Form 0: the player shows their still banner.
    None {
        /// The player.
        pid: u16,
        /// Their sequence's version.
        version: u8,
    },
    /// Form 1: part of a sequence.
    Part(Part),
    /// Form 2: banner `banner_id` of the pack the recipient holds at
    /// `pack_idx`.
    Pack {
        /// The player.
        pid: u16,
        /// Their sequence's version.
        version: u8,
        /// The pack's index in this session.
        pack_idx: u8,
        /// 1–65535.
        banner_id: u16,
    },
    /// Form 3: the arena's options (pid `0xFFFF`, version 0).
    Options(Options),
}

/// A `BANNER_SEQ_SET` body (C2S): the player's own sequence, or `None` to
/// clear it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BannerSeqSet {
    /// Form 0: the player's own sequence is cleared.
    None {
        /// Chosen by the client.
        version: u8,
    },
    /// Form 1: part of the player's own sequence (`pid` is 0 and unused).
    Part(Part),
}

fn read_part(r: &mut Rd<'_>, pid: u16, version: u8) -> Result<Part, BannerError> {
    let hold = r.u8()?;
    let count = r.u8()?;
    let first = r.u8()?;
    let n = r.u8()?;
    // The fields are judged before the frames are read, so a part whose
    // fields are wrong is `malformed` however short it is.
    let mut part = Part {
        pid,
        version,
        hold,
        count,
        first,
        frames: alloc::vec![[0u8; FRAME_LEN]; usize::from(n)],
    };
    part.check()?;
    for f in &mut part.frames {
        f.copy_from_slice(r.bytes(FRAME_LEN)?);
    }
    Ok(part)
}

fn write_part(out: &mut Vec<u8>, p: &Part) -> Result<(), BannerError> {
    p.check()?;
    out.extend_from_slice(&[1, p.hold, p.count, p.first, p.frames.len() as u8]);
    for f in &p.frames {
        out.extend_from_slice(f);
    }
    Ok(())
}

impl BannerSeq {
    /// Reads a body. Bytes after the last field are ignored.
    pub fn decode(body: &[u8]) -> Result<Self, BannerError> {
        let mut r = Rd::new(body);
        let pid = r.u16()?;
        let version = r.u8()?;
        let form = r.u8()?;
        if form > 3 {
            return Err(BannerError::UnknownForm(form));
        }
        if (form == 3) != (pid == OPTIONS_PID) {
            return Err(BannerError::Malformed("pid"));
        }
        Ok(match form {
            0 => Self::None { pid, version },
            1 => Self::Part(read_part(&mut r, pid, version)?),
            2 => {
                let pack_idx = r.u8()?;
                let banner_id = r.u16()?;
                if banner_id == 0 {
                    return Err(BannerError::Malformed("banner_id"));
                }
                Self::Pack {
                    pid,
                    version,
                    pack_idx,
                    banner_id,
                }
            }
            _ => {
                if version != 0 {
                    return Err(BannerError::Malformed("version"));
                }
                let max_frames = r.u8()?;
                let flags = r.u8()?;
                if !(1..=MAX_FRAMES).contains(&max_frames) {
                    return Err(BannerError::Malformed("max_frames"));
                }
                Self::Options(Options {
                    max_frames,
                    animated: flags & 1 != 0,
                    chat: flags & 2 != 0,
                    over_ship: flags & 4 != 0,
                })
            }
        })
    }

    /// Writes the body. Refuses what [`BannerSeq::decode`] would refuse;
    /// reserved flag bits are written as 0.
    pub fn encode(&self) -> Result<Vec<u8>, BannerError> {
        let mut out = Vec::new();
        match self {
            Self::None { pid, version } => {
                if *pid == OPTIONS_PID {
                    return Err(BannerError::Malformed("pid"));
                }
                out.extend_from_slice(&pid.to_le_bytes());
                out.extend_from_slice(&[*version, 0]);
            }
            Self::Part(p) => {
                if p.pid == OPTIONS_PID {
                    return Err(BannerError::Malformed("pid"));
                }
                out.extend_from_slice(&p.pid.to_le_bytes());
                out.push(p.version);
                write_part(&mut out, p)?;
            }
            Self::Pack {
                pid,
                version,
                pack_idx,
                banner_id,
            } => {
                if *pid == OPTIONS_PID {
                    return Err(BannerError::Malformed("pid"));
                }
                if *banner_id == 0 {
                    return Err(BannerError::Malformed("banner_id"));
                }
                out.extend_from_slice(&pid.to_le_bytes());
                out.extend_from_slice(&[*version, 2, *pack_idx]);
                out.extend_from_slice(&banner_id.to_le_bytes());
            }
            Self::Options(o) => {
                if !(1..=MAX_FRAMES).contains(&o.max_frames) {
                    return Err(BannerError::Malformed("max_frames"));
                }
                let flags =
                    u8::from(o.animated) | u8::from(o.chat) << 1 | u8::from(o.over_ship) << 2;
                out.extend_from_slice(&OPTIONS_PID.to_le_bytes());
                out.extend_from_slice(&[0, 3, o.max_frames, flags]);
            }
        }
        Ok(out)
    }
}

impl BannerSeqSet {
    /// Reads a body. Forms 2 and 3 are `malformed` here.
    pub fn decode(body: &[u8]) -> Result<Self, BannerError> {
        let mut r = Rd::new(body);
        let version = r.u8()?;
        let form = r.u8()?;
        match form {
            0 => Ok(Self::None { version }),
            1 => Ok(Self::Part(read_part(&mut r, 0, version)?)),
            2 | 3 => Err(BannerError::Malformed("form")),
            _ => Err(BannerError::UnknownForm(form)),
        }
    }

    /// Writes the body.
    pub fn encode(&self) -> Result<Vec<u8>, BannerError> {
        let mut out = Vec::new();
        match self {
            Self::None { version } => out.extend_from_slice(&[*version, 0]),
            Self::Part(p) => {
                out.push(p.version);
                write_part(&mut out, p)?;
            }
        }
        Ok(out)
    }
}

/// The form-1 parts that carry `frames` as `pid`'s sequence `version`: at
/// most [`MAX_PART_FRAMES`] frames each, in order. The frame count and the
/// hold must be in range.
pub fn split(
    pid: u16,
    version: u8,
    hold: u8,
    frames: &[FrameBytes],
) -> Result<Vec<Part>, BannerError> {
    let count = u8::try_from(frames.len())
        .ok()
        .filter(|n| (1..=MAX_FRAMES).contains(n))
        .ok_or(BannerError::Malformed("count"))?;
    if hold < MIN_HOLD {
        return Err(BannerError::Malformed("hold"));
    }
    Ok(frames
        .chunks(usize::from(MAX_PART_FRAMES))
        .enumerate()
        .map(|(i, chunk)| Part {
            pid,
            version,
            hold,
            count,
            first: (i * usize::from(MAX_PART_FRAMES)) as u8,
            frames: chunk.to_vec(),
        })
        .collect())
}

/// The frame shown at `t_ms` on the client's own clock:
/// `floor(t / (hold × 10)) mod count`. `hold` and `count` out of range are
/// `malformed`.
pub fn frame_at(hold: u8, count: u8, t_ms: u64) -> Result<u8, BannerError> {
    if hold < MIN_HOLD {
        return Err(BannerError::Malformed("hold"));
    }
    if !(1..=MAX_FRAMES).contains(&count) {
        return Err(BannerError::Malformed("count"));
    }
    Ok(((t_ms / (u64::from(hold) * 10)) % u64::from(count)) as u8)
}

/// What a player shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shown {
    /// Their still banner.
    None,
    /// A sequence.
    Frames {
        /// 10–255, in 10 ms units.
        hold: u8,
        /// 1–16 frames.
        frames: Vec<FrameBytes>,
    },
    /// A pack's banner.
    Pack {
        /// The pack's index in this session.
        pack_idx: u8,
        /// The banner's id in the pack.
        banner_id: u16,
    },
}

#[derive(Debug, Clone, Default)]
struct Player {
    shown: Option<Shown>,
    /// version, hold, count and the frames so far.
    building: Option<(u8, u8, u8, Vec<Option<FrameBytes>>)>,
}

/// Puts `BANNER_SEQ` messages back together, for every player: what each
/// shows, at most one unfinished sequence each, and the arena's options.
/// A server uses one per player for `BANNER_SEQ_SET`.
#[derive(Debug, Clone, Default)]
pub struct Assembler {
    players: BTreeMap<u16, Player>,
    options: Option<Options>,
}

impl Assembler {
    /// Takes one decoded message. A part that disagrees with the unfinished
    /// sequence of the same version (another hold or count) is `malformed`
    /// and changes nothing.
    pub fn push(&mut self, m: &BannerSeq) -> Result<(), BannerError> {
        match m {
            BannerSeq::Options(o) => self.options = Some(*o),
            BannerSeq::None { pid, .. } => {
                let p = self.players.entry(*pid).or_default();
                p.shown = Some(Shown::None);
                p.building = None;
            }
            BannerSeq::Pack {
                pid,
                pack_idx,
                banner_id,
                ..
            } => {
                let p = self.players.entry(*pid).or_default();
                p.shown = Some(Shown::Pack {
                    pack_idx: *pack_idx,
                    banner_id: *banner_id,
                });
                p.building = None;
            }
            BannerSeq::Part(part) => {
                part.check()?;
                let p = self.players.entry(part.pid).or_default();
                match &p.building {
                    Some((v, hold, count, _)) if *v == part.version => {
                        if (*hold, *count) != (part.hold, part.count) {
                            return Err(BannerError::Malformed("part disagrees"));
                        }
                    }
                    _ => {
                        p.building = Some((
                            part.version,
                            part.hold,
                            part.count,
                            alloc::vec![None; usize::from(part.count)],
                        ));
                    }
                }
                let Some((_, hold, _, slots)) = p.building.as_mut() else {
                    unreachable!("set just above")
                };
                for (i, f) in part.frames.iter().enumerate() {
                    slots[usize::from(part.first) + i] = Some(*f);
                }
                if slots.iter().all(Option::is_some) {
                    let frames = slots.iter().map(|f| f.unwrap()).collect();
                    p.shown = Some(Shown::Frames {
                        hold: *hold,
                        frames,
                    });
                    p.building = None;
                }
            }
        }
        Ok(())
    }

    /// What `pid` shows, once a message has named them. A player named only
    /// by an unfinished sequence shows [`Shown::None`].
    pub fn shown(&self, pid: u16) -> Option<&Shown> {
        self.players
            .get(&pid)
            .map(|p| p.shown.as_ref().unwrap_or(&Shown::None))
    }

    /// Whether `pid` has an unfinished sequence.
    pub fn pending(&self, pid: u16) -> bool {
        self.players.get(&pid).is_some_and(|p| p.building.is_some())
    }

    /// Every player a message named, in pid order.
    pub fn pids(&self) -> impl Iterator<Item = u16> + '_ {
        self.players.keys().copied()
    }

    /// The last options received.
    pub fn options(&self) -> Option<Options> {
        self.options
    }

    /// Forgets `pid` (they left).
    pub fn remove(&mut self, pid: u16) {
        self.players.remove(&pid);
    }

    /// Forgets everything (a new arena).
    pub fn clear(&mut self) {
        self.players.clear();
        self.options = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frames(n: usize) -> Vec<FrameBytes> {
        (0..n).map(|i| [i as u8; FRAME_LEN]).collect()
    }

    #[test]
    fn every_form_round_trips() {
        let msgs = [
            BannerSeq::None { pid: 3, version: 9 },
            BannerSeq::Part(Part {
                pid: 300,
                version: 1,
                hold: 255,
                count: 16,
                first: 12,
                frames: frames(4),
            }),
            BannerSeq::Pack {
                pid: 5,
                version: 4,
                pack_idx: 2,
                banner_id: 65535,
            },
            BannerSeq::Options(Options {
                max_frames: 16,
                animated: true,
                chat: false,
                over_ship: true,
            }),
        ];
        for m in msgs {
            assert_eq!(BannerSeq::decode(&m.encode().unwrap()).unwrap(), m);
        }
        for m in [
            BannerSeqSet::None { version: 2 },
            BannerSeqSet::Part(Part {
                pid: 0,
                version: 7,
                hold: 10,
                count: 1,
                first: 0,
                frames: frames(1),
            }),
        ] {
            assert_eq!(BannerSeqSet::decode(&m.encode().unwrap()).unwrap(), m);
        }
    }

    #[test]
    fn a_part_is_at_most_392_bytes() {
        let p = BannerSeq::Part(Part {
            pid: 1,
            version: 1,
            hold: 10,
            count: 4,
            first: 0,
            frames: frames(4),
        });
        assert_eq!(p.encode().unwrap().len(), 392);
    }

    #[test]
    fn split_and_assemble_agree_for_every_length() {
        for n in 1..=16 {
            let f = frames(n);
            let parts = split(9, 3, 20, &f).unwrap();
            assert_eq!(parts.len(), n.div_ceil(4));
            let mut asm = Assembler::default();
            for p in parts.iter().rev() {
                asm.push(&BannerSeq::Part(p.clone())).unwrap();
            }
            assert_eq!(
                asm.shown(9),
                Some(&Shown::Frames {
                    hold: 20,
                    frames: f.clone()
                })
            );
            assert!(!asm.pending(9));
        }
        assert!(split(1, 1, 20, &frames(0)).is_err());
        assert!(split(1, 1, 20, &frames(17)).is_err());
        assert!(split(1, 1, 9, &frames(1)).is_err());
    }

    #[test]
    fn no_truncation_panics() {
        let body = BannerSeq::Part(Part {
            pid: 1,
            version: 1,
            hold: 10,
            count: 4,
            first: 0,
            frames: frames(4),
        })
        .encode()
        .unwrap();
        for cut in 0..body.len() {
            assert!(BannerSeq::decode(&body[..cut]).is_err());
            let _ = BannerSeqSet::decode(&body[..cut]);
        }
    }

    #[test]
    fn frame_at_counts_holds() {
        assert_eq!(frame_at(12, 8, 959), Ok(7));
        assert_eq!(frame_at(12, 8, 960), Ok(0));
        assert_eq!(
            frame_at(255, 16, u64::MAX),
            Ok(((u64::MAX / 2550) % 16) as u8)
        );
        assert!(frame_at(9, 8, 0).is_err());
        assert!(frame_at(12, 0, 0).is_err());
    }
}
