use crate::fixed::{ENERGY_SCALE, ROTATION_UNITS};
use crate::*;

/// Stock settings without spawn prizes or random damage, so stats are predictable.
fn bare() -> ArenaSettings {
    let mut s = ArenaSettings::default();
    for ship in &mut s.ships {
        ship.initial_bounty = 0;
    }
    s.exact_damage = true;
    s
}

fn world_with(cells: Option<&[u8]>, settings: ArenaSettings) -> World {
    let map = cells.map(TileMap::from_cells).unwrap_or_default();
    let mut w = World::new(map, settings, 1);
    w.prize_seed = 0; // no greens unless a test wants them
    w
}

fn open_world() -> World {
    world_with(None, bare())
}

/// Gives ship `i` level-1 guns and bombs with multifire capability.
fn arm(w: &mut World, i: usize) {
    let s = &mut w.ships[i];
    s.guns = 1;
    s.bombs = 1;
    s.caps |= cap::MULTIFIRE;
}

/// Puts ship 0 at a pixel position, facing `direction` (0..40), at rest.
fn place(w: &mut World, x: i32, y: i32, direction: u32) {
    let s = &mut w.ships[0];
    s.pos = Pos::from_pixels(x, y);
    s.vel = Vel::default();
    s.rotation = direction * 1000;
}

fn hold(input: ShipInput, ticks: u32, w: &mut World) -> Vec<Event> {
    let mut all = Vec::new();
    for _ in 0..ticks {
        all.extend(w.step(&[input]));
    }
    all
}

fn key(f: impl FnOnce(&mut ShipInput)) -> ShipInput {
    let mut i = ShipInput::default();
    f(&mut i);
    i
}

fn wall_column(x: usize) -> Vec<u8> {
    let mut cells = vec![0u8; MAP_TILES * MAP_TILES];
    for y in 0..MAP_TILES {
        cells[y * MAP_TILES + x] = 1;
    }
    cells
}

// --- Flight -----------------------------------------------------------------------------

#[test]
fn thrust_accelerates_up_to_max_speed() {
    let mut w = open_world();
    w.add_ship(0, 0, 0);
    place(&mut w, 8000, 8000, 10); // facing right
    hold(key(|i| i.forward = true), 1, &mut w);
    // One tick of thrust 15 = 15 px/10s.
    assert_eq!(w.ships[0].vel, Vel::from_wire(15, 0));
    hold(key(|i| i.forward = true), 1000, &mut w);
    assert_eq!(w.ships[0].vel, Vel::from_wire(2010, 0));
}

#[test]
fn afterburner_raises_speed_and_costs_energy() {
    let mut w = open_world();
    w.add_ship(0, 0, 0);
    place(&mut w, 8000, 8000, 20); // facing down
    hold(
        key(|i| (i.forward, i.afterburner) = (true, true)),
        300,
        &mut w,
    );
    let s = &w.ships[0];
    assert!(
        s.vel.y > 2010 * VEL_SCALE,
        "afterburner should exceed normal speed"
    );
    assert!(s.vel.y <= 3250 * VEL_SCALE);
    assert!(s.energy < 1000 * ENERGY_SCALE);
    // Releasing afterburner snaps back to normal top speed.
    hold(key(|i| i.forward = true), 1, &mut w);
    assert_eq!(w.ships[0].vel.y, 2010 * VEL_SCALE);
}

#[test]
fn rotation_speed_matches_settings() {
    let mut w = open_world();
    w.add_ship(0, 0, 0);
    place(&mut w, 8000, 8000, 0);
    // InitialRotation 200 = half a turn per second.
    hold(key(|i| i.right = true), 100, &mut w);
    assert_eq!(w.ships[0].rotation, ROTATION_UNITS / 2);
    hold(key(|i| i.left = true), 150, &mut w);
    assert_eq!(w.ships[0].rotation, ROTATION_UNITS * 3 / 4);
}

#[test]
fn energy_recharges_to_max() {
    let mut w = open_world();
    w.add_ship(0, 0, 0);
    w.ships[0].energy = 0;
    // 400 per 10 s = 40 energy per second.
    hold(ShipInput::default(), 100, &mut w);
    assert_eq!(w.ships[0].energy_points(), 40);
    hold(ShipInput::default(), 5000, &mut w);
    assert_eq!(w.ships[0].energy_points(), 1000);
}

#[test]
fn wall_bounce_reverses_and_damps() {
    let cells = wall_column(520);
    let mut w = world_with(Some(&cells), bare());
    w.add_ship(0, 0, 0);
    place(&mut w, 516 * 16, 512 * 16, 10);
    w.ships[0].vel = Vel::from_wire(1900, 300);
    let mut bounced = false;
    for _ in 0..200 {
        if w.step(&[])
            .iter()
            .any(|e| matches!(e, Event::WallBounce { .. }))
        {
            bounced = true;
            break;
        }
    }
    assert!(bounced);
    let v = w.ships[0].vel;
    // x reversed and multiplied by 16/22, y damped by 16/22.
    assert_eq!(v.x, -(1900 * VEL_SCALE * 16 / 22));
    assert_eq!(v.y, 300 * VEL_SCALE * 16 / 22);
    assert!(w.ships[0].pos.pixels().x + 14 < 520 * 16);
}

#[test]
fn ship_never_tunnels_through_walls() {
    let mut cells = vec![0u8; MAP_TILES * MAP_TILES];
    for i in 500..=524 {
        for (x, y) in [(i, 500), (i, 524), (500, i), (524, i)] {
            cells[y * MAP_TILES + x] = 1;
        }
    }
    let mut w = world_with(Some(&cells), bare());
    w.spawn_radius = 5;
    w.add_ship(0, 0, 0);
    for t in 0..5000 {
        let i = key(|i| (i.forward, i.afterburner, i.right) = (true, true, t % 300 < 40));
        w.step(&[i]);
        let p = w.ships[0].pos.pixels();
        assert!(
            p.x > 500 * 16 + 16 && p.x < 524 * 16,
            "escaped at tick {t}: {p:?}"
        );
        assert!(
            p.y > 500 * 16 + 16 && p.y < 524 * 16,
            "escaped at tick {t}: {p:?}"
        );
    }
}

#[test]
fn rocket_overrides_thrust_and_speed() {
    let mut w = open_world();
    w.add_ship(0, 0, 0);
    place(&mut w, 8000, 8000, 10);
    w.ships[0].items.rockets = 1;
    hold(key(|i| i.rocket = true), 1, &mut w);
    assert_eq!(w.ships[0].items.rockets, 0);
    hold(ShipInput::default(), 600, &mut w);
    // RocketSpeed 5500 is well above the normal top speed, with no keys held.
    assert_eq!(w.ships[0].vel.x, 5500 * VEL_SCALE);
    hold(ShipInput::default(), 500, &mut w);
    assert!(w.ships[0].vel.x <= 2010 * VEL_SCALE);
}

#[test]
fn engine_shutdown_stops_thrust() {
    let mut w = open_world();
    w.add_ship(0, 0, 0);
    place(&mut w, 8000, 8000, 10);
    let mut ev = Vec::new();
    w.apply_prize(0, Prize::EngineShutdown as i32, &mut ev);
    hold(key(|i| i.forward = true), 100, &mut w);
    assert_eq!(w.ships[0].vel, Vel::default());
    hold(key(|i| i.forward = true), 700, &mut w);
    assert!(w.ships[0].vel.x > 0);
}

// --- Prizes -------------------------------------------------------------------------------

#[test]
fn prize_generation_follows_weights() {
    let mut s = bare();
    s.prize_weights = [0; PRIZE_COUNT];
    s.prize_weights[Prize::Guns as usize - 1] = 5;
    s.prize_negative_factor = 0;
    let mut seed = 12345;
    for _ in 0..50 {
        assert_eq!(generate_prize(&mut seed, &s, true), Prize::Guns as i32);
    }
    s.prize_weights = [0; PRIZE_COUNT];
    assert_eq!(generate_prize(&mut seed, &s, true), 0);
    // Every prize gets picked eventually with stock weights, and some are negative.
    let s = ArenaSettings::default();
    let mut seen = std::collections::HashSet::new();
    let mut negatives = 0;
    for _ in 0..20_000 {
        let p = generate_prize(&mut seed, &s, true);
        seen.insert(p.abs());
        negatives += (p < 0) as u32;
    }
    assert_eq!(seen.len(), 27); // Glue (engine shutdown) has weight 0
    assert!(negatives > 0);
}

#[test]
fn prizes_upgrade_within_limits() {
    let mut w = open_world();
    w.add_ship(0, 0, 0);
    let mut ev = Vec::new();
    for _ in 0..10 {
        w.apply_prize(0, Prize::Guns as i32, &mut ev);
        w.apply_prize(0, Prize::TopSpeed as i32, &mut ev);
        w.apply_prize(0, Prize::Repel as i32, &mut ev);
    }
    let s = &w.ships[0];
    assert_eq!((s.guns, s.stats.speed, s.items.repels), (3, 3250, 3));
    assert_eq!(s.bounty, 30);
    w.apply_prize(0, -(Prize::Guns as i32), &mut ev);
    assert_eq!(w.ships[0].guns, 2);
    w.apply_prize(0, -(Prize::FullCharge as i32), &mut ev);
    assert_eq!(w.ships[0].energy, ENERGY_SCALE);
    // Cloak is status 0 for stock ships, so the prize becomes a full charge instead.
    w.apply_prize(0, Prize::Cloak as i32, &mut ev);
    assert!(!w.ships[0].has(cap::CLOAK));
    assert_eq!(w.ships[0].energy_points(), 1000);
    w.apply_prize(0, Prize::Stealth as i32, &mut ev);
    assert!(w.ships[0].has(cap::STEALTH));
}

#[test]
fn spawn_prizes_come_from_initial_bounty() {
    let mut w = world_with(None, ArenaSettings::default());
    w.prize_seed = 777;
    w.add_ship(0, 0, 0);
    let s = &w.ships[0];
    assert_eq!(s.bounty, 500);
    assert_eq!(
        w.prize_seed, 777,
        "spawn prizes must not disturb the shared seed"
    );
    // 500 stock prizes max out most upgrades.
    assert!(s.guns >= 2 && s.bombs >= 1, "{s:?}");
    assert!(s.stats.speed > 2010 && s.stats.max_energy > 1000);
    assert_eq!(s.energy_points(), s.stats.max_energy as i32);
    // Same seed, same loadout.
    let mut w2 = world_with(None, ArenaSettings::default());
    w2.prize_seed = 777;
    w2.add_ship(0, 0, 0);
    assert_eq!(w2.ships[0].stats, w.ships[0].stats);
    assert_eq!(w2.ships[0].items, w.ships[0].items);
}

#[test]
fn greens_spawn_near_centre_and_can_be_collected() {
    let mut w = world_with(None, bare());
    w.prize_seed = 4242;
    w.add_ship(0, 0, 0);
    place(&mut w, 0, 0, 0);
    hold(ShipInput::default(), 700, &mut w);
    let greens = w.greens().to_vec();
    assert!(!greens.is_empty());
    // One player: a 16-tile square around the centre, at most 10 greens.
    assert!(greens.len() <= 10);
    for g in &greens {
        assert!(
            (504..=520).contains(&g.x) && (504..=520).contains(&g.y),
            "{g:?}"
        );
    }
    let g = greens[0];
    place(&mut w, g.x as i32 * 16 + 8, g.y as i32 * 16 + 8, 0);
    let ev = w.step(&[]);
    assert!(
        ev.iter()
            .any(|e| matches!(e, Event::PrizeTaken { ship: 0, .. }))
    );
    assert_eq!(w.greens().len(), greens.len() - 1);
}

// --- Weapons ------------------------------------------------------------------------------

#[test]
fn guns_fire_with_delay_and_cost() {
    let mut w = open_world();
    w.add_ship(0, 0, 0);
    arm(&mut w, 0);
    place(&mut w, 8000, 8000, 0);
    let ev = hold(key(|i| i.gun = true), 100, &mut w);
    let shots = ev
        .iter()
        .filter(|e| matches!(e, Event::FiredGun { .. }))
        .count();
    // BulletFireDelay 25: fires on tick 1, then every 26 ticks (strictly-after rule).
    assert_eq!(shots, 4);
    assert!(w.projectiles[0].vel.y < 0, "bullet should travel up");
}

#[test]
fn multifire_spawns_three_bullets() {
    let mut w = open_world();
    w.add_ship(0, 0, 0);
    arm(&mut w, 0);
    place(&mut w, 8000, 8000, 0);
    hold(key(|i| i.toggle_multifire = true), 1, &mut w);
    assert!(w.ships[0].multifire);
    hold(key(|i| i.gun = true), 1, &mut w);
    assert_eq!(w.projectiles.len(), 3);
}

#[test]
fn bullet_kills_enemy_and_enemy_respawns() {
    let mut w = open_world();
    w.add_ship(0, 0, 0);
    w.add_ship(1, 0, 1);
    arm(&mut w, 0);
    place(&mut w, 8000, 8000, 10); // facing right
    w.ships[1].pos = Pos::from_pixels(8100, 8000);
    w.ships[1].energy = 100 * ENERGY_SCALE;
    let ev = hold(key(|i| i.gun = true), 80, &mut w);
    assert!(ev.iter().any(|e| matches!(
        e,
        Event::ShipHit {
            ship: 1,
            shooter: 0,
            damage: 200
        }
    )));
    assert!(ev.iter().any(|e| matches!(
        e,
        Event::ShipKilled {
            ship: 1,
            killer: 0,
            ..
        }
    )));
    assert!(!w.ships[1].is_alive());
    assert_eq!(w.ships[0].bounty, 6);
    let ev = hold(ShipInput::default(), 250, &mut w);
    assert!(ev.iter().any(|e| matches!(e, Event::Respawned { ship: 1 })));
    assert!(w.ships[1].is_alive());
}

#[test]
fn bomb_hits_wall_explodes_and_sprays_shrapnel() {
    let mut cells = vec![0u8; MAP_TILES * MAP_TILES];
    for x in 500..530 {
        cells[480 * MAP_TILES + x] = 1;
    }
    let mut s = bare();
    s.shrapnel_random = false;
    let mut w = world_with(Some(&cells), s);
    w.add_ship(0, 0, 0);
    arm(&mut w, 0);
    w.ships[0].shrapnel = 8;
    place(&mut w, 512 * 16 + 8, 512 * 16 + 8, 0);
    let ev = hold(key(|i| i.bomb = true), 1, &mut w);
    assert!(ev.iter().any(|e| matches!(e, Event::FiredBomb { .. })));
    // Recoil pushes the ship backwards (down).
    assert!(w.ships[0].vel.y > 0);
    let mut exploded = false;
    for _ in 0..400 {
        let ev = w.step(&[]);
        if ev.iter().any(|e| {
            matches!(
                e,
                Event::Explosion {
                    kind: ProjectileKind::Bomb,
                    ..
                }
            )
        }) {
            exploded = true;
            break;
        }
    }
    assert!(exploded);
    let shrap: Vec<_> = w
        .projectiles
        .iter()
        .filter(|p| p.kind == ProjectileKind::Shrapnel)
        .collect();
    // Eight evenly spread pieces; those aimed into the wall die at once (inactive
    // shrapnel vanishes on walls), the rest fly away from it.
    assert!((5..=8).contains(&shrap.len()), "{}", shrap.len());
    assert!(shrap.iter().any(|p| p.vel.x == 0 && p.vel.y > 0));
    assert!(shrap.iter().all(|p| p.vel.y >= 0));
    hold(ShipInput::default(), 600, &mut w);
    assert!(w.projectiles.is_empty());
}

#[test]
fn proximity_bomb_triggers_near_enemy() {
    let mut w = open_world();
    w.add_ship(0, 0, 0);
    w.add_ship(1, 0, 1);
    arm(&mut w, 0);
    w.ships[0].caps |= cap::PROXIMITY;
    place(&mut w, 8000, 8000, 10);
    // Enemy just above the bomb's path: never touched directly, but within prox range.
    w.ships[1].pos = Pos::from_pixels(8300, 8000 - 40);
    let mut ev = hold(key(|i| i.bomb = true), 1, &mut w);
    ev.extend(hold(ShipInput::default(), 400, &mut w));
    assert!(ev.iter().any(|e| matches!(
        e,
        Event::Explosion {
            kind: ProjectileKind::Bomb,
            ..
        }
    )));
    assert!(
        ev.iter()
            .any(|e| matches!(e, Event::ShipHit { ship: 1, .. }))
    );
}

#[test]
fn repel_pushes_enemy_bullets_and_ships() {
    let mut w = open_world();
    w.add_ship(0, 0, 0);
    w.add_ship(1, 0, 1);
    arm(&mut w, 1);
    place(&mut w, 8000, 8000, 0);
    w.ships[0].items.repels = 1;
    w.ships[1].pos = Pos::from_pixels(8100, 8000);
    w.ships[1].rotation = 30_000; // facing left, at ship 0
    w.step(&[ShipInput::default(), key(|i| i.gun = true)]);
    assert_eq!(w.projectiles.len(), 1);
    let ev = w.step(&[key(|i| i.repel = true)]);
    assert!(
        ev.iter()
            .any(|e| matches!(e, Event::Repelled { ship: 0, .. }))
    );
    assert!(w.projectiles[0].vel.x > 0, "enemy bullet pushed back");
    assert!(w.ships[1].vel.x > 0, "enemy ship pushed away");
    assert_eq!(w.ships[0].items.repels, 0);
}

#[test]
fn burst_arms_on_first_bounce() {
    let cells = wall_column(520);
    let mut w = world_with(Some(&cells), bare());
    w.add_ship(0, 0, 0);
    w.ships[0].items.bursts = 1;
    place(&mut w, 516 * 16, 512 * 16, 0);
    w.step(&[key(|i| i.burst = true)]);
    assert_eq!(w.projectiles.len(), 24);
    assert!(w.projectiles.iter().all(|p| !p.armed));
    hold(ShipInput::default(), 40, &mut w);
    assert!(w.projectiles.iter().any(|p| p.armed));
}

#[test]
fn thor_passes_through_walls() {
    let cells = wall_column(520);
    let mut w = world_with(Some(&cells), bare());
    w.add_ship(0, 0, 0);
    w.ships[0].items.thors = 1;
    place(&mut w, 516 * 16, 512 * 16, 10);
    w.step(&[key(|i| i.thor = true)]);
    hold(ShipInput::default(), 100, &mut w);
    let t = w
        .projectiles
        .iter()
        .find(|p| p.kind == ProjectileKind::Thor)
        .expect("thor alive");
    assert!(t.pos.pixels().x > 521 * 16);
}

#[test]
fn portal_and_warp() {
    let mut w = open_world();
    w.add_ship(0, 0, 0);
    place(&mut w, 3000, 3000, 0);
    w.ships[0].items.portals = 1;
    let ev = w.step(&[key(|i| i.portal = true)]);
    assert!(ev.iter().any(|e| matches!(e, Event::PortalPlaced { .. })));
    place(&mut w, 9000, 9000, 0);
    let ev = w.step(&[key(|i| i.warp = true)]);
    assert!(ev.iter().any(|e| matches!(e, Event::Warped { .. })));
    assert_eq!(w.ships[0].pos.pixels(), Vec2::new(3000, 3000));
    // Without a portal, warping needs full energy and drains it.
    hold(ShipInput::default(), 60, &mut w);
    w.ships[0].energy = 500 * ENERGY_SCALE;
    let ev = w.step(&[key(|i| i.warp = true)]);
    assert!(
        ev.iter()
            .any(|e| matches!(e, Event::WarpNeedsEnergy { .. }))
    );
    w.ships[0].energy = 1000 * ENERGY_SCALE;
    let ev = w.step(&[key(|i| i.warp = true)]);
    assert!(ev.iter().any(|e| matches!(e, Event::Warped { .. })));
    assert!(w.ships[0].energy_points() <= 1);
}

#[test]
fn enemy_antiwarp_blocks_warp() {
    let mut w = open_world();
    w.add_ship(0, 0, 0);
    w.add_ship(1, 0, 1);
    place(&mut w, 8000, 8000, 0);
    w.ships[1].pos = Pos::from_pixels(8200, 8000);
    w.ships[1].caps |= cap::ANTIWARP;
    w.step(&[ShipInput::default(), key(|i| i.toggle_antiwarp = true)]);
    assert!(w.ships[1].is_on(toggle::ANTIWARP));
    let ev = w.step(&[key(|i| i.warp = true)]);
    assert!(
        ev.iter()
            .any(|e| matches!(e, Event::Antiwarped { ship: 0 }))
    );
}

#[test]
fn toggles_drain_energy_and_switch_off_when_empty() {
    let mut w = open_world();
    w.add_ship(0, 0, 0);
    w.ships[0].caps |= cap::STEALTH;
    w.ships[0].stats.recharge = 0;
    w.step(&[key(|i| i.toggle_stealth = true)]);
    assert!(w.ships[0].is_on(toggle::STEALTH));
    let before = w.ships[0].energy;
    hold(ShipInput::default(), 100, &mut w);
    // StealthEnergy 333 per 10 s = 33.3 energy per second.
    assert_eq!(before - w.ships[0].energy, 333 * 100);
    w.ships[0].energy = 100;
    let ev = hold(ShipInput::default(), 1, &mut w);
    assert!(
        ev.iter()
            .any(|e| matches!(e, Event::Toggled { on: false, .. }))
    );
    assert!(!w.ships[0].is_on(toggle::STEALTH));
}

#[test]
fn bricks_block_enemies_but_not_team() {
    let mut w = open_world();
    w.add_ship(0, 0, 0);
    w.add_ship(1, 0, 1);
    place(&mut w, 512 * 16 + 8, 500 * 16 + 8, 0);
    w.drop_brick_line(512, 505, 0, 0);
    assert!(w.bricks().count() >= 21);
    // Friendly ship flies straight through its own team's bricks.
    w.ships[0].vel = Vel::from_wire(0, 2000);
    hold(ShipInput::default(), 150, &mut w);
    assert!(w.ships[0].pos.pixels().y > 506 * 16);
    // An enemy bounces.
    w.ships[1].pos = Pos::from_pixels(512 * 16 + 8, 500 * 16 + 8);
    w.ships[1].vel = Vel::from_wire(0, 2000);
    for _ in 0..150 {
        w.step(&[]);
        assert!(w.ships[1].pos.pixels().y < 505 * 16);
    }
    hold(ShipInput::default(), 12_000, &mut w);
    assert_eq!(w.bricks().count(), 0);
    assert_eq!(w.map.get(512, 505), 0);
}

#[test]
fn emp_bomb_stops_recharge() {
    let mut s = bare();
    s.ships[0].emp_bomb = true;
    let mut w = world_with(None, s);
    w.add_ship(0, 0, 0);
    w.add_ship(1, 1, 1);
    arm(&mut w, 0);
    place(&mut w, 8000, 8000, 10);
    w.ships[1].pos = Pos::from_pixels(8200, 8000);
    let mut ev = hold(key(|i| i.bomb = true), 1, &mut w);
    ev.extend(hold(ShipInput::default(), 150, &mut w));
    assert!(
        ev.iter()
            .any(|e| matches!(e, Event::Explosion { emp: true, .. }))
    );
    let e = w.ships[1].energy;
    hold(ShipInput::default(), 10, &mut w);
    assert_eq!(w.ships[1].energy, e, "EMP stops recharge");
}

#[test]
fn deterministic_replay() {
    let run = || {
        let mut w = World::new(TileMap::empty(), ArenaSettings::sandbox(), 42);
        w.add_ship(0, 3, 0);
        w.add_ship(1, 5, 1);
        for t in 0u32..3000 {
            let a = key(|i| {
                i.forward = t % 7 < 4;
                i.right = t % 50 < 10;
                i.gun = t % 3 == 0;
                i.bomb = t % 200 == 0;
                i.afterburner = t % 400 < 100;
                i.burst = t % 700 == 5;
                i.repel = t % 900 == 3;
            });
            let b = key(|i| {
                i.backward = t % 5 < 2;
                i.left = t % 30 < 8;
                i.mine = t % 500 == 1;
                i.thor = t % 800 == 2;
            });
            w.step(&[a, b]);
        }
        (w.ships.clone(), w.projectiles.clone(), w.greens().to_vec())
    };
    assert_eq!(run(), run());
}

// --- Doors --------------------------------------------------------------------------------

#[test]
fn doors_follow_seed_bits() {
    let mut cells = vec![0u8; MAP_TILES * MAP_TILES];
    cells[100 * MAP_TILES + 100] = 162;
    cells[100 * MAP_TILES + 101] = 169;
    let mut settings = bare();
    settings.door_mode = 0b0000_0001;
    let mut w = world_with(Some(&cells), settings);
    assert_eq!(w.doors().len(), 2);
    w.step(&[]);
    assert_eq!(w.map.get(100, 100), 162); // closed (bit 0)
    assert_eq!(w.map.get(101, 100), tile::FLAG); // open (bit 7 clear)
    assert!(w.map.is_solid(100, 100) && !w.map.is_solid(101, 100));
    w.apply_door_seed(0x80);
    assert_eq!(w.map.get(100, 100), tile::FLAG);
    assert_eq!(w.map.get(101, 100), 169);
}

#[test]
fn closing_door_moves_ship_out() {
    let mut cells = vec![0u8; MAP_TILES * MAP_TILES];
    cells[100 * MAP_TILES + 100] = 162;
    let mut w = world_with(Some(&cells), bare());
    w.add_ship(0, 0, 0);
    w.apply_door_seed(0);
    w.ships[0].pos = Pos::from_pixels(100 * 16 + 8, 100 * 16 + 8);
    w.apply_door_seed(1);
    let p = w.ships[0].pos.pixels();
    assert!(!w.map.box_collides(p.x, p.y, 14));
}

fn all_doors_world(mode: i32, delay: u32) -> World {
    let mut cells = vec![0u8; MAP_TILES * MAP_TILES];
    for k in 0..8 {
        cells[100 * MAP_TILES + 100 + k] = 162 + k as u8;
    }
    let mut settings = bare();
    settings.door_mode = mode;
    settings.door_delay = delay;
    world_with(Some(&cells), settings)
}

fn door_tiles(w: &World) -> Vec<u8> {
    (0..8).map(|k| w.map.get(100 + k, 100)).collect()
}

#[test]
fn synced_doors_match_between_early_and_late_joiners() {
    for mode in [-1, -2] {
        // Both learn the same seed, current at tick 1000; one joined 500 ticks later.
        let mut early = all_doors_world(mode, 100);
        early.tick = 1000;
        early.sync_doors(0x1234_5678, 1000);
        let mut late = all_doors_world(mode, 100);
        late.tick = 1500;
        assert!(late.sync_doors(0x1234_5678, 1000).is_some());
        for _ in 0..500 {
            early.step(&[]);
        }
        assert_eq!(door_tiles(&early), door_tiles(&late), "mode {mode}");
        for _ in 0..1234 {
            early.step(&[]);
            late.step(&[]);
            assert_eq!(door_tiles(&early), door_tiles(&late), "mode {mode}");
        }
    }
}

#[test]
fn door_changes_come_from_the_shared_generator() {
    let mut w = all_doors_world(-2, 50);
    w.tick = 70;
    w.sync_doors(99, 70);
    let mut rng = VieRng::new(99);
    let mut changes = Vec::new();
    for _ in 0..200 {
        for e in w.step(&[]) {
            if let Event::DoorsChanged { seed } = e {
                changes.push((w.tick, seed));
            }
        }
    }
    let expected: Vec<_> = (1..=4)
        .map(|i| (70 + 50 * i, rng.next_u32() as u8))
        .collect();
    assert_eq!(changes, expected);
}

#[test]
fn bad_door_timestamp_does_not_stall() {
    let mut w = all_doors_world(-1, 1);
    w.tick = 0x7fff_0000;
    let start = std::time::Instant::now();
    assert!(w.sync_doors(5, 0).is_some());
    assert!(start.elapsed() < std::time::Duration::from_secs(5));
    // A timestamp in the future just waits.
    let mut w = all_doors_world(-1, 10);
    w.tick = 100;
    assert!(w.sync_doors(5, 500).is_none());
}

#[test]
fn death_greens_and_greens_taken_elsewhere() {
    let mut w = open_world();
    w.add_ship(0, 0, 0);
    place(&mut w, 100 * 16, 100 * 16, 0);
    w.spawn_death_green(512, 512, 3);
    w.spawn_death_green(600, 600, 4);
    assert_eq!(w.greens().len(), 2);
    assert!(w.remove_green_at(600, 600));
    assert!(!w.remove_green_at(600, 600));
    // The local ship picks up the death green and reports where it was.
    place(&mut w, 512 * 16 + 8, 512 * 16 + 8, 0);
    let ev = w.step(&[]);
    assert!(ev.contains(&Event::GreenTaken {
        ship: 0,
        x: 512,
        y: 512,
        prize: 3
    }));
    assert!(w.greens().is_empty());
    // Unpicked death greens expire after DeathPrizeTime.
    w.spawn_death_green(300, 300, 5);
    hold(
        ShipInput::default(),
        w.settings.death_prize_time + 1,
        &mut w,
    );
    assert!(w.greens().is_empty());
}

// --- Remote ships ---------------------------------------------------------------------

fn report(x: i32, y: i32, x_speed: i32) -> RemoteState {
    RemoteState {
        x,
        y,
        x_speed,
        y_speed: 0,
        direction: 0,
        toggles: 0,
        bounty: 0,
        energy: None,
    }
}

#[test]
fn remote_ship_glides_to_small_corrections_and_jumps_big_ones() {
    let mut w = open_world();
    let i = w.add_remote_ship(7, 0, 1);
    w.set_remote_state(i, &report(8000, 8000, 0), 0);
    assert_eq!(w.ships[i].pos.pixels().x, 8000);
    // 20 px off: no jump, halfway after 30 ms and there after 60 ms.
    w.set_remote_state(i, &report(8020, 8000, 0), 0);
    assert_eq!(w.ships[i].pos.pixels().x, 8000);
    hold(ShipInput::default(), 3, &mut w);
    let x = w.ships[i].pos.pixels().x;
    assert!((8008..=8012).contains(&x), "{x}");
    hold(ShipInput::default(), 3, &mut w);
    assert_eq!(w.ships[i].pos.pixels().x, 8020);
    // and stays there once the glide is over
    hold(ShipInput::default(), 20, &mut w);
    assert_eq!(w.ships[i].pos.pixels().x, 8020);
    // 100 px off: jump.
    w.set_remote_state(i, &report(8120, 8000, 0), 0);
    assert_eq!(w.ships[i].pos.pixels().x, 8120);
    // Warping (flash) always jumps.
    let mut warped = report(8130, 8000, 0);
    warped.toggles = toggle::FLASH;
    w.set_remote_state(i, &warped, 0);
    assert_eq!(w.ships[i].pos.pixels().x, 8130);
}

/// A correction glides in over the ticks since the ship's previous report,
/// 6 to 20, so it is over about when the next one comes, and lands exactly.
#[test]
fn remote_ship_glides_over_the_report_interval() {
    for (gap, glide) in [(10, 10), (2, 6), (50, 20)] {
        let mut w = open_world();
        let i = w.add_remote_ship(7, 0, 1);
        w.set_remote_state(i, &report(8000, 8000, 0), 0);
        hold(ShipInput::default(), gap, &mut w);
        w.set_remote_state(i, &report(8017, 8000, 0), 0);
        assert_eq!(w.ships[i].lerp_ticks, glide, "reports {gap} ticks apart");
        hold(ShipInput::default(), glide - 1, &mut w);
        assert!(w.ships[i].pos.pixels().x < 8017, "{gap}: not there early");
        hold(ShipInput::default(), 1, &mut w);
        assert_eq!(w.ships[i].pos.pixels().x, 8017, "{gap}: there on time");
    }
}

#[test]
fn remote_ship_is_carried_forward_off_walls() {
    // Wall at x = 520 tiles; the ship flies right at 1600 px/10s (1.6 px/tick).
    let mut w = world_with(Some(&wall_column(520)), bare());
    let i = w.add_remote_ship(7, 0, 1);
    let x0 = 520 * 16 - 60;
    w.set_remote_state(i, &report(x0, 8000, 1600), 0);
    // Reported 1 s ago: 160 px of travel would cross the wall, so it bounced back.
    w.set_remote_state(i, &report(x0, 8000, 1600), 100);
    let ship = &w.ships[i];
    assert!(ship.pos.pixels().x < 520 * 16, "{:?}", ship.pos.pixels());
    assert!(ship.vel.x < 0);
}

// --- Flaggers, bomb gravity, wormhole switching ------------------------------------------

#[test]
fn flaggers_get_upgrades_costs_and_damage_changes() {
    let mut settings = bare();
    settings.flagger.fire_cost_percent = 500;
    settings.flagger.damage_percent = 2000;
    settings.flagger.speed_adjustment = -500;
    let mut w = world_with(None, settings);
    w.add_ship(0, 0, 0);
    w.add_ship(1, 0, 1);
    place(&mut w, 8000, 8000, 0);
    arm(&mut w, 0);
    w.ships[0].energy = 1000 * ENERGY_SCALE;
    let gun = key(|i| i.gun = true);

    // Not a flagger: level 1 bullet at full cost.
    let ev = hold(gun, 1, &mut w);
    assert!(ev.contains(&Event::FiredGun {
        ship: 0,
        level: 0,
        multifire: false
    }));
    let full = 1000 * ENERGY_SCALE - w.ships[0].energy;

    // A flagger: one level up (FlaggerGunUpgrade), at half the cost of that level.
    w.ships[0].flagger = true;
    w.ships[0].energy = 1000 * ENERGY_SCALE;
    let ev = hold(gun, 100, &mut w);
    assert!(ev.contains(&Event::FiredGun {
        ship: 0,
        level: 1,
        multifire: false
    }));
    let s = w.settings.ships[0];
    let level2 = (s.bullet_fire_energy * 2) as i32 * ENERGY_SCALE;
    assert_eq!(full, (s.bullet_fire_energy as i32) * ENERGY_SCALE);
    assert_eq!(level2 / 2, level2 * 500 / 1000);

    // Damage taken doubles (FlaggerDamagePercent 2000).
    w.ships[0].energy = 1000 * ENERGY_SCALE;
    let mut events = Vec::new();
    w.damage(0, 1, 100, 0, &mut events);
    assert_eq!(w.ships[0].energy, 800 * ENERGY_SCALE);

    // Top speed drops by FlaggerSpeedAdjustment (clamped at zero).
    w.ships[0].vel = Vel::from_wire(20_000, 0);
    hold(ShipInput::default(), 1, &mut w);
    let top = (s.initial_speed as i64 - 500).max(0) * VEL_SCALE as i64;
    assert!(w.ships[0].vel.length() <= top + VEL_SCALE as i64);
}

#[test]
fn wormholes_pull_bombs_only_with_gravity_bombs() {
    let mut cells = vec![0u8; MAP_TILES * MAP_TILES];
    cells[500 * MAP_TILES + 500] = tile::WORMHOLE;
    let fire_bomb = |gravity_bombs: bool| {
        let mut settings = bare();
        settings.gravity_bombs = gravity_bombs;
        let mut w = world_with(Some(&cells), settings);
        w.add_ship(0, 0, 0);
        // Ship above the wormhole, pointing right: the bomb flies right, past it.
        place(&mut w, 498 * 16, 497 * 16, 10);
        arm(&mut w, 0);
        hold(key(|i| i.bomb = true), 1, &mut w);
        let bomb = w
            .projectiles
            .iter()
            .find(|p| p.kind == ProjectileKind::Bomb)
            .expect("a bomb");
        let before = bomb.vel;
        hold(ShipInput::default(), 5, &mut w);
        let after = w
            .projectiles
            .iter()
            .find(|p| p.kind == ProjectileKind::Bomb)
            .map(|p| p.vel)
            .unwrap();
        (before, after)
    };
    let (b, a) = fire_bomb(false);
    assert_eq!(a.y, b.y, "no pull without GravityBombs");
    let (b, a) = fire_bomb(true);
    assert!(a.y > b.y, "pulled down toward the wormhole: {b:?} -> {a:?}");
}

#[test]
fn wormhole_destination_holds_for_switch_time() {
    let mut cells = vec![0u8; MAP_TILES * MAP_TILES];
    cells[300 * MAP_TILES + 300] = tile::WORMHOLE;
    let mut settings = bare();
    settings.wormhole_switch_time = 500;
    let mut w = world_with(Some(&cells), settings);
    w.spawn_radius = 30;
    w.add_ship(0, 0, 0);
    let trip = |w: &mut World| {
        place(w, 300 * 16 + 8, 300 * 16 + 8, 0);
        hold(ShipInput::default(), 1, w);
        w.ships[0].pos.pixels()
    };
    let first = trip(&mut w);
    assert!(first.x.div_euclid(16) > 400, "warped to spawn: {first:?}");
    let second = trip(&mut w);
    assert_eq!(first, second, "same destination within SwitchTime");
    hold(ShipInput::default(), 600, &mut w);
    let mut changed = false;
    for _ in 0..5 {
        if trip(&mut w) != first {
            changed = true;
            break;
        }
        hold(ShipInput::default(), 600, &mut w);
    }
    assert!(changed, "a new destination after SwitchTime");
}

#[test]
fn turrets_slow_their_host() {
    let mut settings = bare();
    settings.ships[0].turret_speed_penalty = 1000;
    settings.ships[0].turret_thrust_penalty = 5;
    let run = |turrets: u8| {
        let mut w = world_with(None, settings.clone());
        w.add_ship(0, 0, 0);
        place(&mut w, 8000, 8000, 0);
        w.ships[0].turrets = turrets;
        let thrust = key(|i| i.forward = true);
        hold(thrust, 1, &mut w);
        let one_tick = w.ships[0].vel.length();
        hold(thrust, 2000, &mut w);
        (one_tick, w.ships[0].vel.length())
    };
    let (free_accel, free_top) = run(0);
    let (towed_accel, towed_top) = run(2);
    assert!(
        towed_accel < free_accel,
        "less thrust: {towed_accel} vs {free_accel}"
    );
    let s = settings.ships[0];
    assert_eq!(free_top / VEL_SCALE as i64, s.initial_speed as i64);
    assert_eq!(
        towed_top / VEL_SCALE as i64,
        s.initial_speed.saturating_sub(1000) as i64
    );
}

#[test]
fn damage_factor_shakes_a_prize_loose() {
    let mut s = bare();
    // 1 = a prize almost every hit.
    for ship in &mut s.ships {
        ship.damage_factor = 1;
    }
    let mut w = world_with(None, s);
    w.add_ship(0, 0, 0);
    w.ships[0].bounty = 10;
    // A ship at full energy never loses a prize, however hard it is hit.
    let mut ev = Vec::new();
    w.damage(0, 1, 100, 0, &mut ev);
    assert!(!ev.iter().any(|e| matches!(e, Event::PrizeTaken { .. })));
    // Now it is below maximum energy, so hits can cost it prizes.
    let mut lost = 0;
    for _ in 0..20 {
        let mut ev = Vec::new();
        w.ships[0].energy = 500 * ENERGY_SCALE;
        w.damage(0, 1, 50, 0, &mut ev);
        lost += ev
            .iter()
            .filter(|e| matches!(e, Event::PrizeTaken { prize, .. } if *prize < 0))
            .count();
    }
    assert!(lost > 0, "DamageFactor=1 never took a prize in 20 hits");
}

#[test]
fn damage_factor_zero_never_takes_a_prize() {
    let mut s = bare();
    for ship in &mut s.ships {
        ship.damage_factor = 0;
    }
    let mut w = world_with(None, s);
    w.add_ship(0, 0, 0);
    w.ships[0].bounty = 10;
    for _ in 0..50 {
        let mut ev = Vec::new();
        w.ships[0].energy = 500 * ENERGY_SCALE;
        w.damage(0, 1, 50, 0, &mut ev);
        assert!(!ev.iter().any(|e| matches!(e, Event::PrizeTaken { .. })));
    }
    // A ship with no bounty keeps its prizes too, whatever the factor.
    let mut s = bare();
    for ship in &mut s.ships {
        ship.damage_factor = 1;
    }
    let mut w = world_with(None, s);
    w.add_ship(0, 0, 0);
    for _ in 0..50 {
        let mut ev = Vec::new();
        w.ships[0].bounty = 0;
        w.ships[0].energy = 500 * ENERGY_SCALE;
        w.damage(0, 1, 50, 0, &mut ev);
        assert!(!ev.iter().any(|e| matches!(e, Event::PrizeTaken { .. })));
    }
}

#[test]
fn near_death_level_costs_one_bounty_per_crossing() {
    let mut s = bare();
    s.near_death_level = 500;
    for ship in &mut s.ships {
        ship.damage_factor = 0; // keep prizes out of it
    }
    let mut w = world_with(None, s);
    w.add_ship(0, 0, 0);
    w.ships[0].bounty = 3;
    let mut ev = Vec::new();
    // 1000 -> 900: still well above the level.
    w.damage(0, 1, 100, 0, &mut ev);
    assert_eq!(w.ships[0].bounty, 3);
    // 900 -> 400: crosses it, so one bounty goes.
    w.damage(0, 1, 500, 0, &mut ev);
    assert_eq!(w.ships[0].bounty, 2);
    // Already below: staying there costs nothing more.
    w.damage(0, 1, 100, 0, &mut ev);
    assert_eq!(w.ships[0].bounty, 2);
    // Back above and down again: a second crossing, a second bounty.
    w.ships[0].energy = 1000 * ENERGY_SCALE;
    w.damage(0, 1, 600, 0, &mut ev);
    assert_eq!(w.ships[0].bounty, 1);
    // A ship with nothing to lose doesn't wrap round.
    w.ships[0].bounty = 0;
    w.ships[0].energy = 1000 * ENERGY_SCALE;
    w.damage(0, 1, 600, 0, &mut ev);
    assert_eq!(w.ships[0].bounty, 0);
    // Off by default.
    let mut w = open_world();
    w.add_ship(0, 0, 0);
    w.ships[0].bounty = 3;
    w.damage(0, 1, 900, 0, &mut ev);
    assert_eq!(w.ships[0].bounty, 3);
}

#[test]
fn prize_share_limit_shares_with_teammates_under_the_limit() {
    let mut s = bare();
    for ship in &mut s.ships {
        ship.prize_share_limit = 100;
    }
    let mut w = world_with(None, s);
    w.add_ship(0, 0, 7); // on the taker's team, under the limit
    w.add_ship(1, 0, 7); // on the team but too rich
    w.add_ship(2, 0, 9); // another team
    w.ships[0].bounty = 99;
    w.ships[1].bounty = 100;
    w.ships[2].bounty = 0;
    let mut ev = Vec::new();
    w.share_prize(7, 42, Prize::Repel as i32, &mut ev);
    assert_eq!(w.ships[0].items.repels, 1);
    assert_eq!(w.ships[0].bounty, 100);
    assert_eq!(w.ships[1].items.repels, 0);
    assert_eq!(w.ships[2].items.repels, 0);
    // Warp is never shared.
    let before = w.ships[0].pos;
    w.share_prize(7, 42, Prize::Warp as i32, &mut ev);
    assert_eq!(w.ships[0].pos, before);
    // Neither is a prize the taker picked up for themselves.
    w.share_prize(7, 0, Prize::Repel as i32, &mut ev);
    assert_eq!(w.ships[0].items.repels, 1);
}

/// The direct-hit damage `explode()` computed inline before [`direct_damage`],
/// kept verbatim as the reference.
fn direct_before(a: &ArenaSettings, kind: ProjectileKind, level: u8, age: u32) -> u32 {
    match kind {
        ProjectileKind::Burst => a.burst_damage_level,
        ProjectileKind::Shrapnel => {
            if age <= 25 {
                a.inactive_shrap_damage * level as u32
            } else {
                (a.bullet_damage_level + a.bullet_damage_upgrade * level as u32)
                    * a.shrapnel_damage_percent
                    / 1000
            }
        }
        _ => a.bullet_damage_level + a.bullet_damage_upgrade * level as u32,
    }
}

/// The splash damage `explode()` gave one ship before [`Blast`], kept verbatim
/// as the reference: 0 where it skipped the ship. `shooter` is the shooter's
/// distance, `None` for the shooter's own ship or a shooter not in the arena.
#[allow(clippy::too_many_arguments)]
fn splash_before(
    a: &ArenaSettings,
    kind: ProjectileKind,
    level: u8,
    emp: bool,
    owner_bounces: bool,
    d: i64,
    shooter: Option<i64>,
) -> i64 {
    let (mut bomb_dmg, mut level) = (a.bomb_damage_level as i64, level as u32);
    if kind == ProjectileKind::Thor {
        bomb_dmg += bomb_dmg * (level * level) as i64;
        level += 3;
    }
    if emp {
        bomb_dmg = bomb_dmg * a.ebomb_damage_percent as i64 / 1000;
    }
    if owner_bounces {
        bomb_dmg = bomb_dmg * a.bbomb_damage_percent as i64 / 1000;
    }
    let explode = (a.bomb_explode_pixels * (1 + level)) as i64;
    if !(explode > 0 && bomb_dmg > 0) || d >= explode {
        return 0;
    }
    let mut dmg = (explode - d) * bomb_dmg / explode;
    if let Some(sd) = shooter.filter(|&sd| sd < explode) {
        dmg -= (explode - sd) * bomb_dmg / explode / 2;
    }
    dmg
}

const KINDS: [ProjectileKind; 7] = [
    ProjectileKind::Bullet,
    ProjectileKind::Shrapnel,
    ProjectileKind::Bomb,
    ProjectileKind::Mine,
    ProjectileKind::Thor,
    ProjectileKind::Burst,
    ProjectileKind::Decoy,
];

fn damage_settings() -> Vec<ArenaSettings> {
    vec![
        ArenaSettings::default(),
        ArenaSettings {
            ebomb_damage_percent: 350,
            bbomb_damage_percent: 1500,
            bomb_explode_pixels: 37,
            bomb_damage_level: 1234,
            shrapnel_damage_percent: 777,
            inactive_shrap_damage: 33,
            ..ArenaSettings::default()
        },
        ArenaSettings {
            bomb_explode_pixels: 0,
            ..ArenaSettings::default()
        },
        ArenaSettings {
            bomb_damage_level: 0,
            ..ArenaSettings::default()
        },
    ]
}

#[test]
fn public_damage_matches_the_inline_formulas_it_replaced() {
    for a in &damage_settings() {
        for kind in KINDS {
            for level in 0..=4u8 {
                let bomb_like = matches!(
                    kind,
                    ProjectileKind::Bomb | ProjectileKind::Mine | ProjectileKind::Thor
                );
                for age in [0, 1, 24, 25, 26, 100, u32::MAX] {
                    let want = if bomb_like {
                        0
                    } else {
                        direct_before(a, kind, level, age)
                    };
                    assert_eq!(
                        direct_damage(a, kind, level, age),
                        want,
                        "{kind:?} {level} {age}"
                    );
                }
                for emp in [false, true] {
                    for bouncing in [false, true] {
                        let blast = Blast::new(a, kind, level, emp, bouncing);
                        for d in (0..=400).step_by(3) {
                            for shooter in [None, Some(0), Some(5), Some(d), Some(150), Some(999)] {
                                // explode() skips a ship unless the blast has
                                // a radius and damage and reaches it
                                let got =
                                    if blast.radius > 0 && blast.damage > 0 && d < blast.radius {
                                        blast.damage_at(d, shooter)
                                    } else {
                                        0
                                    };
                                let want = splash_before(a, kind, level, emp, bouncing, d, shooter);
                                assert_eq!(
                                    got, want,
                                    "{kind:?} level {level} emp {emp} bouncing {bouncing} d {d} shooter {shooter:?}"
                                );
                            }
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn a_blast_with_no_radius_does_no_damage() {
    let a = ArenaSettings {
        bomb_explode_pixels: 0,
        ..ArenaSettings::default()
    };
    let blast = Blast::new(&a, ProjectileKind::Bomb, 1, false, false);
    assert_eq!(blast.radius, 0);
    assert_eq!(blast.damage_at(0, None), 0);
}

/// A level-2 bomb with one bounce and shrapnel, between walls at tile
/// columns 30 and 40, with no ships: it bounces off one and explodes on the
/// other, and its shrapnel flies on until each piece meets a wall or its time.
fn bomb_into_wall() -> World {
    let mut cells = wall_column(40);
    for y in 0..MAP_TILES {
        cells[y * MAP_TILES + 30] = 1;
    }
    // evenly spaced shrapnel, so some of it flies clear of the wall
    let settings = ArenaSettings {
        shrapnel_random: false,
        ..bare()
    };
    let mut w = world_with(Some(&cells), settings);
    let mut pr = Projectile {
        id: 7,
        owner: 1,
        freq: 0,
        kind: ProjectileKind::Bomb,
        level: 2,
        pos: Pos::from_pixels(600, 500),
        vel: Vel {
            x: 2_000_000,
            y: 300_000,
        },
        spawn_tick: 0,
        end_tick: 400,
        prev_pos: Pos::from_pixels(600, 500),
        bouncing: false,
        bounces_left: 1,
        emp: false,
        proximity: false,
        shrap: 6,
        shrap_level: 1,
        shrap_bouncing: false,
        armed: false,
        prox: None,
        rng_seed: 99,
        launch_rotation: 0,
    };
    pr.prev_pos = pr.pos;
    w.projectiles.push(pr);
    w
}

#[test]
fn stepping_projectiles_through_the_public_api_matches_a_world_step() {
    let mut a = bomb_into_wall();
    let mut b = bomb_into_wall();
    let (mut explosions, mut bounced, mut shrapnel) = (0, false, false);
    for _ in 0..700 {
        let ea: Vec<_> = a
            .step(&[])
            .into_iter()
            .filter(|e| matches!(e, Event::Explosion { .. }))
            .collect();
        b.tick = b.tick.wrapping_add(1);
        let mut eb = Vec::new();
        let mut i = 0;
        while i < b.projectiles.len() {
            match b.step_projectile(i) {
                Outcome::Continue => i += 1,
                Outcome::Vanish => {
                    b.projectiles.swap_remove(i);
                }
                Outcome::Explode { at, target } => {
                    assert_eq!(target, None, "no ships to hit");
                    b.detonate(i, at, target, &mut eb);
                }
            }
        }
        explosions += ea.len();
        bounced |= a
            .projectiles
            .iter()
            .any(|p| p.kind == ProjectileKind::Bomb && p.bounces_left == 0);
        shrapnel |= a
            .projectiles
            .iter()
            .any(|p| p.kind == ProjectileKind::Shrapnel);
        assert_eq!(ea, eb, "tick {}", a.tick);
        let pos = |w: &World| {
            w.projectiles
                .iter()
                .map(|p| (p.kind, p.pos, p.prev_pos))
                .collect::<Vec<_>>()
        };
        assert_eq!(pos(&a), pos(&b), "tick {}", a.tick);
    }
    assert!(bounced, "the bomb bounced off one wall");
    assert!(shrapnel, "its shrapnel flew");
    assert!(explosions > 1, "the bomb and some shrapnel exploded");
    assert!(a.projectiles.is_empty() && b.projectiles.is_empty());
}

#[test]
fn detonating_early_releases_shrapnel_where_it_is() {
    let mut w = bomb_into_wall();
    w.tick = 1;
    let at = Pos::from_pixels(610, 502);
    let mut events = Vec::new();
    w.detonate(0, at, None, &mut events);
    assert_eq!(
        events,
        [Event::Explosion {
            pos: at,
            kind: ProjectileKind::Bomb,
            level: 2,
            emp: false
        }]
    );
    assert_eq!(w.projectiles.len(), 6);
    assert!(
        w.projectiles
            .iter()
            .all(|p| p.kind == ProjectileKind::Shrapnel && p.pos == at)
    );
}

#[test]
fn a_blast_is_softened_for_others_when_its_shooter_is_close() {
    let mut w = world_with(None, bare());
    w.add_ship(1, 0, 0);
    w.add_ship(2, 0, 1);
    for (i, x) in [(0, 500), (1, 520)] {
        w.ships[i].pos = Pos::from_pixels(x, 500);
        assert!(w.ships[i].is_alive());
    }
    let mut pr = bomb_into_wall().projectiles[0].clone();
    pr.level = 0;
    pr.shrap = 0;
    pr.owner = 1;
    w.projectiles.push(pr);
    w.tick = 1;
    let mut events = Vec::new();
    w.detonate(0, Pos::from_pixels(505, 500), None, &mut events);
    let blast = Blast::new(&w.settings, ProjectileKind::Bomb, 0, false, false);
    let hit = |ship: u16| {
        events.iter().find_map(|e| match e {
            Event::ShipHit {
                ship: s, damage, ..
            } if *s == ship => Some(i64::from(*damage)),
            _ => None,
        })
    };
    // the shooter, 5 px away, takes the full damage there
    assert_eq!(hit(1), Some(blast.damage_at(5, None)));
    // the other ship, 15 px away, has it softened by the shooter's 5 px
    let softened = blast.damage_at(15, Some(5));
    assert!(softened < blast.damage_at(15, None));
    assert_eq!(hit(2), Some(softened));
}
