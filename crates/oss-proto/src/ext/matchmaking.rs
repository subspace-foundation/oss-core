//! Matchmaking `DATA` payloads (spec page `matchmaking`, 0.2.0 draft).
//!
//! These bytes travel inside [`Message::Data`](super::Message::Data) on the
//! matchmaking pack's `pack_idx`. The server owns the queues, who plays whom,
//! ratings and results. The client (through its pack) asks
//! ([`MatchmakingMessage::StatusReq`], [`MatchmakingMessage::Join`],
//! [`MatchmakingMessage::Leave`], [`MatchmakingMessage::SubAccept`], and
//! since 0.2.0 [`MatchmakingMessage::Ready`] and
//! [`MatchmakingMessage::Group`]) and shows what the server sends back
//! ([`MatchmakingMessage::Queues`], [`MatchmakingMessage::MatchState`],
//! [`MatchmakingMessage::MatchEnd`], [`MatchmakingMessage::SubOffer`],
//! [`MatchmakingMessage::Result`], and since 0.2.0
//! [`MatchmakingMessage::GroupState`]).
//!
//! Values the wire spells with a sentinel (`0xFFFF` for an unknown rating,
//! `0xFFFFFFFF` for no time limit, 8 for "any ship" and so on) are `None`
//! here. [`MatchmakingMessage::encode`] refuses exactly what
//! [`MatchmakingMessage::decode`] refuses, so whatever encodes decodes back
//! to the same message.
//!
//! ```
//! use oss_proto::ext::matchmaking::MatchmakingMessage;
//!
//! let join = MatchmakingMessage::Join { req: 7, queue: "2v2".into() };
//! let bytes = [0x02, 0x07, 0x00, 0x03, b'2', b'v', b'2'];
//! assert_eq!(join.encode().unwrap(), bytes);
//! assert_eq!(MatchmakingMessage::decode(&bytes).unwrap(), join);
//! ```

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use super::{ExtError, Rd};

/// Matchmaking message type bytes.
pub mod kind {
    /// C2S: ask for the player's view.
    pub const STATUS_REQ: u8 = 0x01;
    /// C2S: search in a queue.
    pub const JOIN: u8 = 0x02;
    /// C2S: stop searching.
    pub const LEAVE: u8 = 0x03;
    /// C2S: take an offered substitute slot.
    pub const SUB_ACCEPT: u8 = 0x04;
    /// C2S: ready or not ready (since 0.2.0).
    pub const READY: u8 = 0x05;
    /// C2S: a group request (since 0.2.0).
    pub const GROUP: u8 = 0x06;
    /// S2C: the queues and the player's place in them.
    pub const QUEUES: u8 = 0x11;
    /// S2C: the player's match.
    pub const MATCH_STATE: u8 = 0x12;
    /// S2C: how a match ended.
    pub const MATCH_END: u8 = 0x13;
    /// S2C: an open slot for a substitute.
    pub const SUB_OFFER: u8 = 0x14;
    /// S2C: the answer to a request.
    pub const RESULT: u8 = 0x15;
    /// S2C: the player's group and waiting invite (since 0.2.0).
    pub const GROUP_STATE: u8 = 0x16;
}

/// `RESULT` status values. Other values are kept as they come and treated
/// as [`REFUSED`](status::REFUSED).
pub mod status {
    /// Done.
    pub const OK: u8 = 0;
    /// No such queue.
    pub const UNKNOWN_QUEUE: u8 = 1;
    /// The queue does not take a player alone, or a group, or this player.
    pub const NOT_ALLOWED: u8 = 2;
    /// Already searching in that queue, or already playing a match.
    pub const ALREADY: u8 = 3;
    /// Leave: the player was not searching there.
    pub const NOT_QUEUED: u8 = 4;
    /// The player must wait before searching again.
    pub const HOLD: u8 = 5;
    /// Sub: the slot was taken or the offer withdrawn.
    pub const NO_SLOT: u8 = 6;
    /// Too many requests.
    pub const BUSY: u8 = 7;
    /// Refused for another reason, given in the message.
    pub const REFUSED: u8 = 8;
    /// Ready: the player is not in a match's ready check.
    pub const NO_MATCH: u8 = 9;
    /// Group: no such player, or no invite from them.
    pub const NOT_FOUND: u8 = 10;
    /// The status's name in the spec, or `"refused"` for a value it does not
    /// define (which a receiver treats as `refused`).
    pub fn name(s: u8) -> &'static str {
        match s {
            OK => "ok",
            UNKNOWN_QUEUE => "unknown_queue",
            NOT_ALLOWED => "not_allowed",
            ALREADY => "already",
            NOT_QUEUED => "not_queued",
            HOLD => "hold",
            NO_SLOT => "no_slot",
            BUSY => "busy",
            NO_MATCH => "no_match",
            NOT_FOUND => "not_found",
            _ => "refused",
        }
    }
}

/// `MATCH_END` reason values. Other values are kept as they come and shown
/// as the match having ended.
pub mod reason {
    /// Won on score, or by knockout.
    pub const DECIDED: u8 = 1;
    /// The time limit ran out.
    pub const TIME_LIMIT: u8 = 2;
    /// A team left or could not field enough players.
    pub const FORFEIT: u8 = 3;
    /// Stopped by staff, or before it started.
    pub const CANCELLED: u8 = 4;
}

/// The most bytes a payload may have: what one `DATA` frame carries.
pub const MAX_PAYLOAD: usize = 472;
/// Most queues a `QUEUES` lists.
pub const MAX_QUEUES: usize = 8;
/// The longest queue name, in bytes.
pub const MAX_QUEUE_NAME: usize = 16;
/// The longest queue description, in bytes.
pub const MAX_DESCRIPTION: usize = 32;
/// The longest `match_type`, in bytes.
pub const MAX_MATCH_TYPE: usize = 16;
/// The longest player name, in bytes.
pub const MAX_NAME: usize = 20;
/// Fewest teams in a match.
pub const MIN_TEAMS: usize = 2;
/// Most teams in a match.
pub const MAX_TEAMS: usize = 4;
/// Most slots on one team.
pub const MAX_TEAM_SLOTS: usize = 8;
/// Most slots in a match, all teams together.
pub const MAX_SLOTS: usize = 16;
/// Most rating changes a `MATCH_END` lists.
pub const MAX_CHANGES: usize = 16;
/// Most members a `GROUP_STATE` lists.
pub const MAX_MEMBERS: usize = 8;
/// The spectator "ship".
pub const SPECTATOR: u8 = 8;

const NO_U16: u16 = 0xFFFF;
const NO_U32: u32 = 0xFFFF_FFFF;
const NO_PCT: u8 = 255;
const NO_LIVES: u8 = 255;

const SOLO: u8 = 1;
const GROUPS: u8 = 2;
const READY_BIT: u8 = 1;
const LAGGED_OUT: u8 = 2;
const SUB_WANTED: u8 = 4;

/// The receiving player's place in a queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueState {
    /// Not in the queue.
    None,
    /// Searching.
    Searching,
    /// Playing a match from it.
    Playing,
}

impl QueueState {
    /// The state's name in the spec.
    pub fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Searching => "searching",
            Self::Playing => "playing",
        }
    }
    fn byte(self) -> u8 {
        match self {
            Self::None => 0,
            Self::Searching => 1,
            Self::Playing => 2,
        }
    }
    fn from_byte(b: u8) -> Result<Self, ExtError> {
        Ok(match b {
            0 => Self::None,
            1 => Self::Searching,
            2 => Self::Playing,
            _ => return Err(ExtError::Malformed("state")),
        })
    }
}

/// A match's phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// The match was found; players are being moved to it.
    Arriving,
    /// Waiting for players or teams to say they are ready.
    ReadyCheck,
    /// Everyone is in; the match starts when `ticks_left` runs out.
    Countdown,
    /// The match is on.
    Playing,
}

impl Phase {
    /// The phase's name in the spec.
    pub fn name(self) -> &'static str {
        match self {
            Self::Arriving => "arriving",
            Self::ReadyCheck => "ready_check",
            Self::Countdown => "countdown",
            Self::Playing => "playing",
        }
    }
    fn byte(self) -> u8 {
        match self {
            Self::Arriving => 1,
            Self::ReadyCheck => 2,
            Self::Countdown => 3,
            Self::Playing => 4,
        }
    }
    fn from_byte(b: u8) -> Result<Self, ExtError> {
        Ok(match b {
            1 => Self::Arriving,
            2 => Self::ReadyCheck,
            3 => Self::Countdown,
            4 => Self::Playing,
            _ => return Err(ExtError::Malformed("phase")),
        })
    }
}

/// What a `RESULT` answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// `JOIN`.
    Join,
    /// `LEAVE`.
    Leave,
    /// `SUB_ACCEPT`.
    Sub,
    /// `READY`.
    Ready,
    /// `GROUP`.
    Group,
}

impl Action {
    /// The action's name in the spec.
    pub fn name(self) -> &'static str {
        match self {
            Self::Join => "join",
            Self::Leave => "leave",
            Self::Sub => "sub",
            Self::Ready => "ready",
            Self::Group => "group",
        }
    }
    fn byte(self) -> u8 {
        match self {
            Self::Join => 1,
            Self::Leave => 2,
            Self::Sub => 3,
            Self::Ready => 4,
            Self::Group => 5,
        }
    }
    fn from_byte(b: u8) -> Result<Self, ExtError> {
        Ok(match b {
            1 => Self::Join,
            2 => Self::Leave,
            3 => Self::Sub,
            4 => Self::Ready,
            5 => Self::Group,
            _ => return Err(ExtError::Malformed("action")),
        })
    }
}

/// A `GROUP` request's operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupOp {
    /// Invite a player, starting a group if the sender has none.
    Invite,
    /// Join the group of the player who invited.
    Accept,
    /// Turn the invite down.
    Decline,
    /// Leave the group.
    Leave,
    /// End the group (its leader only).
    Disband,
}

impl GroupOp {
    /// The operation's name in the spec.
    pub fn name(self) -> &'static str {
        match self {
            Self::Invite => "invite",
            Self::Accept => "accept",
            Self::Decline => "decline",
            Self::Leave => "leave",
            Self::Disband => "disband",
        }
    }
    /// Whether the operation names a player.
    pub fn takes_name(self) -> bool {
        matches!(self, Self::Invite | Self::Accept | Self::Decline)
    }
    fn byte(self) -> u8 {
        match self {
            Self::Invite => 1,
            Self::Accept => 2,
            Self::Decline => 3,
            Self::Leave => 4,
            Self::Disband => 5,
        }
    }
    fn from_byte(b: u8) -> Result<Self, ExtError> {
        Ok(match b {
            1 => Self::Invite,
            2 => Self::Accept,
            3 => Self::Decline,
            4 => Self::Leave,
            5 => Self::Disband,
            _ => return Err(ExtError::Malformed("op")),
        })
    }
}

/// One queue in `QUEUES`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Queue {
    /// 1–16 bytes, as `JOIN` takes it.
    pub name: String,
    /// 0–32 bytes.
    pub description: String,
    /// A player may join alone.
    pub solo: bool,
    /// A group may join.
    pub groups: bool,
    /// Players searching now, group members included.
    pub queued: u16,
    /// The server's estimate of the wait, in seconds, or `None`.
    pub est_wait: Option<u16>,
    /// The receiving player's place in it.
    pub state: QueueState,
    /// Seconds the player has searched, when searching; otherwise 0.
    pub wait: u16,
}

/// `QUEUES`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Queues {
    /// Up to 8 queues, in the order the server lists them.
    pub queues: Vec<Queue>,
    /// Seconds before the player may search again (0 for no hold, 65535
    /// for that long or longer). `None` when the field is absent: the
    /// message is from a 0.1.0 server.
    pub hold: Option<u16>,
}

/// One slot of a team in `MATCH_STATE`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Slot {
    /// The player, 1–20 bytes, or empty for a slot with no player.
    pub name: String,
    /// 0–7, or 8 for spectator.
    pub ship: u8,
    /// Lives left, 0–254, or `None` for no limit.
    pub lives: Option<u8>,
    /// Ready.
    pub ready: bool,
    /// Left the match and may return.
    pub lagged_out: bool,
    /// Open for a substitute.
    pub sub_wanted: bool,
    /// Times the player has lagged out of this match.
    pub lagouts: u8,
    /// The player's rating, or `None`.
    pub rating: Option<u16>,
}

/// One team in `MATCH_STATE`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Team {
    /// The team's frequency, distinct within the match.
    pub freq: u16,
    /// Whatever the match type counts.
    pub score: u16,
    /// The team's average rating, or `None`.
    pub rating: Option<u16>,
    /// The predicted chance to win, 0–100, or `None`.
    pub win_pct: Option<u8>,
    /// 1–8 slots; at most 16 in the match.
    pub slots: Vec<Slot>,
}

/// `MATCH_STATE`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatchState {
    /// The same for the whole match.
    pub match_id: u32,
    /// 1–16 bytes, such as `2v2`.
    pub match_type: String,
    /// The phase.
    pub phase: Phase,
    /// Ticks until the phase ends, or `None` for no limit.
    pub ticks_left: Option<u32>,
    /// 2–4 teams.
    pub teams: Vec<Team>,
}

/// One player's rating change in `MATCH_END`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RatingChange {
    /// 1–20 bytes.
    pub name: String,
    /// The team they played for.
    pub freq: u16,
    /// The change.
    pub change: i16,
}

/// `MATCH_END`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatchEnd {
    /// As in `MATCH_STATE`.
    pub match_id: u32,
    /// The winning team's freq, or `None` for a draw.
    pub winner: Option<u16>,
    /// A [`reason`] value, kept as it came.
    pub reason: u8,
    /// Where the server recorded the game, or `None`.
    pub game_id: Option<u64>,
    /// Up to 16 changes, in the server's order.
    pub changes: Vec<RatingChange>,
}

/// `SUB_OFFER`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubOffer {
    /// The match with the open slot.
    pub match_id: u32,
    /// 1–16 bytes.
    pub match_type: String,
    /// The team the slot is on.
    pub freq: u16,
    /// The slot's ship, 0–7, or `None` for any.
    pub ship: Option<u8>,
    /// Ticks until the offer is withdrawn, or `None` when not said.
    pub expires: Option<u32>,
}

/// `RESULT`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MmResult {
    /// From the request.
    pub req: u16,
    /// What it answers.
    pub action: Action,
    /// A [`status`] value, kept as it came.
    pub status: u8,
    /// 0–255 bytes, shown to the player.
    pub message: String,
}

/// `GROUP_STATE`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GroupState {
    /// Up to 8 names, the leader first; empty when in no group.
    pub members: Vec<String>,
    /// Whose invite is waiting for an answer, or `None`.
    pub invite_from: Option<String>,
    /// Ticks until it lapses, or `None` for no limit or no invite.
    pub invite_ticks: Option<u32>,
}

/// A matchmaking `DATA` payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MatchmakingMessage {
    /// C2S `STATUS_REQ`.
    StatusReq,
    /// C2S `JOIN`: `queue` is 1–16 bytes.
    Join {
        /// Returned in `RESULT`.
        req: u16,
        /// The queue.
        queue: String,
    },
    /// C2S `LEAVE`: an empty `queue` means every queue.
    Leave {
        /// Returned in `RESULT`.
        req: u16,
        /// The queue, 0–16 bytes.
        queue: String,
    },
    /// C2S `SUB_ACCEPT`.
    SubAccept {
        /// Returned in `RESULT`.
        req: u16,
        /// From the `SUB_OFFER`.
        match_id: u32,
    },
    /// C2S `READY` (since 0.2.0).
    Ready {
        /// Returned in `RESULT`.
        req: u16,
        /// Ready or not.
        ready: bool,
    },
    /// C2S `GROUP` (since 0.2.0): `name` is 1–20 bytes for invite, accept
    /// and decline, and empty for leave and disband.
    Group {
        /// Returned in `RESULT`.
        req: u16,
        /// The operation.
        op: GroupOp,
        /// The player it names.
        name: String,
    },
    /// S2C `QUEUES`.
    Queues(Queues),
    /// S2C `MATCH_STATE`.
    MatchState(MatchState),
    /// S2C `MATCH_END`.
    MatchEnd(MatchEnd),
    /// S2C `SUB_OFFER`.
    SubOffer(SubOffer),
    /// S2C `RESULT`.
    Result(MmResult),
    /// S2C `GROUP_STATE` (since 0.2.0).
    GroupState(GroupState),
}

fn str8(r: &mut Rd<'_>, min: usize, max: usize, field: &'static str) -> Result<String, ExtError> {
    let n = usize::from(r.u8()?);
    let b = r.bytes(n)?;
    let s = core::str::from_utf8(b).map_err(|_| ExtError::Malformed("utf-8"))?;
    if !(min..=max).contains(&s.len()) {
        return Err(ExtError::Malformed(field));
    }
    Ok(s.to_string())
}

fn u64le(r: &mut Rd<'_>) -> Result<u64, ExtError> {
    let b = r.bytes(8)?;
    let mut a = [0; 8];
    a.copy_from_slice(b);
    Ok(u64::from_le_bytes(a))
}

fn opt16(v: u16) -> Option<u16> {
    (v != NO_U16).then_some(v)
}

fn opt32(v: u32) -> Option<u32> {
    (v != NO_U32).then_some(v)
}

fn decode_queues(r: &mut Rd<'_>) -> Result<Queues, ExtError> {
    let n = usize::from(r.u8()?);
    if n > MAX_QUEUES {
        return Err(ExtError::Malformed("queue_count"));
    }
    let mut queues: Vec<Queue> = Vec::with_capacity(n);
    for _ in 0..n {
        let name = str8(r, 1, MAX_QUEUE_NAME, "queue name")?;
        if queues.iter().any(|q| q.name == name) {
            return Err(ExtError::Malformed("duplicate queue"));
        }
        let description = str8(r, 0, MAX_DESCRIPTION, "description")?;
        let flags = r.u8()?;
        let queued = r.u16()?;
        let est_wait = opt16(r.u16()?);
        let state = QueueState::from_byte(r.u8()?)?;
        let wait = r.u16()?;
        queues.push(Queue {
            name,
            description,
            solo: flags & SOLO != 0,
            groups: flags & GROUPS != 0,
            queued,
            est_wait,
            state,
            wait,
        });
    }
    let hold = match r.remaining() {
        0 => None,
        _ => Some(r.u16()?),
    };
    Ok(Queues { queues, hold })
}

fn decode_match_state(r: &mut Rd<'_>) -> Result<MatchState, ExtError> {
    let match_id = r.u32()?;
    let match_type = str8(r, 1, MAX_MATCH_TYPE, "match_type")?;
    let phase = Phase::from_byte(r.u8()?)?;
    let ticks_left = opt32(r.u32()?);
    let n = usize::from(r.u8()?);
    if !(MIN_TEAMS..=MAX_TEAMS).contains(&n) {
        return Err(ExtError::Malformed("team_count"));
    }
    let mut teams: Vec<Team> = Vec::with_capacity(n);
    let mut total = 0;
    for _ in 0..n {
        let freq = r.u16()?;
        if teams.iter().any(|t| t.freq == freq) {
            return Err(ExtError::Malformed("duplicate freq"));
        }
        let score = r.u16()?;
        let rating = opt16(r.u16()?);
        let win_pct = match r.u8()? {
            NO_PCT => None,
            p @ 0..=100 => Some(p),
            _ => return Err(ExtError::Malformed("win_pct")),
        };
        let m = usize::from(r.u8()?);
        total += m;
        if !(1..=MAX_TEAM_SLOTS).contains(&m) || total > MAX_SLOTS {
            return Err(ExtError::Malformed("slot_count"));
        }
        let mut slots = Vec::with_capacity(m);
        for _ in 0..m {
            let name = str8(r, 0, MAX_NAME, "name")?;
            let ship = r.u8()?;
            if ship > SPECTATOR {
                return Err(ExtError::Malformed("ship"));
            }
            let lives = match r.u8()? {
                NO_LIVES => None,
                l => Some(l),
            };
            let flags = r.u8()?;
            let lagouts = r.u8()?;
            let rating = opt16(r.u16()?);
            slots.push(Slot {
                name,
                ship,
                lives,
                ready: flags & READY_BIT != 0,
                lagged_out: flags & LAGGED_OUT != 0,
                sub_wanted: flags & SUB_WANTED != 0,
                lagouts,
                rating,
            });
        }
        teams.push(Team {
            freq,
            score,
            rating,
            win_pct,
            slots,
        });
    }
    Ok(MatchState {
        match_id,
        match_type,
        phase,
        ticks_left,
        teams,
    })
}

fn decode_match_end(r: &mut Rd<'_>) -> Result<MatchEnd, ExtError> {
    let match_id = r.u32()?;
    let winner = opt16(r.u16()?);
    let reason = r.u8()?;
    let game_id = match u64le(r)? {
        0 => None,
        g => Some(g),
    };
    let n = usize::from(r.u8()?);
    if n > MAX_CHANGES {
        return Err(ExtError::Malformed("change_count"));
    }
    let mut changes = Vec::with_capacity(n);
    for _ in 0..n {
        let name = str8(r, 1, MAX_NAME, "name")?;
        let freq = r.u16()?;
        let change = r.u16()? as i16;
        changes.push(RatingChange { name, freq, change });
    }
    Ok(MatchEnd {
        match_id,
        winner,
        reason,
        game_id,
        changes,
    })
}

fn decode_group_state(r: &mut Rd<'_>) -> Result<GroupState, ExtError> {
    let n = usize::from(r.u8()?);
    if n > MAX_MEMBERS {
        return Err(ExtError::Malformed("member_count"));
    }
    let mut members: Vec<String> = Vec::with_capacity(n);
    for _ in 0..n {
        let name = str8(r, 1, MAX_NAME, "name")?;
        if members.contains(&name) {
            return Err(ExtError::Malformed("duplicate member"));
        }
        members.push(name);
    }
    let from = str8(r, 0, MAX_NAME, "invite_from")?;
    let invite_ticks = opt32(r.u32()?);
    Ok(GroupState {
        members,
        invite_from: (!from.is_empty()).then_some(from),
        invite_ticks,
    })
}

fn put_str8(out: &mut Vec<u8>, s: &str) {
    // A length over 255 wraps here; the check in `encode` refuses it.
    out.push(s.len() as u8);
    out.extend_from_slice(s.as_bytes());
}

fn bit(set: bool, mask: u8) -> u8 {
    if set { mask } else { 0 }
}

fn put16(out: &mut Vec<u8>, v: u16) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn put32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

impl MatchmakingMessage {
    /// Whether the message goes from client to server.
    pub fn is_c2s(&self) -> bool {
        matches!(
            self,
            Self::StatusReq
                | Self::Join { .. }
                | Self::Leave { .. }
                | Self::SubAccept { .. }
                | Self::Ready { .. }
                | Self::Group { .. }
        )
    }

    /// Decodes a `DATA` payload. Bytes after a message's last field are
    /// ignored. Errors are [`ExtError::Truncated`], [`ExtError::UnknownMsg`]
    /// (ignore it) and [`ExtError::Malformed`], in the page's order: an
    /// empty payload, an unknown type, a payload over [`MAX_PAYLOAD`], then
    /// the first field that fails.
    pub fn decode(payload: &[u8]) -> Result<Self, ExtError> {
        let mut r = Rd::new(payload);
        let t = r.u8()?;
        if !matches!(t, kind::STATUS_REQ..=kind::GROUP | kind::QUEUES..=kind::GROUP_STATE) {
            return Err(ExtError::UnknownMsg(t));
        }
        if payload.len() > MAX_PAYLOAD {
            return Err(ExtError::Malformed("payload over 472 bytes"));
        }
        Ok(match t {
            kind::STATUS_REQ => Self::StatusReq,
            kind::JOIN => Self::Join {
                req: r.u16()?,
                queue: str8(&mut r, 1, MAX_QUEUE_NAME, "queue")?,
            },
            kind::LEAVE => Self::Leave {
                req: r.u16()?,
                queue: str8(&mut r, 0, MAX_QUEUE_NAME, "queue")?,
            },
            kind::SUB_ACCEPT => Self::SubAccept {
                req: r.u16()?,
                match_id: r.u32()?,
            },
            kind::READY => {
                let req = r.u16()?;
                let ready = match r.u8()? {
                    0 => false,
                    1 => true,
                    _ => return Err(ExtError::Malformed("ready")),
                };
                Self::Ready { req, ready }
            }
            kind::GROUP => {
                let req = r.u16()?;
                let op = GroupOp::from_byte(r.u8()?)?;
                let (min, max) = if op.takes_name() {
                    (1, MAX_NAME)
                } else {
                    (0, 0)
                };
                let name = str8(&mut r, min, max, "name")?;
                Self::Group { req, op, name }
            }
            kind::QUEUES => Self::Queues(decode_queues(&mut r)?),
            kind::MATCH_STATE => Self::MatchState(decode_match_state(&mut r)?),
            kind::MATCH_END => Self::MatchEnd(decode_match_end(&mut r)?),
            kind::SUB_OFFER => {
                let match_id = r.u32()?;
                let match_type = str8(&mut r, 1, MAX_MATCH_TYPE, "match_type")?;
                let freq = r.u16()?;
                let ship = match r.u8()? {
                    SPECTATOR => None,
                    s @ 0..=7 => Some(s),
                    _ => return Err(ExtError::Malformed("ship")),
                };
                let expires = opt32(r.u32()?);
                Self::SubOffer(SubOffer {
                    match_id,
                    match_type,
                    freq,
                    ship,
                    expires,
                })
            }
            kind::RESULT => {
                let req = r.u16()?;
                let action = Action::from_byte(r.u8()?)?;
                let status = r.u8()?;
                let message = str8(&mut r, 0, 255, "message")?;
                Self::Result(MmResult {
                    req,
                    action,
                    status,
                    message,
                })
            }
            _ => Self::GroupState(decode_group_state(&mut r)?),
        })
    }

    /// Encodes the payload. Refuses ([`ExtError::Malformed`]) exactly what
    /// [`decode`](Self::decode) would: a value outside its range, a
    /// duplicate, a count over its limit, a `None`'s sentinel given as a
    /// value (such as a rating of `Some(0xFFFF)`), or a payload over
    /// [`MAX_PAYLOAD`].
    pub fn encode(&self) -> Result<Vec<u8>, ExtError> {
        let out = self.write();
        // Decoding the bytes back checks every rule in one place, and that
        // nothing (a wrapped length or count, a sentinel) changed meaning.
        match Self::decode(&out) {
            Ok(back) if back == *self => Ok(out),
            Ok(_) => Err(ExtError::Malformed("value not representable")),
            Err(ExtError::Malformed(f)) => Err(ExtError::Malformed(f)),
            Err(_) => Err(ExtError::Malformed("length")),
        }
    }

    fn write(&self) -> Vec<u8> {
        let mut out = Vec::new();
        match self {
            Self::StatusReq => out.push(kind::STATUS_REQ),
            Self::Join { req, queue } | Self::Leave { req, queue } => {
                out.push(if matches!(self, Self::Join { .. }) {
                    kind::JOIN
                } else {
                    kind::LEAVE
                });
                put16(&mut out, *req);
                put_str8(&mut out, queue);
            }
            Self::SubAccept { req, match_id } => {
                out.push(kind::SUB_ACCEPT);
                put16(&mut out, *req);
                put32(&mut out, *match_id);
            }
            Self::Ready { req, ready } => {
                out.push(kind::READY);
                put16(&mut out, *req);
                out.push(u8::from(*ready));
            }
            Self::Group { req, op, name } => {
                out.push(kind::GROUP);
                put16(&mut out, *req);
                out.push(op.byte());
                put_str8(&mut out, name);
            }
            Self::Queues(q) => {
                out.push(kind::QUEUES);
                out.push(q.queues.len() as u8);
                for e in &q.queues {
                    put_str8(&mut out, &e.name);
                    put_str8(&mut out, &e.description);
                    out.push(bit(e.solo, SOLO) | bit(e.groups, GROUPS));
                    put16(&mut out, e.queued);
                    put16(&mut out, e.est_wait.unwrap_or(NO_U16));
                    out.push(e.state.byte());
                    put16(&mut out, e.wait);
                }
                if let Some(h) = q.hold {
                    put16(&mut out, h);
                }
            }
            Self::MatchState(m) => {
                out.push(kind::MATCH_STATE);
                put32(&mut out, m.match_id);
                put_str8(&mut out, &m.match_type);
                out.push(m.phase.byte());
                put32(&mut out, m.ticks_left.unwrap_or(NO_U32));
                out.push(m.teams.len() as u8);
                for t in &m.teams {
                    put16(&mut out, t.freq);
                    put16(&mut out, t.score);
                    put16(&mut out, t.rating.unwrap_or(NO_U16));
                    out.push(t.win_pct.unwrap_or(NO_PCT));
                    out.push(t.slots.len() as u8);
                    for s in &t.slots {
                        put_str8(&mut out, &s.name);
                        out.push(s.ship);
                        out.push(s.lives.unwrap_or(NO_LIVES));
                        out.push(
                            bit(s.ready, READY_BIT)
                                | bit(s.lagged_out, LAGGED_OUT)
                                | bit(s.sub_wanted, SUB_WANTED),
                        );
                        out.push(s.lagouts);
                        put16(&mut out, s.rating.unwrap_or(NO_U16));
                    }
                }
            }
            Self::MatchEnd(e) => {
                out.push(kind::MATCH_END);
                put32(&mut out, e.match_id);
                put16(&mut out, e.winner.unwrap_or(NO_U16));
                out.push(e.reason);
                out.extend_from_slice(&e.game_id.unwrap_or(0).to_le_bytes());
                out.push(e.changes.len() as u8);
                for c in &e.changes {
                    put_str8(&mut out, &c.name);
                    put16(&mut out, c.freq);
                    put16(&mut out, c.change as u16);
                }
            }
            Self::SubOffer(o) => {
                out.push(kind::SUB_OFFER);
                put32(&mut out, o.match_id);
                put_str8(&mut out, &o.match_type);
                put16(&mut out, o.freq);
                out.push(o.ship.unwrap_or(SPECTATOR));
                put32(&mut out, o.expires.unwrap_or(NO_U32));
            }
            Self::Result(r) => {
                out.push(kind::RESULT);
                put16(&mut out, r.req);
                out.push(r.action.byte());
                out.push(r.status);
                put_str8(&mut out, &r.message);
            }
            Self::GroupState(g) => {
                out.push(kind::GROUP_STATE);
                out.push(g.members.len() as u8);
                for m in &g.members {
                    put_str8(&mut out, m);
                }
                put_str8(&mut out, g.invite_from.as_deref().unwrap_or(""));
                put32(&mut out, g.invite_ticks.unwrap_or(NO_U32));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn slot(name: &str) -> Slot {
        Slot {
            name: name.into(),
            ship: 1,
            lives: Some(2),
            ready: true,
            lagged_out: false,
            sub_wanted: true,
            lagouts: 1,
            rating: Some(1200),
        }
    }

    fn team(freq: u16, slots: Vec<Slot>) -> Team {
        Team {
            freq,
            score: 3,
            rating: None,
            win_pct: Some(55),
            slots,
        }
    }

    fn every_message() -> Vec<MatchmakingMessage> {
        use MatchmakingMessage as M;
        vec![
            M::StatusReq,
            M::Join {
                req: 7,
                queue: "2v2".into(),
            },
            M::Leave {
                req: 8,
                queue: String::new(),
            },
            M::SubAccept {
                req: 9,
                match_id: 42,
            },
            M::Ready {
                req: 10,
                ready: true,
            },
            M::Group {
                req: 11,
                op: GroupOp::Invite,
                name: "luma".into(),
            },
            M::Group {
                req: 12,
                op: GroupOp::Disband,
                name: String::new(),
            },
            M::Queues(Queues {
                queues: vec![Queue {
                    name: "2v2".into(),
                    description: "Two on two.".into(),
                    solo: true,
                    groups: false,
                    queued: 4,
                    est_wait: None,
                    state: QueueState::Searching,
                    wait: 12,
                }],
                hold: Some(0),
            }),
            M::Queues(Queues::default()),
            M::MatchState(MatchState {
                match_id: 42,
                match_type: "2v2".into(),
                phase: Phase::ReadyCheck,
                ticks_left: None,
                teams: vec![
                    team(10, vec![slot("luma"), slot("")]),
                    team(20, vec![slot("rook")]),
                ],
            }),
            M::MatchEnd(MatchEnd {
                match_id: 42,
                winner: None,
                reason: 9,
                game_id: Some(4711),
                changes: vec![RatingChange {
                    name: "luma".into(),
                    freq: 10,
                    change: -12,
                }],
            }),
            M::SubOffer(SubOffer {
                match_id: 42,
                match_type: "2v2".into(),
                freq: 20,
                ship: Some(3),
                expires: None,
            }),
            M::Result(MmResult {
                req: 7,
                action: Action::Group,
                status: status::NOT_FOUND,
                message: "No invite from rook.".into(),
            }),
            M::GroupState(GroupState {
                members: vec!["luma".into(), "rook".into()],
                invite_from: Some("kestrel".into()),
                invite_ticks: Some(6000),
            }),
        ]
    }

    #[test]
    fn every_message_round_trips() {
        for m in every_message() {
            let b = m.encode().unwrap();
            assert_eq!(MatchmakingMessage::decode(&b).unwrap(), m, "{b:02x?}");
        }
    }

    #[test]
    fn decoding_never_panics_on_any_prefix() {
        for m in every_message() {
            let b = m.encode().unwrap();
            for n in 0..b.len() {
                let _ = MatchmakingMessage::decode(&b[..n]);
            }
        }
    }

    #[test]
    fn sentinels_and_wrapping_lengths_are_refused() {
        use MatchmakingMessage as M;
        let mut ms = match &every_message()[9] {
            M::MatchState(m) => m.clone(),
            _ => unreachable!(),
        };
        ms.teams[0].rating = Some(0xFFFF);
        assert!(M::MatchState(ms.clone()).encode().is_err());
        ms.teams[0].rating = None;
        ms.teams[0].slots[0].lives = Some(255);
        assert!(M::MatchState(ms).encode().is_err());
        let long = "x".repeat(256);
        let r = M::Result(MmResult {
            req: 1,
            action: Action::Join,
            status: 0,
            message: long,
        });
        assert!(r.encode().is_err());
        let sub = M::SubOffer(SubOffer {
            match_id: 1,
            match_type: "2v2".into(),
            freq: 1,
            ship: Some(SPECTATOR),
            expires: None,
        });
        assert!(sub.encode().is_err(), "8 is spelled None");
    }

    #[test]
    fn direction() {
        let all = every_message();
        assert!(all[..7].iter().all(MatchmakingMessage::is_c2s));
        assert!(!all[7..].iter().any(MatchmakingMessage::is_c2s));
    }
}
