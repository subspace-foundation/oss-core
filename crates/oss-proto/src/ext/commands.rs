//! Command discovery, `CMD_LIST_REQ` / `CMD_LIST` / `CMD_LIST_CHANGED` (spec
//! page `commands`, 0.1.0).
//!
//! A client granted [`commands`](super::cap::COMMANDS) asks with
//! [`Message::CmdListReq`](super::Message::CmdListReq), giving the revision it
//! holds (0 for none). The server answers with
//! [`Message::CmdList`](super::Message::CmdList): the commands the player may
//! use now, or `unchanged` when the held revision is current ([`answer`]). When
//! the list changes, the server sends
//! [`Message::CmdListChanged`](super::Message::CmdListChanged) with the new
//! revision, and the client asks again.
//!
//! The frame carries the three bodies as bytes, as the `extension-packet`
//! page says; this module reads and writes them ([`decode_req`],
//! [`CmdList::decode`], [`decode_changed`] and their encoders).
//!
//! A `CMD_LIST` is too big for a datagram unless the list is short: send it
//! in a sized transfer when [`Frame::encode`](super::Frame::encode) with a
//! datagram limit says [`Oversize`](super::ExtError::Oversize).
//!
//! ```
//! use oss_proto::ext::commands::{CmdList, CommandEntry, targets};
//!
//! let list = CmdList {
//!     revision: 7,
//!     unchanged: false,
//!     commands: vec![CommandEntry {
//!         name: "next".into(),
//!         targets: targets::NONE,
//!         category: "Matches".into(),
//!         args: "[queue]".into(),
//!         summary: "Join the next match.".into(),
//!         help: String::new(),
//!     }],
//! };
//! let mut body = Vec::new();
//! list.encode(&mut body).unwrap();
//! assert_eq!(CmdList::decode(&body).unwrap(), list);
//! ```

use alloc::string::String;
use alloc::vec::Vec;

use super::{ExtError, Rd};

/// Largest `CMD_LIST` body, in bytes.
pub const MAX_BODY: usize = 262_144;
/// Most entries in one `CMD_LIST`.
pub const MAX_COUNT: usize = 1024;
/// Longest command name, in bytes.
pub const MAX_NAME: usize = 32;
/// Longest `category`, in bytes.
pub const MAX_CATEGORY: usize = 32;
/// Longest `args`, in bytes.
pub const MAX_ARGS: usize = 128;
/// Longest `summary`, in bytes.
pub const MAX_SUMMARY: usize = 160;
/// Longest `help`, in bytes.
pub const MAX_HELP: usize = 2048;

const FLAG_UNCHANGED: u8 = 0x01;

/// `targets` bits: the ways a command may be used.
pub mod targets {
    /// Typed in public chat with no target.
    pub const NONE: u8 = 0x01;
    /// Sent privately to a player.
    pub const PLAYER: u8 = 0x02;
    /// Sent to a team.
    pub const TEAM: u8 = 0x04;
    /// Aimed at the arena.
    pub const ARENA: u8 = 0x08;
    /// Every bit the page defines; the others are reserved and ignored.
    pub const KNOWN: u8 = NONE | PLAYER | TEAM | ARENA;
}

/// One command, as listed in a `CMD_LIST`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CommandEntry {
    /// 1–32 of lower-case ASCII letters, digits, `_`, `-`, `.`.
    pub name: String,
    /// [`targets`] bits, at least one known one.
    pub targets: u8,
    /// The group it is listed under, at most [`MAX_CATEGORY`] bytes.
    pub category: String,
    /// Its arguments, as `?help` would show them, at most [`MAX_ARGS`] bytes.
    pub args: String,
    /// One line, at most [`MAX_SUMMARY`] bytes.
    pub summary: String,
    /// Longer help, lines separated by `\n`, at most [`MAX_HELP`] bytes.
    pub help: String,
}

/// A `CMD_LIST` body.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CmdList {
    /// The list's revision, never 0.
    pub revision: u32,
    /// The client's held revision is current: `commands` is empty.
    pub unchanged: bool,
    /// The commands, names unique.
    pub commands: Vec<CommandEntry>,
}

/// True for a name the page accepts.
pub fn is_valid_name(name: &str) -> bool {
    (1..=MAX_NAME).contains(&name.len()) && name.bytes().all(is_name_byte)
}

fn is_name_byte(b: u8) -> bool {
    matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-' | b'.')
}

fn is_control(c: char) -> bool {
    c <= '\u{1f}' || c == '\u{7f}'
}

/// Checks one text field: its length, and no control characters (`\n` only
/// where `newlines`).
fn check_text(s: &str, max: usize, newlines: bool) -> Result<(), ExtError> {
    if s.len() > max || s.chars().any(|c| is_control(c) && !(newlines && c == '\n')) {
        return Err(ExtError::Malformed("text"));
    }
    Ok(())
}

/// Decodes a `CMD_LIST_REQ` body: the revision the client holds, 0 for none.
pub fn decode_req(body: &[u8]) -> Result<u32, ExtError> {
    Rd::new(body).u32()
}

/// Decodes a `CMD_LIST_CHANGED` body: the new revision, never 0.
pub fn decode_changed(body: &[u8]) -> Result<u32, ExtError> {
    match Rd::new(body).u32()? {
        0 => Err(ExtError::Malformed("revision")),
        r => Ok(r),
    }
}

/// A `CMD_LIST_REQ` body.
pub fn encode_req(held: u32) -> Vec<u8> {
    held.to_le_bytes().to_vec()
}

/// A `CMD_LIST_CHANGED` body; a revision of 0 is refused.
pub fn encode_changed(revision: u32) -> Result<Vec<u8>, ExtError> {
    if revision == 0 {
        return Err(ExtError::Malformed("revision"));
    }
    Ok(revision.to_le_bytes().to_vec())
}

impl CmdList {
    /// Decodes a `CMD_LIST` body, in the page's order: its size, then the
    /// fixed fields, then each entry.
    pub fn decode(body: &[u8]) -> Result<Self, ExtError> {
        if body.len() > MAX_BODY {
            return Err(ExtError::Oversize);
        }
        let mut r = Rd::new(body);
        let revision = r.u32()?;
        let unchanged = r.u8()? & FLAG_UNCHANGED != 0;
        let count = usize::from(r.u16()?);
        if revision == 0 {
            return Err(ExtError::Malformed("revision"));
        }
        if count > MAX_COUNT {
            return Err(ExtError::Malformed("count"));
        }
        if unchanged && count != 0 {
            return Err(ExtError::Malformed("unchanged with entries"));
        }
        let mut commands: Vec<CommandEntry> = Vec::with_capacity(count);
        for _ in 0..count {
            let n = usize::from(r.u8()?);
            if !(1..=MAX_NAME).contains(&n) {
                return Err(ExtError::Malformed("name"));
            }
            let name = r.bytes(n)?;
            if !name.iter().all(|b| is_name_byte(*b)) {
                return Err(ExtError::Malformed("name"));
            }
            // ASCII, checked above.
            let name = String::from_utf8_lossy(name).into_owned();
            if commands.iter().any(|c| c.name == name) {
                return Err(ExtError::Malformed("duplicate name"));
            }
            let targets = r.u8()? & targets::KNOWN;
            if targets == 0 {
                return Err(ExtError::Malformed("targets"));
            }
            let category = text(&mut r, false, MAX_CATEGORY, false)?;
            let args = text(&mut r, false, MAX_ARGS, false)?;
            let summary = text(&mut r, false, MAX_SUMMARY, false)?;
            let help = text(&mut r, true, MAX_HELP, true)?;
            commands.push(CommandEntry {
                name,
                targets,
                category,
                args,
                summary,
                help,
            });
        }
        Ok(Self {
            revision,
            unchanged,
            commands,
        })
    }

    /// Appends the body to `out`. A list the page would not accept is refused
    /// with [`ExtError::Malformed`], one over [`MAX_BODY`] with
    /// [`ExtError::Oversize`]; `out` is left as it was.
    pub fn encode(&self, out: &mut Vec<u8>) -> Result<(), ExtError> {
        if self.revision == 0 {
            return Err(ExtError::Malformed("revision"));
        }
        if self.commands.len() > MAX_COUNT {
            return Err(ExtError::Malformed("count"));
        }
        if self.unchanged && !self.commands.is_empty() {
            return Err(ExtError::Malformed("unchanged with entries"));
        }
        let start = out.len();
        let result = self.encode_into(out);
        if result.is_err() {
            out.truncate(start);
        }
        result
    }

    fn encode_into(&self, out: &mut Vec<u8>) -> Result<(), ExtError> {
        let start = out.len();
        out.extend_from_slice(&self.revision.to_le_bytes());
        out.push(if self.unchanged { FLAG_UNCHANGED } else { 0 });
        // At most MAX_COUNT, checked by the caller.
        out.extend_from_slice(&(self.commands.len() as u16).to_le_bytes());
        for (i, c) in self.commands.iter().enumerate() {
            if !is_valid_name(&c.name) || self.commands[..i].iter().any(|d| d.name == c.name) {
                return Err(ExtError::Malformed("name"));
            }
            if c.targets & targets::KNOWN == 0 {
                return Err(ExtError::Malformed("targets"));
            }
            check_text(&c.category, MAX_CATEGORY, false)?;
            check_text(&c.args, MAX_ARGS, false)?;
            check_text(&c.summary, MAX_SUMMARY, false)?;
            check_text(&c.help, MAX_HELP, true)?;
            out.push(c.name.len() as u8);
            out.extend_from_slice(c.name.as_bytes());
            out.push(c.targets & targets::KNOWN);
            for s in [&c.category, &c.args, &c.summary] {
                out.push(s.len() as u8);
                out.extend_from_slice(s.as_bytes());
            }
            out.extend_from_slice(&(c.help.len() as u16).to_le_bytes());
            out.extend_from_slice(c.help.as_bytes());
            if out.len() - start > MAX_BODY {
                return Err(ExtError::Oversize);
            }
        }
        Ok(())
    }
}

/// Reads one text field. The length is judged against the limit before the
/// bytes are read, so a length over the limit is malformed even when the body
/// ends early.
fn text(r: &mut Rd<'_>, wide: bool, max: usize, newlines: bool) -> Result<String, ExtError> {
    let n = if wide {
        usize::from(r.u16()?)
    } else {
        usize::from(r.u8()?)
    };
    if n > max {
        return Err(ExtError::Malformed("text"));
    }
    let s = core::str::from_utf8(r.bytes(n)?).map_err(|_| ExtError::Malformed("utf-8"))?;
    check_text(s, max, newlines)?;
    Ok(String::from(s))
}

/// The `CMD_LIST` that answers a `CMD_LIST_REQ` holding `held`, when the
/// current list is `commands` at revision `current` (never 0): `unchanged`
/// if `held` is current, else the whole list.
pub fn answer(held: u32, current: u32, commands: &[CommandEntry]) -> CmdList {
    if held == current {
        CmdList {
            revision: current,
            unchanged: true,
            commands: Vec::new(),
        }
    } else {
        CmdList {
            revision: current,
            unchanged: false,
            commands: commands.to_vec(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn entry(name: &str) -> CommandEntry {
        CommandEntry {
            name: name.into(),
            targets: targets::NONE,
            ..Default::default()
        }
    }

    #[test]
    fn refuses_to_encode_what_it_would_not_decode() {
        let mut out = vec![9];
        let bad = [
            CmdList {
                revision: 0,
                ..Default::default()
            },
            CmdList {
                revision: 1,
                unchanged: true,
                commands: vec![entry("a")],
            },
            CmdList {
                revision: 1,
                commands: vec![entry("A")],
                ..Default::default()
            },
            CmdList {
                revision: 1,
                commands: vec![entry("a"), entry("a")],
                ..Default::default()
            },
            CmdList {
                revision: 1,
                commands: vec![CommandEntry {
                    targets: 0xf0,
                    ..entry("a")
                }],
                ..Default::default()
            },
            CmdList {
                revision: 1,
                commands: vec![CommandEntry {
                    summary: "a\nb".into(),
                    ..entry("a")
                }],
                ..Default::default()
            },
            CmdList {
                revision: 1,
                commands: vec![CommandEntry {
                    help: "a\r\nb".into(),
                    ..entry("a")
                }],
                ..Default::default()
            },
        ];
        for list in bad {
            assert!(list.encode(&mut out).is_err(), "{list:?}");
            assert_eq!(out, [9], "left as it was");
        }
    }

    #[test]
    fn revisions_ignore_trailing_bytes() {
        assert_eq!(decode_req(&[7, 0, 0, 0, 0xff]), Ok(7));
        assert_eq!(decode_changed(&[8, 0, 0, 0, 0xff, 0xff]), Ok(8));
        assert_eq!(decode_req(&[0, 0, 0]), Err(ExtError::Truncated));
        assert_eq!(
            decode_changed(&[0, 0, 0, 0]),
            Err(ExtError::Malformed("revision"))
        );
        assert_eq!(encode_changed(0), Err(ExtError::Malformed("revision")));
    }

    #[test]
    fn a_list_over_the_body_limit_is_oversize() {
        let help = "h".repeat(MAX_HELP);
        let list = CmdList {
            revision: 1,
            unchanged: false,
            commands: (0..200)
                .map(|i| CommandEntry {
                    help: help.clone(),
                    ..entry(&alloc::format!("c{i}"))
                })
                .collect(),
        };
        let mut out = Vec::new();
        assert_eq!(list.encode(&mut out), Err(ExtError::Oversize));
        assert!(out.is_empty());
    }

    #[test]
    fn every_prefix_decodes_or_fails_without_panicking() {
        let list = CmdList {
            revision: 3,
            unchanged: false,
            commands: vec![
                CommandEntry {
                    help: "Line one.\nLine two.".into(),
                    ..entry("next")
                },
                entry("find"),
            ],
        };
        let mut body = Vec::new();
        list.encode(&mut body).unwrap();
        for n in 0..body.len() {
            assert!(CmdList::decode(&body[..n]).is_err());
        }
        assert_eq!(CmdList::decode(&body).unwrap(), list);
    }
}
