//! The forms of the `run_npc` and `run_quest` inputs (npc 0.10.0), checked
//! before the pack. A wrong one makes the run answer `{ "error": "bad_input" }`.
//!
//! The pack's own inputs (`files`, `settings`, `reserved_ships`,
//! `npc_emit_budget`, `banner_packs`) are not checked here: the pack check
//! reports them, and the run is then refused as for any pack that is not valid.
//! A region's own form is checked where the region is used, since a pack place
//! of the same name hides it.

use serde_json::{Map, Value as J};

/// The most ticks a run covers, one day at 100 Hz (npc 0.10.0): the quest
/// engine's [`crate::quest::MAX_TICKS`], for `run_npc` too.
pub(crate) const MAX_RUN_TICKS: u64 = crate::quest::MAX_TICKS as u64;

/// The members each `run_npc` script entry needs, by its `do`, as the spec
/// lists them.
pub(crate) fn npc_needs(kind: &str) -> &'static [&'static str] {
    match kind {
        "hit" => &["pid", "npc", "damage"],
        "death" | "respawn" | "leave" | "enter" => &["pid"],
        "signal" => &["name"],
        "engage" | "reset" => &["npc"],
        "open" => &["pid", "npc"],
        "pick" => &["pid", "npc", "node", "option"],
        "close" => &["pid", "npc", "node"],
        "heal" => &["npc", "amount"],
        // npc 0.29.0: the host calls a server module makes through a handle
        "set_state" => &["npc", "state"],
        "say" => &["npc", "text"],
        "set_encounter_open" => &["npc", "open"],
        // npc 0.30.0; use_skill's pid is optional
        "use_skill" => &["npc", "skill"],
        "move_to" => &["npc", "x", "y"],
        // npc 0.31.0: a module's spawners; group_size and params are optional
        "spawner_add" => &["number", "id", "region", "max_alive", "respawn_s"],
        "spawner_stop" => &["number"],
        // npc 0.35.0: a player changes ship, 9 into spectator mode
        "ship_change" => &["pid", "ship"],
        // npc 0.37.0: a host's damage (its pid optional) and a host loot roll
        "damage" => &["npc", "amount"],
        "roll_loot" => &["table", "pid"],
        _ => &[],
    }
}

/// The host calls that name an NPC (npc 0.29.0, 0.30.0, 0.37.0): a script
/// entry, or one of a spawn's `calls` (npc 0.32.0).
pub(crate) const HOST_CALLS: [&str; 6] = [
    "set_state",
    "say",
    "set_encounter_open",
    "use_skill",
    "move_to",
    "damage",
];

/// The largest module spawner number (npc 0.31.0).
pub(crate) const MAX_SPAWNER_NUMBER: u64 = 2_147_483_647;

/// The members each `run_quest` script entry needs, by its `ev`, as the spec
/// lists them.
pub(crate) fn quest_needs(kind: &str) -> &'static [&'static str] {
    match kind {
        "talk" => &["pid", "npc", "node"],
        "choice" => &["pid", "npc", "node", "option"],
        "start_quest" => &["pid", "quest"],
        "prize" => &["pid", "kind"],
        "attach" | "hit_taken" | "death" | "respawn" | "leave_arena" | "enter_arena" => &["pid"],
        "kill" => &["pid", "npc"],
        "ship_change" => &["pid", "ship"],
        // npc 0.17.0: a team change or spectating
        "freq_change" => &["pid", "freq"],
        // npc 0.19.0: and `ball` or `arena_ball`, exactly one
        // npc 0.27.0: and a ball's carry ended with no drop
        "ball_carry" | "ball_drop" | "ball_lost" => &["pid"],
        // npc 0.25.0: and `flag` or `arena_flag`, exactly one; npc 0.26.0: a
        // flag's carry ended with no drop
        "flag_pickup" | "flag_drop" | "flag_lost" => &["pid"],
        "npc_arrive" => &["npc", "at"],
        "npc_hp" => &["npc", "hp"],
        "npc_death" => &["npc"],
        "npc_phase" => &["npc", "phase"],
        "npc_state" => &["npc", "state"],
        "npc_move" => &["npc", "x", "y"],
        // npc 0.24.0: an NPC removed without dying
        "npc_gone" => &["npc"],
        "signal" => &["name"],
        "world" => &["flag"],
        _ => &[],
    }
}

/// The flight settings `ship_settings` may give a ship (npc 0.16.0).
const SHIP_KEYS: &[&str] = &[
    "InitialRotation",
    "MaximumRotation",
    "InitialThrust",
    "MaximumThrust",
    "InitialSpeed",
    "MaximumSpeed",
];

/// A whole number (a JSON integer, not `1.0`).
fn whole(v: &J) -> bool {
    v.is_i64() || v.is_u64()
}

/// A whole number, 0 or more.
fn count(v: &J) -> bool {
    v.is_u64()
}

/// Text.
fn text(v: &J) -> bool {
    v.is_string()
}

/// A list of text.
fn texts(v: &J) -> bool {
    v.as_array().is_some_and(|l| l.iter().all(J::is_string))
}

/// An object whose every value passes `test`.
fn object_of(v: &J, test: fn(&J) -> bool) -> bool {
    v.as_object().is_some_and(|o| o.values().all(test))
}

/// A ship, a whole number from 1 (Warbird) to 8 (Shark), one more than the
/// game's 0–7.
fn ship(v: &J) -> bool {
    v.as_u64().is_some_and(|s| (1..=8).contains(&s))
}

/// A script entry's ship: a [`ship`], or 9, the spectator ship, for going
/// into spectator mode (npc 0.27.0 in `run_quest`, 0.35.0 in `run_npc`). A
/// starting ship stays 1–8.
fn script_ship(v: &J) -> bool {
    v.as_u64().is_some_and(|s| (1..=9).contains(&s))
}

/// A frequency a host reports: a whole number from 0 to 9999 (npc 0.17.0).
fn freq(v: &J) -> bool {
    v.as_u64().is_some_and(|f| f <= 9999)
}

/// The form of a player's member, when given (npc 0.10.0); `None` for a
/// member without one.
fn player_form(m: &str, quest: bool) -> Option<fn(&J) -> bool> {
    Some(match m {
        "name" => text,
        "level" => |v| v.as_u64().is_some_and(|l| l >= 1),
        "ship" => ship,
        "freq" => whole,
        "flags" | "titles" => texts,
        "items" | "standing" => |v| object_of(v, whole),
        "quests" => |v| object_of(v, text),
        "xp" | "credits" if quest => count,
        "looks" | "banners" if quest => texts,
        "wearing" if quest => text,
        _ => return None,
    })
}

/// The form of a script entry's member, by its name, in any entry, when given
/// and not null (npc 0.10.0); `None` for a member without one here. `kind` is
/// the entry's `do` or `ev`.
fn script_form(m: &str, kind: &str, quest: bool) -> Option<fn(&J) -> bool> {
    Some(match (quest, m) {
        (false, "part" | "weapon" | "name") => text,
        // npc 0.37.0: a host damage deals 1 or more
        (false, "amount") if kind == "damage" => |v| whole(v) && v.as_i64().is_some_and(|n| n >= 1),
        (false, "damage" | "amount") => whole,
        // npc 0.37.0: a roll_loot's loot table
        (false, "table") => text,
        (false, "node" | "option") => count,
        // npc 0.29.0
        (false, "state") => text,
        (false, "text") => |v| v.as_str().is_some_and(|s| (1..=200).contains(&s.len())),
        (false, "open") => J::is_boolean,
        // npc 0.30.0
        (false, "skill") => text,
        (false, "x" | "y") => whole,
        // npc 0.31.0, with a pack spawner's ranges
        (false, "number") => |v| v.as_u64().is_some_and(|n| n <= MAX_SPAWNER_NUMBER),
        (false, "id" | "region") => text,
        (false, "max_alive") => |v| v.as_i64().is_some_and(|n| (1..=64).contains(&n)),
        (false, "respawn_s") => |v| v.as_i64().is_some_and(|n| (0..=86_400).contains(&n)),
        (false, "group_size") => |v| v.as_i64().is_some_and(|n| (1..=16).contains(&n)),
        // npc 0.35.0: a ship_change's ship
        (false, "ship") => script_ship,
        (false, "params") => |v| {
            v.as_object().is_some_and(|o| {
                o.values()
                    .all(|s| s.as_str().is_some_and(|s| (1..=64).contains(&s.len())))
            })
        },
        (true, "npc") => |v| count(v) || text(v),
        (true, "node" | "quest" | "kind" | "at" | "phase" | "state" | "name") => text,
        (true, "option" | "ball") => count,
        (true, "flag") if kind == "world" => text,
        (true, "flag") => count,
        (true, "ship") => script_ship,
        // npc 0.17.0
        (true, "freq") => freq,
        // a fraction of the NPC's health
        (true, "hp") => |v| v.as_f64().is_some_and(|h| (0.0..=1.0).contains(&h)),
        (true, "x" | "y") => whole,
        // npc 0.19.0: one of the arena's own balls, by its id
        (true, "arena_ball") => |v| v.as_u64().is_some_and(|b| b <= 255),
        // npc 0.25.0: one of the arena's own flags, by its id
        (true, "arena_flag") => |v| v.as_u64().is_some_and(|f| f <= 255),
        // npc 0.20.0: one of several NPCs of one id, by the host's number for it
        (true, "instance") => |v| v.as_u64().is_some_and(|i| i <= 2_147_483_647),
        _ => return None,
    })
}

/// A member that is absent or `null`: in a script entry, a member its list
/// marks optional, given as `null`, is as if absent.
fn absent(o: &Map<String, J>, m: &str) -> bool {
    o.get(m).is_none_or(J::is_null)
}

/// Checks the form of a `run_npc` (`quest` false) or `run_quest` input.
pub(crate) fn check(inp: &J, quest: bool) -> Result<(), String> {
    let bad = |what: &str| Err(what.to_string());
    let Some(inp) = inp.as_object() else {
        return bad("the input must be an object");
    };
    // An absent list is empty; any other value, null too, must be a list.
    let list_of = |k: &str, test: &dyn Fn(&J) -> bool| -> Result<&[J], String> {
        match inp.get(k) {
            None => Ok(&[]),
            Some(J::Array(v)) if v.iter().all(test) => Ok(v),
            Some(_) => Err(format!("{k} has the wrong form")),
        }
    };
    if inp
        .get("regions")
        .is_some_and(|r| !r.is_null() && !r.is_object())
    {
        return bad("regions must be an object, name to region");
    }
    // seed: absent (0) or a whole number from 0 to 2^64 - 1; pack_id: absent or a pack id
    if inp.get("seed").is_some_and(|s| !s.is_u64()) {
        return bad("seed must be an integer from 0 to 2^64 - 1");
    }
    if inp
        .get("pack_id")
        .is_some_and(|p| !p.as_str().is_some_and(crate::check::fields::is_pack_id))
    {
        return bad("pack_id must be a pack id");
    }
    // file_packs, absent or pack path to pack id: run_quest's since npc
    // 0.36.0, run_npc's since 0.41.0
    if inp.get("file_packs").is_some_and(|f| {
        !f.as_object().is_some_and(|f| {
            f.values()
                .all(|p| p.as_str().is_some_and(crate::check::fields::is_pack_id))
        })
    }) {
        return bad("file_packs must be an object of pack ids");
    }
    if inp
        .get("values")
        .is_some_and(|v| !v.is_null() && !v.is_object())
    {
        return bad("values must be an object");
    }
    match inp.get("scripts") {
        None => {}
        Some(J::Object(answers)) => {
            if quest && !answers.values().all(J::is_boolean) {
                return bad("a run_quest script answer must be true or false");
            }
        }
        Some(_) => return bad("scripts must be an object"),
    }
    list_of("world", &J::is_string)?;
    let mut pids = std::collections::HashSet::new();
    for p in list_of("players", &J::is_object)?
        .iter()
        .filter_map(J::as_object)
    {
        let Some(pid) = p.get("pid").filter(|v| whole(v)) else {
            return bad("a player needs a whole-number pid");
        };
        // since 0.10.0: one player a pid
        if !pids.insert(pid.to_string()) {
            return bad("a pid is given to one player only");
        }
        if p.iter()
            .any(|(m, v)| player_form(m, quest).is_some_and(|test| !test(v)))
        {
            return bad("a player's member has the wrong form");
        }
        if let Some(track) = p.get("track") {
            let keyframe = |k: &J| {
                ["tick", "x", "y"]
                    .iter()
                    .all(|m| k.get(m).is_some_and(whole))
            };
            if !track
                .as_array()
                .is_some_and(|t| !t.is_empty() && t.iter().all(keyframe))
            {
                return bad("a track is a non-empty list of { tick, x, y } whole numbers");
            }
        }
    }
    let kind_member = if quest { "ev" } else { "do" };
    for e in list_of("script", &J::is_object)?
        .iter()
        .filter_map(J::as_object)
    {
        // a member given, not absent or null; `get`, so no index can panic
        let given = |m: &str| e.get(m).filter(|v| !v.is_null());
        let kind = e.get(kind_member).and_then(J::as_str);
        let (true, Some(kind)) = (e.get("tick").is_some_and(whole), kind) else {
            return Err(format!(
                "a script entry needs a whole-number tick and its {kind_member}"
            ));
        };
        let needs = if quest {
            quest_needs(kind)
        } else {
            npc_needs(kind)
        };
        if needs.iter().any(|m| absent(e, m)) {
            return Err(format!("a {kind} entry needs {}", needs.join(", ")));
        }
        // npc 0.19.0: a ball by its spawn's index or the arena's id, one of them
        if quest
            && matches!(kind, "ball_carry" | "ball_drop" | "ball_goal" | "ball_lost")
            && given("ball").is_some() == given("arena_ball").is_some()
        {
            return Err(format!(
                "a {kind} entry gives ball or arena_ball, exactly one"
            ));
        }
        // npc 0.25.0: a flag by its spawn's index or the arena's id, one of them
        if quest
            && matches!(kind, "flag_pickup" | "flag_drop" | "flag_lost")
            && given("flag").is_some() == given("arena_flag").is_some()
        {
            return Err(format!(
                "a {kind} entry gives flag or arena_flag, exactly one"
            ));
        }
        // npc 0.20.0
        if quest
            && given("instance").is_some()
            && (!matches!(
                kind,
                "npc_move" | "npc_hp" | "kill" | "npc_death" | "npc_gone"
            ) || !given("npc").is_some_and(J::is_string))
        {
            return bad(
                "instance is only on an npc_move, npc_hp, kill, npc_death or npc_gone entry naming an NPC id",
            );
        }
        if given("pid").is_some_and(|v| !whole(v)) {
            return bad("a script entry's pid is a whole number");
        }
        // since 0.10.0: a pid names one of the run's players
        if given("pid").is_some_and(|v| !pids.contains(&v.to_string())) {
            return bad("a script entry's pid names no player");
        }
        // since 0.10.0: every member of a listed name has its form
        if e.iter()
            .any(|(m, v)| !v.is_null() && script_form(m, kind, quest).is_some_and(|test| !test(v)))
        {
            return Err(format!("a {kind} entry's member has the wrong form"));
        }
        if !quest && given("npc").is_some_and(|v| !count(v)) {
            return bad("a run_npc script entry's npc is an index, a whole number, 0 or more");
        }
        if quest
            && kind == "world"
            && (!given("flag").is_some_and(J::is_string)
                || given("set").is_some_and(|v| !v.is_boolean()))
        {
            return bad("a world entry's flag is text and its set, default true, true or false");
        }
    }
    if !inp
        .get("ticks")
        .and_then(J::as_u64)
        .is_some_and(|t| t <= MAX_RUN_TICKS)
    {
        return bad("ticks must be a whole number from 0 to 8,640,000");
    }
    if quest {
        if inp.get("clock").is_some_and(|c| !whole(c)) {
            return bad("clock must be a whole number");
        }
        // npc 0.17.0: the arena's spectator frequency
        if inp.get("spec_freq").is_some_and(|f| !freq(f)) {
            return bad("spec_freq must be a whole number from 0 to 9999");
        }
        return Ok(());
    }
    for s in list_of("spawns", &J::is_object)? {
        // an at on the map: 0-16383 on each axis
        let point = s["at"].as_array().is_some_and(|at| {
            at.len() == 2
                && at
                    .iter()
                    .all(|c| whole(c) && c.as_i64().is_some_and(|c| (0..=16_383).contains(&c)))
        });
        if !s["npc"].is_string() || !point || s.get("tick").is_some_and(|t| !whole(t)) {
            return bad(
                "a spawn needs an npc id, an at [x, y] of whole numbers from 0 to 16383 and a whole-number tick",
            );
        }
        // since 0.10.0: params an object of text, group text
        if s.get("params").is_some_and(|v| !object_of(v, text))
            || s.get("group").is_some_and(|v| !text(v))
        {
            return bad("a spawn's params is an object of text and its group text");
        }
        // npc 0.32.0: calls, when given and not null, the host calls made with
        // the spawn, on its NPC
        match s.get("calls") {
            None | Some(J::Null) => {}
            Some(J::Array(calls)) => {
                for c in calls {
                    let Some(c) = c.as_object() else {
                        return bad("a spawn's calls is a list of objects");
                    };
                    let given = |m: &str| c.get(m).filter(|v| !v.is_null());
                    let Some(kind) = given("do")
                        .and_then(J::as_str)
                        .filter(|k| HOST_CALLS.contains(k))
                    else {
                        return bad("a spawn's call is a host call naming an NPC");
                    };
                    if given("npc").is_some() || given("tick").is_some() {
                        return bad("a spawn's call names no npc and no tick: it is the spawn's");
                    }
                    if npc_needs(kind).iter().any(|m| *m != "npc" && absent(c, m)) {
                        return Err(format!("a {kind} call needs its members"));
                    }
                    if c.iter().any(|(m, v)| {
                        !v.is_null() && script_form(m, kind, false).is_some_and(|test| !test(v))
                    }) {
                        return Err(format!("a {kind} call's member has the wrong form"));
                    }
                    if given("pid").is_some_and(|v| !whole(v)) {
                        return bad("a call's pid is a whole number");
                    }
                    if given("pid").is_some_and(|v| !pids.contains(&v.to_string())) {
                        return bad("a call's pid names no player");
                    }
                }
            }
            Some(_) => return bad("a spawn's calls is a list of objects"),
        }
    }
    if inp.get("sample_every").is_some_and(|s| !count(s)) {
        return bad("sample_every must be a whole number, 0 or more");
    }
    match inp.get("zone") {
        None | Some(J::Null) => {}
        Some(J::Object(zone)) => {
            let limits = ["MaxPerArena", "MaxPerZone", "EmitsPerArena", "EmitsPerNpc"];
            if limits
                .iter()
                .any(|m| zone.get(*m).is_some_and(|v| !count(v)))
            {
                return bad("zone must be an object of whole numbers, 0 or more");
            }
        }
        Some(_) => return bad("zone must be an object of whole numbers, 0 or more"),
    }
    // npc 0.16.0: ship_settings, keyed by ship number as text, of the flight settings
    match inp.get("ship_settings") {
        None | Some(J::Null) => {}
        Some(J::Object(ships)) => {
            for (k, row) in ships {
                if !matches!(k.as_str(), "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8") {
                    return bad("ship_settings is keyed 1 to 8, each an object");
                }
                let Some(row) = row.as_object() else {
                    return bad("ship_settings is keyed 1 to 8, each an object");
                };
                if row.iter().any(|(m, v)| {
                    !SHIP_KEYS.contains(&m.as_str())
                        || !v.as_i64().is_some_and(|v| (0..=65535).contains(&v))
                }) {
                    return bad(
                        "a ship's settings are the six flight settings, whole numbers 0-65535",
                    );
                }
            }
        }
        Some(_) => return bad("ship_settings must be an object"),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::check;
    use serde_json::{Value as J, json};

    fn base() -> J {
        json!({
            "files": {}, "ticks": 0,
            "players": [{"pid": 1, "track": [{"tick": 0, "x": 1, "y": 2}]}],
            "spawns": [{"npc": "drone", "at": [1, 2], "tick": 0}],
            "script": [{"tick": 0, "do": "signal", "name": "go"}],
        })
    }

    fn with(k: &str, v: J) -> J {
        let mut b = base();
        b[k] = v;
        b
    }

    #[test]
    fn well_formed_inputs_pass() {
        assert_eq!(check(&base(), false), Ok(()));
        assert_eq!(check(&with("seed", json!(u64::MAX)), false), Ok(()));
        assert_eq!(
            check(&with("pack_id", json!("example.pack")), false),
            Ok(())
        );
        assert_eq!(check(&with("values", J::Null), false), Ok(()));
        assert_eq!(check(&with("zone", J::Null), false), Ok(()));
        assert_eq!(check(&with("regions", J::Null), false), Ok(()));
        // an optional script member given as null is as if absent
        let sig = json!([{"tick": 0, "do": "signal", "name": "go", "npc": null, "pid": null}]);
        assert_eq!(check(&with("script", sig), false), Ok(()));
        let world = json!([{"tick": 0, "ev": "world", "flag": "f", "set": null}]);
        assert_eq!(check(&with("script", world), true), Ok(()));
    }

    #[test]
    fn each_wrong_form_is_refused() {
        let cases = [
            ("regions", json!(3)),
            ("values", json!([])),
            ("scripts", J::Null),
            ("world", json!([1])),
            ("world", J::Null),
            ("players", json!({})),
            ("players", json!([{"pid": 1.0}])),
            ("players", json!([{"pid": 1, "track": []}])),
            (
                "players",
                json!([{"pid": 1, "track": [{"tick": 0, "x": 1}]}]),
            ),
            (
                "script",
                json!([{"tick": "0", "do": "signal", "name": "go"}]),
            ),
            ("script", json!([{"tick": 0, "name": "go"}])),
            ("script", json!([{"tick": 0, "do": "signal", "name": null}])),
            (
                "script",
                json!([{"tick": 0, "do": "hit", "pid": 1, "npc": -1, "damage": 1}]),
            ),
            ("script", json!([{"tick": 0, "do": "death", "pid": "1"}])),
            ("ticks", json!(-1)),
            ("ticks", J::Null),
            ("spawns", json!([{"npc": 1, "at": [1, 2]}])),
            ("spawns", json!([{"npc": "d", "at": [1.5, 2]}])),
            ("spawns", json!([{"npc": "d", "at": [1, 2], "tick": null}])),
            ("sample_every", json!(-1)),
            ("zone", json!(1)),
            ("zone", json!({"MaxPerArena": 1.5})),
            ("seed", J::Null),
            ("seed", json!(-1)),
            ("pack_id", json!("Not A Pack")),
            ("pack_id", json!(1)),
        ];
        for (k, v) in cases {
            assert!(check(&with(k, v.clone()), false).is_err(), "{k} = {v}");
        }
        assert!(check(&json!([]), false).is_err());
        let mut no_ticks = base();
        no_ticks.as_object_mut().unwrap().remove("ticks");
        assert!(check(&no_ticks, false).is_err());
        assert!(check(&no_ticks, true).is_err());
    }

    #[test]
    fn npc_0_10_0_bounds_references_and_member_forms() {
        use super::MAX_RUN_TICKS;
        // ticks: up to one day of ticks
        assert_eq!(check(&with("ticks", json!(MAX_RUN_TICKS)), false), Ok(()));
        assert!(check(&with("ticks", json!(MAX_RUN_TICKS + 1)), false).is_err());
        assert!(check(&with("ticks", json!(MAX_RUN_TICKS + 1)), true).is_err());
        let p1 = json!({"pid": 1, "track": [{"tick": 0, "x": 1, "y": 2}]});
        // one player a pid; a script pid names a player
        assert!(check(&with("players", json!([p1, p1])), false).is_err());
        let leave = |pid: i64| json!([{"tick": 0, "do": "leave", "pid": pid}]);
        assert_eq!(check(&with("script", leave(1)), false), Ok(()));
        assert!(check(&with("script", leave(2)), false).is_err());
        // each player member's form
        let player = |m: &str, v: J| {
            let mut p = p1.clone();
            p[m] = v;
            with("players", json!([p]))
        };
        for (m, good, wrong) in [
            ("name", json!("Ace"), json!(5)),
            ("level", json!(1), json!(0)),
            ("ship", json!(8), json!(9)),
            ("freq", json!(-1), json!(1.5)),
            ("flags", json!(["won"]), json!("won")),
            ("titles", json!([]), json!([1])),
            ("items", json!({"gem": 2}), json!({"gem": "2"})),
            ("standing", json!({"a/b": -5}), json!({"a/b": 1.5})),
            ("quests", json!({"q": "active"}), json!({"q": 1})),
        ] {
            assert_eq!(check(&player(m, good), false), Ok(()), "{m}");
            assert!(check(&player(m, wrong), false).is_err(), "{m}");
        }
        // run_quest's own player members; run_npc does not read them
        assert!(check(&player("xp", json!(-1)), true).is_err());
        assert_eq!(check(&player("xp", json!(-1)), false), Ok(()));
        assert!(check(&player("wearing", json!(1)), true).is_err());
        // a spawn's params, an object of text, and group, text
        let spawn = |m: &str, v: J| with("spawns", json!([{"npc": "drone", "at": [1, 2], m: v}]));
        assert_eq!(
            check(&spawn("params", json!({"at": "yard"})), false),
            Ok(())
        );
        assert!(check(&spawn("params", json!({"at": 5})), false).is_err());
        assert!(check(&spawn("group", json!(1)), false).is_err());
        // a script member's form, by name, in any entry; damage of either sign
        let entry = |e: J| with("script", json!([e]));
        let hit = json!({"tick": 0, "do": "hit", "pid": 1, "npc": 0, "damage": -50});
        assert_eq!(check(&entry(hit.clone()), false), Ok(()));
        let mut frac = hit.clone();
        frac["damage"] = json!(1.5);
        assert!(check(&entry(frac), false).is_err());
        let stray = json!({"tick": 0, "do": "leave", "pid": 1, "part": 5});
        assert!(check(&entry(stray), false).is_err());
        let quest = |e: J| {
            let mut b = with("script", json!([e]));
            b.as_object_mut().unwrap().remove("spawns");
            check(&b, true)
        };
        let hp = |h: J| quest(json!({"tick": 0, "ev": "npc_hp", "npc": 0, "hp": h}));
        assert_eq!(hp(json!(0.4)), Ok(()));
        assert_eq!(hp(json!(1e-7)), Ok(()));
        assert!(hp(json!(1.5)).is_err());
        let flag = |kind: &str, f: J| quest(json!({"tick": 0, "ev": kind, "pid": 1, "flag": f}));
        assert_eq!(flag("flag_pickup", json!(0)), Ok(()));
        assert!(flag("flag_pickup", json!("red")).is_err());
        let kill = |npc: J| quest(json!({"tick": 0, "ev": "kill", "pid": 1, "npc": npc}));
        assert_eq!(kill(json!("ghost")), Ok(()));
        assert_eq!(kill(json!(7)), Ok(()));
        assert!(kill(json!(1.5)).is_err());
    }

    #[test]
    fn quest_forms() {
        let q = |k: &str, v: J| {
            let mut b = with("script", json!([]));
            b.as_object_mut().unwrap().remove("spawns");
            b[k] = v;
            check(&b, true)
        };
        assert_eq!(q("clock", json!(5)), Ok(()));
        assert!(q("clock", json!(1.5)).is_err());
        // npc 0.17.0: spec_freq and a freq_change's freq are 0 to 9999
        for (f, ok) in [
            (json!(0), true),
            (json!(9999), true),
            (json!(-1), false),
            (json!(10000), false),
            (json!("1"), false),
            (json!(1.5), false),
        ] {
            assert_eq!(q("spec_freq", f.clone()).is_ok(), ok, "spec_freq {f}");
            let change = json!([{"tick": 0, "ev": "freq_change", "pid": 1, "freq": f}]);
            let mut b = with("script", change);
            b.as_object_mut().unwrap().remove("spawns");
            b["players"] = json!([{"pid": 1}]);
            assert_eq!(check(&b, true).is_ok(), ok, "freq_change freq {f}");
        }
        assert!(q("scripts", json!({"f": 1})).is_err());
        assert_eq!(q("scripts", json!({"f": true})), Ok(()));
        // npc 0.36.0: file_packs is pack path to pack id
        let path = "server/quests/q.quest.toml";
        assert_eq!(q("file_packs", json!({})), Ok(()));
        assert_eq!(q("file_packs", json!({path: "example.reef"})), Ok(()));
        for bad in [
            json!({path: "Not A Pack"}),
            json!({path: 1}),
            json!([path]),
            json!("example.reef"),
            J::Null,
        ] {
            assert!(q("file_packs", bad.clone()).is_err(), "file_packs {bad}");
            // npc 0.41.0: run_npc's file_packs has the same form
            assert!(
                check(&with("file_packs", bad.clone()), false).is_err(),
                "run_npc file_packs {bad}"
            );
        }
        let npc = "server/npcs/diver.npc.toml";
        assert_eq!(
            check(&with("file_packs", json!({npc: "example.reef"})), false),
            Ok(())
        );
        let world = |set: J| json!([{"tick": 0, "ev": "world", "flag": "f", "set": set}]);
        assert!(q("script", world(json!(1))).is_err());
        assert!(q("script", json!([{"tick": 0, "ev": "world", "flag": 1}])).is_err());
        assert!(q("script", json!([{"tick": 0, "ev": "kill", "pid": 1}])).is_err());
        // run_quest takes no spawns, sample_every or zone: none is checked
        assert_eq!(q("sample_every", json!(-1)), Ok(()));
    }
}
