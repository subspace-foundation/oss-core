//! The host API: a world built from typed values and driven by host calls
//! gives the same log as the matching `run_npc` input, and staff actions,
//! limits and tile-set regions behave as documented.

use std::collections::{BTreeMap, BTreeSet};

use oss_npc::engine::{
    ArenaSettings, Event, HostCall, KillMode, ModuleSpawner, NpcMotion, PlayerData, PlayerState,
    Region, Room, ScriptError, Scripts, ShipFlight, Shot, ShotSink, SpawnFrom, Waiting, Waypoint,
    WorldError, WorldOptions, ZoneLimits, map_regions,
};
use oss_npc::{CheckContext, World, parse_pack, run_npc_json};
use serde_json::{Value, json};

fn vectors() -> Vec<(String, Value)> {
    let dir = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../oss-conformance/vectors/npc"
    );
    let mut out = Vec::new();
    let mut names: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.file_name().unwrap().to_string_lossy().starts_with("run-"))
        .collect();
    names.sort();
    for p in names {
        let file: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        // the runs the engine accepts; a refusal (npc 0.8.0) has nothing to replay
        for c in file["cases"].as_array().unwrap() {
            if c["expect"].get("ok").is_some() {
                out.push((c["id"].as_str().unwrap().to_string(), c["input"].clone()));
            }
        }
    }
    out
}

fn data_of(p: &Value) -> PlayerData {
    let strs = |k: &str| -> BTreeSet<String> {
        p[k].as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| x.as_str().map(String::from))
            .collect()
    };
    let ints = |k: &str| -> BTreeMap<String, i64> {
        p[k].as_object()
            .into_iter()
            .flatten()
            .map(|(a, b)| (a.clone(), b.as_i64().unwrap()))
            .collect()
    };
    PlayerData {
        flags: strs("flags"),
        items: ints("items"),
        standing: ints("standing"),
        titles: strs("titles"),
        quests: p["quests"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(a, b)| (a.clone(), b.as_str().unwrap().to_string()))
            .collect(),
    }
}

/// Runs `inp` with its players and script entries replaced by host calls:
/// `set_player` before each tick with the track's position, and each script
/// entry as the matching call, in order.
fn replay(inp: &Value) -> Value {
    let tracks = World::from_json(inp).unwrap();
    let mut stripped = inp.clone();
    // a spawn's calls stay with the spawn (npc 0.32.0), which is not
    // replayed; one naming a player needs the player in the input, so those
    // inputs keep their players, and set_player still moves them each tick
    let call_pids = inp["spawns"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|s| s["calls"].as_array().into_iter().flatten())
        .any(|c| !c["pid"].is_null());
    if !call_pids {
        stripped["players"] = json!([]);
    }
    stripped["script"] = json!([]);
    let mut w = World::from_json(&stripped).unwrap();
    let mut script: Vec<(usize, Value)> = inp["script"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .enumerate()
        .collect();
    script.sort_by_key(|(i, s)| (s["tick"].as_i64().unwrap_or(0), *i));
    let mut flags: BTreeMap<i64, (bool, bool)> = tracks
        .players()
        .iter()
        .map(|p| (p.pid, (p.alive, p.present)))
        .collect();
    // npc 0.35.0: a ship_change is the host's ship for the player from then on
    let mut ships: BTreeMap<i64, i64> = tracks.players().iter().map(|p| (p.pid, p.ship)).collect();
    let state =
        |t: i64, k: usize, flags: &BTreeMap<i64, (bool, bool)>, ships: &BTreeMap<i64, i64>| {
            let p = &tracks.players()[k];
            let (x, y) = p.pos(t);
            let (alive, present) = flags[&p.pid];
            PlayerState {
                name: p.name.clone(),
                x,
                y,
                ship: ships[&p.pid],
                freq: p.freq,
                level: p.level,
                alive,
                present,
            }
        };
    let ticks = inp["ticks"].as_i64().unwrap();
    for t in 0..=ticks {
        for (k, p) in tracks.players().iter().enumerate() {
            w.set_player(p.pid, state(t, k, &flags, &ships));
            if t == 0 {
                w.set_player_data(p.pid, data_of(&inp["players"][k]));
            }
        }
        for (_, s) in script
            .iter()
            .filter(|(_, s)| s["tick"].as_i64().unwrap_or(0) == t)
        {
            let npc = s["npc"].as_u64().unwrap_or(0) as usize;
            let pid = s["pid"].as_i64().unwrap_or(0);
            match s["do"].as_str().unwrap() {
                "hit" => w.hit(
                    npc,
                    pid,
                    s["part"].as_str(),
                    s["weapon"].as_str().unwrap_or("bullet"),
                    s["damage"].as_i64().unwrap_or(0),
                ),
                d @ ("death" | "respawn" | "leave" | "enter") => {
                    let Some(k) = tracks.players().iter().position(|p| p.pid == pid) else {
                        continue;
                    };
                    let f = flags.get_mut(&pid).unwrap();
                    match d {
                        "death" => f.0 = false,
                        "respawn" => f.0 = true,
                        "leave" => f.1 = false,
                        _ => f.1 = true,
                    }
                    w.set_player(pid, state(t, k, &flags, &ships));
                }
                "ship_change" => {
                    let Some(k) = tracks.players().iter().position(|p| p.pid == pid) else {
                        continue;
                    };
                    ships.insert(pid, s["ship"].as_i64().unwrap());
                    w.set_player(pid, state(t, k, &flags, &ships));
                }
                "signal" => w.signal(
                    s["npc"].as_u64().map(|n| n as usize),
                    s["name"].as_str().unwrap(),
                ),
                "heal" => w.heal(npc, s["amount"].as_i64().unwrap_or(0)),
                "reset" => w.reset(npc),
                "engage" => w.engage(npc),
                "open" => w.open_dialog(npc, pid),
                "pick" => w.pick(
                    npc,
                    pid,
                    s["node"].as_i64().unwrap(),
                    s["option"].as_i64().unwrap(),
                ),
                "close" => w.close_dialog(npc, pid, s["node"].as_i64()),
                // npc 0.29.0, 0.30.0: the host calls a module makes through a handle
                "set_state" => w
                    .call(npc, HostCall::SetState(s["state"].as_str().unwrap().into()))
                    .unwrap(),
                "say" => w
                    .call(npc, HostCall::Say(s["text"].as_str().unwrap().into()))
                    .unwrap(),
                "set_encounter_open" => w
                    .call(
                        npc,
                        HostCall::SetEncounterOpen(s["open"].as_bool().unwrap()),
                    )
                    .unwrap(),
                "use_skill" => w
                    .call(
                        npc,
                        HostCall::UseSkill {
                            skill: s["skill"].as_str().unwrap().into(),
                            pid: s["pid"].as_i64(),
                        },
                    )
                    .unwrap(),
                "move_to" => w
                    .call(
                        npc,
                        HostCall::MoveTo {
                            x: s["x"].as_i64().unwrap(),
                            y: s["y"].as_i64().unwrap(),
                        },
                    )
                    .unwrap(),
                // npc 0.31.0: a module's spawners
                "spawner_add" => w
                    .spawner_add(&ModuleSpawner {
                        number: s["number"].as_u64().unwrap(),
                        id: s["id"].as_str().unwrap().into(),
                        region: s["region"].as_str().unwrap().into(),
                        max_alive: s["max_alive"].as_i64().unwrap(),
                        respawn_s: s["respawn_s"].as_i64().unwrap(),
                        group_size: s["group_size"].as_i64().unwrap_or(1),
                        params: s["params"]
                            .as_object()
                            .into_iter()
                            .flatten()
                            .map(|(k, v)| (k.clone(), v.as_str().unwrap().to_string()))
                            .collect(),
                    })
                    .unwrap(),
                "spawner_stop" => w.spawner_stop(s["number"].as_u64().unwrap()).unwrap(),
                // npc 0.37.0: a host's damage
                "damage" => w
                    .call(
                        npc,
                        HostCall::Damage {
                            amount: s["amount"].as_i64().unwrap(),
                            pid: s["pid"].as_i64(),
                        },
                    )
                    .unwrap(),
                // npc 0.37.0: a host loot roll is answered at once, between
                // steps, so it is made after this tick's step below
                "roll_loot" => {}
                other => panic!("unknown script entry {other}"),
            }
        }
        w.step(t);
        // the vectors' rolls are in ticks with no other event, so a roll made
        // right after its tick's step logs as run_npc's entry does
        for (_, s) in script
            .iter()
            .filter(|(_, s)| s["tick"].as_i64().unwrap_or(0) == t && s["do"] == "roll_loot")
        {
            let rows = w.roll_loot(s["table"].as_str().unwrap(), s["pid"].as_i64().unwrap());
            assert!(rows.is_ok() || s["table"] == "nope", "{s}");
        }
    }
    json!({
        "events": w.events().iter().map(Event::to_json).collect::<Vec<_>>(),
        "npcs": w.summary(),
    })
}

#[test]
fn every_run_vector_replays_bit_identically_through_host_calls() {
    let all = vectors();
    assert_eq!(all.len(), 138);
    for (id, inp) in &all {
        assert_eq!(replay(inp), run_npc_json(inp).unwrap(), "{id}");
    }
}

#[test]
fn player_data_set_by_the_host_matches_the_input() {
    // every vector again, with dialogue state on its players
    for (id, mut inp) in vectors() {
        // get_mut: indexing an absent key to change it would add players: null
        for p in inp
            .get_mut("players")
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            p["flags"] = json!(["met-warden", "scout"]);
            p["items"] = json!({ "rift-shard": 3 });
            p["standing"] = json!({ "example.pack/rift": 40 });
            p["titles"] = json!(["Wayfarer"]);
            p["quests"] = json!({ "first-light": "active" });
        }
        assert_eq!(replay(&inp), run_npc_json(&inp).unwrap(), "{id}");
    }
}

fn rift_input() -> Value {
    let mut inp: Value = serde_json::from_str(include_str!("data/rift-pack.json")).unwrap();
    inp["regions"] = json!({
        "drone_field": { "x": 2000, "y": 2000, "w": 1200, "h": 900 },
        "rift": { "x": 4000, "y": 4000, "w": 1600, "h": 1600 },
        "rift_centre": { "x": 4700, "y": 4700, "w": 200, "h": 200 },
        "rift_exit": { "x": 5600, "y": 4700, "w": 100, "h": 200 },
        "rift_gate": { "x": 4700, "y": 3900, "w": 200, "h": 100 },
        "rift_north_wall": { "x": 4000, "y": 3950, "w": 1600, "h": 50 },
    });
    inp
}

/// The rift pack without its drone spawner, so only the NPCs a test spawns exist.
fn quiet() -> Value {
    let mut inp = rift_input();
    inp["files"]
        .as_object_mut()
        .unwrap()
        .remove("server/spawners.toml");
    inp
}

fn files_of(inp: &Value) -> oss_npc::NpcPack {
    parse_pack(
        inp["files"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), v.as_str().unwrap().to_string())),
    )
}

fn pixel_regions(inp: &Value) -> BTreeMap<String, Region> {
    inp["regions"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(k, v)| {
            let n = |f: &str| v[f].as_i64().unwrap();
            (
                k.clone(),
                Region::from_pixel_rect(n("x"), n("y"), n("w"), n("h")).unwrap(),
            )
        })
        .collect()
}

fn options(inp: &Value, seed: u64) -> WorldOptions {
    WorldOptions {
        seed,
        regions: pixel_regions(inp),
        sample_every: 25,
        reap: false,
        ..WorldOptions::default()
    }
}

fn pilot(x: i64, y: i64) -> PlayerState {
    PlayerState {
        name: "Pilot".into(),
        x,
        y,
        ship: 1,
        freq: 0,
        level: 10,
        alive: true,
        present: true,
    }
}

fn log(w: &World) -> Vec<Value> {
    w.events().iter().map(Event::to_json).collect()
}

fn evs<'a>(log: &'a [Value], ev: &str) -> Vec<&'a Value> {
    log.iter().filter(|e| e["ev"] == ev).collect()
}

#[test]
fn a_world_from_typed_values_matches_from_json() {
    let mut inp = rift_input();
    inp["seed"] = json!(11);
    inp["ticks"] = json!(400);
    inp["sample_every"] = json!(25);
    inp["players"] = json!([
        { "pid": 1, "name": "Pilot", "level": 10, "track": [{ "tick": 0, "x": 4800, "y": 4600 }, { "tick": 400, "x": 4500, "y": 4900 }] },
        { "pid": 2, "name": "Pilot", "level": 10, "track": [{ "tick": 0, "x": 2500, "y": 2400 }] },
    ]);
    inp["spawns"] = json!([{ "npc": "vesper", "at": [4800, 4800] }]);
    let hits: Vec<Value> = (0..30)
        .map(|k| json!({ "tick": 60 + 10 * k, "do": "hit", "npc": 0, "pid": 1, "damage": 250 }))
        .collect();
    inp["script"] = json!(hits);
    let want = run_npc_json(&inp).unwrap();

    let tracks = World::from_json(&inp).unwrap();
    let mut w = World::new(&files_of(&inp), &CheckContext::default(), options(&inp, 11)).unwrap();
    assert_eq!(w.spawn("vesper", (4800, 4800), BTreeMap::new()), Some(0));
    for t in 0..=400 {
        for p in tracks.players() {
            let (x, y) = p.pos(t);
            w.set_player(p.pid, pilot(x, y));
        }
        if (60..360).contains(&t) && (t - 60) % 10 == 0 {
            w.hit(0, 1, None, "bullet", 250);
        }
        w.step(t);
    }
    assert_eq!(json!(log(&w)), want["events"]);
    assert_eq!(w.summary(), want["npcs"]);
}

#[test]
fn an_invalid_pack_or_pack_id_is_refused_with_the_report() {
    let bad = parse_pack([(
        "server/npcs/x.npc.toml".to_string(),
        "format = 1\nid = \"x\"\n".to_string(),
    )]);
    match World::new(&bad, &CheckContext::default(), WorldOptions::default()) {
        Err(WorldError::InvalidPack(r)) => assert!(!r.problems.is_empty()),
        other => panic!("{:?}", other.err()),
    }
    let inp = rift_input();
    let opts = WorldOptions {
        pack_id: "Not A Pack".into(),
        ..options(&inp, 0)
    };
    assert!(matches!(
        World::new(&files_of(&inp), &CheckContext::default(), opts),
        Err(WorldError::BadPackId)
    ));
}

/// A rift-sentinel at home with a pilot beside it, hit for half its health.
fn wounded_sentinel(seed: u64) -> World {
    let inp = quiet();
    let mut w = World::new(
        &files_of(&inp),
        &CheckContext::default(),
        options(&inp, seed),
    )
    .unwrap();
    w.spawn("rift-sentinel", (4800, 4800), BTreeMap::new())
        .unwrap();
    w.set_player(1, pilot(4850, 4800));
    w.step(0);
    let hp = w.summary()[0]["hp"].as_i64().unwrap();
    w.hit(0, 1, None, "bullet", hp / 2);
    w.step(1);
    w
}

/// npc 0.35.0: a player the host gives ship 9 is spectating, and the engine
/// treats them as dead whatever `alive` says: the NPC drops them, their hit
/// does nothing, and on a ship again they are in the world.
#[test]
fn a_player_on_the_spectator_ship_is_not_in_the_world() {
    let mut w = wounded_sentinel(3);
    assert_eq!(w.summary()[0]["target"], json!(1));
    w.set_player(
        1,
        PlayerState {
            ship: 9,
            ..pilot(4850, 4800)
        },
    );
    w.step(2);
    assert_eq!(
        w.summary()[0]["target"],
        Value::Null,
        "the NPC drops the spectator"
    );
    w.hit(0, 1, None, "bullet", 50);
    for t in 3..60 {
        w.step(t);
    }
    // the hit at tick 3 is not logged: only the one that wounded it at tick 1
    assert!(
        evs(&log(&w), "hit")
            .iter()
            .all(|e| e["tick"].as_i64() < Some(2)),
        "a spectator's hit does nothing"
    );
    assert_eq!(
        w.summary()[0]["target"],
        Value::Null,
        "nor is a spectator taken again"
    );
    w.set_player(1, pilot(4850, 4800));
    for t in 60..120 {
        w.step(t);
    }
    assert_eq!(
        w.summary()[0]["target"],
        json!(1),
        "on a ship again, they are"
    );
}

#[test]
fn kill_pays_rewards_unless_asked_not_to() {
    for (mode, paid) in [(KillMode::Rewards, true), (KillMode::NoRewards, false)] {
        let mut w = wounded_sentinel(3);
        w.kill(0, Some(7), mode);
        w.step(2);
        let l = log(&w);
        let deaths = evs(&l, "death");
        assert_eq!(deaths.len(), 1);
        assert_eq!(deaths[0]["tick"], json!(2));
        assert_eq!(deaths[0]["killer"], json!(7));
        assert_eq!(deaths[0]["contributors"], json!([1]));
        assert_eq!(!evs(&l, "xp").is_empty(), paid, "{mode:?}");
        assert_eq!(w.summary()[0]["alive"], json!(false));
        assert_eq!(w.summary()[0]["hp"], json!(0));
    }
    // a kill with no one to credit
    let mut w = wounded_sentinel(3);
    w.kill(0, None, KillMode::Rewards);
    w.step(2);
    assert_eq!(evs(&log(&w), "death")[0]["killer"], Value::Null);
}

#[test]
fn a_killed_encounter_respawns_as_after_a_killing_hit() {
    let inp = quiet();
    let run = |kill: bool| {
        let mut w =
            World::new(&files_of(&inp), &CheckContext::default(), options(&inp, 5)).unwrap();
        w.spawn("vesper", (4800, 4800), BTreeMap::new()).unwrap();
        w.set_player(1, pilot(4800, 4600));
        // the encounter respawns 600 s (60,000 ticks) after its defeat
        for t in 0..=60_400 {
            if t == 300 {
                if kill {
                    w.kill(0, Some(1), KillMode::Rewards);
                } else {
                    w.hit(0, 1, None, "thor", 1_000_000);
                }
            }
            w.step(t);
        }
        let l = log(&w);
        let pick = |ev: &str| -> Vec<Value> {
            evs(&l, ev)
                .into_iter()
                .map(|e| json!([e["tick"], e["npc"], e["state"]]))
                .collect()
        };
        (pick("death"), pick("encounter"), pick("spawn"))
    };
    let (deaths, enc, spawns) = run(true);
    assert_eq!(deaths.len(), 1);
    assert!(enc.iter().any(|e| e[2] == "defeated"));
    assert_eq!(spawns.len(), 2, "spawned, then respawned");
    assert_eq!(run(false), (deaths, enc, spawns));
}

#[test]
fn reset_returns_an_npc_to_its_spawn_state() {
    let mut w = wounded_sentinel(4);
    let before = w.summary()[0].clone();
    assert!(before["hp"].as_i64() < before["hp_max"].as_i64());
    w.reset(0);
    w.step(2);
    let after = &w.summary()[0];
    assert_eq!(after["hp"], after["hp_max"]);
    let l = log(&w);
    let r = evs(&l, "reset");
    assert_eq!(r.len(), 1);
    assert_eq!(r[0]["tick"], json!(2));
    // at home when reset, before it moves again that tick
    assert_eq!(
        (r[0]["x"].clone(), r[0]["y"].clone()),
        (json!(4800), json!(4800))
    );
    assert_eq!(r[0]["hp"], after["hp_max"]);
}

#[test]
fn reset_mid_encounter_resets_the_encounter() {
    let inp = quiet();
    let mut w = World::new(&files_of(&inp), &CheckContext::default(), options(&inp, 6)).unwrap();
    w.spawn("vesper", (4800, 4800), BTreeMap::new()).unwrap();
    w.set_player(1, pilot(4800, 4600));
    for t in 0..=200 {
        if t == 50 {
            w.hit(0, 1, None, "bullet", 2000);
        }
        w.step(t);
    }
    let engaged = |w: &World| {
        evs(&log(w), "encounter")
            .iter()
            .filter(|e| e["state"] == "engaged")
            .count()
    };
    assert_eq!(engaged(&w), 1);
    w.reset(0);
    w.step(201);
    let l = log(&w);
    let states: Vec<&Value> = evs(&l, "encounter")
        .into_iter()
        .filter(|e| e["tick"] == json!(201))
        .map(|e| &e["state"])
        .collect();
    // the pilot is still in the trigger, so it engages again at once
    assert_eq!(states[..2], [&json!("resetting"), &json!("idle")]);
    let s = &w.summary()[0];
    assert_eq!(s["hp"], s["hp_max"]);
}

#[test]
fn positions_and_damage_are_clamped() {
    let inp = quiet();
    let mut w = World::new(&files_of(&inp), &CheckContext::default(), options(&inp, 0)).unwrap();
    w.set_player(1, pilot(-500, 99_999));
    w.step(0);
    assert_eq!(w.players()[0].pos(0), (0, 16383));

    // damage past the limit is the limit
    let mut a = wounded_sentinel(8);
    let mut b = wounded_sentinel(8);
    a.hit(0, 1, None, "bullet", i64::MAX);
    b.hit(0, 1, None, "bullet", oss_npc::engine::MAX_HIT_DAMAGE);
    a.step(2);
    b.step(2);
    assert_eq!(log(&a), log(&b));
    assert!(evs(&log(&a), "death").len() == 1);
}

#[test]
fn a_negative_hit_is_refused() {
    let mut w = wounded_sentinel(9);
    // pilot 2 joins, beside the sentinel, and only ever hits for less than nothing
    w.set_player(2, pilot(4750, 4800));
    w.step(2);
    let before = w.summary()[0].clone();
    let events = w.events().len();
    w.hit(0, 2, None, "thor", -100);
    w.hit(0, 2, None, "thor", i64::MIN);
    w.step(3);
    assert_eq!(w.summary()[0]["hp"], before["hp"]);
    assert!(evs(&log(&w)[events..], "hit").is_empty());
    // pilot 2 gained no threat and no share: a kill credits pilot 1 alone
    assert_eq!(w.summary()[0]["target"], json!(1));
    w.kill(0, None, KillMode::Rewards);
    w.step(4);
    let l = log(&w);
    assert_eq!(evs(&l, "death")[0]["contributors"], json!([1]));
    let xp: Vec<&Value> = evs(&l, "xp").iter().map(|e| &e["pid"]).collect();
    assert_eq!(xp, [&json!(1)]);
}

#[test]
fn a_heal_is_capped_at_full_health() {
    let mut w = wounded_sentinel(9);
    let s = w.summary()[0].clone();
    let (hp, max) = (s["hp"].as_i64().unwrap(), s["hp_max"].as_i64().unwrap());
    w.heal(0, 100);
    w.step(2);
    assert_eq!(w.summary()[0]["hp"].as_i64().unwrap(), hp + 100);
    w.heal(0, i64::MAX);
    w.heal(0, -5000);
    w.step(3);
    assert_eq!(w.summary()[0]["hp"].as_i64().unwrap(), max);
    let l = log(&w);
    let heals: Vec<(Value, Value)> = evs(&l, "heal")
        .iter()
        .map(|e| (e["tick"].clone(), e["amount"].clone()))
        .collect();
    assert_eq!(
        heals,
        [
            (json!(2), json!(100)),
            (json!(3), json!(max - hp - 100)),
            (json!(3), json!(0))
        ]
    );
    // a heal is no contribution
    w.kill(0, None, KillMode::Rewards);
    w.step(4);
    assert_eq!(evs(&log(&w), "death")[0]["contributors"], json!([1]));
}

#[test]
fn host_calls_past_the_queue_limit_are_dropped_and_counted() {
    let inp = quiet();
    let opts = WorldOptions {
        max_inputs: 3,
        ..options(&inp, 2)
    };
    let mut w = World::new(&files_of(&inp), &CheckContext::default(), opts).unwrap();
    w.spawn("rift-sentinel", (4800, 4800), BTreeMap::new())
        .unwrap();
    w.set_player(1, pilot(4850, 4800));
    for _ in 0..5 {
        w.hit(0, 1, None, "thor", 1);
    }
    assert_eq!(w.dropped_inputs(), 3);
    w.step(0);
    assert_eq!(evs(&log(&w), "hit").len(), 2);
    // the queue is empty again after a step
    w.hit(0, 1, None, "thor", 1);
    w.step(1);
    assert_eq!(evs(&log(&w), "hit").len(), 3);
    assert_eq!(w.dropped_inputs(), 3);
}

#[test]
fn death_and_leave_clear_threat_as_script_entries_do() {
    // pilot 1 out-threats pilot 2, then dies (or leaves, or is removed) and
    // is back before the next step: its threat is gone all the same, so the
    // sentinel turns to pilot 2. (Each NPC update also drops threat on
    // players who are not alive and present, so only a return within the
    // same step shows the removal.)
    let inp = quiet();
    for change in ["death", "leave", "remove"] {
        let mut w =
            World::new(&files_of(&inp), &CheckContext::default(), options(&inp, 1)).unwrap();
        w.spawn("rift-sentinel", (4800, 4800), BTreeMap::new())
            .unwrap();
        w.set_player(1, pilot(4850, 4800));
        w.set_player(2, pilot(4750, 4800));
        for t in 0..=300 {
            match t {
                10 => w.hit(0, 1, None, "thor", 1000),
                12 => w.hit(0, 2, None, "thor", 10),
                100 => match change {
                    "death" => w.set_player(
                        1,
                        PlayerState {
                            alive: false,
                            ..pilot(4850, 4800)
                        },
                    ),
                    "leave" => w.set_player(
                        1,
                        PlayerState {
                            present: false,
                            ..pilot(4850, 4800)
                        },
                    ),
                    _ => w.remove_player(1),
                },
                _ => {}
            }
            if t == 100 {
                w.set_player(1, pilot(4850, 4800));
            }
            w.step(t);
            if t == 50 {
                assert_eq!(w.summary()[0]["target"], json!(1), "{change}");
            }
        }
        assert_eq!(w.summary()[0]["target"], json!(2), "{change}");
    }
}

#[test]
fn dead_npcs_are_dropped_and_indexes_never_reused() {
    let inp = quiet();
    let opts = WorldOptions {
        reap: true,
        ..options(&inp, 2)
    };
    let mut w = World::new(&files_of(&inp), &CheckContext::default(), opts).unwrap();
    w.set_player(1, pilot(100, 100));
    for k in 0..200 {
        let i = w
            .spawn("rift-sentinel", (4800, 4800), BTreeMap::new())
            .unwrap();
        assert_eq!(i, k);
        w.kill(i, None, KillMode::NoRewards);
        w.step(k as i64);
        // a call on a dropped NPC is ignored
        w.hit(i, 1, None, "bullet", 10);
        w.reset(i);
        w.kill(i, None, KillMode::Rewards);
        w.despawn(i);
    }
    w.step(200);
    assert_eq!(w.summary(), json!([]));
    // without reaping every NPC is kept
    let mut keep = World::new(&files_of(&inp), &CheckContext::default(), options(&inp, 2)).unwrap();
    for k in 0..5 {
        let i = keep
            .spawn("rift-sentinel", (4800, 4800), BTreeMap::new())
            .unwrap();
        keep.kill(i, None, KillMode::NoRewards);
        keep.step(k);
    }
    assert_eq!(keep.summary().as_array().unwrap().len(), 5);
}

#[test]
fn a_full_log_counts_what_it_drops() {
    let inp = quiet();
    let opts = WorldOptions {
        max_events: 10,
        ..options(&inp, 2)
    };
    let mut w = World::new(&files_of(&inp), &CheckContext::default(), opts).unwrap();
    w.set_player(1, pilot(4850, 4800));
    w.spawn("rift-sentinel", (4800, 4800), BTreeMap::new())
        .unwrap();
    for t in 0..100 {
        w.hit(0, 1, None, "bullet", 1);
        w.step(t);
    }
    assert_eq!(w.events().len(), 10);
    let dropped = w.dropped_events();
    assert!(dropped >= 90, "{dropped}");
    assert_eq!(w.take_events().len(), 10);
    w.hit(0, 1, None, "bullet", 1);
    w.step(100);
    assert!(!w.events().is_empty());
    assert_eq!(w.dropped_events(), dropped);
}

#[test]
fn a_spawner_logs_one_refusal_until_a_spawn_succeeds() {
    let inp = rift_input();
    let opts = WorldOptions {
        zone: ZoneLimits {
            max_per_arena: 1,
            ..ZoneLimits::default()
        },
        ..options(&inp, 3)
    };
    let mut w = World::new(&files_of(&inp), &CheckContext::default(), opts).unwrap();
    for t in 0..=10_000 {
        w.step(t);
    }
    let l = log(&w);
    // the drone spawner places one of its three, then is refused, again at
    // every respawn period, but logs it once
    assert_eq!(evs(&l, "spawn").len(), 1);
    assert_eq!(evs(&l, "spawn_refused").len(), 1);
    // once the drone dies, a spawn succeeds and a new refusal is logged
    w.kill(0, None, KillMode::NoRewards);
    for t in 10_001..=20_000 {
        w.step(t);
    }
    let l = log(&w);
    assert_eq!(evs(&l, "spawn").len(), 2);
    assert_eq!(evs(&l, "spawn_refused").len(), 2);
    // direct spawns are each logged
    for _ in 0..3 {
        assert_eq!(w.spawn("scrap-drone", (2100, 2100), BTreeMap::new()), None);
    }
    assert_eq!(evs(&log(&w), "spawn_refused").len(), 5);
}

/// A pattern of 1000 shots, a failing condition and behaviour.
struct Noisy;

impl Scripts for Noisy {
    fn condition(&mut self, _name: &str) -> Result<bool, ScriptError> {
        Err(ScriptError::Timeout)
    }
    fn pattern(
        &mut self,
        name: &str,
        _npc: usize,
        _call: usize,
        out: &mut ShotSink,
    ) -> Result<(), ScriptError> {
        if name == "broken" {
            return Err(ScriptError::Failed("attempt to index a nil value".into()));
        }
        for k in 0..1000 {
            out.push(Shot {
                rot: k,
                dx: 1_000_000,
                dy: -1_000_000,
            });
        }
        Ok(())
    }
    fn behaviour(&mut self, _: &str, _: usize, _: i64) -> Result<Option<Waypoint>, ScriptError> {
        Err(ScriptError::Failed("boom".into()))
    }
}

fn scripted(pattern: &str) -> World {
    let npc = format!(
        "format = 1\nid = \"s\"\nname = \"S\"\nattitude = \"hostile\"\nhooks = \"scripts/s.lua\"\n\
         [stats]\nhp = 1000\nship = 3\nspeed = 200\n\
         [behaviour]\ninitial = \"drift\"\naggro_radius = 2000\n\
         states = [ {{ id = \"drift\", kind = \"script\", fn = \"drift\" }} ]\n\
         [[skill]]\nid = \"gated\"\ncooldown_ms = 1000\nunfair_ok = true\nwhen = \"script:ready\"\n\
         steps = [ {{ do = \"emit\", pattern = \"script:{pattern}\", shots = 1 }} ]\n\
         [[skill]]\nid = \"always\"\ncooldown_ms = 1000\nunfair_ok = true\n\
         steps = [ {{ do = \"emit\", pattern = \"script:{pattern}\", shots = 1 }} ]\n"
    );
    let pack = parse_pack([
        ("server/npcs/s.npc.toml".to_string(), npc),
        ("server/scripts/s.lua".to_string(), "-- hooks\n".to_string()),
    ]);
    let opts = WorldOptions {
        scripts: Some(Box::new(Noisy)),
        ..WorldOptions::default()
    };
    let mut w = World::new(&pack, &CheckContext::default(), opts).unwrap_or_else(|e| panic!("{e}"));
    w.set_player(1, pilot(1100, 1000));
    w.spawn("s", (1000, 1000), BTreeMap::new()).unwrap();
    for t in 0..=150 {
        w.step(t);
    }
    w
}

#[test]
fn a_pattern_keeps_only_its_budget_and_counts_the_rest() {
    let w = scripted("fan");
    let l = log(&w);
    let emits = evs(&l, "emit");
    assert!(!emits.is_empty());
    let first = emits[0];
    // EmitsPerNpc is 60 a second
    assert_eq!(first["rot"].as_array().unwrap().len(), 60);
    assert_eq!(first["at"].as_array().unwrap().len(), 60);
    assert_eq!(first["dropped"], json!(940));
    // npc 0.16.0: every shot leaves the nose (facing down, radius 14) along the facing,
    // whatever offset and rotation the script answers
    assert_eq!(first["at"][0], json!([1000, 1014]));
    assert!(first["rot"].as_array().unwrap().iter().all(|r| r == 20));
}

#[test]
fn script_failures_are_logged_and_answer_nothing() {
    let w = scripted("broken");
    let l = log(&w);
    let errors = evs(&l, "script_error");
    let has = |name: &str, error: &str| {
        errors
            .iter()
            .any(|e| e["name"] == name && e["error"] == error && e["npc"] == json!(0))
    };
    assert!(has("ready", "timeout"), "{errors:?}");
    assert!(has("drift", "failed"));
    assert!(has("broken", "failed"));
    // the failing pattern fires nothing, and the NPC stays put
    assert!(evs(&l, "emit").is_empty());
    assert_eq!(w.summary()[0]["x"], json!(1000));
}

// ---------------------------------------------------------------- regions

/// A 4×4-tile L (its top-right quarter missing) and a 5×5 ring around a
/// one-tile hole, at the rift pack's places.
fn tile_regions(inp: &Value) -> BTreeMap<String, Region> {
    let mut r = pixel_regions(inp);
    // drone field: 2000..3200 × 2000..2900 as tiles 125..200 × 125..181, minus its top-right quarter
    r.insert(
        "drone_field".into(),
        Region::from_tile_rects(&[(125, 125, 37, 28), (125, 153, 75, 28)]).unwrap(),
    );
    // rift: tiles 250..350 square, minus the hole 290..310 around rift_centre
    r.insert(
        "rift".into(),
        Region::from_tile_rects(&[
            (250, 250, 100, 40),
            (250, 310, 100, 40),
            (250, 290, 40, 20),
            (310, 290, 40, 20),
        ])
        .unwrap(),
    );
    r
}

#[test]
fn spawner_points_land_in_the_shape_not_its_notch() {
    let inp = rift_input();
    let l_shape = &tile_regions(&inp)["drone_field"];
    for seed in 0..200 {
        let opts = WorldOptions {
            regions: tile_regions(&inp),
            ..options(&inp, seed)
        };
        let mut w = World::new(&files_of(&inp), &CheckContext::default(), opts).unwrap();
        w.step(0);
        let l = log(&w);
        let spawns = evs(&l, "spawn");
        // max_alive 9: three groups of three
        assert_eq!(spawns.len(), 9);
        for s in spawns {
            let (x, y) = (s["x"].as_i64().unwrap(), s["y"].as_i64().unwrap());
            assert!(l_shape.contains(x, y), "seed {seed}: ({x}, {y})");
        }
    }
}

#[test]
fn wandering_drones_pause_only_inside_the_shape() {
    // a drone at rest is at a wander point; over a long run with samples every
    // tick, every position where it stood still is inside the L
    let mut inp = rift_input();
    // flying as a drone (npc 0.16.0): a ship coasts a little past the point it brakes into
    let f = &mut inp["files"]["server/npcs/scrap-drone.npc.toml"];
    *f = json!(f.as_str().unwrap().replace(
        "faction = \"rift\"",
        "faction = \"rift\"\nflight = \"drone\""
    ));
    let l_shape = &tile_regions(&inp)["drone_field"];
    for seed in 0..10 {
        let opts = WorldOptions {
            regions: tile_regions(&inp),
            sample_every: 1,
            ..options(&inp, seed)
        };
        let mut w = World::new(&files_of(&inp), &CheckContext::default(), opts).unwrap();
        for t in 0..=6000 {
            w.step(t);
        }
        let l = log(&w);
        // a drone that stays on one pixel for 10 ticks is pausing at a wander
        // point (moving at 1.2 px a tick, it never stays on one for 2)
        let mut last: BTreeMap<i64, ((i64, i64), u32)> = BTreeMap::new();
        let mut rests = 0;
        for p in evs(&l, "pos") {
            let n = p["npc"].as_i64().unwrap();
            let at = (p["x"].as_i64().unwrap(), p["y"].as_i64().unwrap());
            let e = last.entry(n).or_insert((at, 0));
            *e = if e.0 == at { (at, e.1 + 1) } else { (at, 0) };
            if e.1 == 10 {
                rests += 1;
                assert!(l_shape.contains(at.0, at.1), "seed {seed}: {at:?}");
            }
        }
        assert!(rests > 20, "{rests}");
    }
}

#[test]
fn a_leash_region_with_a_hole_pulls_back_from_the_hole() {
    // Vesper holds at rift_centre, which is in the ring's hole: outside the
    // region though inside its box
    let inp = rift_input();
    let run = |regions: BTreeMap<String, Region>| {
        let opts = WorldOptions {
            regions,
            ..options(&inp, 1)
        };
        let mut w = World::new(&files_of(&inp), &CheckContext::default(), opts).unwrap();
        w.spawn("vesper", (4800, 4800), BTreeMap::new()).unwrap();
        for t in 0..=100 {
            w.step(t);
        }
        evs(&log(&w), "leash").len()
    };
    assert_eq!(run(pixel_regions(&inp)), 0);
    assert!(run(tile_regions(&inp)) > 0);
}

#[test]
fn the_json_tile_form_matches_typed_regions() {
    let mut inp = rift_input();
    inp["regions"]["drone_field"] = json!({ "tiles": [[125, 125, 37, 28], [125, 153, 75, 28]] });
    inp["seed"] = json!(4);
    inp["ticks"] = json!(3000);
    inp["sample_every"] = json!(25);
    let want = run_npc_json(&inp).unwrap();
    let mut w = World::new(
        &files_of(&inp),
        &CheckContext::default(),
        WorldOptions {
            regions: tile_regions(&rift_input())
                .into_iter()
                .filter(|(k, _)| k != "rift")
                .chain([(
                    "rift".to_string(),
                    pixel_regions(&rift_input())["rift"].clone(),
                )])
                .collect(),
            ..options(&rift_input(), 4)
        },
    )
    .unwrap();
    for t in 0..=3000 {
        w.step(t);
    }
    assert_eq!(json!(log(&w)), want["events"]);

    // and a bad tile form is refused
    inp["regions"]["drone_field"] = json!({ "tiles": [[0, 0, 0, 1]] });
    assert!(run_npc_json(&inp).is_err());
}

#[test]
fn a_region_from_an_elvl_map_has_the_same_tiles() {
    use oss_formats::elvl::{Chunk, Metadata};
    use oss_formats::{Level, RegionBitmap};
    // an L and a ring, as tiles
    let l_rects = [(10, 10, 3, 2), (10, 12, 6, 3)];
    let ring_rects = [
        (40, 40, 5, 1),
        (40, 44, 5, 1),
        (40, 41, 1, 3),
        (44, 41, 1, 3),
    ];
    let mut level = Level {
        tileset: None,
        metadata: None,
        tiles: Vec::new(),
        trailing: Vec::new(),
    };
    let mut chunks = Vec::new();
    for (name, rects) in [("l", &l_rects[..]), ("ring", &ring_rects[..])] {
        let mut bmp = RegionBitmap::new();
        for &(x, y, w, h) in rects {
            for ty in y..y + h {
                for tx in x..x + w {
                    bmp.set(tx, ty, true);
                }
            }
        }
        chunks.push(Chunk::Region(oss_formats::Region::new(name, &bmp)));
    }
    level.metadata = Some(Metadata {
        reserved: 0,
        chunks,
    });
    let parsed = Level::parse(&level.to_bytes()).unwrap();
    let regions = map_regions(&parsed).unwrap();
    let as_i64 = |r: &[(u32, u32, u32, u32)]| -> Vec<(i64, i64, i64, i64)> {
        r.iter()
            .map(|&(a, b, c, d)| (a.into(), b.into(), c.into(), d.into()))
            .collect()
    };
    assert_eq!(
        regions["l"],
        Region::from_tile_rects(&as_i64(&l_rects)).unwrap()
    );
    assert_eq!(
        regions["ring"],
        Region::from_tile_rects(&as_i64(&ring_rects)).unwrap()
    );
    assert!(!regions["ring"].contains(42 * 16, 42 * 16));
}

#[test]
fn a_shot_sink_keeps_its_room_and_counts_every_shot() {
    let mut sink = ShotSink::new(3);
    let pushed: Vec<bool> = (0..10)
        .map(|k| {
            sink.push(Shot {
                rot: k,
                dx: 0,
                dy: 0,
            })
        })
        .collect();
    assert_eq!(pushed[..3], [true, true, false]);
    assert_eq!(sink.shots().len(), 3);
    assert_eq!(sink.total(), 10);
    assert_eq!(sink.room(), 0);
}

#[test]
fn npcs_after_a_dropped_one_are_still_found() {
    let inp = quiet();
    let opts = WorldOptions {
        reap: true,
        ..options(&inp, 2)
    };
    let mut w = World::new(&files_of(&inp), &CheckContext::default(), opts).unwrap();
    w.set_player(1, pilot(100, 100));
    for _ in 0..6 {
        w.spawn("rift-sentinel", (4800, 4800), BTreeMap::new())
            .unwrap();
    }
    w.kill(1, None, KillMode::NoRewards);
    w.kill(4, None, KillMode::NoRewards);
    w.step(0);
    let held: Vec<Value> = w
        .summary()
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["npc"].clone())
        .collect();
    assert_eq!(held, [json!(0), json!(2), json!(3), json!(5)]);
    for i in [0, 2, 3, 5] {
        w.hit(i, 1, None, "thor", 7);
    }
    w.step(1);
    let l = log(&w);
    let hit: Vec<Value> = evs(&l, "hit").iter().map(|e| e["npc"].clone()).collect();
    assert_eq!(hit, [json!(0), json!(2), json!(3), json!(5)]);
    assert_eq!(
        w.spawn("rift-sentinel", (4800, 4800), BTreeMap::new()),
        Some(6)
    );
}

/// A behaviour that heads far off the map's right edge.
struct OffMap;

impl Scripts for OffMap {
    fn condition(&mut self, _: &str) -> Result<bool, ScriptError> {
        Ok(false)
    }
    fn pattern(
        &mut self,
        _: &str,
        _: usize,
        _: usize,
        _: &mut ShotSink,
    ) -> Result<(), ScriptError> {
        Ok(())
    }
    fn behaviour(&mut self, _: &str, _: usize, _: i64) -> Result<Option<Waypoint>, ScriptError> {
        Ok(Some(Waypoint {
            to: (1_000_000, -1_000_000),
            speed: Some(400),
        }))
    }
}

#[test]
fn a_script_waypoint_off_the_map_stops_at_its_edge() {
    let npc = "format = 1\nid = \"w\"\nname = \"W\"\nattitude = \"neutral\"\nhooks = \"scripts/w.lua\"\n\
               [stats]\nhp = 100\nship = 1\nspeed = 200\n\
               [behaviour]\ninitial = \"s\"\nstates = [ { id = \"s\", kind = \"script\", fn = \"away\" } ]\n";
    let pack = parse_pack([
        ("server/npcs/w.npc.toml".to_string(), npc.to_string()),
        ("server/scripts/w.lua".to_string(), "-- hooks\n".to_string()),
    ]);
    let opts = WorldOptions {
        scripts: Some(Box::new(OffMap)),
        ..WorldOptions::default()
    };
    let mut w = World::new(&pack, &CheckContext::default(), opts).unwrap();
    w.spawn("w", (16300, 80), BTreeMap::new()).unwrap();
    for t in 0..=300 {
        w.step(t);
    }
    assert_eq!(w.summary()[0]["x"], json!(16383));
    assert_eq!(w.summary()[0]["y"], json!(0));
}

fn spawned(w: &World, id: &str) -> usize {
    evs(&log(w), "spawn")
        .iter()
        .filter(|e| e["id"] == id)
        .count()
}

fn refusals(w: &World) -> usize {
    evs(&log(w), "spawn_refused").len()
}

#[test]
fn a_room_of_0_holds_a_spawner_until_room_is_given() {
    let inp = rift_input();
    let mut w = World::new(&files_of(&inp), &CheckContext::default(), options(&inp, 3)).unwrap();
    w.set_room(Some(0));
    for t in 0..50 {
        w.step(t);
    }
    assert_eq!(spawned(&w, "scrap-drone"), 0);
    assert_eq!(refusals(&w), 1, "logged once for the spawner");
    // its group of three, refused: one entry
    assert_eq!(
        w.take_waiting(),
        vec![Waiting {
            id: "scrap-drone".into(),
            prominence: 0,
            from: SpawnFrom::Spawner(0),
        }]
    );
    // room for two of its group of three: at its next try, 45 s
    // (respawn_s) on, two come and the third waits
    w.set_room(Some(2));
    for t in 50..4600 {
        w.step(t);
    }
    assert_eq!(spawned(&w, "scrap-drone"), 2);
    assert_eq!(w.take_waiting().len(), 1);
    // no bound: it fills up
    w.set_room(None);
    for t in 4600..20_000 {
        w.step(t);
    }
    assert_eq!(spawned(&w, "scrap-drone"), 9);
    assert!(w.take_waiting().is_empty());
}

#[test]
fn removing_an_npc_drops_its_waiting_respawn() {
    for reap in [false, true] {
        let inp = quiet();
        let opts = WorldOptions {
            reap,
            ..options(&inp, 5)
        };
        let mut w = World::new(&files_of(&inp), &CheckContext::default(), opts).unwrap();
        w.spawn("vesper", (4800, 4800), BTreeMap::new()).unwrap();
        w.set_player(1, pilot(4800, 4600));
        w.set_room(Some(0));
        // its respawn comes due at about tick 60,300 and waits for room
        for t in 0..=60_400 {
            if t == 300 {
                w.kill(0, Some(1), KillMode::Rewards);
            }
            w.step(t);
        }
        // its respawn is waiting: refused once, not yet taken
        assert_eq!(refusals(&w), 1, "reap {reap}");
        // removed while its respawn waits, before the host takes the list
        w.despawn(0);
        assert!(w.take_waiting().is_empty(), "reap {reap}: no stale entry");
        w.step(60_401);
        let held = w.summary().as_array().unwrap().len();
        assert_eq!(held, usize::from(!reap), "reap {reap}");
        // it is not listed again, even with room
        w.set_room(Some(1));
        w.step(60_402);
        assert!(w.take_waiting().is_empty(), "reap {reap}");
        assert_eq!(spawned(&w, "vesper"), 1, "reap {reap}: no respawn");
    }
}

#[test]
fn a_refused_host_spawn_returns_none_and_waits() {
    let inp = quiet();
    let mut w = World::new(&files_of(&inp), &CheckContext::default(), options(&inp, 5)).unwrap();
    w.set_room(Some(0));
    assert_eq!(w.spawn("vesper", (4800, 4800), BTreeMap::new()), None);
    assert_eq!(
        w.take_waiting(),
        vec![Waiting {
            id: "vesper".into(),
            prominence: 4,
            from: SpawnFrom::Host,
        }]
    );
    // the host spawns it again itself: nothing retries a host spawn
    w.set_room(None);
    w.step(0);
    assert!(w.take_waiting().is_empty());
    assert_eq!(spawned(&w, "vesper"), 0);
}

/// Vesper wounded below a third of its health with room `room` from the
/// start of the fight: its phase II exit summons three scrap drones. The
/// drones spawned, and what waited.
fn summon_with_room(room: Option<usize>) -> (usize, Vec<Waiting>) {
    let inp = quiet();
    let mut w = World::new(&files_of(&inp), &CheckContext::default(), options(&inp, 5)).unwrap();
    w.spawn("vesper", (4800, 4800), BTreeMap::new()).unwrap();
    w.set_room(room);
    let mut waiting = Vec::new();
    for t in 0..6000 {
        w.set_player(1, pilot(4800, 4600));
        if t >= 100 && t % 100 == 0 {
            w.hit(0, 1, None, "bullet", 1000);
        }
        w.step(t);
        waiting.extend(w.take_waiting());
    }
    (spawned(&w, "scrap-drone"), waiting)
}

#[test]
fn a_room_of_0_refuses_a_summon_and_room_lets_it_happen() {
    let (drones, waiting) = summon_with_room(Some(0));
    assert_eq!(drones, 0);
    // three refused in one step: one entry
    assert_eq!(
        waiting,
        vec![Waiting {
            id: "scrap-drone".into(),
            prominence: 0,
            from: SpawnFrom::Summon(0),
        }]
    );
    assert_eq!(summon_with_room(Some(3)), (3, Vec::new()));
    assert_eq!(summon_with_room(None), (3, Vec::new()));
}

#[test]
fn a_room_of_0_holds_an_encounter_respawn_until_room_is_given() {
    let inp = quiet();
    let mut w = World::new(&files_of(&inp), &CheckContext::default(), options(&inp, 5)).unwrap();
    w.spawn("vesper", (4800, 4800), BTreeMap::new()).unwrap();
    w.set_player(1, pilot(4800, 4600));
    w.set_room(Some(0));
    // it respawns 600 s (60,000 ticks) after its defeat
    // due at about tick 60,300; it waits 300 ticks
    for t in 0..=60_600 {
        if t == 300 {
            w.kill(0, Some(1), KillMode::Rewards);
        }
        w.step(t);
    }
    assert_eq!(spawned(&w, "vesper"), 1, "the host's spawn only");
    assert_eq!(refusals(&w), 1, "logged once while it waits");
    // tried each tick for 300 ticks, never drained: one entry
    assert_eq!(
        w.take_waiting(),
        vec![Waiting {
            id: "vesper".into(),
            prominence: 4,
            from: SpawnFrom::Respawn(0),
        }]
    );
    w.set_room(Some(1));
    w.step(60_601);
    assert_eq!(spawned(&w, "vesper"), 2);
    let l = log(&w);
    let last = evs(&l, "spawn").last().cloned().cloned().unwrap();
    assert_eq!(
        (last["npc"].clone(), last["respawn"].clone()),
        (json!(0), json!(true))
    );
    assert!(w.take_waiting().is_empty());
}

/// The rift with its drone spawner, Vesper killed at tick 300, and no room
/// until tick `at`, when the host gives `room` for that step alone. The
/// spawner is refused at the start and tries again every 4501 ticks; Vesper's
/// respawn is due at about tick 60,300 and tries again every tick, so both
/// are due at [`BOTH_DUE`]. The drones and Vespers spawned, and what waited.
fn both_due_with(at: i64, room: Room) -> (usize, usize, Vec<Waiting>) {
    let inp = rift_input();
    let mut w = World::new(&files_of(&inp), &CheckContext::default(), options(&inp, 5)).unwrap();
    w.spawn("vesper", (4800, 4800), BTreeMap::new()).unwrap();
    w.set_player(1, pilot(4800, 4600));
    w.set_room(Some(0));
    for t in 0..at {
        if t == 300 {
            w.kill(0, Some(1), KillMode::Rewards);
        }
        w.step(t);
    }
    w.take_waiting();
    w.set_spawn_room(Some(room));
    w.step(at);
    let waiting = w.take_waiting();
    (spawned(&w, "scrap-drone"), spawned(&w, "vesper"), waiting)
}

const BOTH_DUE: i64 = 63_014;

#[test]
fn a_grant_goes_to_its_source_ahead_of_a_spawner_due_on_the_same_tick() {
    // one open place: the spawner, first in the step, takes it for one of
    // its group of three, and the rest of the group and the respawn wait
    let (drones, vespers, waiting) = both_due_with(BOTH_DUE, Room::open(1));
    assert_eq!((drones, vespers), (1, 1));
    assert_eq!(
        waiting.iter().map(|w| w.from).collect::<Vec<_>>(),
        vec![SpawnFrom::Spawner(0), SpawnFrom::Respawn(0)]
    );
    // a place granted to the respawn: the spawner is refused, and Vesper
    // comes back
    let room = Room {
        grants: vec![SpawnFrom::Respawn(0)],
        ..Room::default()
    };
    let (drones, vespers, waiting) = both_due_with(BOTH_DUE, room);
    assert_eq!((drones, vespers), (0, 2));
    assert_eq!(
        waiting,
        vec![Waiting {
            id: "scrap-drone".into(),
            prominence: 0,
            from: SpawnFrom::Spawner(0),
        }]
    );
    // a grant and an open place: each gets one
    let room = Room {
        grants: vec![SpawnFrom::Respawn(0)],
        open: 1,
        min_prominence: 0,
    };
    let (drones, vespers, _) = both_due_with(BOTH_DUE, room);
    assert_eq!((drones, vespers), (1, 2));
}

#[test]
fn the_open_places_refuse_a_spawn_below_their_least_prominence() {
    // Vesper (prominence 4) takes the one open place; the drone (0) can't
    let room = Room {
        open: 1,
        min_prominence: 3,
        ..Room::default()
    };
    let (drones, vespers, waiting) = both_due_with(BOTH_DUE, room);
    assert_eq!((drones, vespers), (0, 2));
    assert_eq!(
        waiting.iter().map(|w| w.from).collect::<Vec<_>>(),
        vec![SpawnFrom::Spawner(0)]
    );
    // above every NPC's prominence: neither
    let room = Room {
        open: 2,
        min_prominence: 5,
        ..Room::default()
    };
    let (drones, vespers, waiting) = both_due_with(BOTH_DUE, room);
    assert_eq!((drones, vespers), (0, 1));
    assert_eq!(waiting.len(), 2);
}

/// As [`summon_with_room`], with a [`Room`].
fn summon_with_spawn_room(room: Room) -> (usize, Vec<Waiting>) {
    summon_with_values(room, &[])
}

/// As [`summon_with_spawn_room`], with the arena's `values`.
fn summon_with_values(room: Room, values: &[(&str, i64)]) -> (usize, Vec<Waiting>) {
    let inp = quiet();
    let opts = WorldOptions {
        values: values
            .iter()
            .map(|(k, v)| ((*k).to_string(), oss_npc::Value::Int(*v)))
            .collect(),
        ..options(&inp, 5)
    };
    let mut w = World::new(&files_of(&inp), &CheckContext::default(), opts).unwrap();
    w.spawn("vesper", (4800, 4800), BTreeMap::new()).unwrap();
    w.set_spawn_room(Some(room));
    let mut waiting = Vec::new();
    for t in 0..6000 {
        w.set_player(1, pilot(4800, 4600));
        if t >= 100 && t % 100 == 0 {
            w.hit(0, 1, None, "bullet", 1000);
        }
        w.step(t);
        waiting.extend(w.take_waiting());
    }
    (spawned(&w, "scrap-drone"), waiting)
}

#[test]
fn summons_take_their_grants_and_open_places_by_the_same_rules() {
    let drone = |from| Waiting {
        id: "scrap-drone".into(),
        prominence: 0,
        from,
    };
    // two places granted to Vesper's summons: two of its three drones
    let room = Room {
        grants: vec![SpawnFrom::Summon(0), SpawnFrom::Summon(0)],
        ..Room::default()
    };
    assert_eq!(
        summon_with_spawn_room(room),
        (2, vec![drone(SpawnFrom::Summon(0))])
    );
    // a grant to another source is not theirs
    let room = Room {
        grants: vec![SpawnFrom::Summon(7), SpawnFrom::Spawner(0)],
        ..Room::default()
    };
    assert_eq!(
        summon_with_spawn_room(room),
        (0, vec![drone(SpawnFrom::Summon(0))])
    );
    // open places kept for prominence 1 and above: none for a drone
    let room = Room {
        open: 3,
        min_prominence: 1,
        ..Room::default()
    };
    assert_eq!(
        summon_with_spawn_room(room),
        (0, vec![drone(SpawnFrom::Summon(0))])
    );
    assert_eq!(summon_with_spawn_room(Room::open(3)), (3, Vec::new()));
}

#[test]
fn the_arena_s_prominence_for_an_npc_counts_for_the_open_places() {
    let room = || Room {
        open: 3,
        min_prominence: 3,
        ..Room::default()
    };
    // a drone is prominence 0 by its definition: refused
    assert_eq!(summon_with_values(room(), &[]).0, 0);
    // the arena makes it 3: all three come
    let (drones, waiting) = summon_with_values(room(), &[("prominence.scrap-drone", 3)]);
    assert_eq!((drones, waiting), (3, Vec::new()));
    // and 2: refused, and listed as 2
    let (drones, waiting) = summon_with_values(room(), &[("prominence.scrap-drone", 2)]);
    assert_eq!(drones, 0);
    assert_eq!(
        waiting.iter().map(|w| w.prominence).collect::<Vec<_>>(),
        vec![2]
    );
}

#[test]
fn npc_0_10_0_references_and_indices_not_yet_made() {
    let base = || {
        let mut inp = quiet();
        inp["players"] = json!([{"pid": 1, "track": [{"tick": 0, "x": 2100, "y": 2100}]}]);
        inp["spawns"] = json!([{"npc": "scrap-drone", "at": [2200, 2200]}]);
        inp["ticks"] = json!(20);
        inp
    };
    let run = |script: Value| {
        let mut inp = base();
        inp["script"] = script;
        run_npc_json(&inp)
    };
    // a spawn of an NPC the pack does not have is refused
    let mut ghost = base();
    ghost["spawns"] = json!([{"npc": "ghost", "at": [2200, 2200]}]);
    assert!(run_npc_json(&ghost).is_err());
    // a hit at the spawn's own tick comes before the spawn: it does nothing
    let none = run(json!([])).unwrap();
    let early = json!([{"tick": 0, "do": "hit", "pid": 1, "npc": 0, "damage": 40}]);
    assert_eq!(run(early).unwrap(), none);
    // the same hit a tick later lands
    let later = json!([{"tick": 1, "do": "hit", "pid": 1, "npc": 0, "damage": 40}]);
    let later = run(later).unwrap();
    assert!(
        !evs(later["events"].as_array().unwrap(), "hit").is_empty(),
        "{later}"
    );
    // an entry whose do does not list npc runs whatever its npc
    let death = |npc: Option<i64>| {
        let mut e = json!({"tick": 5, "do": "death", "pid": 1});
        if let Some(n) = npc {
            e["npc"] = n.into();
        }
        run(json!([e])).unwrap()
    };
    assert_eq!(death(Some(9)), death(None));
    // a player starts present: present is not read
    let mut absent = base();
    absent["players"][0]["present"] = json!(false);
    assert_eq!(run_npc_json(&absent).unwrap(), none);
}

// ---- npc 0.16.0: ship flight from the host's ship settings

fn flyer() -> oss_npc::NpcPack {
    let npc = "format = 1\nid = \"s\"\nname = \"S\"\nattitude = \"hostile\"\n\n\
               [stats]\nhp = 1000\nship = 3\nspeed = 200\n\
               [behaviour]\ninitial = \"h\"\n\
               states = [ { id = \"h\", kind = \"hold\", at = [5400, 5000] } ]\n";
    parse_pack([("server/npcs/s.npc.toml".to_string(), npc.to_string())])
}

/// Flies the NPC 400 pixels right for 1000 ticks, returning its motion after
/// each tick and the `pos` sample it logged that tick.
fn fly(ships: BTreeMap<i64, ShipFlight>) -> Vec<(NpcMotion, Value)> {
    let opts = WorldOptions {
        sample_every: 1,
        reap: false,
        ships,
        ..WorldOptions::default()
    };
    let mut w = World::new(&flyer(), &CheckContext::default(), opts).unwrap();
    let i = w.spawn("s", (5000, 5000), BTreeMap::new()).unwrap();
    (0..1000)
        .map(|t| {
            w.step(t);
            let pos = w
                .events()
                .iter()
                .map(Event::to_json)
                .rfind(|e| e["ev"] == "pos" && e["tick"] == t)
                .unwrap();
            (w.motion(i).unwrap(), pos)
        })
        .collect()
}

#[test]
fn ships_set_flight_and_motion_reads_the_engine() {
    // without settings a ship flies with the defaults: up to 2000 milli-pixels a tick
    let free = fly(BTreeMap::new());
    assert_eq!(free.iter().map(|(m, _)| m.vx).max(), Some(2000));
    // ship 3's row caps it at its MaximumSpeed; other ships' rows do not apply
    let slow = ShipFlight {
        initial_speed: 3000,
        maximum_speed: 500,
        ..ShipFlight::default()
    };
    let fast = ShipFlight {
        maximum_speed: 4000,
        ..ShipFlight::default()
    };
    let capped = fly(BTreeMap::from([(3, slow), (4, fast)]));
    assert_eq!(capped.iter().map(|(m, _)| m.vx).max(), Some(500));
    for run in [&free, &capped] {
        // it turns before it thrusts: spawned facing down, it first turns toward the point
        // (3.6 degrees a tick: after 11 ticks it faces rotation 16, still not moving)
        assert_eq!((run[10].0.rot, run[10].0.vx, run[10].0.vy), (16, 0, 0));
        // it ends stopped within a pixel of the point (a ship there stops thrusting), facing right
        let (last, _) = run.last().unwrap();
        assert!((last.x - 5_400_000).abs() <= 1000, "{}", last.x);
        assert_eq!((last.y, last.vx, last.vy, last.rot), (5_000_000, 0, 0, 10));
        assert!(last.alive);
        // motion is the engine's own: the same as the tick's pos sample
        for (m, pos) in run {
            assert_eq!(
                (json!(m.vx), json!(m.vy), json!(m.rot)),
                (pos["vx"].clone(), pos["vy"].clone(), pos["rot"].clone())
            );
            assert_eq!(pos["x"], json!(m.x / 1000));
        }
    }
    let w = World::new(&flyer(), &CheckContext::default(), WorldOptions::default()).unwrap();
    assert_eq!(w.motion(0), None);
}

#[test]
fn ship_flight_from_arena_reads_every_ship() {
    let mut a = ArenaSettings::default();
    a.ships[2].maximum_speed = 1234;
    a.ships[7].initial_rotation = 77;
    let m = ShipFlight::from_arena(&a);
    assert_eq!(
        m.keys().copied().collect::<Vec<_>>(),
        (1..=8).collect::<Vec<_>>()
    );
    for (k, s) in a.ships.iter().enumerate() {
        assert_eq!(m[&(k as i64 + 1)], ShipFlight::from_settings(s));
    }
    assert_eq!(m[&3].maximum_speed, 1234);
    assert_eq!(m[&8].initial_rotation, 77);
}

#[test]
fn ship_settings_are_checked() {
    let npc = "format = 1\nid = \"s\"\nname = \"S\"\nattitude = \"hostile\"\n\n\
               [stats]\nhp = 1000\nship = 3\n\
               [behaviour]\ninitial = \"h\"\nstates = [ { id = \"h\", kind = \"idle\" } ]\n";
    let base = |ships: Value| {
        json!({
            "files": { "server/npcs/s.npc.toml": npc },
            "spawns": [{ "npc": "s", "at": [5000, 5000] }],
            "ticks": 1,
            "ship_settings": ships,
        })
    };
    let rows = "ship_settings is keyed 1 to 8, each an object";
    let six = "a ship's settings are the six flight settings, whole numbers 0-65535";
    for (ships, err) in [
        (json!([]), "ship_settings must be an object"),
        (json!(5), "ship_settings must be an object"),
        (json!({ "9": {} }), rows),
        (json!({ "0": {} }), rows),
        (json!({ "one": {} }), rows),
        (json!({ "3": 400 }), rows),
        (json!({ "3": { "RotationSpeed": 400 } }), six),
        (json!({ "3": { "InitialRotation": 65536 } }), six),
        (json!({ "3": { "InitialRotation": -1 } }), six),
        (json!({ "3": { "InitialRotation": 1.5 } }), six),
        (json!({ "3": { "InitialRotation": "400" } }), six),
    ] {
        assert_eq!(
            run_npc_json(&base(ships.clone())).unwrap_err(),
            err,
            "{ships}"
        );
    }
    let all = json!({ "InitialRotation": 0, "MaximumRotation": 65535, "InitialThrust": 1,
                      "MaximumThrust": 2, "InitialSpeed": 3, "MaximumSpeed": 4 });
    for ok in [Value::Null, json!({}), json!({ "1": {}, "8": all })] {
        assert!(run_npc_json(&base(ok.clone())).is_ok(), "{ok}");
    }
}

#[test]
fn a_host_loot_roll_answers_at_once_and_an_unknown_table_is_refused() {
    let inp = quiet();
    let mut w = World::new(&files_of(&inp), &CheckContext::default(), options(&inp, 1)).unwrap();
    w.set_player(1, pilot(4850, 4800));
    w.step(0);
    // answered between steps: the rows come back and are logged as they are
    let rows = w.roll_loot("vesper", 1).unwrap();
    assert_eq!(
        rows.len(),
        4,
        "every drop of the table, with the whole share"
    );
    assert!(
        rows.iter()
            .all(|e| e.ev == "loot" && e.get("table").as_str() == Some("vesper"))
    );
    assert!(rows.iter().all(|e| e.get("npc").is_null()));
    let logged: Vec<Value> = log(&w).into_iter().filter(|e| e["ev"] == "loot").collect();
    assert_eq!(logged, rows.iter().map(Event::to_json).collect::<Vec<_>>());
    // a table the pack lacks: an error, and a call_refused naming the table
    assert_eq!(
        w.roll_loot("nope", 1).unwrap_err(),
        oss_npc::engine::NpcCallError::UnknownTable
    );
    let refused = log(&w);
    let refused = evs(&refused, "call_refused");
    assert_eq!(refused.len(), 1);
    assert_eq!(refused[0]["table"], json!("nope"));
    assert_eq!(refused[0]["why"], json!("unknown"));
}

#[test]
fn a_host_damage_below_1_is_refused_at_once() {
    let mut w = wounded_sentinel(9);
    for amount in [0, -5, i64::MIN] {
        assert_eq!(
            w.call(
                0,
                HostCall::Damage {
                    amount,
                    pid: Some(1)
                }
            ),
            Err(oss_npc::engine::NpcCallError::BadValue)
        );
    }
    // past the limit it is the limit, as a hit is
    let mut a = wounded_sentinel(8);
    let mut b = wounded_sentinel(8);
    a.call(
        0,
        HostCall::Damage {
            amount: i64::MAX,
            pid: None,
        },
    )
    .unwrap();
    b.call(
        0,
        HostCall::Damage {
            amount: oss_npc::engine::MAX_HIT_DAMAGE,
            pid: None,
        },
    )
    .unwrap();
    a.step(2);
    b.step(2);
    assert_eq!(log(&a), log(&b));
    let l = log(&a);
    let death = evs(&l, "death");
    assert_eq!(death.len(), 1);
    // with no pid the kill is no one's, and pilot 1's earlier hits are still paid
    assert_eq!(death[0]["killer"], Value::Null);
    assert_eq!(death[0]["contributors"], json!([1]));
    assert_eq!(evs(&l, "hit").last().unwrap()["by"], json!("host"));
}

/// Vesper, its encounter's file open to late joiners, engaged by pilot 1;
/// pilot 2 stands outside the rift.
fn open_warden() -> World {
    let mut inp = quiet();
    let key = "server/npcs/vesper.npc.toml";
    let file = inp["files"][key].as_str().unwrap().to_string();
    let file = file.replacen(
        "trigger = \"rift\"\n",
        "trigger = \"rift\"\nlate_join = \"open\"\n",
        1,
    );
    assert!(file.contains("late_join = \"open\""));
    inp["files"][key] = json!(file);
    let mut w = World::new(&files_of(&inp), &CheckContext::default(), options(&inp, 3)).unwrap();
    w.spawn("vesper", (4800, 4800), BTreeMap::new()).unwrap();
    w.set_player(1, pilot(4800, 4600));
    w.set_player(2, pilot(3000, 3000));
    w.engage(0);
    w.step(0);
    w.step(1);
    let l = log(&w);
    assert!(evs(&l, "encounter").iter().any(|e| e["state"] == "engaged"));
    w
}

/// The `hit` events of tick `t`, as (pid, amount, kind, by).
fn hits_at(w: &World, t: i64) -> Vec<(Value, Value, Value, Value)> {
    evs(&log(w), "hit")
        .into_iter()
        .filter(|e| e["tick"] == json!(t))
        .map(|e| {
            (
                e["pid"].clone(),
                e["amount"].clone(),
                e["kind"].clone(),
                e["by"].clone(),
            )
        })
        .collect()
}

#[test]
fn a_host_close_locks_an_open_files_encounter_against_a_late_player() {
    let mut w = open_warden();
    // the file lets pilot 2 in late: its hit and a host damage it names land
    w.set_player(2, pilot(4800, 4700));
    w.hit(0, 2, None, "bullet", 100);
    w.call(
        0,
        HostCall::Damage {
            amount: 100,
            pid: Some(2),
        },
    )
    .unwrap();
    w.step(2);
    let landed = hits_at(&w, 2);
    assert_eq!(landed.len(), 2);
    assert!(
        landed
            .iter()
            .all(|h| h.0 == json!(2) && h.2 == json!("hit"))
    );
    // the host closes it: pilot 3, arriving after, is blocked either way,
    // and a damage that names no player still lands
    w.call(0, HostCall::SetEncounterOpen(false)).unwrap();
    w.step(3);
    w.set_player(3, pilot(4800, 4650));
    w.hit(0, 3, None, "bullet", 100);
    w.call(
        0,
        HostCall::Damage {
            amount: 100,
            pid: Some(3),
        },
    )
    .unwrap();
    w.call(
        0,
        HostCall::Damage {
            amount: 100,
            pid: None,
        },
    )
    .unwrap();
    w.step(4);
    let blocked = (json!(3), json!(0), json!("blocked"));
    let after = hits_at(&w, 4);
    assert_eq!(after.len(), 3, "{after:?}");
    assert_eq!(
        (after[0].0.clone(), after[0].1.clone(), after[0].2.clone()),
        blocked
    );
    assert_eq!(after[0].3, Value::Null, "the player's own hit");
    assert_eq!(
        (after[1].0.clone(), after[1].1.clone(), after[1].2.clone()),
        blocked
    );
    assert_eq!(after[1].3, json!("host"));
    assert_eq!(
        after[2],
        (Value::Null, json!(100), json!("hit"), json!("host"))
    );
}
