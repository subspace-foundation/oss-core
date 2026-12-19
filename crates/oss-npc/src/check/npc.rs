//! NPC files, and the pack's places, rewards, loot tables and spawners.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use super::fields::*;
use super::{File, NpcSummary, Pack, Problem, R, kw, run_file};
use crate::value::Value;

const SELECTORS: &[&str] = &[
    "top_threat",
    "second_threat",
    "nearest",
    "farthest",
    "random",
    "all",
    "charge",
    "self",
];
const WEAPONS: &[&str] = &["bullet", "bomb", "mine", "thor", "burst", "repel"];
const PATTERNS: &[&str] = &[
    "aimed", "spread", "ring", "spiral", "sweep", "rain", "mines", "bomb", "thor", "repel",
];
const ARMOR: &[&str] = &["bullet", "bomb", "shrapnel", "burst", "thor"];

fn pair(a: i64, b: i64) -> Value {
    Value::List(vec![Value::Int(a), Value::Int(b)])
}

fn empty_list() -> Value {
    Value::List(Vec::new())
}

/// `a < b` for two numbers.
fn below(a: &Value, b: &Value) -> bool {
    matches!((a.num(), b.num()), (Some(x), Some(y)) if x < y)
}

fn int(v: &Value) -> i64 {
    v.as_int().unwrap_or(0)
}

// ---------------------------------------------------------------- steps

fn emit_fields(pattern: &str) -> Vec<F> {
    let mut v = vec![
        fd("weapon", c_enum(WEAPONS)),
        fd("level", c_int(1.0, 4.0)).def(1),
        fd("bounce", c_int(0.0, 15.0)).def(0),
        fd("inherit_velocity", c_bool()).def(false),
        fd("shots", c_int(1.0, 1000.0)).def(1),
        fd("every_ms", c_int(10.0, 60000.0)).def(100),
        fd("target", c_enum(SELECTORS)),
        fd("angle_deg", c_int(0.0, 359.0)),
        fd("lead", c_bool()).def(false),
        fd("aim", c_enum(&["direct", "lead"])),
        fd("aim_arc_deg", c_int(0.0, 180.0)).def(10),
    ];
    v.extend(match pattern {
        "spread" => vec![
            fd("count", c_int(2.0, 40.0)).req(),
            fd("arc_deg", c_int(1.0, 360.0)).req(),
        ],
        "ring" => vec![fd("count", c_int(1.0, 40.0))],
        "spiral" => vec![
            fd("arms", c_int(1.0, 8.0)).def(1),
            fd("start_deg", c_int(0.0, 359.0)).def(0),
            fd("step_deg", c_int(-180.0, 180.0)).req(),
        ],
        "sweep" => vec![
            fd("from_deg", c_int(-720.0, 720.0)).req(),
            fd("to_deg", c_int(-720.0, 720.0)).req(),
            fd("step_deg", c_int(1.0, 180.0)).req(),
        ],
        "rain" => vec![
            fd("at", c_area()).req(),
            fd("columns", c_int(2.0, 64.0)).req(),
            fd("gaps", c_int(0.0, 63.0)).def(0),
        ],
        "mines" => vec![
            fd("count", c_int(1.0, 16.0)).def(1),
            fd("layout", c_enum(&["around", "trail", "at"])).def("around"),
            fd("spacing", c_int(16.0, 1024.0)).def(100),
        ],
        "bomb" => vec![fd("shrapnel", c_int(0.0, 31.0)).def(0)],
        _ => vec![],
    });
    v
}

fn weapon_default(pattern: &str) -> &'static str {
    match pattern {
        "mines" => "mine",
        "bomb" => "bomb",
        "thor" => "thor",
        "repel" => "repel",
        _ => "bullet",
    }
}

fn weapon_ok(pattern: &str) -> &'static [&'static str] {
    match pattern {
        "mines" => &["mine"],
        "bomb" => &["bomb"],
        "thor" => &["thor"],
        "repel" => &["repel"],
        "ring" => &["bullet", "bomb", "thor", "burst"],
        "script" => WEAPONS,
        _ => &["bullet", "bomb", "thor"],
    }
}

fn pattern_of(v: &Value) -> String {
    match v.get("pattern").as_str() {
        Some(p) if p.starts_with("script:") => "script".into(),
        Some(p) => p.into(),
        None => String::new(),
    }
}

fn pattern(fl: &mut File, v: &Value, f: &str) -> R<Value> {
    let s = text(fl, v, f)?;
    if let Some(name) = s.strip_prefix("script:") {
        fn_name(fl, &Value::from(name), f)?;
        needs_hooks(fl, f);
        return Ok(v.clone());
    }
    if !PATTERNS.contains(&s) {
        let mut list: Vec<&str> = PATTERNS.to_vec();
        list.push("script:<function>");
        return fl.err("bad_value", kw!(f = f, v = s, list = list.join(", ")));
    }
    Ok(v.clone())
}

fn emit_rule(fl: &mut File, v: &Value, out: &mut Value, f: &str) -> R<()> {
    let pattern = pattern_of(v);
    if out.get("weapon").is_null() {
        out.set("weapon", weapon_default(&pattern).into());
    }
    let weapon = out.get("weapon").as_str().unwrap_or("").to_string();
    if !weapon_ok(&pattern).contains(&weapon.as_str()) {
        return fl.err(
            "bad_weapon",
            kw!(f = join(f, "weapon"), v = &weapon, s = &pattern),
        );
    }
    conflict(fl, v, f, "target", "angle_deg")?;
    if pattern == "ring" && out.get("count").is_null() {
        out.set("count", Value::Int(if weapon == "burst" { 1 } else { 8 }));
    }
    if pattern == "rain" && !below(out.get("gaps"), out.get("columns")) {
        let hi = int(out.get("columns")) - 1;
        return fl.err("out_of_range", kw!(f = join(f, "gaps"), lo = 0i64, hi = hi));
    }
    if pattern == "sweep" {
        let (from, to, step) = (
            int(out.get("from_deg")),
            int(out.get("to_deg")),
            int(out.get("step_deg")),
        );
        out.set(
            "shots",
            Value::Int((to - from).abs().div_euclid(step.max(1)) + 1),
        );
    }
    Ok(())
}

const MOVE_KINDS: &[&str] = &["to", "dash", "warp", "orbit", "hold", "path"];

fn move_fields(kind: &str) -> Vec<F> {
    let speed = || fd("speed", c_int(SPEED.0, SPEED.1));
    match kind {
        "to" => vec![
            fd("to", c_point(&["target", "telegraph", "home"])).req(),
            speed(),
        ],
        "dash" => vec![
            fd("to", c_point(&["target", "telegraph", "home"])).req(),
            speed(),
            fd("overshoot", c_int(0.0, 1024.0)).def(0),
        ],
        "warp" => vec![fd("to", c_point(&["target", "home"])).req()],
        "orbit" => vec![
            fd("center", c_point(&[])).req(),
            fd("radius", c_int(1.0, 4096.0)).req(),
            speed(),
            fd("dir", c_enum(&["cw", "ccw"])).def("cw"),
        ],
        "hold" => vec![
            fd("at", c_point(&[])),
            fd("face", c_enum(&["none", "spin", "target"])).def("none"),
            fd("spin_dps", c_int(0.0, 3600.0)).def(0),
        ],
        "path" => vec![fd("path", c_path()).req(), speed()],
        _ => vec![],
    }
}

fn c_move() -> Chk {
    keyed(
        "kind",
        vec![fd("kind", c_enum(MOVE_KINDS)).req()],
        Rc::new(move_fields),
        None,
    )
}

fn part_ref() -> Chk {
    ck(|fl, v, f| {
        let s = id_of(fl, v, f)?;
        refer(fl, &s, f, "part", Pool::Ids("part"));
        Ok(v.clone())
    })
}

fn c_params() -> Chk {
    ck(|fl, v, f| {
        let Some(d) = v.as_dict() else {
            return fl.err("wrong_type", kw!(f = f, t = "a table"));
        };
        let t = c_text(1, 64);
        for (k, x) in d {
            if !is_param_name(k) {
                return fl.err("bad_param", kw!(f = join(f, k), v = k));
            }
            t(fl, x, &join(f, k))?;
        }
        Ok(v.clone())
    })
}

fn step_fields(fl: &File, doing: &str) -> Vec<F> {
    let _ = fl;
    match doing {
        "telegraph" => vec![
            fd("shape", c_enum(&["line", "cone", "circle", "ring", "lane"])).req(),
            fd("target", c_enum(SELECTORS)),
            fd("at", c_point(&[])),
            fd("angle_deg", c_int(0.0, 359.0)),
            fd("size", c_int(1.0, 4096.0)).req(),
            fd("size2", same()),
            fd("ms", c_int(1.0, 10000.0)).req(),
            fd("hold_ms", c_int(0.0, 10000.0)).def(0),
            fd("safe", c_bool()).def(false),
            fd("tell", c_enum(&["none", "face"])).def("none"),
            fd("count", c_int(1.0, 4.0)).def(1),
            fd("arms", c_int(1.0, 8.0)).def(1),
        ],
        "open" | "close" => vec![fd("part", part_ref()).req()],
        "shield" => vec![fd("ms", c_int(1.0, 60000.0)).req()],
        "unshield" => vec![],
        "bricks" => vec![
            fd("at", c_path()).req(),
            fd("ms", c_int(1.0, 60000.0)).req(),
        ],
        "summon" => vec![
            fd("npc", c_ref("NPC", Pool::Npcs)).req(),
            fd("count", c_int(1.0, 16.0)).def(1),
            fd("at", c_point(&[])),
            fd("params", c_params()),
        ],
        "say" => vec![
            fd("text", c_text(1, 200)).req(),
            fd("to", c_enum(&["local", "arena", "banner"])).def("local"),
        ],
        "signal" => vec![fd("name", c_id()).req()],
        "heal" => vec![
            fd("amount", c_int(1.0, 10_000_000.0)),
            fd("fraction", c_num(0.0, 1.0)),
        ],
        "restore" => vec![fd("parts", c_list(part_ref(), 1, 8)).req()],
        "script" => vec![fd("fn", c_fn()).req()],
        _ => vec![],
    }
}

const DOS: &[&str] = &[
    "telegraph",
    "emit",
    "move",
    "open",
    "close",
    "shield",
    "unshield",
    "bricks",
    "summon",
    "say",
    "signal",
    "heal",
    "restore",
    "script",
];

fn step(fl: &mut File, v: &Value, f: &str) -> R<Value> {
    if v.as_dict().is_none() {
        return fl.err("wrong_type", kw!(f = f, t = "a table"));
    }
    let head = [
        fd("at_ms", c_int(0.0, 600000.0)).def(0),
        fd("do", c_enum(DOS)).req(),
    ];
    let mut out = Value::Dict(BTreeMap::new());
    for x in &head {
        let p = join(f, x.key);
        if !v.has(x.key) {
            if x.required {
                return fl.err("missing_field", kw!(f = p));
            }
            out.set(x.key, x.default.clone());
        } else {
            let c = (x.check)(fl, v.get(x.key), &p)?;
            out.set(x.key, c);
        }
    }
    let doing = out.get("do").as_str().unwrap_or("").to_string();
    let mut rest = v.as_dict().cloned().unwrap_or_default();
    rest.remove("at_ms");
    rest.remove("do");
    let rest = Value::Dict(rest);
    let extra = ["at_ms", "do"];
    let merge = |out: &mut Value, t: Value| {
        if let Value::Dict(d) = t {
            for (k, x) in d {
                out.set(&k, x);
            }
        }
    };
    if doing == "emit" {
        if !v.has("pattern") {
            return fl.err("missing_field", kw!(f = join(f, "pattern")));
        }
        pattern(fl, v.get("pattern"), &join(f, "pattern"))?;
        let mut fields = vec![fd("pattern", same()).req()];
        fields.extend(emit_fields(&pattern_of(v)));
        let t = table_x(fl, &rest, f, &fields, &extra)?;
        merge(&mut out, t);
        emit_rule(fl, v, &mut out, f)?;
    } else if doing == "move" {
        if !v.has("kind") {
            return fl.err("missing_field", kw!(f = join(f, "kind")));
        }
        let kind = c_enum(MOVE_KINDS)(fl, v.get("kind"), &join(f, "kind"))?;
        let mut fields = vec![fd("kind", same()).req()];
        fields.extend(move_fields(kind.as_str().unwrap_or("")));
        let t = table_x(fl, &rest, f, &fields, &extra)?;
        merge(&mut out, t);
    } else {
        let fields = step_fields(fl, &doing);
        let t = table_x(fl, &rest, f, &fields, &extra)?;
        merge(&mut out, t);
        if doing == "script" {
            needs_hooks(fl, &join(f, "fn"));
        }
        if doing == "heal" {
            needs_one(fl, v, f, &["amount", "fraction"])?;
            conflict(fl, v, f, "amount", "fraction")?;
        }
        if doing == "telegraph" {
            conflict(fl, v, f, "target", "at")?;
            telegraph_rule(fl, v, &mut out, f)?;
        }
    }
    Ok(out)
}

fn telegraph_rule(fl: &mut File, v: &Value, out: &mut Value, f: &str) -> R<()> {
    let shape = out.get("shape").as_str().unwrap_or("").to_string();
    let size = int(out.get("size"));
    if shape == "ring" && size < 2 {
        return fl.err(
            "out_of_range",
            kw!(f = join(f, "size"), lo = 2i64, hi = 4096i64),
        );
    }
    let (lo, hi, default): (i64, i64, Option<i64>) = match shape.as_str() {
        "line" | "lane" => (1, 1024, Some(16)),
        "cone" => (1, 360, None),
        "circle" => (0, 0, Some(0)),
        _ => (1, size - 1, Some(size.div_euclid(2))),
    };
    let p = join(f, "size2");
    if !v.has("size2") {
        let Some(d) = default else {
            return fl.err("missing_field", kw!(f = p));
        };
        out.set("size2", Value::Int(d));
        return Ok(());
    }
    let s2 = c_int(lo as f64, hi as f64)(fl, v.get("size2"), &p)?;
    out.set("size2", s2);
    Ok(())
}

fn c_steps(lo: usize, hi: usize) -> Chk {
    array_of(ck(step), lo, hi, None)
}

// ---------------------------------------------------------------- the NPC file

const STATE_KINDS: &[&str] = &[
    "idle", "patrol", "wander", "guard", "chase", "flee", "follow", "escort", "hold", "orbit",
    "dash", "warp", "return", "script",
];

fn state_fields(kind: &str) -> Vec<F> {
    let face = || fd("face", c_enum(&["none", "spin", "target"])).def("none");
    let spin = || fd("spin_dps", c_int(0.0, 3600.0)).def(0);
    let speed = || fd("speed", c_int(SPEED.0, SPEED.1));
    match kind {
        "idle" => vec![face(), spin()],
        "patrol" => vec![
            fd("path", c_path()).req(),
            speed(),
            fd("loop", c_enum(&["loop", "pingpong", "once"])).def("loop"),
            fd("wait_ms", c_int(0.0, 60000.0)).def(0),
        ],
        "wander" => vec![
            fd("region", c_area()).req(),
            speed(),
            fd("pause_ms", c_int(0.0, 60000.0)).def(0),
        ],
        "guard" => vec![
            fd("at", c_point(&[])).req(),
            fd("radius", c_int(0.0, 4096.0)).def(100),
        ],
        "chase" => vec![
            fd("target", c_enum(SELECTORS)).def("top_threat"),
            fd("keep", c_pair(0.0, 4096.0)).def_v(pair(0, 300)),
            speed(),
            fd("strafe", c_enum(&["none", "cw", "ccw"])).def("none"),
        ],
        "flee" => vec![
            fd("from", c_enum(SELECTORS)).def("top_threat"),
            fd("to", c_point(&["group"])),
            speed(),
        ],
        "follow" => vec![
            fd("who", c_who()).req(),
            fd("offset", c_offset()).def_v(pair(0, 0)),
            speed(),
        ],
        "escort" => vec![
            fd("who", c_who()).req(),
            fd("path", c_path()),
            fd("mode", c_enum(&["defend", "assault"])).def("defend"),
            fd("defend_radius", c_int(0.0, 4096.0)).def(300),
            speed(),
        ],
        "hold" => vec![fd("at", c_point(&[])), face(), spin()],
        "orbit" => vec![
            fd("center", c_point(&[])).req(),
            fd("radius", c_int(1.0, 4096.0)).req(),
            speed(),
            fd("dir", c_enum(&["cw", "ccw"])).def("cw"),
        ],
        "dash" => vec![
            fd("to", c_point(&["target"])).req(),
            speed(),
            fd("overshoot", c_int(0.0, 1024.0)).def(0),
        ],
        "warp" => vec![fd("to", c_point(&[])).req()],
        "return" => vec![speed(), fd("heal", c_bool()).def(false)],
        "script" => vec![fd("fn", c_fn()).req()],
        _ => vec![],
    }
}

fn c_state_entry() -> Chk {
    let state: KRule = Rc::new(|fl, _v, _out, f, kind| {
        if kind == "script" {
            needs_hooks(fl, &join(f, "fn"));
        }
        Ok(())
    });
    let c_state = keyed(
        "kind",
        vec![
            fd("id", c_id()).req(),
            fd("kind", c_enum(STATE_KINDS)).req(),
            fd("flight", c_enum(&["ship", "drone"])),
            fd("hit", c_enum(&["turn", "evade", "flinch", "none"])),
            fd("evade", c_enum(&["away", "jink"])).def("away"),
        ],
        Rc::new(state_fields),
        Some(state),
    );
    ck(move |fl, v, f| {
        if v.as_dict().is_none() {
            return fl.err("wrong_type", kw!(f = f, t = "a table"));
        }
        if !v.has("id") {
            return fl.err("missing_field", kw!(f = join(f, "id")));
        }
        id_of(fl, v.get("id"), &join(f, "id"))?;
        c_state(fl, v, f)
    })
}

fn state_ref(star: bool) -> Chk {
    ck(move |fl, v, f| {
        let s = text(fl, v, f)?;
        if star && s == "*" {
            return Ok(v.clone());
        }
        let s = id_of(fl, v, f)?;
        refer(fl, &s, f, "state", Pool::Ids("state"));
        Ok(v.clone())
    })
}

fn behaviour() -> Vec<F> {
    vec![
        fd("initial", state_ref(false)).req(),
        fd("aggro_radius", c_int(0.0, 4096.0)).def(0),
        fd(
            "social",
            c_table(
                vec![
                    fd("group", c_id()).req(),
                    fd("radius", c_int(0.0, 4096.0)).def(400),
                ],
                None,
            ),
        ),
        fd(
            "leash",
            c_table(
                vec![fd("region", c_area()), fd("radius", c_int(0.0, 16384.0))],
                rule(|fl, v, _, f| needs_one(fl, v, f, &["region", "radius"])),
            ),
        ),
        fd("states", array_of(c_state_entry(), 1, 16, Some("state"))).req(),
        fd(
            "on",
            array_of(
                c_table(
                    vec![
                        fd("from", state_ref(true)).req(),
                        fd("when", c_event()).req(),
                        fd("to", state_ref(false)).req(),
                    ],
                    None,
                ),
                0,
                64,
                None,
            ),
        )
        .def_v(empty_list()),
    ]
}

fn look_fields() -> Vec<F> {
    vec![
        fd("sheet", c_packpath("", ".png")).req(),
        fd("sprite", c_id()).req(),
        fd("radius", c_int(1.0, 1024.0)).req(),
    ]
}

fn stats() -> Vec<F> {
    vec![
        fd("hp", c_int(1.0, 10_000_000.0)).req(),
        fd(
            "armor",
            c_table(
                ARMOR
                    .iter()
                    .map(|k| fd(k, c_num(0.0, 10.0)).def(1))
                    .collect(),
                None,
            ),
        ),
        fd("radius", c_int(1.0, 1024.0)).def(14),
        fd("speed", c_int(SPEED.0, SPEED.1)).def(200),
        fd("turn", c_int(0.0, 3600.0)).def(360),
        fd("ship", c_int(1.0, 8.0)).req(),
        fd("freq", c_int(0.0, 9999.0)).def(9999),
        fd("clip", c_bool()).def(true),
        fd("invulnerable", c_bool()).def(false),
        fd("position_hz", c_int(1.0, 100.0)).def(10),
    ]
}

fn scale() -> Vec<F> {
    vec![
        fd("hp_per_player", c_num(0.0, 10.0)).def(0),
        fd("rate_per_player", c_num(0.0, 1.0)).def(0),
        fd("max_players", c_int(1.0, 255.0)).def(40),
        fd("min_players", c_int(1.0, 255.0)).def(1),
        fd("on", c_enum(&["encounter", "engaged"])).def("encounter"),
    ]
}

fn part_entry() -> Chk {
    let fields = vec![
        fd("id", c_id()).req(),
        fd("offset", c_offset()).def_v(pair(0, 0)),
        fd("radius", c_int(1.0, 1024.0)).req(),
        fd("mult", c_num(0.0, 10.0)).def(1),
        fd("active", c_bool()).def(true),
        fd("hp", c_int(1.0, 10_000_000.0)),
        fd("emitter", c_bool()).def(false),
        fd("ship", c_int(1.0, 8.0)),
        fd("on_destroy", c_steps(0, 16)).def_v(empty_list()),
    ];
    ck(move |fl, v, f| table(fl, v, f, &fields))
}

fn emitter_entry(fl: &mut File, v: &Value, f: &str) -> R<Value> {
    table(
        fl,
        v,
        f,
        &[
            fd("id", c_id()).req(),
            fd("ship", c_int(1.0, 8.0)).req(),
            fd("at", c_point(&[])).req(),
        ],
    )
}

fn emitter_ref() -> Chk {
    ck(|fl, v, f| {
        let s = id_of(fl, v, f)?;
        let fs = f.to_string();
        fl.later(move |fl| {
            if let Some(p) = fl.ids.get("part").and_then(|m| m.get(&s)) {
                if !p.get("emitter").truthy() {
                    return fl.err("not_emitter", kw!(f = &fs, v = &s));
                }
                return Ok(());
            }
            if !fl.has_id("emitter", &s) {
                return fl.err("unknown_ref", kw!(f = &fs, v = &s, k = "emitter"));
            }
            Ok(())
        });
        Ok(v.clone())
    })
}

fn skill_entry() -> Chk {
    let fields = vec![
        fd("id", c_id()).req(),
        fd("range", c_pair(0.0, 16384.0)).def_v(pair(0, 16384)),
        fd("cooldown_ms", c_int(0.0, 600000.0)).def(0),
        fd("weight", c_int(1.0, 100.0)).def(1),
        fd("when", c_condition(Ctx::Npc)),
        fd("emitters", c_unique_ids(emitter_ref(), 1, 8)),
        fd("repeat", c_int(1.0, 20.0)).def(1),
        fd("repeat_gap_ms", c_int(0.0, 60000.0)).def(0),
        fd("unfair_ok", c_bool()).def(false),
        fd("steps", c_steps(1, 32)).req(),
    ];
    ck(move |fl, v, f| table(fl, v, f, &fields))
}

fn skill_ref() -> Chk {
    ck(|fl, v, f| {
        let s = id_of(fl, v, f)?;
        refer(fl, &s, f, "skill", Pool::Ids("skill"));
        Ok(v.clone())
    })
}

fn phase_entry() -> Chk {
    let fields = vec![
        fd("id", c_id()).req(),
        fd("banner", c_text(0, 64)).def(""),
        fd("until_hp", c_num(0.0, 1.0)),
        fd("until_parts", c_unique_ids(part_ref(), 1, 8)),
        fd("until_ms", c_int(1.0, 3_600_000.0)),
        fd("state", state_ref(false)),
        fd("move", c_move()),
        fd("skills", c_unique_ids(skill_ref(), 0, 16)).def_v(empty_list()),
        fd("order", c_enum(&["weight", "cycle", "random"])).def("weight"),
        fd("gap_ms", c_int(0.0, 60000.0)).def(0),
        fd("background", c_unique_ids(skill_ref(), 0, 4)).def_v(empty_list()),
        fd("damage_mult", c_num(0.0, 10.0)).def(1),
        fd("on_enter", c_steps(0, 16)).def_v(empty_list()),
        fd("on_exit", c_steps(0, 16)).def_v(empty_list()),
    ];
    ck(move |fl, v, f| table(fl, v, f, &fields))
}

fn phases_check() -> Chk {
    let arr = array_of(phase_entry(), 0, 8, Some("phase"));
    ck(move |fl, v, f| {
        let out = arr(fl, v, f)?;
        let list = out.as_list().unwrap_or(&[]);
        for (i, ph) in list.iter().enumerate().take(list.len().saturating_sub(1)) {
            if ph.get("until_hp").is_null()
                && ph.get("until_parts").is_null()
                && ph.get("until_ms").is_null()
            {
                return fl.err("phase_no_end", kw!(f = idx(f, i)));
            }
        }
        let mut last: Option<usize> = None;
        for (i, ph) in list.iter().enumerate() {
            if !ph.get("until_hp").is_null() {
                if let Some(l) = last
                    && !below(ph.get("until_hp"), list[l].get("until_hp"))
                {
                    return fl.err(
                        "not_below",
                        kw!(
                            f = format!("{f}[{i}].until_hp"),
                            g = format!("{f}[{l}].until_hp")
                        ),
                    );
                }
                last = Some(i);
            }
        }
        Ok(out)
    })
}

fn enrage() -> Vec<F> {
    vec![
        fd("soft_at", c_int(1.0, 86400.0)),
        fd("soft_rate", c_num(1.0, 10.0)).def_v(Value::Float(1.5)),
        fd("hard_at", c_int(1.0, 86400.0)),
        fd("hard_skill", skill_ref()),
    ]
}

fn encounter() -> Vec<F> {
    vec![
        fd(
            "trigger",
            ck(|fl, v, f| {
                if v.as_str() == Some("command") {
                    Ok(v.clone())
                } else {
                    area(fl, v, f)
                }
            }),
        )
        .req(),
        fd("lock", c_list(c_area(), 0, 8)).def_v(empty_list()),
        fd("exit_spawn", c_point(&[])),
        fd("reset_after", c_int(1.0, 600.0)).def(10),
        fd("respawn", c_int(0.0, 86400.0)).def(600),
        fd("home", c_point(&[])),
        fd("late_join", c_enum(&["locked", "open", "setting"])).def("setting"),
        fd(
            "announce",
            c_table(
                ["engage", "reset", "defeat"]
                    .iter()
                    .map(|k| fd(k, c_text(0, 200)).def(""))
                    .collect(),
                None,
            ),
        ),
    ]
}

fn music() -> Vec<F> {
    vec![
        fd("engage", c_id()),
        fd("phase", c_list(c_id(), 0, 8)).def_v(empty_list()),
        fd("enrage", c_id()),
        fd("victory", c_id()),
    ]
}

const OPTION_DOS: &[&str] = &[
    "end",
    "shop",
    "set_flag",
    "clear_flag",
    "give_item",
    "take_item",
    "give_xp",
    "give_credits",
    "signal",
    "start_quest",
    "standing",
    "script",
];
const ARG_DOS: &[&str] = &[
    "set_flag",
    "clear_flag",
    "give_item",
    "take_item",
    "signal",
    "start_quest",
    "standing",
    "script",
];

fn amount_range(doing: &str) -> Option<(f64, f64)> {
    match doing {
        "give_xp" | "give_credits" => Some((1.0, 1_000_000.0)),
        "standing" => Some((-1000.0, 1000.0)),
        _ => None,
    }
}

fn node_ref() -> Chk {
    ck(|fl, v, f| {
        let s = id_of(fl, v, f)?;
        refer(fl, &s, f, "node", Pool::Ids("node"));
        Ok(v.clone())
    })
}

fn option_entry() -> Chk {
    let fields = vec![
        fd("text", c_text_t(1, 64, true)).req(),
        fd("go", node_ref()),
        fd("do", c_enum(OPTION_DOS)),
        fd("arg", c_text(1, 64)),
        fd("amount", same()),
        fd("count", c_int(1.0, 100.0)).def(1),
        fd("if", c_condition(Ctx::Player)),
        fd("else_text", c_text(0, 32)).def(""),
    ];
    ck(move |fl, v, f| {
        let mut out = table(fl, v, f, &fields)?;
        needs_one(fl, v, f, &["go", "do"])?;
        let doing = out.get("do").as_str().unwrap_or("").to_string();
        let arg = out.get("arg").clone();
        let ap = join(f, "arg");
        if ARG_DOS.contains(&doing.as_str()) && arg.is_null() {
            return fl.err("missing_field", kw!(f = &ap));
        }
        if let Some((lo, hi)) = amount_range(&doing) {
            let p = join(f, "amount");
            if !v.has("amount") {
                return fl.err("missing_field", kw!(f = p));
            }
            let a = c_int_r(lo, hi, false)(fl, v.get("amount"), &p)?;
            out.set("amount", a);
        }
        match doing.as_str() {
            "set_flag" | "clear_flag" | "signal" | "standing" | "start_quest" => {
                id_of(fl, &arg, &ap)?;
            }
            "give_item" | "take_item" => {
                let s = id_of(fl, &arg, &ap)?;
                item_ref(fl, &s, &ap);
            }
            "script" => {
                fn_name(fl, &arg, &ap)?;
                needs_hooks(fl, &ap);
            }
            _ => {}
        }
        Ok(out)
    })
}

fn node_entry() -> Chk {
    let fields = vec![
        fd("id", c_id()).req(),
        fd("text", c_text_t(1, 400, true)).req(),
        fd("options", array_of(option_entry(), 0, 6, None)).def_v(empty_list()),
    ];
    ck(move |fl, v, f| table(fl, v, f, &fields))
}

fn dialogue() -> Vec<F> {
    vec![
        fd("talk_range", c_int(0.0, 4096.0)).def(180),
        fd("greeting", c_text_t(0, 400, true)).def(""),
        fd("start", node_ref()),
        fd(
            "barks",
            array_of(
                c_table(
                    vec![
                        fd("when", c_event()).req(),
                        fd("lines", c_list(c_text_t(1, 200, true), 1, 8)).req(),
                        fd("every_s", c_int(20.0, 3600.0)).def(20),
                    ],
                    None,
                ),
                0,
                16,
                None,
            ),
        )
        .def_v(empty_list()),
        fd("node", array_of(node_entry(), 0, 64, Some("node"))).def_v(empty_list()),
    ]
}

fn item_id() -> Chk {
    ck(|fl, v, f| {
        let s = id_of(fl, v, f)?;
        item_ref(fl, &s, f);
        Ok(v.clone())
    })
}

fn drop_entry(refs: bool) -> Chk {
    let fields = vec![
        fd("points", c_int_r(1.0, 1_000_000.0, refs)),
        fd("credits", c_int_r(1.0, 1_000_000.0, refs)),
        fd("item", item_id()),
        fd("count", c_int_r(1.0, 100.0, refs)).def(1),
        fd("split", c_enum(&["each", "share"])).def("each"),
        fd("chance", c_num_r(0.0, 1.0, refs)).def(1),
        fd("min_share", c_num_r(0.0, 1.0, refs)).def(0),
    ];
    ck(move |fl, v, f| {
        let out = table(fl, v, f, &fields)?;
        let keys = ["points", "credits", "item"];
        needs_one(fl, v, f, &keys)?;
        let kinds: Vec<&str> = keys.iter().copied().filter(|k| v.has(k)).collect();
        if kinds.len() > 1 {
            return fl.err(
                "conflict",
                kw!(f = join(f, kinds[0]), g = join(f, kinds[1])),
            );
        }
        Ok(out)
    })
}

fn hooks_check() -> Chk {
    ck(|fl, v, f| {
        packpath(fl, v, f, "scripts/", ".lua")?;
        let s = v.as_str().unwrap_or("").to_string();
        fl.hooks = Some(s.clone());
        let fs = f.to_string();
        fl.later(move |fl| {
            let have = fl.pk().files.contains_key(&format!("server/{s}"));
            if !have {
                return fl.err("missing_file", kw!(f = &fs, v = &s));
            }
            Ok(())
        });
        Ok(v.clone())
    })
}

pub(crate) fn hooks() -> Chk {
    hooks_check()
}

pub(crate) fn format_check() -> Chk {
    ck(|fl, v, f| {
        if !is_int(v) {
            return fl.err("wrong_type", kw!(f = f, t = "a whole number"));
        }
        if v.as_int() != Some(1) {
            return fl.err("unsupported_format", kw!(v = v, f = f));
        }
        Ok(v.clone())
    })
}

pub(crate) fn id_check(stem: &str) -> Chk {
    let stem = stem.to_string();
    ck(move |fl, v, f| {
        let s = id_of(fl, v, f)?;
        if s != stem {
            return fl.err("id_mismatch", kw!(v = &s, s = &stem, f = f));
        }
        Ok(v.clone())
    })
}

fn npc_top(stem: &str) -> Vec<F> {
    let name_check = ck(|fl, v, f| {
        let s = text(fl, v, f)?;
        let n = s.chars().count();
        let printable = s.chars().all(|c| (' '..='~').contains(&c));
        if !((1..=20).contains(&n) && printable && s == s.trim()) {
            return fl.err("bad_name", kw!(v = s, f = f));
        }
        Ok(v.clone())
    });
    let rewards = vec![
        fd("xp", c_int(0.0, 100000.0)),
        fd("loot", c_ref("loot table", Pool::Loot)),
        fd("drops", array_of(drop_entry(true), 1, 16, None)),
    ];
    vec![
        fd("format", format_check()).req(),
        fd("id", id_check(stem)).req(),
        fd("name", name_check).req(),
        fd("title", c_text(0, 32)).def(""),
        fd("level", c_int(1.0, 99.0)).def(1),
        fd("attitude", c_enum(&["hostile", "neutral", "friendly"])).def("hostile"),
        fd("flight", c_enum(&["ship", "drone"])).def("ship"),
        fd(
            "faction",
            ck(|fl, v, f| {
                if v.as_str() == Some("") {
                    Ok(v.clone())
                } else {
                    id_of(fl, v, f).map(Value::Str)
                }
            }),
        )
        .def(""),
        fd("prominence", c_int_r(0.0, 4.0, false)).def(0),
        fd("marker", c_enum(&["none", "offer", "turn_in", "shop"])).def("none"),
        fd("elite", c_bool()).def(false),
        fd("classic_hp_bounty", c_bool()).def(false),
        fd("look", c_table(look_fields(), None)),
        fd("hooks", hooks_check()),
        fd("stats", c_table(stats(), None)).req(),
        fd(
            "scale",
            c_table(
                scale(),
                rule(|fl, _v, out, f| {
                    if out.get("min_players").num() > out.get("max_players").num() {
                        return fl.err(
                            "min_over_max",
                            kw!(f = join(f, "min_players"), g = join(f, "max_players")),
                        );
                    }
                    Ok(())
                }),
            ),
        ),
        fd("behaviour", c_table(behaviour(), None)).req(),
        fd("part", array_of(part_entry(), 0, 16, Some("part"))).def_v(empty_list()),
        fd("emitter", ck(emitters_check)).def_v(empty_list()),
        fd("skill", array_of(skill_entry(), 0, 32, Some("skill"))).def_v(empty_list()),
        fd("phase", phases_check()).def_v(empty_list()),
        fd(
            "enrage",
            c_table(
                enrage(),
                rule(|fl, _v, out, f| {
                    let (s, h) = (out.get("soft_at"), out.get("hard_at"));
                    if !s.is_null() && !h.is_null() && !below(s, h) {
                        return fl.err(
                            "not_below",
                            kw!(f = join(f, "soft_at"), g = join(f, "hard_at")),
                        );
                    }
                    Ok(())
                }),
            ),
        ),
        fd("encounter", c_table(encounter(), None)),
        fd("music", c_table(music(), None)),
        fd(
            "dialogue",
            c_table(
                dialogue(),
                rule(|fl, _v, out, f| {
                    if out.get("node").truthy() && out.get("start").is_null() {
                        return fl.err("missing_field", kw!(f = join(f, "start")));
                    }
                    Ok(())
                }),
            ),
        ),
        fd(
            "rewards",
            c_table(
                rewards,
                rule(|fl, v, _, f| conflict(fl, v, f, "loot", "drops")),
            ),
        ),
    ]
}

fn emitters_check(fl: &mut File, v: &Value, f: &str) -> R<Value> {
    let Some(l) = v.as_list() else {
        return fl.err("wrong_type", kw!(f = f, t = "a list"));
    };
    let mut out = Vec::new();
    for (i, x) in l.iter().enumerate() {
        out.push(emitter_entry(fl, x, &idx(f, i))?);
    }
    fl.ids.entry("emitter").or_default();
    for (i, e) in out.iter().enumerate() {
        let id = e.get("id").as_str().unwrap_or("").to_string();
        if fl.has_id("part", &id) || fl.has_id("emitter", &id) {
            return fl.err("duplicate_id", kw!(f = format!("{f}[{i}].id"), v = &id));
        }
        fl.ids.entry("emitter").or_default().insert(id, e.clone());
    }
    let part_emitters = fl.ids.get("part").map_or(0, |m| {
        m.values().filter(|p| p.get("emitter").truthy()).count()
    });
    if out.len() + part_emitters > 7 {
        return fl.err("too_many", kw!(f = "emitters", n = 7usize));
    }
    Ok(Value::List(out))
}

// ---------------------------------------------------------------- budgets and fairness

fn volley_size(step: &Value) -> i64 {
    let p = step.get("pattern").as_str().unwrap_or("");
    let p = if p.starts_with("script:") {
        "script"
    } else {
        p
    };
    match p {
        "aimed" | "sweep" | "bomb" | "thor" => 1,
        "spread" | "ring" | "mines" => int(step.get("count")),
        "spiral" => int(step.get("arms")),
        "rain" => int(step.get("columns")) - int(step.get("gaps")),
        _ => 0,
    }
}

/// The most projectiles the skill fires in any 1000 ms window.
pub(crate) fn skill_peak(skill: &Value) -> i64 {
    let steps = skill.get("steps").as_list().unwrap_or(&[]);
    let end = |s: &Value| match s.get("do").as_str() {
        Some("emit") => int(s.get("at_ms")) + (int(s.get("shots")) - 1) * int(s.get("every_ms")),
        Some("telegraph") => int(s.get("at_ms")) + int(s.get("ms")),
        _ => int(s.get("at_ms")),
    };
    let length = steps.iter().map(end).max().unwrap_or(0);
    let mut shots: Vec<(i64, i64)> = Vec::new();
    for k in 0..int(skill.get("repeat")) {
        let base = k * (length + int(skill.get("repeat_gap_ms")));
        for s in steps
            .iter()
            .filter(|s| s.get("do").as_str() == Some("emit"))
        {
            let n = volley_size(s);
            for i in 0..int(s.get("shots")) {
                shots.push((base + int(s.get("at_ms")) + i * int(s.get("every_ms")), n));
            }
        }
    }
    // For each shot's time t, the sum over shots in [t, t + 1000).
    shots.sort();
    let mut prefix = vec![0i64; shots.len() + 1];
    for (i, (_, n)) in shots.iter().enumerate() {
        prefix[i + 1] = prefix[i] + n;
    }
    let mut best = 0;
    for (i, (t, _)) in shots.iter().enumerate() {
        let start = shots.partition_point(|(u, _)| u < t);
        let stop = shots.partition_point(|(u, _)| *u < t + 1000);
        let _ = i;
        best = best.max(prefix[stop] - prefix[start]);
    }
    best
}

fn skill_unfair(skill: &Value) -> bool {
    if skill.get("unfair_ok").truthy() {
        return false;
    }
    let steps = skill.get("steps").as_list().unwrap_or(&[]);
    let aimed = steps
        .iter()
        .filter(|s| {
            s.get("do").as_str() == Some("emit")
                && !matches!(s.get("target"), Value::Null)
                && s.get("target").as_str() != Some("self")
        })
        .map(|s| int(s.get("at_ms")));
    let Some(first) = aimed.min() else {
        return false;
    };
    if first >= 300 {
        return false;
    }
    !steps
        .iter()
        .any(|s| s.get("do").as_str() == Some("telegraph") && int(s.get("at_ms")) <= first)
}

// ---------------------------------------------------------------- files

pub(crate) fn check_npc_file(
    pack: &Rc<RefCell<Pack>>,
    path: &str,
) -> (Vec<Problem>, Option<NpcSummary>) {
    let stem = path["server/npcs/".len()..path.len() - ".npc.toml".len()].to_string();
    let mut fl = File::new(pack, path);
    let (mut probs, out) = run_file(&mut fl, |fl, data| {
        // format first: a later format may change everything else
        let top = npc_top(&stem);
        if data.has("format") {
            (top[0].check)(fl, data.get("format"), "format")?;
        }
        walk(fl, data, &top)
    });
    let Some(out) = out else {
        return (probs, None);
    };
    // the file's own warnings, after its references
    let (reserved, budget) = {
        let pk = pack.borrow();
        (pk.reserved.clone(), pk.budget.clone())
    };
    let ship = out.get("stats").get("ship").clone();
    if !reserved.is_empty() && !reserved.contains(&ship) {
        probs.push(fl.problem("ship_not_reserved", kw!(v = &ship, f = "stats.ship")));
    }
    for (i, sk) in out.get("skill").as_list().unwrap_or(&[]).iter().enumerate() {
        if skill_unfair(sk) {
            probs.push(fl.problem("unfair_skill", kw!(f = format!("skill[{i}]"))));
        }
        let peak = skill_peak(sk);
        if budget.num().is_some_and(|b| (peak as f64) > b) {
            probs.push(fl.problem(
                "emit_budget",
                kw!(f = format!("skill[{i}]"), n = peak, m = &budget),
            ));
        }
    }
    if out.get("attitude").as_str() == Some("hostile") && out.get("dialogue").get("node").truthy() {
        probs.push(fl.problem("hostile_talk", kw!(f = "dialogue")));
    }
    let id = out.get("id").as_str().unwrap_or("").to_string();
    let summary = NpcSummary {
        id: id.clone(),
        file: path.to_string(),
        prominence: int(out.get("prominence")),
        params: fl.params.iter().cloned().collect(),
        settings: fl.setting_refs.iter().cloned().collect(),
    };
    pack.borrow_mut().npc_data.insert(id, out);
    (probs, Some(summary))
}

const PLACE_KINDS: &[&str] = &["circle", "rect", "polygon", "point", "path", "gates"];

pub(crate) fn check_places(pack: &Rc<RefCell<Pack>>, path: &str) -> Vec<Problem> {
    let mut fl = File::new(pack, path);
    let (probs, out) = run_file(&mut fl, |fl, data| {
        check_unknown(fl, data, PLACE_KINDS, "");
        let mut names: BTreeMap<String, String> = BTreeMap::new();
        let mut total = 0;
        let coord = || c_int_r(COORD.0, COORD.1, false);
        for kind in PLACE_KINDS {
            if !data.has(kind) {
                continue;
            }
            let Some(group) = data.get(kind).as_dict() else {
                return fl.err("wrong_type", kw!(f = *kind, t = "a table"));
            };
            for (name, v) in group {
                let f = join(kind, name);
                if !is_id(name) {
                    return fl.err("bad_id", kw!(f = &f, v = name));
                }
                match *kind {
                    "circle" => {
                        table(
                            fl,
                            v,
                            &f,
                            &[
                                fd("x", coord()).req(),
                                fd("y", coord()).req(),
                                fd("r", c_int_r(1.0, 8192.0, false)).req(),
                            ],
                        )?;
                    }
                    "rect" => {
                        table(
                            fl,
                            v,
                            &f,
                            &[
                                fd("x", coord()).req(),
                                fd("y", coord()).req(),
                                fd("w", c_int_r(1.0, 16384.0, false)).req(),
                                fd("h", c_int_r(1.0, 16384.0, false)).req(),
                            ],
                        )?;
                    }
                    "point" => {
                        raw_point(fl, v, &f, COORD.0, COORD.1, "a point [x, y]")?;
                    }
                    "polygon" | "path" => {
                        let (lo, hi) = if *kind == "polygon" { (3, 32) } else { (2, 64) };
                        list_of(fl, &c_point_raw(), v, &f, lo, hi)?;
                    }
                    _ => {
                        let gate = ck(|fl, g, gf| {
                            let s = text(fl, g, gf)?;
                            if !is_id(s) {
                                return fl.err("bad_id", kw!(f = gf, v = s));
                            }
                            resolve_place(fl, s, gf, AREA_KINDS, "an area");
                            Ok(g.clone())
                        });
                        list_of(fl, &gate, v, &f, 2, 32)?;
                    }
                }
                if names.contains_key(name) {
                    return fl.err("duplicate_id", kw!(f = &f, v = name));
                }
                names.insert(name.clone(), kind.to_string());
                fl.pack
                    .borrow_mut()
                    .place_geo
                    .insert(name.clone(), (kind.to_string(), v.clone()));
                total += 1;
                if total > 256 {
                    return fl.err("too_many", kw!(f = "places", n = 256usize));
                }
            }
        }
        // gates resolve against this file's own places
        fl.pack.borrow_mut().places = Some(names.clone());
        Ok(Value::Dict(
            names.into_iter().map(|(k, v)| (k, Value::Str(v))).collect(),
        ))
    });
    if out.is_none() {
        let mut pk = pack.borrow_mut();
        pk.places = None;
        pk.place_geo = BTreeMap::new();
    }
    probs
}

fn pack_id() -> Chk {
    ck(|fl, v, f| {
        let s = text(fl, v, f)?;
        if !is_pack_id(s) {
            return fl.err("bad_pack_id", kw!(f = f, v = s));
        }
        Ok(v.clone())
    })
}

pub(crate) fn check_rewards(pack: &Rc<RefCell<Pack>>, path: &str) -> Vec<Problem> {
    let mut fl = File::new(pack, path);
    let (mut probs, out) = run_file(&mut fl, |fl, data| {
        walk(
            fl,
            data,
            &[
                fd(
                    "titles",
                    array_of(
                        c_table(
                            vec![fd("id", c_id()).req(), fd("text", c_text(1, 32)).req()],
                            None,
                        ),
                        0,
                        64,
                        Some("title"),
                    ),
                )
                .def_v(empty_list()),
                fd(
                    "looks",
                    array_of(
                        c_table(
                            vec![
                                fd("id", c_id()).req(),
                                fd("name", c_text(1, 32)).req(),
                                fd("sheet", c_packpath("", ".png")).req(),
                                fd("ships", c_unique_ids(c_int_r(1.0, 8.0, false), 1, 8)).req(),
                            ],
                            None,
                        ),
                        0,
                        64,
                        Some("look"),
                    ),
                )
                .def_v(empty_list()),
                fd(
                    "items",
                    array_of(
                        c_table(
                            vec![
                                fd("id", c_id()).req(),
                                fd("name", c_text(1, 32)).req(),
                                fd("text", c_text(0, 200)).def(""),
                                fd("stack", c_int_r(1.0, 1000.0, false)).def(1),
                                fd("cosmetic", c_bool()).def(true),
                            ],
                            None,
                        ),
                        0,
                        128,
                        Some("item"),
                    ),
                )
                .def_v(empty_list()),
                fd("uses_banners", c_unique_ids(pack_id(), 0, 16)).def_v(empty_list()),
            ],
        )
    });
    let Some(out) = out else {
        return probs;
    };
    let ids = |key: &str| -> BTreeSet<String> {
        out.get(key)
            .as_list()
            .unwrap_or(&[])
            .iter()
            .filter_map(|x| x.get("id").as_str().map(String::from))
            .collect()
    };
    {
        let mut pk = pack.borrow_mut();
        pk.items = Some(ids("items"));
        pk.titles = Some(ids("titles"));
        pk.looks = Some(ids("looks"));
        pk.uses_banners = Some(
            out.get("uses_banners")
                .as_list()
                .unwrap_or(&[])
                .iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect(),
        );
    }
    for (i, it) in out.get("items").as_list().unwrap_or(&[]).iter().enumerate() {
        if !it.get("cosmetic").truthy() {
            probs.push(fl.problem("stat_item", kw!(f = format!("items[{i}]"))));
        }
    }
    probs
}

pub(crate) fn check_loot(pack: &Rc<RefCell<Pack>>, path: &str) -> Vec<Problem> {
    let mut fl = File::new(pack, path);
    let (probs, out) = run_file(&mut fl, |fl, data| {
        let scales = ["chance_scale", "points_scale", "credits_scale"]
            .iter()
            .map(|k| fd(k, c_num_r(0.0, 10.0, false)).def(1))
            .collect();
        walk(
            fl,
            data,
            &[
                fd("drops", array_of(drop_entry(false), 1, 16, None)).req(),
                fd(
                    "variants",
                    c_table(vec![fd("generous", c_table(scales, None))], None),
                ),
            ],
        )
    });
    if let Some(out) = out {
        let stem = path["server/loot/".len()..path.len() - ".toml".len()].to_string();
        pack.borrow_mut().loot_data.insert(stem, out);
    }
    probs
}

pub(crate) fn check_spawners(pack: &Rc<RefCell<Pack>>, path: &str) -> Vec<Problem> {
    let mut fl = File::new(pack, path);
    let fields = vec![
        fd("npc", c_ref("NPC", Pool::Npcs)).req(),
        fd("region", c_area()).req(),
        fd("group_size", c_int(1.0, 16.0)).def(1),
        fd("max_alive", c_int(1.0, 64.0)),
        fd("respawn_s", c_int(0.0, 86400.0)).def(30),
        fd("params", c_params()).def_v(Value::Dict(BTreeMap::new())),
    ];
    let spawner = ck(move |fl, v, f| {
        let out = table(fl, v, f, &fields)?;
        let (o2, fs) = (out.clone(), f.to_string());
        fl.later(move |fl| {
            let npc = o2.get("npc").as_str().unwrap_or("").to_string();
            let params = fl.pk().npc_params.get(&npc).cloned().unwrap_or_default();
            for p in params {
                if !o2.get("params").has(&p) {
                    return fl.err("missing_param", kw!(f = &fs, v = &npc, s = format!("${p}")));
                }
            }
            Ok(())
        });
        Ok(out)
    });
    let (probs, out) = run_file(&mut fl, |fl, data| {
        walk(
            fl,
            data,
            &[fd("spawner", array_of(spawner, 0, 32, None)).def_v(empty_list())],
        )
    });
    if let Some(out) = out {
        pack.borrow_mut().spawner_data = out.get("spawner").clone();
    }
    probs
}
