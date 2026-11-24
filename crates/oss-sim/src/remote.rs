//! Ships driven by the network: other players, as the server reports them.
//!
//! Each client simulates only its own ship authoritatively. Other ships are placed
//! from position packets and then extrapolated by the normal physics between updates
//! (they bounce off walls but never respawn, warp or take damage locally); the weapons
//! they fire are recreated from weapon packets so every client sees the same shots.

use crate::fixed::{DIRECTION_HEADINGS, POS_SCALE, Pos, VEL_SCALE, Vec2, Vel, heading, scale_unit};
use crate::ship::{Ship, ShipState, toggle};
use crate::weapons::{ProjectileKind, shrap_seed, vel};
use crate::world::{Event, World, move_axis};

/// Longest a reported position is carried forward (1 s).
const MAX_EXTRAPOLATION: u32 = 100;
/// Corrections of four tiles or more on either axis jump instead of easing.
const SNAP_DISTANCE: i64 = 64 * POS_SCALE;

/// What one position report changed, for measuring how well remote ships are
/// tracked. Distances are in pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RemoteCorrection {
    /// How far the local prediction was from the reported truth.
    pub predicted_px: f32,
    /// How far the ship was drawn from the truth when the report arrived.
    pub shown_px: f32,
    /// The correction jumped (spawn, warp, or too far to ease).
    pub snapped: bool,
    /// The ship's velocity changed by more than 10 px/10 s since the last report
    /// (it thrust or turned): the case constant-velocity prediction gets wrong.
    pub accelerated: bool,
}

fn px_len((x, y): (i64, i64)) -> f32 {
    let (x, y) = (x as f64 / POS_SCALE as f64, y as f64 / POS_SCALE as f64);
    (x * x + y * y).sqrt() as f32
}

/// What a weapon packet says was fired.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteWeaponKind {
    Bullet,
    BouncingBullet,
    Bomb,
    ProximityBomb,
    Repel,
    Decoy,
    Burst,
    Thor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RemoteWeapon {
    pub kind: RemoteWeaponKind,
    /// 0..=3.
    pub level: u8,
    /// Multifire for bullets, mine for bombs.
    pub alternate: bool,
    pub shrap: u8,
    pub shrap_level: u8,
    pub shrap_bouncing: bool,
}

/// A position report for a remote ship, in wire units.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RemoteState {
    /// Pixels.
    pub x: i32,
    pub y: i32,
    /// Pixels per 10 s.
    pub x_speed: i32,
    pub y_speed: i32,
    /// 0..40.
    pub direction: u8,
    pub toggles: u8,
    pub bounty: u32,
    pub energy: Option<u32>,
}

impl World {
    pub fn ship_index(&self, id: u16) -> Option<usize> {
        self.ships.iter().position(|s| s.id == id)
    }

    /// Adds a network-driven ship. It stays dead (invisible) until its first position.
    pub fn add_remote_ship(&mut self, id: u16, kind: u8, freq: u16) -> usize {
        if let Some(i) = self.ship_index(id) {
            self.ships.remove(i);
        }
        let kind = kind.min(7);
        let mut ship = Ship::new(id, kind, freq, &self.settings.ships[kind as usize]);
        ship.takes_damage = false;
        ship.remote = true;
        ship.state = ShipState::Dead {
            respawn_tick: self.tick,
        };
        self.ships.push(ship);
        self.ships.len() - 1
    }

    pub fn remove_ship(&mut self, id: u16) {
        self.ships.retain(|s| s.id != id);
    }

    /// Places a remote ship from a position report; `age_ticks` is how old the report
    /// is, and the ship is moved forward along its velocity by that much.
    ///
    /// The ship's position becomes that true, carried-forward position at once:
    /// everything that depends on where a ship is (your shots hitting it, its shots
    /// leaving it, radar) uses the newest truth there is. Only the drawing eases over
    /// from where it was shown, in a few frames ([`Ship::draw_offset`]), so the ship
    /// doesn't flicker; big corrections, spawns and warps jump.
    pub fn set_remote_state(
        &mut self,
        index: usize,
        st: &RemoteState,
        age_ticks: u32,
    ) -> Option<RemoteCorrection> {
        let ship = self.ships.get(index)?;
        // Where the ship is now: the reported state carried forward `age` ticks,
        // bouncing off walls on the way.
        let radius = self.settings.ships[ship.kind as usize % 8].radius_pixels();
        let bounce = self.settings.bounce_factor.max(1) as i64;
        let mut probe = ship.clone();
        probe.pos = Pos::new(st.x as i64 * POS_SCALE, st.y as i64 * POS_SCALE);
        probe.vel = Vel::from_wire(st.x_speed, st.y_speed);
        let terrain = self.terrain();
        for _ in 0..age_ticks.min(MAX_EXTRAPOLATION) {
            move_axis(&terrain, &mut probe, radius, 0, bounce);
            move_axis(&terrain, &mut probe, radius, 1, bounce);
        }
        let (pos, v) = (probe.pos, probe.vel);

        let ship = &mut self.ships[index];
        let was_alive = ship.is_alive();
        ship.state = ShipState::Alive;
        ship.vel = v;
        // How far our prediction was from the truth, and how far the picture was.
        let predicted = (ship.pos.x - pos.x, ship.pos.y - pos.y);
        // The owner changed its velocity since we last heard (thrust or a turn), as
        // opposed to coasting, where only walls change it.
        let dv = (
            (v.x as i64 - ship.vel.x as i64) as f64,
            (v.y as i64 - ship.vel.y as i64) as f64,
        );
        let accelerated = (dv.0 * dv.0 + dv.1 * dv.1).sqrt() > 10.0 * VEL_SCALE as f64;
        let drawn = ship.drawn();
        let shown = (drawn.x - pos.x, drawn.y - pos.y);
        let far = shown.0.abs() >= SNAP_DISTANCE || shown.1.abs() >= SNAP_DISTANCE;
        let snapped = !was_alive || far || st.toggles & toggle::FLASH != 0;
        let prev_drawn = ship.prev_drawn();
        ship.pos = pos;
        ship.prev_pos = pos;
        if snapped {
            // Just spawned, warped or badly out of step: jump there.
            ship.draw_offset = Pos::default();
            ship.prev_draw_offset = Pos::default();
        } else {
            // Keep the picture where it was this instant and ease it in from there.
            ship.draw_offset = Pos::new(shown.0, shown.1);
            ship.prev_draw_offset = Pos::new(prev_drawn.x - pos.x, prev_drawn.y - pos.y);
        }
        ship.rotation = (st.direction as u32 % 40) * 1000;
        ship.toggles = st.toggles;
        ship.bounty = st.bounty;
        if let Some(e) = st.energy {
            ship.energy = e.min(i32::MAX as u32 / 1000) as i32 * 1000;
        }
        was_alive.then_some(RemoteCorrection {
            predicted_px: px_len(predicted),
            shown_px: px_len(shown),
            snapped,
            accelerated,
        })
    }

    /// Marks a ship dead (after a kill reported by the server).
    pub fn kill_ship(&mut self, id: u16, killer: u16, events: &mut Vec<Event>) {
        let enter_delay = self.settings.enter_delay;
        let tick = self.tick;
        if let Some(ship) = self.ships.iter_mut().find(|s| s.id == id && s.is_alive()) {
            ship.state = ShipState::Dead {
                respawn_tick: tick.wrapping_add(enter_delay),
            };
            ship.vel = Vel::default();
            events.push(Event::ShipKilled {
                ship: id,
                killer,
                pos: ship.pos,
            });
        }
    }

    /// Recreates a weapon fired by ship `index` with the report `st` that carried it,
    /// `age_ticks` old (the same report and age given to [`World::set_remote_state`]).
    ///
    /// The shot leaves from where and when the shooter actually fired: the reported
    /// position, velocity and heading at the report's tick, not wherever the local copy
    /// of the ship happens to be drawn. It is then flown forward `age_ticks` so it is
    /// where it really is now, with its lifetime counted from the moment of firing.
    pub fn fire_remote(
        &mut self,
        index: usize,
        st: &RemoteState,
        w: RemoteWeapon,
        age_ticks: u32,
        events: &mut Vec<Event>,
    ) {
        let Some(ship) = self.ships.get_mut(index) else {
            return;
        };
        let age = age_ticks.min(MAX_EXTRAPOLATION);
        let now = self.tick;
        let fired_at = now.wrapping_sub(age);
        // Put the ship back where it fired from for the launch only.
        let saved = (ship.pos, ship.vel, ship.rotation);
        ship.pos = Pos::new(st.x as i64 * POS_SCALE, st.y as i64 * POS_SCALE);
        ship.vel = Vel::from_wire(st.x_speed, st.y_speed);
        ship.rotation = (st.direction as u32 % 40) * 1000;
        let first_new = self.projectiles.len();
        self.tick = fired_at;
        self.launch_remote(index, w, events);
        let ship = &mut self.ships[index];
        (ship.pos, ship.vel, ship.rotation) = saved;
        // Fly the new shots through the ticks that have passed since.
        for k in 1..=age {
            self.tick = fired_at.wrapping_add(k);
            self.step_projectiles_from(first_new, events);
        }
        self.tick = now;
    }

    fn launch_remote(&mut self, index: usize, w: RemoteWeapon, events: &mut Vec<Event>) {
        let Some(ship) = self.ships.get(index) else {
            return;
        };
        let s = self.settings.ships[ship.kind as usize];
        let tick = self.tick;
        let (id, freq) = (ship.id, ship.freq);
        let p = ship.pos.pixels();
        let origin = Pos::from_pixels(p.x, p.y);
        let base = {
            let v = ship.vel.to_wire();
            Vel::from_wire(v.x, v.y)
        };
        let direction = ship.direction();
        let fwd = DIRECTION_HEADINGS[direction as usize];
        let rotation = ship.rotation;
        let level = w.level.min(3);
        let add = |a: Vel, b: Vec2<i64>| Vel::new(a.x + b.x as i32, a.y + b.y as i32);

        match w.kind {
            RemoteWeaponKind::Bullet | RemoteWeaponKind::BouncingBullet => {
                let end = tick.wrapping_add(self.settings.bullet_alive_time);
                let bouncing = w.kind == RemoteWeaponKind::BouncingBullet;
                let spawn = |world: &mut World, pos: Pos, unit: Vec2<i32>| {
                    let v = add(
                        base,
                        scale_unit(unit, s.bullet_speed as i64 * VEL_SCALE as i64),
                    );
                    let mut pr =
                        world.new_projectile(id, freq, ProjectileKind::Bullet, level, pos, v, end);
                    pr.bouncing = bouncing;
                    world.projectiles.push(pr);
                };
                if s.double_barrel {
                    let off = scale_unit(
                        Vec2::new(-fwd.y, fwd.x),
                        s.radius_pixels() as i64 * 3 / 4 * POS_SCALE,
                    );
                    spawn(self, Pos::new(origin.x - off.x, origin.y - off.y), fwd);
                    spawn(self, Pos::new(origin.x + off.x, origin.y + off.y), fwd);
                } else {
                    spawn(self, origin, fwd);
                }
                if w.alternate {
                    let spread = s.multi_fire_angle as i64 * 40_000 / (111 * 360);
                    let b = direction as i64 * 1000;
                    spawn(self, origin, heading(b + spread));
                    spawn(self, origin, heading(b - spread));
                }
                events.push(Event::FiredGun {
                    ship: id,
                    level,
                    multifire: w.alternate,
                });
            }
            RemoteWeaponKind::Bomb | RemoteWeaponKind::ProximityBomb | RemoteWeaponKind::Thor => {
                let thor = w.kind == RemoteWeaponKind::Thor;
                let mine = w.alternate && !thor;
                let (kind, v, life) = if thor {
                    let v = add(
                        base,
                        scale_unit(fwd, s.bomb_speed as i64 * VEL_SCALE as i64),
                    );
                    (ProjectileKind::Thor, v, self.settings.bomb_alive_time)
                } else if mine {
                    (
                        ProjectileKind::Mine,
                        Vel::default(),
                        self.settings.mine_alive_time,
                    )
                } else {
                    let v = add(
                        base,
                        scale_unit(fwd, s.bomb_speed as i64 * VEL_SCALE as i64),
                    );
                    (ProjectileKind::Bomb, v, self.settings.bomb_alive_time)
                };
                let mut pr = self.new_projectile(
                    id,
                    freq,
                    kind,
                    if thor { 0 } else { level },
                    origin,
                    v,
                    tick.wrapping_add(life),
                );
                pr.bounces_left = if kind == ProjectileKind::Bomb {
                    s.bomb_bounce_count
                } else {
                    0
                };
                pr.emp = s.emp_bomb && !thor;
                pr.proximity = thor || w.kind == RemoteWeaponKind::ProximityBomb;
                pr.shrap = w.shrap;
                pr.shrap_level = w.shrap_level.min(3);
                pr.shrap_bouncing = w.shrap_bouncing;
                pr.rng_seed = shrap_seed(&pr);
                self.projectiles.push(pr);
                events.push(match (thor, mine) {
                    (true, _) => Event::ThorFired { ship: id },
                    (_, true) => Event::LaidMine { ship: id, level },
                    _ => Event::FiredBomb { ship: id, level },
                });
            }
            RemoteWeaponKind::Burst => {
                let count = s.burst_shrapnel.max(1) as i64;
                let end = tick.wrapping_add(self.settings.bullet_alive_time);
                for i in 0..count {
                    let v = vel(scale_unit(
                        heading(i * 40_000 / count),
                        s.burst_speed as i64 * VEL_SCALE as i64,
                    ));
                    let mut pr =
                        self.new_projectile(id, freq, ProjectileKind::Burst, 0, origin, v, end);
                    pr.bouncing = true;
                    self.projectiles.push(pr);
                }
                events.push(Event::BurstFired { ship: id });
            }
            RemoteWeaponKind::Decoy => {
                let end = tick.wrapping_add(self.settings.decoy_alive_time);
                let mut pr =
                    self.new_projectile(id, freq, ProjectileKind::Decoy, 0, origin, base, end);
                pr.launch_rotation = rotation;
                pr.bouncing = true;
                self.projectiles.push(pr);
                events.push(Event::DecoyLaunched { ship: id });
            }
            RemoteWeaponKind::Repel => {
                self.repel(index, events);
                events.push(Event::Repelled {
                    ship: id,
                    pos: origin,
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ArenaSettings, ShipInput, TileMap};

    fn world() -> World {
        let mut s = ArenaSettings::default();
        for ship in &mut s.ships {
            ship.initial_bounty = 0;
        }
        s.exact_damage = true;
        let mut w = World::new(TileMap::empty(), s, 1);
        w.prize_seed = 0;
        w
    }

    #[test]
    fn remote_ship_follows_reports_and_extrapolates() {
        let mut w = world();
        let i = w.add_remote_ship(7, 2, 1);
        assert!(!w.ships[i].is_alive());
        let st = RemoteState {
            x: 8000,
            y: 8000,
            x_speed: 1000,
            direction: 10,
            ..Default::default()
        };
        w.set_remote_state(i, &st, 10);
        // 10 ticks old at 1000 px/10s = 10 px further on.
        assert_eq!(w.ships[i].pos.pixels(), Vec2::new(8010, 8000));
        w.step(&[]);
        assert_eq!(w.ships[i].pos.pixels(), Vec2::new(8011, 8000));
        // Dead remote ships stay dead until the next report.
        let mut ev = Vec::new();
        w.kill_ship(7, 3, &mut ev);
        for _ in 0..500 {
            w.step(&[]);
        }
        assert!(!w.ships[w.ship_index(7).unwrap()].is_alive());
    }

    #[test]
    fn remote_bullets_hit_the_local_ship() {
        let mut w = world();
        let me = w.add_ship(1, 0, 0);
        w.ships[me].pos = Pos::from_pixels(8000, 8000);
        w.ships[me].energy = 100_000;
        let r = w.add_remote_ship(2, 0, 1);
        w.set_remote_state(
            r,
            &RemoteState {
                x: 7900,
                y: 8000,
                direction: 10,
                ..Default::default()
            },
            0,
        );
        let mut ev = Vec::new();
        let gun = RemoteWeapon {
            kind: RemoteWeaponKind::Bullet,
            level: 0,
            alternate: false,
            shrap: 0,
            shrap_level: 0,
            shrap_bouncing: false,
        };
        let st = RemoteState {
            x: 7900,
            y: 8000,
            direction: 10,
            ..Default::default()
        };
        w.fire_remote(r, &st, gun, 0, &mut ev);
        assert_eq!(w.projectiles.len(), 1);
        let mut hit = false;
        for _ in 0..100 {
            hit |= w.step(&[ShipInput::default()]).iter().any(|e| {
                matches!(
                    e,
                    Event::ShipKilled {
                        ship: 1,
                        killer: 2,
                        ..
                    }
                )
            });
        }
        assert!(hit, "200 damage kills a ship with 100 energy");
    }

    fn gun() -> RemoteWeapon {
        RemoteWeapon {
            kind: RemoteWeaponKind::Bullet,
            level: 0,
            alternate: false,
            shrap: 0,
            shrap_level: 0,
            shrap_bouncing: false,
        }
    }

    #[test]
    fn a_remote_shot_leaves_from_the_reported_spot_not_the_drawn_one() {
        let mut w = world();
        let r = w.add_remote_ship(2, 0, 1);
        let at = |x| RemoteState {
            x,
            y: 8000,
            direction: 10,
            ..Default::default()
        };
        w.set_remote_state(r, &at(8000), 0);
        // 20 px on: the drawn ship glides there over 200 ms, still at 8000 now.
        w.set_remote_state(r, &at(8020), 0);
        assert_eq!(w.ships[r].drawn().pixels().x, 8000);
        let mut ev = Vec::new();
        w.fire_remote(r, &at(8020), gun(), 0, &mut ev);
        assert_eq!(w.projectiles[0].pos.pixels(), Vec2::new(8020, 8000));
        // The ship itself is at the truth; the picture is left easing as it was.
        assert_eq!(w.ships[r].pos.pixels().x, 8020);
        assert_eq!(w.ships[r].drawn().pixels().x, 8000);
    }

    #[test]
    fn an_old_remote_shot_is_where_it_would_be_had_it_arrived_at_once() {
        let st = RemoteState {
            x: 8000,
            y: 8000,
            x_speed: 500,
            direction: 10,
            ..Default::default()
        };
        // Heard about 15 ticks late...
        let mut late = world();
        let r = late.add_remote_ship(2, 0, 1);
        late.set_remote_state(r, &st, 15);
        let mut ev = Vec::new();
        late.fire_remote(r, &st, gun(), 15, &mut ev);
        // ...against heard at once and flown 15 ticks.
        let mut prompt = world();
        let r = prompt.add_remote_ship(2, 0, 1);
        prompt.set_remote_state(r, &st, 0);
        prompt.fire_remote(r, &st, gun(), 0, &mut ev);
        for _ in 0..15 {
            prompt.step(&[]);
        }
        let (a, b) = (&late.projectiles[0], &prompt.projectiles[0]);
        assert_eq!(a.pos, b.pos);
        assert_eq!(a.vel, b.vel);
        assert_eq!(
            a.end_tick.wrapping_sub(late.tick),
            b.end_tick.wrapping_sub(prompt.tick)
        );
    }
}
