//! The host calls of npc 0.29.0–0.32.0 through the host API: what the
//! `run_npc` replay in `host.rs` does not reach (values out of range, a
//! spawn's group and calls, an index no NPC has had).

use std::collections::BTreeMap;

use oss_npc::World;
use oss_npc::engine::{Event, HostCall, KillMode, ModuleSpawner, NpcCallError};
use serde_json::{Value, json};

/// A world with one drone NPC `w` (states `g`, a guard, and `h`, a hold) and
/// a circle `yard`, and nothing spawned.
fn world() -> World {
    let npc = "format = 1\nid = \"w\"\nname = \"W\"\nattitude = \"hostile\"\nflight = \"drone\"\n\n\
               [stats]\nhp = 100\nship = 3\nspeed = 200\n[behaviour]\ninitial = \"g\"\n\
               states = [ { id = \"g\", kind = \"guard\", at = [2000, 2000], radius = 0 }, \
               { id = \"h\", kind = \"hold\" } ]\n";
    World::from_json(&json!({
        "files": {
            "server/npcs/w.npc.toml": npc,
            "server/places.toml": "[circle]\nyard = { x = 3000, y = 3000, r = 100 }\n",
        },
        "ticks": 0,
    }))
    .unwrap()
}

/// The world's events so far, without their ticks.
fn events(w: &World) -> Vec<Value> {
    w.events()
        .iter()
        .map(Event::to_json)
        .map(|mut e| {
            e.as_object_mut().unwrap().remove("tick");
            e
        })
        .collect()
}

/// Module spawner 1 of `w` in `yard`, changed by `f`.
fn spawner(f: impl FnOnce(&mut ModuleSpawner)) -> ModuleSpawner {
    let mut sp = ModuleSpawner {
        number: 1,
        id: "w".into(),
        region: "yard".into(),
        max_alive: 1,
        respawn_s: 0,
        group_size: 1,
        params: BTreeMap::new(),
    };
    f(&mut sp);
    sp
}

#[test]
fn values_out_of_range_are_refused_at_once() {
    let mut w = world();
    assert_eq!(
        w.call(0, HostCall::Say(String::new())),
        Err(NpcCallError::BadValue)
    );
    assert_eq!(
        w.call(0, HostCall::Say("é".repeat(101))),
        Err(NpcCallError::BadValue)
    );
    assert_eq!(w.call(0, HostCall::Say("é".repeat(100))), Ok(()));
    for bad in [
        spawner(|s| s.max_alive = 0),
        spawner(|s| s.max_alive = 65),
        spawner(|s| s.respawn_s = -1),
        spawner(|s| s.respawn_s = 86_401),
        spawner(|s| s.group_size = 17),
        spawner(|s| s.number = 2_147_483_648),
        spawner(|s| {
            s.params.insert("post".into(), String::new());
        }),
    ] {
        assert_eq!(w.spawner_add(&bad), Err(NpcCallError::BadValue), "{bad:?}");
    }
    assert_eq!(w.spawner_stop(2_147_483_648), Err(NpcCallError::BadValue));
    assert_eq!(
        w.spawn_with(
            "w",
            (1000, 1000),
            BTreeMap::new(),
            None,
            &[HostCall::Say(String::new())]
        ),
        Err(NpcCallError::BadValue)
    );
    // nothing was spawned; the one good say names an index no NPC has had
    w.step(0);
    assert!(w.summary().as_array().unwrap().is_empty());
    assert!(events(&w).is_empty(), "{:?}", events(&w));
}

#[test]
fn a_spawns_calls_apply_before_its_first_update() {
    let mut w = world();
    w.step(0);
    let calls = [
        HostCall::SetState("h".into()),
        HostCall::SetState("nope".into()),
        HostCall::Say("Holding.".into()),
    ];
    let m = w
        .spawn_with(
            "w",
            (1000, 1000),
            BTreeMap::new(),
            Some("pair".into()),
            &calls,
        )
        .unwrap();
    assert_eq!(m, Some(0));
    assert_eq!(
        events(&w),
        [
            json!({"ev": "spawn", "npc": 0, "id": "w", "x": 1000, "y": 1000, "hp": 100}),
            json!({"ev": "state", "npc": 0, "from": "g", "to": "h", "why": "host"}),
            json!({"ev": "call_refused", "do": "set_state", "npc": 0, "why": "unknown"}),
            json!({"ev": "say", "npc": 0, "text": "Holding.", "to": "local"}),
        ]
    );
    // in hold from its first update: its guard state never moved it
    for t in 1..=20 {
        w.step(t);
    }
    let s = &w.summary()[0];
    assert_eq!(
        (&s["state"], &s["x"], &s["y"]),
        (&json!("h"), &json!(1000), &json!(1000))
    );
    // a spawn not made drops its calls, unreported
    assert_eq!(
        w.spawn_with("nobody", (1000, 1000), BTreeMap::new(), None, &calls),
        Ok(None)
    );
    assert_eq!(events(&w).len(), 4);
}

#[test]
fn a_call_on_an_index_no_npc_has_had_is_ignored_and_on_a_dead_one_refused() {
    let mut w = world();
    w.call(0, HostCall::Say("before".into())).unwrap();
    w.step(0);
    assert!(events(&w).is_empty());
    w.spawn("w", (1000, 1000), BTreeMap::new()).unwrap();
    w.kill(0, None, KillMode::NoRewards);
    w.step(1);
    w.call(0, HostCall::MoveTo { x: 0, y: 0 }).unwrap();
    w.step(2);
    let last = events(&w).pop().unwrap();
    assert_eq!(
        last,
        json!({"ev": "call_refused", "do": "move_to", "npc": 0, "why": "dead"})
    );
}

#[test]
fn module_spawners_start_refuse_and_stop() {
    let mut w = world();
    w.spawner_add(&spawner(|_| ())).unwrap();
    w.spawner_add(&spawner(|_| ())).unwrap();
    w.spawner_add(&spawner(|s| {
        s.number = 2;
        s.region = "nowhere".into();
    }))
    .unwrap();
    w.spawner_stop(3).unwrap();
    w.step(0);
    let ev = events(&w);
    assert_eq!(
        ev[..3],
        [
            json!({"ev": "call_refused", "do": "spawner_add", "number": 1, "why": "busy"}),
            json!({"ev": "call_refused", "do": "spawner_add", "number": 2, "why": "unknown"}),
            json!({"ev": "call_refused", "do": "spawner_stop", "number": 3, "why": "unknown"}),
        ],
        "{ev:?}"
    );
    assert_eq!(ev[3]["ev"], "spawn", "{ev:?}");
    // stopped, it spawns no more; its NPC stays until it dies
    w.spawner_stop(1).unwrap();
    w.step(1);
    assert!(w.summary()[0]["alive"].as_bool().unwrap());
    w.kill(0, None, KillMode::NoRewards);
    for t in 2..=200 {
        w.step(t);
    }
    assert_eq!(events(&w).iter().filter(|e| e["ev"] == "spawn").count(), 1);
}
