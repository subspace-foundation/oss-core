//! Quest and world event files: `server/quests/<id>.quest.toml`.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use super::fields::*;
use super::npc::{format_check, hooks, id_check};
use super::{File, Pack, Problem, QuestSummary, R, kw, run_file};
use crate::value::Value;

fn empty_list() -> Value {
    Value::List(Vec::new())
}

/// `^party([ \t]*([+*-])[ \t]*([0-9]+))?$` on the text trimmed of spaces and tabs (npc 0.15.0: ASCII only).
fn size_ok(s: &str) -> bool {
    let Some(rest) = s.strip_prefix("party") else {
        return false;
    };
    if rest.is_empty() {
        return true;
    }
    let rest = rest.trim_start_matches([' ', '\t']);
    let Some(rest) = rest.strip_prefix(['+', '*', '-']) else {
        return false;
    };
    let n = rest.trim_start_matches([' ', '\t']);
    let digits = n.trim_start_matches('0');
    is_digits(n)
        && (digits.is_empty() || (digits.len() <= 2 && digits.parse::<u8>().is_ok_and(|n| n <= 16)))
}

// ---------------------------------------------------------------- the quest's own names

#[derive(Clone, Copy)]
enum RefKind {
    Npc,
    Ball,
    Region,
}

impl RefKind {
    fn word(self) -> &'static str {
        match self {
            RefKind::Npc => "NPC ref",
            RefKind::Ball => "ball ref",
            RefKind::Region => "region ref",
        }
    }

    fn pool(self) -> Pool {
        match self {
            RefKind::Npc => Pool::NpcRefs,
            RefKind::Ball => Pool::BallRefs,
            RefKind::Region => Pool::RegionRefs,
        }
    }
}

fn at_ref_check(fl: &mut File, v: &Value, f: &str, kind: RefKind) -> R<Value> {
    let s = text(fl, v, f)?;
    if !is_at_ref(s) {
        return fl.err("bad_id", kw!(f = f, v = s));
    }
    let (s2, fs) = (s.to_string(), f.to_string());
    fl.later(move |fl| {
        if !in_pool(fl, kind.pool(), &s2) {
            return fl.err("unknown_ref", kw!(f = &fs, v = &s2, k = kind.word()));
        }
        Ok(())
    });
    Ok(v.clone())
}

fn at_ref(kind: RefKind) -> Chk {
    ck(move |fl, v, f| at_ref_check(fl, v, f, kind))
}

fn starts_at(v: &Value) -> bool {
    v.as_str().is_some_and(|s| s.starts_with('@'))
}

/// An NPC: an id of the pack's NPCs, or an @ref a spawn action binds.
fn c_npc() -> Chk {
    let r = c_ref("NPC", Pool::Npcs);
    ck(move |fl, v, f| {
        if starts_at(v) {
            at_ref_check(fl, v, f, RefKind::Npc)
        } else {
            r(fl, v, f)
        }
    })
}

/// An area: a place name, a map region, or a region @ref.
fn c_region() -> Chk {
    ck(|fl, v, f| {
        if starts_at(v) {
            return at_ref_check(fl, v, f, RefKind::Region);
        }
        let Some(s) = v.as_str() else {
            return fl.err("wrong_type", kw!(f = f, t = "a place name"));
        };
        place_name(fl, s, f, AREA_KINDS, "an area")
    })
}

/// A point or an area, a point [x, y], or a region @ref.
fn c_spot() -> Chk {
    ck(|fl, v, f| {
        if starts_at(v) {
            return at_ref_check(fl, v, f, RefKind::Region);
        }
        if v.as_list().is_some() {
            return raw_point(fl, v, f, COORD.0, COORD.1, "a point [x, y]");
        }
        let Some(s) = v.as_str() else {
            return fl.err(
                "wrong_type",
                kw!(f = f, t = "a place name or a point [x, y]"),
            );
        };
        place_name(fl, s, f, POINT_KINDS, "a point or an area")
    })
}

fn c_qcondition() -> Chk {
    ck(|fl, v, f| {
        let s = text(fl, v, f)?;
        let refs = match condition_problem(s, Ctx::Quest) {
            Ok(r) => r,
            Err(why) => return fl.err("bad_condition", kw!(f = f, v = s, why = why)),
        };
        for (kind, arg) in refs {
            match kind {
                "script" => needs_hooks(fl, f),
                "items" => item_ref(fl, &arg, f),
                "npc_ref" => refer(fl, &arg, f, "NPC ref", Pool::NpcRefs),
                "region" if arg.starts_with('@') => {
                    refer(fl, &arg, f, "region ref", Pool::RegionRefs)
                }
                "region" if arg != "arena" => resolve_place(fl, &arg, f, AREA_KINDS, "an area"),
                _ => {}
            }
        }
        Ok(v.clone())
    })
}

fn c_size() -> Chk {
    ck(|fl, v, f| {
        if is_int(v) {
            if !v.as_int().is_some_and(|n| (1..=16).contains(&n)) {
                return fl.err("out_of_range", kw!(f = f, lo = 1i64, hi = 16i64));
            }
            return Ok(v.clone());
        }
        let Some(s) = v.as_str() else {
            return fl.err(
                "wrong_type",
                kw!(f = f, t = "a whole number or a size such as \"party + 1\""),
            );
        };
        if !size_ok(s.trim_matches([' ', '\t'])) {
            return fl.err("bad_size", kw!(f = f, v = s));
        }
        Ok(v.clone())
    })
}

/// Binds an @ref: the refs of a file share one namespace and each is bound once.
fn c_def_ref(kind: RefKind, bound: bool) -> Chk {
    ck(move |fl, v, f| {
        let s = id_of(fl, v, f)?;
        let at = format!("@{s}");
        if bound {
            if fl.q.bound.contains(&at) {
                return fl.err("duplicate_id", kw!(f = f, v = &s));
            }
            fl.q.bound.insert(at.clone());
        }
        match kind {
            RefKind::Npc => fl.q.npc_refs.insert(at),
            RefKind::Ball => fl.q.ball_refs.insert(at),
            RefKind::Region => fl.q.region_refs.insert(at),
        };
        Ok(v.clone())
    })
}

// ---------------------------------------------------------------- triggers

const TRIGGERS: &[&str] = &[
    "enter",
    "leave",
    "gate",
    "near",
    "hold",
    "ball_carry",
    "ball_goal",
    "ball_drop",
    "flag_pickup",
    "flag_drop",
    "prize",
    "attach",
    "npc_arrive",
    "npc_hp",
    "npc_death",
    "npc_phase",
    "npc_state",
    "talk",
    "choice",
    "hit_taken",
    "death",
    "kill",
    "ship_change",
    "timer",
    "elapsed",
    "world",
    "signal",
];
const START_TRIGGERS: &[&str] = &[
    "enter",
    "leave",
    "ball_carry",
    "ball_goal",
    "ball_drop",
    "flag_pickup",
    "flag_drop",
    "prize",
    "attach",
    "npc_arrive",
    "npc_hp",
    "npc_death",
    "npc_phase",
    "npc_state",
    "talk",
    "choice",
    "hit_taken",
    "death",
    "kill",
    "ship_change",
    "world",
    "signal",
];
const PRIZES: &[&str] = &[
    "recharge",
    "energy",
    "rotation",
    "stealth",
    "cloak",
    "xradar",
    "warp",
    "guns",
    "bombs",
    "bounce",
    "thrust",
    "speed",
    "full_charge",
    "shutdown",
    "multifire",
    "proximity",
    "super",
    "shields",
    "shrapnel",
    "antiwarp",
    "repel",
    "burst",
    "decoy",
    "thor",
    "multiprize",
    "brick",
    "rocket",
    "portal",
];

/// A dialogue node of a valid NPC file of the pack.
fn node_of(fl: &mut File, npc: &Value, node: &Value, f: &str) {
    let (npc, node, f) = (
        npc.as_str().unwrap_or("").to_string(),
        node.clone(),
        f.to_string(),
    );
    fl.later(move |fl| {
        let nodes: Option<Vec<String>> = fl.pk().npc_data.get(&npc).map(|d| {
            let dl = d.get("dialogue");
            dl.get("node")
                .as_list()
                .unwrap_or(&[])
                .iter()
                .map(|n| crate::value::fmt(n.get("id")))
                .collect()
        });
        let (Some(nodes), Some(node)) = (nodes, node.as_str()) else {
            return Ok(());
        };
        if !nodes.iter().any(|n| n == node) {
            return fl.err(
                "unknown_ref",
                kw!(f = &f, v = node, k = format!("node in \"{npc}\"")),
            );
        }
        Ok(())
    });
}

fn trigger_fields(on: &str) -> Vec<F> {
    let (region, spot, npc) = (c_region(), c_spot(), c_npc());
    let ci = |lo: f64, hi: f64| c_int_r(lo, hi, false);
    match on {
        "enter" | "leave" => vec![fd("region", region).req()],
        "gate" => vec![fd("gates", c_list(region, 1, 32)).req()],
        "near" => vec![
            fd("at", spot),
            fd("npc", npc),
            fd("radius", ci(1.0, 4096.0)).def(200),
        ],
        "hold" => vec![
            fd("region", region).req(),
            fd("seconds", ci(1.0, 3600.0)).req(),
            fd("total", c_bool()).def(false),
        ],
        "ball_carry" => vec![fd("ball", at_ref(RefKind::Ball)), fd("to", region)],
        // npc 0.18.0: ball_goal's at, and ball_drop
        "ball_goal" | "ball_drop" => vec![fd("ball", at_ref(RefKind::Ball)), fd("at", region)],
        "flag_pickup" | "flag_drop" => vec![fd("flag", at_ref(RefKind::Ball)), fd("at", region)],
        "prize" => vec![fd("kind", c_enum(PRIZES))],
        "npc_arrive" => vec![fd("npc", npc).req(), fd("at", spot).req()],
        "npc_hp" => vec![
            fd("npc", npc).req(),
            fd("below", c_num_r(0.0, 1.0, false)),
            fd("above", c_num_r(0.0, 1.0, false)),
        ],
        "npc_death" => vec![fd("npc", npc).req()],
        "npc_phase" => vec![fd("npc", npc).req(), fd("phase", c_id()).req()],
        "npc_state" => vec![fd("npc", npc).req(), fd("state", c_id()).req()],
        "talk" => vec![
            fd("npc", c_ref("NPC", Pool::Npcs)).req(),
            fd("node", c_id()).req(),
        ],
        "choice" => vec![
            fd("npc", c_ref("NPC", Pool::Npcs)).req(),
            fd("node", c_id()).req(),
            fd("option", ci(0.0, 5.0)).req(),
        ],
        "kill" => vec![fd("npc", npc)],
        "ship_change" => vec![fd("ship", ci(1.0, 8.0))],
        "timer" | "signal" => vec![fd("name", c_id()).req()],
        "elapsed" => vec![fd("seconds", ci(1.0, 86400.0)).req()],
        "world" => vec![fd("flag", c_id()).req(), fd("set", c_bool()).def(true)],
        "schedule" => vec![
            fd("every_s", ci(60.0, 604800.0)).req(),
            fd("jitter_s", ci(0.0, 604800.0)).def(0),
            fd("pick_region", c_list(c_region(), 1, 16)),
            fd("ref", c_def_ref(RefKind::Region, true)),
        ],
        _ => vec![],
    }
}

fn trigger_rule(fl: &mut File, v: &Value, out: &Value, f: &str, on: &str) -> R<()> {
    if on == "near" {
        needs_one(fl, v, f, &["at", "npc"])?;
        conflict(fl, v, f, "at", "npc")?;
    }
    if on == "npc_hp" {
        needs_one(fl, v, f, &["below", "above"])?;
        conflict(fl, v, f, "below", "above")?;
    }
    if on == "talk" || on == "choice" {
        node_of(fl, out.get("npc"), out.get("node"), &join(f, "node"));
    }
    Ok(())
}

// ---------------------------------------------------------------- actions

const TELL_TO: &[&str] = &["participants", "arena"];
const ATTITUDES: &[&str] = &["hostile", "neutral", "friendly"];
const BANNER_STYLES: &[&str] = &["info", "quest", "boss"];

fn c_path_name() -> Chk {
    ck(|fl, v, f| match v.as_str() {
        Some(s) => place_name(fl, s, f, PATH_KINDS, "a path"),
        None => fl.err("wrong_type", kw!(f = f, t = "a place name")),
    })
}

fn c_number(lo: usize, hi: usize) -> Chk {
    ck(move |fl, v, f| {
        let s = text(fl, v, f)?;
        if s.len() > 5
            || !is_digits(s)
            || (s.len() > 1 && s.starts_with('0'))
            || !s.parse::<usize>().is_ok_and(|n| (lo..=hi).contains(&n))
        {
            return fl.err("bad_number", kw!(f = f, v = s, lo = lo, hi = hi));
        }
        Ok(v.clone())
    })
}

fn action_fields(doing: &str) -> Vec<F> {
    let (region, spot, npc) = (c_region(), c_spot(), c_npc());
    let ci = |lo: f64, hi: f64| c_int_r(lo, hi, false);
    let item = || {
        ck(|fl, v, f| {
            let s = id_of(fl, v, f)?;
            item_ref(fl, &s, f);
            Ok(v.clone())
        })
    };
    let tell = || fd("to", c_enum(TELL_TO)).def("participants");
    match doing {
        "set_flag" | "clear_flag" | "unlock" => vec![fd("flag", c_id()).req()],
        "give_xp" => vec![
            fd("amount", ci(1.0, 1_000_000.0)).req(),
            fd("once_per_day", c_bool()).def(false),
        ],
        "give_credits" => vec![fd("amount", ci(1.0, 1_000_000.0)).req()],
        "give_item" | "take_item" => {
            vec![fd("item", item()).req(), fd("count", ci(1.0, 100.0)).def(1)]
        }
        "signal" => vec![fd("name", c_id()).req()],
        "spawn" => vec![
            fd("npc", c_ref("NPC", Pool::Npcs)).req(),
            fd("at", spot).req(),
            fd("ref", c_def_ref(RefKind::Npc, true)),
        ],
        "spawn_group" => vec![
            fd("npc", c_ref("NPC", Pool::Npcs)).req(),
            fd("at", spot).req(),
            fd("size", c_size()).def(1),
        ],
        "despawn" => vec![fd("npc", npc).req()],
        "npc_path" => vec![fd("npc", npc).req(), fd("path", c_path_name()).req()],
        "npc_state" => vec![fd("npc", npc).req(), fd("state", c_id()).req()],
        "npc_attitude" => vec![
            fd("npc", npc),
            fd("faction", c_id()),
            fd("attitude", c_enum(ATTITUDES)).req(),
            fd("to", c_enum(&["player", "team", "everyone"])).def("player"),
            fd("for", ci(1.0, 86400.0)),
        ],
        "bark" => vec![
            fd("npc", npc).req(),
            fd("text", c_text_t(1, 200, true)).req(),
        ],
        "bricks" | "clear_bricks" => vec![fd("id", c_path_name()).req()],
        "lvz" => vec![
            fd("show", c_number(0, 32767)),
            fd("hide", c_number(0, 32767)),
            fd("at", spot),
            tell(),
        ],
        "world_flag" => vec![
            fd("flag", c_id()).req(),
            fd("set", c_bool()).def(true),
            fd("for", ci(1.0, 604800.0)),
            fd("until", c_enum(&["next_event"])),
        ],
        "spawn_ball" => vec![
            fd("at", spot).req(),
            fd("ref", c_def_ref(RefKind::Ball, true)),
            fd("lvz", c_number(0, 32767)),
        ],
        "spawn_flag" => vec![
            fd("at", spot).req(),
            fd("ref", c_def_ref(RefKind::Ball, true)),
        ],
        "prize" => vec![fd("kind", c_enum(PRIZES)).req()],
        "warp" => vec![fd("to", region).req()],
        "stage" => vec![fd("to", stage_name()).req()],
        "timer" => vec![
            fd("name", c_id()).req(),
            fd("s", ci(1.0, 86400.0)),
            fd("repeat", c_bool()).def(false),
            fd("stop", c_bool()).def(false),
        ],
        "start" => vec![fd("quest", c_ref("quest", Pool::Quests)).req()],
        "complete" => vec![],
        "fail" => vec![
            fd("text", c_text_t(0, 200, true)).def(""),
            fd("silent", c_bool()).def(false),
        ],
        "banner" => vec![
            fd("text", c_text_t(1, 64, true)).req(),
            fd("style", c_enum(BANNER_STYLES)).def("quest"),
            tell(),
        ],
        "message" => vec![fd("text", c_text_t(1, 200, true)).req(), tell()],
        "sound" => vec![fd("id", c_number(1, 255)).req(), tell()],
        "music" => vec![fd("id", c_id()).req(), tell()],
        "standing" => vec![
            fd("faction", c_id()).req(),
            fd("amount", ci(-1000.0, 1000.0)).req(),
        ],
        "title" => vec![
            fd("id", grant_ref("title")).req(),
            fd("banner", ck(banner_ref)),
        ],
        "look" => vec![fd("id", grant_ref("look")).req()],
        "grant_banner" => vec![fd("banner", ck(banner_ref)).req()],
        "loot" => vec![fd("table", c_ref("loot table", Pool::Loot)).req()],
        "record" => vec![
            fd("board", c_id()).req(),
            fd("value", c_enum(&["elapsed"])).def("elapsed"),
        ],
        "script" => vec![
            fd(
                "fn",
                ck(|fl, v, f| {
                    fn_name(fl, v, f)?;
                    needs_hooks(fl, f);
                    Ok(v.clone())
                }),
            )
            .req(),
        ],
        _ => vec![],
    }
}

const ACTIONS: &[&str] = &[
    "set_flag",
    "clear_flag",
    "give_xp",
    "give_credits",
    "give_item",
    "take_item",
    "signal",
    "spawn",
    "spawn_group",
    "despawn",
    "npc_path",
    "npc_state",
    "npc_attitude",
    "bark",
    "bricks",
    "clear_bricks",
    "lvz",
    "world_flag",
    "spawn_ball",
    "spawn_flag",
    "prize",
    "warp",
    "stage",
    "timer",
    "start",
    "complete",
    "fail",
    "banner",
    "message",
    "sound",
    "music",
    "standing",
    "title",
    "look",
    "grant_banner",
    "unlock",
    "loot",
    "record",
    "script",
];

fn c_action() -> Chk {
    let r: KRule = Rc::new(|fl, v, out, f, doing| {
        match doing {
            "npc_attitude" => {
                needs_one(fl, v, f, &["npc", "faction"])?;
                conflict(fl, v, f, "npc", "faction")?;
            }
            "lvz" => {
                needs_one(fl, v, f, &["show", "hide"])?;
                conflict(fl, v, f, "show", "hide")?;
            }
            "world_flag" => conflict(fl, v, f, "for", "until")?,
            "timer" if !out.get("stop").truthy() && out.get("s").is_null() => {
                return fl.err("missing_field", kw!(f = join(f, "s")));
            }
            _ => {}
        }
        Ok(())
    });
    keyed(
        "do",
        vec![fd("do", c_enum(ACTIONS)).req()],
        Rc::new(action_fields),
        Some(r),
    )
}

fn c_actions(lo: usize) -> Chk {
    c_list(c_action(), lo, 16)
}

/// A title or look of the pack's rewards.toml, checked when that file is valid.
fn grant_ref(kind: &'static str) -> Chk {
    ck(move |fl, v, f| {
        let s = id_of(fl, v, f)?;
        let fs = f.to_string();
        fl.later(move |fl| {
            let unknown = {
                let pk = fl.pk();
                let pool = if kind == "title" {
                    &pk.titles
                } else {
                    &pk.looks
                };
                pool.as_ref().is_some_and(|p| !p.contains(&s))
            };
            if unknown {
                return fl.err("unknown_ref", kw!(f = &fs, v = &s, k = kind));
            }
            Ok(())
        });
        Ok(v.clone())
    })
}

/// A banner: <pack_id>/<key>, or a bare key, resolved among the banner packs the pack uses.
fn banner_ref(fl: &mut File, v: &Value, f: &str) -> R<Value> {
    let s = text(fl, v, f)?;
    let (pack_part, slash, key) = match s.rsplit_once('/') {
        Some((p, k)) => (p.to_string(), true, k.to_string()),
        None => (String::new(), false, s.to_string()),
    };
    if !is_id(&key) || (slash && !is_pack_id(&pack_part)) {
        return fl.err("bad_banner", kw!(f = f, v = s));
    }
    let (s, fs) = (s.to_string(), f.to_string());
    fl.later(move |fl| {
        let (uses, known, foreign) = {
            let pk = fl.pk();
            (
                pk.uses_banners.clone(),
                pk.banner_packs.clone(),
                pk.foreign.contains(&fl.path),
            )
        };
        let Some(uses) = uses else {
            return Ok(()); // no valid rewards.toml: nothing to resolve against
        };
        let used = if uses.is_empty() {
            "none".to_string()
        } else {
            uses.join(", ")
        };
        if slash {
            if !uses.contains(&pack_part) {
                return fl.err(
                    "banner_pack_not_used",
                    kw!(f = &fs, v = &s, p = &pack_part, list = &used),
                );
            }
            if let Some(known) = &known {
                let Some(keys) = known.get(&pack_part) else {
                    return fl.err("unknown_banner_pack", kw!(f = &fs, v = &s, p = &pack_part));
                };
                if !keys.contains(&key) {
                    return fl.err(
                        "unknown_banner_key",
                        kw!(f = &fs, v = &s, p = &pack_part, k = &key),
                    );
                }
            }
            return Ok(());
        }
        // npc 0.39.0: another pack's bare key is that pack's, for the host
        let Some(known) = known.filter(|_| !foreign) else {
            return Ok(());
        };
        let having: Vec<&String> = uses
            .iter()
            .filter(|p| known.get(*p).is_some_and(|k| k.contains(&key)))
            .collect();
        if having.is_empty() {
            let searched: Vec<&str> = uses
                .iter()
                .filter(|p| known.contains_key(*p))
                .map(String::as_str)
                .collect();
            let searched = if searched.is_empty() {
                "none".to_string()
            } else {
                searched.join(", ")
            };
            return fl.err("unknown_banner", kw!(f = &fs, v = &s, list = searched));
        }
        if having.len() > 1 {
            let mut h: Vec<&str> = having.iter().map(|x| x.as_str()).collect();
            h.sort();
            return fl.err(
                "ambiguous_banner",
                kw!(f = &fs, v = &s, list = h.join(", ")),
            );
        }
        Ok(())
    });
    Ok(v.clone())
}

// ---------------------------------------------------------------- rules, goals, stages

fn c_rule() -> Chk {
    ck(|fl, v, f| {
        if v.as_dict().is_none() {
            return fl.err("wrong_type", kw!(f = f, t = "a table"));
        }
        if !v.has("on") {
            return fl.err("missing_field", kw!(f = join(f, "on")));
        }
        let on = c_enum(TRIGGERS)(fl, v.get("on"), &join(f, "on"))?;
        let on = on.as_str().unwrap_or("").to_string();
        let mut fields = vec![fd("on", same()).req()];
        fields.extend(trigger_fields(&on));
        fields.push(fd("if", c_qcondition()));
        fields.push(fd("do", c_actions(1)).req());
        let out = table(fl, v, f, &fields)?;
        trigger_rule(fl, v, &out, f, &on)?;
        Ok(out)
    })
}

fn c_goal() -> Chk {
    ck(|fl, v, f| {
        if v.as_dict().is_none() {
            return fl.err("wrong_type", kw!(f = f, t = "a table"));
        }
        if !v.has("id") {
            return fl.err("missing_field", kw!(f = join(f, "id")));
        }
        id_of(fl, v.get("id"), &join(f, "id"))?;
        if !v.has("on") {
            return fl.err("missing_field", kw!(f = join(f, "on")));
        }
        let on = c_enum(TRIGGERS)(fl, v.get("on"), &join(f, "on"))?;
        let on = on.as_str().unwrap_or("").to_string();
        let ci = |lo: f64, hi: f64| c_int_r(lo, hi, false);
        let mut fields = vec![fd("id", same()).req(), fd("on", same()).req()];
        fields.extend(trigger_fields(&on));
        fields.extend([
            fd("if", c_qcondition()),
            fd("text", c_text_t(0, 64, true)).def(""),
            fd("count", ci(1.0, 1000.0)).def(1),
            fd("within", ci(1.0, 86400.0)),
            fd("together", c_bool()).def(false),
            fd("hidden", c_bool()).def(false),
            fd("optional", c_bool()).def(false),
        ]);
        // only goals that hold over time can be sustained
        if matches!(on.as_str(), "near" | "hold" | "ball_carry") {
            fields.push(fd("sustain", ci(1.0, 86400.0)));
        }
        let out = table(fl, v, f, &fields)?;
        trigger_rule(fl, v, &out, f, &on)?;
        if on == "ball_carry" && v.has("sustain") && !v.has("to") {
            return fl.err("missing_field", kw!(f = join(f, "to")));
        }
        Ok(out)
    })
}

fn c_stages() -> Chk {
    ck(|fl, v, f| {
        let Some(list) = v.as_list() else {
            return fl.err("wrong_type", kw!(f = f, t = "a list"));
        };
        if list.len() > 16 {
            return fl.err("too_many", kw!(f = f, n = 16usize));
        }
        if list.is_empty() {
            return fl.err("too_few", kw!(f = f, n = 1usize));
        }
        // stage ids first: actions and branches name them
        for s in list {
            if let Some(id) = s.get("id").as_str()
                && is_id(id)
            {
                fl.q.stages.insert(id.to_string());
            }
        }
        let fields = vec![
            fd("id", c_id()).req(),
            fd("text", c_text_t(0, 200, true)).def(""),
            fd("on_enter", c_actions(0)).def_v(empty_list()),
            fd("rules", array_of(c_rule(), 0, 12, None)).def_v(empty_list()),
            fd("goals", array_of(c_goal(), 0, 8, None)).def_v(empty_list()),
            fd("need", c_enum(&["all", "any"])).def("all"),
            fd("next", stage_name()),
            fd("branch", c_branch()),
        ];
        let mut out = Vec::new();
        let mut seen: Vec<String> = Vec::new();
        for (i, s) in list.iter().enumerate() {
            let sf = idx(f, i);
            let st = table(fl, s, &sf, &fields)?;
            let gids: Vec<String> = st
                .get("goals")
                .as_list()
                .unwrap_or(&[])
                .iter()
                .map(|g| crate::value::fmt(g.get("id")))
                .collect();
            for (j, g) in gids.iter().enumerate() {
                if gids.iter().position(|x| x == g) != Some(j) {
                    return fl.err(
                        "duplicate_id",
                        kw!(f = format!("{sf}.goals[{j}].id"), v = g),
                    );
                }
            }
            if let Some(branch) = st.get("branch").as_dict() {
                conflict(fl, s, &sf, "next", "branch")?;
                for g in branch.keys() {
                    if !gids.contains(g) {
                        return fl.err(
                            "unknown_ref",
                            kw!(
                                f = format!("{sf}.branch.{g}"),
                                v = g,
                                k = "goal of this stage"
                            ),
                        );
                    }
                }
            }
            let id = crate::value::fmt(st.get("id"));
            if seen.contains(&id) {
                return fl.err("duplicate_id", kw!(f = format!("{sf}.id"), v = &id));
            }
            seen.push(id);
            out.push(st);
        }
        stage_loops(fl, &out, f)?;
        Ok(Value::List(out))
    })
}

/// The flow action that ends a stage's on_enter, with its index.
fn on_enter_flow(st: &Value) -> Option<(usize, &Value)> {
    st.get("on_enter")
        .as_list()
        .unwrap_or(&[])
        .iter()
        .enumerate()
        .find(|(_, a)| matches!(a.get("do").as_str(), Some("stage" | "complete" | "fail")))
}

/// A stage whose on_enter, through the on_enter of the stages it moves to, comes back to it.
fn stage_loops(fl: &File, stages: &[Value], f: &str) -> R<()> {
    let mut index: BTreeMap<String, usize> = BTreeMap::new();
    for (i, st) in stages.iter().enumerate() {
        index.insert(crate::value::fmt(st.get("id")), i);
    }
    for i in 0..stages.len() {
        let mut path = vec![i];
        let mut cur = i;
        while let Some((_, a)) = on_enter_flow(&stages[cur]) {
            if a.get("do").as_str() != Some("stage") {
                break;
            }
            let Some(&next) = a.get("to").as_str().and_then(|t| index.get(t)) else {
                break;
            };
            cur = next;
            if cur == i {
                let j = on_enter_flow(&stages[i]).map_or(0, |x| x.0);
                let names: Vec<String> = path
                    .iter()
                    .chain([i].iter())
                    .map(|&k| crate::value::fmt(stages[k].get("id")))
                    .collect();
                return fl.err(
                    "stage_loop",
                    kw!(
                        f = format!("{f}[{i}].on_enter[{j}]"),
                        v = stages[i].get("id"),
                        list = names.join(" -> ")
                    ),
                );
            }
            if path.contains(&cur) {
                break;
            }
            path.push(cur);
        }
    }
    Ok(())
}

fn stage_name() -> Chk {
    ck(|fl, v, f| {
        let s = id_of(fl, v, f)?;
        refer(fl, &s, f, "stage", Pool::Stages);
        Ok(v.clone())
    })
}

fn c_branch() -> Chk {
    ck(|fl, v, f| {
        let Some(d) = v.as_dict() else {
            return fl.err("wrong_type", kw!(f = f, t = "a table"));
        };
        let sn = stage_name();
        let mut out = BTreeMap::new();
        for (g, x) in d {
            let p = join(f, g);
            if !is_id(g) {
                return fl.err("bad_id", kw!(f = &p, v = g));
            }
            out.insert(g.clone(), sn(fl, x, &p)?);
        }
        Ok(Value::Dict(out))
    })
}

fn c_start(kind: String) -> Chk {
    ck(move |fl, v, f| {
        if v.as_dict().is_none() {
            return fl.err("wrong_type", kw!(f = f, t = "a table"));
        }
        if v.has("talk") {
            if kind == "event" {
                return fl.err(
                    "bad_value",
                    kw!(f = join(f, "talk"), v = "talk", list = "schedule, world"),
                );
            }
            let out = table(
                fl,
                v,
                f,
                &[
                    fd("talk", c_ref("NPC", Pool::Npcs)).req(),
                    fd("node", c_id()).req(),
                ],
            )?;
            node_of(fl, out.get("talk"), out.get("node"), &join(f, "node"));
            return Ok(out);
        }
        if !v.has("on") {
            return fl.err("needs_one", kw!(f = f, list = "talk, on"));
        }
        let allowed: &'static [&'static str] = if kind == "event" {
            &["schedule", "world"]
        } else {
            START_TRIGGERS
        };
        let on = c_enum(allowed)(fl, v.get("on"), &join(f, "on"))?;
        let on = on.as_str().unwrap_or("").to_string();
        let mut fields = vec![fd("on", same()).req()];
        fields.extend(trigger_fields(&on));
        let out = table(fl, v, f, &fields)?;
        trigger_rule(fl, v, &out, f, &on)?;
        Ok(out)
    })
}

fn c_rewards() -> Chk {
    let on_goal = ck(|fl, v, f| {
        let Some(d) = v.as_dict() else {
            return fl.err("wrong_type", kw!(f = f, t = "a table"));
        };
        let acts = c_actions(1);
        let mut out = BTreeMap::new();
        for (g, x) in d {
            let p = join(f, g);
            if !is_id(g) {
                return fl.err("bad_id", kw!(f = &p, v = g));
            }
            out.insert(g.clone(), acts(fl, x, &p)?);
            let g2 = g.clone();
            fl.later(move |fl| {
                if !fl.q.goals.values().any(|gs| gs.contains(&g2)) {
                    return fl.err("unknown_ref", kw!(f = &p, v = &g2, k = "goal"));
                }
                Ok(())
            });
        }
        Ok(Value::Dict(out))
    });
    let fields = vec![
        fd("on_complete", c_actions(0)).def_v(empty_list()),
        fd("on_goal", on_goal).def_v(Value::Dict(BTreeMap::new())),
    ];
    ck(move |fl, v, f| table(fl, v, f, &fields))
}

// ---------------------------------------------------------------- the file

fn quest_top(stem: &str, kind: &str) -> Vec<F> {
    let ci = |lo: f64, hi: f64| c_int_r(lo, hi, false);
    vec![
        fd("format", format_check()).req(),
        fd("id", id_check(stem)).req(),
        fd("name", c_text(1, 64)).req(),
        fd("kind", c_enum(&["quest", "event"])).def("quest"),
        fd("who", c_enum(&["solo", "party", "nearby", "arena"])).def(if kind == "quest" {
            "solo"
        } else {
            "nearby"
        }),
        fd("party_max", ci(1.0, 16.0)).def(4),
        fd("join_range", ci(0.0, 4096.0)).def(600),
        fd("start", c_start(kind.to_string())).req(),
        fd("requires", c_qcondition()),
        fd("repeat", c_enum(&["never", "daily", "always"])).def("never"),
        fd("cooldown_s", ci(0.0, 604800.0)).def(0),
        fd("time_limit", ci(0.0, 86400.0)).def(0),
        fd("hooks", hooks()),
        fd("auto_join", c_bool()).def(false),
        fd("quiet", c_bool()).def(false),
        fd("stage", c_stages()).req(),
        fd("rewards", c_rewards()),
    ]
}

pub(crate) fn check_quest_file(
    pack: &Rc<RefCell<Pack>>,
    path: &str,
) -> (Vec<Problem>, Option<QuestSummary>) {
    let stem = path["server/quests/".len()..path.len() - ".quest.toml".len()].to_string();
    let mut fl = File::new(pack, path);
    let (probs, out) = run_file(&mut fl, |fl, data| {
        if data.has("format") {
            (quest_top(&stem, "quest")[0].check)(fl, data.get("format"), "format")?;
        }
        let mut kind = data.get("kind").as_str().unwrap_or("quest").to_string();
        if data.has("kind") {
            let k = c_enum(&["quest", "event"])(fl, data.get("kind"), "kind")?;
            kind = k.as_str().unwrap_or("quest").to_string();
        }
        // the names a file binds come before the walk reads them
        prebind(fl, data);
        let out = walk(fl, data, &quest_top(&stem, &kind))?;
        for (i, st) in out.get("stage").as_list().unwrap_or(&[]).iter().enumerate() {
            let ids = st
                .get("goals")
                .as_list()
                .unwrap_or(&[])
                .iter()
                .map(|g| crate::value::fmt(g.get("id")))
                .collect();
            fl.q.goals.insert(i, ids);
        }
        if kind == "quest" && out.get("who").as_str() == Some("nearby") {
            return fl.err(
                "bad_value",
                kw!(f = "who", v = "nearby", list = "solo, party, arena"),
            );
        }
        Ok(out)
    });
    let Some(out) = out else {
        return (probs, None);
    };
    let id = out.get("id").as_str().unwrap_or("").to_string();
    let kind = out.get("kind").as_str().unwrap_or("").to_string();
    pack.borrow_mut().quest_data.insert(id.clone(), out);
    (
        probs,
        Some(QuestSummary {
            id,
            file: path.to_string(),
            kind,
        }),
    )
}

/// @refs are bound by spawn, spawn_ball, spawn_flag and a schedule's ref, wherever they are in the file.
fn prebind(fl: &mut File, data: &Value) {
    match data {
        Value::Dict(d) => {
            if let Some(r) = d.get("ref").and_then(Value::as_str)
                && is_id(r)
            {
                let at = format!("@{r}");
                match d.get("do").and_then(Value::as_str) {
                    Some("spawn") => {
                        fl.q.npc_refs.insert(at);
                    }
                    Some("spawn_ball" | "spawn_flag") => {
                        fl.q.ball_refs.insert(at);
                    }
                    _ if d.get("on").and_then(Value::as_str) == Some("schedule") => {
                        fl.q.region_refs.insert(at);
                    }
                    _ => {}
                }
            }
            for v in d.values() {
                prebind(fl, v);
            }
        }
        Value::List(l) => {
            for v in l {
                prebind(fl, v);
            }
        }
        _ => {}
    }
}
