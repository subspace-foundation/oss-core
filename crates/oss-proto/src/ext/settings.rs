//! Pack settings, `SETTINGS` / `SETTINGS_SET` / `SETTINGS_RESULT` (spec page
//! `pack-settings`, 0.1.0).
//!
//! A zone keeps a small key/value list for each pack in each arena. A client
//! granted [`pack_settings`](super::cap::PACK_SETTINGS) gets one pack's whole
//! list in [`Message::Settings`] frames, asks for a
//! change with [`Message::SettingsSet`], and is
//! answered with [`Message::SettingsResult`].
//! Values are opaque bytes that belong to the pack.
//!
//! The frame carries the three bodies as bytes; this module reads and writes
//! them. A list (an [entries](encode_list) list) longer than one frame
//! travels in chunks: [`split_settings`] and [`split_set`] make the bodies,
//! and an [`Assembler`] puts them back together. [`Store::apply_write`] is
//! the server's rule for a completed write.
//!
//! Every `SETTINGS` carries the player's **epoch**, the server's number for
//! the player's current stay in an arena, and a `SETTINGS_SET` carries the
//! epoch of the settings it changes, so a write made in one arena can never
//! land in another.
//!
//! ```
//! use oss_proto::ext::settings::{
//!     split_settings, Assembler, Entries, ListKind, Settings, decode_list,
//! };
//!
//! let mut entries = Entries::new();
//! entries.insert("mode".into(), b"2".to_vec());
//! let bodies = split_settings(2, 3, 7, true, &entries, 480).unwrap();
//! let mut asm = Assembler::default();
//! let mut done = None;
//! for body in &bodies {
//!     let s = Settings::decode(body).unwrap();
//!     done = asm.push(s.header(), &s.chunk).unwrap();
//! }
//! let ((pack_idx, epoch, revision, can_write), list) = done.unwrap();
//! assert_eq!((pack_idx, epoch, revision, can_write), (2, 3, 7, true));
//! assert_eq!(decode_list(ListKind::Settings, &list).unwrap(), entries);
//! ```

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use super::{CONTROL, ExtError, Frame, HEADER_LEN, Message, Rd};

/// Longest key, in bytes.
pub const MAX_KEY: usize = 32;
/// Longest value, in bytes.
pub const MAX_VALUE: usize = 8192;
/// Most keys per pack per arena.
pub const MAX_KEYS: usize = 64;
/// Most bytes of keys and values per pack per arena.
pub const MAX_BYTES: usize = 16384;
/// Longest entries list on the wire: 64 entries using all of [`MAX_BYTES`].
pub const MAX_LIST: usize = 1 + MAX_KEYS * 3 + MAX_BYTES;
/// Bytes of fixed fields before a chunk, in both `SETTINGS` and
/// `SETTINGS_SET`.
pub const FIXED_LEN: usize = 17;
/// Seconds a client waits for a `SETTINGS_RESULT` before giving up.
pub const ANSWER_TIMEOUT_SECS: u32 = 10;

/// A pack's settings, or a change to them: key to value, in key order
/// (byte order, as the wire wants). In a change an empty value deletes.
pub type Entries = BTreeMap<String, Vec<u8>>;

/// Which kind of entries list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListKind {
    /// The stored settings (`SETTINGS`): values 1–8192 bytes, at most
    /// [`MAX_BYTES`] in all.
    Settings,
    /// A change (`SETTINGS_SET`): at least one entry; an empty value deletes.
    Changes,
}

/// Whether `key` follows the key rule: 1–32 bytes of `a`–`z`, `0`–`9`, `.`,
/// `_`, `-`.
pub fn valid_key(key: &[u8]) -> bool {
    (1..=MAX_KEY).contains(&key.len())
        && key
            .iter()
            .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'.' | b'_' | b'-'))
}

/// Bytes of keys and values in `entries`, the measure [`MAX_BYTES`] limits.
pub fn size(entries: &Entries) -> usize {
    entries.iter().map(|(k, v)| k.len() + v.len()).sum()
}

fn check_list(kind: ListKind, entries: &Entries) -> Result<(), ExtError> {
    if entries.len() > MAX_KEYS {
        return Err(ExtError::Malformed("more than 64 entries"));
    }
    if kind == ListKind::Changes && entries.is_empty() {
        return Err(ExtError::Malformed("empty change"));
    }
    for (k, v) in entries {
        if !valid_key(k.as_bytes()) {
            return Err(ExtError::Malformed("settings key"));
        }
        if v.len() > MAX_VALUE || (kind == ListKind::Settings && v.is_empty()) {
            return Err(ExtError::Malformed("settings value length"));
        }
    }
    if kind == ListKind::Settings && size(entries) > MAX_BYTES {
        return Err(ExtError::Malformed("settings over 16384 bytes"));
    }
    Ok(())
}

/// Encodes an entries list, refusing what [`decode_list`] would refuse.
pub fn encode_list(kind: ListKind, entries: &Entries) -> Result<Vec<u8>, ExtError> {
    check_list(kind, entries)?;
    let mut out = Vec::with_capacity(1 + entries.len() * 3 + size(entries));
    out.push(entries.len() as u8);
    for (k, v) in entries {
        out.push(k.len() as u8);
        out.extend_from_slice(k.as_bytes());
        out.extend_from_slice(&(v.len() as u16).to_le_bytes());
        out.extend_from_slice(v);
    }
    Ok(out)
}

/// Decodes an entries list. Keys must be valid and strictly ascending, and
/// the list must end exactly after its last entry.
pub fn decode_list(kind: ListKind, b: &[u8]) -> Result<Entries, ExtError> {
    let mut r = Rd::new(b);
    let count = usize::from(r.u8()?);
    if count > MAX_KEYS {
        return Err(ExtError::Malformed("more than 64 entries"));
    }
    if kind == ListKind::Changes && count == 0 {
        return Err(ExtError::Malformed("empty change"));
    }
    let mut out = Entries::new();
    let mut last: Option<&[u8]> = None;
    let mut bytes = 0usize;
    for _ in 0..count {
        let klen = usize::from(r.u8()?);
        if !(1..=MAX_KEY).contains(&klen) {
            return Err(ExtError::Malformed("settings key length"));
        }
        let key = r.bytes(klen)?;
        if !valid_key(key) {
            return Err(ExtError::Malformed("settings key"));
        }
        if last.is_some_and(|l| key <= l) {
            return Err(ExtError::Malformed("settings keys out of order"));
        }
        last = Some(key);
        let vlen = usize::from(r.u16()?);
        if vlen > MAX_VALUE || (kind == ListKind::Settings && vlen == 0) {
            return Err(ExtError::Malformed("settings value length"));
        }
        let value = r.bytes(vlen)?;
        bytes += klen + vlen;
        // the key rule makes it ASCII
        let key =
            String::from_utf8(key.to_vec()).map_err(|_| ExtError::Malformed("settings key"))?;
        out.insert(key, value.to_vec());
    }
    if r.remaining() != 0 {
        return Err(ExtError::Malformed("bytes after the last entry"));
    }
    if kind == ListKind::Settings && bytes > MAX_BYTES {
        return Err(ExtError::Malformed("settings over 16384 bytes"));
    }
    Ok(out)
}

/// A run of a list's bytes, as every message here carries one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chunk {
    /// Length of the whole list, 1–[`MAX_LIST`].
    pub total: u16,
    /// Where this chunk starts in the list.
    pub offset: u16,
    /// The bytes, at least one; `offset + len` is at most `total`.
    pub data: Vec<u8>,
}

impl Chunk {
    fn check(&self) -> Result<(), ExtError> {
        let total = usize::from(self.total);
        if !(1..=MAX_LIST).contains(&total)
            || self.data.is_empty()
            || usize::from(self.offset) + self.data.len() > total
        {
            return Err(ExtError::Malformed("chunk"));
        }
        Ok(())
    }

    fn read(r: &mut Rd<'_>) -> Result<Self, ExtError> {
        let total = r.u16()?;
        let offset = r.u16()?;
        let len = usize::from(r.u16()?);
        let data = r.bytes(len)?.to_vec();
        let c = Chunk {
            total,
            offset,
            data,
        };
        c.check()?;
        Ok(c)
    }

    fn write(&self, out: &mut Vec<u8>) -> Result<(), ExtError> {
        self.check()?;
        let len = u16::try_from(self.data.len()).map_err(|_| ExtError::Malformed("chunk"))?;
        out.extend_from_slice(&self.total.to_le_bytes());
        out.extend_from_slice(&self.offset.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&self.data);
        Ok(())
    }
}

fn pack_idx(p: u16) -> Result<u16, ExtError> {
    if p == CONTROL {
        Err(ExtError::Malformed("pack_idx 0xFFFF"))
    } else {
        Ok(p)
    }
}

/// `SETTINGS` (S2C): a chunk of one pack's settings in the player's arena.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// The receiver's index of the pack.
    pub pack_idx: u16,
    /// The player's current stay in an arena; it changes on every entry.
    pub epoch: u32,
    /// 0 when nothing was ever written, then one more per write that changed
    /// them.
    pub revision: u32,
    /// This player may change the settings now (a hint for the pack).
    pub can_write: bool,
    /// The chunk of the settings list.
    pub chunk: Chunk,
}

impl Settings {
    /// Decodes a `SETTINGS` body. Bytes after the chunk are ignored.
    pub fn decode(b: &[u8]) -> Result<Self, ExtError> {
        let mut r = Rd::new(b);
        let p = r.u16()?;
        let epoch = r.u32()?;
        let revision = r.u32()?;
        let flags = r.u8()?;
        let chunk = Chunk::read(&mut r)?;
        Ok(Self {
            pack_idx: pack_idx(p)?,
            epoch,
            revision,
            can_write: flags & 1 != 0,
            chunk,
        })
    }

    /// Appends the body to `out`.
    pub fn encode(&self, out: &mut Vec<u8>) -> Result<(), ExtError> {
        pack_idx(self.pack_idx)?;
        out.extend_from_slice(&self.pack_idx.to_le_bytes());
        out.extend_from_slice(&self.epoch.to_le_bytes());
        out.extend_from_slice(&self.revision.to_le_bytes());
        out.push(u8::from(self.can_write));
        self.chunk.write(out)
    }

    /// The fields every chunk of one list shares, for an [`Assembler`].
    /// `(pack_idx, epoch, revision, can_write)`.
    pub fn header(&self) -> (u16, u32, u32, bool) {
        (self.pack_idx, self.epoch, self.revision, self.can_write)
    }

    /// The body as a control frame.
    pub fn frame(&self) -> Result<Frame, ExtError> {
        let mut body = Vec::new();
        self.encode(&mut body)?;
        Ok(Frame::control(Message::Settings(body)))
    }
}

/// `SETTINGS_SET` (C2S): a chunk of a change to one pack's settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsSet {
    /// The sender's index of the pack.
    pub pack_idx: u16,
    /// Chosen by the client, 1–255, returned in the answer.
    pub request: u8,
    /// The epoch of the `SETTINGS` the change was made against.
    pub epoch: u32,
    /// The revision the change was made against.
    pub base: u32,
    /// The chunk of the changes list.
    pub chunk: Chunk,
}

impl SettingsSet {
    /// Decodes a `SETTINGS_SET` body. Bytes after the chunk are ignored.
    pub fn decode(b: &[u8]) -> Result<Self, ExtError> {
        let mut r = Rd::new(b);
        let p = r.u16()?;
        let request = r.u8()?;
        let epoch = r.u32()?;
        let base = r.u32()?;
        let chunk = Chunk::read(&mut r)?;
        if request == 0 {
            return Err(ExtError::Malformed("request 0"));
        }
        Ok(Self {
            pack_idx: pack_idx(p)?,
            request,
            epoch,
            base,
            chunk,
        })
    }

    /// Appends the body to `out`.
    pub fn encode(&self, out: &mut Vec<u8>) -> Result<(), ExtError> {
        pack_idx(self.pack_idx)?;
        if self.request == 0 {
            return Err(ExtError::Malformed("request 0"));
        }
        out.extend_from_slice(&self.pack_idx.to_le_bytes());
        out.push(self.request);
        out.extend_from_slice(&self.epoch.to_le_bytes());
        out.extend_from_slice(&self.base.to_le_bytes());
        self.chunk.write(out)
    }

    /// The fields every chunk of one write shares, for an [`Assembler`].
    /// `(pack_idx, request, epoch, base)`.
    pub fn header(&self) -> (u16, u8, u32, u32) {
        (self.pack_idx, self.request, self.epoch, self.base)
    }

    /// The body as a control frame.
    pub fn frame(&self) -> Result<Frame, ExtError> {
        let mut body = Vec::new();
        self.encode(&mut body)?;
        Ok(Frame::control(Message::SettingsSet(body)))
    }
}

/// The answer to a write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Status {
    /// Written. If it changed the settings, the new `SETTINGS` came first.
    Ok = 0,
    /// This player may not change this pack's settings here.
    Denied = 1,
    /// Made against settings no longer current: another write came first, or
    /// it was made in an earlier stay. The current settings already arrived.
    Stale = 2,
    /// The result of a well-formed change would break a limit.
    TooLarge = 3,
    /// The change could not be assembled or decoded.
    Invalid = 4,
    /// Not now: no arena, the player left, no answer in time, no store, a
    /// full store, or saving failed.
    Unavailable = 5,
    /// Too many writes, or replaced by a newer write before it was complete.
    Busy = 6,
}

impl Status {
    /// The status for a wire value, if defined.
    pub fn from_u8(v: u8) -> Option<Self> {
        Some(match v {
            0 => Self::Ok,
            1 => Self::Denied,
            2 => Self::Stale,
            3 => Self::TooLarge,
            4 => Self::Invalid,
            5 => Self::Unavailable,
            6 => Self::Busy,
            _ => return None,
        })
    }

    /// The lower-case name the spec and the client API use.
    pub fn name(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Denied => "denied",
            Self::Stale => "stale",
            Self::TooLarge => "too_large",
            Self::Invalid => "invalid",
            Self::Unavailable => "unavailable",
            Self::Busy => "busy",
        }
    }

    /// The status with this name.
    pub fn from_name(name: &str) -> Option<Self> {
        (0..=6).filter_map(Self::from_u8).find(|s| s.name() == name)
    }
}

/// `SETTINGS_RESULT` (S2C): the answer to a `SETTINGS_SET`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SettingsResult {
    /// The receiver's index of the pack.
    pub pack_idx: u16,
    /// The write's `request`.
    pub request: u8,
    /// The answer.
    pub status: Status,
    /// After `Ok` the new revision, otherwise the current one (0 if unknown).
    pub revision: u32,
}

impl SettingsResult {
    /// Decodes a `SETTINGS_RESULT` body.
    pub fn decode(b: &[u8]) -> Result<Self, ExtError> {
        let mut r = Rd::new(b);
        let p = r.u16()?;
        let request = r.u8()?;
        let status = r.u8()?;
        let revision = r.u32()?;
        Ok(Self {
            pack_idx: pack_idx(p)?,
            request,
            status: Status::from_u8(status).ok_or(ExtError::Malformed("status"))?,
            revision,
        })
    }

    /// Appends the body to `out`.
    pub fn encode(&self, out: &mut Vec<u8>) -> Result<(), ExtError> {
        pack_idx(self.pack_idx)?;
        out.extend_from_slice(&self.pack_idx.to_le_bytes());
        out.push(self.request);
        out.push(self.status as u8);
        out.extend_from_slice(&self.revision.to_le_bytes());
        Ok(())
    }

    /// The body as a control frame.
    pub fn frame(&self) -> Result<Frame, ExtError> {
        let mut body = Vec::new();
        self.encode(&mut body)?;
        Ok(Frame::control(Message::SettingsResult(body)))
    }
}

/// Bytes of list per chunk for a frame limit.
fn chunk_room(max_frame: usize) -> Result<usize, ExtError> {
    max_frame
        .checked_sub(HEADER_LEN + FIXED_LEN)
        .filter(|n| *n > 0)
        .ok_or(ExtError::Oversize)
}

fn chunks(list: &[u8], max_frame: usize) -> Result<Vec<Chunk>, ExtError> {
    let room = chunk_room(max_frame)?;
    let total = u16::try_from(list.len()).map_err(|_| ExtError::Malformed("list too long"))?;
    Ok(list
        .chunks(room)
        .enumerate()
        .map(|(i, c)| Chunk {
            total,
            offset: (i * room) as u16,
            data: c.to_vec(),
        })
        .collect())
}

/// The `SETTINGS` bodies for one pack's settings, as large as `max_frame`
/// (the session's frame limit) allows, in order.
pub fn split_settings(
    pack_idx: u16,
    epoch: u32,
    revision: u32,
    can_write: bool,
    entries: &Entries,
    max_frame: usize,
) -> Result<Vec<Vec<u8>>, ExtError> {
    let list = encode_list(ListKind::Settings, entries)?;
    chunks(&list, max_frame)?
        .into_iter()
        .map(|chunk| {
            let mut body = Vec::new();
            Settings {
                pack_idx,
                epoch,
                revision,
                can_write,
                chunk,
            }
            .encode(&mut body)?;
            Ok(body)
        })
        .collect()
}

/// The `SETTINGS_SET` bodies for a change, as large as `max_frame` allows,
/// in order.
pub fn split_set(
    pack_idx: u16,
    request: u8,
    epoch: u32,
    base: u32,
    changes: &Entries,
    max_frame: usize,
) -> Result<Vec<Vec<u8>>, ExtError> {
    let list = encode_list(ListKind::Changes, changes)?;
    chunks(&list, max_frame)?
        .into_iter()
        .map(|chunk| {
            let mut body = Vec::new();
            SettingsSet {
                pack_idx,
                request,
                epoch,
                base,
                chunk,
            }
            .encode(&mut body)?;
            Ok(body)
        })
        .collect()
}

/// Puts one message's lists back together from their chunks. `H` is the
/// fields every chunk of a list shares ([`Settings::header`],
/// [`SettingsSet::header`]).
#[derive(Debug, Clone)]
pub struct Assembler<H> {
    current: Option<(H, u16, Vec<u8>)>,
}

impl<H> Default for Assembler<H> {
    fn default() -> Self {
        Self { current: None }
    }
}

impl<H: PartialEq + Clone> Assembler<H> {
    /// Adds a chunk. Returns the shared fields and the whole list (still
    /// encoded: decode it with [`decode_list`]) when this chunk completes
    /// one. A chunk at offset 0 starts a new list; a continuation that does
    /// not fit is `malformed` and drops the list being assembled.
    #[allow(clippy::type_complexity)]
    pub fn push(&mut self, header: H, chunk: &Chunk) -> Result<Option<(H, Vec<u8>)>, ExtError> {
        chunk.check()?;
        if chunk.offset == 0 {
            self.current = Some((header.clone(), chunk.total, Vec::new()));
        }
        let Some((h, total, got)) = self.current.as_mut() else {
            return Err(ExtError::Malformed("chunk without a start"));
        };
        if *h != header || *total != chunk.total || got.len() != usize::from(chunk.offset) {
            self.current = None;
            return Err(ExtError::Malformed("chunk does not continue the list"));
        }
        got.extend_from_slice(&chunk.data);
        if got.len() == usize::from(*total) {
            let (h, _, list) = self.current.take().expect("current list");
            return Ok(Some((h, list)));
        }
        Ok(None)
    }

    /// Whether a list is being assembled.
    pub fn pending(&self) -> bool {
        self.current.is_some()
    }

    /// The fields of the list being assembled, if any.
    pub fn current(&self) -> Option<&H> {
        self.current.as_ref().map(|(h, _, _)| h)
    }

    /// Drops the list being assembled.
    pub fn clear(&mut self) {
        self.current = None;
    }
}

/// One pack's settings in one arena, as a server keeps them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Store {
    /// 0 when nothing was ever written, then one more per write that
    /// changed the settings.
    pub revision: u32,
    /// The settings.
    pub entries: Entries,
}

impl Store {
    /// Applies a completed write (its changes list, still encoded) made in
    /// stay `epoch` against `base`, by a player whose stay is now `current`
    /// and who may (`may_write`) or may not write. Checks in the spec's
    /// order: `Denied`, `Stale` (another stay), `Invalid`, `Stale` (another
    /// revision), `TooLarge`; a change to a store at revision `u32::MAX` is
    /// `Unavailable`.
    ///
    /// On `Ok` the store changed and its revision is one higher, unless the
    /// write changed nothing: then it is `Ok` with the store as it was, and
    /// there is nothing to save or send. Compare the revision to tell.
    pub fn apply_write(
        &mut self,
        epoch: u32,
        current: u32,
        base: u32,
        list: &[u8],
        may_write: bool,
    ) -> Status {
        if !may_write {
            return Status::Denied;
        }
        if epoch != current {
            return Status::Stale;
        }
        let Ok(changes) = decode_list(ListKind::Changes, list) else {
            return Status::Invalid;
        };
        if base != self.revision {
            return Status::Stale;
        }
        let mut next = self.entries.clone();
        for (k, v) in changes {
            if v.is_empty() {
                next.remove(&k);
            } else {
                next.insert(k, v);
            }
        }
        if next.len() > MAX_KEYS || size(&next) > MAX_BYTES {
            return Status::TooLarge;
        }
        if next == self.entries {
            return Status::Ok;
        }
        let Some(revision) = self.revision.checked_add(1) else {
            return Status::Unavailable;
        };
        self.revision = revision;
        self.entries = next;
        Status::Ok
    }

    /// The `SETTINGS` bodies for this store, for one player in stay `epoch`.
    pub fn bodies(
        &self,
        pack_idx: u16,
        epoch: u32,
        can_write: bool,
        max_frame: usize,
    ) -> Result<Vec<Vec<u8>>, ExtError> {
        split_settings(
            pack_idx,
            epoch,
            self.revision,
            can_write,
            &self.entries,
            max_frame,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn entries(pairs: &[(&str, &[u8])]) -> Entries {
        pairs
            .iter()
            .map(|(k, v)| (String::from(*k), v.to_vec()))
            .collect()
    }

    #[test]
    fn worked_examples() {
        let e = entries(&[("mode", b"2")]);
        let bodies = split_settings(2, 3, 7, true, &e, 480).unwrap();
        assert_eq!(
            bodies,
            vec![vec![
                0x02, 0x00, 0x03, 0, 0, 0, 0x07, 0, 0, 0, 0x01, 0x09, 0, 0, 0, 0x09, 0, 0x01, 0x04,
                b'm', b'o', b'd', b'e', 0x01, 0x00, b'2'
            ]]
        );
        let c = entries(&[("a", b"1"), ("b", b"")]);
        let bodies = split_set(2, 5, 3, 7, &c, 480).unwrap();
        assert_eq!(bodies.len(), 1);
        assert_eq!(bodies[0].len(), 27);
        let r = SettingsResult {
            pack_idx: 2,
            request: 5,
            status: Status::Ok,
            revision: 8,
        };
        let mut out = Vec::new();
        r.encode(&mut out).unwrap();
        assert_eq!(out, [2, 0, 5, 0, 8, 0, 0, 0]);
        assert_eq!(SettingsResult::decode(&out).unwrap(), r);
    }

    #[test]
    fn largest_list_round_trips_through_chunks() {
        let big: Entries = (0..64)
            .map(|i| (alloc::format!("k{i:02}"), vec![b'v'; 253]))
            .collect();
        assert_eq!(
            encode_list(ListKind::Settings, &big).unwrap().len(),
            MAX_LIST
        );
        for max_frame in [480usize, 1168] {
            let bodies = split_settings(4, 2, 12, false, &big, max_frame).unwrap();
            let mut asm = Assembler::default();
            let mut done = None;
            for b in &bodies {
                assert!(b.len() + HEADER_LEN <= max_frame);
                let s = Settings::decode(b).unwrap();
                done = asm.push(s.header(), &s.chunk).unwrap();
            }
            let (h, list) = done.unwrap();
            assert_eq!(h, (4, 2, 12, false));
            assert_eq!(decode_list(ListKind::Settings, &list).unwrap(), big);
            assert!(!asm.pending());
        }
    }

    #[test]
    fn store_rules() {
        let mut s = Store::default();
        let set =
            |pairs: &[(&str, &[u8])]| encode_list(ListKind::Changes, &entries(pairs)).unwrap();
        let w =
            |s: &mut Store, base: u32, list: &[u8], may: bool| s.apply_write(5, 5, base, list, may);
        assert_eq!(w(&mut s, 0, &set(&[("a", b"1")]), false), Status::Denied);
        assert_eq!(
            s.apply_write(4, 5, 0, &set(&[("a", b"1")]), true),
            Status::Stale,
            "a write from another stay, though both revisions are 0"
        );
        assert_eq!(w(&mut s, 0, &[0], true), Status::Invalid);
        assert_eq!(w(&mut s, 1, &set(&[("a", b"1")]), true), Status::Stale);
        assert_eq!(w(&mut s, 0, &set(&[("a", b"1")]), true), Status::Ok);
        assert_eq!(s.revision, 1);
        assert_eq!(
            w(&mut s, 1, &set(&[("a", b"1"), ("z", b"")]), true),
            Status::Ok
        );
        assert_eq!(s.revision, 1, "a write that changes nothing");
        assert_eq!(
            w(&mut s, 1, &set(&[("a", b""), ("b", b"2")]), true),
            Status::Ok
        );
        assert_eq!(s.entries, entries(&[("b", b"2")]));
        let huge = [0u8; MAX_VALUE];
        assert_eq!(
            w(&mut s, 2, &set(&[("x", &huge), ("y", &huge)]), true),
            Status::TooLarge
        );
        assert_eq!(s.revision, 2);
        let mut full = Store {
            revision: u32::MAX,
            entries: Entries::new(),
        };
        assert_eq!(
            w(&mut full, u32::MAX, &set(&[("a", b"1")]), true),
            Status::Unavailable
        );
    }

    #[test]
    fn tiny_frame_limit_is_oversize() {
        assert_eq!(
            split_settings(0, 1, 0, false, &Entries::new(), HEADER_LEN + FIXED_LEN),
            Err(ExtError::Oversize)
        );
    }

    #[test]
    fn status_names_round_trip() {
        for v in 0..=6 {
            let s = Status::from_u8(v).unwrap();
            assert_eq!(Status::from_name(s.name()), Some(s));
        }
        assert_eq!(Status::from_u8(7), None);
    }
}
