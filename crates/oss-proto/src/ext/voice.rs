//! Voice Menu `DATA` payloads and phrase table (spec page `voice-menu`,
//! 0.2.0 draft).
//!
//! These bytes travel inside [`Message::Data`](super::Message::Data) on the
//! Voice Menu pack's `pack_idx`.
//!
//! - **Clips (0.1.0).** The client asks with [`VoiceMessage::PlayReq`]; the
//!   server, which alone judges the clip id and the rate, broadcasts
//!   [`VoiceMessage::Play`] to everyone in the arena holding the pack, or may
//!   answer the requester with [`VoiceMessage::Nack`].
//! - **Phrases (0.2.0).** The client asks with [`VoiceMessage::SayReq`] for a
//!   phrase of the pack's [`PhraseTable`]; the server sends the phrase's text
//!   as the player's own public or team chat, then [`VoiceMessage::Say`] to
//!   the recipients who hold the pack, so they play its clip.
//!
//! A server never relays a `PLAY` or `SAY` received from a client.
//!
//! ```
//! use oss_proto::ext::voice::VoiceMessage;
//!
//! let play = VoiceMessage::Play { clip_id: 2, pid: 0x0102 };
//! assert_eq!(play.encode().unwrap(), [0x02, 0x02, 0x02, 0x01]);
//! assert_eq!(VoiceMessage::decode(&[0x01, 0x02]).unwrap(), VoiceMessage::PlayReq { clip_id: 2 });
//! ```

use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt;

use super::{ExtError, Rd};

/// Voice message type bytes.
pub mod kind {
    /// Client asks for a clip.
    pub const PLAY_REQ: u8 = 0x01;
    /// Server tells clients to play a clip.
    pub const PLAY: u8 = 0x02;
    /// Server refuses a request.
    pub const NACK: u8 = 0x03;
    /// Client asks to say a phrase (0.2.0).
    pub const SAY_REQ: u8 = 0x04;
    /// Server tells pack holders a phrase was said (0.2.0).
    pub const SAY: u8 = 0x05;
}

/// `NACK` reason: the clip id is not one the server serves.
pub const NACK_INVALID_CLIP: u8 = 1;
/// `NACK` reason: requests are coming too fast.
pub const NACK_TOO_FAST: u8 = 2;
/// `NACK` reason: no such phrase or voice in the table (0.2.0).
pub const NACK_UNKNOWN_PHRASE: u8 = 3;
/// `NACK` reason: too many lines in a row; `seconds` says for how long (0.2.0).
pub const NACK_SILENCED: u8 = 4;
/// `NACK` reason: the player may not send that chat now (0.2.0).
pub const NACK_NOT_ALLOWED: u8 = 5;

/// The longest phrase code.
pub const MAX_CODE: usize = 8;

/// A phrase code: 1–8 letters `a`–`z`. `Copy`, so messages stay `Copy`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Code {
    len: u8,
    buf: [u8; MAX_CODE],
}

impl Code {
    /// The code, if `s` is 1–8 letters `a`–`z`.
    pub fn new(s: &str) -> Option<Self> {
        Self::from_bytes(s.as_bytes())
    }

    fn from_bytes(b: &[u8]) -> Option<Self> {
        if b.is_empty() || b.len() > MAX_CODE || !b.iter().all(u8::is_ascii_lowercase) {
            return None;
        }
        let mut buf = [0; MAX_CODE];
        buf[..b.len()].copy_from_slice(b);
        Some(Self {
            len: b.len() as u8,
            buf,
        })
    }

    /// The letters.
    pub fn as_str(&self) -> &str {
        // Only ASCII letters are ever stored.
        core::str::from_utf8(&self.buf[..usize::from(self.len)]).unwrap_or("")
    }
}

impl fmt::Debug for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}", self.as_str())
    }
}

impl fmt::Display for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Who hears a phrase.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// The whole arena, as public chat.
    Global,
    /// The speaker's frequency, as team chat.
    Team,
}

impl Scope {
    /// The wire value: 1 global, 2 team.
    pub fn to_u8(self) -> u8 {
        match self {
            Self::Global => 1,
            Self::Team => 2,
        }
    }

    /// The scope for a wire value.
    pub fn from_u8(v: u8) -> Option<Self> {
        match v {
            1 => Some(Self::Global),
            2 => Some(Self::Team),
            _ => None,
        }
    }

    /// The name in the phrase table and the vectors: `global` or `team`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Global => "global",
            Self::Team => "team",
        }
    }

    /// The scope for its name.
    pub fn from_name(s: &str) -> Option<Self> {
        match s {
            "global" => Some(Self::Global),
            "team" => Some(Self::Team),
            _ => None,
        }
    }
}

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
        /// One of the `NACK_*` reasons, or another non-zero value reported as
        /// is.
        reason: u8,
        /// For [`NACK_SILENCED`]: seconds until the player may speak again.
        /// Present when the payload has it (0.2.0).
        seconds: Option<u16>,
    },
    /// `SAY_REQ` (C2S, `0x04`).
    SayReq {
        /// A voice id of the phrase table, not 0.
        voice: u8,
        /// The phrase.
        code: Code,
    },
    /// `SAY` (S2C, `0x05`).
    Say {
        /// The player who spoke.
        pid: u16,
        /// Who heard the chat line.
        scope: Scope,
        /// The voice, not 0.
        voice: u8,
        /// The phrase.
        code: Code,
    },
}

fn code(r: &mut Rd<'_>) -> Result<Code, ExtError> {
    let len = usize::from(r.u8()?);
    if len == 0 || len > MAX_CODE {
        return Err(ExtError::Malformed("code length"));
    }
    Code::from_bytes(r.bytes(len)?).ok_or(ExtError::Malformed("code"))
}

fn put_code(out: &mut Vec<u8>, code: &Code) {
    out.push(code.len);
    out.extend_from_slice(code.as_str().as_bytes());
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
    /// (ignore it) and [`ExtError::Malformed`] (a zero clip id, reason or
    /// voice, a bad code or scope).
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
            kind::NACK => {
                let reason = nonzero(r.u8()?, "reason")?;
                Ok(Self::Nack {
                    reason,
                    seconds: r.u16().ok(),
                })
            }
            kind::SAY_REQ => {
                let voice = nonzero(r.u8()?, "voice")?;
                Ok(Self::SayReq {
                    voice,
                    code: code(&mut r)?,
                })
            }
            kind::SAY => {
                let pid = r.u16()?;
                let scope = Scope::from_u8(r.u8()?).ok_or(ExtError::Malformed("scope"))?;
                let voice = nonzero(r.u8()?, "voice")?;
                Ok(Self::Say {
                    pid,
                    scope,
                    voice,
                    code: code(&mut r)?,
                })
            }
            other => Err(ExtError::UnknownMsg(other)),
        }
    }

    /// Encodes the payload, refusing a zero clip id, reason or voice. A
    /// [`Code`] and [`Scope`] are valid by construction.
    pub fn encode(&self) -> Result<Vec<u8>, ExtError> {
        Ok(match *self {
            Self::PlayReq { clip_id } => {
                alloc::vec![kind::PLAY_REQ, nonzero(clip_id, "clip_id")?]
            }
            Self::Play { clip_id, pid } => {
                let [lo, hi] = pid.to_le_bytes();
                alloc::vec![kind::PLAY, nonzero(clip_id, "clip_id")?, lo, hi]
            }
            Self::Nack { reason, seconds } => {
                let mut out = alloc::vec![kind::NACK, nonzero(reason, "reason")?];
                if let Some(s) = seconds {
                    out.extend_from_slice(&s.to_le_bytes());
                }
                out
            }
            Self::SayReq { voice, code } => {
                let mut out = alloc::vec![kind::SAY_REQ, nonzero(voice, "voice")?];
                put_code(&mut out, &code);
                out
            }
            Self::Say {
                pid,
                scope,
                voice,
                code,
            } => {
                let [lo, hi] = pid.to_le_bytes();
                let mut out =
                    alloc::vec![kind::SAY, lo, hi, scope.to_u8(), nonzero(voice, "voice")?];
                put_code(&mut out, &code);
                out
            }
        })
    }
}

/// The largest phrase table file, in bytes.
pub const MAX_TABLE_BYTES: usize = 65_536;

/// Why a phrase table was refused (the spec's error names, [`PhraseError::code`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PhraseError {
    /// A record of an unknown kind, the wrong number of fields, an empty
    /// field, a bad voice id or scope, or a control character. The line
    /// number counts from 1.
    BadLine(usize),
    /// A code that is not 1–8 letters `a`–`z`.
    BadCode(usize),
    /// A voice id or a code used twice.
    Duplicate(usize),
    /// A code whose prefix is not a menu.
    NoMenu(String),
    /// A name, label, text or the file over its limit.
    TooLong(usize),
    /// No voice or no phrase.
    Empty,
}

impl PhraseError {
    /// The error's name in the spec and its conformance vectors.
    pub fn code(&self) -> &'static str {
        match self {
            Self::BadLine(_) => "bad_line",
            Self::BadCode(_) => "bad_code",
            Self::Duplicate(_) => "duplicate",
            Self::NoMenu(_) => "no_menu",
            Self::TooLong(_) => "too_long",
            Self::Empty => "empty",
        }
    }
}

impl fmt::Display for PhraseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadLine(n) => write!(f, "line {n}: not a voice, menu or say record"),
            Self::BadCode(n) => write!(f, "line {n}: a code is 1 to 8 letters a-z"),
            Self::Duplicate(n) => write!(f, "line {n}: this voice id or code is already used"),
            Self::NoMenu(c) => write!(f, "{c}: no menu leads to this code"),
            Self::TooLong(0) => write!(f, "the file is over {MAX_TABLE_BYTES} bytes"),
            Self::TooLong(n) => write!(f, "line {n}: a name, label or text is too long"),
            Self::Empty => f.write_str("the table needs at least one voice and one phrase"),
        }
    }
}

/// A voice the pack speaks in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Voice {
    /// 1–255.
    pub id: u8,
    /// Shown to the player.
    pub name: String,
}

/// A menu: the letters to it, and its label.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Menu {
    /// The letters typed to open it.
    pub code: Code,
    /// What the menu shows.
    pub label: String,
}

/// A phrase: what the menu shows, what the line says and who hears it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Phrase {
    /// The letters typed to say it.
    pub code: Code,
    /// Who hears it.
    pub scope: Scope,
    /// What the menu shows.
    pub label: String,
    /// The chat line, which may hold `{square}`.
    pub text: String,
}

/// A pack's phrase table (`assets/voice/phrases.txt`), each list in file
/// order.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PhraseTable {
    /// The voices.
    pub voices: Vec<Voice>,
    /// The menus.
    pub menus: Vec<Menu>,
    /// The phrases.
    pub phrases: Vec<Phrase>,
}

fn has_control(s: &str) -> bool {
    s.chars().any(|c| (c as u32) < 0x20 || c == '\u{7f}')
}

fn voice_id(s: &str) -> Option<u8> {
    if s.starts_with('0') || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse::<u8>().ok().filter(|&v| v != 0)
}

impl PhraseTable {
    /// Parses the file's bytes. Bytes that are not UTF-8 are a `bad_line`.
    pub fn parse_bytes(bytes: &[u8]) -> Result<Self, PhraseError> {
        if bytes.len() > MAX_TABLE_BYTES {
            return Err(PhraseError::TooLong(0));
        }
        match core::str::from_utf8(bytes) {
            Ok(text) => Self::parse(text),
            Err(e) => {
                let line = bytes[..e.valid_up_to()]
                    .iter()
                    .filter(|&&b| b == b'\n')
                    .count()
                    + 1;
                Err(PhraseError::BadLine(line))
            }
        }
    }

    /// Parses the file's text, by the spec's rules.
    pub fn parse(text: &str) -> Result<Self, PhraseError> {
        if text.len() > MAX_TABLE_BYTES {
            return Err(PhraseError::TooLong(0));
        }
        let mut t = Self::default();
        let mut order: Vec<Code> = Vec::new();
        for (i, raw) in text.split('\n').enumerate() {
            let n = i + 1;
            let line = raw.strip_suffix('\r').unwrap_or(raw);
            if line.starts_with('#') || line.chars().all(|c| c == ' ') {
                continue;
            }
            let f: Vec<&str> = line.split('\t').collect();
            let want = match f[0] {
                "voice" | "menu" => 3,
                "say" => 5,
                _ => return Err(PhraseError::BadLine(n)),
            };
            if f.len() != want || f.iter().any(|x| x.is_empty() || has_control(x)) {
                return Err(PhraseError::BadLine(n));
            }
            let chars = |s: &str| s.chars().count();
            match f[0] {
                "voice" => {
                    let id = voice_id(f[1]).ok_or(PhraseError::BadLine(n))?;
                    if chars(f[2]) > 24 {
                        return Err(PhraseError::TooLong(n));
                    }
                    if t.voices.iter().any(|v| v.id == id) {
                        return Err(PhraseError::Duplicate(n));
                    }
                    t.voices.push(Voice {
                        id,
                        name: f[2].to_string(),
                    });
                }
                kind => {
                    let code = Code::new(f[1]).ok_or(PhraseError::BadCode(n))?;
                    let label = if kind == "menu" { f[2] } else { f[3] };
                    if kind == "say" {
                        Scope::from_name(f[2]).ok_or(PhraseError::BadLine(n))?;
                    }
                    if chars(label) > 40 || (kind == "say" && f[4].len() > 200) {
                        return Err(PhraseError::TooLong(n));
                    }
                    if order.contains(&code) {
                        return Err(PhraseError::Duplicate(n));
                    }
                    order.push(code);
                    if kind == "menu" {
                        t.menus.push(Menu {
                            code,
                            label: label.to_string(),
                        });
                    } else {
                        t.phrases.push(Phrase {
                            code,
                            scope: Scope::from_name(f[2]).unwrap_or(Scope::Global),
                            label: label.to_string(),
                            text: f[4].to_string(),
                        });
                    }
                }
            }
        }
        for code in &order {
            let s = code.as_str();
            let parent = &s[..s.len() - 1];
            if !parent.is_empty() && !t.menus.iter().any(|m| m.code.as_str() == parent) {
                return Err(PhraseError::NoMenu(s.to_string()));
            }
        }
        if t.voices.is_empty() || t.phrases.is_empty() {
            return Err(PhraseError::Empty);
        }
        Ok(t)
    }

    /// The phrase with this code.
    pub fn phrase(&self, code: &Code) -> Option<&Phrase> {
        self.phrases.iter().find(|p| p.code == *code)
    }

    /// The voice with this id.
    pub fn voice(&self, id: u8) -> Option<&Voice> {
        self.voices.iter().find(|v| v.id == id)
    }
}

/// The map square of a point in map pixels, as the radar names it: a column
/// `A`–`T` and a row `1`–`20` (`G7`). Points off the map clamp to its edge.
pub fn square(x: i32, y: i32) -> String {
    let cell = |v: i32| (v.clamp(0, 16_383) * 20 / 16_384) as u8;
    let mut s = String::new();
    s.push(char::from(b'A' + cell(x)));
    s.push_str(&(u32::from(cell(y)) + 1).to_string());
    s
}

/// `text` with each `{square}` replaced by the square of (`x`, `y`).
pub fn fill_square(text: &str, x: i32, y: i32) -> String {
    if text.contains("{square}") {
        text.replace("{square}", &square(x, y))
    } else {
        text.to_string()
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
                seconds: None,
            },
            VoiceMessage::Nack {
                reason: NACK_SILENCED,
                seconds: Some(9),
            },
            VoiceMessage::SayReq {
                voice: 1,
                code: Code::new("gca").unwrap(),
            },
            VoiceMessage::Say {
                pid: 3,
                scope: Scope::Team,
                voice: 2,
                code: Code::new("db").unwrap(),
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

    #[test]
    fn a_table_finds_its_phrases_and_fills_the_square() {
        let t = PhraseTable::parse(
            "voice\t1\tStandard\nmenu\tt\tTarget\nsay\tta\tteam\tTarget\tTarget at {square}!\n",
        )
        .unwrap();
        let p = t.phrase(&Code::new("ta").unwrap()).unwrap();
        assert_eq!(p.scope, Scope::Team);
        assert_eq!(fill_square(&p.text, 5000, 2500), "Target at G4!");
        assert!(t.voice(1).is_some() && t.voice(2).is_none());
        assert_eq!(
            PhraseTable::parse_bytes(b"voice\t1\tA\n\xff"),
            Err(PhraseError::BadLine(2))
        );
    }
}
