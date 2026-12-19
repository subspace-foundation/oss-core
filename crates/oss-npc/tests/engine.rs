//! The NPC engine: the same inputs give a bit-identical event log, and the
//! host API (spawn, hit, despawn, scripts) drives a world as the scripted
//! input does.

use std::collections::BTreeMap;

use oss_npc::engine::{ScriptError, Scripts, Shot, ShotSink, Waypoint};
use oss_npc::{World, run_npc_json};
use proptest::prelude::*;
use serde_json::{Value, json};

/// The spec's example pack (a boss, an elite guard and a drone swarm with a
/// spawner), with map regions laid out for a run.
fn rift(players: Value, spawns: Value, script: Value, seed: u64, ticks: i64) -> Value {
    let mut inp: Value = serde_json::from_str(include_str!("data/rift-pack.json")).unwrap();
    inp["regions"] = json!({
        "drone_field": { "x": 2000, "y": 2000, "w": 1200, "h": 900 },
        "rift": { "x": 4000, "y": 4000, "w": 1600, "h": 1600 },
        "rift_centre": { "x": 4700, "y": 4700, "w": 200, "h": 200 },
        "rift_exit": { "x": 5600, "y": 4700, "w": 100, "h": 200 },
        "rift_gate": { "x": 4700, "y": 3900, "w": 200, "h": 100 },
        "rift_north_wall": { "x": 4000, "y": 3950, "w": 1600, "h": 50 },
    });
    inp["players"] = players;
    inp["spawns"] = spawns;
    inp["script"] = script;
    inp["seed"] = json!(seed);
    inp["ticks"] = json!(ticks);
    inp["sample_every"] = json!(25);
    inp
}

fn arb_input() -> impl Strategy<Value = Value> {
    let player = (0i64..8000, 0i64..8000, 0i64..8000, 0i64..8000, 1i64..30);
    let hit = (0i64..1500, 0i64..3, 1i64..8, 1i64..400, 0usize..3);
    (
        prop::collection::vec(player, 1..8),
        prop::collection::vec(hit, 0..120),
        prop::collection::vec((0usize..3, 1000i64..6000, 1000i64..6000), 1..5),
        any::<u64>(),
    )
        .prop_map(|(ps, hits, spawns, seed)| {
            let n = ps.len() as i64;
            let players: Vec<Value> = ps
                .iter()
                .enumerate()
                .map(|(k, (x0, y0, x1, y1, level))| {
                    json!({ "pid": k as i64 + 1, "name": format!("P{k}"), "level": level,
                            "track": [ { "tick": 0, "x": x0, "y": y0 }, { "tick": 1500, "x": x1, "y": y1 } ] })
                })
                .collect();
            let ids = ["vesper", "scrap-drone", "rift-sentinel"];
            let weapons = ["bullet", "bomb", "shrapnel"];
            let spawns: Vec<Value> =
                spawns.iter().map(|(k, x, y)| json!({ "npc": ids[*k], "at": [x, y] })).collect();
            let count = spawns.len() as i64;
            let script: Vec<Value> = hits
                .iter()
                .map(|(t, npc, pid, dmg, w)| {
                    json!({ "tick": t, "do": "hit", "npc": npc % count, "pid": (pid - 1) % n + 1,
                            "damage": dmg, "weapon": weapons[*w] })
                })
                .collect();
            rift(json!(players), json!(spawns), json!(script), seed, 1500)
        })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(24))]

    #[test]
    fn same_inputs_give_a_bit_identical_log(inp in arb_input()) {
        let a = run_npc_json(&inp).unwrap().to_string();
        let b = run_npc_json(&inp).unwrap().to_string();
        prop_assert_eq!(a, b);
    }
}

#[test]
fn the_seed_changes_random_choices() {
    let players = json!([{ "pid": 1, "track": [{ "tick": 0, "x": 2600, "y": 2400 }] }]);
    let a = run_npc_json(&rift(players.clone(), json!([]), json!([]), 1, 10)).unwrap();
    let b = run_npc_json(&rift(players, json!([]), json!([]), 2, 10)).unwrap();
    // the spawner places its drones at random points of drone_field
    assert_ne!(a["events"], b["events"]);
}

#[test]
fn host_calls_match_the_scripted_input() {
    let players =
        json!([{ "pid": 1, "name": "Ace", "track": [{ "tick": 0, "x": 4800, "y": 5200 }] }]);
    let script =
        json!([{ "tick": 50, "do": "hit", "npc": 0, "pid": 1, "damage": 300, "weapon": "bullet" }]);
    let scripted = rift(
        players.clone(),
        json!([{ "npc": "rift-sentinel", "at": [4800, 4800] }]),
        script,
        7,
        200,
    );
    let want = run_npc_json(&scripted).unwrap()["events"].clone();

    let mut w = World::from_json(&rift(players, json!([]), json!([]), 7, 200)).unwrap();
    assert_eq!(
        w.spawn("rift-sentinel", (4800, 4800), BTreeMap::new()),
        Some(0)
    );
    for t in 0..=200 {
        w.step(t);
        // a host's hit between ticks 49 and 50 lands at the start of tick 50,
        // as the scripted one does
        if t == 49 {
            w.hit(0, 1, None, "bullet", 300);
        }
    }
    let got: Vec<Value> = w.events().iter().map(|e| e.to_json()).collect();
    let hits = |v: &[Value]| -> Vec<(Value, Value, Value, Value)> {
        v.iter()
            .filter(|e| e["ev"] == "hit")
            .map(|e| {
                let f = |k: &str| e[k].clone();
                (f("tick"), f("npc"), f("amount"), f("kind"))
            })
            .collect()
    };
    assert_eq!(hits(&got), hits(want.as_array().unwrap()));
    assert!(!hits(&got).is_empty());
}

#[test]
fn despawn_removes_without_rewards() {
    let players = json!([{ "pid": 1, "track": [{ "tick": 0, "x": 100, "y": 100 }] }]);
    let mut w = World::from_json(&rift(players, json!([]), json!([]), 0, 0)).unwrap();
    w.step(0);
    let n = w
        .spawn("rift-sentinel", (4800, 4800), BTreeMap::new())
        .unwrap();
    w.despawn(n);
    w.step(1);
    w.hit(n, 1, None, "bullet", 100_000);
    let kinds: Vec<&str> = w.events().iter().map(|e| e.ev).collect();
    assert!(
        !kinds.contains(&"death") && !kinds.contains(&"xp"),
        "{kinds:?}"
    );
    assert_eq!(w.summary()[n]["alive"], json!(false));
}

#[test]
fn unknown_or_disabled_npcs_do_not_spawn() {
    let mut inp = rift(json!([]), json!([]), json!([]), 0, 0);
    inp["values"] = json!({ "enabled.vesper": false });
    let mut w = World::from_json(&inp).unwrap();
    assert_eq!(w.spawn("nobody", (0, 0), BTreeMap::new()), None);
    assert_eq!(w.spawn("vesper", (4800, 4800), BTreeMap::new()), None);
}

#[test]
fn an_invalid_pack_or_seed_is_refused() {
    let mut inp = rift(json!([]), json!([]), json!([]), 0, 0);
    inp["seed"] = json!(-1);
    assert!(World::from_json(&inp).is_err());
    let bad =
        json!({ "files": { "server/npcs/x.npc.toml": "format = 1\nid = \"x\"\n" }, "ticks": 0 });
    assert!(run_npc_json(&bad).is_err());
    // npc 0.9.0: a null seed is not 0, and a pack id is checked
    let mut inp = rift(json!([]), json!([]), json!([]), 0, 0);
    inp["seed"] = Value::Null;
    assert!(run_npc_json(&inp).is_err());
    inp["seed"] = json!(0);
    inp["pack_id"] = json!("Not A Pack");
    assert!(run_npc_json(&inp).is_err());
}

#[test]
fn a_region_hidden_by_a_pack_place_is_not_read() {
    let drone = "format = 1\nid = \"drone\"\nname = \"Drone\"\nattitude = \"hostile\"\n\
                 [stats]\nhp = 100\nship = 3\nspeed = 200\n\
                 [behaviour]\ninitial = \"idle\"\nstates = [ { id = \"idle\", kind = \"idle\" } ]\n";
    let run = |regions: Value| {
        run_npc_json(&json!({
            "files": {
                "server/npcs/drone.npc.toml": drone,
                "server/places.toml": "[point]\nhome = [100, 100]\n",
            },
            "regions": regions,
            "spawns": [{ "npc": "drone", "at": [100, 100] }],
            "ticks": 1,
        }))
    };
    let malformed = json!({ "x": 0, "y": 0, "w": 0, "h": 16, "extra": true });
    // the place takes the name: the region's form is never read
    assert!(run(json!({ "home": malformed })).is_ok());
    // a region no place hides is read, and refused
    assert!(run(json!({ "away": malformed })).is_err());
    assert!(run(json!({ "away": [0, 0, 16, 16] })).is_err());
    assert!(run(json!({ "away": { "x": 0, "y": 0, "w": 16, "h": 16 } })).is_ok());
}

struct Fixed;

impl Scripts for Fixed {
    fn condition(&mut self, _name: &str) -> Result<bool, ScriptError> {
        Ok(true)
    }
    fn pattern(
        &mut self,
        _name: &str,
        _npc: usize,
        call: usize,
        out: &mut ShotSink,
    ) -> Result<(), ScriptError> {
        out.push(Shot {
            rot: call as i64,
            dx: 0,
            dy: 0,
        });
        Ok(())
    }
    fn behaviour(
        &mut self,
        _name: &str,
        _npc: usize,
        elapsed: i64,
    ) -> Result<Option<Waypoint>, ScriptError> {
        Ok(Some(Waypoint {
            to: (1000 + elapsed, 1000),
            speed: Some(100),
        }))
    }
}

#[test]
fn a_host_supplies_script_behaviours() {
    let npc = "format = 1\nid = \"w\"\nname = \"W\"\nattitude = \"neutral\"\nflight = \"drone\"\nhooks = \"scripts/w.lua\"\n[stats]\nhp = 100\nship = 1\nspeed = 200\n\
               [behaviour]\ninitial = \"s\"\nstates = [ { id = \"s\", kind = \"script\", fn = \"drift\" } ]\n";
    let inp = json!({
        "files": { "server/npcs/w.npc.toml": npc, "server/scripts/w.lua": "-- hooks\n" },
        "ticks": 0,
    });
    let mut w = World::from_json(&inp).unwrap();
    w.set_scripts(Box::new(Fixed));
    w.spawn("w", (1000, 1000), BTreeMap::new());
    for t in 0..=100 {
        w.step(t);
    }
    // 100 px/s for one second, toward a point moving away at 100 px/s
    assert_eq!(w.summary()[0]["x"], json!(1100));
}
