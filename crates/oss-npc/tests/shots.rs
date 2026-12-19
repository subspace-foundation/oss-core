//! Players' shots: weapon events become oss-sim projectiles that the world
//! steps with its NPCs, hitting their part circles and body circles, with lag
//! compensation, the projectile cap and bit-identical logs.

use std::collections::BTreeMap;

use oss_npc::World;
use oss_npc::engine::{
    Event, Fire, KillMode, MAX_LAG_TICKS, MAX_PROJECTILES, MAX_SHRAPNEL, PlayerState,
};
use oss_sim::{ArenaSettings, Blast, ProjectileKind, direct_damage};
use proptest::prelude::*;
use serde_json::{Value, json};

fn pilot(freq: i64) -> PlayerState {
    PlayerState {
        name: "Pilot".into(),
        x: 5000,
        y: 5000,
        ship: 1,
        freq,
        level: 1,
        alive: true,
        present: true,
    }
}

/// A world of one kind of NPC, `extra` added to its file, with player 1 (on
/// freq 0) far away. `behaviour` is the NPC's `[behaviour]` table body.
fn world_of(stats: &str, behaviour: &str, extra: &str, scripts: Value) -> World {
    // a drone (npc 0.16.0), so it moves at a constant speed the hit tests can
    // reckon with; ship 1 unless the stats name one
    let ship = if stats.contains("ship =") {
        ""
    } else {
        "ship = 1\n"
    };
    let npc = format!(
        "format = 1\nid = \"t\"\nname = \"T\"\nattitude = \"hostile\"\nflight = \"drone\"\nhooks = \"scripts/t.lua\"\n\
         [stats]\nhp = 100000\n{ship}{stats}\n[behaviour]\n{behaviour}\n{extra}"
    );
    let inp = json!({
        "files": { "server/npcs/t.npc.toml": npc, "server/scripts/t.lua": "-- hooks\n" },
        "scripts": scripts,
        "ticks": 0,
    });
    let mut w = World::from_json(&inp).unwrap_or_else(|e| panic!("{e}"));
    w.set_player(1, pilot(0));
    w
}

const IDLE: &str = "initial = \"s\"\nstates = [ { id = \"s\", kind = \"idle\" } ]";
const DRIFT: &str =
    "initial = \"s\"\nstates = [ { id = \"s\", kind = \"script\", fn = \"drift\" } ]";

/// An idle NPC at (1000, 1000), facing down (rotation 20), body radius 14.
fn idle(extra: &str) -> World {
    let mut w = world_of("", IDLE, extra, json!({}));
    w.spawn("t", (1000, 1000), BTreeMap::new()).unwrap();
    w
}

/// An NPC flying right from (1000, 1000) at `speed` pixels a second.
fn drifting(speed: i64, extra: &str) -> World {
    let scripts = json!({ "drift": [ { "tick": 0, "to": [16000, 1000], "speed": speed } ] });
    let mut w = world_of(&format!("speed = {speed}"), DRIFT, extra, scripts);
    w.spawn("t", (1000, 1000), BTreeMap::new()).unwrap();
    w
}

fn bullet(fired: i64, at: (i64, i64), vel: (i64, i64)) -> Fire {
    Fire {
        pid: 1,
        fired,
        at,
        vel,
        kind: ProjectileKind::Bullet,
        ..Fire::default()
    }
}

fn hits(w: &World) -> Vec<Value> {
    w.events()
        .iter()
        .map(Event::to_json)
        .filter(|e| e["ev"] == "hit")
        .collect()
}

fn run(w: &mut World, from: i64, to: i64) {
    for t in from..=to {
        w.step(t);
    }
}

fn x_of(w: &World) -> i64 {
    w.summary()[0]["x"].as_i64().unwrap()
}

fn bullet_damage(level: u8) -> i64 {
    direct_damage(&ArenaSettings::default(), ProjectileKind::Bullet, level, 0) as i64
}

#[test]
fn a_bullet_aimed_at_an_npc_hits_it() {
    let mut w = idle("");
    w.step(0);
    // 5 px a tick, straight up into the body
    w.fire(Fire {
        level: 2,
        ..bullet(1, (1000, 1100), (0, -5000))
    });
    run(&mut w, 1, 100);
    let h = hits(&w);
    assert_eq!(h.len(), 1, "{h:?}");
    assert_eq!(h[0]["npc"], json!(0));
    assert_eq!(h[0]["pid"], json!(1));
    assert_eq!(h[0]["part"], Value::Null);
    assert_eq!(h[0]["amount"], json!(bullet_damage(2)));
    // it reaches the body's edge (y 1014) on its 18th tick of flight
    assert_eq!(h[0]["tick"], json!(1 + 18));
    // a bullet ends on the hit
    assert_eq!(w.live_shots(), 0);
}

#[test]
fn a_bullet_aimed_past_an_npc_misses() {
    let mut w = idle("");
    w.step(0);
    w.fire(bullet(1, (1100, 1100), (0, -5000)));
    // just outside the body circle: 15 px from its centre
    w.fire(bullet(1, (1015, 1100), (0, -5000)));
    run(&mut w, 1, 600);
    assert!(hits(&w).is_empty(), "{:?}", hits(&w));
}

#[test]
fn a_player_on_the_npcs_own_freq_cannot_hit_it() {
    let mut w = idle("");
    // the default NPC freq
    w.set_player(1, pilot(9999));
    w.step(0);
    w.fire(bullet(1, (1000, 1100), (0, -5000)));
    run(&mut w, 1, 100);
    assert!(hits(&w).is_empty());
}

#[test]
fn a_shot_from_an_unknown_player_is_ignored() {
    let mut w = idle("");
    w.step(0);
    w.fire(Fire {
        pid: 2,
        ..bullet(1, (1000, 1100), (0, -5000))
    });
    run(&mut w, 1, 100);
    assert!(hits(&w).is_empty());
    assert_eq!(w.live_shots(), 0);
}

/// A part 30 px ahead of the nose: below the centre while the NPC faces down.
fn gun(active: bool, hp: &str) -> String {
    format!("[[part]]\nid = \"gun\"\noffset = [0, -30]\nradius = 6\nactive = {active}\n{hp}\n")
}

#[test]
fn a_shot_hits_an_active_part_before_the_body() {
    let mut w = idle(&gun(true, ""));
    w.step(0);
    w.fire(bullet(1, (1000, 1100), (0, -5000)));
    run(&mut w, 1, 100);
    let h = hits(&w);
    assert_eq!(h.len(), 1, "{h:?}");
    assert_eq!(h[0]["part"], json!("gun"));
}

#[test]
fn a_shot_at_an_inactive_part_goes_on_to_the_body() {
    let mut w = idle(&gun(false, ""));
    w.step(0);
    w.fire(bullet(1, (1000, 1100), (0, -5000)));
    run(&mut w, 1, 100);
    let h = hits(&w);
    assert_eq!(h.len(), 1, "{h:?}");
    assert_eq!(h[0]["part"], Value::Null);
}

#[test]
fn a_shot_at_an_inactive_part_clear_of_the_body_misses() {
    // across the part's centre (y 1030), 16 px below the body's edge
    let mut active = idle(&gun(true, ""));
    let mut inactive = idle(&gun(false, ""));
    for w in [&mut active, &mut inactive] {
        w.step(0);
        w.fire(bullet(1, (900, 1030), (5000, 0)));
        run(w, 1, 100);
    }
    assert_eq!(hits(&active).len(), 1);
    assert_eq!(hits(&active)[0]["part"], json!("gun"));
    assert!(hits(&inactive).is_empty(), "{:?}", hits(&inactive));
}

#[test]
fn a_shot_at_a_destroyed_part_goes_on_to_the_body() {
    let mut w = idle(&gun(true, "hp = 1"));
    w.step(0);
    w.fire(bullet(1, (1000, 1100), (0, -5000)));
    run(&mut w, 1, 50);
    w.fire(bullet(51, (1000, 1100), (0, -5000)));
    run(&mut w, 51, 150);
    let h = hits(&w);
    assert_eq!(h.len(), 2, "{h:?}");
    assert_eq!(h[0]["part"], json!("gun"));
    assert_eq!(h[1]["part"], Value::Null);
    let destroyed = w
        .events()
        .iter()
        .map(Event::to_json)
        .any(|e| e["ev"] == "part" && e["state"] == "destroyed");
    assert!(destroyed);
}

#[test]
fn a_part_destroyed_by_a_hit_on_the_same_tick_passes_the_next_on() {
    // two bullets side by side: both reach the 1-hp part on the same tick
    let mut w = idle(&gun(true, "hp = 1"));
    w.step(0);
    w.fire(bullet(1, (1000, 1100), (0, -5000)));
    w.fire(bullet(1, (1001, 1100), (0, -5000)));
    run(&mut w, 1, 100);
    let h = hits(&w);
    assert_eq!(h.len(), 2, "{h:?}");
    // the first destroys the part; the second, on the same tick, is not
    // blocked by it: it flies on and hits the body
    assert_eq!(h[0]["part"], json!("gun"));
    assert_eq!(h[0]["tick"], json!(1 + 13));
    assert_eq!(h[1]["part"], Value::Null);
    assert_eq!(h[1]["tick"], json!(1 + 18));
    assert_eq!(h[1]["amount"], json!(bullet_damage(0)));
    assert!(!hits(&w).iter().any(|e| e["kind"] == "blocked"));
}

#[test]
fn a_part_turns_with_the_npc() {
    // flying right it faces rotation 10, so the nose part is 30 px to its right
    let mut w = drifting(
        100,
        "[[part]]\nid = \"gun\"\noffset = [0, -30]\nradius = 8\n",
    );
    run(&mut w, 0, 200);
    let x = x_of(&w);
    // 20 px a tick: at tick 202 it crosses y 1000, where the part is then
    w.fire(bullet(201, (x + 32, 1040), (0, -20_000)));
    run(&mut w, 201, 260);
    let h = hits(&w);
    assert_eq!(h.len(), 1, "{h:?}");
    assert_eq!(h[0]["part"], json!("gun"));
}

/// Records the NPC's x after each step up to `to`.
fn track(w: &mut World, to: i64) -> Vec<i64> {
    (0..=to)
        .map(|t| {
            w.step(t);
            x_of(w)
        })
        .collect()
}

#[test]
fn a_shot_150_ms_old_hits_where_the_npc_was_then() {
    // 3 px a tick; a shot fired 15 ticks ago at where it was then, 20 px
    // below, crosses its line one tick later
    let fired = 101 - 15;
    for (age_fired, want) in [(fired, 1), (101, 0)] {
        let mut w = drifting(300, "");
        let xs = track(&mut w, 100);
        w.fire(bullet(age_fired, (xs[fired as usize], 1020), (0, -20_000)));
        run(&mut w, 101, 200);
        let h = hits(&w);
        assert_eq!(h.len(), want, "fired at {age_fired}: {h:?}");
        if want == 1 {
            // replayed hits land on the step that received the shot
            assert_eq!(h[0]["tick"], json!(101));
        }
    }
}

#[test]
fn a_shot_300_ms_old_counts_from_200_ms_ago() {
    let now = 101;
    let oldest = now - MAX_LAG_TICKS;
    // fired 30 ticks ago: it leaves its fire position 20 ticks ago, so it
    // hits where the NPC was 20 ticks ago and not where it was 30 ticks ago
    for (aim, want) in [(oldest, 1), (now - 30, 0)] {
        let mut w = drifting(300, "");
        let xs = track(&mut w, now - 1);
        w.fire(bullet(now - 30, (xs[aim as usize], 1020), (0, -20_000)));
        run(&mut w, now, 200);
        assert_eq!(hits(&w).len(), want, "aimed at tick {aim}: {:?}", hits(&w));
    }
}

#[test]
fn a_shot_fired_in_the_future_counts_from_now() {
    let mut w = idle("");
    w.step(0);
    w.fire(bullet(1000, (1000, 1100), (0, -5000)));
    run(&mut w, 1, 100);
    let h = hits(&w);
    assert_eq!(h.len(), 1);
    assert_eq!(h[0]["tick"], json!(1 + 18));
}

#[test]
fn the_projectile_past_the_cap_drops_the_oldest() {
    for (mines, want) in [(MAX_PROJECTILES - 1, 1), (MAX_PROJECTILES, 0)] {
        let mut w = idle("");
        // 1 px a tick: it reaches the body on tick 286, before it expires
        w.fire(bullet(0, (1000, 1300), (0, -1000)));
        w.step(0);
        // mines far from the NPC, all on one tick
        for k in 0..mines as i64 {
            w.fire(Fire {
                kind: ProjectileKind::Mine,
                ..bullet(1, (8000 + (k % 64) * 40, 8000 + (k / 64) * 40), (0, 0))
            });
        }
        w.step(1);
        assert_eq!(w.live_shots(), MAX_PROJECTILES.min(mines + 1));
        run(&mut w, 2, 400);
        assert_eq!(hits(&w).len(), want, "{mines} mines");
    }
}

/// A wall column at tile x 69 (pixels 1104..1120), rows 55..70.
fn wall_right() -> oss_sim::TileMap {
    let mut map = oss_sim::TileMap::empty();
    for y in 55..71 {
        map.set(69, y, 1);
    }
    map
}

#[test]
fn a_bombs_shrapnel_is_clamped() {
    let mut w = world_of("", IDLE, "", json!({}));
    w.set_arena(wall_right(), ArenaSettings::default());
    w.step(0);
    w.fire(Fire {
        kind: ProjectileKind::Bomb,
        shrapnel: 255,
        ..bullet(1, (1090, 1000), (5000, 0))
    });
    run(&mut w, 1, 5);
    assert_eq!(w.live_shots(), MAX_SHRAPNEL as usize);
}

#[test]
fn bombs_bursting_into_shrapnel_on_one_tick_keep_the_cap() {
    let mut w = world_of("", IDLE, "", json!({}));
    w.set_arena(wall_right(), ArenaSettings::default());
    w.step(0);
    // all fired 10 ticks ago, a pixel from the wall: they all explode on the
    // same replayed tick
    for k in 0..MAX_PROJECTILES as i64 {
        w.fire(Fire {
            kind: ProjectileKind::Bomb,
            shrapnel: 255,
            ..bullet(-9, (1102, 880 + k % 230), (5000, 0))
        });
    }
    for t in 1..=20 {
        w.step(t);
        assert!(w.live_shots() <= MAX_PROJECTILES, "{}", w.live_shots());
    }
    assert!(w.live_shots() > 0);
}

#[test]
fn a_shot_hits_the_npc_it_enters_first() {
    // 100 px a tick: in one tick it enters A's body (y 986), then B's
    // (y 1016), then A's part (y 1054): A is first, on its part
    let part = "[[part]]\nid = \"tail\"\noffset = [0, -60]\nradius = 6\n";
    let mut w = world_of("", IDLE, part, json!({}));
    w.spawn("t", (1000, 1000), BTreeMap::new()).unwrap();
    w.spawn("t", (1000, 1030), BTreeMap::new()).unwrap();
    w.step(0);
    w.fire(bullet(1, (1000, 880), (0, 100_000)));
    run(&mut w, 1, 10);
    let h = hits(&w);
    assert_eq!(h.len(), 1, "{h:?}");
    assert_eq!(h[0]["npc"], json!(0));
    assert_eq!(h[0]["part"], json!("tail"));
}

#[test]
fn a_dead_player_cannot_fire() {
    let mut w = idle("");
    w.set_player(
        1,
        PlayerState {
            alive: false,
            ..pilot(0)
        },
    );
    w.step(0);
    w.fire(bullet(1, (1000, 1100), (0, -5000)));
    w.step(1);
    assert_eq!(w.live_shots(), 0);
    run(&mut w, 2, 100);
    assert!(hits(&w).is_empty());
}

#[test]
fn an_emp_bomb_does_its_reduced_damage() {
    let settings = ArenaSettings {
        ebomb_damage_percent: 400,
        ..ArenaSettings::default()
    };
    let mut w = idle("");
    w.set_arena(oss_sim::TileMap::empty(), settings.clone());
    w.step(0);
    w.fire(Fire {
        kind: ProjectileKind::Bomb,
        emp: true,
        ..bullet(1, (1000, 1200), (0, -5000))
    });
    run(&mut w, 1, 100);
    let blast = Blast::new(&settings, ProjectileKind::Bomb, 0, true, false);
    let h = hits(&w);
    assert_eq!(h.len(), 1, "{h:?}");
    assert_eq!(h[0]["amount"], json!(blast.damage_at(15, None)));
}

#[test]
fn a_projectile_past_its_track_limit_is_dropped() {
    let mut w = idle("");
    w.set_track_px(150);
    w.step(0);
    // 1000 px of flight left at 100 px a second: it would hit on tick 186
    w.fire(bullet(1, (1000, 1200), (0, -1000)));
    run(&mut w, 1, 300);
    assert!(hits(&w).is_empty());
    assert_eq!(w.live_shots(), 0);
}

#[test]
fn a_replayed_shot_does_not_hit_an_npc_that_has_since_respawned() {
    let npc = "format = 1\nid = \"t\"\nname = \"T\"\nattitude = \"hostile\"\n\
               [stats]\nhp = 1000\nship = 1\n\
               [behaviour]\ninitial = \"s\"\nstates = [ { id = \"s\", kind = \"idle\" } ]\n\
               [encounter]\ntrigger = \"command\"\nrespawn = 1\n";
    let inp = json!({
        "files": { "server/npcs/t.npc.toml": npc },
        // a respawn 5 ticks after death
        "values": { "RespawnScale": 0.05 },
        "ticks": 0,
    });
    let run_with = |kill: bool| {
        let mut w = World::from_json(&inp).unwrap_or_else(|e| panic!("{e}"));
        w.set_player(1, pilot(0));
        w.spawn("t", (1000, 1000), BTreeMap::new()).unwrap();
        run(&mut w, 0, 49);
        if kill {
            w.kill(0, None, KillMode::NoRewards);
        }
        run(&mut w, 50, 60);
        assert_eq!(w.summary()[0]["alive"], json!(true));
        // fired on tick 41, when its first life was there: it reaches it on
        // tick 42 of the replay
        w.fire(bullet(41, (1000, 1030), (0, -20_000)));
        run(&mut w, 61, 100);
        hits(&w)
    };
    assert_eq!(run_with(false).len(), 1);
    assert!(run_with(true).is_empty(), "{:?}", run_with(true));
}

#[test]
fn a_replayed_shot_does_not_hit_an_npc_that_has_since_been_reset() {
    // flying right at 3 px a tick; a reset sends it home (its spawn point)
    for reset in [false, true] {
        let mut w = drifting(300, "");
        let xs = track(&mut w, 100);
        if reset {
            w.reset(0);
        }
        // fired 10 ticks ago at where it was then
        w.fire(bullet(91, (xs[91], 1020), (0, -20_000)));
        run(&mut w, 101, 160);
        let want = if reset { 0 } else { 1 };
        assert_eq!(hits(&w).len(), want, "reset {reset}: {:?}", hits(&w));
    }
}

#[test]
fn a_large_npc_hit_directly_by_a_bomb_is_damaged() {
    // a body larger than the 80 px blast
    let mut w = world_of("radius = 100", IDLE, "", json!({}));
    w.spawn("t", (1000, 1000), BTreeMap::new()).unwrap();
    w.step(0);
    w.fire(Fire {
        kind: ProjectileKind::Bomb,
        ..bullet(1, (1000, 1300), (0, -5000))
    });
    run(&mut w, 1, 100);
    let h = hits(&w);
    assert_eq!(h.len(), 1, "{h:?}");
    // it explodes at y 1105, 105 px from the centre: 5 px outside the edge,
    // measured as from the edge of a 14 px ship there, 19 px from its centre
    let blast = Blast::new(
        &ArenaSettings::default(),
        ProjectileKind::Bomb,
        0,
        false,
        false,
    );
    assert!(blast.damage_at(19, None) > 0);
    assert_eq!(h[0]["amount"], json!(blast.damage_at(19, None)));
}

#[test]
fn a_blast_measures_from_the_arenas_radius_for_the_npcs_ship() {
    // a 40 px javelin (ship 3) whose ship radius the arena sets to 30
    let mut settings = ArenaSettings::default();
    settings.ships[2].radius = 30;
    let mut w = world_of("ship = 3\nradius = 40", IDLE, "", json!({}));
    w.set_arena(oss_sim::TileMap::empty(), settings.clone());
    w.spawn("t", (1000, 1000), BTreeMap::new()).unwrap();
    w.step(0);
    w.fire(Fire {
        kind: ProjectileKind::Bomb,
        ..bullet(1, (1000, 1200), (0, -5000))
    });
    run(&mut w, 1, 100);
    let h = hits(&w);
    assert_eq!(h.len(), 1, "{h:?}");
    // it explodes at y 1045, 45 px from the centre, 10 px of the circle
    // beyond the ship's radius: 35 px
    let blast = Blast::new(&settings, ProjectileKind::Bomb, 0, false, false);
    assert_eq!(h[0]["amount"], json!(blast.damage_at(35, None)));
}

#[test]
fn a_ship_sized_npc_takes_what_a_ship_would() {
    // the NPC: a 14 px body (ship 1), a bomb exploding at (1000, 1015)
    let mut w = idle("");
    w.step(0);
    w.fire(Fire {
        kind: ProjectileKind::Bomb,
        level: 1,
        ..bullet(1, (1000, 1200), (0, -5000))
    });
    run(&mut w, 1, 100);
    let h = hits(&w);
    assert_eq!(h.len(), 1, "{h:?}");

    // a warbird in oss-sim at the same spot, the same bomb exploding there
    let mut sim = oss_sim::World::new(oss_sim::TileMap::empty(), ArenaSettings::default(), 1);
    let i = sim.add_ship(1, 0, 0);
    sim.ships[i].pos = oss_sim::Pos::from_pixels(1000, 1000);
    let at = oss_sim::Pos::from_pixels(1000, 1015);
    sim.projectiles.push(oss_sim::Projectile {
        id: 1,
        owner: 2,
        freq: 1,
        kind: ProjectileKind::Bomb,
        level: 1,
        pos: at,
        vel: oss_sim::Vel::new(0, 0),
        spawn_tick: 0,
        end_tick: 1000,
        prev_pos: at,
        bouncing: false,
        bounces_left: 0,
        emp: false,
        proximity: false,
        shrap: 0,
        shrap_level: 0,
        shrap_bouncing: false,
        armed: false,
        prox: None,
        rng_seed: 1,
        launch_rotation: 0,
    });
    let mut events = Vec::new();
    sim.detonate(0, at, None, &mut events);
    let ship_damage = events.iter().find_map(|e| match e {
        oss_sim::Event::ShipHit { damage, .. } => Some(*damage as i64),
        _ => None,
    });
    assert_eq!(Some(h[0]["amount"].as_i64().unwrap()), ship_damage);
}

#[test]
fn a_thor_blast_reaches_three_levels_further() {
    let mut w = world_of("", IDLE, "", json!({}));
    w.spawn("t", (1000, 1000), BTreeMap::new()).unwrap();
    w.spawn("t", (1200, 1000), BTreeMap::new()).unwrap();
    w.step(0);
    w.fire(Fire {
        kind: ProjectileKind::Thor,
        ..bullet(1, (1000, 1200), (0, -5000))
    });
    run(&mut w, 1, 100);
    let blast = Blast::new(
        &ArenaSettings::default(),
        ProjectileKind::Thor,
        0,
        false,
        false,
    );
    let got: BTreeMap<i64, i64> = hits(&w)
        .iter()
        .map(|e| (e["npc"].as_i64().unwrap(), e["amount"].as_i64().unwrap()))
        .collect();
    // (1000, 1015): 15 px from the first, 200 from the second
    let d = (200f64 * 200.0 + 15.0 * 15.0).sqrt() as i64;
    assert!(blast.damage_at(d, None) > 0);
    assert_eq!(
        got,
        BTreeMap::from([
            (0, blast.damage_at(15, None)),
            (1, blast.damage_at(d, None))
        ])
    );
}

#[test]
fn a_bouncing_bomb_does_its_reduced_damage() {
    let settings = ArenaSettings {
        bbomb_damage_percent: 500,
        ..ArenaSettings::default()
    };
    let mut w = idle("");
    w.set_arena(oss_sim::TileMap::empty(), settings.clone());
    w.step(0);
    w.fire(Fire {
        kind: ProjectileKind::Bomb,
        bounces: 2,
        ..bullet(1, (1000, 1200), (0, -5000))
    });
    run(&mut w, 1, 100);
    let blast = Blast::new(&settings, ProjectileKind::Bomb, 0, false, true);
    let full = Blast::new(&settings, ProjectileKind::Bomb, 0, false, false);
    assert!(blast.damage < full.damage);
    let h = hits(&w);
    assert_eq!(h.len(), 1, "{h:?}");
    assert_eq!(h[0]["amount"], json!(blast.damage_at(15, None)));
}

#[test]
fn a_bombs_shrapnel_flies_on_and_hits() {
    // a bomb fired right from beside the NPC explodes on a wall 104 px away,
    // out of its 80 px blast; its shrapnel flies back across the NPC
    let mut map = oss_sim::TileMap::empty();
    for y in 55..71 {
        map.set(69, y, 1);
    }
    let settings = ArenaSettings {
        shrapnel_random: false,
        ..ArenaSettings::default()
    };
    let mut w = idle("");
    w.set_arena(map, settings);
    w.step(0);
    w.fire(Fire {
        kind: ProjectileKind::Bomb,
        shrapnel: 40,
        shrapnel_level: 2,
        ..bullet(1, (1050, 1000), (5000, 0))
    });
    run(&mut w, 1, 300);
    let h = hits(&w);
    assert!(!h.is_empty(), "no shrapnel hit");
    // one piece of shrapnel per hit, none of it the bomb's own blast
    let a = ArenaSettings::default();
    let weak = direct_damage(&a, ProjectileKind::Shrapnel, 2, 0) as i64;
    let full = direct_damage(&a, ProjectileKind::Shrapnel, 2, 100) as i64;
    for e in &h {
        let amount = e["amount"].as_i64().unwrap();
        assert!(amount == weak || amount == full, "{h:?}");
    }
}

#[test]
fn a_burst_hits_only_after_a_wall_arms_it() {
    let mut map = oss_sim::TileMap::empty();
    // a wall below the NPC's start, which a burst fired down bounces off
    for x in 50..80 {
        map.set(x, 70, 1);
    }
    let mut w = idle("");
    w.set_arena(map, ArenaSettings::default());
    w.step(0);
    // through the NPC on the way down (unarmed), back up after the bounce
    w.fire(Fire {
        kind: ProjectileKind::Burst,
        ..bullet(1, (1000, 960), (0, 5000))
    });
    run(&mut w, 1, 100);
    let h = hits(&w);
    assert_eq!(h.len(), 1, "{h:?}");
    // it passed the NPC unarmed around tick 9, and hit on the way back
    assert!(h[0]["tick"].as_i64().unwrap() > 20, "{h:?}");
}

#[test]
fn a_bomb_damages_every_npc_in_its_blast() {
    let mut w = world_of("", IDLE, "", json!({}));
    w.spawn("t", (1000, 1000), BTreeMap::new()).unwrap();
    w.spawn("t", (1040, 1000), BTreeMap::new()).unwrap();
    w.spawn("t", (1500, 1000), BTreeMap::new()).unwrap();
    w.step(0);
    w.fire(Fire {
        kind: ProjectileKind::Bomb,
        ..bullet(1, (1000, 1200), (0, -5000))
    });
    run(&mut w, 1, 100);
    let h = hits(&w);
    // it enters the first body moving from y 1015 to 1010, and explodes
    // where it was before: 15 px from the first, 42 from the second
    let blast = Blast::new(
        &ArenaSettings::default(),
        ProjectileKind::Bomb,
        0,
        false,
        false,
    );
    let got: BTreeMap<i64, i64> = h
        .iter()
        .map(|e| (e["npc"].as_i64().unwrap(), e["amount"].as_i64().unwrap()))
        .collect();
    assert_eq!(
        got,
        BTreeMap::from([
            (0, blast.damage_at(15, None)),
            (1, blast.damage_at(42, None))
        ]),
        "{h:?}"
    );
    assert_eq!(w.live_shots(), 0);
}

#[test]
fn walls_of_the_arena_stop_shots() {
    let mut map = oss_sim::TileMap::empty();
    // a wall across the shot's path: tile row 66 is y 1056..1072
    for x in 50..80 {
        map.set(x, 66, 1);
    }
    let mut open = idle("");
    let mut walled = idle("");
    walled.set_arena(map, ArenaSettings::default());
    for w in [&mut open, &mut walled] {
        w.step(0);
        w.fire(bullet(1, (1000, 1100), (0, -5000)));
        run(w, 1, 100);
    }
    assert_eq!(hits(&open).len(), 1);
    assert!(hits(&walled).is_empty());
}

// ---------------------------------------------------------------- determinism

fn rift_world(seed: u64) -> World {
    let mut inp: Value = serde_json::from_str(include_str!("data/rift-pack.json")).unwrap();
    inp["regions"] = json!({
        "drone_field": { "x": 2000, "y": 2000, "w": 1200, "h": 900 },
        "rift": { "x": 4000, "y": 4000, "w": 1600, "h": 1600 },
        "rift_centre": { "x": 4700, "y": 4700, "w": 200, "h": 200 },
        "rift_exit": { "x": 5600, "y": 4700, "w": 100, "h": 200 },
        "rift_gate": { "x": 4700, "y": 3900, "w": 200, "h": 100 },
        "rift_north_wall": { "x": 4000, "y": 3950, "w": 1600, "h": 50 },
    });
    inp["seed"] = json!(seed);
    inp["ticks"] = json!(0);
    inp["sample_every"] = json!(25);
    World::from_json(&inp).unwrap()
}

type Shot = (i64, i64, i64, i64, i64, i64, usize, u8, u8);

fn arb_shots() -> impl Strategy<Value = Vec<Shot>> {
    prop::collection::vec(
        (
            0i64..600,
            0i64..30,
            3000i64..6000,
            3000i64..6000,
            -8000i64..8000,
            -8000i64..8000,
            0usize..6,
            0u8..4,
            0u8..3,
        ),
        0..200,
    )
}

/// The log of a rift world with three players flying through it and the
/// given shots: (tick, age, x, y, vx, vy, kind, level, bounces).
fn shot_log(seed: u64, shots: &[Shot]) -> String {
    let kinds = [
        ProjectileKind::Bullet,
        ProjectileKind::Bomb,
        ProjectileKind::Mine,
        ProjectileKind::Thor,
        ProjectileKind::Burst,
        ProjectileKind::Shrapnel,
    ];
    let mut w = rift_world(seed);
    w.spawn("vesper", (4800, 4800), BTreeMap::new());
    w.spawn("rift-sentinel", (4400, 4200), BTreeMap::new());
    w.spawn("scrap-drone", (4000, 4600), BTreeMap::new());
    for t in 0..600 {
        for pid in 1..=3 {
            w.set_player(
                pid,
                PlayerState {
                    name: format!("P{pid}"),
                    x: 4000 + (t * 3 + pid * 200) % 1600,
                    y: 4000 + (t * 2 + pid * 300) % 1600,
                    ship: 1,
                    freq: 0,
                    level: 10,
                    alive: true,
                    present: true,
                },
            );
        }
        for &(tick, age, x, y, vx, vy, kind, level, bounces) in shots {
            if tick == t {
                w.fire(Fire {
                    pid: 1 + tick % 3,
                    fired: tick - age,
                    at: (x, y),
                    vel: (vx, vy),
                    kind: kinds[kind],
                    level,
                    bounces,
                    emp: level == 3,
                    shrapnel: level * 4,
                    shrapnel_level: level,
                });
            }
        }
        w.step(t);
    }
    let log: Vec<Value> = w.events().iter().map(Event::to_json).collect();
    json!(log).to_string()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(16))]

    #[test]
    fn the_same_shots_give_a_bit_identical_log(seed in any::<u64>(), shots in arb_shots()) {
        prop_assert_eq!(shot_log(seed, &shots), shot_log(seed, &shots));
    }
}

#[test]
fn shots_land_in_the_rift() {
    // the property test's fixture does hit NPCs, so it tests something
    let shots: Vec<Shot> = (0..40)
        .map(|k| (k * 10, k % 25, 4800, 5000, 0, -6000, (k % 2) as usize, 1, 0))
        .collect();
    let log = shot_log(3, &shots);
    assert!(log.contains("\"ev\":\"hit\""), "{log}");
}
