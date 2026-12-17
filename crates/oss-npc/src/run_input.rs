//! The forms of the `run_npc` and `run_quest` inputs (npc 0.9.0), checked
//! before the pack. A wrong one makes the run answer `{ "error": "bad_input" }`.
//!
//! The pack's own inputs (`files`, `settings`, `reserved_ships`,
//! `npc_emit_budget`, `banner_packs`) are not checked here: the pack check
//! reports them, and the run is then refused as for any pack that is not valid.
//! A region's own form is checked where the region is used, since a pack place
//! of the same name hides it.

use serde_json::{Map, Value as J};

/// The members each `run_npc` script entry needs, by its `do`, as the spec
/// lists them.
fn npc_needs(kind: &str) -> &'static [&'static str] {
    match kind {
        "hit" => &["pid", "npc", "damage"],
        "death" | "respawn" | "leave" | "enter" => &["pid"],
        "signal" => &["name"],
        "engage" | "reset" => &["npc"],
        "open" => &["pid", "npc"],
        "pick" => &["pid", "npc", "node", "option"],
        "close" => &["pid", "npc", "node"],
        "heal" => &["npc", "amount"],
        _ => &[],
    }
}

/// The members each `run_quest` script entry needs, by its `ev`, as the spec
/// lists them.
fn quest_needs(kind: &str) -> &'static [&'static str] {
    match kind {
        "talk" => &["pid", "npc", "node"],
        "choice" => &["pid", "npc", "node", "option"],
        "start_quest" => &["pid", "quest"],
        "prize" => &["pid", "kind"],
        "attach" | "hit_taken" | "death" | "respawn" | "leave_arena" | "enter_arena" => &["pid"],
        "kill" => &["pid", "npc"],
        "ship_change" => &["pid", "ship"],
        "ball_carry" | "ball_drop" => &["pid", "ball"],
        "ball_goal" => &["ball"],
        "flag_pickup" | "flag_drop" => &["pid", "flag"],
        "npc_arrive" => &["npc", "at"],
        "npc_hp" => &["npc", "hp"],
        "npc_death" => &["npc"],
        "npc_phase" => &["npc", "phase"],
        "npc_state" => &["npc", "state"],
        "npc_move" => &["npc", "x", "y"],
        "signal" => &["name"],
        "world" => &["flag"],
        _ => &[],
    }
}

/// A whole number (a JSON integer, not `1.0`).
fn whole(v: &J) -> bool {
    v.is_i64() || v.is_u64()
}

/// A whole number, 0 or more.
fn count(v: &J) -> bool {
    v.is_u64()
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
    for p in list_of("players", &J::is_object)? {
        if !p.get("pid").is_some_and(whole) {
            return bad("a player needs a whole-number pid");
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
        if given("pid").is_some_and(|v| !whole(v)) {
            return bad("a script entry's pid is a whole number");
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
    if !inp.get("ticks").is_some_and(count) {
        return bad("ticks must be a whole number, 0 or more");
    }
    if quest {
        if inp.get("clock").is_some_and(|c| !whole(c)) {
            return bad("clock must be a whole number");
        }
        return Ok(());
    }
    for s in list_of("spawns", &J::is_object)? {
        let point = s["at"]
            .as_array()
            .is_some_and(|at| at.len() == 2 && at.iter().all(whole));
        if !s["npc"].is_string() || !point || s.get("tick").is_some_and(|t| !whole(t)) {
            return bad(
                "a spawn needs an npc id, an at [x, y] of whole numbers and a whole-number tick",
            );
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
    fn quest_forms() {
        let q = |k: &str, v: J| {
            let mut b = with("script", json!([]));
            b.as_object_mut().unwrap().remove("spawns");
            b[k] = v;
            check(&b, true)
        };
        assert_eq!(q("clock", json!(5)), Ok(()));
        assert!(q("clock", json!(1.5)).is_err());
        assert!(q("scripts", json!({"f": 1})).is_err());
        assert_eq!(q("scripts", json!({"f": true})), Ok(()));
        let world = |set: J| json!([{"tick": 0, "ev": "world", "flag": "f", "set": set}]);
        assert!(q("script", world(json!(1))).is_err());
        assert!(q("script", json!([{"tick": 0, "ev": "world", "flag": 1}])).is_err());
        assert!(q("script", json!([{"tick": 0, "ev": "kill", "pid": 1}])).is_err());
        // run_quest takes no spawns, sample_every or zone: none is checked
        assert_eq!(q("sample_every", json!(-1)), Ok(()));
    }
}
