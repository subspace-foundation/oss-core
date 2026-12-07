//! Bots `DATA` payloads (spec page `bots`, 0.1.0 draft).
//!
//! These bytes travel inside [`Message::Data`](super::Message::Data) on the
//! Bots pack's `pack_idx`. The pack asks for the arena's bots
//! ([`BotsMessage::ListReq`]) and, for a player the server lets manage them,
//! adds and removes bots ([`BotsMessage::AddReq`], [`BotsMessage::RemoveReq`],
//! [`BotsMessage::RemoveAllReq`]). The server, which alone decides who may,
//! answers with [`BotsMessage::List`] and [`BotsMessage::Result`]. A server
//! never acts on a `LIST` or `RESULT` received from a client.
//!
//! ```
//! use oss_proto::ext::bots::{Behaviour, BotsMessage};
//!
//! let add = BotsMessage::AddReq { ship: 3, behaviour: Behaviour::Roam, team: 1, name: "Sparrow".into() };
//! let bytes = add.encode().unwrap();
//! assert_eq!(bytes[..6], [0x02, 0x03, 0x02, 0x01, 0x00, 0x07]);
//! assert_eq!(BotsMessage::decode(&bytes).unwrap(), add);
//! ```

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

/// Bots message type bytes.
pub mod kind {
    /// Client asks for the arena's bots.
    pub const LIST_REQ: u8 = 0x01;
    /// Client asks for a bot.
    pub const ADD_REQ: u8 = 0x02;
    /// Client asks for a bot to go.
    pub const REMOVE_REQ: u8 = 0x03;
    /// Client asks for every bot in the arena to go.
    pub const REMOVE_ALL_REQ: u8 = 0x04;
    /// Server sends the arena's bots.
    pub const LIST: u8 = 0x10;
    /// Server answers a request.
    pub const RESULT: u8 = 0x11;
}

/// `RESULT` codes.
pub mod code {
    /// Done.
    pub const DONE: u8 = 0;
    /// The player may not manage bots in this arena.
    pub const NOT_ALLOWED: u8 = 1;
    /// Too many requests in a row.
    pub const TOO_FAST: u8 = 2;
    /// The arena or the zone has as many bots as it takes.
    pub const FULL: u8 = 3;
    /// The name breaks the name rules.
    pub const BAD_NAME: u8 = 4;
    /// A player or a bot already has the name.
    pub const NAME_TAKEN: u8 = 5;
    /// No bot of that name in this arena.
    pub const NO_SUCH_BOT: u8 = 6;
    /// The server cannot start bots now.
    pub const UNAVAILABLE: u8 = 7;
}

/// The most bots one arena takes, and so the most entries in a `LIST`.
pub const MAX_BOTS: usize = 16;
/// The longest bot name.
pub const MAX_NAME: usize = 20;
/// The highest team (frequency) a bot may be put on.
pub const MAX_TEAM: u16 = 9999;

/// Why a payload or a name was refused, by the spec's error names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BotsError {
    /// The payload ended before the message's last field.
    Truncated,
    /// The first byte is not a bots message type. Ignore it.
    UnknownMsg(u8),
    /// A field outside its allowed values.
    Malformed(&'static str),
    /// A `LIST` with more than [`MAX_BOTS`] entries.
    TooMany,
    /// A name that breaks the name rules ([`check_name`]).
    BadName,
}

impl BotsError {
    /// The error's name in the spec and its conformance vectors.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Truncated => "truncated",
            Self::UnknownMsg(_) => "unknown_msg",
            Self::Malformed(_) => "malformed",
            Self::TooMany => "too_many",
            Self::BadName => "bad_name",
        }
    }
}

impl fmt::Display for BotsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated => f.write_str("payload ends early"),
            Self::UnknownMsg(t) => write!(f, "unknown bots message 0x{t:02x}"),
            Self::Malformed(field) => write!(f, "{field} out of range"),
            Self::TooMany => write!(f, "more than {MAX_BOTS} bots in a list"),
            Self::BadName => f.write_str("not a bot name"),
        }
    }
}

/// What a bot does in the arena.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Behaviour {
    /// Stays in its ship where it entered, and does not fire (1).
    Idle,
    /// Flies about the arena and fires (2).
    Roam,
}

impl Behaviour {
    /// The byte on the wire.
    pub fn byte(self) -> u8 {
        match self {
            Self::Idle => 1,
            Self::Roam => 2,
        }
    }

    /// From the byte on the wire.
    pub fn from_byte(b: u8) -> Option<Self> {
        match b {
            1 => Some(Self::Idle),
            2 => Some(Self::Roam),
            _ => None,
        }
    }

    /// The spec's name: `"idle"` or `"roam"`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Roam => "roam",
        }
    }

    /// From the spec's name.
    pub fn from_name(s: &str) -> Option<Self> {
        match s {
            "idle" => Some(Self::Idle),
            "roam" => Some(Self::Roam),
            _ => None,
        }
    }
}

/// Where a bot is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum State {
    /// Started, not in the arena yet (1).
    Joining,
    /// In the arena (2).
    Playing,
    /// On its way out (3).
    Leaving,
}

impl State {
    /// The byte on the wire.
    pub fn byte(self) -> u8 {
        match self {
            Self::Joining => 1,
            Self::Playing => 2,
            Self::Leaving => 3,
        }
    }

    /// From the byte on the wire.
    pub fn from_byte(b: u8) -> Option<Self> {
        match b {
            1 => Some(Self::Joining),
            2 => Some(Self::Playing),
            3 => Some(Self::Leaving),
            _ => None,
        }
    }

    /// The spec's name.
    pub fn name(self) -> &'static str {
        match self {
            Self::Joining => "joining",
            Self::Playing => "playing",
            Self::Leaving => "leaving",
        }
    }

    /// From the spec's name.
    pub fn from_name(s: &str) -> Option<Self> {
        match s {
            "joining" => Some(Self::Joining),
            "playing" => Some(Self::Playing),
            "leaving" => Some(Self::Leaving),
            _ => None,
        }
    }
}

/// One bot in a `LIST`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotEntry {
    /// Where it is.
    pub state: State,
    /// 1 (Warbird) to 8 (Shark).
    pub ship: u8,
    /// What it does.
    pub behaviour: Behaviour,
    /// Its team, 0–[`MAX_TEAM`].
    pub team: u16,
    /// Its name, 1–[`MAX_NAME`] printable ASCII characters.
    pub name: String,
}

/// A Bots payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BotsMessage {
    /// `LIST_REQ` (C2S, `0x01`).
    ListReq,
    /// `ADD_REQ` (C2S, `0x02`).
    AddReq {
        /// 1–8.
        ship: u8,
        /// What it should do.
        behaviour: Behaviour,
        /// 0–[`MAX_TEAM`].
        team: u16,
        /// 0–[`MAX_NAME`] printable ASCII characters; empty asks the server
        /// to choose.
        name: String,
    },
    /// `REMOVE_REQ` (C2S, `0x03`).
    RemoveReq {
        /// The bot, 1–[`MAX_NAME`] printable ASCII characters.
        name: String,
    },
    /// `REMOVE_ALL_REQ` (C2S, `0x04`).
    RemoveAllReq,
    /// `LIST` (S2C, `0x10`).
    List {
        /// The receiver may add and remove bots here.
        manage: bool,
        /// The most bots the arena takes now, 0–[`MAX_BOTS`].
        max: u8,
        /// The bots, in the order they were added; at most [`MAX_BOTS`].
        bots: Vec<BotEntry>,
    },
    /// `RESULT` (S2C, `0x11`).
    Result {
        /// The type byte of the request answered, [`kind::LIST_REQ`] to
        /// [`kind::REMOVE_ALL_REQ`].
        request: u8,
        /// A [`code`] value, or another value reported as is.
        code: u8,
        /// For [`code::TOO_FAST`], the seconds until the player may ask
        /// again.
        seconds: Option<u16>,
    },
}

struct Rd<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> Rd<'a> {
    fn u8(&mut self) -> Result<u8, BotsError> {
        let v = *self.b.get(self.at).ok_or(BotsError::Truncated)?;
        self.at += 1;
        Ok(v)
    }

    fn u16(&mut self) -> Result<u16, BotsError> {
        Ok(u16::from(self.u8()?) | u16::from(self.u8()?) << 8)
    }

    fn bytes(&mut self, n: usize) -> Result<&'a [u8], BotsError> {
        let end = self.at.checked_add(n).ok_or(BotsError::Truncated)?;
        let v = self.b.get(self.at..end).ok_or(BotsError::Truncated)?;
        self.at = end;
        Ok(v)
    }

    fn left(&self) -> usize {
        self.b.len().saturating_sub(self.at)
    }

    /// A length byte and a name of `min`–[`MAX_NAME`] printable ASCII bytes.
    fn name(&mut self, min: usize) -> Result<String, BotsError> {
        let n = usize::from(self.u8()?);
        if n < min || n > MAX_NAME {
            return Err(BotsError::Malformed("name length"));
        }
        let raw = self.bytes(n)?;
        if !raw.iter().all(|&c| (0x20..=0x7e).contains(&c)) {
            return Err(BotsError::Malformed("name"));
        }
        Ok(raw.iter().map(|&c| char::from(c)).collect())
    }
}

fn ship(v: u8) -> Result<u8, BotsError> {
    if (1..=8).contains(&v) {
        Ok(v)
    } else {
        Err(BotsError::Malformed("ship"))
    }
}

fn team(v: u16) -> Result<u16, BotsError> {
    if v <= MAX_TEAM {
        Ok(v)
    } else {
        Err(BotsError::Malformed("team"))
    }
}

fn behaviour(v: u8) -> Result<Behaviour, BotsError> {
    Behaviour::from_byte(v).ok_or(BotsError::Malformed("behaviour"))
}

fn request(v: u8) -> Result<u8, BotsError> {
    if (kind::LIST_REQ..=kind::REMOVE_ALL_REQ).contains(&v) {
        Ok(v)
    } else {
        Err(BotsError::Malformed("request"))
    }
}

fn put_name(out: &mut Vec<u8>, name: &str, min: usize) -> Result<(), BotsError> {
    let b = name.as_bytes();
    if b.len() < min || b.len() > MAX_NAME {
        return Err(BotsError::Malformed("name length"));
    }
    if !b.iter().all(|&c| (0x20..=0x7e).contains(&c)) {
        return Err(BotsError::Malformed("name"));
    }
    out.push(b.len() as u8);
    out.extend_from_slice(b);
    Ok(())
}

impl BotsMessage {
    /// Decodes a `DATA` payload. Bytes after a message's last field are
    /// ignored.
    pub fn decode(payload: &[u8]) -> Result<Self, BotsError> {
        let mut r = Rd { b: payload, at: 0 };
        match r.u8()? {
            kind::LIST_REQ => Ok(Self::ListReq),
            kind::ADD_REQ => {
                let ship = ship(r.u8()?)?;
                let behaviour = behaviour(r.u8()?)?;
                let team = team(r.u16()?)?;
                let name = r.name(0)?;
                Ok(Self::AddReq {
                    ship,
                    behaviour,
                    team,
                    name,
                })
            }
            kind::REMOVE_REQ => Ok(Self::RemoveReq { name: r.name(1)? }),
            kind::REMOVE_ALL_REQ => Ok(Self::RemoveAllReq),
            kind::LIST => {
                let manage = r.u8()? & 1 != 0;
                let max = r.u8()?;
                if usize::from(max) > MAX_BOTS {
                    return Err(BotsError::Malformed("max"));
                }
                let count = usize::from(r.u8()?);
                if count > MAX_BOTS {
                    return Err(BotsError::TooMany);
                }
                let mut bots = Vec::with_capacity(count);
                for _ in 0..count {
                    let state = State::from_byte(r.u8()?).ok_or(BotsError::Malformed("state"))?;
                    let ship = ship(r.u8()?)?;
                    let behaviour = behaviour(r.u8()?)?;
                    let team = team(r.u16()?)?;
                    let name = r.name(1)?;
                    bots.push(BotEntry {
                        state,
                        ship,
                        behaviour,
                        team,
                        name,
                    });
                }
                Ok(Self::List { manage, max, bots })
            }
            kind::RESULT => {
                let request = request(r.u8()?)?;
                let code = r.u8()?;
                let seconds = if r.left() >= 2 { Some(r.u16()?) } else { None };
                Ok(Self::Result {
                    request,
                    code,
                    seconds,
                })
            }
            t => Err(BotsError::UnknownMsg(t)),
        }
    }

    /// Encodes the payload. Refuses what [`decode`](Self::decode) would call
    /// `malformed` or `too_many`.
    pub fn encode(&self) -> Result<Vec<u8>, BotsError> {
        let mut out = Vec::new();
        match self {
            Self::ListReq => out.push(kind::LIST_REQ),
            Self::AddReq {
                ship: s,
                behaviour,
                team: t,
                name,
            } => {
                out.extend_from_slice(&[kind::ADD_REQ, ship(*s)?, behaviour.byte()]);
                out.extend_from_slice(&team(*t)?.to_le_bytes());
                put_name(&mut out, name, 0)?;
            }
            Self::RemoveReq { name } => {
                out.push(kind::REMOVE_REQ);
                put_name(&mut out, name, 1)?;
            }
            Self::RemoveAllReq => out.push(kind::REMOVE_ALL_REQ),
            Self::List { manage, max, bots } => {
                if usize::from(*max) > MAX_BOTS {
                    return Err(BotsError::Malformed("max"));
                }
                if bots.len() > MAX_BOTS {
                    return Err(BotsError::TooMany);
                }
                out.extend_from_slice(&[kind::LIST, u8::from(*manage), *max, bots.len() as u8]);
                for b in bots {
                    out.extend_from_slice(&[b.state.byte(), ship(b.ship)?, b.behaviour.byte()]);
                    out.extend_from_slice(&team(b.team)?.to_le_bytes());
                    put_name(&mut out, &b.name, 1)?;
                }
            }
            Self::Result {
                request: q,
                code,
                seconds,
            } => {
                out.extend_from_slice(&[kind::RESULT, request(*q)?, *code]);
                if let Some(s) = seconds {
                    out.extend_from_slice(&s.to_le_bytes());
                }
            }
        }
        Ok(out)
    }
}

/// Checks a bot name against the spec's name rules: 1–[`MAX_NAME`]
/// characters, letters, digits, space, `_`, `-` and `.`; a letter or digit
/// first; no space at the end and no two in a row.
pub fn check_name(name: &str) -> Result<(), BotsError> {
    let b = name.as_bytes();
    let ok = !b.is_empty()
        && b.len() <= MAX_NAME
        && b[0].is_ascii_alphanumeric()
        && b.last() != Some(&b' ')
        && !name.contains("  ")
        && b.iter()
            .all(|&c| c.is_ascii_alphanumeric() || matches!(c, b' ' | b'_' | b'-' | b'.'));
    if ok { Ok(()) } else { Err(BotsError::BadName) }
}

/// Whether two bot names are the same name (ASCII case is ignored).
pub fn same_name(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}
