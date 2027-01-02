//! The Open SubSpace extension frame and capability handshake.
//!
//! Every extension travels in one game packet type, the extension frame, in
//! both directions. A client offers its capabilities and installed packs with
//! [`Caps`] right after login; a server that supports extensions answers with
//! [`CapsAck`], granting a subset and giving each pack a `pack_idx`. After
//! that, packs exchange opaque [`Message::Data`] on their `pack_idx`. A client
//! that offers `pack_list` gets the pack list in [`PackList`] frames right
//! after the `CAPS_ACK` instead, so a zone can offer more packs than fit in
//! one frame: [`split_pack_list`] builds them and [`PackListBuilder`] puts
//! them back together. Packs the zone adds later in the session follow in
//! [`PackListAdd`] frames ([`split_pack_list_add`],
//! [`PackListBuilder::add_more`]).
//!
//! The wire format is specified in the `extension-packet` page of the
//! Open SubSpace extension spec (version 0.19.0, draft), together with
//! conformance vectors that `tests/ext_vectors.rs` runs against this module.
//!
//! The submodules hold the messages of the capabilities and packs built on
//! the frame:
//!
//! - [`pos`]: the extended positions (`POS_EXT`);
//! - [`tile`]: the live tile overlay (`TILE_LAYER`);
//! - [`rate`]: the faster position rate (`position_rate`);
//! - [`compress`]: zstd-compressed large reliable packets (`COMPRESSED`);
//! - [`commands`]: command discovery (`CMD_LIST_REQ`, `CMD_LIST`,
//!   `CMD_LIST_CHANGED`);
//! - [`settings`]: pack settings (`SETTINGS`, `SETTINGS_SET`,
//!   `SETTINGS_RESULT`);
//! - [`banners`]: animated banners (`BANNER_SEQ`, `BANNER_SEQ_SET`);
//! - [`voice`], [`shop`], [`bots`] and [`matchmaking`]: those packs' `DATA`
//!   payloads (and the shop's request rules).
//!
//! [`StaffLevels`] carries the zone's staff levels for the player list
//! (`STAFF_LEVELS`): [`split_staff_levels`] builds the frames and
//! [`StaffList`] keeps the tags a client shows. [`LevelFile`] is a live
//! swap or removal of one of the arena's graphics files (`LEVEL_FILE`).
//! [`cues::Cue`] asks the client to play one of a pack's own sounds or its
//! music (`CUE`), on that pack's `pack_idx`.
//!
//! # Provisional type byte
//!
//! The frame uses type byte [`TYPE`] (`0x40`). That choice is **draft** until
//! unmodified Continuum clients are shown to ignore it; if they do not, it
//! moves to `0x26` with the framing unchanged.
//!
//! # Errors never disconnect
//!
//! Every [`ExtError`] means "drop this frame". [`ExtError::is_ignorable`]
//! marks the two a receiver must silently ignore (an unknown `proto` or
//! `msg`); none of them is a reason to disconnect a client.
//!
//! # Example
//!
//! ```
//! use oss_proto::ext::{Frame, Message, Via};
//!
//! let bytes = [0x40, 0x01, 0x10, 0x00, 0x00, 0x00, 0x02, 0x00, 0x01, 0x02];
//! let frame = Frame::decode(&bytes, Via::DATAGRAM).unwrap();
//! assert_eq!(frame.pack_idx, 0);
//! assert_eq!(frame.message, Message::Data(vec![0x01, 0x02]));
//! assert_eq!(frame.encode(Via::DATAGRAM).unwrap(), bytes);
//! ```

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

pub mod banners;
pub mod bots;
pub mod commands;
pub mod compress;
pub mod cues;
pub mod matchmaking;
pub mod mirror;
pub mod pos;
pub mod rate;
pub mod settings;
pub mod shop;
pub mod tile;
pub mod voice;

/// Extension frame type byte, both directions. **Provisional**: see the
/// [module documentation](self#provisional-type-byte).
pub const TYPE: u8 = 0x40;
/// The wire version this module implements.
pub const PROTO: u8 = 1;
/// `pack_idx` of every control message.
pub const CONTROL: u16 = 0xFFFF;
/// Size of the frame header.
pub const HEADER_LEN: usize = 8;
/// Frame limit for datagrams until `max_datagram` is granted.
pub const DEFAULT_FRAME_LIMIT: usize = 480;
/// Bytes kept free in a datagram for the core, reliable and cipher headers.
pub const DATAGRAM_OVERHEAD: usize = 32;
/// Largest frame, header included, in a sized transfer (16 MiB).
pub const MAX_SIZED: usize = 16 * 1024 * 1024;

const FLAG_LONG: u8 = 0x01;

/// `msg` values.
pub mod msg {
    /// Client capabilities and installed packs (C2S).
    pub const CAPS: u8 = 0x01;
    /// Granted capabilities and pack indexes (S2C).
    pub const CAPS_ACK: u8 = 0x02;
    /// Request a pack archive by hash (C2S).
    pub const PACK_WANT: u8 = 0x03;
    /// A pack archive (S2C).
    pub const PACK_BLOB: u8 = 0x04;
    /// A requested pack cannot be sent (S2C).
    pub const PACK_UNAVAILABLE: u8 = 0x05;
    /// A large reliable packet, compressed (both directions), see
    /// [`compress`](super::compress).
    pub const COMPRESSED: u8 = 0x06;
    /// Opaque pack data (both directions).
    pub const DATA: u8 = 0x10;
    /// Live tile overlay (S2C), see [`tile`](super::tile).
    pub const TILE_LAYER: u8 = 0x11;
    /// Ship drawing and collision override (S2C).
    pub const SHIP_VISUAL: u8 = 0x12;
    /// Extended positions (S2C), see [`pos`](super::pos).
    pub const POS_EXT: u8 = 0x13;
    /// Ask for the commands the player may use (C2S), see
    /// [`commands`](super::commands).
    pub const CMD_LIST_REQ: u8 = 0x14;
    /// The commands the player may use (S2C).
    pub const CMD_LIST: u8 = 0x15;
    /// The command list changed (S2C).
    pub const CMD_LIST_CHANGED: u8 = 0x16;
    /// The zone's pack list, after a `CAPS_ACK` that grants `pack_list` (S2C).
    pub const PACK_LIST: u8 = 0x17;
    /// One pack's settings in the player's arena (S2C), see
    /// [`settings`](super::settings).
    pub const SETTINGS: u8 = 0x18;
    /// A change to one pack's settings (C2S).
    pub const SETTINGS_SET: u8 = 0x19;
    /// The answer to a `SETTINGS_SET` (S2C).
    pub const SETTINGS_RESULT: u8 = 0x1A;
    /// Packs added to the zone's list during the session, after its
    /// `PACK_LIST` (S2C).
    pub const PACK_LIST_ADD: u8 = 0x1B;
    /// A player's banner sequence, or the arena's banner options (S2C),
    /// read with [`banners::BannerSeq`](super::banners::BannerSeq).
    pub const BANNER_SEQ: u8 = 0x1C;
    /// The client's own banner sequence (C2S), read with
    /// [`banners::BannerSeqSet`](super::banners::BannerSeqSet).
    pub const BANNER_SEQ_SET: u8 = 0x1D;
    /// Arena HUD policy (S2C).
    pub const HUD_POLICY: u8 = 0x1E;
    /// The staff levels of players in the arena (S2C), see
    /// [`StaffLevels`](super::StaffLevels).
    pub const STAFF_LEVELS: u8 = 0x1F;
    /// A live swap or removal of one of the arena's graphics files (S2C),
    /// see [`LevelFile`](super::LevelFile).
    pub const LEVEL_FILE: u8 = 0x20;
    /// Play, loop or stop one of a pack's own sounds or its music (S2C), on
    /// the pack's `pack_idx`, see [`cues::Cue`](super::cues::Cue).
    pub const CUE: u8 = 0x21;
    /// Fetch a pack archive from a mirror over HTTPS (S2C), see
    /// [`PackLocation`](super::PackLocation).
    pub const PACK_LOCATION: u8 = 0x22;
    /// The client holds a pack it fetched from a mirror (C2S).
    pub const PACK_HAVE: u8 = 0x23;
}

/// Capability ids.
pub mod cap {
    /// Extended position payloads.
    pub const POSITIONS_EXT: u8 = 0x01;
    /// `TILE_LAYER` messages.
    pub const TILE_LAYER: u8 = 0x02;
    /// `SHIP_VISUAL` messages.
    pub const SHIP_VISUAL: u8 = 0x03;
    /// Compression algorithms, in preference order.
    pub const COMPRESS: u8 = 0x04;
    /// Largest core datagram both peers accept.
    pub const MAX_DATAGRAM: u8 = 0x05;
    /// Alternative transports, in preference order.
    pub const TRANSPORT: u8 = 0x06;
    /// Token login over the extension frame.
    pub const LOGIN_TOKEN: u8 = 0x07;
    /// Ticks between the client's position packets (`position-rate`).
    pub const POSITION_RATE: u8 = 0x08;
    /// Command discovery (`commands`).
    pub const COMMANDS: u8 = 0x09;
    /// The player's own packs may run in this zone (`personal_packs`), with
    /// scope ids in preference order.
    pub const PERSONAL_PACKS: u8 = 0x0A;
    /// The pack list goes in `PACK_LIST` frames after `CAPS_ACK`.
    pub const PACK_LIST: u8 = 0x0B;
    /// Per-arena pack settings (`pack_settings`).
    pub const PACK_SETTINGS: u8 = 0x0C;
    /// The client may draw the pilot's own graphics for the pilot alone
    /// (`own_graphics`).
    pub const OWN_GRAPHICS: u8 = 0x0D;
    /// Banners as sequences of frames (`animated_banners`).
    pub const ANIMATED_BANNERS: u8 = 0x0E;
    /// HUD layout policy (`hud_layout`).
    pub const HUD_LAYOUT: u8 = 0x0F;
    /// Pack entries may carry the pack's signature (`pack_signatures`).
    pub const PACK_SIGNATURES: u8 = 0x10;
    /// The zone may send `STAFF_LEVELS` (`staff_levels`).
    pub const STAFF_LEVELS: u8 = 0x11;
    /// The zone may send `LEVEL_FILE` (`level_file_swap`).
    pub const LEVEL_FILE_SWAP: u8 = 0x12;
    /// The zone may send `CUE` (`pack_cues`).
    pub const PACK_CUES: u8 = 0x13;
    /// The zone may answer `PACK_WANT` with `PACK_LOCATION` (`pack_http`).
    pub const PACK_HTTP: u8 = 0x14;
}

/// Compression algorithm ids, for [`Capabilities::compress`].
pub mod compression {
    /// Zstandard.
    pub const ZSTD: u8 = 0x01;
}

/// Transport ids, for [`Capabilities::transport`].
pub mod transport {
    /// QUIC.
    pub const QUIC: u8 = 0x01;
}

/// Personal pack scope ids, for [`Capabilities::personal_packs`] (spec page
/// `pack-format`, "Personal packs").
pub mod personal_scope {
    /// Every personal pack that passes its checks may run.
    pub const ALL: u8 = 0x01;
    /// Only personal packs that are HUD styles may run (since
    /// extension-packet 0.15.0).
    pub const HUD_STYLE: u8 = 0x02;
}

const KNOWN_COMPRESSION: &[u8] = &[compression::ZSTD];
const KNOWN_TRANSPORT: &[u8] = &[transport::QUIC];
const KNOWN_PERSONAL_SCOPES: &[u8] = &[personal_scope::ALL, personal_scope::HUD_STYLE];

/// Allowed range of a `max_datagram` value.
pub const MAX_DATAGRAM_RANGE: core::ops::RangeInclusive<u16> = 512..=1400;

/// Allowed range of a `position_rate` delay, in ticks.
pub const POSITION_RATE_RANGE: core::ops::RangeInclusive<u8> = 1..=100;

/// How a frame arrived, or how it will be sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Via {
    /// An ordinary game datagram, with the session's frame limit.
    Datagram {
        /// Largest frame accepted, header included.
        max_frame: usize,
    },
    /// The original protocol's sized transfer.
    Sized,
}

impl Via {
    /// A datagram with the default frame limit.
    pub const DATAGRAM: Via = Via::Datagram {
        max_frame: DEFAULT_FRAME_LIMIT,
    };
}

/// Why an extension frame or payload was refused. Every variant means the
/// frame is dropped; none is a reason to disconnect a client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ExtError {
    /// The input ended before a complete header, payload or field.
    Truncated,
    /// Byte 0 is not [`TYPE`].
    WrongType(u8),
    /// `proto` is not [`PROTO`]. Ignore the frame.
    UnknownProto(u8),
    /// `msg` is not known. Ignore the frame.
    UnknownMsg(u8),
    /// A message body's `kind` is not known (for example a
    /// [`tile::TileLayer`] body). Ignore the message.
    UnknownKind(u8),
    /// More bytes follow the header than `len` says.
    LengthMismatch,
    /// The frame exceeds its size limit.
    Oversize,
    /// A control message not on [`CONTROL`], or `DATA` or `CUE` on it.
    BadPackIdx,
    /// A field outside its allowed values, or the long flag misused.
    Malformed(&'static str),
    /// A `CAPS_ACK` grants something its `CAPS` did not offer.
    NotOffered,
}

impl ExtError {
    /// The error's name in the spec and its conformance vectors.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Truncated => "truncated",
            Self::WrongType(_) => "wrong_type",
            Self::UnknownProto(_) => "unknown_proto",
            Self::UnknownMsg(_) => "unknown_msg",
            Self::UnknownKind(_) => "unknown_kind",
            Self::LengthMismatch => "length_mismatch",
            Self::Oversize => "oversize",
            Self::BadPackIdx => "bad_pack_idx",
            Self::Malformed(_) => "malformed",
            Self::NotOffered => "not_offered",
        }
    }

    /// True for the errors a receiver must ignore without any complaint: a
    /// newer `proto`, an unknown `msg` or an unknown body `kind`, which a later
    /// peer may send.
    pub fn is_ignorable(&self) -> bool {
        matches!(
            self,
            Self::UnknownProto(_) | Self::UnknownMsg(_) | Self::UnknownKind(_)
        )
    }
}

impl fmt::Display for ExtError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::WrongType(t) => write!(f, "extension frame: wrong type 0x{t:02X}"),
            Self::UnknownProto(p) => write!(f, "extension frame: unknown proto {p}"),
            Self::UnknownMsg(m) => write!(f, "extension frame: unknown msg 0x{m:02X}"),
            Self::UnknownKind(k) => write!(f, "extension message: unknown kind {k}"),
            Self::Malformed(what) => write!(f, "extension frame: malformed {what}"),
            other => write!(f, "extension frame: {}", other.code()),
        }
    }
}

impl core::error::Error for ExtError {}

/// Negotiated capabilities, as offered in [`Caps`] or granted in [`CapsAck`].
///
/// `compress`, `transport` and `personal_packs` hold known ids only, in the
/// order received
/// (unknown ones are dropped when decoding a `CAPS`); empty means the
/// capability is absent.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Capabilities {
    /// Extended position payloads.
    pub positions_ext: bool,
    /// `TILE_LAYER` messages.
    pub tile_layer: bool,
    /// `SHIP_VISUAL` messages.
    pub ship_visual: bool,
    /// Compression algorithm ids ([`compression`]), in preference order.
    pub compress: Vec<u8>,
    /// Largest core datagram, in [`MAX_DATAGRAM_RANGE`].
    pub max_datagram: Option<u16>,
    /// Transport ids ([`transport`]), in preference order.
    pub transport: Vec<u8>,
    /// Token login.
    pub login_token: bool,
    /// Ticks between the client's position packets, in
    /// [`POSITION_RATE_RANGE`]: in `CAPS` the shortest the client can send
    /// at, in `CAPS_ACK` the delay it uses (see [`rate`]).
    pub position_rate: Option<u8>,
    /// Command discovery: `CMD_LIST_REQ`, `CMD_LIST` and `CMD_LIST_CHANGED`
    /// (see [`commands`]).
    pub commands: bool,
    /// Personal pack scope ids ([`personal_scope`]), in preference order: in
    /// `CAPS` the scopes the client can enforce, in `CAPS_ACK` the one the
    /// zone allows. Empty means the player's own packs stay off.
    pub personal_packs: Vec<u8>,
    /// The pack list follows `CAPS_ACK` in `PACK_LIST` frames, and `CAPS_ACK`
    /// lists no packs.
    pub pack_list: bool,
    /// Pack settings: `SETTINGS`, `SETTINGS_SET` and `SETTINGS_RESULT` (see
    /// [`settings`]).
    pub pack_settings: bool,
    /// The pilot's own graphics, drawn for the pilot alone (`own_graphics`).
    pub own_graphics: bool,
    /// Animated banners: `BANNER_SEQ` and `BANNER_SEQ_SET` (see
    /// [`banners`]).
    pub animated_banners: bool,
    /// The client understands `HUD_POLICY`.
    pub hud_layout: bool,
    /// Pack entries may carry the pack's signature (`pack_signatures`; see
    /// [`AckPack::signature`]).
    pub pack_signatures: bool,
    /// The zone may send `STAFF_LEVELS` ([`StaffLevels`]).
    pub staff_levels: bool,
    /// The zone may send `LEVEL_FILE` ([`LevelFile`]): live swaps of the
    /// arena's graphics files.
    pub level_file_swap: bool,
    /// The zone may send `CUE` ([`cues::Cue`]): a pack's own sounds and
    /// music, played by the client.
    pub pack_cues: bool,
    /// The zone may answer `PACK_WANT` with `PACK_LOCATION`
    /// ([`PackLocation`]), sending the client to a mirror. A client offers it
    /// only while its player allows mirror fetching.
    pub pack_http: bool,
}

/// A pack, as listed in `CAPS` and `CAPS_ACK`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackEntry {
    /// Pack id: 1–64 of lower-case ASCII letters, digits, `.`, `-`, `_`.
    pub id: String,
    /// Major, minor, patch.
    pub version: [u16; 3],
    /// SHA-256 of the pack archive.
    pub sha256: [u8; 32],
}

/// A pack in a `CAPS_ACK`, with the index assigned to it for this session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AckPack {
    /// The pack.
    pub pack: PackEntry,
    /// Required (`true`) or optional.
    pub required: bool,
    /// Index its `DATA` frames carry, `0..=0xFFFE`.
    pub pack_idx: u16,
    /// The pack's signature, carried as the publisher made it (spec page
    /// `extension-packet`, "Signed pack entries"): `pack_flags` bit 2 and 96
    /// bytes after `pack_idx`. Only for a session that granted
    /// `pack_signatures`; the client verifies it against its own trusted
    /// keys before relying on it.
    pub signature: Option<PackSignature>,
}

/// A signed pack entry's signature: the signature file's public key and
/// signature (spec page `pack-format`, "Signatures").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackSignature {
    /// Ed25519 public key.
    pub key: [u8; 32],
    /// Ed25519 signature.
    pub sig: [u8; 64],
}

/// `pack_flags` bit 2: the entry carries a [`PackSignature`].
const PACK_SIGNED: u8 = 0x04;

/// `CAPS` (C2S): what the client offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Caps {
    /// Highest extension protocol the client implements (non-zero).
    pub ext_protocol: u8,
    /// Highest pack script API version the client implements (non-zero).
    pub api_version: u8,
    /// Offered capabilities.
    pub caps: Capabilities,
    /// Packs the client already holds.
    pub packs: Vec<PackEntry>,
}

/// `CAPS_ACK` (S2C): what the server grants.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapsAck {
    /// Protocol chosen (non-zero, at most the client's).
    pub ext_protocol: u8,
    /// Granted capabilities; `compress`, `transport` and `personal_packs`
    /// name one id each.
    pub caps: Capabilities,
    /// Packs and their session indexes.
    pub packs: Vec<AckPack>,
}

/// `PACK_LIST` (S2C): part or all of the zone's pack list, for a client
/// granted `pack_list`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackList {
    /// Number of packs in the whole list, the same in every frame of it.
    pub total: u16,
    /// This frame's entries (at most `total`, at most 255), each `pack_idx`
    /// unique.
    pub packs: Vec<AckPack>,
}

/// `PACK_LIST_ADD` (S2C): a catalogue update, packs the zone added to its
/// list during the session, for a client granted `pack_list`. Sent only
/// after the session's `PACK_LIST` is complete.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackListAdd {
    /// The new entries (1–255), each `pack_idx` unique and not yet assigned
    /// in the session.
    pub packs: Vec<AckPack>,
}

/// Largest `SHIP_VISUAL` `radius_px`; above it the message is malformed.
pub const MAX_SHIP_RADIUS_PX: u16 = 1024;

/// `SHIP_VISUAL` (S2C).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShipVisual {
    /// Player id.
    pub pid: u16,
    /// Collision radius in pixels, 0 to [`MAX_SHIP_RADIUS_PX`]; 0 is the stock
    /// radius.
    pub radius_px: u16,
    /// Ship 0–7.
    pub ship_kind: u8,
    /// A ship sheet from one of the receiver's packs, if any.
    pub sprite: Option<ShipSprite>,
}

/// The sprite a `SHIP_VISUAL` draws: a ship sheet in one of the packs the
/// receiver was sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShipSprite {
    /// Ship sheet id, 1–65535.
    pub sprite_id: u16,
    /// The receiver's `pack_idx` of the pack holding the sheet, 0–`0xFFFE`.
    /// It differs between receivers, so each one is sent its own.
    pub sheet_pack_idx: u16,
}

impl ShipVisual {
    /// Checks the fields the spec bounds: `radius_px`, `ship_kind`, and a
    /// sprite's `sprite_id` (not 0) and `sheet_pack_idx` (not `0xFFFF`).
    fn check(&self) -> Result<(), ExtError> {
        if self.radius_px > MAX_SHIP_RADIUS_PX {
            return Err(ExtError::Malformed("radius_px"));
        }
        if self.ship_kind > 7 {
            return Err(ExtError::Malformed("ship_kind"));
        }
        if let Some(sprite) = self.sprite {
            if sprite.sprite_id == 0 {
                return Err(ExtError::Malformed("sprite_id"));
            }
            if sprite.sheet_pack_idx == CONTROL {
                return Err(ExtError::Malformed("sheet_pack_idx"));
            }
        }
        Ok(())
    }
}

/// The arena's rule for HUD slots.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HudPolicy {
    /// Wire version, currently zero.
    pub version: u8,
    /// Slots available to packs (bits 0 through 9).
    pub pack_slots: u16,
    /// Whether personal styles are allowed.
    pub personal_styles: bool,
}

const HUD_SLOT_MASK: u16 = 0x03ff;

/// Last valid policy in an arena's datagrams, if `hud_layout` was granted.
pub fn hud_policy(
    granted: bool,
    frames: impl IntoIterator<Item = impl AsRef<[u8]>>,
) -> Option<HudPolicy> {
    if !granted {
        return None;
    }
    let mut policy = None;
    for bytes in frames {
        if let Ok(Frame {
            message: Message::HudPolicy(p),
            ..
        }) = Frame::decode(bytes.as_ref(), Via::DATAGRAM)
        {
            policy = Some(p);
        }
    }
    policy
}

/// Staff levels as `STAFF_LEVELS` carries them.
pub mod staff_level {
    /// Not shown as staff.
    pub const NONE: u8 = 0;
    /// A mod, tagged `M`.
    pub const MOD: u8 = 1;
    /// An smod, tagged `S`.
    pub const SMOD: u8 = 2;
    /// A sysop, tagged `Z`.
    pub const SYSOP: u8 = 3;
}

/// One player's entry in a `STAFF_LEVELS` body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StaffEntry {
    /// The player.
    pub pid: u16,
    /// A [`staff_level`]: 0 none, 1 mod, 2 smod, 3 sysop.
    pub level: u8,
}

/// `STAFF_LEVELS` (S2C, `0x1F`): the staff levels of players in the
/// receiver's arena, for the tags in its player list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StaffLevels {
    /// Wire version, currently zero.
    pub version: u8,
    /// `true`: the entries are the whole list and replace it; `false`: they
    /// update it.
    pub full: bool,
    /// The entries, in the order sent; no pid twice.
    pub entries: Vec<StaffEntry>,
}

impl StaffLevels {
    fn check(&self) -> Result<(), ExtError> {
        if self.version != 0 {
            return Err(ExtError::Malformed("version"));
        }
        check_staff_entries(&self.entries)
    }
}

fn check_staff_entries(entries: &[StaffEntry]) -> Result<(), ExtError> {
    let mut seen = alloc::collections::BTreeSet::new();
    for e in entries {
        if e.level > staff_level::SYSOP {
            return Err(ExtError::Malformed("level"));
        }
        if !seen.insert(e.pid) {
            return Err(ExtError::Malformed("pid twice"));
        }
    }
    Ok(())
}

/// Bytes of a `STAFF_LEVELS` frame before its entries: header, version,
/// full, count.
const STAFF_LEVELS_EMPTY: usize = HEADER_LEN + 1 + 1 + 2;
/// Bytes of one `STAFF_LEVELS` entry.
const STAFF_ENTRY_LEN: usize = 3;

/// Splits a staff list into `STAFF_LEVELS` frames of at most `max_frame`
/// bytes each, in the order given. With `full`, the first frame is a full
/// list of the first part (an empty list gives one empty full frame) and the
/// rest are updates; without it every frame is an update and an empty list
/// gives no frames. Send them in order in reliable datagrams, never in a
/// sized transfer.
///
/// Fails with [`ExtError::Oversize`] if `max_frame` holds no entry, and with
/// [`ExtError::Malformed`] for a level above 3 or a pid twice.
pub fn split_staff_levels(
    entries: &[StaffEntry],
    full: bool,
    max_frame: usize,
) -> Result<Vec<Frame>, ExtError> {
    check_staff_entries(entries)?;
    if STAFF_LEVELS_EMPTY + STAFF_ENTRY_LEN > max_frame {
        return Err(ExtError::Oversize);
    }
    let per = ((max_frame - STAFF_LEVELS_EMPTY) / STAFF_ENTRY_LEN).min(usize::from(u16::MAX));
    let mut frames: Vec<Frame> = entries
        .chunks(per)
        .enumerate()
        .map(|(i, part)| {
            Frame::control(Message::StaffLevels(StaffLevels {
                version: 0,
                full: full && i == 0,
                entries: part.to_vec(),
            }))
        })
        .collect();
    if full && frames.is_empty() {
        frames.push(Frame::control(Message::StaffLevels(StaffLevels {
            version: 0,
            full: true,
            entries: Vec::new(),
        })));
    }
    Ok(frames)
}

/// The staff tags a client keeps for its arena (spec page
/// `extension-packet`, "What a client does"): empty on entry, replaced by a
/// full list, updated entry by entry, and a player who leaves is dropped.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StaffList {
    levels: alloc::collections::BTreeMap<u16, u8>,
}

impl StaffList {
    /// An empty list.
    pub fn new() -> Self {
        Self::default()
    }

    /// The player entered an arena: the list starts empty.
    pub fn enter(&mut self) {
        self.levels.clear();
    }

    /// A player left the arena.
    pub fn leave(&mut self, pid: u16) {
        self.levels.remove(&pid);
    }

    /// Applies a decoded `STAFF_LEVELS`. An entry with a level above 3,
    /// which only a hand-built body can hold, is ignored.
    pub fn apply(&mut self, msg: &StaffLevels) {
        if msg.full {
            self.levels.clear();
        }
        for e in &msg.entries {
            match e.level {
                staff_level::NONE => {
                    self.levels.remove(&e.pid);
                }
                level if level <= staff_level::SYSOP => {
                    self.levels.insert(e.pid, level);
                }
                _ => {}
            }
        }
    }

    /// Applies a received datagram if it is a valid `STAFF_LEVELS` within
    /// the session's frame limit `max_frame` ([`Grant::max_frame`], or
    /// [`DEFAULT_FRAME_LIMIT`] without `max_datagram`); anything else changes
    /// nothing. Returns whether it applied.
    pub fn apply_datagram(&mut self, bytes: &[u8], max_frame: usize) -> bool {
        match Frame::decode(bytes, Via::Datagram { max_frame }) {
            Ok(Frame {
                message: Message::StaffLevels(m),
                ..
            }) => {
                self.apply(&m);
                true
            }
            _ => false,
        }
    }

    /// A player's level, 0 when not listed.
    pub fn level(&self, pid: u16) -> u8 {
        self.levels.get(&pid).copied().unwrap_or(staff_level::NONE)
    }

    /// A player's tag: `M`, `S` or `Z`, or `None` when not listed.
    pub fn tag(&self, pid: u16) -> Option<char> {
        staff_tag(self.level(pid))
    }

    /// Every listed player and their level, by pid.
    pub fn iter(&self) -> impl Iterator<Item = (u16, u8)> + '_ {
        self.levels.iter().map(|(&p, &l)| (p, l))
    }
}

/// The player-list tag for a level: `M` mod, `S` smod, `Z` sysop, `None`
/// otherwise.
pub fn staff_tag(level: u8) -> Option<char> {
    match level {
        staff_level::MOD => Some('M'),
        staff_level::SMOD => Some('S'),
        staff_level::SYSOP => Some('Z'),
        _ => None,
    }
}

/// What a [`LevelFile`] does to the file it names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LevelFileAction {
    /// The file is replaced, or added, by this one.
    Swap {
        /// The SHA-256 of `file`, as the zone sent it.
        sha256: [u8; 32],
        /// The file, 1 to [`LEVEL_FILE_MAX`] bytes.
        file: Vec<u8>,
    },
    /// The file is taken away.
    Remove,
}

/// Largest file a `LEVEL_FILE` swap carries: 8 MiB, the limit of zone-link's
/// graphics file check.
pub const LEVEL_FILE_MAX: usize = 8 * 1024 * 1024;

/// Length of a graphics file's name: `zlgfx-`, 16 lower-case hex digits and
/// `.lvz`.
const LEVEL_FILE_NAME_LEN: usize = 26;

/// Whether `name` is a graphics file's name as zone-link gives it: `zlgfx-`,
/// 16 lower-case hex digits and `.lvz`.
pub fn level_file_name_ok(name: &[u8]) -> bool {
    name.len() == LEVEL_FILE_NAME_LEN
        && name.starts_with(b"zlgfx-")
        && name.ends_with(b".lvz")
        && name[6..22]
            .iter()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(c))
}

/// `LEVEL_FILE` (S2C, `0x20`): a live swap or removal of one of the
/// receiver's arena's graphics files. What a client does with it (its stays,
/// the kept `seq` per file, the level file check, wearing the file) is the
/// client's; this is the message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LevelFile {
    /// Wire version, currently zero.
    pub version: u8,
    /// Which of the receiver's arena stays it is for, from 1: the number of
    /// core `0x02` (entering arena) packets the server had sent the receiver
    /// in the session.
    pub stay: u32,
    /// The file's swap number in the arena, from 1.
    pub seq: u32,
    /// The file's name: see [`level_file_name_ok`].
    pub name: String,
    /// A swap, with the file, or a removal.
    pub action: LevelFileAction,
}

impl LevelFile {
    fn check(&self) -> Result<(), ExtError> {
        if self.version != 0 {
            return Err(ExtError::Malformed("version"));
        }
        if self.stay == 0 {
            return Err(ExtError::Malformed("stay"));
        }
        if self.seq == 0 {
            return Err(ExtError::Malformed("seq"));
        }
        if !level_file_name_ok(self.name.as_bytes()) {
            return Err(ExtError::Malformed("name"));
        }
        if let LevelFileAction::Swap { file, .. } = &self.action
            && (file.is_empty() || file.len() > LEVEL_FILE_MAX)
        {
            return Err(ExtError::Malformed("size"));
        }
        Ok(())
    }
}

/// The mirror's `want_flags` bit in `PACK_WANT`: ask for `PACK_BLOB`, not a
/// `PACK_LOCATION`.
const WANT_NO_LOCATION: u8 = 0x01;

/// `PACK_LOCATION` (S2C): fetch the archive of `sha256` from `url`, checking
/// its length and hash; see [`mirror`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackLocation {
    /// The hash asked for.
    pub sha256: [u8; 32],
    /// The archive's length in bytes, 1–[`mirror::MAX_SIZE`].
    pub size: u32,
    /// The mirror URL, passing [`mirror::url_ok`] with [`mirror::URL_MAX`].
    pub url: String,
}

impl PackLocation {
    fn check(&self) -> Result<(), ExtError> {
        if self.size == 0 || self.size > mirror::MAX_SIZE {
            return Err(ExtError::Malformed("size"));
        }
        if !mirror::url_ok(self.url.as_bytes(), mirror::URL_MAX) {
            return Err(ExtError::Malformed("url"));
        }
        Ok(())
    }
}

/// An extension message body. Later versions of the spec may add messages.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Message {
    /// `CAPS` (C2S).
    Caps(Caps),
    /// `CAPS_ACK` (S2C).
    CapsAck(CapsAck),
    /// `PACK_WANT` (C2S): the hash of the wanted archive.
    PackWant {
        /// SHA-256 of the archive.
        sha256: [u8; 32],
    },
    /// `PACK_WANT` with the no-location bit (C2S): the one fallback request
    /// after a failed mirror fetch, answered only with `PACK_BLOB` or
    /// `PACK_UNAVAILABLE`.
    PackWantNoLocation {
        /// SHA-256 of the archive.
        sha256: [u8; 32],
    },
    /// `PACK_BLOB` (S2C). Check `sha256` against `zip` before using it.
    PackBlob {
        /// SHA-256 the archive should have.
        sha256: [u8; 32],
        /// The archive bytes, untrusted.
        zip: Vec<u8>,
    },
    /// `PACK_UNAVAILABLE` (S2C).
    PackUnavailable {
        /// The hash asked for.
        sha256: [u8; 32],
        /// 1 not found, 2 refused, 3 busy; other values as received.
        reason: u8,
    },
    /// `COMPRESSED` (both): the body, read with [`compress::decompress`].
    Compressed(Vec<u8>),
    /// `DATA` (both): the payload of the pack at the frame's `pack_idx`.
    Data(Vec<u8>),
    /// `TILE_LAYER` (S2C): the body, read with [`tile::TileLayer::decode`].
    TileLayer(Vec<u8>),
    /// `SHIP_VISUAL` (S2C).
    ShipVisual(ShipVisual),
    /// `POS_EXT` (S2C), sent only to peers granted `positions_ext`.
    PosExt(pos::PosExt),
    /// `CMD_LIST_REQ` (C2S): the body, read with [`commands::decode_req`].
    CmdListReq(Vec<u8>),
    /// `CMD_LIST` (S2C): the body, read with [`commands::CmdList::decode`].
    CmdList(Vec<u8>),
    /// `CMD_LIST_CHANGED` (S2C): the body, read with
    /// [`commands::decode_changed`].
    CmdListChanged(Vec<u8>),
    /// `PACK_LIST` (S2C): put the list together with [`PackListBuilder`].
    PackList(PackList),
    /// `SETTINGS` (S2C): the body, read with [`settings::Settings::decode`].
    Settings(Vec<u8>),
    /// `SETTINGS_SET` (C2S): the body, read with
    /// [`settings::SettingsSet::decode`].
    SettingsSet(Vec<u8>),
    /// `SETTINGS_RESULT` (S2C): the body, read with
    /// [`settings::SettingsResult::decode`].
    SettingsResult(Vec<u8>),
    /// `PACK_LIST_ADD` (S2C): add it to the list with
    /// [`PackListBuilder::add_more`].
    PackListAdd(PackListAdd),
    /// `BANNER_SEQ` (S2C): the body, read with
    /// [`banners::BannerSeq::decode`].
    BannerSeq(Vec<u8>),
    /// `BANNER_SEQ_SET` (C2S): the body, read with
    /// [`banners::BannerSeqSet::decode`].
    BannerSeqSet(Vec<u8>),
    /// `HUD_POLICY` (S2C).
    HudPolicy(HudPolicy),
    /// `STAFF_LEVELS` (S2C).
    StaffLevels(StaffLevels),
    /// `LEVEL_FILE` (S2C).
    LevelFile(LevelFile),
    /// `CUE` (S2C), on a pack's `pack_idx`.
    Cue(cues::Cue),
    /// `PACK_LOCATION` (S2C).
    PackLocation(PackLocation),
    /// `PACK_HAVE` (C2S): the client fetched this archive from a mirror and
    /// holds the pack.
    PackHave {
        /// SHA-256 of the archive.
        sha256: [u8; 32],
    },
}

impl Message {
    /// The `msg` byte.
    pub fn msg(&self) -> u8 {
        match self {
            Self::Caps(_) => msg::CAPS,
            Self::CapsAck(_) => msg::CAPS_ACK,
            Self::PackWant { .. } | Self::PackWantNoLocation { .. } => msg::PACK_WANT,
            Self::PackBlob { .. } => msg::PACK_BLOB,
            Self::PackUnavailable { .. } => msg::PACK_UNAVAILABLE,
            Self::Compressed(_) => msg::COMPRESSED,
            Self::Data(_) => msg::DATA,
            Self::TileLayer(_) => msg::TILE_LAYER,
            Self::ShipVisual(_) => msg::SHIP_VISUAL,
            Self::PosExt(_) => msg::POS_EXT,
            Self::CmdListReq(_) => msg::CMD_LIST_REQ,
            Self::CmdList(_) => msg::CMD_LIST,
            Self::CmdListChanged(_) => msg::CMD_LIST_CHANGED,
            Self::PackList(_) => msg::PACK_LIST,
            Self::Settings(_) => msg::SETTINGS,
            Self::SettingsSet(_) => msg::SETTINGS_SET,
            Self::SettingsResult(_) => msg::SETTINGS_RESULT,
            Self::PackListAdd(_) => msg::PACK_LIST_ADD,
            Self::BannerSeq(_) => msg::BANNER_SEQ,
            Self::BannerSeqSet(_) => msg::BANNER_SEQ_SET,
            Self::HudPolicy(_) => msg::HUD_POLICY,
            Self::StaffLevels(_) => msg::STAFF_LEVELS,
            Self::LevelFile(_) => msg::LEVEL_FILE,
            Self::Cue(_) => msg::CUE,
            Self::PackLocation(_) => msg::PACK_LOCATION,
            Self::PackHave { .. } => msg::PACK_HAVE,
        }
    }
}

/// A decoded extension frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    /// [`CONTROL`] for control messages, else the pack's session index.
    pub pack_idx: u16,
    /// The long flag: payload runs to the end of a sized transfer.
    pub long: bool,
    /// The message.
    pub message: Message,
}

fn known_msg(m: u8) -> bool {
    matches!(
        m,
        msg::CAPS
            | msg::CAPS_ACK
            | msg::PACK_WANT
            | msg::PACK_BLOB
            | msg::PACK_UNAVAILABLE
            | msg::COMPRESSED
            | msg::DATA
            | msg::TILE_LAYER
            | msg::SHIP_VISUAL
            | msg::POS_EXT
            | msg::CMD_LIST_REQ
            | msg::CMD_LIST
            | msg::CMD_LIST_CHANGED
            | msg::PACK_LIST
            | msg::SETTINGS
            | msg::SETTINGS_SET
            | msg::SETTINGS_RESULT
            | msg::PACK_LIST_ADD
            | msg::BANNER_SEQ
            | msg::BANNER_SEQ_SET
            | msg::HUD_POLICY
            | msg::STAFF_LEVELS
            | msg::LEVEL_FILE
            | msg::CUE
            | msg::PACK_LOCATION
            | msg::PACK_HAVE
    )
}

fn check_pack_idx(m: u8, pack_idx: u16) -> Result<(), ExtError> {
    // DATA and CUE travel on a pack's pack_idx; every other message is control
    let ok = if m == msg::DATA || m == msg::CUE {
        pack_idx != CONTROL
    } else {
        pack_idx == CONTROL
    };
    if ok {
        Ok(())
    } else {
        Err(ExtError::BadPackIdx)
    }
}

impl Frame {
    /// A control message on [`CONTROL`].
    pub fn control(message: Message) -> Self {
        Self {
            pack_idx: CONTROL,
            long: false,
            message,
        }
    }

    /// A `DATA` frame for `pack_idx`.
    pub fn data(pack_idx: u16, payload: Vec<u8>) -> Self {
        Self {
            pack_idx,
            long: false,
            message: Message::Data(payload),
        }
    }

    /// Decodes a frame, checking in the order the spec gives so the error is
    /// the one its vectors expect. Never panics; counts from the wire are
    /// checked against the bytes present before anything is allocated.
    pub fn decode(b: &[u8], via: Via) -> Result<Self, ExtError> {
        let Some(&t) = b.first() else {
            return Err(ExtError::Truncated);
        };
        if t != TYPE {
            return Err(ExtError::WrongType(t));
        }
        let Some(&proto) = b.get(1) else {
            return Err(ExtError::Truncated);
        };
        if proto != PROTO {
            return Err(ExtError::UnknownProto(proto));
        }
        let Some(header) = b.get(..HEADER_LEN) else {
            return Err(ExtError::Truncated);
        };
        let m = header[2];
        let long = header[3] & FLAG_LONG != 0;
        let pack_idx = u16::from_le_bytes([header[4], header[5]]);
        let len = usize::from(u16::from_le_bytes([header[6], header[7]]));
        match via {
            Via::Datagram { max_frame } => {
                if long {
                    return Err(ExtError::Malformed("long flag in a datagram"));
                }
                if b.len() > max_frame {
                    return Err(ExtError::Oversize);
                }
            }
            Via::Sized => {
                if b.len() > MAX_SIZED {
                    return Err(ExtError::Oversize);
                }
            }
        }
        let payload = &b[HEADER_LEN..];
        if long {
            if len != 0 {
                return Err(ExtError::Malformed("len with the long flag"));
            }
        } else if payload.len() < len {
            return Err(ExtError::Truncated);
        } else if payload.len() > len {
            return Err(ExtError::LengthMismatch);
        }
        if !known_msg(m) {
            return Err(ExtError::UnknownMsg(m));
        }
        check_pack_idx(m, pack_idx)?;
        let message = decode_body(m, payload)?;
        Ok(Self {
            pack_idx,
            long,
            message,
        })
    }

    /// Encodes the frame. Refuses what [`Frame::decode`] would refuse: a
    /// broken `pack_idx` rule, the long flag on a datagram, a frame over its
    /// limit, or a field outside its allowed values.
    pub fn encode(&self, via: Via) -> Result<Vec<u8>, ExtError> {
        let m = self.message.msg();
        check_pack_idx(m, self.pack_idx)?;
        if self.long && matches!(via, Via::Datagram { .. }) {
            return Err(ExtError::Malformed("long flag in a datagram"));
        }
        let mut body = Vec::new();
        encode_body(&self.message, &mut body)?;
        let total = HEADER_LEN + body.len();
        let limit = match via {
            Via::Datagram { max_frame } => max_frame,
            Via::Sized => MAX_SIZED,
        };
        if total > limit {
            return Err(ExtError::Oversize);
        }
        let len = if self.long {
            0
        } else {
            u16::try_from(body.len()).map_err(|_| ExtError::Oversize)?
        };
        let mut out = Vec::with_capacity(total);
        out.extend_from_slice(&[TYPE, PROTO, m, if self.long { FLAG_LONG } else { 0 }]);
        out.extend_from_slice(&self.pack_idx.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&body);
        Ok(out)
    }
}

/// The outcome of a valid handshake.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grant {
    /// Protocol chosen.
    pub ext_protocol: u8,
    /// Granted capabilities.
    pub caps: Capabilities,
    /// The session's datagram frame limit from now on.
    pub max_frame: usize,
}

impl Grant {
    /// [`Via`] for datagrams in this session.
    pub fn via(&self) -> Via {
        Via::Datagram {
            max_frame: self.max_frame,
        }
    }
}

/// Checks that `ack` grants nothing `caps` did not offer, and returns the
/// session's terms. A client that gets [`ExtError::NotOffered`] ignores the
/// `CAPS_ACK` and stays classic.
pub fn check_ack(caps: &Caps, ack: &CapsAck) -> Result<Grant, ExtError> {
    let (o, g) = (&caps.caps, &ack.caps);
    // Decoded values are always in range; hand-built ones may not be.
    if g.max_datagram
        .is_some_and(|n| !MAX_DATAGRAM_RANGE.contains(&n))
    {
        return Err(ExtError::Malformed("max_datagram"));
    }
    if g.position_rate
        .is_some_and(|d| !POSITION_RATE_RANGE.contains(&d))
    {
        return Err(ExtError::Malformed("position_rate"));
    }
    let subset = |granted: &[u8], offered: &[u8]| granted.iter().all(|id| offered.contains(id));
    let ok = ack.ext_protocol <= caps.ext_protocol
        && (!g.positions_ext || o.positions_ext)
        && (!g.tile_layer || o.tile_layer)
        && (!g.ship_visual || o.ship_visual)
        && (!g.login_token || o.login_token)
        && (!g.commands || o.commands)
        && (!g.pack_list || o.pack_list)
        && (!g.pack_settings || o.pack_settings)
        && (!g.own_graphics || o.own_graphics)
        && (!g.animated_banners || o.animated_banners)
        && (!g.hud_layout || o.hud_layout)
        && (!g.pack_signatures || o.pack_signatures)
        && (!g.staff_levels || o.staff_levels)
        && (!g.level_file_swap || o.level_file_swap)
        && (!g.pack_cues || o.pack_cues)
        && (!g.pack_http || o.pack_http)
        && subset(&g.compress, &o.compress)
        && subset(&g.transport, &o.transport)
        && subset(&g.personal_packs, &o.personal_packs)
        && match (g.max_datagram, o.max_datagram) {
            (None, _) => true,
            (Some(gn), Some(on)) => gn <= on,
            (Some(_), None) => false,
        }
        // a delay is granted no shorter than offered
        && match (g.position_rate, o.position_rate) {
            (None, _) => true,
            (Some(gd), Some(od)) => gd >= od,
            (Some(_), None) => false,
        };
    if !ok {
        return Err(ExtError::NotOffered);
    }
    Ok(Grant {
        ext_protocol: ack.ext_protocol,
        caps: g.clone(),
        max_frame: g
            .max_datagram
            .map_or(DEFAULT_FRAME_LIMIT, |n| usize::from(n) - DATAGRAM_OVERHEAD),
    })
}

/// The core transport limits for a session, from its granted `max_datagram`
/// (spec page `extension-packet`, "Core transport with `max_datagram`").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TransportLimits {
    /// Largest core datagram on the wire, headers and encryption included.
    pub max_datagram: usize,
    /// Extension frame limit for datagrams.
    pub max_frame: usize,
    /// Largest slice of a big packet (`00 08`/`00 09`) or a sized transfer
    /// (`00 0A`), before its own header. A sender whose cipher adds more than
    /// the spec's headroom cuts slices smaller so datagrams stay within
    /// `max_datagram`.
    pub chunk: usize,
    /// Reliable window in packets, or `None` for the original protocol's.
    pub reliable_window: Option<u16>,
}

/// Reliable window with `max_datagram` granted.
pub const GRANTED_RELIABLE_WINDOW: u16 = 64;

/// The transport limits a granted `max_datagram` of `granted` sets, or the
/// original transport's for `None`. An N outside [`MAX_DATAGRAM_RANGE`] is
/// [`ExtError::Malformed`].
pub fn transport_limits(granted: Option<u16>) -> Result<TransportLimits, ExtError> {
    let Some(n) = granted else {
        return Ok(TransportLimits {
            max_datagram: DEFAULT_FRAME_LIMIT + DATAGRAM_OVERHEAD,
            max_frame: DEFAULT_FRAME_LIMIT,
            chunk: DEFAULT_FRAME_LIMIT,
            reliable_window: None,
        });
    };
    if !MAX_DATAGRAM_RANGE.contains(&n) {
        return Err(ExtError::Malformed("max_datagram"));
    }
    let n = usize::from(n);
    Ok(TransportLimits {
        max_datagram: n,
        max_frame: n - DATAGRAM_OVERHEAD,
        chunk: n - DATAGRAM_OVERHEAD,
        reliable_window: Some(GRANTED_RELIABLE_WINDOW),
    })
}

// ---- body decoding ----

/// Bytes a `CAPS_ACK` or `PACK_LIST` entry takes on the wire; a signed one
/// is 96 bytes larger.
fn ack_entry_len(p: &AckPack) -> usize {
    1 + p.pack.id.len() + 6 + 32 + 3 + if p.signature.is_some() { 96 } else { 0 }
}

/// Splits a pack list into `PACK_LIST` frames of at most `max_frame` bytes
/// each, as many entries per frame as fit, in the order given. An empty list
/// gives one frame with `total` 0, so the client knows the list is complete.
///
/// Fails with [`ExtError::Oversize`] if the list has more than 65535 packs
/// or one entry does not fit in a frame on its own, and with
/// [`ExtError::Malformed`] for an entry the encoder refuses (a bad pack id, a
/// `pack_idx` of [`CONTROL`] or used twice in the list).
pub fn split_pack_list(packs: &[AckPack], max_frame: usize) -> Result<Vec<Frame>, ExtError> {
    let total = u16::try_from(packs.len()).map_err(|_| ExtError::Oversize)?;
    let mut seen = alloc::collections::BTreeSet::new();
    if packs
        .iter()
        .any(|p| p.pack_idx == CONTROL || !seen.insert(p.pack_idx))
    {
        return Err(ExtError::Malformed("pack_idx"));
    }
    // header, total, count
    let empty = HEADER_LEN + 2 + 1;
    let mut frames = Vec::new();
    let mut cur: Vec<AckPack> = Vec::new();
    let mut size = empty;
    for p in packs {
        let n = ack_entry_len(p);
        if empty + n > max_frame {
            return Err(ExtError::Oversize);
        }
        if size + n > max_frame || cur.len() == usize::from(u8::MAX) {
            frames.push(core::mem::take(&mut cur));
            size = empty;
        }
        cur.push(p.clone());
        size += n;
    }
    frames.push(cur);
    let frames: Vec<Frame> = frames
        .into_iter()
        .map(|packs| Frame::control(Message::PackList(PackList { total, packs })))
        .collect();
    // Encode once to refuse what a receiver would (bad ids) before any is sent.
    for f in &frames {
        f.encode(Via::Datagram { max_frame })?;
    }
    Ok(frames)
}

/// Splits a catalogue update into `PACK_LIST_ADD` frames of at most
/// `max_frame` bytes each, as many entries per frame as fit, in the order
/// given. An empty update gives no frames.
///
/// Fails with [`ExtError::Oversize`] if one entry does not fit in a frame on
/// its own, and with [`ExtError::Malformed`] for an entry the encoder
/// refuses (a bad pack id, a `pack_idx` of [`CONTROL`] or used twice).
pub fn split_pack_list_add(packs: &[AckPack], max_frame: usize) -> Result<Vec<Frame>, ExtError> {
    let mut seen = alloc::collections::BTreeSet::new();
    if packs
        .iter()
        .any(|p| p.pack_idx == CONTROL || !seen.insert(p.pack_idx))
    {
        return Err(ExtError::Malformed("pack_idx"));
    }
    // header, count
    let empty = HEADER_LEN + 1;
    let mut frames = Vec::new();
    let mut cur: Vec<AckPack> = Vec::new();
    let mut size = empty;
    for p in packs {
        let n = ack_entry_len(p);
        if empty + n > max_frame {
            return Err(ExtError::Oversize);
        }
        if size + n > max_frame || cur.len() == usize::from(u8::MAX) {
            frames.push(core::mem::take(&mut cur));
            size = empty;
        }
        cur.push(p.clone());
        size += n;
    }
    if !cur.is_empty() {
        frames.push(cur);
    }
    let frames: Vec<Frame> = frames
        .into_iter()
        .map(|packs| Frame::control(Message::PackListAdd(PackListAdd { packs })))
        .collect();
    for f in &frames {
        f.encode(Via::Datagram { max_frame })?;
    }
    Ok(frames)
}

/// Puts a pack list back together from its `PACK_LIST` frames (spec page
/// `extension-packet`, "Assembling the list"). Feed it each frame's
/// [`PackList`] in arrival order; a frame it refuses is dropped whole and the
/// list is left as it was.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PackListBuilder {
    total: Option<u16>,
    /// Entries from `PACK_LIST` frames; `PACK_LIST_ADD` entries come after.
    listed: usize,
    packs: Vec<AckPack>,
    idx: alloc::collections::BTreeSet<u16>,
}

impl PackListBuilder {
    /// An empty list, before the first frame.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds one frame's entries. [`ExtError::Malformed`] when its `total`
    /// differs from the first frame's, an entry's `pack_idx` is already in
    /// the list, or the list would hold more than `total` entries.
    pub fn add(&mut self, frame: &PackList) -> Result<(), ExtError> {
        if self.total.is_some_and(|t| t != frame.total) {
            return Err(ExtError::Malformed("PACK_LIST total changed"));
        }
        if self.listed + frame.packs.len() > usize::from(frame.total) {
            return Err(ExtError::Malformed("PACK_LIST entries beyond total"));
        }
        let mut fresh = alloc::collections::BTreeSet::new();
        if frame.packs.iter().any(|p| {
            p.pack_idx == CONTROL || self.idx.contains(&p.pack_idx) || !fresh.insert(p.pack_idx)
        }) {
            return Err(ExtError::Malformed("pack_idx"));
        }
        self.total = Some(frame.total);
        self.idx.extend(fresh);
        self.listed += frame.packs.len();
        self.packs.extend(frame.packs.iter().cloned());
        Ok(())
    }

    /// Adds a catalogue update's entries after the list. [`ExtError::Malformed`]
    /// when the list is not complete yet, the frame has no entries, or an
    /// entry's `pack_idx` is already in the list.
    pub fn add_more(&mut self, frame: &PackListAdd) -> Result<(), ExtError> {
        if !self.is_complete() {
            return Err(ExtError::Malformed("PACK_LIST_ADD before the list"));
        }
        if frame.packs.is_empty() {
            return Err(ExtError::Malformed("pack_count"));
        }
        let mut fresh = alloc::collections::BTreeSet::new();
        if frame.packs.iter().any(|p| {
            p.pack_idx == CONTROL || self.idx.contains(&p.pack_idx) || !fresh.insert(p.pack_idx)
        }) {
            return Err(ExtError::Malformed("pack_idx"));
        }
        self.idx.extend(fresh);
        self.packs.extend(frame.packs.iter().cloned());
        Ok(())
    }

    /// The list's `total`, once a frame has arrived.
    pub fn total(&self) -> Option<u16> {
        self.total
    }

    /// Whether the `PACK_LIST` frames brought the list to `total` entries.
    pub fn is_complete(&self) -> bool {
        self.total.is_some_and(|t| self.listed == usize::from(t))
    }

    /// The entries so far, in arrival order, `PACK_LIST_ADD` ones included.
    pub fn packs(&self) -> &[AckPack] {
        &self.packs
    }

    /// The entries, in arrival order.
    pub fn into_packs(self) -> Vec<AckPack> {
        self.packs
    }
}

pub(crate) struct Rd<'a> {
    b: &'a [u8],
}

impl<'a> Rd<'a> {
    pub(crate) fn new(b: &'a [u8]) -> Self {
        Self { b }
    }
    pub(crate) fn remaining(&self) -> usize {
        self.b.len()
    }
    pub(crate) fn bytes(&mut self, n: usize) -> Result<&'a [u8], ExtError> {
        if self.b.len() < n {
            return Err(ExtError::Truncated);
        }
        let (head, tail) = self.b.split_at(n);
        self.b = tail;
        Ok(head)
    }
    pub(crate) fn u8(&mut self) -> Result<u8, ExtError> {
        Ok(self.bytes(1)?[0])
    }
    pub(crate) fn u16(&mut self) -> Result<u16, ExtError> {
        let b = self.bytes(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }
    pub(crate) fn u32(&mut self) -> Result<u32, ExtError> {
        let b = self.bytes(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn sha(&mut self) -> Result<[u8; 32], ExtError> {
        let mut out = [0; 32];
        out.copy_from_slice(self.bytes(32)?);
        Ok(out)
    }
}

/// A set of `u8` ids, for duplicate checks without allocating.
#[derive(Default)]
struct IdSet([u64; 4]);

impl IdSet {
    /// Inserts `id`; false if it was already present.
    fn insert(&mut self, id: u8) -> bool {
        let (w, bit) = (usize::from(id / 64), 1u64 << (id % 64));
        let fresh = self.0[w] & bit == 0;
        self.0[w] |= bit;
        fresh
    }
}

fn decode_body(m: u8, payload: &[u8]) -> Result<Message, ExtError> {
    let mut r = Rd::new(payload);
    Ok(match m {
        msg::CAPS => {
            let ext_protocol = nonzero(r.u8()?, "ext_protocol")?;
            let api_version = nonzero(r.u8()?, "api_version")?;
            let caps = decode_caps(&mut r, false)?;
            let count = r.u8()?;
            let mut packs = Vec::new();
            for _ in 0..count {
                packs.push(decode_pack(&mut r)?);
            }
            Message::Caps(Caps {
                ext_protocol,
                api_version,
                caps,
                packs,
            })
        }
        msg::CAPS_ACK => {
            let ext_protocol = nonzero(r.u8()?, "ext_protocol")?;
            let caps = decode_caps(&mut r, true)?;
            let count = r.u8()?;
            if caps.pack_list && count != 0 {
                return Err(ExtError::Malformed(
                    "packs in a CAPS_ACK granting pack_list",
                ));
            }
            let packs = decode_ack_packs(&mut r, count)?;
            if !caps.pack_signatures && packs.iter().any(|p| p.signature.is_some()) {
                return Err(ExtError::Malformed(
                    "signed pack entry without pack_signatures",
                ));
            }
            Message::CapsAck(CapsAck {
                ext_protocol,
                caps,
                packs,
            })
        }
        msg::PACK_LIST => {
            let total = r.u16()?;
            let count = r.u8()?;
            if u16::from(count) > total {
                return Err(ExtError::Malformed("PACK_LIST count above total"));
            }
            Message::PackList(PackList {
                total,
                packs: decode_ack_packs(&mut r, count)?,
            })
        }
        msg::PACK_LIST_ADD => {
            let count = r.u8()?;
            if count == 0 {
                return Err(ExtError::Malformed("pack_count"));
            }
            Message::PackListAdd(PackListAdd {
                packs: decode_ack_packs(&mut r, count)?,
            })
        }
        msg::PACK_WANT => {
            let sha256 = r.sha()?;
            // want_flags is optional; reserved bits are ignored.
            let flags = if r.remaining() > 0 { r.u8()? } else { 0 };
            if flags & WANT_NO_LOCATION != 0 {
                Message::PackWantNoLocation { sha256 }
            } else {
                Message::PackWant { sha256 }
            }
        }
        msg::PACK_LOCATION => {
            let sha256 = r.sha()?;
            let size = r.u32()?;
            if size == 0 || size > mirror::MAX_SIZE {
                return Err(ExtError::Malformed("size"));
            }
            let len = usize::from(r.u16()?);
            if !(9..=mirror::URL_MAX).contains(&len) {
                return Err(ExtError::Malformed("url_len"));
            }
            let raw = r.bytes(len)?;
            if !mirror::url_ok(raw, mirror::URL_MAX) {
                return Err(ExtError::Malformed("url"));
            }
            // Printable ASCII, checked above.
            let url = raw.iter().map(|&c| char::from(c)).collect();
            Message::PackLocation(PackLocation { sha256, size, url })
        }
        msg::PACK_HAVE => Message::PackHave { sha256: r.sha()? },
        msg::PACK_BLOB => {
            let sha256 = r.sha()?;
            let n = usize::try_from(r.u32()?).map_err(|_| ExtError::Truncated)?;
            Message::PackBlob {
                sha256,
                zip: r.bytes(n)?.to_vec(),
            }
        }
        msg::PACK_UNAVAILABLE => Message::PackUnavailable {
            sha256: r.sha()?,
            reason: r.u8()?,
        },
        msg::DATA => Message::Data(payload.to_vec()),
        msg::COMPRESSED => Message::Compressed(payload.to_vec()),
        msg::TILE_LAYER => Message::TileLayer(payload.to_vec()),
        msg::CMD_LIST_REQ => Message::CmdListReq(payload.to_vec()),
        msg::CMD_LIST => Message::CmdList(payload.to_vec()),
        msg::CMD_LIST_CHANGED => Message::CmdListChanged(payload.to_vec()),
        msg::SETTINGS => Message::Settings(payload.to_vec()),
        msg::SETTINGS_SET => Message::SettingsSet(payload.to_vec()),
        msg::SETTINGS_RESULT => Message::SettingsResult(payload.to_vec()),
        msg::BANNER_SEQ => Message::BannerSeq(payload.to_vec()),
        msg::BANNER_SEQ_SET => Message::BannerSeqSet(payload.to_vec()),
        msg::HUD_POLICY => {
            let version = r.u8()?;
            if version != 0 {
                return Err(ExtError::Malformed("version"));
            }
            Message::HudPolicy(HudPolicy {
                version,
                pack_slots: r.u16()? & HUD_SLOT_MASK,
                personal_styles: r.u8()? & 1 != 0,
            })
        }
        msg::STAFF_LEVELS => {
            // Each field is checked as it is read, so a bad version is
            // `malformed` even in a body too short for the rest.
            let version = r.u8()?;
            if version != 0 {
                return Err(ExtError::Malformed("version"));
            }
            let full = match r.u8()? {
                0 => false,
                1 => true,
                _ => return Err(ExtError::Malformed("full")),
            };
            let count = r.u16()?;
            let mut seen = alloc::collections::BTreeSet::new();
            let mut entries = Vec::new();
            for _ in 0..count {
                let pid = r.u16()?;
                let level = r.u8()?;
                if level > staff_level::SYSOP {
                    return Err(ExtError::Malformed("level"));
                }
                if !seen.insert(pid) {
                    return Err(ExtError::Malformed("pid twice"));
                }
                entries.push(StaffEntry { pid, level });
            }
            Message::StaffLevels(StaffLevels {
                version,
                full,
                entries,
            })
        }
        msg::CUE => Message::Cue(cues::Cue::read(&mut r)?),
        msg::LEVEL_FILE => {
            // Each field is checked as it is read, so a bad value is
            // `malformed` even in a body too short for the rest.
            let version = r.u8()?;
            if version != 0 {
                return Err(ExtError::Malformed("version"));
            }
            let stay = r.u32()?;
            if stay == 0 {
                return Err(ExtError::Malformed("stay"));
            }
            let seq = r.u32()?;
            if seq == 0 {
                return Err(ExtError::Malformed("seq"));
            }
            let swap = match r.u8()? {
                1 => true,
                2 => false,
                _ => return Err(ExtError::Malformed("action")),
            };
            if usize::from(r.u8()?) != LEVEL_FILE_NAME_LEN {
                return Err(ExtError::Malformed("name_len"));
            }
            let raw = r.bytes(LEVEL_FILE_NAME_LEN)?;
            if !level_file_name_ok(raw) {
                return Err(ExtError::Malformed("name"));
            }
            // Checked as ASCII above.
            let name = raw.iter().map(|&c| char::from(c)).collect();
            let action = if swap {
                let mut sha256 = [0u8; 32];
                sha256.copy_from_slice(r.bytes(32)?);
                let size = r.u32()? as usize;
                if size == 0 || size > LEVEL_FILE_MAX {
                    return Err(ExtError::Malformed("size"));
                }
                let file = r.bytes(size)?.to_vec();
                LevelFileAction::Swap { sha256, file }
            } else {
                LevelFileAction::Remove
            };
            Message::LevelFile(LevelFile {
                version,
                stay,
                seq,
                name,
                action,
            })
        }
        msg::SHIP_VISUAL => {
            // Field by field, so a short body is `truncated` before a bad
            // value further on is judged.
            let pid = r.u16()?;
            let radius_px = r.u16()?;
            if radius_px > MAX_SHIP_RADIUS_PX {
                return Err(ExtError::Malformed("radius_px"));
            }
            let ship_kind = r.u8()?;
            if ship_kind > 7 {
                return Err(ExtError::Malformed("ship_kind"));
            }
            let flags = r.u8()?;
            let sprite = if flags & 0x01 != 0 {
                let sprite_id = r.u16()?;
                if sprite_id == 0 {
                    return Err(ExtError::Malformed("sprite_id"));
                }
                let sheet_pack_idx = r.u16()?;
                if sheet_pack_idx == CONTROL {
                    return Err(ExtError::Malformed("sheet_pack_idx"));
                }
                Some(ShipSprite {
                    sprite_id,
                    sheet_pack_idx,
                })
            } else {
                None
            };
            Message::ShipVisual(ShipVisual {
                pid,
                radius_px,
                ship_kind,
                sprite,
            })
        }
        msg::POS_EXT => Message::PosExt(pos::PosExt::decode(payload)?),
        _ => return Err(ExtError::UnknownMsg(m)),
    })
}

/// `count` entries of a `CAPS_ACK` or `PACK_LIST`: pack entry, flags, index,
/// and for a signed entry (bit 2) its key and signature.
fn decode_ack_packs(r: &mut Rd<'_>, count: u8) -> Result<Vec<AckPack>, ExtError> {
    let mut packs: Vec<AckPack> = Vec::new();
    for _ in 0..count {
        let pack = decode_pack(r)?;
        let flags = r.u8()?;
        let pack_idx = r.u16()?;
        let required = match flags & 0x03 {
            0x01 => true,
            0x02 => false,
            _ => return Err(ExtError::Malformed("pack_flags")),
        };
        let signature = if flags & PACK_SIGNED != 0 {
            let mut key = [0; 32];
            key.copy_from_slice(r.bytes(32)?);
            let mut sig = [0; 64];
            sig.copy_from_slice(r.bytes(64)?);
            Some(PackSignature { key, sig })
        } else {
            None
        };
        if pack_idx == CONTROL || packs.iter().any(|p| p.pack_idx == pack_idx) {
            return Err(ExtError::Malformed("pack_idx"));
        }
        packs.push(AckPack {
            pack,
            required,
            pack_idx,
            signature,
        });
    }
    Ok(packs)
}

fn nonzero(v: u8, field: &'static str) -> Result<u8, ExtError> {
    if v == 0 {
        Err(ExtError::Malformed(field))
    } else {
        Ok(v)
    }
}

/// Decodes an id list (`compress`, `transport`, `personal_packs`). In a `CAPS` the list must be
/// non-empty without 0 or duplicates, and unknown ids are dropped; in a
/// `CAPS_ACK` it must name exactly one known id.
fn id_list(v: &[u8], known: &[u8], ack: bool) -> Result<Vec<u8>, ExtError> {
    if ack {
        return match v {
            [id] if known.contains(id) => Ok(alloc::vec![*id]),
            _ => Err(ExtError::Malformed("granted id list")),
        };
    }
    if v.is_empty() {
        return Err(ExtError::Malformed("empty id list"));
    }
    let mut seen = IdSet::default();
    for &id in v {
        if id == 0 || !seen.insert(id) {
            return Err(ExtError::Malformed("id list"));
        }
    }
    Ok(v.iter().copied().filter(|id| known.contains(id)).collect())
}

fn decode_caps(r: &mut Rd<'_>, ack: bool) -> Result<Capabilities, ExtError> {
    let count = r.u8()?;
    let mut caps = Capabilities::default();
    let mut seen = IdSet::default();
    for _ in 0..count {
        let id = r.u8()?;
        let vlen = usize::from(r.u8()?);
        let v = r.bytes(vlen)?;
        if id == 0 || !seen.insert(id) {
            return Err(ExtError::Malformed("cap_id"));
        }
        let flag = |slot: &mut bool| {
            if v.is_empty() {
                *slot = true;
                Ok(())
            } else {
                Err(ExtError::Malformed("value on a flag capability"))
            }
        };
        match id {
            cap::POSITIONS_EXT => flag(&mut caps.positions_ext)?,
            cap::TILE_LAYER => flag(&mut caps.tile_layer)?,
            cap::SHIP_VISUAL => flag(&mut caps.ship_visual)?,
            cap::LOGIN_TOKEN => flag(&mut caps.login_token)?,
            cap::COMMANDS => flag(&mut caps.commands)?,
            cap::PACK_LIST => flag(&mut caps.pack_list)?,
            cap::PACK_SETTINGS => flag(&mut caps.pack_settings)?,
            cap::OWN_GRAPHICS => flag(&mut caps.own_graphics)?,
            cap::ANIMATED_BANNERS => flag(&mut caps.animated_banners)?,
            cap::HUD_LAYOUT => flag(&mut caps.hud_layout)?,
            cap::PACK_SIGNATURES => flag(&mut caps.pack_signatures)?,
            cap::STAFF_LEVELS => flag(&mut caps.staff_levels)?,
            cap::LEVEL_FILE_SWAP => flag(&mut caps.level_file_swap)?,
            cap::PACK_CUES => flag(&mut caps.pack_cues)?,
            cap::PACK_HTTP => flag(&mut caps.pack_http)?,
            cap::MAX_DATAGRAM => {
                let n = match v {
                    [lo, hi] => u16::from_le_bytes([*lo, *hi]),
                    _ => return Err(ExtError::Malformed("max_datagram")),
                };
                if !MAX_DATAGRAM_RANGE.contains(&n) {
                    return Err(ExtError::Malformed("max_datagram"));
                }
                caps.max_datagram = Some(n);
            }
            cap::POSITION_RATE => match v {
                [d] if POSITION_RATE_RANGE.contains(d) => caps.position_rate = Some(*d),
                _ => return Err(ExtError::Malformed("position_rate")),
            },
            cap::COMPRESS => caps.compress = id_list(v, KNOWN_COMPRESSION, ack)?,
            cap::TRANSPORT => caps.transport = id_list(v, KNOWN_TRANSPORT, ack)?,
            cap::PERSONAL_PACKS => {
                caps.personal_packs = id_list(v, KNOWN_PERSONAL_SCOPES, ack)?;
            }
            _ if ack => return Err(ExtError::Malformed("unknown capability granted")),
            _ => {}
        }
    }
    Ok(caps)
}

fn valid_pack_id(id: &[u8]) -> bool {
    (1..=64).contains(&id.len())
        && id
            .iter()
            .all(|c| matches!(c, b'a'..=b'z' | b'0'..=b'9' | b'.' | b'-' | b'_'))
}

fn decode_pack(r: &mut Rd<'_>) -> Result<PackEntry, ExtError> {
    let id_len = usize::from(r.u8()?);
    if !(1..=64).contains(&id_len) {
        return Err(ExtError::Malformed("pack id length"));
    }
    let id = r.bytes(id_len)?;
    if !valid_pack_id(id) {
        return Err(ExtError::Malformed("pack id"));
    }
    let version = [r.u16()?, r.u16()?, r.u16()?];
    Ok(PackEntry {
        id: id.iter().map(|&c| char::from(c)).collect(),
        version,
        sha256: r.sha()?,
    })
}

// ---- body encoding ----

fn count(n: usize, field: &'static str) -> Result<u8, ExtError> {
    u8::try_from(n).map_err(|_| ExtError::Malformed(field))
}

fn encode_body(m: &Message, out: &mut Vec<u8>) -> Result<(), ExtError> {
    match m {
        Message::Caps(c) => {
            out.push(nonzero(c.ext_protocol, "ext_protocol")?);
            out.push(nonzero(c.api_version, "api_version")?);
            encode_caps(&c.caps, false, out)?;
            out.push(count(c.packs.len(), "pack_count")?);
            for p in &c.packs {
                encode_pack(p, out)?;
            }
        }
        Message::CapsAck(a) => {
            out.push(nonzero(a.ext_protocol, "ext_protocol")?);
            encode_caps(&a.caps, true, out)?;
            if a.caps.pack_list && !a.packs.is_empty() {
                return Err(ExtError::Malformed(
                    "packs in a CAPS_ACK granting pack_list",
                ));
            }
            if !a.caps.pack_signatures && a.packs.iter().any(|p| p.signature.is_some()) {
                return Err(ExtError::Malformed(
                    "signed pack entry without pack_signatures",
                ));
            }
            encode_ack_packs(&a.packs, out)?;
        }
        Message::PackList(l) => {
            if l.packs.len() > usize::from(l.total) {
                return Err(ExtError::Malformed("PACK_LIST count above total"));
            }
            out.extend_from_slice(&l.total.to_le_bytes());
            encode_ack_packs(&l.packs, out)?;
        }
        Message::PackListAdd(l) => {
            if l.packs.is_empty() {
                return Err(ExtError::Malformed("pack_count"));
            }
            encode_ack_packs(&l.packs, out)?;
        }
        Message::PackWant { sha256 } | Message::PackHave { sha256 } => {
            out.extend_from_slice(sha256);
        }
        Message::PackWantNoLocation { sha256 } => {
            out.extend_from_slice(sha256);
            out.push(WANT_NO_LOCATION);
        }
        Message::PackLocation(l) => {
            l.check()?;
            out.extend_from_slice(&l.sha256);
            out.extend_from_slice(&l.size.to_le_bytes());
            // At most URL_MAX bytes, checked above.
            out.extend_from_slice(&(l.url.len() as u16).to_le_bytes());
            out.extend_from_slice(l.url.as_bytes());
        }
        Message::PackBlob { sha256, zip } => {
            out.extend_from_slice(sha256);
            let n = u32::try_from(zip.len()).map_err(|_| ExtError::Oversize)?;
            out.extend_from_slice(&n.to_le_bytes());
            out.extend_from_slice(zip);
        }
        Message::PackUnavailable { sha256, reason } => {
            out.extend_from_slice(sha256);
            out.push(*reason);
        }
        Message::Data(d)
        | Message::TileLayer(d)
        | Message::Compressed(d)
        | Message::CmdListReq(d)
        | Message::CmdList(d)
        | Message::CmdListChanged(d)
        | Message::Settings(d)
        | Message::SettingsSet(d)
        | Message::SettingsResult(d)
        | Message::BannerSeq(d)
        | Message::BannerSeqSet(d) => out.extend_from_slice(d),
        Message::HudPolicy(policy) => {
            if policy.version != 0 {
                return Err(ExtError::Malformed("version"));
            }
            out.push(policy.version);
            out.extend_from_slice(&(policy.pack_slots & HUD_SLOT_MASK).to_le_bytes());
            out.push(u8::from(policy.personal_styles));
        }
        Message::StaffLevels(m) => {
            m.check()?;
            out.push(m.version);
            out.push(u8::from(m.full));
            let n = u16::try_from(m.entries.len()).map_err(|_| ExtError::Oversize)?;
            out.extend_from_slice(&n.to_le_bytes());
            for e in &m.entries {
                out.extend_from_slice(&e.pid.to_le_bytes());
                out.push(e.level);
            }
        }
        Message::Cue(m) => m.write(out)?,
        Message::LevelFile(m) => {
            m.check()?;
            out.push(m.version);
            out.extend_from_slice(&m.stay.to_le_bytes());
            out.extend_from_slice(&m.seq.to_le_bytes());
            match &m.action {
                LevelFileAction::Swap { .. } => out.push(1),
                LevelFileAction::Remove => out.push(2),
            }
            out.push(LEVEL_FILE_NAME_LEN as u8);
            out.extend_from_slice(m.name.as_bytes());
            if let LevelFileAction::Swap { sha256, file } = &m.action {
                out.extend_from_slice(sha256);
                // At most LEVEL_FILE_MAX, checked above.
                out.extend_from_slice(&(file.len() as u32).to_le_bytes());
                out.extend_from_slice(file);
            }
        }
        Message::ShipVisual(s) => {
            s.check()?;
            out.extend_from_slice(&s.pid.to_le_bytes());
            out.extend_from_slice(&s.radius_px.to_le_bytes());
            out.push(s.ship_kind);
            match s.sprite {
                Some(sprite) => {
                    out.push(0x01);
                    out.extend_from_slice(&sprite.sprite_id.to_le_bytes());
                    out.extend_from_slice(&sprite.sheet_pack_idx.to_le_bytes());
                }
                None => out.push(0),
            }
        }
        Message::PosExt(p) => out.extend_from_slice(&p.encode()?),
    }
    Ok(())
}

fn encode_caps(c: &Capabilities, ack: bool, out: &mut Vec<u8>) -> Result<(), ExtError> {
    let mut entries: Vec<(u8, Vec<u8>)> = Vec::new();
    let list = |ids: &[u8], known: &[u8]| -> Result<Vec<u8>, ExtError> {
        // Validate exactly as the decoder would, then write as given.
        id_list(ids, known, ack)?;
        if !ack && ids.iter().all(|id| !known.contains(id)) {
            return Err(ExtError::Malformed("no known id"));
        }
        count(ids.len(), "id list")?;
        Ok(ids.to_vec())
    };
    if c.positions_ext {
        entries.push((cap::POSITIONS_EXT, Vec::new()));
    }
    if c.tile_layer {
        entries.push((cap::TILE_LAYER, Vec::new()));
    }
    if c.ship_visual {
        entries.push((cap::SHIP_VISUAL, Vec::new()));
    }
    if !c.compress.is_empty() {
        entries.push((cap::COMPRESS, list(&c.compress, KNOWN_COMPRESSION)?));
    }
    if let Some(n) = c.max_datagram {
        if !MAX_DATAGRAM_RANGE.contains(&n) {
            return Err(ExtError::Malformed("max_datagram"));
        }
        entries.push((cap::MAX_DATAGRAM, n.to_le_bytes().to_vec()));
    }
    if !c.transport.is_empty() {
        entries.push((cap::TRANSPORT, list(&c.transport, KNOWN_TRANSPORT)?));
    }
    if c.login_token {
        entries.push((cap::LOGIN_TOKEN, Vec::new()));
    }
    if let Some(d) = c.position_rate {
        if !POSITION_RATE_RANGE.contains(&d) {
            return Err(ExtError::Malformed("position_rate"));
        }
        entries.push((cap::POSITION_RATE, alloc::vec![d]));
    }
    if c.commands {
        entries.push((cap::COMMANDS, Vec::new()));
    }
    if !c.personal_packs.is_empty() {
        entries.push((
            cap::PERSONAL_PACKS,
            list(&c.personal_packs, KNOWN_PERSONAL_SCOPES)?,
        ));
    }
    if c.pack_list {
        entries.push((cap::PACK_LIST, Vec::new()));
    }
    if c.pack_settings {
        entries.push((cap::PACK_SETTINGS, Vec::new()));
    }
    if c.own_graphics {
        entries.push((cap::OWN_GRAPHICS, Vec::new()));
    }
    if c.animated_banners {
        entries.push((cap::ANIMATED_BANNERS, Vec::new()));
    }
    if c.hud_layout {
        entries.push((cap::HUD_LAYOUT, Vec::new()));
    }
    if c.pack_signatures {
        entries.push((cap::PACK_SIGNATURES, Vec::new()));
    }
    if c.staff_levels {
        entries.push((cap::STAFF_LEVELS, Vec::new()));
    }
    if c.level_file_swap {
        entries.push((cap::LEVEL_FILE_SWAP, Vec::new()));
    }
    if c.pack_cues {
        entries.push((cap::PACK_CUES, Vec::new()));
    }
    if c.pack_http {
        entries.push((cap::PACK_HTTP, Vec::new()));
    }
    // Pushed in ascending cap_id order above.
    out.push(count(entries.len(), "cap_count")?);
    for (id, v) in entries {
        out.push(id);
        out.push(count(v.len(), "value_len")?);
        out.extend_from_slice(&v);
    }
    Ok(())
}

/// `u8` count, then each entry as in `CAPS_ACK`: pack entry, flags, index.
fn encode_ack_packs(packs: &[AckPack], out: &mut Vec<u8>) -> Result<(), ExtError> {
    out.push(count(packs.len(), "pack_count")?);
    for (i, p) in packs.iter().enumerate() {
        if p.pack_idx == CONTROL || packs[..i].iter().any(|q| q.pack_idx == p.pack_idx) {
            return Err(ExtError::Malformed("pack_idx"));
        }
        encode_pack(&p.pack, out)?;
        let signed = if p.signature.is_some() {
            PACK_SIGNED
        } else {
            0
        };
        out.push(if p.required { 0x01 } else { 0x02 } | signed);
        out.extend_from_slice(&p.pack_idx.to_le_bytes());
        if let Some(s) = &p.signature {
            out.extend_from_slice(&s.key);
            out.extend_from_slice(&s.sig);
        }
    }
    Ok(())
}

fn encode_pack(p: &PackEntry, out: &mut Vec<u8>) -> Result<(), ExtError> {
    if !valid_pack_id(p.id.as_bytes()) {
        return Err(ExtError::Malformed("pack id"));
    }
    out.push(count(p.id.len(), "pack id length")?);
    out.extend_from_slice(p.id.as_bytes());
    for v in p.version {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&p.sha256);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn pack(id: &str) -> PackEntry {
        PackEntry {
            id: id.into(),
            version: [1, 2, 3],
            sha256: [0x5a; 32],
        }
    }

    fn roundtrip(f: Frame, via: Via) {
        let bytes = f.encode(via).unwrap();
        assert_eq!(Frame::decode(&bytes, via).unwrap(), f);
    }

    /// The encoder refuses what the decoder would call malformed, so a server
    /// cannot send a `SHIP_VISUAL` no client accepts.
    #[test]
    fn ship_visual_out_of_range_is_not_encoded() {
        let ok = ShipVisual {
            pid: 1,
            radius_px: MAX_SHIP_RADIUS_PX,
            ship_kind: 7,
            sprite: Some(ShipSprite {
                sprite_id: 1,
                sheet_pack_idx: 0xFFFE,
            }),
        };
        let encode = |v: ShipVisual| Frame::control(Message::ShipVisual(v)).encode(Via::DATAGRAM);
        roundtrip(Frame::control(Message::ShipVisual(ok)), Via::DATAGRAM);
        let sprite = ok.sprite.unwrap();
        for (bad, field) in [
            (
                ShipVisual {
                    radius_px: MAX_SHIP_RADIUS_PX + 1,
                    ..ok
                },
                "radius_px",
            ),
            (ShipVisual { ship_kind: 8, ..ok }, "ship_kind"),
            (
                ShipVisual {
                    sprite: Some(ShipSprite {
                        sprite_id: 0,
                        ..sprite
                    }),
                    ..ok
                },
                "sprite_id",
            ),
            (
                ShipVisual {
                    sprite: Some(ShipSprite {
                        sheet_pack_idx: CONTROL,
                        ..sprite
                    }),
                    ..ok
                },
                "sheet_pack_idx",
            ),
        ] {
            assert_eq!(encode(bad), Err(ExtError::Malformed(field)), "{field}");
        }
    }

    #[test]
    fn every_message_round_trips() {
        let caps = Capabilities {
            positions_ext: true,
            tile_layer: true,
            ship_visual: true,
            compress: vec![compression::ZSTD],
            max_datagram: Some(1200),
            transport: vec![transport::QUIC],
            login_token: true,
            position_rate: Some(5),
            commands: true,
            personal_packs: vec![personal_scope::ALL],
            pack_list: true,
            pack_settings: true,
            own_graphics: true,
            animated_banners: true,
            hud_layout: true,
            pack_signatures: true,
            staff_levels: true,
            level_file_swap: true,
            pack_cues: true,
            pack_http: true,
        };
        let sha = [0x11; 32];
        let frames = [
            Frame::control(Message::Caps(Caps {
                ext_protocol: 1,
                api_version: 1,
                caps: caps.clone(),
                packs: vec![pack("example.a"), pack("example.b-c_d")],
            })),
            Frame::control(Message::CapsAck(CapsAck {
                ext_protocol: 1,
                caps: Capabilities {
                    pack_list: false,
                    ..caps.clone()
                },
                packs: vec![
                    AckPack {
                        pack: pack("example.a"),
                        required: true,
                        pack_idx: 0,
                        signature: None,
                    },
                    AckPack {
                        pack: pack("example.b"),
                        required: false,
                        pack_idx: 0xFFFE,
                        signature: None,
                    },
                ],
            })),
            Frame::control(Message::CapsAck(CapsAck {
                ext_protocol: 1,
                caps,
                packs: vec![],
            })),
            Frame::control(Message::PackList(PackList {
                total: 3,
                packs: vec![AckPack {
                    pack: pack("example.c"),
                    required: false,
                    pack_idx: 2,
                    signature: Some(PackSignature {
                        key: [0x33; 32],
                        sig: [0x44; 64],
                    }),
                }],
            })),
            Frame::control(Message::PackWant { sha256: sha }),
            Frame::control(Message::PackWantNoLocation { sha256: sha }),
            Frame::control(Message::PackHave { sha256: sha }),
            Frame::control(Message::PackLocation(PackLocation {
                sha256: sha,
                size: mirror::MAX_SIZE,
                url: "https://mirror.example.org:8443/p/a.zip".into(),
            })),
            Frame::control(Message::PackBlob {
                sha256: sha,
                zip: vec![1, 2, 3],
            }),
            Frame::control(Message::PackUnavailable {
                sha256: sha,
                reason: 3,
            }),
            Frame::data(4, vec![9, 8, 7]),
            Frame::control(Message::TileLayer(vec![1, 2])),
            Frame::control(Message::CmdListReq(vec![7, 0, 0, 0])),
            Frame::control(Message::CmdList(vec![7, 0, 0, 0, 1, 0, 0])),
            Frame::control(Message::Settings(vec![
                2, 0, 7, 0, 0, 0, 1, 1, 0, 0, 0, 1, 0, 0,
            ])),
            Frame::control(Message::SettingsSet(vec![2, 0, 5, 7, 0, 0, 0])),
            Frame::control(Message::SettingsResult(vec![2, 0, 5, 0, 8, 0, 0, 0])),
            Frame::control(Message::CmdListChanged(vec![8, 0, 0, 0])),
            Frame::control(Message::ShipVisual(ShipVisual {
                pid: 42,
                radius_px: 20,
                ship_kind: 7,
                sprite: Some(ShipSprite {
                    sprite_id: 5,
                    sheet_pack_idx: 0xFFFE,
                }),
            })),
            Frame::control(Message::ShipVisual(ShipVisual {
                pid: 1,
                radius_px: 0,
                ship_kind: 0,
                sprite: None,
            })),
        ];
        for f in frames {
            roundtrip(f.clone(), Via::DATAGRAM);
            roundtrip(f, Via::Sized);
        }
    }

    #[test]
    fn long_frames_only_in_sized_transfers() {
        let f = Frame {
            pack_idx: CONTROL,
            long: true,
            message: Message::PackBlob {
                sha256: [0; 32],
                zip: vec![0; 70_000],
            },
        };
        roundtrip(f.clone(), Via::Sized);
        assert_eq!(
            f.encode(Via::DATAGRAM),
            Err(ExtError::Malformed("long flag in a datagram"))
        );
        // Without the long flag a 70 000-byte payload does not fit `len`.
        let short = Frame { long: false, ..f };
        assert_eq!(short.encode(Via::Sized), Err(ExtError::Oversize));
    }

    fn level_file_swap(file: Vec<u8>) -> Message {
        Message::LevelFile(LevelFile {
            version: 0,
            stay: 1,
            seq: 1,
            name: "zlgfx-0123456789abcdef.lvz".into(),
            action: LevelFileAction::Swap {
                sha256: [0x22; 32],
                file,
            },
        })
    }

    #[test]
    fn level_file_sizes_up_to_the_limit() {
        // Exactly LEVEL_FILE_MAX round-trips; one byte more is refused both
        // ways (encoding checks the message, decoding the size field).
        let at = Frame {
            pack_idx: CONTROL,
            long: true,
            message: level_file_swap(vec![7; LEVEL_FILE_MAX]),
        };
        roundtrip(at.clone(), Via::Sized);
        let over = Frame {
            message: level_file_swap(vec![7; LEVEL_FILE_MAX + 1]),
            ..at.clone()
        };
        assert_eq!(over.encode(Via::Sized), Err(ExtError::Malformed("size")));
        let mut bytes = at.encode(Via::Sized).unwrap();
        // The size field follows header (8), version, stay, seq, action,
        // name_len, name and sha256.
        let size_at = HEADER_LEN + 1 + 4 + 4 + 1 + 1 + LEVEL_FILE_NAME_LEN + 32;
        bytes[size_at..size_at + 4].copy_from_slice(&((LEVEL_FILE_MAX + 1) as u32).to_le_bytes());
        bytes.push(7);
        assert_eq!(
            Frame::decode(&bytes, Via::Sized),
            Err(ExtError::Malformed("size"))
        );
        let empty = Frame {
            message: level_file_swap(Vec::new()),
            ..at
        };
        assert_eq!(empty.encode(Via::Sized), Err(ExtError::Malformed("size")));
    }

    #[test]
    fn level_file_swap_over_64k_needs_the_long_flag() {
        let file: Vec<u8> = (0..70_000u32).map(|i| i as u8).collect();
        let long = Frame {
            pack_idx: CONTROL,
            long: true,
            message: level_file_swap(file),
        };
        let bytes = long.encode(Via::Sized).unwrap();
        assert_eq!(bytes[3] & FLAG_LONG, FLAG_LONG);
        assert_eq!(&bytes[6..8], &[0, 0], "len is 0 with the long flag");
        roundtrip(long.clone(), Via::Sized);
        // Frame::control sets long: false, which can't carry the body.
        let short = Frame::control(long.message.clone());
        assert_eq!(short.encode(Via::Sized), Err(ExtError::Oversize));
        assert_eq!(
            long.encode(Via::DATAGRAM),
            Err(ExtError::Malformed("long flag in a datagram"))
        );
    }

    #[test]
    fn unknown_proto_and_msg_are_ignorable() {
        let e = Frame::decode(&[TYPE, 2, 0x01], Via::DATAGRAM).unwrap_err();
        assert_eq!(e, ExtError::UnknownProto(2));
        assert!(e.is_ignorable());
        let e = Frame::decode(&[TYPE, 1, 0x7F, 0, 0xFF, 0xFF, 0, 0], Via::DATAGRAM).unwrap_err();
        assert_eq!(e, ExtError::UnknownMsg(0x7F));
        assert!(e.is_ignorable());
        assert!(!ExtError::Truncated.is_ignorable());
    }

    fn offer() -> Caps {
        Caps {
            ext_protocol: 1,
            api_version: 1,
            caps: Capabilities {
                compress: vec![compression::ZSTD],
                max_datagram: Some(1000),
                ..Capabilities::default()
            },
            packs: vec![],
        }
    }

    fn ack(caps: Capabilities) -> CapsAck {
        CapsAck {
            ext_protocol: 1,
            caps,
            packs: vec![],
        }
    }

    #[test]
    fn ack_cannot_grant_what_was_not_offered() {
        let granted = |c: Capabilities| check_ack(&offer(), &ack(c));
        let g = granted(Capabilities {
            max_datagram: Some(800),
            ..Capabilities::default()
        })
        .unwrap();
        assert_eq!(g.max_frame, 800 - DATAGRAM_OVERHEAD);
        assert_eq!(granted(Capabilities::default()).unwrap().max_frame, 480);
        for bad in [
            Capabilities {
                tile_layer: true,
                ..Capabilities::default()
            },
            Capabilities {
                login_token: true,
                ..Capabilities::default()
            },
            Capabilities {
                max_datagram: Some(1001),
                ..Capabilities::default()
            },
            Capabilities {
                transport: vec![transport::QUIC],
                ..Capabilities::default()
            },
        ] {
            assert_eq!(granted(bad), Err(ExtError::NotOffered));
        }
        // A hand-built grant outside the allowed range is refused, not a panic.
        let mut tiny = offer();
        tiny.caps.max_datagram = Some(16);
        let grant = ack(Capabilities {
            max_datagram: Some(8),
            ..Capabilities::default()
        });
        assert_eq!(
            check_ack(&tiny, &grant),
            Err(ExtError::Malformed("max_datagram"))
        );
        let mut higher = ack(Capabilities::default());
        higher.ext_protocol = 2;
        assert_eq!(check_ack(&offer(), &higher), Err(ExtError::NotOffered));
    }

    #[test]
    fn decoding_never_panics_on_any_prefix() {
        let full = Frame::control(Message::Caps(offer()))
            .encode(Via::DATAGRAM)
            .unwrap();
        for n in 0..=full.len() {
            let _ = Frame::decode(&full[..n], Via::DATAGRAM);
            let _ = Frame::decode(&full[..n], Via::Sized);
        }
    }

    fn ack_packs(n: usize, id_len: usize) -> Vec<AckPack> {
        (0..n)
            .map(|i| {
                let mut id = alloc::format!("p{i:03}.");
                while id.len() < id_len {
                    id.push('x');
                }
                AckPack {
                    pack: PackEntry {
                        id,
                        version: [1, 0, i as u16],
                        sha256: [i as u8; 32],
                    },
                    required: i % 5 == 0,
                    pack_idx: i as u16,
                    signature: None,
                }
            })
            .collect()
    }

    /// Splits `packs`, checks every frame's size and decodes them back into
    /// the same list; returns the number of frames.
    fn split_and_assemble(packs: &[AckPack], max_frame: usize) -> usize {
        let via = Via::Datagram { max_frame };
        let frames = split_pack_list(packs, max_frame).unwrap();
        let mut list = PackListBuilder::new();
        for (i, f) in frames.iter().enumerate() {
            let bytes = f.encode(via).unwrap();
            assert!(bytes.len() <= max_frame);
            let Message::PackList(l) = Frame::decode(&bytes, via).unwrap().message else {
                panic!("not PACK_LIST");
            };
            assert_eq!(usize::from(l.total), packs.len());
            assert!(!list.is_complete(), "complete before frame {i}");
            list.add(&l).unwrap();
        }
        assert!(list.is_complete());
        assert_eq!(list.into_packs(), packs);
        frames.len()
    }

    #[test]
    fn pack_list_many_packs() {
        // 24 packs with 20-byte ids (62 bytes an entry): 7 per 480-byte frame,
        // 18 per 1168.
        assert_eq!(
            split_and_assemble(&ack_packs(24, 20), DEFAULT_FRAME_LIMIT),
            4
        );
        assert_eq!(split_and_assemble(&ack_packs(24, 20), 1168), 2);
        // 60 packs with the longest ids still fit, 4 per frame.
        assert_eq!(
            split_and_assemble(&ack_packs(60, 64), DEFAULT_FRAME_LIMIT),
            15
        );
        // Short ids: no frame holds more than 255 entries.
        assert_eq!(split_and_assemble(&ack_packs(600, 6), 1368 * 100), 3);
    }

    #[test]
    fn signed_entries_count_at_their_size() {
        // A signed 20-byte-id entry is 62 + 96 = 158 bytes: two fit in a
        // 480-byte frame where seven unsigned ones do.
        let signed: Vec<AckPack> = ack_packs(24, 20)
            .into_iter()
            .map(|p| AckPack {
                signature: Some(PackSignature {
                    key: [p.pack_idx as u8; 32],
                    sig: [0xA5; 64],
                }),
                ..p
            })
            .collect();
        assert_eq!(split_and_assemble(&signed, DEFAULT_FRAME_LIMIT), 12);
        let adds = split_pack_list_add(&signed, DEFAULT_FRAME_LIMIT).unwrap();
        assert_eq!(adds.len(), 12);
        for f in &adds {
            assert!(f.encode(Via::DATAGRAM).unwrap().len() <= DEFAULT_FRAME_LIMIT);
        }
    }

    #[test]
    fn pack_list_empty_is_one_frame() {
        let frames = split_pack_list(&[], DEFAULT_FRAME_LIMIT).unwrap();
        assert_eq!(
            frames,
            vec![Frame::control(Message::PackList(PackList {
                total: 0,
                packs: vec![]
            }))]
        );
        let mut list = PackListBuilder::new();
        assert!(!list.is_complete());
        list.add(&PackList {
            total: 0,
            packs: vec![],
        })
        .unwrap();
        assert!(list.is_complete());
    }

    #[test]
    fn pack_list_refusals() {
        // an entry that can never fit
        assert_eq!(
            split_pack_list(&ack_packs(1, 64), 100),
            Err(ExtError::Oversize)
        );
        let mut dup = ack_packs(3, 10);
        dup[2].pack_idx = 0;
        assert!(matches!(
            split_pack_list(&dup, DEFAULT_FRAME_LIMIT),
            Err(ExtError::Malformed(_))
        ));
        let mut control = ack_packs(1, 10);
        control[0].pack_idx = CONTROL;
        assert!(matches!(
            split_pack_list(&control, DEFAULT_FRAME_LIMIT),
            Err(ExtError::Malformed(_))
        ));
    }

    #[test]
    fn pack_list_builder_drops_bad_frames_whole() {
        let packs = ack_packs(4, 10);
        let part = |total, r: core::ops::Range<usize>| PackList {
            total,
            packs: packs[r].to_vec(),
        };
        let mut list = PackListBuilder::new();
        list.add(&part(4, 0..2)).unwrap();
        let before = list.clone();
        // total changed
        assert!(list.add(&part(5, 2..3)).is_err());
        // a pack_idx already listed, next to a fresh one
        assert!(list.add(&part(4, 1..3)).is_err());
        // beyond total
        let mut extra = part(4, 2..4);
        extra.packs.push(AckPack {
            pack_idx: 9,
            ..packs[0].clone()
        });
        assert!(list.add(&extra).is_err());
        assert_eq!(list, before);
        list.add(&part(4, 2..4)).unwrap();
        assert!(list.is_complete());
        assert_eq!(list.packs(), &packs[..]);
    }

    #[test]
    fn pack_list_add_splits_and_follows_the_list() {
        let packs = ack_packs(30, 20);
        let (list_part, added) = packs.split_at(4);
        let via = Via::Datagram {
            max_frame: DEFAULT_FRAME_LIMIT,
        };
        let mut list = PackListBuilder::new();
        for f in split_pack_list(list_part, DEFAULT_FRAME_LIMIT).unwrap() {
            let Message::PackList(l) = f.message else {
                panic!("not PACK_LIST");
            };
            list.add(&l).unwrap();
        }
        // 26 entries of 62 bytes: 7 per 480-byte frame
        let frames = split_pack_list_add(added, DEFAULT_FRAME_LIMIT).unwrap();
        assert_eq!(frames.len(), 4);
        for f in &frames {
            let bytes = f.encode(via).unwrap();
            assert!(bytes.len() <= DEFAULT_FRAME_LIMIT);
            let Message::PackListAdd(l) = Frame::decode(&bytes, via).unwrap().message else {
                panic!("not PACK_LIST_ADD");
            };
            list.add_more(&l).unwrap();
        }
        assert!(list.is_complete());
        assert_eq!(list.total(), Some(4));
        assert_eq!(list.packs(), &packs[..]);
        assert_eq!(split_pack_list_add(&[], DEFAULT_FRAME_LIMIT), Ok(vec![]));
    }

    #[test]
    fn pack_list_add_refusals() {
        let packs = ack_packs(4, 10);
        let add = |r: core::ops::Range<usize>| PackListAdd {
            packs: packs[r].to_vec(),
        };
        // before the list is complete
        let mut list = PackListBuilder::new();
        assert!(list.add_more(&add(0..1)).is_err());
        list.add(&PackList {
            total: 2,
            packs: packs[0..1].to_vec(),
        })
        .unwrap();
        assert!(list.add_more(&add(2..3)).is_err());
        list.add(&PackList {
            total: 2,
            packs: packs[1..2].to_vec(),
        })
        .unwrap();
        let before = list.clone();
        // a pack_idx already listed, next to a fresh one; and no entries
        assert!(list.add_more(&add(1..3)).is_err());
        assert!(list.add_more(&add(2..2)).is_err());
        assert_eq!(list, before);
        // an empty frame neither encodes nor decodes
        let empty = Frame::control(Message::PackListAdd(PackListAdd { packs: vec![] }));
        let via = Via::Datagram {
            max_frame: DEFAULT_FRAME_LIMIT,
        };
        assert!(empty.encode(via).is_err());
        // the list's PACK_LIST frames are over once it is complete
        assert!(
            list.add(&PackList {
                total: 2,
                packs: packs[2..3].to_vec(),
            })
            .is_err()
        );
        list.add_more(&add(2..4)).unwrap();
        assert_eq!(list.packs(), &packs[..]);
        // an entry that can never fit, and a repeated pack_idx
        assert_eq!(
            split_pack_list_add(&ack_packs(1, 64), 100),
            Err(ExtError::Oversize)
        );
        let mut dup = ack_packs(3, 10);
        dup[2].pack_idx = 0;
        assert!(matches!(
            split_pack_list_add(&dup, DEFAULT_FRAME_LIMIT),
            Err(ExtError::Malformed(_))
        ));
    }

    #[test]
    fn caps_ack_granting_pack_list_lists_no_packs() {
        let mut ack = CapsAck {
            ext_protocol: 1,
            caps: Capabilities {
                pack_list: true,
                ..Capabilities::default()
            },
            packs: vec![],
        };
        roundtrip(Frame::control(Message::CapsAck(ack.clone())), Via::DATAGRAM);
        ack.packs = ack_packs(1, 10);
        assert!(matches!(
            Frame::control(Message::CapsAck(ack)).encode(Via::DATAGRAM),
            Err(ExtError::Malformed(_))
        ));
    }
}
