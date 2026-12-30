//! Bots `DATA` payloads (spec page `bots`, 0.5.0 draft).
//!
//! These bytes travel inside [`Message::Data`](super::Message::Data) on the
//! Bots pack's `pack_idx`. The pack asks for the arena's bots
//! ([`BotsMessage::ListReq`]) and, for a player the server lets manage them,
//! adds bots ([`BotsMessage::AddReq`]), changes their team and priority
//! ([`BotsMessage::SetReq`]), sets how many players a team fields
//! ([`BotsMessage::MatchReq`]), and removes bots ([`BotsMessage::RemoveReq`],
//! [`BotsMessage::RemoveAllReq`]). The server, which alone decides who may,
//! answers with [`BotsMessage::List`] and [`BotsMessage::Result`]. A server
//! never acts on a `LIST` or `RESULT` received from a client.
//!
//! [`who_plays`] places an arena's bots so they make room for pilots,
//! [`room`] applies the limits to one `ADD_REQ`, and [`fill`] fills an arena's
//! teams up to their match sizes with the zone's own fill bots (0.5.0).
//!
//! 0.2.0 is not compatible with 0.1.0 on the wire: `ADD_REQ` and `LIST`
//! entries carry a priority, and `LIST` ends with the match sizes. The pack
//! and the server move together.
//!
//! 0.3.0 adds a bot's [`Skill`] and 0.4.0 its [`Senses`], each an optional
//! field at the end of `ADD_REQ`, `SET_REQ` and `LIST` (and in `LIST` two
//! bits of `flags`, [`ArenaSenses`]), so 0.2.0, 0.3.0 and 0.4.0 read each
//! other: a field a message doesn't have decodes as `None`, and one a reader
//! doesn't know is ignored.
//!
//! 0.5.0 adds [filling teams](fill): `LIST`'s `flags` bit 3 (`fill_teams`)
//! and an optional byte after `machine`, how many of the last bots are fill
//! bots ([`BotEntry::fill`]). It reads 0.4.0 both ways too, and a 0.4.0 reader
//! ignores the bit and the byte. [`room_with_fill`] leaves fill bots out of
//! the limits, as they give way to bots players add.
//!
//! ```
//! use oss_proto::ext::bots::{Behaviour, BotsMessage, Skill};
//!
//! let add = BotsMessage::AddReq {
//!     ship: 3,
//!     behaviour: Behaviour::Roam,
//!     team: 1,
//!     priority: 5,
//!     name: "Sparrow".into(),
//!     route: None,
//!     region: None,
//!     skill: Some(Skill::Hard),
//!     senses: None,
//! };
//! let bytes = add.encode().unwrap();
//! assert_eq!(bytes[..7], [0x02, 0x03, 0x02, 0x01, 0x00, 0x05, 0x07]);
//! assert_eq!(bytes.last(), Some(&0x03));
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
    /// Client sets a bot's team and priority.
    pub const SET_REQ: u8 = 0x05;
    /// Client sets or removes a team's match size.
    pub const MATCH_REQ: u8 = 0x06;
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
    /// The arena's map has no region of that name.
    pub const NO_SUCH_REGION: u8 = 8;
    /// The arena already has [`MAX_MATCHES`](super::MAX_MATCHES) teams with a
    /// match size.
    pub const TOO_MANY_MATCHES: u8 = 9;
    /// The team is the server's spectator frequency.
    pub const BAD_TEAM: u8 = 10;
    /// The player has added as many bots as one player may.
    pub const YOUR_LIMIT: u8 = 11;
}

/// The most bots one arena takes, and so the most entries in a `LIST`.
pub const MAX_BOTS: usize = 16;
/// The longest bot name.
pub const MAX_NAME: usize = 20;
/// The highest team (frequency) a bot may be put on.
pub const MAX_TEAM: u16 = 9999;
/// The highest priority; the lowest is 1.
pub const MAX_PRIORITY: u8 = 9;
/// The most players a match size lets a team field.
pub const MAX_MATCH_SIZE: u8 = 16;
/// The most teams with a match size in one arena, and so in a `LIST`.
pub const MAX_MATCHES: usize = 8;
/// The most waypoints in a patrol route.
pub const MAX_WAYPOINTS: usize = 16;
/// The highest waypoint tile coordinate.
pub const MAX_TILE: u16 = 1023;
/// The longest region name.
pub const MAX_REGION: usize = 32;

/// Why a payload or a name was refused, by the spec's error names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BotsError {
    /// The payload ended before the message's last field.
    Truncated,
    /// The first byte is not a bots message type. Ignore it.
    UnknownMsg(u8),
    /// A field outside its allowed values.
    Malformed(&'static str),
    /// A `LIST` with more than [`MAX_BOTS`] entries or more than
    /// [`MAX_MATCHES`] match sizes.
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
            Self::TooMany => write!(
                f,
                "more than {MAX_BOTS} bots or {MAX_MATCHES} match sizes in a list"
            ),
            Self::BadName => f.write_str("not a bot name"),
        }
    }
}

/// What a bot does in the arena.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Behaviour {
    /// Stays in its ship where it entered, and does not fire (1).
    Idle,
    /// Flies about the arena and fires at enemies it meets (2).
    Roam,
    /// Flies at the nearest enemy and fires at it; roams when there is none
    /// (3).
    Chase,
    /// Flies its route of waypoints round and round, firing at enemies on the
    /// way (4). An `ADD_REQ` for it carries the route.
    Patrol,
    /// Stays in its map region and fights enemies inside it (5). An
    /// `ADD_REQ` for it carries the region.
    Guard,
}

impl Behaviour {
    /// The byte on the wire.
    pub fn byte(self) -> u8 {
        match self {
            Self::Idle => 1,
            Self::Roam => 2,
            Self::Chase => 3,
            Self::Patrol => 4,
            Self::Guard => 5,
        }
    }

    /// From the byte on the wire.
    pub fn from_byte(b: u8) -> Option<Self> {
        match b {
            1 => Some(Self::Idle),
            2 => Some(Self::Roam),
            3 => Some(Self::Chase),
            4 => Some(Self::Patrol),
            5 => Some(Self::Guard),
            _ => None,
        }
    }

    /// The spec's name: `"idle"`, `"roam"`, `"chase"`, `"patrol"` or
    /// `"guard"`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Roam => "roam",
            Self::Chase => "chase",
            Self::Patrol => "patrol",
            Self::Guard => "guard",
        }
    }

    /// From the spec's name.
    pub fn from_name(s: &str) -> Option<Self> {
        match s {
            "idle" => Some(Self::Idle),
            "roam" => Some(Self::Roam),
            "chase" => Some(Self::Chase),
            "patrol" => Some(Self::Patrol),
            "guard" => Some(Self::Guard),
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
    /// Stepping aside: spectating, still in the arena (3).
    Leaving,
    /// Kept, out of the arena until its team has room (4).
    Waiting,
}

impl State {
    /// The byte on the wire.
    pub fn byte(self) -> u8 {
        match self {
            Self::Joining => 1,
            Self::Playing => 2,
            Self::Leaving => 3,
            Self::Waiting => 4,
        }
    }

    /// From the byte on the wire.
    pub fn from_byte(b: u8) -> Option<Self> {
        match b {
            1 => Some(Self::Joining),
            2 => Some(Self::Playing),
            3 => Some(Self::Leaving),
            4 => Some(Self::Waiting),
            _ => None,
        }
    }

    /// The spec's name.
    pub fn name(self) -> &'static str {
        match self {
            Self::Joining => "joining",
            Self::Playing => "playing",
            Self::Leaving => "leaving",
            Self::Waiting => "waiting",
        }
    }

    /// From the spec's name.
    pub fn from_name(s: &str) -> Option<Self> {
        match s {
            "joining" => Some(Self::Joining),
            "playing" => Some(Self::Playing),
            "leaving" => Some(Self::Leaving),
            "waiting" => Some(Self::Waiting),
            _ => None,
        }
    }
}

/// One bot in a `LIST`.
///
/// ```
/// use oss_proto::ext::bots::{
///     ArenaSenses, Behaviour, BotEntry, BotsMessage, Senses, Skill, State,
/// };
///
/// let bot = |name: &str, fill| BotEntry {
///     state: State::Playing,
///     ship: 1,
///     behaviour: Behaviour::Roam,
///     team: 1,
///     priority: 5,
///     name: name.into(),
///     skill: Some(Skill::Default),
///     senses: Some(Senses::Human),
///     fill: Some(fill),
/// };
/// let list = BotsMessage::List {
///     manage: true,
///     max: 8,
///     senses: ArenaSenses::default(),
///     fill_teams: true,
///     bots: vec![bot("Sparrow", false), bot("Bot1", true)],
///     matches: vec![],
/// };
/// let bytes = list.encode().unwrap();
/// assert_eq!(bytes[1], 0x09); // manage, fill_teams
/// assert_eq!(bytes.last(), Some(&1)); // the last entry is a fill bot
/// assert_eq!(BotsMessage::decode(&bytes).unwrap(), list);
/// ```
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
    /// 1–[`MAX_PRIORITY`]; higher plays first.
    pub priority: u8,
    /// Its name, 1–[`MAX_NAME`] printable ASCII characters.
    pub name: String,
    /// Its skill (0.3.0), when the `LIST` has the skills. In one `LIST`
    /// every bot has it or none does.
    pub skill: Option<Skill>,
    /// The senses it has now (0.4.0), [`Senses::Human`] or
    /// [`Senses::Machine`], when the `LIST` has them; only with `skill`.
    pub senses: Option<Senses>,
    /// Whether it is one of the zone's fill bots (0.5.0), when the `LIST`
    /// has the `fill` byte; only with `senses`. In one `LIST` every bot has
    /// it or none does, and the fill bots come last.
    pub fill: Option<bool>,
}

/// One team's match size in a `LIST`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MatchSize {
    /// The team, 0–[`MAX_TEAM`].
    pub team: u16,
    /// How many players it fields, pilots and bots together, 1–[`MAX_MATCH_SIZE`].
    pub size: u8,
}

/// How well a bot plays (0.3.0).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Skill {
    /// The arena's own level, which the server sets (0).
    Default,
    /// 1.
    Easy,
    /// 2.
    Normal,
    /// 3.
    Hard,
    /// 4.
    Expert,
}

impl Skill {
    /// The byte on the wire.
    pub fn byte(self) -> u8 {
        self as u8
    }

    /// From the byte on the wire; more than 4 is none.
    pub fn from_byte(b: u8) -> Option<Self> {
        Some(match b {
            0 => Self::Default,
            1 => Self::Easy,
            2 => Self::Normal,
            3 => Self::Hard,
            4 => Self::Expert,
            _ => return None,
        })
    }

    /// The spec's name: `"default"`, `"easy"`, `"normal"`, `"hard"` or
    /// `"expert"`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Easy => "easy",
            Self::Normal => "normal",
            Self::Hard => "hard",
            Self::Expert => "expert",
        }
    }

    /// From the spec's name.
    pub fn from_name(s: &str) -> Option<Self> {
        (0..=4).filter_map(Self::from_byte).find(|k| k.name() == s)
    }
}

/// How fast and how far a bot takes in the arena (0.4.0).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Senses {
    /// The arena's own, which the server sets (0). Only in requests: a
    /// `LIST` shows the senses a bot has.
    Default,
    /// A player's senses (1).
    Human,
    /// The bot at its fastest (2).
    Machine,
}

impl Senses {
    /// The byte on the wire.
    pub fn byte(self) -> u8 {
        self as u8
    }

    /// From the byte on the wire; more than 2 is none.
    pub fn from_byte(b: u8) -> Option<Self> {
        Some(match b {
            0 => Self::Default,
            1 => Self::Human,
            2 => Self::Machine,
            _ => return None,
        })
    }

    /// The spec's name: `"default"`, `"human"` or `"machine"`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Human => "human",
            Self::Machine => "machine",
        }
    }

    /// From the spec's name.
    pub fn from_name(s: &str) -> Option<Self> {
        (0..=2).filter_map(Self::from_byte).find(|k| k.name() == s)
    }
}

/// An arena's senses in a `LIST`'s `flags` (0.4.0).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ArenaSenses {
    /// The senses of a bot without its own: [`Senses::Human`] or
    /// [`Senses::Machine`].
    pub default: Senses,
    /// The arena allows [`Senses::Machine`].
    pub machine: bool,
}

impl Default for ArenaSenses {
    /// What a `LIST` without the bits says: human, machine allowed.
    fn default() -> Self {
        Self {
            default: Senses::Human,
            machine: true,
        }
    }
}

/// A waypoint: a tile, each coordinate 0–[`MAX_TILE`].
pub type Waypoint = (u16, u16);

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
        /// 1–[`MAX_PRIORITY`].
        priority: u8,
        /// 0–[`MAX_NAME`] printable ASCII characters; empty asks the server
        /// to choose.
        name: String,
        /// For [`Behaviour::Patrol`] only, and then required: 1–[`MAX_WAYPOINTS`]
        /// waypoints, in the order flown.
        route: Option<Vec<Waypoint>>,
        /// For [`Behaviour::Guard`] only, and then required: the map region,
        /// 1–[`MAX_REGION`] printable ASCII characters.
        region: Option<String>,
        /// Its skill (0.3.0); `None` and [`Skill::Default`] both ask for
        /// the arena's.
        skill: Option<Skill>,
        /// Its senses (0.4.0); `None` and [`Senses::Default`] both ask for
        /// the arena's. Only with `skill`.
        senses: Option<Senses>,
    },
    /// `REMOVE_REQ` (C2S, `0x03`).
    RemoveReq {
        /// The bot, 1–[`MAX_NAME`] printable ASCII characters.
        name: String,
    },
    /// `REMOVE_ALL_REQ` (C2S, `0x04`).
    RemoveAllReq,
    /// `SET_REQ` (C2S, `0x05`): a bot's new team and priority.
    SetReq {
        /// The bot, 1–[`MAX_NAME`] printable ASCII characters.
        name: String,
        /// 0–[`MAX_TEAM`].
        team: u16,
        /// 1–[`MAX_PRIORITY`].
        priority: u8,
        /// Its new skill (0.3.0); `None` leaves it, [`Skill::Default`] puts
        /// it back on the arena's.
        skill: Option<Skill>,
        /// Its new senses (0.4.0); `None` leaves them, [`Senses::Default`]
        /// puts them back on the arena's. Only with `skill`.
        senses: Option<Senses>,
    },
    /// `MATCH_REQ` (C2S, `0x06`): sets or removes one team's match size.
    MatchReq {
        /// 0–[`MAX_TEAM`].
        team: u16,
        /// 1–[`MAX_MATCH_SIZE`], or 0 to remove the team's match size.
        size: u8,
    },
    /// `LIST` (S2C, `0x10`).
    List {
        /// The receiver may add and remove bots here.
        manage: bool,
        /// The most bots the arena takes now, 0–[`MAX_BOTS`].
        max: u8,
        /// The arena's default senses and whether it allows machine ones
        /// (0.4.0, `flags` bits 1 and 2).
        senses: ArenaSenses,
        /// The arena fills its teams with fill bots (0.5.0, `flags` bit 3).
        fill_teams: bool,
        /// The bots, in the order they were added, the zone's fill bots
        /// last; at most [`MAX_BOTS`].
        bots: Vec<BotEntry>,
        /// The arena's match sizes, in increasing order of team, each team
        /// once; at most [`MAX_MATCHES`].
        matches: Vec<MatchSize>,
    },
    /// `RESULT` (S2C, `0x11`).
    Result {
        /// The type byte of the request answered, [`kind::LIST_REQ`] to
        /// [`kind::MATCH_REQ`].
        request: u8,
        /// A [`code`] value, or another value reported as is.
        code: u8,
        /// The seconds until the player may ask again. A server writes it only
        /// with [`code::TOO_FAST`]; decoding reads it whatever the code.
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
        self.text(min, MAX_NAME, "name")
    }

    /// A length byte and `min`–`max` printable ASCII bytes.
    fn text(&mut self, min: usize, max: usize, what: &'static str) -> Result<String, BotsError> {
        let n = usize::from(self.u8()?);
        if n < min || n > max {
            return Err(BotsError::Malformed(what));
        }
        let raw = self.bytes(n)?;
        if !raw.iter().all(|&c| (0x20..=0x7e).contains(&c)) {
            return Err(BotsError::Malformed(what));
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

fn priority(v: u8) -> Result<u8, BotsError> {
    if (1..=MAX_PRIORITY).contains(&v) {
        Ok(v)
    } else {
        Err(BotsError::Malformed("priority"))
    }
}

fn tile(v: u16) -> Result<u16, BotsError> {
    if v <= MAX_TILE {
        Ok(v)
    } else {
        Err(BotsError::Malformed("waypoint"))
    }
}

fn behaviour(v: u8) -> Result<Behaviour, BotsError> {
    Behaviour::from_byte(v).ok_or(BotsError::Malformed("behaviour"))
}

fn request(v: u8) -> Result<u8, BotsError> {
    if (kind::LIST_REQ..=kind::MATCH_REQ).contains(&v) {
        Ok(v)
    } else {
        Err(BotsError::Malformed("request"))
    }
}

fn put_name(out: &mut Vec<u8>, name: &str, min: usize) -> Result<(), BotsError> {
    put_text(out, name, min, MAX_NAME, "name")
}

fn put_text(
    out: &mut Vec<u8>,
    text: &str,
    min: usize,
    max: usize,
    what: &'static str,
) -> Result<(), BotsError> {
    let b = text.as_bytes();
    if b.len() < min || b.len() > max || !b.iter().all(|&c| (0x20..=0x7e).contains(&c)) {
        return Err(BotsError::Malformed(what));
    }
    out.push(b.len() as u8);
    out.extend_from_slice(b);
    Ok(())
}

fn skill(v: u8) -> Result<Skill, BotsError> {
    Skill::from_byte(v).ok_or(BotsError::Malformed("skill"))
}

fn senses(v: u8) -> Result<Senses, BotsError> {
    Senses::from_byte(v).ok_or(BotsError::Malformed("senses"))
}

/// A request's optional skill and senses bytes.
fn read_play(r: &mut Rd<'_>) -> Result<(Option<Skill>, Option<Senses>), BotsError> {
    let k = if r.left() > 0 {
        Some(skill(r.u8()?)?)
    } else {
        None
    };
    let s = if k.is_some() && r.left() > 0 {
        Some(senses(r.u8()?)?)
    } else {
        None
    };
    Ok((k, s))
}

/// Writes a request's optional skill and senses; senses need a skill.
fn put_play(out: &mut Vec<u8>, k: Option<Skill>, s: Option<Senses>) -> Result<(), BotsError> {
    match (k, s) {
        (None, None) => {}
        (Some(k), None) => out.push(k.byte()),
        (Some(k), Some(s)) => out.extend_from_slice(&[k.byte(), s.byte()]),
        (None, Some(_)) => return Err(BotsError::Malformed("senses")),
    }
    Ok(())
}

fn match_size(v: u8) -> Result<u8, BotsError> {
    if (1..=MAX_MATCH_SIZE).contains(&v) {
        Ok(v)
    } else {
        Err(BotsError::Malformed("size"))
    }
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
                let priority = priority(r.u8()?)?;
                let name = r.name(0)?;
                let (mut route, mut region) = (None, None);
                match behaviour {
                    Behaviour::Patrol => {
                        let n = usize::from(r.u8()?);
                        if n == 0 || n > MAX_WAYPOINTS {
                            return Err(BotsError::Malformed("waypoint count"));
                        }
                        let mut points = Vec::with_capacity(n);
                        for _ in 0..n {
                            let x = tile(r.u16()?)?;
                            let y = tile(r.u16()?)?;
                            points.push((x, y));
                        }
                        route = Some(points);
                    }
                    Behaviour::Guard => region = Some(r.text(1, MAX_REGION, "region")?),
                    _ => {}
                }
                let (skill, senses) = read_play(&mut r)?;
                Ok(Self::AddReq {
                    ship,
                    behaviour,
                    team,
                    priority,
                    name,
                    route,
                    region,
                    skill,
                    senses,
                })
            }
            kind::REMOVE_REQ => Ok(Self::RemoveReq { name: r.name(1)? }),
            kind::REMOVE_ALL_REQ => Ok(Self::RemoveAllReq),
            kind::SET_REQ => {
                let name = r.name(1)?;
                let team = team(r.u16()?)?;
                let priority = priority(r.u8()?)?;
                let (skill, senses) = read_play(&mut r)?;
                Ok(Self::SetReq {
                    name,
                    team,
                    priority,
                    skill,
                    senses,
                })
            }
            kind::MATCH_REQ => {
                let team = team(r.u16()?)?;
                let size = r.u8()?;
                if size > MAX_MATCH_SIZE {
                    return Err(BotsError::Malformed("size"));
                }
                Ok(Self::MatchReq { team, size })
            }
            kind::LIST => {
                let flags = r.u8()?;
                let manage = flags & 1 != 0;
                let arena_senses = ArenaSenses {
                    default: if flags & 2 != 0 {
                        Senses::Machine
                    } else {
                        Senses::Human
                    },
                    machine: flags & 4 == 0,
                };
                let fill_teams = flags & 8 != 0;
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
                    let priority = priority(r.u8()?)?;
                    let name = r.name(1)?;
                    bots.push(BotEntry {
                        state,
                        ship,
                        behaviour,
                        team,
                        priority,
                        name,
                        skill: None,
                        senses: None,
                        fill: None,
                    });
                }
                let n = usize::from(r.u8()?);
                if n > MAX_MATCHES {
                    return Err(BotsError::TooMany);
                }
                let mut matches: Vec<MatchSize> = Vec::with_capacity(n);
                for _ in 0..n {
                    let t = team(r.u16()?)?;
                    if matches.last().is_some_and(|m| m.team >= t) {
                        return Err(BotsError::Malformed("match sizes order"));
                    }
                    let size = match_size(r.u8()?)?;
                    matches.push(MatchSize { team: t, size });
                }
                // 0.3.0: each bot's skill, two to a byte
                if count > 0 && r.left() > 0 {
                    let packed = r.bytes(count.div_ceil(2))?;
                    for (i, b) in bots.iter_mut().enumerate() {
                        let nibble = packed[i / 2] >> (4 * (i % 2)) & 0x0f;
                        b.skill = Some(skill(nibble)?);
                    }
                    // 0.4.0: a bit for each bot, set for machine senses
                    if r.left() > 0 {
                        let bits = r.u16()?;
                        for (i, b) in bots.iter_mut().enumerate() {
                            b.senses = Some(if bits >> i & 1 != 0 {
                                Senses::Machine
                            } else {
                                Senses::Human
                            });
                        }
                        // 0.5.0: how many of the last bots are fill bots
                        if r.left() > 0 {
                            let fill = usize::from(r.u8()?);
                            if fill > count {
                                return Err(BotsError::Malformed("fill"));
                            }
                            for (i, b) in bots.iter_mut().enumerate() {
                                b.fill = Some(i >= count - fill);
                            }
                        }
                    }
                }
                Ok(Self::List {
                    manage,
                    max,
                    senses: arena_senses,
                    fill_teams,
                    bots,
                    matches,
                })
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
                priority: p,
                name,
                route,
                region,
                skill,
                senses,
            } => {
                out.extend_from_slice(&[kind::ADD_REQ, ship(*s)?, behaviour.byte()]);
                out.extend_from_slice(&team(*t)?.to_le_bytes());
                out.push(priority(*p)?);
                put_name(&mut out, name, 0)?;
                match (behaviour, route, region) {
                    (Behaviour::Patrol, Some(points), None) => {
                        if points.is_empty() || points.len() > MAX_WAYPOINTS {
                            return Err(BotsError::Malformed("waypoint count"));
                        }
                        out.push(points.len() as u8);
                        for &(x, y) in points {
                            out.extend_from_slice(&tile(x)?.to_le_bytes());
                            out.extend_from_slice(&tile(y)?.to_le_bytes());
                        }
                    }
                    (Behaviour::Guard, None, Some(region)) => {
                        put_text(&mut out, region, 1, MAX_REGION, "region")?;
                    }
                    (Behaviour::Patrol | Behaviour::Guard, _, _) => {
                        return Err(BotsError::Malformed("route or region"));
                    }
                    (_, None, None) => {}
                    _ => return Err(BotsError::Malformed("route or region")),
                }
                put_play(&mut out, *skill, *senses)?;
            }
            Self::RemoveReq { name } => {
                out.push(kind::REMOVE_REQ);
                put_name(&mut out, name, 1)?;
            }
            Self::RemoveAllReq => out.push(kind::REMOVE_ALL_REQ),
            Self::SetReq {
                name,
                team: t,
                priority: p,
                skill,
                senses,
            } => {
                out.push(kind::SET_REQ);
                put_name(&mut out, name, 1)?;
                out.extend_from_slice(&team(*t)?.to_le_bytes());
                out.push(priority(*p)?);
                put_play(&mut out, *skill, *senses)?;
            }
            Self::MatchReq { team: t, size } => {
                if *size > MAX_MATCH_SIZE {
                    return Err(BotsError::Malformed("size"));
                }
                out.push(kind::MATCH_REQ);
                out.extend_from_slice(&team(*t)?.to_le_bytes());
                out.push(*size);
            }
            Self::List {
                manage,
                max,
                senses: arena_senses,
                fill_teams,
                bots,
                matches,
            } => {
                if usize::from(*max) > MAX_BOTS {
                    return Err(BotsError::Malformed("max"));
                }
                if bots.len() > MAX_BOTS || matches.len() > MAX_MATCHES {
                    return Err(BotsError::TooMany);
                }
                let mut flags = u8::from(*manage);
                match arena_senses.default {
                    Senses::Human => {}
                    Senses::Machine => flags |= 2,
                    Senses::Default => return Err(BotsError::Malformed("senses")),
                }
                if !arena_senses.machine {
                    flags |= 4;
                }
                if *fill_teams {
                    flags |= 8;
                }
                let skills = bots.iter().filter(|b| b.skill.is_some()).count();
                let sensed = bots.iter().filter(|b| b.senses.is_some()).count();
                if (skills != 0 && skills != bots.len())
                    || (sensed != 0 && (sensed != bots.len() || skills == 0))
                {
                    return Err(BotsError::Malformed("skill or senses"));
                }
                let marked = bots.iter().filter(|b| b.fill.is_some()).count();
                let fill = bots.iter().filter(|b| b.fill == Some(true)).count();
                if marked != 0
                    && (marked != bots.len()
                        || sensed == 0
                        || bots[..bots.len() - fill]
                            .iter()
                            .any(|b| b.fill == Some(true)))
                {
                    return Err(BotsError::Malformed("fill"));
                }
                out.extend_from_slice(&[kind::LIST, flags, *max, bots.len() as u8]);
                for b in bots {
                    out.extend_from_slice(&[b.state.byte(), ship(b.ship)?, b.behaviour.byte()]);
                    out.extend_from_slice(&team(b.team)?.to_le_bytes());
                    out.push(priority(b.priority)?);
                    put_name(&mut out, &b.name, 1)?;
                }
                out.push(matches.len() as u8);
                let mut last: Option<u16> = None;
                for m in matches {
                    if last.is_some_and(|l| l >= m.team) {
                        return Err(BotsError::Malformed("match sizes order"));
                    }
                    last = Some(m.team);
                    out.extend_from_slice(&team(m.team)?.to_le_bytes());
                    out.push(match_size(m.size)?);
                }
                if skills > 0 {
                    for pair in bots.chunks(2) {
                        let low = pair[0].skill.map_or(0, Skill::byte);
                        let high = pair.get(1).and_then(|b| b.skill).map_or(0, Skill::byte);
                        out.push(low | high << 4);
                    }
                }
                if sensed > 0 {
                    let mut bits = 0u16;
                    for (i, b) in bots.iter().enumerate() {
                        match b.senses {
                            Some(Senses::Machine) => bits |= 1 << i,
                            Some(Senses::Human) => {}
                            _ => return Err(BotsError::Malformed("senses")),
                        }
                    }
                    out.extend_from_slice(&bits.to_le_bytes());
                }
                if marked > 0 {
                    out.push(fill as u8);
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

/// One bot as [`who_plays`] places it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Seat {
    /// Its team.
    pub team: u16,
    /// 1–[`MAX_PRIORITY`].
    pub priority: u8,
}

/// Places an arena's bots so they make room for pilots (the spec's
/// `who_plays`). `bots` are in the order they were added; `match_size` gives
/// a team's match size, if it has one, and `pilots` how many pilots (players
/// who are not bots, in a ship) it has. For each team with a match size, its
/// bots by priority (highest first) and then by when they were added
/// (earliest first) fill the room the pilots leave, and the rest wait; a team
/// without one plays all its bots. The result says, for each bot in order,
/// whether it plays.
pub fn who_plays(
    bots: &[Seat],
    match_size: impl Fn(u16) -> Option<u8>,
    pilots: impl Fn(u16) -> u32,
) -> Vec<bool> {
    let mut play = alloc::vec![true; bots.len()];
    let mut teams: Vec<u16> = bots.iter().map(|b| b.team).collect();
    teams.sort_unstable();
    teams.dedup();
    for t in teams {
        let Some(size) = match_size(t) else { continue };
        let mut room = u32::from(size).saturating_sub(pilots(t));
        let mut order: Vec<usize> = (0..bots.len()).filter(|&i| bots[i].team == t).collect();
        // stable: equal priorities stay in the order they were added
        order.sort_by(|&a, &b| bots[b].priority.cmp(&bots[a].priority));
        for i in order {
            if room > 0 {
                room -= 1;
            } else {
                play[i] = false;
            }
        }
    }
    play
}

/// The numbers [`room`] judges an `ADD_REQ` by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// The most bots the arena has, 0–[`MAX_BOTS`].
    pub arena_limit: u8,
    /// The most bots all arenas have together; 0 turns bots off.
    pub zone_limit: u16,
    /// The most bots one player has added that still exist, if the server
    /// states one.
    pub player_limit: Option<u16>,
    /// The arena's bots now, waiting ones included.
    pub arena_bots: u16,
    /// The zone's bots now.
    pub zone_bots: u16,
    /// The bots the asking player has added that still exist.
    pub player_bots: u16,
}

/// What the limits say (the spec's `room`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Room {
    /// `LIST`'s `max` for the arena.
    pub max: u8,
    /// The `RESULT` code an `ADD_REQ` gets from the limits: [`code::DONE`]
    /// when they allow it, else [`code::UNAVAILABLE`], [`code::FULL`] or
    /// [`code::YOUR_LIMIT`], checked in that order.
    pub add: u8,
}

/// Applies the [`Limits`] to one `ADD_REQ`, with no fill bots counted in
/// them: [`room_with_fill`] with [`FillCount::default`].
pub fn room(l: Limits) -> Room {
    room_with_fill(l, FillCount::default())
}

/// How many of [`Limits::arena_bots`] and [`Limits::zone_bots`] are the
/// zone's fill bots (0.5.0).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FillCount {
    /// Fill bots in the arena, every state counted; at most `arena_bots` and
    /// at most `zone`.
    pub arena: u16,
    /// Fill bots in the zone; at most `zone_bots`.
    pub zone: u16,
}

/// Applies the [`Limits`] to one `ADD_REQ` when some of the bots counted are
/// fill bots (the spec's `room` with `arena_fill` and `zone_fill`). Fill bots
/// give way to bots players add, so neither `max` nor the refusal counts
/// them; the per-player limit never counts them. When the result allows the
/// request but the arena or the zone has no room with its fill bots
/// counted, the zone takes a fill bot out first.
pub fn room_with_fill(l: Limits, fill: FillCount) -> Room {
    let arena_bots = l.arena_bots.saturating_sub(fill.arena);
    let zone_bots = l.zone_bots.saturating_sub(fill.zone);
    let left = l.zone_limit.saturating_sub(zone_bots);
    let max = u16::from(l.arena_limit).min(arena_bots.saturating_add(left)) as u8;
    let add = if l.zone_limit == 0 {
        code::UNAVAILABLE
    } else if arena_bots >= u16::from(l.arena_limit) || zone_bots >= l.zone_limit {
        code::FULL
    } else if l.player_limit.is_some_and(|p| l.player_bots >= p) {
        code::YOUR_LIMIT
    } else {
        code::DONE
    };
    Room { max, add }
}

/// One of an arena's fill bots as [`fill`] sees it (0.5.0).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FillBot {
    /// Its team; a fill bot never changes team.
    pub team: u16,
    /// [`State::Joining`], [`State::Playing`] or [`State::Leaving`]. A fill
    /// bot is never [`State::Waiting`]; one given as waiting is treated as
    /// playing.
    pub state: State,
}

/// The room an arena's bots have (0.5.0, [`fill`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FillLimits {
    /// The most bots the arena has, 0–[`MAX_BOTS`].
    pub arena_limit: u8,
    /// The most bots all arenas have together.
    pub zone_limit: u16,
    /// The bots of every other arena, fill bots included.
    pub zone_other: u16,
}

/// What [`fill`] does with one fill bot the arena has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FillAction {
    /// It stays as it is.
    Keep,
    /// It is `playing` and not wanted: it steps aside (spectates), and is
    /// removed 20 to 60 seconds later unless it is wanted again first.
    Leave,
    /// It is `leaving` and wanted again: it goes back into its ship at once,
    /// with no new login.
    Back,
    /// It is taken out at once: it no longer fits the limits, or it is
    /// `joining` and not wanted, so it never logs in.
    Remove,
}

/// What [`fill`] works out for an arena (the spec's `fill` op).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fill {
    /// For each bot a player added, in order, whether it plays, as
    /// [`who_plays`] places it.
    pub play: Vec<bool>,
    /// For each fill bot, in the order the zone added them, what happens to
    /// it.
    pub actions: Vec<FillAction>,
    /// The new fill bots each team gets, `(team, count)` in increasing order
    /// of team, teams with none left out. Each joins 3 to 15 seconds later.
    pub add: Vec<(u16, u16)>,
    /// The fill bots each team has afterwards that are not leaving, those
    /// added now included, `(team, count)` in increasing order of team, teams
    /// with none left out.
    pub teams: Vec<(u16, u16)>,
}

/// Fills an arena's teams up to their match sizes with the zone's fill bots
/// ([Filling teams](https://github.com/subspace-foundation/subspace-extensions/blob/main/spec/bots.md#filling-teams)).
///
/// `bots` are the bots players added, in the order they were added;
/// `fill_bots` the arena's fill bots, in the order the zone added them;
/// `matches` the arena's match sizes; and `pilots` each team's pilots,
/// `(team, count)`, a team not listed having none. A team wants its size
/// less its pilots and its added bots that play; an arena that does not
/// fill teams, or has no pilot in any team, wants none. Fill bots count
/// against the limits in every state, and get the room the added bots
/// leave, in increasing order of team.
///
/// The zone runs this whenever it places the arena's bots again, whenever a
/// bot elsewhere in the zone is added or removed, and when a fill bot's
/// pending join comes due.
///
/// ```
/// use oss_proto::ext::bots::{fill, FillAction, FillBot, FillLimits, MatchSize, Seat, State};
///
/// // Team 1 fields 4: two pilots, one bot a player added, two fill bots.
/// let added = [Seat { team: 1, priority: 5 }];
/// let fills = [
///     FillBot { team: 1, state: State::Playing },
///     FillBot { team: 1, state: State::Playing },
/// ];
/// let limits = FillLimits { arena_limit: 16, zone_limit: 64, zone_other: 0 };
/// let r = fill(true, &added, &fills, &[MatchSize { team: 1, size: 4 }], &[(1, 2)], limits);
/// // One fill bot is surplus, and the one added last steps aside.
/// assert_eq!(r.actions, [FillAction::Keep, FillAction::Leave]);
/// assert_eq!(r.teams, [(1, 1)]);
/// assert!(r.add.is_empty());
/// ```
pub fn fill(
    fill_teams: bool,
    bots: &[Seat],
    fill_bots: &[FillBot],
    matches: &[MatchSize],
    pilots: &[(u16, u32)],
    limits: FillLimits,
) -> Fill {
    // saturating: a caller may list a team more than once
    let pilots_of = |t: u16| {
        pilots
            .iter()
            .filter(|p| p.0 == t)
            .fold(0u32, |n, p| n.saturating_add(p.1))
    };
    let play = who_plays(
        bots,
        |t| matches.iter().find(|m| m.team == t).map(|m| m.size),
        pilots_of,
    );
    let anyone = pilots.iter().any(|p| p.1 > 0);

    // how many each team wants, in increasing order of team
    let mut sizes: Vec<MatchSize> = matches.to_vec();
    sizes.sort_by_key(|m| m.team);
    sizes.dedup_by_key(|m| m.team);
    let mut wants: Vec<(u16, u32)> = Vec::new();
    if fill_teams && anyone {
        for m in &sizes {
            let mine = bots
                .iter()
                .zip(&play)
                .filter(|(b, p)| b.team == m.team && **p)
                .count() as u32;
            let w = u32::from(m.size).saturating_sub(pilots_of(m.team).saturating_add(mine));
            if w > 0 {
                wants.push((m.team, w));
            }
        }
    }

    // the room the added bots leave, and each team's share of it
    let added = bots.len() as i64;
    let room = (i64::from(limits.arena_limit) - added)
        .min(i64::from(limits.zone_limit) - i64::from(limits.zone_other) - added)
        .max(0) as usize;
    let mut target: Vec<(u16, usize)> = Vec::new();
    let mut left = room;
    for &(t, w) in &wants {
        let n = (w as usize).min(left);
        left -= n;
        if n > 0 {
            target.push((t, n));
        }
    }
    let target_of = |t: u16| target.iter().find(|x| x.0 == t).map_or(0, |x| x.1);

    let leaving = |f: &FillBot| f.state == State::Leaving;
    let mut actions = alloc::vec![FillAction::Keep; fill_bots.len()];

    // more fill bots than the room: taken out at once, leaving ones first,
    // each time the one added last
    let over = fill_bots.len().saturating_sub(room);
    let order = (0..fill_bots.len())
        .rev()
        .filter(|&i| leaving(&fill_bots[i]))
        .chain(
            (0..fill_bots.len())
                .rev()
                .filter(|&i| !leaving(&fill_bots[i])),
        );
    for i in order.take(over) {
        actions[i] = FillAction::Remove;
    }

    // each team keeps its earliest active fill bots up to its share, and
    // takes back its earliest leaving ones for the rest
    let mut teams_now: Vec<u16> = fill_bots.iter().map(|f| f.team).collect();
    teams_now.sort_unstable();
    teams_now.dedup();
    let mut fields: Vec<(u16, usize)> = Vec::new();
    for t in teams_now {
        let mine: Vec<usize> = (0..fill_bots.len())
            .filter(|&i| fill_bots[i].team == t && actions[i] != FillAction::Remove)
            .collect();
        let active: Vec<usize> = mine
            .iter()
            .copied()
            .filter(|&i| !leaving(&fill_bots[i]))
            .collect();
        let aside: Vec<usize> = mine
            .iter()
            .copied()
            .filter(|&i| leaving(&fill_bots[i]))
            .collect();
        let want = target_of(t);
        for &i in active.iter().skip(want) {
            actions[i] = if fill_bots[i].state == State::Joining {
                FillAction::Remove
            } else {
                FillAction::Leave
            };
        }
        let back = want.saturating_sub(active.len()).min(aside.len());
        for &i in &aside[..back] {
            actions[i] = FillAction::Back;
        }
        fields.push((t, want.min(active.len()) + back));
    }
    let fields_of = |t: u16| fields.iter().find(|x| x.0 == t).map_or(0, |x| x.1);

    // new ones for the rest of each share, within the room every fill bot
    // still there leaves
    let staying = actions.iter().filter(|a| **a != FillAction::Remove).count();
    let mut free = room.saturating_sub(staying);
    let mut add = Vec::new();
    let mut teams = Vec::new();
    for &(t, want) in &target {
        let has = fields_of(t);
        let n = want.saturating_sub(has).min(free);
        free -= n;
        if n > 0 {
            add.push((t, n as u16));
        }
        if has + n > 0 {
            teams.push((t, (has + n) as u16));
        }
    }
    Fill {
        play,
        actions,
        add,
        teams,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn a_team_listed_twice_with_huge_counts_does_not_overflow() {
        // Two entries for team 1 add up past u32::MAX: the team is full, so
        // no fill bot is wanted, and nothing panics.
        let limits = FillLimits {
            arena_limit: 16,
            zone_limit: 64,
            zone_other: 0,
        };
        let r = fill(
            true,
            &[Seat {
                team: 1,
                priority: 1,
            }],
            &[],
            &[MatchSize { team: 1, size: 4 }],
            &[(1, u32::MAX), (1, 1)],
            limits,
        );
        assert!(r.add.is_empty());
        assert_eq!(r.play, vec![false]);
    }
}
