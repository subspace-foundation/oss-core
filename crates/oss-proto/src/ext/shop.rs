//! Shop `DATA` payloads and request rules (spec page `shop`, 0.3.0 draft).
//!
//! These bytes travel inside [`Message::Data`](super::Message::Data) on the
//! shop pack's `pack_idx`. The server owns the catalogue, each player's money
//! and per-hull inventory; a client only asks ([`ShopMessage::CatalogReq`],
//! [`ShopMessage::Buy`], [`ShopMessage::Sell`], [`ShopMessage::Use`]) and
//! shows what the server sends back ([`ShopMessage::Catalog`],
//! [`ShopMessage::Inventory`], [`ShopMessage::Result`],
//! [`ShopMessage::Cooldown`], and since 0.2.0 [`ShopMessage::Reward`] and the
//! player's exp in [`Inventory::exp`]). Since 0.3.0 a catalogue item may carry
//! the zone's stable key for it ([`Item::key`]), so a pack picks its picture
//! by key.
//!
//! [`handle`] is the page's request rules as a pure function: the checks a
//! server makes, in the page's order, and the messages it sends after each
//! request. A server applies the returned player state and sends the returned
//! messages, so every server refuses the same requests for the same reasons.
//!
//! ```
//! use oss_proto::ext::shop::ShopMessage;
//!
//! let buy = ShopMessage::Buy { req: 5, item_id: 3, count: 1 };
//! assert_eq!(buy.encode().unwrap(), [0x02, 0x05, 0x00, 0x03, 0x00, 0x01, 0x00]);
//! assert_eq!(ShopMessage::decode(&[0x02, 0x05, 0x00, 0x03, 0x00, 0x01, 0x00]).unwrap(), buy);
//! ```

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use super::{ExtError, Rd};

/// Shop message type bytes.
pub mod kind {
    /// C2S: ask for the catalogue.
    pub const CATALOG_REQ: u8 = 0x01;
    /// C2S: buy an item.
    pub const BUY: u8 = 0x02;
    /// C2S: sell an item.
    pub const SELL: u8 = 0x03;
    /// C2S: use an ability.
    pub const USE: u8 = 0x04;
    /// S2C: the catalogue.
    pub const CATALOG: u8 = 0x11;
    /// S2C: money and the current hull's items.
    pub const INVENTORY: u8 = 0x12;
    /// S2C: the answer to a request.
    pub const RESULT: u8 = 0x13;
    /// S2C: an item's cooldown.
    pub const COOLDOWN: u8 = 0x14;
    /// S2C: why money or exp changed (since 0.2.0).
    pub const REWARD: u8 = 0x15;
}

/// `REWARD` reason values (since 0.2.0). Other values are kept as they come
/// and shown as [`OTHER`](reason::OTHER).
pub mod reason {
    /// None of the below, or not given.
    pub const OTHER: u8 = 0;
    /// The player killed a ship.
    pub const KILL: u8 = 1;
    /// Time spent playing.
    pub const PLAY_TIME: u8 = 2;
    /// A game objective: a flag game, a goal, a round won.
    pub const OBJECTIVE: u8 = 3;
    /// Staff changed the money or exp by hand.
    pub const STAFF: u8 = 4;
}

/// The longest `REWARD` text, in bytes.
pub const MAX_REWARD_TEXT: usize = 64;

/// `RESULT` status values.
pub mod status {
    /// Done.
    pub const OK: u8 = 0;
    /// No such item in the catalogue.
    pub const UNKNOWN_ITEM: u8 = 1;
    /// Buy price (or sell price) is 0.
    pub const NOT_FOR_SALE: u8 = 2;
    /// The current ship may not own it, or the player is spectating.
    pub const WRONG_SHIP: u8 = 3;
    /// Buying or selling is not allowed where the player is.
    pub const NOT_HERE: u8 = 4;
    /// The hull would hold more than `max_count`.
    pub const MAX_COUNT: u8 = 5;
    /// Not enough money.
    pub const NO_MONEY: u8 = 6;
    /// The hull holds fewer than asked to sell, or none to use.
    pub const NOT_OWNED: u8 = 7;
    /// The item is not usable.
    pub const NOT_USABLE: u8 = 8;
    /// The item is still cooling down.
    pub const COOLDOWN: u8 = 9;
    /// Too many requests.
    pub const BUSY: u8 = 10;
    /// Refused for another reason, given in the message.
    pub const REFUSED: u8 = 11;
    /// The status's name in the spec, or `"refused"` for a value it does not
    /// define (which a receiver treats as `refused`).
    pub fn name(s: u8) -> &'static str {
        match s {
            OK => "ok",
            UNKNOWN_ITEM => "unknown_item",
            NOT_FOR_SALE => "not_for_sale",
            WRONG_SHIP => "wrong_ship",
            NOT_HERE => "not_here",
            MAX_COUNT => "max_count",
            NO_MONEY => "no_money",
            NOT_OWNED => "not_owned",
            NOT_USABLE => "not_usable",
            COOLDOWN => "cooldown",
            BUSY => "busy",
            _ => "refused",
        }
    }
}

/// The spectator "ship".
pub const SPECTATOR: u8 = 8;
/// Most items a `CATALOG` may list.
pub const MAX_ITEMS: u16 = 4096;
/// Most props an item may list.
pub const MAX_PROPS: u8 = 32;
/// Largest `CATALOG` payload (256 KiB).
pub const MAX_CATALOG_BYTES: usize = 256 * 1024;

/// What a `RESULT` answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// `BUY`.
    Buy,
    /// `SELL`.
    Sell,
    /// `USE`.
    Use,
}

impl Action {
    /// The wire value: 1 buy, 2 sell, 3 use.
    pub fn to_u8(self) -> u8 {
        match self {
            Self::Buy => 1,
            Self::Sell => 2,
            Self::Use => 3,
        }
    }

    /// The action for a wire value.
    pub fn from_u8(v: u8) -> Option<Self> {
        match v {
            1 => Some(Self::Buy),
            2 => Some(Self::Sell),
            3 => Some(Self::Use),
            _ => None,
        }
    }

    /// The name in the vectors: `buy`, `sell` or `use`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Buy => "buy",
            Self::Sell => "sell",
            Self::Use => "use",
        }
    }
}

/// A catalogue category.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Category {
    /// 1–255.
    pub category_id: u8,
    /// 1–32 bytes.
    pub name: String,
}

/// One line of an item's description for the shop window: a ship setting
/// name in lower case and how much the item changes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prop {
    /// 1–24 bytes of printable ASCII without spaces.
    pub key: String,
    /// The change.
    pub delta: i32,
}

/// A catalogue item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// 1–65535.
    pub item_id: u16,
    /// One of the catalogue's categories.
    pub category_id: u8,
    /// 1–32 bytes.
    pub name: String,
    /// 0–255 bytes.
    pub description: String,
    /// 0 means not for sale.
    pub buy_price: u32,
    /// What the server pays back for one; 0 means it cannot be sold.
    pub sell_price: u32,
    /// Bit `n` set: ship `n` may own it. Not 0.
    pub ships: u8,
    /// Most a hull may hold, 1–65535.
    pub max_count: u16,
    /// An ability (see `USE`).
    pub usable: bool,
    /// One is used up per use; only with `usable`.
    pub consumed: bool,
    /// Ticks between uses; 0 for none.
    pub cooldown: u32,
    /// At most [`MAX_PROPS`].
    pub props: Vec<Prop>,
    /// Since 0.3.0: the zone's stable name for the item, 1–32 of `a`–`z`,
    /// `0`–`9`, `_` and `-`, no two items alike; `None` for none. Sent in
    /// the keys block after the items, which a 0.2 pack ignores.
    pub key: Option<String>,
}

impl Item {
    /// True if ship `ship` (0–7) may own it. Never true for the spectator.
    pub fn fits(&self, ship: u8) -> bool {
        ship < SPECTATOR && self.ships & (1 << ship) != 0
    }
}

/// The catalogue.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Catalog {
    /// Changes whenever the catalogue changes.
    pub catalog_id: u32,
    /// The categories, in wire order.
    pub categories: Vec<Category>,
    /// The items, in wire order.
    pub items: Vec<Item>,
}

impl Catalog {
    /// The item with this id.
    pub fn item(&self, item_id: u16) -> Option<&Item> {
        self.items.iter().find(|i| i.item_id == item_id)
    }

    /// Checks the catalogue against the page's rules: what decoding it
    /// would refuse, as [`ExtError::Malformed`].
    pub fn check(&self) -> Result<(), ExtError> {
        if self.categories.len() > 255 {
            return Err(ExtError::Malformed("category_count"));
        }
        if self.items.len() > usize::from(MAX_ITEMS) {
            return Err(ExtError::Malformed("item_count"));
        }
        let mut seen = [false; 256];
        for c in &self.categories {
            if c.category_id == 0 || seen[usize::from(c.category_id)] {
                return Err(ExtError::Malformed("category_id"));
            }
            seen[usize::from(c.category_id)] = true;
            check_len(&c.name, 1, 32, "category name")?;
        }
        for (n, i) in self.items.iter().enumerate() {
            if i.item_id == 0 || self.items[..n].iter().any(|o| o.item_id == i.item_id) {
                return Err(ExtError::Malformed("item_id"));
            }
            if !seen[usize::from(i.category_id)] {
                return Err(ExtError::Malformed("category_id"));
            }
            check_len(&i.name, 1, 32, "name")?;
            check_len(&i.description, 0, 255, "description")?;
            if i.ships == 0 {
                return Err(ExtError::Malformed("ships"));
            }
            if i.max_count == 0 {
                return Err(ExtError::Malformed("max_count"));
            }
            if i.consumed && !i.usable {
                return Err(ExtError::Malformed("item_flags"));
            }
            if i.props.len() > usize::from(MAX_PROPS) {
                return Err(ExtError::Malformed("prop_count"));
            }
            for p in &i.props {
                check_key(p.key.as_bytes())?;
            }
            if let Some(k) = &i.key {
                check_item_key(k.as_bytes())?;
                if self.items[..n].iter().any(|o| o.key.as_ref() == Some(k)) {
                    return Err(ExtError::Malformed("key"));
                }
            }
        }
        Ok(())
    }
}

/// An inventory entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stack {
    /// 1–65535.
    pub item_id: u16,
    /// 1–65535.
    pub count: u16,
}

/// Money and the current hull's items.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inventory {
    /// The player's money.
    pub money: u32,
    /// 0–7, or 8 when spectating.
    pub ship: u8,
    /// Ascending `item_id`; empty for the spectator.
    pub items: Vec<Stack>,
    /// The player's experience, after the items (since 0.2.0); `None` when
    /// the payload ends after the items.
    pub exp: Option<u32>,
}

/// A `REWARD` (since 0.2.0): why the player's money or exp just changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reward {
    /// The change made to the money, after any limit; may be negative.
    pub money_delta: i32,
    /// The change made to the exp, after any limit; may be negative.
    pub exp_delta: i32,
    /// See [`reason`].
    pub reason: u8,
    /// 0–[`MAX_REWARD_TEXT`] bytes, optional detail for the player.
    pub text: String,
}

fn check_reward(rw: &Reward) -> Result<(), ExtError> {
    if rw.money_delta == 0 && rw.exp_delta == 0 {
        return Err(ExtError::Malformed("reward of nothing"));
    }
    check_len(&rw.text, 0, MAX_REWARD_TEXT, "text")
}

/// A `RESULT`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShopResult {
    /// From the request.
    pub req: u16,
    /// What it answers.
    pub action: Action,
    /// See [`status`].
    pub status: u8,
    /// From the request.
    pub item_id: u16,
    /// 0–255 bytes, shown to the player.
    pub message: String,
}

/// A shop `DATA` payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShopMessage {
    /// C2S: ask for the catalogue.
    CatalogReq,
    /// C2S: buy `count` of an item.
    Buy {
        /// Returned in `RESULT`.
        req: u16,
        /// Not 0.
        item_id: u16,
        /// Not 0.
        count: u16,
    },
    /// C2S: sell `count` of an item.
    Sell {
        /// Returned in `RESULT`.
        req: u16,
        /// Not 0.
        item_id: u16,
        /// Not 0.
        count: u16,
    },
    /// C2S: use an ability.
    Use {
        /// Returned in `RESULT`.
        req: u16,
        /// Not 0.
        item_id: u16,
    },
    /// S2C: the catalogue.
    Catalog(Catalog),
    /// S2C: money and the current hull's items.
    Inventory(Inventory),
    /// S2C: the answer to a request.
    Result(ShopResult),
    /// S2C: ticks until an item can be used again.
    Cooldown {
        /// Not 0.
        item_id: u16,
        /// 0 means ready.
        remaining: u32,
    },
    /// S2C: why money or exp changed (since 0.2.0).
    Reward(Reward),
}

fn nonzero16(v: u16, field: &'static str) -> Result<u16, ExtError> {
    if v == 0 {
        Err(ExtError::Malformed(field))
    } else {
        Ok(v)
    }
}

fn check_len(s: &str, min: usize, max: usize, field: &'static str) -> Result<(), ExtError> {
    if (min..=max).contains(&s.len()) {
        Ok(())
    } else {
        Err(ExtError::Malformed(field))
    }
}

fn check_key(k: &[u8]) -> Result<(), ExtError> {
    if k.is_empty() || k.len() > 24 || !k.iter().all(|b| (0x21..=0x7E).contains(b)) {
        return Err(ExtError::Malformed("prop key"));
    }
    Ok(())
}

/// An item key (shop 0.3.0): 1–32 of `a`–`z`, `0`–`9`, `_` and `-`.
fn check_item_key(k: &[u8]) -> Result<(), ExtError> {
    let ok = |b: &u8| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'_' || *b == b'-';
    if k.is_empty() || k.len() > 32 || !k.iter().all(ok) {
        return Err(ExtError::Malformed("key"));
    }
    Ok(())
}

fn str8(r: &mut Rd<'_>, min: usize, max: usize, field: &'static str) -> Result<String, ExtError> {
    let n = usize::from(r.u8()?);
    let b = r.bytes(n)?;
    let s = core::str::from_utf8(b).map_err(|_| ExtError::Malformed("utf-8"))?;
    check_len(s, min, max, field)?;
    Ok(s.to_string())
}

fn put_str8(out: &mut Vec<u8>, s: &str) {
    // Lengths were checked before encoding; a u8 holds them.
    out.push(s.len() as u8);
    out.extend_from_slice(s.as_bytes());
}

fn check_inventory(inv: &Inventory) -> Result<(), ExtError> {
    if inv.ship > SPECTATOR {
        return Err(ExtError::Malformed("ship"));
    }
    if inv.ship == SPECTATOR && !inv.items.is_empty() {
        return Err(ExtError::Malformed("item_count"));
    }
    if inv.items.len() > usize::from(u16::MAX) {
        return Err(ExtError::Malformed("item_count"));
    }
    let mut last = 0u16;
    for s in &inv.items {
        if s.item_id == 0 || s.item_id <= last {
            return Err(ExtError::Malformed("item order"));
        }
        if s.count == 0 {
            return Err(ExtError::Malformed("count"));
        }
        last = s.item_id;
    }
    Ok(())
}

fn decode_catalog(r: &mut Rd<'_>) -> Result<Catalog, ExtError> {
    let catalog_id = r.u32()?;
    let category_count = r.u8()?;
    let mut categories: Vec<Category> = Vec::new();
    for _ in 0..category_count {
        let category_id = r.u8()?;
        if category_id == 0 || categories.iter().any(|c| c.category_id == category_id) {
            return Err(ExtError::Malformed("category_id"));
        }
        let name = str8(r, 1, 32, "category name")?;
        categories.push(Category { category_id, name });
    }
    let item_count = r.u16()?;
    if item_count > MAX_ITEMS {
        return Err(ExtError::Malformed("item_count"));
    }
    let mut items: Vec<Item> = Vec::new();
    for _ in 0..item_count {
        let item_id = nonzero16(r.u16()?, "item_id")?;
        if items.iter().any(|i| i.item_id == item_id) {
            return Err(ExtError::Malformed("item_id"));
        }
        let category_id = r.u8()?;
        if !categories.iter().any(|c| c.category_id == category_id) {
            return Err(ExtError::Malformed("category_id"));
        }
        let name = str8(r, 1, 32, "name")?;
        let description = str8(r, 0, 255, "description")?;
        let buy_price = r.u32()?;
        let sell_price = r.u32()?;
        let ships = r.u8()?;
        if ships == 0 {
            return Err(ExtError::Malformed("ships"));
        }
        let max_count = nonzero16(r.u16()?, "max_count")?;
        let flags = r.u8()?;
        let (usable, consumed) = (flags & 0x01 != 0, flags & 0x02 != 0);
        if consumed && !usable {
            return Err(ExtError::Malformed("item_flags"));
        }
        let cooldown = r.u32()?;
        let prop_count = r.u8()?;
        if prop_count > MAX_PROPS {
            return Err(ExtError::Malformed("prop_count"));
        }
        let mut props = Vec::new();
        for _ in 0..prop_count {
            let n = usize::from(r.u8()?);
            let key = r.bytes(n)?;
            check_key(key)?;
            let d = r.u32()?;
            props.push(Prop {
                // Printable ASCII, checked above.
                key: String::from_utf8_lossy(key).into_owned(),
                delta: d as i32,
            });
        }
        items.push(Item {
            item_id,
            category_id,
            name,
            description,
            buy_price,
            sell_price,
            ships,
            max_count,
            usable,
            consumed,
            cooldown,
            props,
            key: None,
        });
    }
    // Since 0.3.0: when bytes follow the items, one key per item, in item
    // order; empty for none. Bytes after the keys are ignored.
    if r.remaining() > 0 && !items.is_empty() {
        for n in 0..items.len() {
            let len = usize::from(r.u8()?);
            let k = r.bytes(len)?;
            if k.is_empty() {
                continue;
            }
            check_item_key(k)?;
            // Checked above: ASCII.
            let k = String::from_utf8_lossy(k).into_owned();
            if items[..n].iter().any(|o| o.key.as_ref() == Some(&k)) {
                return Err(ExtError::Malformed("key"));
            }
            items[n].key = Some(k);
        }
    }
    Ok(Catalog {
        catalog_id,
        categories,
        items,
    })
}

fn encode_catalog(c: &Catalog) -> Result<Vec<u8>, ExtError> {
    c.check()?;
    let mut out = alloc::vec![kind::CATALOG];
    out.extend_from_slice(&c.catalog_id.to_le_bytes());
    out.push(c.categories.len() as u8);
    for cat in &c.categories {
        out.push(cat.category_id);
        put_str8(&mut out, &cat.name);
    }
    out.extend_from_slice(&(c.items.len() as u16).to_le_bytes());
    for i in &c.items {
        out.extend_from_slice(&i.item_id.to_le_bytes());
        out.push(i.category_id);
        put_str8(&mut out, &i.name);
        put_str8(&mut out, &i.description);
        out.extend_from_slice(&i.buy_price.to_le_bytes());
        out.extend_from_slice(&i.sell_price.to_le_bytes());
        out.push(i.ships);
        out.extend_from_slice(&i.max_count.to_le_bytes());
        out.push(u8::from(i.usable) | (u8::from(i.consumed) << 1));
        out.extend_from_slice(&i.cooldown.to_le_bytes());
        out.push(i.props.len() as u8);
        for p in &i.props {
            put_str8(&mut out, &p.key);
            out.extend_from_slice(&p.delta.to_le_bytes());
        }
    }
    // Since 0.3.0: the keys block, only when some item has a key.
    if c.items.iter().any(|i| i.key.is_some()) {
        for i in &c.items {
            put_str8(&mut out, i.key.as_deref().unwrap_or(""));
        }
    }
    if out.len() > MAX_CATALOG_BYTES {
        return Err(ExtError::Oversize);
    }
    Ok(out)
}

impl ShopMessage {
    /// Decodes a `DATA` payload. Bytes after a message's last field are
    /// ignored. Errors are [`ExtError::Truncated`], [`ExtError::UnknownMsg`]
    /// (ignore it) and [`ExtError::Malformed`].
    pub fn decode(payload: &[u8]) -> Result<Self, ExtError> {
        let mut r = Rd::new(payload);
        match r.u8()? {
            kind::CATALOG_REQ => Ok(Self::CatalogReq),
            t @ (kind::BUY | kind::SELL) => {
                let req = r.u16()?;
                let item_id = nonzero16(r.u16()?, "item_id")?;
                let count = nonzero16(r.u16()?, "count")?;
                Ok(if t == kind::BUY {
                    Self::Buy {
                        req,
                        item_id,
                        count,
                    }
                } else {
                    Self::Sell {
                        req,
                        item_id,
                        count,
                    }
                })
            }
            kind::USE => {
                let req = r.u16()?;
                Ok(Self::Use {
                    req,
                    item_id: nonzero16(r.u16()?, "item_id")?,
                })
            }
            kind::CATALOG => Ok(Self::Catalog(decode_catalog(&mut r)?)),
            kind::INVENTORY => {
                let money = r.u32()?;
                let ship = r.u8()?;
                if ship > SPECTATOR {
                    return Err(ExtError::Malformed("ship"));
                }
                let n = r.u16()?;
                // The entries must all be present before any is checked.
                let body = r.bytes(usize::from(n) * 4)?;
                let items = body
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|c| Stack {
                        item_id: u16::from_le_bytes([c[0], c[1]]),
                        count: u16::from_le_bytes([c[2], c[3]]),
                    })
                    .collect();
                let mut inv = Inventory {
                    money,
                    ship,
                    items,
                    exp: None,
                };
                // The items come before `exp` on the wire, so they are checked
                // first: the first failure in wire order is the one reported.
                check_inventory(&inv)?;
                if r.remaining() > 0 {
                    inv.exp = Some(r.u32()?);
                }
                Ok(Self::Inventory(inv))
            }
            kind::RESULT => {
                let req = r.u16()?;
                let action = Action::from_u8(r.u8()?).ok_or(ExtError::Malformed("action"))?;
                let status = r.u8()?;
                let item_id = r.u16()?;
                let message = str8(&mut r, 0, 255, "message")?;
                Ok(Self::Result(ShopResult {
                    req,
                    action,
                    status,
                    item_id,
                    message,
                }))
            }
            kind::COOLDOWN => {
                let item_id = nonzero16(r.u16()?, "item_id")?;
                Ok(Self::Cooldown {
                    item_id,
                    remaining: r.u32()?,
                })
            }
            kind::REWARD => {
                let money_delta = r.u32()? as i32;
                let exp_delta = r.u32()? as i32;
                let reason = r.u8()?;
                let text = str8(&mut r, 0, MAX_REWARD_TEXT, "text")?;
                let rw = Reward {
                    money_delta,
                    exp_delta,
                    reason,
                    text,
                };
                check_reward(&rw)?;
                Ok(Self::Reward(rw))
            }
            other => Err(ExtError::UnknownMsg(other)),
        }
    }

    /// Encodes the payload, refusing what [`decode`](Self::decode) would
    /// refuse, and a `CATALOG` over [`MAX_CATALOG_BYTES`]
    /// ([`ExtError::Oversize`]).
    pub fn encode(&self) -> Result<Vec<u8>, ExtError> {
        Ok(match self {
            Self::CatalogReq => alloc::vec![kind::CATALOG_REQ],
            Self::Buy {
                req,
                item_id,
                count,
            }
            | Self::Sell {
                req,
                item_id,
                count,
            } => {
                let t = if matches!(self, Self::Buy { .. }) {
                    kind::BUY
                } else {
                    kind::SELL
                };
                let mut out = alloc::vec![t];
                out.extend_from_slice(&req.to_le_bytes());
                out.extend_from_slice(&nonzero16(*item_id, "item_id")?.to_le_bytes());
                out.extend_from_slice(&nonzero16(*count, "count")?.to_le_bytes());
                out
            }
            Self::Use { req, item_id } => {
                let mut out = alloc::vec![kind::USE];
                out.extend_from_slice(&req.to_le_bytes());
                out.extend_from_slice(&nonzero16(*item_id, "item_id")?.to_le_bytes());
                out
            }
            Self::Catalog(c) => encode_catalog(c)?,
            Self::Inventory(inv) => {
                check_inventory(inv)?;
                let mut out = alloc::vec![kind::INVENTORY];
                out.extend_from_slice(&inv.money.to_le_bytes());
                out.push(inv.ship);
                out.extend_from_slice(&(inv.items.len() as u16).to_le_bytes());
                for s in &inv.items {
                    out.extend_from_slice(&s.item_id.to_le_bytes());
                    out.extend_from_slice(&s.count.to_le_bytes());
                }
                if let Some(exp) = inv.exp {
                    out.extend_from_slice(&exp.to_le_bytes());
                }
                out
            }
            Self::Reward(rw) => {
                check_reward(rw)?;
                let mut out = alloc::vec![kind::REWARD];
                out.extend_from_slice(&rw.money_delta.to_le_bytes());
                out.extend_from_slice(&rw.exp_delta.to_le_bytes());
                out.push(rw.reason);
                put_str8(&mut out, &rw.text);
                out
            }
            Self::Result(res) => {
                check_len(&res.message, 0, 255, "message")?;
                let mut out = alloc::vec![kind::RESULT];
                out.extend_from_slice(&res.req.to_le_bytes());
                out.push(res.action.to_u8());
                out.push(res.status);
                out.extend_from_slice(&res.item_id.to_le_bytes());
                put_str8(&mut out, &res.message);
                out
            }
            Self::Cooldown { item_id, remaining } => {
                let mut out = alloc::vec![kind::COOLDOWN];
                out.extend_from_slice(&nonzero16(*item_id, "item_id")?.to_le_bytes());
                out.extend_from_slice(&remaining.to_le_bytes());
                out
            }
        })
    }

    /// True for the messages a client may send (`CATALOG_REQ`, `BUY`,
    /// `SELL`, `USE`). A server drops anything else from a client.
    pub fn is_c2s(&self) -> bool {
        matches!(
            self,
            Self::CatalogReq | Self::Buy { .. } | Self::Sell { .. } | Self::Use { .. }
        )
    }
}

// ---- request rules ----

/// When an item can next be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ready {
    /// The item.
    pub item_id: u16,
    /// Absolute ticks.
    pub ready_at: u64,
}

/// What the request rules need to know about a player.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShopPlayer {
    /// Money.
    pub money: u32,
    /// 0–7, or 8 when spectating.
    pub ship: u8,
    /// The current hull's items, ascending `item_id`, no zero counts.
    pub items: Vec<Stack>,
    /// Cooldowns per item (they carry over ship changes).
    pub cooldowns: Vec<Ready>,
    /// The player's exp, if the server keeps it (since 0.2.0). The rules
    /// never change it; every `INVENTORY` they send carries it.
    pub exp: Option<u32>,
}

impl ShopPlayer {
    /// How many of `item_id` the current hull holds.
    pub fn count(&self, item_id: u16) -> u16 {
        self.items
            .iter()
            .find(|s| s.item_id == item_id)
            .map_or(0, |s| s.count)
    }

    fn set_count(&mut self, item_id: u16, count: u16) {
        match self.items.binary_search_by_key(&item_id, |s| s.item_id) {
            Ok(i) if count == 0 => {
                self.items.remove(i);
            }
            Ok(i) => self.items[i].count = count,
            Err(_) if count == 0 => {}
            Err(i) => self.items.insert(i, Stack { item_id, count }),
        }
    }

    fn inventory(&self) -> ShopMessage {
        ShopMessage::Inventory(Inventory {
            money: self.money,
            ship: self.ship,
            items: if self.ship == SPECTATOR {
                Vec::new()
            } else {
                self.items.clone()
            },
            exp: self.exp,
        })
    }
}

/// A request the rules judge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Request {
    /// `BUY`.
    Buy {
        /// From the request.
        req: u16,
        /// The item.
        item_id: u16,
        /// How many.
        count: u16,
    },
    /// `SELL`.
    Sell {
        /// From the request.
        req: u16,
        /// The item.
        item_id: u16,
        /// How many.
        count: u16,
    },
    /// `USE`.
    Use {
        /// From the request.
        req: u16,
        /// The item.
        item_id: u16,
    },
}

impl Request {
    /// The request in a client message, if it is one.
    pub fn from_message(m: &ShopMessage) -> Option<Self> {
        match *m {
            ShopMessage::Buy {
                req,
                item_id,
                count,
            } => Some(Self::Buy {
                req,
                item_id,
                count,
            }),
            ShopMessage::Sell {
                req,
                item_id,
                count,
            } => Some(Self::Sell {
                req,
                item_id,
                count,
            }),
            ShopMessage::Use { req, item_id } => Some(Self::Use { req, item_id }),
            _ => None,
        }
    }

    /// `(req, action, item_id)`.
    pub fn parts(&self) -> (u16, Action, u16) {
        match *self {
            Self::Buy { req, item_id, .. } => (req, Action::Buy, item_id),
            Self::Sell { req, item_id, .. } => (req, Action::Sell, item_id),
            Self::Use { req, item_id } => (req, Action::Use, item_id),
        }
    }

    /// A `RESULT` for this request with `status` and an empty message.
    pub fn result(&self, status: u8) -> ShopMessage {
        let (req, action, item_id) = self.parts();
        ShopMessage::Result(ShopResult {
            req,
            action,
            status,
            item_id,
            message: String::new(),
        })
    }
}

/// What [`handle`] decided.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    /// The `RESULT` status.
    pub status: u8,
    /// The player afterwards; cooldowns only those still running, ascending.
    pub player: ShopPlayer,
    /// The messages to send, in order. `RESULT` comes first, with an empty
    /// message for the server to fill in.
    pub send: Vec<ShopMessage>,
}

fn status_for(
    catalog: &Catalog,
    p: &ShopPlayer,
    allowed_here: bool,
    now: u64,
    request: &Request,
) -> u8 {
    let (_, _, item_id) = request.parts();
    let Some(item) = catalog.item(item_id) else {
        return status::UNKNOWN_ITEM;
    };
    match *request {
        Request::Buy { count, .. } => {
            if item.buy_price == 0 {
                status::NOT_FOR_SALE
            } else if !item.fits(p.ship) {
                status::WRONG_SHIP
            } else if !allowed_here {
                status::NOT_HERE
            } else if u32::from(p.count(item_id)) + u32::from(count) > u32::from(item.max_count) {
                status::MAX_COUNT
            } else if u64::from(item.buy_price) * u64::from(count) > u64::from(p.money) {
                status::NO_MONEY
            } else {
                status::OK
            }
        }
        Request::Sell { count, .. } => {
            if item.sell_price == 0 {
                status::NOT_FOR_SALE
            } else if p.ship >= SPECTATOR {
                status::WRONG_SHIP
            } else if !allowed_here {
                status::NOT_HERE
            } else if p.count(item_id) < count {
                status::NOT_OWNED
            } else {
                status::OK
            }
        }
        Request::Use { .. } => {
            if !item.usable {
                status::NOT_USABLE
            } else if p.ship >= SPECTATOR {
                status::WRONG_SHIP
            } else if p.count(item_id) == 0 {
                status::NOT_OWNED
            } else if p
                .cooldowns
                .iter()
                .any(|c| c.item_id == item_id && c.ready_at > now)
            {
                status::COOLDOWN
            } else {
                status::OK
            }
        }
    }
}

/// The page's request rules. Checks `request` against `catalog` and `player`
/// in the page's order and stops at the first failure, answering with
/// `RESULT` alone. On success it applies the request and lists `RESULT`
/// then `INVENTORY` (and `COOLDOWN` after a use with a cooldown).
/// `allowed_here` says whether buying and selling are allowed where the
/// player is; `now` is in ticks. A `busy` answer for a player over the rate
/// limit is the server's, made before calling this.
///
/// ```
/// use oss_proto::ext::shop::{handle, status, Catalog, Request, ShopPlayer};
///
/// let p = ShopPlayer { money: 10, ship: 0, items: vec![], cooldowns: vec![], exp: None };
/// let out = handle(&Catalog::default(), &p, true, 0, &Request::Buy { req: 1, item_id: 9, count: 1 });
/// assert_eq!(out.status, status::UNKNOWN_ITEM);
/// assert_eq!(out.player, p);
/// ```
pub fn handle(
    catalog: &Catalog,
    player: &ShopPlayer,
    allowed_here: bool,
    now: u64,
    request: &Request,
) -> Outcome {
    let mut p = player.clone();
    p.cooldowns.retain(|c| c.ready_at > now);
    p.cooldowns.sort_by_key(|c| c.item_id);
    let st = status_for(catalog, &p, allowed_here, now, request);
    let mut send = alloc::vec![request.result(st)];
    if st != status::OK {
        return Outcome {
            status: st,
            player: p,
            send,
        };
    }
    let (_, _, item_id) = request.parts();
    let Some(item) = catalog.item(item_id) else {
        // status_for checked it.
        return Outcome {
            status: status::UNKNOWN_ITEM,
            player: p,
            send,
        };
    };
    let have = p.count(item_id);
    match *request {
        Request::Buy { count, .. } => {
            // Both bounded by the checks above.
            let cost = u64::from(item.buy_price) * u64::from(count);
            p.money = p
                .money
                .saturating_sub(u32::try_from(cost).unwrap_or(u32::MAX));
            p.set_count(item_id, have.saturating_add(count));
            send.push(p.inventory());
        }
        Request::Sell { count, .. } => {
            let gain = u64::from(item.sell_price) * u64::from(count);
            p.money = u32::try_from(u64::from(p.money) + gain).unwrap_or(u32::MAX);
            p.set_count(item_id, have - count);
            send.push(p.inventory());
        }
        Request::Use { .. } => {
            if item.consumed {
                p.set_count(item_id, have - 1);
                send.push(p.inventory());
            }
            if item.cooldown != 0 {
                let ready_at = now + u64::from(item.cooldown);
                match p.cooldowns.binary_search_by_key(&item_id, |c| c.item_id) {
                    Ok(i) => p.cooldowns[i].ready_at = ready_at,
                    Err(i) => p.cooldowns.insert(i, Ready { item_id, ready_at }),
                }
                send.push(ShopMessage::Cooldown {
                    item_id,
                    remaining: item.cooldown,
                });
            }
        }
    }
    Outcome {
        status: status::OK,
        player: p,
        send,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decoding_never_panics_on_any_prefix() {
        let cat = Catalog {
            catalog_id: 1,
            categories: alloc::vec![Category {
                category_id: 1,
                name: "A".into()
            }],
            items: alloc::vec![Item {
                item_id: 1,
                category_id: 1,
                name: "X".into(),
                description: "d".into(),
                buy_price: 1,
                sell_price: 0,
                ships: 1,
                max_count: 1,
                usable: true,
                consumed: true,
                cooldown: 5,
                props: alloc::vec![Prop {
                    key: "energy".into(),
                    delta: -3
                }],
                key: None,
            }],
        };
        let full = ShopMessage::Catalog(cat.clone()).encode().unwrap();
        assert_eq!(
            ShopMessage::decode(&full).unwrap(),
            ShopMessage::Catalog(cat)
        );
        for n in 0..full.len() {
            assert!(ShopMessage::decode(&full[..n]).is_err());
        }
        // 0.2.0 payloads: a REWARD, and an INVENTORY carrying `exp`. A prefix
        // of either must never panic; cutting inside `exp` is an error, and
        // cutting right after the items is a valid 0.1 inventory.
        let reward = ShopMessage::Reward(Reward {
            money_delta: -5,
            exp_delta: 7,
            reason: reason::KILL,
            text: "Someone".into(),
        });
        let inv = ShopMessage::Inventory(Inventory {
            money: 9,
            ship: 0,
            items: alloc::vec![Stack {
                item_id: 1,
                count: 2
            }],
            exp: Some(3),
        });
        for msg in [reward, inv] {
            let full = msg.encode().unwrap();
            assert_eq!(ShopMessage::decode(&full).unwrap(), msg);
            for n in 0..full.len() {
                let _ = ShopMessage::decode(&full[..n]);
            }
        }
    }

    #[test]
    fn inventory_items_are_checked_before_exp() {
        // Items out of order, then 2 stray bytes where `exp` would be. The
        // items fail first in wire order, so this is malformed, not truncated.
        let bytes = [
            0x12, 0, 0, 0, 0, 0x01, 0x02, 0x00, 0x03, 0x00, 0x01, 0x00, 0x01, 0x00, 0x01, 0x00,
            0xaa, 0xbb,
        ];
        assert!(matches!(
            ShopMessage::decode(&bytes),
            Err(ExtError::Malformed(_))
        ));
        // In order, the same 2 stray bytes are a truncated `exp`.
        let bytes = [
            0x12, 0, 0, 0, 0, 0x01, 0x02, 0x00, 0x01, 0x00, 0x01, 0x00, 0x03, 0x00, 0x01, 0x00,
            0xaa, 0xbb,
        ];
        assert!(matches!(
            ShopMessage::decode(&bytes),
            Err(ExtError::Truncated)
        ));
    }

    #[test]
    fn a_huge_purchase_does_not_wrap() {
        let cat = Catalog {
            catalog_id: 1,
            categories: alloc::vec![Category {
                category_id: 1,
                name: "A".into()
            }],
            items: alloc::vec![Item {
                item_id: 1,
                category_id: 1,
                name: "X".into(),
                description: String::new(),
                buy_price: u32::MAX,
                sell_price: u32::MAX,
                ships: 0xFF,
                max_count: u16::MAX,
                usable: false,
                consumed: false,
                cooldown: 0,
                props: Vec::new(),
                key: None,
            }],
        };
        let p = ShopPlayer {
            money: u32::MAX,
            ship: 0,
            items: alloc::vec![Stack {
                item_id: 1,
                count: 2
            }],
            cooldowns: Vec::new(),
            exp: None,
        };
        let buy = Request::Buy {
            req: 0,
            item_id: 1,
            count: u16::MAX - 2,
        };
        assert_eq!(handle(&cat, &p, true, 0, &buy).status, status::NO_MONEY);
        let sell = Request::Sell {
            req: 0,
            item_id: 1,
            count: 2,
        };
        let out = handle(&cat, &p, true, 0, &sell);
        assert_eq!(out.status, status::OK);
        assert_eq!(out.player.money, u32::MAX);
        assert!(out.player.items.is_empty());
    }
}
