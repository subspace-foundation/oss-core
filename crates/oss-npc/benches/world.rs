//! The engine's cost per tick: 24 NPCs (a boss, guards and a drone swarm)
//! against 20 moving players that keep hitting them, and the same with 200
//! of the players' projectiles in flight.
//!
//! Run with `cargo bench -p oss-npc`.

use std::collections::BTreeMap;
use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use oss_npc::World;
use oss_npc::engine::Fire;
use oss_sim::ProjectileKind;
use serde_json::{Value, json};

fn world() -> World {
    let mut inp: Value =
        serde_json::from_str(include_str!("../tests/data/rift-pack.json")).unwrap();
    inp["regions"] = json!({
        "drone_field": { "x": 2000, "y": 2000, "w": 1200, "h": 900 },
        "rift": { "x": 4000, "y": 4000, "w": 1600, "h": 1600 },
        "rift_centre": { "x": 4700, "y": 4700, "w": 200, "h": 200 },
        "rift_exit": { "x": 5600, "y": 4700, "w": 100, "h": 200 },
        "rift_gate": { "x": 4700, "y": 3900, "w": 200, "h": 100 },
        "rift_north_wall": { "x": 4000, "y": 3950, "w": 1600, "h": 50 },
    });
    // players circle the arena for an hour of ticks
    let players: Vec<Value> = (0..20)
        .map(|k| {
            let track: Vec<Value> = (0..40)
                .map(|s| {
                    let a = (k * 7 + s * 3) % 40;
                    json!({ "tick": s * 9000, "x": 3000 + (a * 97) % 3000, "y": 3000 + (a * 61) % 3000 })
                })
                .collect();
            json!({ "pid": k + 1, "name": format!("P{k}"), "level": 10 + k % 10, "track": track })
        })
        .collect();
    inp["players"] = json!(players);
    inp["zone"] = json!({ "MaxPerArena": 24 });
    inp["ticks"] = json!(0);
    let mut w = World::from_json(&inp).unwrap();
    w.step(0);
    // the spawner keeps 9 drones; add the boss and guards up to 24
    w.spawn("vesper", (4800, 4800), BTreeMap::new());
    for k in 0..20 {
        if w.spawn("rift-sentinel", (3200 + k * 150, 5200), BTreeMap::new())
            .is_none()
        {
            break;
        }
    }
    w
}

fn ticks(c: &mut Criterion) {
    let mut w = world();
    let mut t = 0;
    c.bench_function("world_tick_24_npcs_20_players", |b| {
        b.iter(|| {
            t += 1;
            // one hit per tick, spread over NPCs and players
            w.hit((t % 24) as usize, t % 20 + 1, None, "bullet", 1);
            w.step(black_box(t));
            if t % 1000 == 0 {
                w.take_events();
            }
        })
    });
}

fn shots(c: &mut Criterion) {
    let mut w = world();
    let mut t = 0;
    let mut k: i64 = 0;
    c.bench_function("world_tick_24_npcs_20_players_200_shots", |b| {
        b.iter(|| {
            t += 1;
            // keep 200 in flight: bullets and the odd bomb from around the
            // rift, in all directions, so most fly past the NPCs and are
            // tested against all of them on every tick
            for _ in w.live_shots()..200 {
                k += 1;
                let (x, y) = (3000 + (k * 97) % 3000, 3000 + (k * 61) % 3000);
                let (vx, vy) = ((k * 37) % 6000 - 3000, (k * 53) % 6000 - 3000);
                w.fire(Fire {
                    pid: k % 20 + 1,
                    fired: t - k % 10,
                    at: (x, y),
                    vel: (vx, vy),
                    kind: if k % 10 == 0 {
                        ProjectileKind::Bomb
                    } else {
                        ProjectileKind::Bullet
                    },
                    level: (k % 4) as u8,
                    ..Fire::default()
                });
            }
            w.hit((t % 24) as usize, t % 20 + 1, None, "bullet", 1);
            w.step(black_box(t));
            if t % 1000 == 0 {
                w.take_events();
            }
        })
    });
}

criterion_group!(benches, ticks, shots);
criterion_main!(benches);
