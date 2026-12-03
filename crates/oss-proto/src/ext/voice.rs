//! Voice Menu `DATA` payloads (spec page `voice-menu`, 0.1.0 draft).
//!
//! These bytes travel inside [`Message::Data`](super::Message::Data) on the
//! Voice Menu pack's `pack_idx`. The client asks with [`VoiceMessage::PlayReq`];
//! the server, which alone judges the clip id and the rate, broadcasts
//! [`VoiceMessage::Play`] to everyone in the arena holding the pack, or may
//! answer the requester with [`VoiceMessage::Nack`]. A server never relays a
//! `PLAY` received from a client.
//!
//! ```
//! use oss_proto::ext::voice::VoiceMessage;
//!
//! let play = VoiceMessage::Play { clip_id: 2, pid: 0x0102 };
//! assert_eq!(play.encode().unwrap(), [0x02, 0x02, 0x02, 0x01]);
//! assert_eq!(VoiceMessage::decode(&[0x01, 0x02]).unwrap(), VoiceMessage::PlayReq { clip_id: 2 });
//! ```

use alloc::vec::Vec;

use super::{ExtError, Rd};

/// Voice message type bytes.
pub mod kind {
    /// Client asks for a clip.
    pub const PLAY_REQ: u8 = 0x01;
    /// Server tells clients to play a clip.
    pub const PLAY: u8 = 0x02;
    /// Server refuses a request.
    pub const NACK: u8 = 0x03;
}

/// `NACK` reason: the clip id is not one the server serves.
pub const NACK_INVALID_CLIP: u8 = 1;
/// `NACK` reason: requests are coming too fast.
pub const NACK_TOO_FAST: u8 = 2;

/// A Voice Menu payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoiceMessage {
    /// `PLAY_REQ` (C2S, `0x01`).
    PlayReq {
        /// Clip 1–N.
        clip_id: u8,
    },
    /// `PLAY` (S2C, `0x02`).
    Play {
        /// Clip 1–N.
        clip_id: u8,
        /// The player who asked.
        pid: u16,
    },
    /// `NACK` (S2C, `0x03`).
    Nack {
        /// [`NACK_INVALID_CLIP`], [`NACK_TOO_FAST`], or another non-zero value
        /// reported as is.
        reason: u8,
    },
}

fn nonzero(v: u8, field: &'static str) -> Result<u8, ExtError> {
    if v == 0 {
        Err(ExtError::Malformed(field))
    } else {
        Ok(v)
    }
}

impl VoiceMessage {
    /// Decodes a `DATA` payload. Bytes after a message's last field are
    /// ignored. Errors are [`ExtError::Truncated`], [`ExtError::UnknownMsg`]
    /// (ignore it) and [`ExtError::Malformed`] (a zero clip id or reason).
    pub fn decode(payload: &[u8]) -> Result<Self, ExtError> {
        let mut r = Rd::new(payload);
        match r.u8()? {
            kind::PLAY_REQ => Ok(Self::PlayReq {
                clip_id: nonzero(r.u8()?, "clip_id")?,
            }),
            kind::PLAY => {
                let clip_id = nonzero(r.u8()?, "clip_id")?;
                Ok(Self::Play {
                    clip_id,
                    pid: r.u16()?,
                })
            }
            kind::NACK => Ok(Self::Nack {
                reason: nonzero(r.u8()?, "reason")?,
            }),
            other => Err(ExtError::UnknownMsg(other)),
        }
    }

    /// Encodes the payload, refusing a zero clip id or reason.
    pub fn encode(&self) -> Result<Vec<u8>, ExtError> {
        Ok(match *self {
            Self::PlayReq { clip_id } => {
                alloc::vec![kind::PLAY_REQ, nonzero(clip_id, "clip_id")?]
            }
            Self::Play { clip_id, pid } => {
                let [lo, hi] = pid.to_le_bytes();
                alloc::vec![kind::PLAY, nonzero(clip_id, "clip_id")?, lo, hi]
            }
            Self::Nack { reason } => alloc::vec![kind::NACK, nonzero(reason, "reason")?],
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips() {
        for m in [
            VoiceMessage::PlayReq { clip_id: 1 },
            VoiceMessage::Play {
                clip_id: 255,
                pid: 0xBEEF,
            },
            VoiceMessage::Nack {
                reason: NACK_TOO_FAST,
            },
        ] {
            assert_eq!(VoiceMessage::decode(&m.encode().unwrap()).unwrap(), m);
        }
    }

    #[test]
    fn zero_clip_is_refused_both_ways() {
        assert_eq!(
            VoiceMessage::PlayReq { clip_id: 0 }.encode(),
            Err(ExtError::Malformed("clip_id"))
        );
        assert_eq!(
            VoiceMessage::decode(&[kind::PLAY, 0, 1, 0]),
            Err(ExtError::Malformed("clip_id"))
        );
    }
}
