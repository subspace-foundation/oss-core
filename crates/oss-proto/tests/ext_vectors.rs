//! Runs every conformance vector of the Open SubSpace extension spec against
//! `oss_proto::ext`. The vectors are vendored under `vectors/extensions/`;
//! see `vectors/README.md` for where they come from.

use oss_proto::ext::banners::{
    self as banners, Assembler as BannerAssembler, BannerError, BannerSeq, BannerSeqSet, Options,
    Part, Shown,
};
use oss_proto::ext::bots::{
    self, ArenaSenses, Behaviour, BotEntry, BotsError, BotsMessage, FillAction, FillBot, FillCount,
    FillLimits, Limits, MatchSize, Seat, Senses, Skill, State as BotState,
};
use oss_proto::ext::commands::{self, CmdList, CommandEntry, targets};
use oss_proto::ext::compress;
use oss_proto::ext::cues::{Cue, CueKind, CueOp};
use oss_proto::ext::mirror::{self, Fetch, MirrorHold, RedirectRule};
use oss_proto::ext::pos::{PosExt, PosRecord};
use oss_proto::ext::rate::Thinner;
use oss_proto::ext::settings::{
    self, Assembler, Chunk, Entries, ListKind, Settings, SettingsResult, SettingsSet, Status, Store,
};
use oss_proto::ext::shop::{
    self, Action, Catalog, Category, Inventory, Item, Prop, Ready, Request, Reward, ShopMessage,
    ShopPlayer, ShopResult, Stack,
};
use oss_proto::ext::tile::{Overlay, TileChange, TileLayer};
use oss_proto::ext::voice::{self, Code, PhraseTable, Scope, VoiceMessage};
use oss_proto::ext::{
    AckPack, Capabilities, Caps, CapsAck, ExtError, Frame, HudPolicy, LevelFile, LevelFileAction,
    Message, PackEntry, PackList, PackListAdd, PackListBuilder, PackLocation, PackSignature,
    ShipSprite, ShipVisual, StaffEntry, StaffLevels, StaffList, Via, check_ack, compression,
    hud_policy, personal_scope, split_staff_levels, staff_tag, transport, transport_limits,
};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

fn hex(s: &str) -> Vec<u8> {
    assert!(s.len().is_multiple_of(2), "odd hex {s:?}");
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

fn to_hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn sha(v: &Value) -> [u8; 32] {
    hex(v.as_str().unwrap()).try_into().unwrap()
}

fn num<T: TryFrom<u64>>(v: &Value) -> T
where
    T::Error: std::fmt::Debug,
{
    T::try_from(v.as_u64().unwrap()).unwrap()
}

// ---- JSON <-> codec types, in the shapes the spec's operations define ----

const COMPRESSION_NAMES: &[(u8, &str)] = &[(compression::ZSTD, "zstd")];
const TRANSPORT_NAMES: &[(u8, &str)] = &[(transport::QUIC, "quic")];
const SCOPE_NAMES: &[(u8, &str)] = &[
    (personal_scope::ALL, "all"),
    (personal_scope::HUD_STYLE, "hud_style"),
];

fn names(ids: &[u8], table: &[(u8, &str)]) -> Value {
    ids.iter()
        .map(|id| json!(table.iter().find(|(i, _)| i == id).unwrap().1))
        .collect()
}

fn ids(v: &Value, table: &[(u8, &str)]) -> Vec<u8> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|n| table.iter().find(|(_, s)| n == s).unwrap().0)
        .collect()
}

fn caps_json(c: &Capabilities) -> Value {
    let mut m = Map::new();
    for (on, name) in [
        (c.positions_ext, "positions_ext"),
        (c.tile_layer, "tile_layer"),
        (c.ship_visual, "ship_visual"),
        (c.login_token, "login_token"),
        (c.commands, "commands"),
        (c.pack_list, "pack_list"),
        (c.pack_settings, "pack_settings"),
        (c.own_graphics, "own_graphics"),
        (c.animated_banners, "animated_banners"),
        (c.hud_layout, "hud_layout"),
        (c.pack_signatures, "pack_signatures"),
        (c.staff_levels, "staff_levels"),
        (c.level_file_swap, "level_file_swap"),
        (c.pack_cues, "pack_cues"),
        (c.pack_http, "pack_http"),
    ] {
        if on {
            m.insert(name.into(), json!(true));
        }
    }
    if !c.compress.is_empty() {
        m.insert("compress".into(), names(&c.compress, COMPRESSION_NAMES));
    }
    if let Some(n) = c.max_datagram {
        m.insert("max_datagram".into(), json!(n));
    }
    if !c.transport.is_empty() {
        m.insert("transport".into(), names(&c.transport, TRANSPORT_NAMES));
    }
    if let Some(d) = c.position_rate {
        m.insert("position_rate".into(), json!(d));
    }
    if !c.personal_packs.is_empty() {
        m.insert(
            "personal_packs".into(),
            names(&c.personal_packs, SCOPE_NAMES),
        );
    }
    Value::Object(m)
}

fn caps_from(v: &Value) -> Capabilities {
    let m = v.as_object().unwrap();
    let flag = |k: &str| m.get(k).is_some_and(|v| v.as_bool().unwrap());
    for k in m.keys() {
        assert!(
            [
                "positions_ext",
                "tile_layer",
                "ship_visual",
                "compress",
                "max_datagram",
                "transport",
                "login_token",
                "position_rate",
                "commands",
                "personal_packs",
                "pack_list",
                "pack_settings",
                "own_graphics",
                "animated_banners",
                "hud_layout",
                "pack_signatures",
                "staff_levels",
                "level_file_swap",
                "pack_cues",
                "pack_http",
            ]
            .contains(&k.as_str()),
            "unknown capability {k}"
        );
    }
    Capabilities {
        positions_ext: flag("positions_ext"),
        tile_layer: flag("tile_layer"),
        ship_visual: flag("ship_visual"),
        compress: m
            .get("compress")
            .map_or(vec![], |v| ids(v, COMPRESSION_NAMES)),
        max_datagram: m.get("max_datagram").map(num),
        transport: m
            .get("transport")
            .map_or(vec![], |v| ids(v, TRANSPORT_NAMES)),
        login_token: flag("login_token"),
        position_rate: m.get("position_rate").map(num),
        commands: flag("commands"),
        personal_packs: m
            .get("personal_packs")
            .map_or(vec![], |v| ids(v, SCOPE_NAMES)),
        pack_list: flag("pack_list"),
        pack_settings: flag("pack_settings"),
        own_graphics: flag("own_graphics"),
        animated_banners: flag("animated_banners"),
        hud_layout: flag("hud_layout"),
        pack_signatures: flag("pack_signatures"),
        staff_levels: flag("staff_levels"),
        level_file_swap: flag("level_file_swap"),
        pack_cues: flag("pack_cues"),
        pack_http: flag("pack_http"),
    }
}

/// An id list given as `[]` in an encode input: `Capabilities` has no way to
/// hold one (empty means absent), so the encoder never sees it, but the page
/// says encoding refuses it as decoding does.
fn empty_id_list(frame: &Value) -> bool {
    frame["body"]["caps"].as_object().is_some_and(|m| {
        ["compress", "transport", "personal_packs"].iter().any(|k| {
            m.get(*k)
                .is_some_and(|v| v.as_array().is_some_and(Vec::is_empty))
        })
    })
}

const TARGET_NAMES: &[(u8, &str)] = &[
    (targets::NONE, "none"),
    (targets::PLAYER, "player"),
    (targets::TEAM, "team"),
    (targets::ARENA, "arena"),
];

fn cmd_list_json(l: &CmdList) -> Value {
    let commands: Vec<Value> = l
        .commands
        .iter()
        .map(|c| {
            let t: Vec<&str> = TARGET_NAMES
                .iter()
                .filter(|(bit, _)| c.targets & bit != 0)
                .map(|(_, n)| *n)
                .collect();
            json!({
                "name": c.name,
                "targets": t,
                "category": c.category,
                "args": c.args,
                "summary": c.summary,
                "help": c.help,
            })
        })
        .collect();
    json!({ "revision": l.revision, "unchanged": l.unchanged, "commands": commands })
}

fn cmd_entry_from(v: &Value) -> CommandEntry {
    let s = |k: &str| v[k].as_str().unwrap().to_owned();
    CommandEntry {
        name: s("name"),
        targets: v["targets"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| TARGET_NAMES.iter().find(|(_, t)| n == t).unwrap().0)
            .fold(0, |a, b| a | b),
        category: s("category"),
        args: s("args"),
        summary: s("summary"),
        help: s("help"),
    }
}

fn cmd_list_from(v: &Value) -> CmdList {
    CmdList {
        revision: num(&v["revision"]),
        unchanged: v["unchanged"].as_bool().unwrap(),
        commands: v["commands"]
            .as_array()
            .unwrap()
            .iter()
            .map(cmd_entry_from)
            .collect(),
    }
}

fn pack_json(p: &PackEntry) -> Map<String, Value> {
    let [a, b, c] = p.version;
    let mut m = Map::new();
    m.insert("id".into(), json!(p.id));
    m.insert("version".into(), json!(format!("{a}.{b}.{c}")));
    m.insert("sha256_hex".into(), json!(to_hex(&p.sha256)));
    m
}

fn pack_from(v: &Value) -> PackEntry {
    let parts: Vec<u16> = v["version"]
        .as_str()
        .unwrap()
        .split('.')
        .map(|s| s.parse().unwrap())
        .collect();
    PackEntry {
        id: v["id"].as_str().unwrap().into(),
        version: parts.try_into().unwrap(),
        sha256: sha(&v["sha256_hex"]),
    }
}

fn ack_packs_json(packs: &[AckPack]) -> Value {
    packs
        .iter()
        .map(|p| {
            let mut m = pack_json(&p.pack);
            m.insert("required".into(), json!(p.required));
            m.insert("pack_idx".into(), json!(p.pack_idx));
            if let Some(s) = &p.signature {
                m.insert(
                    "signature".into(),
                    json!({ "key_hex": to_hex(&s.key), "sig_hex": to_hex(&s.sig) }),
                );
            }
            Value::Object(m)
        })
        .collect()
}

fn ack_packs_from(v: &Value) -> Vec<AckPack> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|p| AckPack {
            pack: pack_from(p),
            required: p["required"].as_bool().unwrap(),
            pack_idx: num(&p["pack_idx"]),
            signature: p.get("signature").map(|s| PackSignature {
                key: hex(s["key_hex"].as_str().unwrap()).try_into().unwrap(),
                sig: hex(s["sig_hex"].as_str().unwrap()).try_into().unwrap(),
            }),
        })
        .collect()
}

fn frame_json(f: &Frame) -> Value {
    let (name, body) = match &f.message {
        Message::Caps(c) => (
            "caps",
            json!({
                "ext_protocol": c.ext_protocol,
                "api_version": c.api_version,
                "caps": caps_json(&c.caps),
                "packs": c.packs.iter().map(|p| Value::Object(pack_json(p))).collect::<Vec<_>>(),
            }),
        ),
        Message::CapsAck(a) => (
            "caps_ack",
            json!({
                "ext_protocol": a.ext_protocol,
                "caps": caps_json(&a.caps),
                "packs": ack_packs_json(&a.packs),
            }),
        ),
        Message::PackList(l) => (
            "pack_list",
            json!({ "total": l.total, "packs": ack_packs_json(&l.packs) }),
        ),
        Message::PackListAdd(l) => (
            "pack_list_add",
            json!({ "packs": ack_packs_json(&l.packs) }),
        ),
        Message::PackWant { sha256 } => ("pack_want", json!({ "sha256_hex": to_hex(sha256) })),
        Message::PackWantNoLocation { sha256 } => (
            "pack_want",
            json!({ "sha256_hex": to_hex(sha256), "no_location": true }),
        ),
        Message::PackHave { sha256 } => ("pack_have", json!({ "sha256_hex": to_hex(sha256) })),
        Message::PackLocation(l) => (
            "pack_location",
            json!({ "sha256_hex": to_hex(&l.sha256), "size": l.size, "url": l.url }),
        ),
        Message::PackBlob { sha256, zip } => (
            "pack_blob",
            json!({ "sha256_hex": to_hex(sha256), "zip_hex": to_hex(zip) }),
        ),
        Message::PackUnavailable { sha256, reason } => (
            "pack_unavailable",
            json!({ "sha256_hex": to_hex(sha256), "reason": reason }),
        ),
        Message::Data(d) => ("data", json!({ "data_hex": to_hex(d) })),
        Message::TileLayer(d) => ("tile_layer", json!({ "body_hex": to_hex(d) })),
        Message::CmdListReq(d) => ("cmd_list_req", json!({ "body_hex": to_hex(d) })),
        Message::CmdList(d) => ("cmd_list", json!({ "body_hex": to_hex(d) })),
        Message::CmdListChanged(d) => ("cmd_list_changed", json!({ "body_hex": to_hex(d) })),
        Message::Compressed(d) => ("compressed", json!({ "body_hex": to_hex(d) })),
        Message::Settings(d) => ("settings", json!({ "body_hex": to_hex(d) })),
        Message::SettingsSet(d) => ("settings_set", json!({ "body_hex": to_hex(d) })),
        Message::SettingsResult(d) => ("settings_result", json!({ "body_hex": to_hex(d) })),
        Message::BannerSeq(d) => ("banner_seq", json!({ "body_hex": to_hex(d) })),
        Message::BannerSeqSet(d) => ("banner_seq_set", json!({ "body_hex": to_hex(d) })),
        Message::Cue(c) => (
            "cue",
            json!({ "body_hex": to_hex(&c.encode().expect("a decoded cue re-encodes")) }),
        ),
        Message::HudPolicy(p) => (
            "hud_policy",
            json!({
                "version": p.version,
                "pack_slots": p.pack_slots,
                "personal_styles": p.personal_styles,
            }),
        ),
        Message::StaffLevels(m) => (
            "staff_levels",
            json!({
                "version": m.version,
                "full": m.full,
                "entries": m
                    .entries
                    .iter()
                    .map(|e| json!({ "pid": e.pid, "level": e.level }))
                    .collect::<Vec<_>>(),
            }),
        ),
        Message::LevelFile(m) => {
            let mut body = json!({
                "version": m.version,
                "stay": m.stay,
                "seq": m.seq,
                "name": m.name,
            });
            match &m.action {
                LevelFileAction::Swap { sha256, file } => {
                    body["action"] = json!("swap");
                    body["sha256_hex"] = json!(to_hex(sha256));
                    body["file_hex"] = json!(to_hex(file));
                }
                LevelFileAction::Remove => body["action"] = json!("remove"),
            }
            ("level_file", body)
        }
        Message::ShipVisual(s) => (
            "ship_visual",
            json!({
                "pid": s.pid,
                "radius_px": s.radius_px,
                "ship_kind": s.ship_kind,
                "sprite_id": s.sprite.map(|v| v.sprite_id),
                "sheet_pack_idx": s.sprite.map(|v| v.sheet_pack_idx),
            }),
        ),
        other => panic!("no JSON shape for {other:?}"),
    };
    json!({ "msg": name, "pack_idx": f.pack_idx, "long": f.long, "body": body })
}

fn cue_json(c: &Cue) -> Value {
    let op = match c.op {
        CueOp::Play => "play",
        CueOp::Loop => "loop",
        CueOp::Stop => "stop",
    };
    let kind = match c.kind {
        CueKind::Sound => "sound",
        CueKind::Music => "music",
    };
    json!({ "version": c.version, "op": op, "kind": kind, "name": c.name })
}

fn cue_from(v: &Value) -> Cue {
    Cue {
        version: u8::try_from(v["version"].as_u64().unwrap()).unwrap(),
        op: match v["op"].as_str().unwrap() {
            "play" => CueOp::Play,
            "loop" => CueOp::Loop,
            "stop" => CueOp::Stop,
            other => panic!("unknown op {other}"),
        },
        kind: match v["kind"].as_str().unwrap() {
            "sound" => CueKind::Sound,
            "music" => CueKind::Music,
            other => panic!("unknown kind {other}"),
        },
        name: v["name"].as_str().unwrap().into(),
    }
}

fn frame_from(v: &Value) -> Frame {
    let b = &v["body"];
    let message = match v["msg"].as_str().unwrap() {
        "caps" => Message::Caps(Caps {
            ext_protocol: num(&b["ext_protocol"]),
            api_version: num(&b["api_version"]),
            caps: caps_from(&b["caps"]),
            packs: b["packs"]
                .as_array()
                .unwrap()
                .iter()
                .map(pack_from)
                .collect(),
        }),
        "caps_ack" => Message::CapsAck(CapsAck {
            ext_protocol: num(&b["ext_protocol"]),
            caps: caps_from(&b["caps"]),
            packs: ack_packs_from(&b["packs"]),
        }),
        "pack_list" => Message::PackList(PackList {
            total: num(&b["total"]),
            packs: ack_packs_from(&b["packs"]),
        }),
        "pack_list_add" => Message::PackListAdd(PackListAdd {
            packs: ack_packs_from(&b["packs"]),
        }),
        "pack_want" if b.get("no_location").is_some_and(|v| v.as_bool().unwrap()) => {
            Message::PackWantNoLocation {
                sha256: sha(&b["sha256_hex"]),
            }
        }
        "pack_want" => Message::PackWant {
            sha256: sha(&b["sha256_hex"]),
        },
        "pack_have" => Message::PackHave {
            sha256: sha(&b["sha256_hex"]),
        },
        "pack_location" => Message::PackLocation(PackLocation {
            sha256: sha(&b["sha256_hex"]),
            size: num(&b["size"]),
            url: b["url"].as_str().unwrap().into(),
        }),
        "pack_blob" => Message::PackBlob {
            sha256: sha(&b["sha256_hex"]),
            zip: hex(b["zip_hex"].as_str().unwrap()),
        },
        "pack_unavailable" => Message::PackUnavailable {
            sha256: sha(&b["sha256_hex"]),
            reason: num(&b["reason"]),
        },
        "data" => Message::Data(hex(b["data_hex"].as_str().unwrap())),
        "tile_layer" => Message::TileLayer(hex(b["body_hex"].as_str().unwrap())),
        "cmd_list_req" => Message::CmdListReq(hex(b["body_hex"].as_str().unwrap())),
        "cmd_list" => Message::CmdList(hex(b["body_hex"].as_str().unwrap())),
        "cmd_list_changed" => Message::CmdListChanged(hex(b["body_hex"].as_str().unwrap())),
        "compressed" => Message::Compressed(hex(b["body_hex"].as_str().unwrap())),
        "settings" => Message::Settings(hex(b["body_hex"].as_str().unwrap())),
        "settings_set" => Message::SettingsSet(hex(b["body_hex"].as_str().unwrap())),
        "settings_result" => Message::SettingsResult(hex(b["body_hex"].as_str().unwrap())),
        "banner_seq" => Message::BannerSeq(hex(b["body_hex"].as_str().unwrap())),
        "cue" => Message::Cue(Cue::decode(&hex(b["body_hex"].as_str().unwrap())).unwrap()),
        "banner_seq_set" => Message::BannerSeqSet(hex(b["body_hex"].as_str().unwrap())),
        "hud_policy" => Message::HudPolicy(HudPolicy {
            version: num(&b["version"]),
            pack_slots: num(&b["pack_slots"]),
            personal_styles: b["personal_styles"].as_bool().unwrap(),
        }),
        "staff_levels" => Message::StaffLevels(StaffLevels {
            version: num(&b["version"]),
            full: b["full"].as_bool().unwrap(),
            entries: b["entries"]
                .as_array()
                .unwrap()
                .iter()
                .map(|e| StaffEntry {
                    pid: num(&e["pid"]),
                    level: num(&e["level"]),
                })
                .collect(),
        }),
        "level_file" => Message::LevelFile(LevelFile {
            version: num(&b["version"]),
            stay: num(&b["stay"]),
            seq: num(&b["seq"]),
            name: b["name"].as_str().unwrap().to_owned(),
            action: match b["action"].as_str().unwrap() {
                "swap" => LevelFileAction::Swap {
                    sha256: sha(&b["sha256_hex"]),
                    file: hex(b["file_hex"].as_str().unwrap()),
                },
                "remove" => LevelFileAction::Remove,
                other => panic!("unknown level_file action {other}"),
            },
        }),
        "ship_visual" => Message::ShipVisual(ShipVisual {
            pid: num(&b["pid"]),
            radius_px: num(&b["radius_px"]),
            ship_kind: num(&b["ship_kind"]),
            sprite: (!b["sprite_id"].is_null()).then(|| ShipSprite {
                sprite_id: num(&b["sprite_id"]),
                sheet_pack_idx: num(&b["sheet_pack_idx"]),
            }),
        }),
        other => panic!("unknown msg {other}"),
    };
    Frame {
        pack_idx: num(&v["pack_idx"]),
        long: v["long"].as_bool().unwrap(),
        message,
    }
}

fn via(input: &Value) -> Via {
    match input["via"].as_str().unwrap() {
        "datagram" => Via::Datagram {
            max_frame: input.get("max_frame").map_or(480, num),
        },
        "sized" => Via::Sized,
        other => panic!("unknown via {other}"),
    }
}

fn shop_ships(mask: u8) -> Value {
    json!(
        (0..8u8)
            .filter(|n| mask & (1 << n) != 0)
            .collect::<Vec<_>>()
    )
}

fn shop_stacks(items: &[Stack]) -> Value {
    json!(
        items
            .iter()
            .map(|s| json!({ "item_id": s.item_id, "count": s.count }))
            .collect::<Vec<_>>()
    )
}

fn shop_catalog_json(c: &Catalog) -> Value {
    json!({
        "msg": "catalog",
        "catalog_id": c.catalog_id,
        "categories": c.categories.iter().map(|k| json!({ "category_id": k.category_id, "name": k.name })).collect::<Vec<_>>(),
        "items": c.items.iter().map(|i| { let mut v = json!({
            "item_id": i.item_id,
            "category_id": i.category_id,
            "name": i.name,
            "description": i.description,
            "buy_price": i.buy_price,
            "sell_price": i.sell_price,
            "ships": shop_ships(i.ships),
            "max_count": i.max_count,
            "usable": i.usable,
            "consumed": i.consumed,
            "cooldown": i.cooldown,
            "props": i.props.iter().map(|p| json!({ "key": p.key, "delta": p.delta })).collect::<Vec<_>>(),
        });
        if let Some(k) = &i.key { v["key"] = json!(k); }
        v }).collect::<Vec<_>>(),
    })
}

fn shop_json(m: &ShopMessage) -> Value {
    match m {
        ShopMessage::CatalogReq => json!({ "msg": "catalog_req" }),
        ShopMessage::Buy {
            req,
            item_id,
            count,
        } => {
            json!({ "msg": "buy", "req": req, "item_id": item_id, "count": count })
        }
        ShopMessage::Sell {
            req,
            item_id,
            count,
        } => {
            json!({ "msg": "sell", "req": req, "item_id": item_id, "count": count })
        }
        ShopMessage::Use { req, item_id } => {
            json!({ "msg": "use", "req": req, "item_id": item_id })
        }
        ShopMessage::Catalog(c) => shop_catalog_json(c),
        ShopMessage::Inventory(i) => {
            let mut v = json!({ "msg": "inventory", "money": i.money, "ship": i.ship, "items": shop_stacks(&i.items) });
            if let Some(exp) = i.exp {
                v["exp"] = json!(exp);
            }
            v
        }
        ShopMessage::Reward(r) => json!({
            "msg": "reward", "money_delta": r.money_delta, "exp_delta": r.exp_delta,
            "reason": r.reason, "text": r.text,
        }),
        ShopMessage::Result(r) => json!({
            "msg": "result", "req": r.req, "action": r.action.name(), "status": r.status,
            "item_id": r.item_id, "message": r.message,
        }),
        ShopMessage::Cooldown { item_id, remaining } => {
            json!({ "msg": "cooldown", "item_id": item_id, "remaining": remaining })
        }
    }
}

fn shop_stacks_from(v: &Value) -> Vec<Stack> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|s| Stack {
            item_id: num(&s["item_id"]),
            count: num(&s["count"]),
        })
        .collect()
}

fn shop_catalog_from(v: &Value) -> Catalog {
    Catalog {
        catalog_id: num(&v["catalog_id"]),
        categories: v["categories"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| Category {
                category_id: num(&c["category_id"]),
                name: c["name"].as_str().unwrap().into(),
            })
            .collect(),
        items: v["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| Item {
                item_id: num(&i["item_id"]),
                category_id: num(&i["category_id"]),
                name: i["name"].as_str().unwrap().into(),
                description: i["description"].as_str().unwrap().into(),
                buy_price: num(&i["buy_price"]),
                sell_price: num(&i["sell_price"]),
                ships: i["ships"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .fold(0u8, |m, s| m | 1 << num::<u8>(s)),
                max_count: num(&i["max_count"]),
                usable: i["usable"].as_bool().unwrap(),
                consumed: i["consumed"].as_bool().unwrap(),
                cooldown: num(&i["cooldown"]),
                props: i["props"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|p| Prop {
                        key: p["key"].as_str().unwrap().into(),
                        delta: i32::try_from(p["delta"].as_i64().unwrap()).unwrap(),
                    })
                    .collect(),
                key: i.get("key").map(|k| k.as_str().unwrap().into()),
            })
            .collect(),
    }
}

fn shop_from(v: &Value) -> ShopMessage {
    match v["msg"].as_str().unwrap() {
        "catalog_req" => ShopMessage::CatalogReq,
        "buy" => ShopMessage::Buy {
            req: num(&v["req"]),
            item_id: num(&v["item_id"]),
            count: num(&v["count"]),
        },
        "sell" => ShopMessage::Sell {
            req: num(&v["req"]),
            item_id: num(&v["item_id"]),
            count: num(&v["count"]),
        },
        "use" => ShopMessage::Use {
            req: num(&v["req"]),
            item_id: num(&v["item_id"]),
        },
        "catalog" => ShopMessage::Catalog(shop_catalog_from(v)),
        "inventory" => ShopMessage::Inventory(Inventory {
            money: num(&v["money"]),
            ship: num(&v["ship"]),
            items: shop_stacks_from(&v["items"]),
            exp: v.get("exp").map(num),
        }),
        "reward" => ShopMessage::Reward(Reward {
            money_delta: i32::try_from(v["money_delta"].as_i64().unwrap()).unwrap(),
            exp_delta: i32::try_from(v["exp_delta"].as_i64().unwrap()).unwrap(),
            reason: num(&v["reason"]),
            text: v["text"].as_str().unwrap().into(),
        }),
        "result" => ShopMessage::Result(ShopResult {
            req: num(&v["req"]),
            action: match v["action"].as_str().unwrap() {
                "buy" => Action::Buy,
                "sell" => Action::Sell,
                "use" => Action::Use,
                other => panic!("unknown action {other}"),
            },
            status: num(&v["status"]),
            item_id: num(&v["item_id"]),
            message: v["message"].as_str().unwrap().into(),
        }),
        "cooldown" => ShopMessage::Cooldown {
            item_id: num(&v["item_id"]),
            remaining: num(&v["remaining"]),
        },
        other => panic!("unknown shop msg {other}"),
    }
}

fn shop_player_json(p: &ShopPlayer) -> Value {
    let mut v = json!({
        "money": p.money,
        "ship": p.ship,
        "items": shop_stacks(&p.items),
        "cooldowns": p.cooldowns.iter().map(|c| json!({ "item_id": c.item_id, "ready_at": c.ready_at })).collect::<Vec<_>>(),
    });
    if let Some(exp) = p.exp {
        v["exp"] = json!(exp);
    }
    v
}

fn shop_handle(input: &Value) -> Value {
    let p = &input["player"];
    let player = ShopPlayer {
        money: num(&p["money"]),
        ship: num(&p["ship"]),
        items: shop_stacks_from(&p["items"]),
        cooldowns: p["cooldowns"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| Ready {
                item_id: num(&c["item_id"]),
                ready_at: num(&c["ready_at"]),
            })
            .collect(),
        exp: p.get("exp").map(num),
    };
    let request = Request::from_message(&shop_from(&input["request"])).unwrap();
    let out = shop::handle(
        &shop_catalog_from(&input["catalog"]),
        &player,
        input["allowed_here"].as_bool().unwrap(),
        num(&input["now"]),
        &request,
    );
    json!({
        "status": out.status,
        "player": shop_player_json(&out.player),
        "send": out.send.iter().map(shop_json).collect::<Vec<_>>(),
    })
}

fn voice_json(m: &VoiceMessage) -> Value {
    match *m {
        VoiceMessage::PlayReq { clip_id } => json!({ "msg": "play_req", "clip_id": clip_id }),
        VoiceMessage::Play { clip_id, pid } => {
            json!({ "msg": "play", "clip_id": clip_id, "pid": pid })
        }
        VoiceMessage::Nack { reason, seconds } => match seconds {
            Some(s) => json!({ "msg": "nack", "reason": reason, "seconds": s }),
            None => json!({ "msg": "nack", "reason": reason }),
        },
        VoiceMessage::SayReq { voice, code } => {
            json!({ "msg": "say_req", "voice": voice, "code": code.as_str() })
        }
        VoiceMessage::Say {
            pid,
            scope,
            voice,
            code,
        } => json!({
            "msg": "say", "pid": pid, "scope": scope.name(), "voice": voice, "code": code.as_str()
        }),
    }
}

fn voice_from(v: &Value) -> Result<VoiceMessage, ExtError> {
    Ok(match v["msg"].as_str().unwrap() {
        "play_req" => VoiceMessage::PlayReq {
            clip_id: num(&v["clip_id"]),
        },
        "play" => VoiceMessage::Play {
            clip_id: num(&v["clip_id"]),
            pid: num(&v["pid"]),
        },
        "nack" => VoiceMessage::Nack {
            reason: num(&v["reason"]),
            seconds: v.get("seconds").filter(|s| !s.is_null()).map(num),
        },
        "say_req" => VoiceMessage::SayReq {
            voice: num(&v["voice"]),
            code: voice_code(&v["code"])?,
        },
        "say" => VoiceMessage::Say {
            pid: num(&v["pid"]),
            scope: Scope::from_name(v["scope"].as_str().unwrap())
                .ok_or(ExtError::Malformed("scope"))?,
            voice: num(&v["voice"]),
            code: voice_code(&v["code"])?,
        },
        other => panic!("unknown voice msg {other}"),
    })
}

/// A code from a vector; one the type cannot hold is what encoding refuses.
fn voice_code(v: &Value) -> Result<Code, ExtError> {
    Code::new(v.as_str().unwrap()).ok_or(ExtError::Malformed("code"))
}

/// `parse_phrases` and `square`: the phrase table's result or error name.
fn voice_table_op(op: &str, input: &Value) -> Result<Value, &'static str> {
    match op {
        "parse_phrases" => {
            let t = PhraseTable::parse(input["text"].as_str().unwrap()).map_err(|e| e.code())?;
            Ok(json!({
                "voices": t.voices.iter().map(|v| json!({ "id": v.id, "name": v.name })).collect::<Vec<_>>(),
                "menus": t.menus.iter().map(|m| json!({ "code": m.code.as_str(), "label": m.label })).collect::<Vec<_>>(),
                "phrases": t.phrases.iter().map(|p| json!({
                    "code": p.code.as_str(), "scope": p.scope.name(), "label": p.label, "text": p.text
                })).collect::<Vec<_>>(),
            }))
        }
        "square" => {
            let n = |k: &str| i32::try_from(input[k].as_i64().unwrap()).unwrap();
            Ok(json!({ "square": voice::square(n("x"), n("y")) }))
        }
        other => panic!("unknown voice-menu op {other}"),
    }
}

/// Runs a voice-menu table file (`parse_phrases`, `square`), returning its
/// case count.
fn run_voice_table_file(text: &str) -> usize {
    let file: Value = serde_json::from_str(text).unwrap();
    assert_eq!(file["spec"], "voice-menu");
    assert!(file["spec_version"].as_str().unwrap().starts_with("0.2."));
    let cases = file["cases"].as_array().unwrap();
    let mut failures = Vec::new();
    for case in cases {
        let got = voice_table_op(case["op"].as_str().unwrap(), &case["input"]);
        let expect = &case["expect"];
        let ok = match (&got, expect.get("ok"), expect.get("error")) {
            (Ok(v), Some(want), None) => v == want,
            (Err(e), None, Some(want)) => e == want,
            _ => false,
        };
        if !ok {
            failures.push(format!("{}: expected {expect}, got {got:?}", case["id"]));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    cases.len()
}

const REC_KEYS: &[&str] = &[
    "pid",
    "dt",
    "x",
    "y",
    "vx",
    "vy",
    "rotation",
    "status",
    "bounty",
    "energy",
    "extra_hex",
    "weapon",
    "latency",
    "ext_hex",
];

fn pos_json(p: &PosExt) -> Value {
    let records: Vec<Value> = p
        .records
        .iter()
        .map(|r| {
            let mut m = Map::new();
            m.insert("pid".into(), json!(r.pid));
            m.insert("dt".into(), json!(r.dt));
            m.insert("x".into(), json!(r.x));
            m.insert("y".into(), json!(r.y));
            m.insert("vx".into(), json!(r.vx));
            m.insert("vy".into(), json!(r.vy));
            m.insert("rotation".into(), json!(r.rotation));
            m.insert("status".into(), json!(r.status));
            m.insert("bounty".into(), json!(r.bounty));
            if let Some(e) = r.energy {
                m.insert("energy".into(), json!(e));
            }
            if let Some(x) = &r.extra {
                m.insert("extra_hex".into(), json!(to_hex(x)));
            }
            if let Some(w) = r.weapon {
                m.insert("weapon".into(), json!(w));
            }
            if let Some(l) = r.latency {
                m.insert("latency".into(), json!(l));
            }
            if let Some(e) = &r.ext {
                m.insert("ext_hex".into(), json!(to_hex(e)));
            }
            Value::Object(m)
        })
        .collect();
    json!({ "base_time": p.base_time, "records": records })
}

fn int<T: TryFrom<i64>>(v: &Value) -> T
where
    T::Error: std::fmt::Debug,
{
    T::try_from(v.as_i64().unwrap()).unwrap()
}

fn pos_from(v: &Value) -> PosExt {
    let records = v["records"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            for k in r.as_object().unwrap().keys() {
                assert!(REC_KEYS.contains(&k.as_str()), "unknown record key {k}");
            }
            let opt = |k: &str| r.get(k).filter(|v| !v.is_null());
            PosRecord {
                pid: num(&r["pid"]),
                dt: int(&r["dt"]),
                x: int(&r["x"]),
                y: int(&r["y"]),
                vx: int(&r["vx"]),
                vy: int(&r["vy"]),
                rotation: num(&r["rotation"]),
                status: num(&r["status"]),
                bounty: num(&r["bounty"]),
                energy: opt("energy").map(num),
                extra: opt("extra_hex").map(|h| hex(h.as_str().unwrap()).try_into().unwrap()),
                weapon: opt("weapon").map(num),
                latency: opt("latency").map(num),
                ext: opt("ext_hex").map(|h| hex(h.as_str().unwrap())),
            }
        })
        .collect();
    PosExt {
        base_time: num(&v["base_time"]),
        records,
    }
}

fn tile_json(m: &TileLayer) -> Value {
    match m {
        TileLayer::Set(changes) => json!({
            "kind": "set",
            "changes": changes
                .iter()
                .map(|c| json!({ "x": c.x, "y": c.y, "tile": c.tile }))
                .collect::<Vec<_>>(),
        }),
        TileLayer::Fill { x, y, w, h, tile } => {
            json!({ "kind": "fill", "x": x, "y": y, "w": w, "h": h, "tile": tile })
        }
        TileLayer::Reset => json!({ "kind": "reset" }),
    }
}

fn tile_change(v: &Value) -> TileChange {
    TileChange {
        x: num(&v["x"]),
        y: num(&v["y"]),
        tile: num(&v["tile"]),
    }
}

fn tile_from(v: &Value) -> TileLayer {
    match v["kind"].as_str().unwrap() {
        "set" => TileLayer::Set(
            v["changes"]
                .as_array()
                .unwrap()
                .iter()
                .map(tile_change)
                .collect(),
        ),
        "fill" => TileLayer::Fill {
            x: num(&v["x"]),
            y: num(&v["y"]),
            w: num(&v["w"]),
            h: num(&v["h"]),
            tile: num(&v["tile"]),
        },
        "reset" => TileLayer::Reset,
        other => panic!("tile-layer kind {other:?}"),
    }
}

/// The `apply` op: map tiles, bodies applied in order to an empty overlay
/// (a refused body is skipped), then the effective tile at each probe.
fn tile_apply(input: &Value) -> Value {
    let map: Vec<TileChange> = input["map"]
        .as_array()
        .unwrap()
        .iter()
        .map(tile_change)
        .collect();
    let map_tile = |x: u16, y: u16| {
        map.iter()
            .find(|t| t.x == x && t.y == y)
            .map_or(0, |t| t.tile)
    };
    let mut overlay = Overlay::new();
    let mut skipped = Vec::new();
    for (i, b) in input["bodies"].as_array().unwrap().iter().enumerate() {
        if overlay
            .apply_body(&hex(b["body_hex"].as_str().unwrap()))
            .is_err()
        {
            skipped.push(i);
        }
    }
    let tiles: Vec<u8> = input["probe"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            let (x, y) = (num(&p["x"]), num(&p["y"]));
            overlay.effective(x, y, map_tile(x, y))
        })
        .collect();
    json!({ "tiles": tiles, "overlay_cells": overlay.cells(), "skipped": skipped })
}

// ---- running a file ----

/// SHA-256, for the pack mirror cases' bodies.
fn sha256(b: &[u8]) -> [u8; 32] {
    Sha256::digest(b).into()
}

/// The `pack_location` operation, by [`mirror::location_for`] and
/// [`mirror::fetch_succeeds`].
fn pack_location_op(input: &Value) -> Value {
    let want = Frame::decode(&hex(input["want_hex"].as_str().unwrap()), Via::DATAGRAM)
        .expect("want_hex is a PACK_WANT");
    let (want_sha, no_location) = match want.message {
        Message::PackWant { sha256 } => (sha256, false),
        Message::PackWantNoLocation { sha256 } => (sha256, true),
        other => panic!("want_hex is not a PACK_WANT: {other:?}"),
    };
    let ignore = json!({ "action": "ignore" });
    let Ok(frame) = Frame::decode(&hex(input["frame_hex"].as_str().unwrap()), Via::DATAGRAM) else {
        return ignore;
    };
    let granted = input["granted"].as_bool().unwrap();
    let Some(loc) = mirror::location_for(granted, &want_sha, no_location, &frame.message) else {
        return ignore;
    };
    let Some(fetch) = input.get("fetch") else {
        return json!({ "action": "fetch", "url": loc.url, "size": loc.size });
    };
    let rule = match input
        .get("client")
        .map_or("native", |v| v.as_str().unwrap())
    {
        "native" => RedirectRule::Native,
        "browser" => RedirectRule::Browser,
        "no_redirects" => RedirectRule::Refuse,
        other => panic!("unknown client {other}"),
    };
    let redirects: Vec<&str> = fetch["redirects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r.as_str().unwrap())
        .collect();
    let body = hex(fetch["body_hex"].as_str().unwrap());
    let f = Fetch {
        redirects: &redirects,
        status: (!fetch["status"].is_null()).then(|| num(&fetch["status"])),
        body: &body,
    };
    if mirror::fetch_succeeds(loc, rule, &f, sha256) {
        let have = Frame::control(Message::PackHave { sha256: loc.sha256 });
        json!({ "action": "store", "have_hex": to_hex(&have.encode(Via::DATAGRAM).unwrap()) })
    } else {
        let again = Frame::control(Message::PackWantNoLocation { sha256: loc.sha256 });
        json!({ "action": "fall_back", "want_hex": to_hex(&again.encode(Via::DATAGRAM).unwrap()) })
    }
}

/// The `mirror_hold` operation, by [`MirrorHold`].
fn mirror_hold_op(input: &Value) -> Value {
    let granted = input["granted"].as_bool().unwrap();
    let mut hold = MirrorHold::new(sha(&input["sha256_hex"]));
    for step in input["steps"].as_array().unwrap() {
        match step.get("sent").map(|v| v.as_str().unwrap()) {
            Some("pack_location") => hold.sent_location(num(&step["at"])),
            Some("pack_blob") => hold.sent_blob(),
            Some(other) => panic!("unknown sent {other}"),
            None => {
                if let Ok(f) =
                    Frame::decode(&hex(step["frame_hex"].as_str().unwrap()), Via::DATAGRAM)
                {
                    hold.received(granted, &f.message);
                }
            }
        }
    }
    let now: u64 = num(&input["at"]);
    json!({ "held": hold.held(), "waiting": hold.waiting(now) })
}

/// Runs one op, returning the spec's result object or error name.
fn run(spec: &str, op: &str, input: &Value) -> Result<Value, ExtError> {
    let bytes = |k: &str| hex(input[k].as_str().unwrap());
    Ok(match (spec, op) {
        ("pack-cues", "decode") => cue_json(&Cue::decode(&bytes("body_hex"))?),
        ("pack-cues", "encode") => json!({ "body_hex": to_hex(&cue_from(input).encode()?) }),
        ("extension-packet", "decode") => {
            frame_json(&Frame::decode(&bytes("bytes_hex"), via(input))?)
        }
        ("extension-packet", "encode") => {
            if empty_id_list(&input["frame"]) {
                return Err(ExtError::Malformed("empty id list"));
            }
            let out = frame_from(&input["frame"]).encode(via(input))?;
            json!({ "bytes_hex": to_hex(&out) })
        }
        ("extension-packet", "check_ack") => {
            let caps = Frame::decode(&bytes("caps_hex"), Via::DATAGRAM)?;
            let ack = Frame::decode(&bytes("ack_hex"), Via::DATAGRAM)?;
            let (Message::Caps(c), Message::CapsAck(a)) = (&caps.message, &ack.message) else {
                panic!("check_ack inputs are not CAPS and CAPS_ACK");
            };
            let g = check_ack(c, a)?;
            json!({ "ext_protocol": g.ext_protocol, "caps": caps_json(&g.caps), "max_frame": g.max_frame })
        }
        ("extension-packet", "transport_limits") => {
            // A value beyond u16 is outside the spec's range too: pass 0.
            let n = input["max_datagram"]
                .as_u64()
                .map(|v| u16::try_from(v).unwrap_or(0));
            let l = transport_limits(n)?;
            json!({
                "max_datagram": l.max_datagram,
                "max_frame": l.max_frame,
                "chunk": l.chunk,
                "reliable_window": l.reliable_window,
            })
        }
        ("extension-packet", "pack_location") => pack_location_op(input),
        ("extension-packet", "mirror_hold") => mirror_hold_op(input),
        ("extension-packet", "hud_policy") => {
            let frames = input["frames"]
                .as_array()
                .unwrap()
                .iter()
                .map(|f| hex(f.as_str().unwrap()));
            hud_policy(input["granted"].as_bool().unwrap(), frames).map_or(Value::Null, |p| {
                json!({
                    "pack_slots": p.pack_slots,
                    "personal_styles": p.personal_styles,
                })
            })
        }
        ("extension-packet", "staff_levels") => {
            let granted = input["granted"].as_bool().unwrap();
            let show = input.get("show").is_none_or(|v| v.as_bool().unwrap());
            let mut list = StaffList::new();
            for step in input["steps"].as_array().unwrap() {
                if let Some(f) = step.get("frame") {
                    if granted {
                        list.apply_datagram(
                            &hex(f.as_str().unwrap()),
                            oss_proto::ext::DEFAULT_FRAME_LIMIT,
                        );
                    }
                } else if step.get("enter").is_some() {
                    list.enter();
                } else if let Some(pid) = step.get("leave") {
                    list.leave(num(pid));
                } else {
                    panic!("unknown staff_levels step {step}");
                }
            }
            let mut out = Map::new();
            if granted && show {
                for (pid, level) in list.iter() {
                    out.insert(
                        pid.to_string(),
                        json!(staff_tag(level).unwrap().to_string()),
                    );
                }
            }
            Value::Object(out)
        }
        ("extension-packet", "assemble_pack_list") => {
            let via = Via::Datagram {
                max_frame: input.get("max_frame").map_or(480, num),
            };
            let mut list = PackListBuilder::new();
            for f in input["frames"].as_array().unwrap() {
                match Frame::decode(&hex(f.as_str().unwrap()), via)?.message {
                    Message::PackList(l) => list.add(&l)?,
                    Message::PackListAdd(l) => list.add_more(&l)?,
                    _ => return Err(ExtError::Malformed("not PACK_LIST")),
                }
            }
            json!({
                "complete": list.is_complete(),
                "total": list.total(),
                "packs": ack_packs_json(list.packs()),
            })
        }
        ("voice-menu", "decode") => voice_json(&VoiceMessage::decode(&bytes("payload_hex"))?),
        ("voice-menu", "encode") => {
            json!({ "payload_hex": to_hex(&voice_from(&input["message"])?.encode()?) })
        }
        ("shop", "decode") => shop_json(&ShopMessage::decode(&bytes("payload_hex"))?),
        ("shop", "encode") => {
            json!({ "payload_hex": to_hex(&shop_from(&input["message"]).encode()?) })
        }
        ("shop", "handle") => shop_handle(input),
        ("positions-ext", "decode") => pos_json(&PosExt::decode(&bytes("bytes_hex"))?),
        ("positions-ext", "encode") => {
            json!({ "bytes_hex": to_hex(&pos_from(input).encode()?) })
        }
        ("tile-layer", "decode") => tile_json(&TileLayer::decode(&bytes("body_hex"))?),
        ("tile-layer", "encode") => {
            json!({ "body_hex": to_hex(&tile_from(&input["message"]).encode()?) })
        }
        ("tile-layer", "apply") => tile_apply(input),
        ("commands", "decode") => {
            let body = bytes("body_hex");
            match input["msg"].as_str().unwrap() {
                "cmd_list_req" => json!({ "revision": commands::decode_req(&body)? }),
                "cmd_list_changed" => json!({ "revision": commands::decode_changed(&body)? }),
                "cmd_list" => cmd_list_json(&CmdList::decode(&body)?),
                other => panic!("unknown msg {other}"),
            }
        }
        ("commands", "encode") => {
            let m = &input["message"];
            let body = match input["msg"].as_str().unwrap() {
                "cmd_list_req" => commands::encode_req(num(&m["revision"])),
                "cmd_list_changed" => commands::encode_changed(num(&m["revision"]))?,
                "cmd_list" => {
                    let mut out = Vec::new();
                    cmd_list_from(m).encode(&mut out)?;
                    out
                }
                other => panic!("unknown msg {other}"),
            };
            json!({ "body_hex": to_hex(&body) })
        }
        ("commands", "answer") => {
            let entries: Vec<CommandEntry> = input["commands"]
                .as_array()
                .unwrap()
                .iter()
                .map(cmd_entry_from)
                .collect();
            cmd_list_json(&commands::answer(
                num(&input["held"]),
                num(&input["current"]),
                &entries,
            ))
        }
        ("position-rate", "thin") => {
            let interval: u16 = num(&input["classic_interval"]);
            let mut t = Thinner::default();
            let due: Vec<bool> = input["packets"]
                .as_array()
                .unwrap()
                .iter()
                .map(|p| {
                    let always = p.get("always").is_some_and(|a| a.as_bool().unwrap());
                    t.due(num(&p["t"]), interval, always)
                })
                .collect();
            json!({ "due": due })
        }
        ("compression", "decompress") => {
            let dir = compress_dir(input);
            let granted = match input["granted"].as_str() {
                Some("zstd") => Some(compression::ZSTD),
                Some(other) => panic!("unknown algorithm {other}"),
                None => None,
            };
            let frame = Frame::decode(&bytes("frame_hex"), Via::Sized)?;
            let Message::Compressed(body) = &frame.message else {
                panic!("decompress input is not COMPRESSED");
            };
            match compress::decompress(dir, granted, body)? {
                Some(packet) => json!({ "packet_hex": to_hex(&packet) }),
                None => json!({ "ignored": true }),
            }
        }
        ("compression", "may_compress") => {
            let ext_msg = input.get("msg").map(num::<u8>);
            json!({ "compress": compress::may_compress_parts(
                compress_dir(input),
                input["granted"].as_bool().unwrap(),
                input["reliable"].as_bool().unwrap(),
                num(&input["type"]),
                ext_msg,
                num(&input["len"]),
            ) })
        }
        ("pack-settings", op) => settings_op(op, input)?,
        other => panic!("no runner for {other:?}"),
    })
}

// ---- pack-settings ----------------------------------------------------------

fn kind(v: &Value) -> ListKind {
    match v.as_str().unwrap() {
        "settings" => ListKind::Settings,
        "changes" => ListKind::Changes,
        other => panic!("unknown kind {other}"),
    }
}

fn entries_json(e: &Entries) -> Value {
    Value::Array(
        e.iter()
            .map(|(k, v)| json!({ "key": k, "value_hex": to_hex(v) }))
            .collect(),
    )
}

fn entries_from(v: &Value) -> Entries {
    v.as_array()
        .unwrap()
        .iter()
        .map(|e| {
            (
                e["key"].as_str().unwrap().to_owned(),
                hex(e["value_hex"].as_str().unwrap()),
            )
        })
        .collect()
}

fn chunk_from(m: &Value) -> Chunk {
    Chunk {
        total: num(&m["total"]),
        offset: num(&m["offset"]),
        data: hex(m["chunk_hex"].as_str().unwrap()),
    }
}

fn chunk_json(m: &mut Map<String, Value>, c: &Chunk) {
    m.insert("total".into(), json!(c.total));
    m.insert("offset".into(), json!(c.offset));
    m.insert("chunk_hex".into(), json!(to_hex(&c.data)));
}

fn settings_json(s: &Settings) -> Value {
    let mut m = Map::new();
    m.insert("pack_idx".into(), json!(s.pack_idx));
    m.insert("epoch".into(), json!(s.epoch));
    m.insert("revision".into(), json!(s.revision));
    m.insert("can_write".into(), json!(s.can_write));
    chunk_json(&mut m, &s.chunk);
    Value::Object(m)
}

fn set_json(s: &SettingsSet) -> Value {
    let mut m = Map::new();
    m.insert("pack_idx".into(), json!(s.pack_idx));
    m.insert("request".into(), json!(s.request));
    m.insert("epoch".into(), json!(s.epoch));
    m.insert("base".into(), json!(s.base));
    chunk_json(&mut m, &s.chunk);
    Value::Object(m)
}

fn settings_op(op: &str, input: &Value) -> Result<Value, ExtError> {
    let msg = input.get("msg").and_then(Value::as_str);
    Ok(match op {
        "decode" => {
            let body = hex(input["body_hex"].as_str().unwrap());
            match msg.unwrap() {
                "settings" => settings_json(&Settings::decode(&body)?),
                "settings_set" => set_json(&SettingsSet::decode(&body)?),
                "settings_result" => {
                    let r = SettingsResult::decode(&body)?;
                    json!({ "pack_idx": r.pack_idx, "request": r.request,
                        "status": r.status.name(), "revision": r.revision })
                }
                other => panic!("unknown msg {other}"),
            }
        }
        "encode" => {
            let m = &input["message"];
            let mut body = Vec::new();
            match msg.unwrap() {
                "settings" => Settings {
                    pack_idx: num(&m["pack_idx"]),
                    epoch: num(&m["epoch"]),
                    revision: num(&m["revision"]),
                    can_write: m["can_write"].as_bool().unwrap(),
                    chunk: chunk_from(m),
                }
                .encode(&mut body)?,
                "settings_set" => SettingsSet {
                    pack_idx: num(&m["pack_idx"]),
                    request: num(&m["request"]),
                    epoch: num(&m["epoch"]),
                    base: num(&m["base"]),
                    chunk: chunk_from(m),
                }
                .encode(&mut body)?,
                "settings_result" => SettingsResult {
                    pack_idx: num(&m["pack_idx"]),
                    request: num(&m["request"]),
                    status: Status::from_name(m["status"].as_str().unwrap())
                        .ok_or(ExtError::Malformed("status"))?,
                    revision: num(&m["revision"]),
                }
                .encode(&mut body)?,
                other => panic!("unknown msg {other}"),
            }
            json!({ "body_hex": to_hex(&body) })
        }
        "decode_entries" => {
            let list = hex(input["list_hex"].as_str().unwrap());
            json!({ "entries": entries_json(&settings::decode_list(kind(&input["kind"]), &list)?) })
        }
        "split" => {
            let m = &input["message"];
            let e = entries_from(&input["entries"]);
            let max_frame = input.get("max_frame").map_or(480, num);
            let bodies = match msg.unwrap() {
                "settings" => settings::split_settings(
                    num(&m["pack_idx"]),
                    num(&m["epoch"]),
                    num(&m["revision"]),
                    m["can_write"].as_bool().unwrap(),
                    &e,
                    max_frame,
                )?,
                "settings_set" => settings::split_set(
                    num(&m["pack_idx"]),
                    num(&m["request"]),
                    num(&m["epoch"]),
                    num(&m["base"]),
                    &e,
                    max_frame,
                )?,
                other => panic!("unknown msg {other}"),
            };
            json!({ "bodies": bodies.iter().map(|b| to_hex(b)).collect::<Vec<_>>() })
        }
        "assemble" => {
            let bodies = input["bodies"].as_array().unwrap();
            // The pack_idx values assigned in the session; absent means all.
            let assigned = |p: u16| {
                input.get("assigned").is_none_or(|a| {
                    a.as_array()
                        .unwrap()
                        .iter()
                        .any(|v| v.as_u64() == Some(u64::from(p)))
                })
            };
            let mut lists = Vec::new();
            let pending = match msg.unwrap() {
                "settings" => {
                    let mut asm = Assembler::default();
                    for b in bodies {
                        let s = Settings::decode(&hex(b.as_str().unwrap()))?;
                        if let Some(((p, ep, r, w), list)) = asm.push(s.header(), &s.chunk)? {
                            let e = settings::decode_list(ListKind::Settings, &list)?;
                            if assigned(p) {
                                lists.push(json!({ "pack_idx": p, "epoch": ep, "revision": r,
                                    "can_write": w, "entries": entries_json(&e) }));
                            }
                        }
                    }
                    asm.pending()
                }
                "settings_set" => {
                    let mut asm = Assembler::default();
                    for b in bodies {
                        let s = SettingsSet::decode(&hex(b.as_str().unwrap()))?;
                        if let Some(((p, q, ep, base), list)) = asm.push(s.header(), &s.chunk)? {
                            let e = settings::decode_list(ListKind::Changes, &list)?;
                            if assigned(p) {
                                lists.push(json!({ "pack_idx": p, "request": q, "epoch": ep,
                                    "base": base, "entries": entries_json(&e) }));
                            }
                        }
                    }
                    asm.pending()
                }
                other => panic!("unknown msg {other}"),
            };
            json!({ "lists": lists, "pending": pending })
        }
        "apply_write" => {
            let s = &input["settings"];
            let mut store = Store {
                revision: num(&s["revision"]),
                entries: entries_from(&s["entries"]),
            };
            let w = &input["write"];
            let status = store.apply_write(
                num(&w["epoch"]),
                num(&input["epoch"]),
                num(&w["base"]),
                &hex(w["list_hex"].as_str().unwrap()),
                input["may_write"].as_bool().unwrap(),
            );
            json!({ "status": status.name(), "revision": store.revision,
                "entries": entries_json(&store.entries) })
        }
        other => panic!("no pack-settings runner for {other}"),
    })
}

/// Vector cases that are wrong in the vendored spec commit, by
/// `<spec>/<case id>`, with the result this codec gives instead. Each one must
/// still be present and still disagree, so the entry goes when a fixed copy is
/// vendored. There are none at the moment.
const KNOWN_BAD: &[(&str, &str)] = &[];

/// Runs every case in a vector file; returns the number of cases.
fn run_file(text: &str, spec: &str) -> usize {
    let file: Value = serde_json::from_str(text).unwrap();
    assert_eq!(file["spec"], spec);
    // The page's minor versions this codec implements, any patch release (a
    // patch fixes cases without changing the format). `extension-packet` is at
    // 0.4 (what `max_datagram` changes in the core transport); its 0.3 files
    // are unchanged in 0.4.
    let minors: &[&str] = match spec {
        "extension-packet" => &[
            "0.3.", "0.4.", "0.5.", "0.6.", "0.7.", "0.8.", "0.9.", "0.10.", "0.11.", "0.12.",
            "0.13.", "0.14.", "0.15.", "0.16.", "0.17.", "0.18.", "0.19.", "0.20.", "0.21.",
        ],
        "voice-menu" => &["0.1.", "0.2."],
        "shop" => &["0.1.", "0.2.", "0.3."],
        _ => &["0.1."],
    };
    let version = file["spec_version"].as_str().unwrap();
    assert!(
        minors.iter().any(|m| version.starts_with(m)),
        "{spec} spec_version {version}"
    );
    let cases = file["cases"].as_array().unwrap();
    let mut failures = Vec::new();
    for case in cases {
        let id = case["id"].as_str().unwrap();
        let got = run(spec, case["op"].as_str().unwrap(), &case["input"]);
        let expect = &case["expect"];
        let ok = match (&got, expect.get("ok"), expect.get("error")) {
            (Ok(v), Some(want), None) => v == want,
            (Err(e), None, Some(want)) => e.code() == want,
            _ => false,
        };
        let key = format!("{spec}/{id}");
        if let Some((_, instead)) = KNOWN_BAD.iter().find(|(k, _)| *k == key) {
            let instead: Value = serde_json::from_str(instead).unwrap();
            assert!(!ok, "{key} now passes: remove it from KNOWN_BAD");
            assert_eq!(got.as_ref().ok(), Some(&instead), "{key}");
            continue;
        }
        if !ok {
            failures.push(format!("{id}: expected {expect}, got {got:?}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    cases.len()
}

fn compress_dir(input: &Value) -> compress::Dir {
    match input["dir"].as_str().unwrap() {
        "s2c" => compress::Dir::S2C,
        "c2s" => compress::Dir::C2S,
        other => panic!("unknown dir {other}"),
    }
}

#[test]
fn compression_decompress() {
    let n = run_file(
        include_str!("vectors/extensions/compression/decompress.json"),
        "compression",
    );
    assert_eq!(n, 39);
}

#[test]
fn compression_may_compress() {
    let n = run_file(
        include_str!("vectors/extensions/compression/may_compress.json"),
        "compression",
    );
    assert_eq!(n, 19);
}

#[test]
fn extension_packet_hud_policy() {
    let vectors =
        std::fs::read_to_string("tests/vectors/extensions/extension-packet/hud-policy.json")
            .unwrap();
    assert_eq!(run_file(&vectors, "extension-packet"), 5);
}

#[test]
fn hud_policy_datagrams() {
    let first = hex("40011e00ffff040000ffffff");
    let second = hex("40011e00ffff0500000200feff");
    let bad = hex("40011e00ffff010001");
    let other = hex("40011c00ffff0000");
    let policy = HudPolicy {
        version: 0,
        pack_slots: 1023,
        personal_styles: true,
    };
    assert_eq!(hud_policy(false, [&first]), None);
    assert_eq!(hud_policy(true, [&bad, &other]), None);
    assert_eq!(hud_policy(true, [&first, &bad, &other]), Some(policy));
    assert_eq!(
        hud_policy(true, [&first, &second]),
        Some(HudPolicy {
            version: 0,
            pack_slots: 2,
            personal_styles: false
        })
    );
    assert!(matches!(
        Frame::decode(&bad, Via::DATAGRAM),
        Err(ExtError::Malformed(_))
    ));
    assert_eq!(
        Frame::control(Message::HudPolicy(HudPolicy {
            pack_slots: u16::MAX,
            ..policy
        }))
        .encode(Via::DATAGRAM)
        .unwrap(),
        hex("40011e00ffff040000ff0301")
    );
    assert_eq!(
        Frame::decode(&hex("40012400ffff0000"), Via::DATAGRAM)
            .unwrap_err()
            .code(),
        "unknown_msg"
    );
}

#[test]
fn extension_packet_staff_levels() {
    let n = run_file(
        include_str!("vectors/extensions/extension-packet/staff-levels.json"),
        "extension-packet",
    );
    assert_eq!(n, 16);
}

fn staff(pid: u16, level: u8) -> StaffEntry {
    StaffEntry { pid, level }
}

fn staff_body(f: &Frame) -> &StaffLevels {
    match &f.message {
        Message::StaffLevels(m) => m,
        other => panic!("not STAFF_LEVELS: {other:?}"),
    }
}

#[test]
fn staff_levels_split() {
    // An empty full list is one empty full frame; an empty update is none.
    let empty = split_staff_levels(&[], true, 480).unwrap();
    assert_eq!(empty.len(), 1);
    assert!(staff_body(&empty[0]).full && staff_body(&empty[0]).entries.is_empty());
    assert_eq!(
        empty[0].encode(Via::DATAGRAM).unwrap(),
        hex("40011f00ffff040000010000")
    );
    assert!(split_staff_levels(&[], false, 480).unwrap().is_empty());

    // The worked example fits one frame.
    let one = split_staff_levels(&[staff(5, 3), staff(42, 1)], true, 480).unwrap();
    assert_eq!(
        one.iter()
            .map(|f| f.encode(Via::DATAGRAM).unwrap())
            .collect::<Vec<_>>(),
        vec![hex("40011f00ffff0a00000102000500032a0001")]
    );

    // 12 bytes before the entries, 3 per entry: a 21-byte frame holds 3.
    let list: Vec<StaffEntry> = (1..=7).map(|p| staff(p, 1)).collect();
    let frames = split_staff_levels(&list, true, 21).unwrap();
    assert_eq!(frames.len(), 3);
    let mut client = StaffList::new();
    client.enter();
    for (i, f) in frames.iter().enumerate() {
        let bytes = f.encode(Via::Datagram { max_frame: 21 }).unwrap();
        assert!(bytes.len() <= 21);
        assert_eq!(staff_body(f).full, i == 0);
        assert!(client.apply_datagram(&bytes, 21));
    }
    assert_eq!(client.iter().count(), 7);
    let updates = split_staff_levels(&list, false, 21).unwrap();
    assert!(updates.iter().all(|f| !staff_body(f).full));

    // A frame too small for one entry, a bad level or a pid twice.
    assert_eq!(
        split_staff_levels(&[staff(1, 1)], true, 12),
        Err(ExtError::Oversize)
    );
    assert!(matches!(
        split_staff_levels(&[staff(1, 4)], true, 480),
        Err(ExtError::Malformed(_))
    ));
    assert!(matches!(
        split_staff_levels(&[staff(1, 1), staff(1, 2)], false, 480),
        Err(ExtError::Malformed(_))
    ));
}

#[test]
fn staff_list_tags() {
    let mut list = StaffList::new();
    list.apply(&StaffLevels {
        version: 0,
        full: true,
        entries: vec![staff(5, 3), staff(9, 2), staff(42, 1)],
    });
    assert_eq!(
        (list.tag(5), list.tag(9), list.tag(42), list.tag(1)),
        (Some('Z'), Some('S'), Some('M'), None)
    );
    list.leave(9);
    assert_eq!(list.level(9), 0);
    list.enter();
    assert_eq!(list.iter().count(), 0);
    assert!(!list.apply_datagram(
        &hex("40011e00ffff040000bf0301"),
        oss_proto::ext::DEFAULT_FRAME_LIMIT
    ));
    // a hand-built level above 3 is ignored
    list.apply(&StaffLevels {
        version: 0,
        full: false,
        entries: vec![staff(7, 9)],
    });
    assert_eq!(list.level(7), 0);
}

/// Frames split for a granted `max_datagram` are bigger than the default
/// limit: a client applies them within its session's limit.
#[test]
fn staff_levels_above_default_limit() {
    let max_frame = 1400 - oss_proto::ext::DATAGRAM_OVERHEAD;
    let list: Vec<StaffEntry> = (1..=300).map(|p| staff(p, 2)).collect();
    let frames = split_staff_levels(&list, true, max_frame).unwrap();
    assert_eq!(frames.len(), 1);
    let bytes = frames[0].encode(Via::Datagram { max_frame }).unwrap();
    assert!(bytes.len() > oss_proto::ext::DEFAULT_FRAME_LIMIT);
    let mut client = StaffList::new();
    client.enter();
    assert!(!client.apply_datagram(&bytes, oss_proto::ext::DEFAULT_FRAME_LIMIT));
    assert!(client.apply_datagram(&bytes, max_frame));
    assert_eq!(client.iter().count(), 300);
    assert!(client.iter().all(|(_, level)| level == 2));
}

#[test]
fn extension_packet_decode() {
    let n = run_file(
        include_str!("vectors/extensions/extension-packet/decode.json"),
        "extension-packet",
    );
    // 0.20.0 added 5: CUE on a pack and on control, and pack_cues in CAPS
    // and CAPS_ACK.
    // 0.21.0 added 34: PACK_LOCATION, PACK_HAVE, want_flags, and pack_http in
    // CAPS and CAPS_ACK.
    assert_eq!(n, 212);
}

#[test]
fn pack_cues_bodies() {
    let n = run_file(
        include_str!("vectors/extensions/pack-cues/cue.json"),
        "pack-cues",
    );
    assert_eq!(n, 26);
}

#[test]
fn extension_packet_encode() {
    let n = run_file(
        include_str!("vectors/extensions/extension-packet/encode.json"),
        "extension-packet",
    );
    // 0.20.0 added 1: pack_cues in CAPS.
    // 0.21.0 added 5: PACK_WANT with no_location, PACK_LOCATION (and a refused
    // URL), PACK_HAVE, and pack_http in CAPS.
    assert_eq!(n, 62);
}

#[test]
fn extension_packet_handshake() {
    let n = run_file(
        include_str!("vectors/extensions/extension-packet/handshake.json"),
        "extension-packet",
    );
    // 0.20.0 added 2: pack_cues granted, and not offered.
    // 0.21.0 added 2: pack_http granted, and not offered.
    assert_eq!(n, 24);
}

#[test]
fn extension_packet_pack_location() {
    let n = run_file(
        include_str!("vectors/extensions/extension-packet/pack-location.json"),
        "extension-packet",
    );
    // 0.21.0: what a client does with a frame after its PACK_WANT, and with
    // its fetch of the mirror URL.
    assert_eq!(n, 24);
}

#[test]
fn extension_packet_mirror_hold() {
    let n = run_file(
        include_str!("vectors/extensions/extension-packet/mirror-hold.json"),
        "extension-packet",
    );
    // 0.21.0: the server counting a mirrored pack for arena entry.
    assert_eq!(n, 11);
}

#[test]
fn extension_packet_transport() {
    let n = run_file(
        include_str!("vectors/extensions/extension-packet/transport.json"),
        "extension-packet",
    );
    assert_eq!(n, 7);
}

#[test]
fn extension_packet_pack_list() {
    let n = run_file(
        include_str!("vectors/extensions/extension-packet/pack-list.json"),
        "extension-packet",
    );
    assert_eq!(n, 14);
}

#[test]
fn extension_packet_pack_signatures() {
    let n = run_file(
        include_str!("vectors/extensions/extension-packet/pack-signatures.json"),
        "extension-packet",
    );
    assert_eq!(n, 14);
}

#[test]
fn position_rate_thin() {
    let n = run_file(
        include_str!("vectors/extensions/position-rate/thin.json"),
        "position-rate",
    );
    assert_eq!(n, 8);
}

#[test]
fn voice_menu_messages() {
    let n = run_file(
        include_str!("vectors/extensions/voice-menu/messages.json"),
        "voice-menu",
    );
    assert_eq!(n, 43);
}

#[test]
fn shop_messages() {
    let n = run_file(
        include_str!("vectors/extensions/shop/messages.json"),
        "shop",
    );
    // 0.3.0 added 16: item keys in CATALOG.
    assert_eq!(n, 83);
}

#[test]
fn shop_handle_rules() {
    let n = run_file(include_str!("vectors/extensions/shop/handle.json"), "shop");
    assert_eq!(n, 32);
}

#[test]
fn shop_rewards() {
    let n = run_file(include_str!("vectors/extensions/shop/rewards.json"), "shop");
    assert_eq!(n, 23);
}

#[test]
fn shop_handle_with_exp() {
    let n = run_file(
        include_str!("vectors/extensions/shop/handle-exp.json"),
        "shop",
    );
    assert_eq!(n, 3);
}

#[test]
fn voice_menu_phrases() {
    let n = run_voice_table_file(include_str!("vectors/extensions/voice-menu/phrases.json"));
    assert_eq!(n, 27);
}

#[test]
fn voice_menu_square() {
    let n = run_voice_table_file(include_str!("vectors/extensions/voice-menu/square.json"));
    assert_eq!(n, 5);
}

#[test]
fn positions_ext_decode() {
    let n = run_file(
        include_str!("vectors/extensions/positions-ext/decode.json"),
        "positions-ext",
    );
    assert_eq!(n, 34);
}

#[test]
fn positions_ext_encode() {
    let n = run_file(
        include_str!("vectors/extensions/positions-ext/encode.json"),
        "positions-ext",
    );
    assert_eq!(n, 19);
}

/// Every `KNOWN_BAD` entry names a case that is still in the vendored files,
/// so an entry cannot outlive its case unnoticed.
#[test]
fn known_bad_cases_exist() {
    let files = [
        include_str!("vectors/extensions/tile-layer/messages.json"),
        include_str!("vectors/extensions/extension-packet/decode.json"),
    ];
    for (key, _) in KNOWN_BAD {
        let found = files.iter().any(|text| {
            let file: Value = serde_json::from_str(text).unwrap();
            file["cases"].as_array().unwrap().iter().any(|c| {
                format!(
                    "{}/{}",
                    file["spec"].as_str().unwrap(),
                    c["id"].as_str().unwrap()
                ) == *key
            })
        });
        assert!(found, "{key} is in KNOWN_BAD but no vendored case has it");
    }
}

#[test]
fn commands_messages() {
    let n = run_file(
        include_str!("vectors/extensions/commands/messages.json"),
        "commands",
    );
    assert_eq!(n, 38);
}

#[test]
fn commands_encode() {
    let n = run_file(
        include_str!("vectors/extensions/commands/encode.json"),
        "commands",
    );
    assert_eq!(n, 4);
}

#[test]
fn commands_answer() {
    let n = run_file(
        include_str!("vectors/extensions/commands/answer.json"),
        "commands",
    );
    assert_eq!(n, 4);
}

/// Every successful `CMD_LIST` decode vector re-encodes to the same bytes,
/// apart from trailing bytes and reserved target bits the decoder drops.
#[test]
fn commands_decoded_vectors_re_encode() {
    let file: Value =
        serde_json::from_str(include_str!("vectors/extensions/commands/messages.json")).unwrap();
    for case in file["cases"].as_array().unwrap() {
        if case["input"]["msg"] != "cmd_list" || case["expect"].get("ok").is_none() {
            continue;
        }
        let bytes = hex(case["input"]["body_hex"].as_str().unwrap());
        let list = CmdList::decode(&bytes).unwrap();
        let mut again = Vec::new();
        list.encode(&mut again).unwrap();
        assert_eq!(CmdList::decode(&again).unwrap(), list, "{}", case["id"]);
    }
}

#[test]
fn tile_layer_messages() {
    let n = run_file(
        include_str!("vectors/extensions/tile-layer/messages.json"),
        "tile-layer",
    );
    assert_eq!(n, 38);
}

#[test]
fn tile_layer_apply() {
    let n = run_file(
        include_str!("vectors/extensions/tile-layer/apply.json"),
        "tile-layer",
    );
    assert_eq!(n, 13);
}

/// Every successful `TILE_LAYER` decode vector re-encodes to the same bytes,
/// apart from trailing bytes the decoder ignores.
#[test]
fn tile_layer_decoded_vectors_re_encode() {
    let file: Value =
        serde_json::from_str(include_str!("vectors/extensions/tile-layer/messages.json")).unwrap();
    for case in file["cases"].as_array().unwrap() {
        if case["op"] != "decode" || case["expect"].get("ok").is_none() {
            continue;
        }
        let bytes = hex(case["input"]["body_hex"].as_str().unwrap());
        let again = TileLayer::decode(&bytes).unwrap().encode().unwrap();
        assert_eq!(again[..], bytes[..again.len()], "{}", case["id"]);
    }
}

/// Every successful `POS_EXT` decode vector re-encodes to the same bytes,
/// apart from trailing bytes the decoder ignores.
#[test]
fn positions_ext_decoded_vectors_re_encode() {
    let file: Value =
        serde_json::from_str(include_str!("vectors/extensions/positions-ext/decode.json")).unwrap();
    for case in file["cases"].as_array().unwrap() {
        if case["expect"].get("ok").is_none() {
            continue;
        }
        let bytes = hex(case["input"]["bytes_hex"].as_str().unwrap());
        let msg = PosExt::decode(&bytes).unwrap();
        let again = msg.encode().unwrap();
        assert_eq!(again[..], bytes[..again.len()], "{}", case["id"]);
    }
}

/// Every successful decode vector re-encodes to the same bytes.
#[test]
fn decoded_vectors_re_encode() {
    let file: Value = serde_json::from_str(include_str!(
        "vectors/extensions/extension-packet/decode.json"
    ))
    .unwrap();
    for case in file["cases"].as_array().unwrap() {
        if case["expect"].get("ok").is_none() {
            continue;
        }
        let input = &case["input"];
        let bytes = hex(input["bytes_hex"].as_str().unwrap());
        let frame = Frame::decode(&bytes, via(input)).unwrap();
        // Decoding drops what a re-encode cannot restore: bytes after a
        // body's last field, unknown capabilities, unknown ids in a list.
        if let Ok(again) = frame.encode(via(input)) {
            assert_eq!(
                Frame::decode(&again, via(input)).unwrap(),
                frame,
                "{}",
                case["id"]
            );
        }
    }
}

fn bots_entry_json(b: &BotEntry) -> Value {
    let mut v = json!({
        "state": b.state.name(),
        "ship": b.ship,
        "behaviour": b.behaviour.name(),
        "team": b.team,
        "priority": b.priority,
        "name": b.name,
    });
    bots_play_json(&mut v, b.skill, b.senses);
    if let Some(f) = b.fill {
        v["fill"] = json!(f);
    }
    v
}

/// Adds `skill` and `senses` when they are there.
fn bots_play_json(v: &mut Value, skill: Option<Skill>, senses: Option<Senses>) {
    if let Some(k) = skill {
        v["skill"] = json!(k.name());
    }
    if let Some(s) = senses {
        v["senses"] = json!(s.name());
    }
}

/// `skill` and `senses` from a message; a name the spec doesn't have is a
/// value encoding refuses as `malformed`.
fn bots_play_from(v: &Value) -> Result<(Option<Skill>, Option<Senses>), BotsError> {
    let skill = match v.get("skill") {
        None => None,
        Some(k) => {
            Some(Skill::from_name(k.as_str().unwrap()).ok_or(BotsError::Malformed("skill"))?)
        }
    };
    let senses = match v.get("senses") {
        None => None,
        Some(s) => {
            Some(Senses::from_name(s.as_str().unwrap()).ok_or(BotsError::Malformed("senses"))?)
        }
    };
    Ok((skill, senses))
}

fn bots_request_name(t: u8) -> &'static str {
    match t {
        bots::kind::LIST_REQ => "list_req",
        bots::kind::ADD_REQ => "add_req",
        bots::kind::REMOVE_REQ => "remove_req",
        bots::kind::REMOVE_ALL_REQ => "remove_all_req",
        bots::kind::SET_REQ => "set_req",
        bots::kind::MATCH_REQ => "match_req",
        other => panic!("request byte {other} decoded"),
    }
}

fn bots_json(m: &BotsMessage) -> Value {
    match m {
        BotsMessage::ListReq => json!({ "msg": "list_req" }),
        BotsMessage::AddReq {
            ship,
            behaviour,
            team,
            priority,
            name,
            route,
            region,
            skill,
            senses,
        } => {
            let mut v = json!({
                "msg": "add_req", "ship": ship, "behaviour": behaviour.name(), "team": team,
                "priority": priority, "name": name
            });
            if let Some(r) = route {
                v["route"] = json!(r.iter().map(|&(x, y)| json!([x, y])).collect::<Vec<_>>());
            }
            if let Some(r) = region {
                v["region"] = json!(r);
            }
            bots_play_json(&mut v, *skill, *senses);
            v
        }
        BotsMessage::RemoveReq { name } => json!({ "msg": "remove_req", "name": name }),
        BotsMessage::RemoveAllReq => json!({ "msg": "remove_all_req" }),
        BotsMessage::SetReq {
            name,
            team,
            priority,
            skill,
            senses,
        } => {
            let mut v =
                json!({ "msg": "set_req", "name": name, "team": team, "priority": priority });
            bots_play_json(&mut v, *skill, *senses);
            v
        }
        BotsMessage::MatchReq { team, size } => {
            json!({ "msg": "match_req", "team": team, "size": size })
        }
        BotsMessage::List {
            manage,
            max,
            senses,
            fill_teams,
            bots,
            matches,
        } => json!({
            "msg": "list", "manage": manage, "max": max,
            "senses": { "default": senses.default.name(), "machine": senses.machine },
            "fill_teams": fill_teams,
            "bots": bots.iter().map(bots_entry_json).collect::<Vec<_>>(),
            "matches": matches
                .iter()
                .map(|m| json!({ "team": m.team, "size": m.size }))
                .collect::<Vec<_>>(),
        }),
        BotsMessage::Result {
            request,
            code,
            seconds,
        } => {
            let mut v =
                json!({ "msg": "result", "request": bots_request_name(*request), "code": code });
            if let Some(s) = seconds {
                v["seconds"] = json!(s);
            }
            v
        }
    }
}

fn bots_from(v: &Value) -> Result<BotsMessage, BotsError> {
    let s = |k: &str| v[k].as_str().unwrap().to_owned();
    let behaviour = |v: &Value| Behaviour::from_name(v["behaviour"].as_str().unwrap()).unwrap();
    let play = || bots_play_from(v);
    Ok(match v["msg"].as_str().unwrap() {
        "list_req" => BotsMessage::ListReq,
        "add_req" => BotsMessage::AddReq {
            ship: num(&v["ship"]),
            behaviour: behaviour(v),
            team: num(&v["team"]),
            priority: num(&v["priority"]),
            name: s("name"),
            route: v.get("route").map(|r| {
                r.as_array()
                    .unwrap()
                    .iter()
                    .map(|p| (num(&p[0]), num(&p[1])))
                    .collect()
            }),
            region: v.get("region").map(|r| r.as_str().unwrap().to_owned()),
            skill: play()?.0,
            senses: play()?.1,
        },
        "remove_req" => BotsMessage::RemoveReq { name: s("name") },
        "remove_all_req" => BotsMessage::RemoveAllReq,
        "set_req" => BotsMessage::SetReq {
            name: s("name"),
            team: num(&v["team"]),
            priority: num(&v["priority"]),
            skill: play()?.0,
            senses: play()?.1,
        },
        "match_req" => BotsMessage::MatchReq {
            team: num(&v["team"]),
            size: num(&v["size"]),
        },
        "list" => BotsMessage::List {
            manage: v["manage"].as_bool().unwrap(),
            max: num(&v["max"]),
            senses: match v.get("senses") {
                None => ArenaSenses::default(),
                Some(a) => ArenaSenses {
                    default: Senses::from_name(a["default"].as_str().unwrap())
                        .ok_or(BotsError::Malformed("senses"))?,
                    machine: a["machine"].as_bool().unwrap(),
                },
            },
            fill_teams: v.get("fill_teams").is_some_and(|f| f.as_bool().unwrap()),
            bots: v["bots"]
                .as_array()
                .unwrap()
                .iter()
                .map(|b| {
                    let (skill, senses) = bots_play_from(b)?;
                    Ok(BotEntry {
                        state: BotState::from_name(b["state"].as_str().unwrap()).unwrap(),
                        ship: num(&b["ship"]),
                        behaviour: behaviour(b),
                        team: num(&b["team"]),
                        priority: num(&b["priority"]),
                        name: b["name"].as_str().unwrap().to_owned(),
                        skill,
                        senses,
                        fill: b.get("fill").map(|f| f.as_bool().unwrap()),
                    })
                })
                .collect::<Result<_, BotsError>>()?,
            matches: v["matches"]
                .as_array()
                .unwrap()
                .iter()
                .map(|m| MatchSize {
                    team: num(&m["team"]),
                    size: num(&m["size"]),
                })
                .collect(),
        },
        "result" => BotsMessage::Result {
            request: match v["request"].as_str().unwrap() {
                "list_req" => bots::kind::LIST_REQ,
                "add_req" => bots::kind::ADD_REQ,
                "remove_req" => bots::kind::REMOVE_REQ,
                "remove_all_req" => bots::kind::REMOVE_ALL_REQ,
                "set_req" => bots::kind::SET_REQ,
                "match_req" => bots::kind::MATCH_REQ,
                other => panic!("unknown request {other}"),
            },
            code: num(&v["code"]),
            seconds: v.get("seconds").map(num),
        },
        other => panic!("unknown bots msg {other}"),
    })
}

fn bots_op(op: &str, input: &Value) -> Result<Value, BotsError> {
    Ok(match op {
        "decode" => bots_json(&BotsMessage::decode(&hex(input["payload_hex"]
            .as_str()
            .unwrap()))?),
        "encode" => json!({ "payload_hex": to_hex(&bots_from(&input["message"])?.encode()?) }),
        "check_name" => {
            let name = input["name"].as_str().unwrap();
            bots::check_name(name)?;
            json!({ "name": name })
        }
        "who_plays" => {
            let team_map = |k: &str| -> Vec<(u16, u32)> {
                input[k]
                    .as_object()
                    .unwrap()
                    .iter()
                    .map(|(t, n)| (t.parse().unwrap(), num(n)))
                    .collect()
            };
            let matches = team_map("matches");
            let pilots = team_map("pilots");
            let list = input["bots"].as_array().unwrap();
            let seats: Vec<Seat> = list
                .iter()
                .map(|b| Seat {
                    team: num(&b["team"]),
                    priority: num(&b["priority"]),
                })
                .collect();
            let play = bots::who_plays(
                &seats,
                |t| matches.iter().find(|m| m.0 == t).map(|m| m.1 as u8),
                |t| pilots.iter().find(|p| p.0 == t).map_or(0, |p| p.1),
            );
            let names = |want: bool| -> Vec<Value> {
                list.iter()
                    .zip(&play)
                    .filter(|(_, p)| **p == want)
                    .map(|(b, _)| b["name"].clone())
                    .collect()
            };
            json!({ "play": names(true), "wait": names(false) })
        }
        "room" => {
            let limits = Limits {
                arena_limit: num(&input["arena_limit"]),
                zone_limit: num(&input["zone_limit"]),
                player_limit: input["player_limit"].as_u64().map(|v| v as u16),
                arena_bots: num(&input["arena_bots"]),
                zone_bots: num(&input["zone_bots"]),
                player_bots: num(&input["player_bots"]),
            };
            let r = match (input.get("arena_fill"), input.get("zone_fill")) {
                (None, None) => bots::room(limits),
                (a, z) => bots::room_with_fill(
                    limits,
                    FillCount {
                        arena: a.map_or(0, num),
                        zone: z.map_or(0, num),
                    },
                ),
            };
            json!({ "max": r.max, "add": r.add })
        }
        "fill" => {
            let team_map = |k: &str| -> Vec<(u16, u32)> {
                input[k]
                    .as_object()
                    .unwrap()
                    .iter()
                    .map(|(t, n)| (t.parse().unwrap(), num(n)))
                    .collect()
            };
            let matches: Vec<MatchSize> = team_map("matches")
                .into_iter()
                .map(|(team, size)| MatchSize {
                    team,
                    size: size as u8,
                })
                .collect();
            let pilots = team_map("pilots");
            let added = input["bots"].as_array().unwrap();
            let seats: Vec<Seat> = added
                .iter()
                .map(|b| Seat {
                    team: num(&b["team"]),
                    priority: num(&b["priority"]),
                })
                .collect();
            let fills = input["fill_bots"].as_array().unwrap();
            let fill_bots: Vec<FillBot> = fills
                .iter()
                .map(|f| FillBot {
                    team: num(&f["team"]),
                    state: BotState::from_name(f["state"].as_str().unwrap()).unwrap(),
                })
                .collect();
            let r = bots::fill(
                input["fill_teams"].as_bool().unwrap(),
                &seats,
                &fill_bots,
                &matches,
                &pilots,
                FillLimits {
                    arena_limit: num(&input["arena_limit"]),
                    zone_limit: num(&input["zone_limit"]),
                    zone_other: num(&input["zone_other"]),
                },
            );
            let names = |want: bool| -> Vec<Value> {
                added
                    .iter()
                    .zip(&r.play)
                    .filter(|(_, p)| **p == want)
                    .map(|(b, _)| b["name"].clone())
                    .collect()
            };
            let doing = |what: FillAction| -> Vec<Value> {
                fills
                    .iter()
                    .zip(&r.actions)
                    .filter(|(_, a)| **a == what)
                    .map(|(f, _)| f["name"].clone())
                    .collect()
            };
            let by_team = |list: &[(u16, u16)]| -> Value {
                Value::Object(
                    list.iter()
                        .map(|(t, n)| (t.to_string(), json!(n)))
                        .collect(),
                )
            };
            json!({
                "play": names(true), "wait": names(false), "fill": by_team(&r.teams),
                "leave": doing(FillAction::Leave), "back": doing(FillAction::Back),
                "remove": doing(FillAction::Remove), "add": by_team(&r.add),
            })
        }
        other => panic!("unknown bots op {other}"),
    })
}

/// Runs a `bots` vector file, returning its number of cases.
fn run_bots_file(text: &str) -> usize {
    let file: Value = serde_json::from_str(text).unwrap();
    assert_eq!(file["spec"], "bots");
    let version = file["spec_version"].as_str().unwrap();
    assert!(
        ["0.2.", "0.3.", "0.4.", "0.5."]
            .iter()
            .any(|v| version.starts_with(v)),
        "{version}"
    );
    let cases = file["cases"].as_array().unwrap();
    let mut failures = Vec::new();
    for case in cases {
        let got = bots_op(case["op"].as_str().unwrap(), &case["input"]);
        let expect = &case["expect"];
        let ok = match (&got, expect.get("ok"), expect.get("error")) {
            (Ok(v), Some(want), None) => v == want,
            (Err(e), None, Some(want)) => e.code() == want,
            _ => false,
        };
        if !ok {
            failures.push(format!("{}: expected {expect}, got {got:?}", case["id"]));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    cases.len()
}

#[test]
fn bots_messages() {
    let n = run_bots_file(include_str!("vectors/extensions/bots/messages.json"));
    assert_eq!(n, 212);
}

#[test]
fn bots_names() {
    let n = run_bots_file(include_str!("vectors/extensions/bots/names.json"));
    assert_eq!(n, 15);
}

#[test]
fn bots_who_plays() {
    let n = run_bots_file(include_str!("vectors/extensions/bots/who-plays.json"));
    assert_eq!(n, 12);
}

#[test]
fn bots_room() {
    let n = run_bots_file(include_str!("vectors/extensions/bots/room.json"));
    assert_eq!(n, 18);
}

#[test]
fn bots_fill() {
    let n = run_bots_file(include_str!("vectors/extensions/bots/fill.json"));
    assert_eq!(n, 24);
}

#[test]
fn pack_settings_messages() {
    let n = run_file(
        include_str!("vectors/extensions/pack-settings/messages.json"),
        "pack-settings",
    );
    assert_eq!(n, 41);
}

#[test]
fn pack_settings_entries() {
    let n = run_file(
        include_str!("vectors/extensions/pack-settings/entries.json"),
        "pack-settings",
    );
    assert_eq!(n, 25);
}

#[test]
fn pack_settings_chunks() {
    let n = run_file(
        include_str!("vectors/extensions/pack-settings/chunks.json"),
        "pack-settings",
    );
    assert_eq!(n, 25);
}

#[test]
fn pack_settings_writes() {
    let n = run_file(
        include_str!("vectors/extensions/pack-settings/writes.json"),
        "pack-settings",
    );
    assert_eq!(n, 18);
}

// ---- banners (spec page `banners`) ----

fn frames_json(frames: &[banners::FrameBytes]) -> Value {
    Value::Array(frames.iter().map(|f| json!(to_hex(f))).collect())
}

fn frames_from(v: &Value) -> Vec<banners::FrameBytes> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|f| hex(f.as_str().unwrap()).try_into().unwrap())
        .collect()
}

fn part_json(m: &mut Map<String, Value>, p: &Part) {
    m.insert("form".into(), json!("frames"));
    m.insert("hold".into(), json!(p.hold));
    m.insert("count".into(), json!(p.count));
    m.insert("first".into(), json!(p.first));
    m.insert("frames".into(), frames_json(&p.frames));
}

fn part_from(v: &Value, pid: u16) -> Part {
    Part {
        pid,
        version: num(&v["version"]),
        hold: num(&v["hold"]),
        count: num(&v["count"]),
        first: num(&v["first"]),
        frames: frames_from(&v["frames"]),
    }
}

fn options_json(m: &mut Map<String, Value>, o: &Options) {
    m.insert("max_frames".into(), json!(o.max_frames));
    m.insert("animated".into(), json!(o.animated));
    m.insert("chat".into(), json!(o.chat));
    m.insert("over_ship".into(), json!(o.over_ship));
}

fn banner_seq_json(b: &BannerSeq) -> Value {
    let mut m = Map::new();
    m.insert("msg".into(), json!("seq"));
    match b {
        BannerSeq::None { pid, version } => {
            m.insert("pid".into(), json!(pid));
            m.insert("version".into(), json!(version));
            m.insert("form".into(), json!("none"));
        }
        BannerSeq::Part(p) => {
            m.insert("pid".into(), json!(p.pid));
            m.insert("version".into(), json!(p.version));
            part_json(&mut m, p);
        }
        BannerSeq::Pack {
            pid,
            version,
            pack_idx,
            banner_id,
        } => {
            m.insert("pid".into(), json!(pid));
            m.insert("version".into(), json!(version));
            m.insert("form".into(), json!("pack"));
            m.insert("pack_idx".into(), json!(pack_idx));
            m.insert("banner_id".into(), json!(banner_id));
        }
        BannerSeq::Options(o) => {
            m.insert("pid".into(), json!(banners::OPTIONS_PID));
            m.insert("version".into(), json!(0));
            m.insert("form".into(), json!("options"));
            options_json(&mut m, o);
        }
    }
    Value::Object(m)
}

fn banner_set_json(b: &BannerSeqSet) -> Value {
    let mut m = Map::new();
    m.insert("msg".into(), json!("set"));
    match b {
        BannerSeqSet::None { version } => {
            m.insert("version".into(), json!(version));
            m.insert("form".into(), json!("none"));
        }
        BannerSeqSet::Part(p) => {
            m.insert("version".into(), json!(p.version));
            part_json(&mut m, p);
        }
    }
    Value::Object(m)
}

/// Encodes an `encode` case's message: a form the message doesn't take is
/// `malformed`, as decoding says.
fn banner_encode(v: &Value) -> Result<Vec<u8>, BannerError> {
    let form = v["form"].as_str().unwrap();
    if v["msg"] == "set" {
        return match form {
            "none" => BannerSeqSet::None {
                version: num(&v["version"]),
            }
            .encode(),
            "frames" => BannerSeqSet::Part(part_from(v, 0)).encode(),
            _ => Err(BannerError::Malformed("form")),
        };
    }
    let pid: u16 = num(&v["pid"]);
    let version: u8 = num(&v["version"]);
    match form {
        "none" => BannerSeq::None { pid, version }.encode(),
        "frames" => BannerSeq::Part(part_from(v, pid)).encode(),
        "pack" => BannerSeq::Pack {
            pid,
            version,
            pack_idx: num(&v["pack_idx"]),
            banner_id: num(&v["banner_id"]),
        }
        .encode(),
        "options" => BannerSeq::Options(Options {
            max_frames: num(&v["max_frames"]),
            animated: v["animated"].as_bool().unwrap(),
            chat: v["chat"].as_bool().unwrap(),
            over_ship: v["over_ship"].as_bool().unwrap(),
        })
        .encode(),
        f => panic!("unknown form {f}"),
    }
}

fn banners_op(op: &str, input: &Value) -> Result<Value, BannerError> {
    Ok(match op {
        "decode" => {
            let body = hex(input["body_hex"].as_str().unwrap());
            if input["msg"] == "set" {
                banner_set_json(&BannerSeqSet::decode(&body)?)
            } else {
                banner_seq_json(&BannerSeq::decode(&body)?)
            }
        }
        "encode" => json!({ "body_hex": to_hex(&banner_encode(&input["message"])?) }),
        "assemble" => {
            let mut asm = BannerAssembler::default();
            for b in input["bodies"].as_array().unwrap() {
                asm.push(&BannerSeq::decode(&hex(b.as_str().unwrap()))?)?;
            }
            let players: Vec<Value> = asm
                .pids()
                .map(|pid| {
                    let mut m = Map::new();
                    m.insert("pid".into(), json!(pid));
                    match asm.shown(pid).unwrap() {
                        Shown::None => {
                            m.insert("form".into(), json!("none"));
                        }
                        Shown::Frames { hold, frames } => {
                            m.insert("form".into(), json!("frames"));
                            m.insert("hold".into(), json!(hold));
                            m.insert("frames".into(), frames_json(frames));
                        }
                        Shown::Pack {
                            pack_idx,
                            banner_id,
                        } => {
                            m.insert("form".into(), json!("pack"));
                            m.insert("pack_idx".into(), json!(pack_idx));
                            m.insert("banner_id".into(), json!(banner_id));
                        }
                    }
                    m.insert("pending".into(), json!(asm.pending(pid)));
                    Value::Object(m)
                })
                .collect();
            let options = asm.options().map_or(Value::Null, |o| {
                let mut m = Map::new();
                options_json(&mut m, &o);
                Value::Object(m)
            });
            json!({ "options": options, "players": players })
        }
        "frame_at" => {
            let (hold, count) = (
                input["hold"].as_i64().unwrap(),
                input["count"].as_i64().unwrap(),
            );
            let t = input["t_ms"].as_i64().unwrap();
            let (Ok(hold), Ok(count), Ok(t)) =
                (u8::try_from(hold), u8::try_from(count), u64::try_from(t))
            else {
                return Err(BannerError::Malformed("out of range"));
            };
            json!({ "frame": banners::frame_at(hold, count, t)? })
        }
        other => panic!("unknown banners op {other}"),
    })
}

fn run_banners_file(text: &str) -> usize {
    let file: Value = serde_json::from_str(text).unwrap();
    assert_eq!(file["spec"], "banners");
    let version = file["spec_version"].as_str().unwrap();
    assert!(version.starts_with("0.1."), "{version}");
    let cases = file["cases"].as_array().unwrap();
    let mut failures = Vec::new();
    for case in cases {
        let got = banners_op(case["op"].as_str().unwrap(), &case["input"]);
        let expect = &case["expect"];
        let ok = match (&got, expect.get("ok"), expect.get("error")) {
            (Ok(v), Some(want), None) => v == want,
            (Err(e), None, Some(want)) => e.code() == want,
            _ => false,
        };
        if !ok {
            failures.push(format!("{}: expected {expect}, got {got:?}", case["id"]));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    cases.len()
}

#[test]
fn banners_messages() {
    let n = run_banners_file(include_str!("vectors/extensions/banners/messages.json"));
    assert_eq!(n, 37);
}

#[test]
fn banners_assemble() {
    let n = run_banners_file(include_str!("vectors/extensions/banners/assemble.json"));
    assert_eq!(n, 12);
}

#[test]
fn banners_frame_at() {
    let n = run_banners_file(include_str!("vectors/extensions/banners/frame-at.json"));
    assert_eq!(n, 11);
}

/// No prefix of any banners vector body panics, in either message.
#[test]
fn banners_truncations_never_panic() {
    for name in ["messages", "assemble"] {
        let text = match name {
            "messages" => include_str!("vectors/extensions/banners/messages.json"),
            _ => include_str!("vectors/extensions/banners/assemble.json"),
        };
        let file: Value = serde_json::from_str(text).unwrap();
        for case in file["cases"].as_array().unwrap() {
            let bodies: Vec<&str> = match case["input"].get("bodies") {
                Some(b) => b
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|v| v.as_str().unwrap())
                    .collect(),
                None => case["input"]["body_hex"].as_str().into_iter().collect(),
            };
            for body in bodies {
                let body = hex(body);
                for cut in 0..=body.len() {
                    let _ = BannerSeq::decode(&body[..cut]);
                    let _ = BannerSeqSet::decode(&body[..cut]);
                }
            }
        }
    }
}
