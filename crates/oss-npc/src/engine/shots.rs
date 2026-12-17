//! Players' shots: each weapon event a host passes ([`super::World::fire`])
//! becomes an `oss-sim` projectile, stepped at 100 Hz against the arena's map
//! and tested against the NPCs' hit circles (their active parts, then their
//! bodies). A shot fired in the past is replayed against where the NPCs were
//! then, up to [`MAX_LAG_TICKS`] back.

use std::collections::VecDeque;

use oss_sim::{
    ArenaSettings, Blast, Pos, Projectile, ProjectileKind, TileMap, Vel, World as Sim,
    direct_damage,
};

use super::num::ROT;

/// The most player projectiles a world keeps in flight; a shot past it drops
/// the oldest.
pub const MAX_PROJECTILES: usize = 2048;
/// How far back a shot's fire time may be, in ticks (200 ms): a shot fired
/// earlier counts as fired this long ago.
pub const MAX_LAG_TICKS: i64 = 20;
/// The most shrapnel a bomb may release (`Ship:ShrapnelMax` at its
/// largest): [`Fire::shrapnel`] is clamped to it.
pub const MAX_SHRAPNEL: u8 = 31;
/// The default for [`super::World::set_track_px`]: how far a projectile may
/// travel, in pixels, before it is dropped. The width of the map.
pub const TRACK_PX: i64 = 16384;

/// A weapon a player fired, for [`super::World::fire`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fire {
    /// The player who fired it.
    pub pid: i64,
    /// The tick it was fired on. Up to [`MAX_LAG_TICKS`] before the step that
    /// takes it, it is replayed from there; earlier, it counts from that limit,
    /// and a later tick counts as that step's.
    pub fired: i64,
    /// Where it was fired from, in map pixels (clamped to the map).
    pub at: (i64, i64),
    /// Its velocity in pixels per 10 seconds, as on the wire.
    pub vel: (i64, i64),
    /// The weapon. A decoy hits nothing, and is ignored.
    pub kind: ProjectileKind,
    /// The weapon's level, 0–3 (larger values count as 3).
    pub level: u8,
    /// A bomb's wall bounces before it explodes on one. For a bullet, any
    /// value above 0 makes it a bouncing bullet.
    pub bounces: u8,
    /// An EMP bomb.
    pub emp: bool,
    /// The shrapnel a bomb releases when it explodes, at most
    /// [`MAX_SHRAPNEL`] (larger values count as that).
    pub shrapnel: u8,
    /// That shrapnel's level, 0–3.
    pub shrapnel_level: u8,
}

impl Default for Fire {
    fn default() -> Self {
        Fire {
            pid: 0,
            fired: 0,
            at: (0, 0),
            vel: (0, 0),
            kind: ProjectileKind::Bullet,
            level: 0,
            bounces: 0,
            emp: false,
            shrapnel: 0,
            shrapnel_level: 0,
        }
    }
}

/// One hit circle of a living NPC on a tick, in milli-pixels.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Circle {
    pub npc: usize,
    /// The NPC's life (it counts respawns), so a hit recorded in an earlier
    /// life does not land on the respawned NPC.
    pub life: u64,
    pub freq: i64,
    /// The NPC's ship, 0–7, whose radius a blast measures from.
    pub ship: usize,
    /// The part's index in the NPC's part list, or `None` for the body.
    pub part: Option<usize>,
    pub x: i64,
    pub y: i64,
    pub r: i64,
}

/// A hit a projectile made, for the world to apply.
#[derive(Debug, Clone)]
pub(crate) struct Hit {
    pub npc: usize,
    pub pid: i64,
    pub part: Option<usize>,
    pub weapon: &'static str,
    pub damage: i64,
}

/// The world, as the projectiles see it while they step: each hit applies at
/// once, so a later projectile of the same step meets its result.
pub(crate) trait Targets {
    /// Whether NPC `npc` is alive now in life `life` and, for a part, that
    /// part is active and not destroyed now. A circle of a recorded frame
    /// counts only if it is.
    fn open(&self, npc: usize, life: u64, part: Option<usize>) -> bool;
    /// The hit circles of NPCs at `poses` that are alive in that life, in
    /// their order, each NPC's parts (open or not) before its body.
    fn circles(&self, poses: &[Pose], out: &mut Vec<Circle>);
    /// Player `pid`'s position on tick `t`, in milli-pixels, if known.
    fn shooter(&self, pid: i64, t: i64) -> Option<(i64, i64)>;
    /// Applies a hit.
    fn hit(&mut self, h: Hit);
}

/// A part's offset (pixels, written for an NPC facing rotation 0, up) turned
/// to `facing`, in milli-pixels.
pub(crate) fn turn((ox, oy): (i64, i64), facing: usize) -> (i64, i64) {
    let (rx, ry) = ROT[facing % 40];
    (-ox * ry - oy * rx, ox * rx - oy * ry)
}

/// What the world keeps of a projectile besides its oss-sim state.
#[derive(Debug, Clone, Copy)]
struct Meta {
    pid: i64,
    freq: i64,
    /// Order of creation, for dropping the oldest.
    seq: u64,
    /// The last tick it was stepped on (or created on).
    at: i64,
    /// Distance flown so far, in milli-pixels.
    travel: i64,
    /// A bomb from a ship whose bombs bounce: its blast is
    /// `BBombDamagePercent` of a bomb's.
    bouncing: bool,
}

/// Where a living NPC was on a tick. Its hit circles are built from it only
/// while projectiles fly, once per tick.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Pose {
    pub npc: usize,
    pub life: u64,
    /// Milli-pixels.
    pub x: i64,
    pub y: i64,
    pub facing: usize,
}

/// The living NPCs on one tick, in NPC index order.
#[derive(Debug, Default)]
struct Frame {
    tick: i64,
    poses: Vec<Pose>,
    /// The poses' circles, once a projectile has needed them.
    circles: Option<Vec<Circle>>,
}

/// The players' projectiles of a world and the NPC positions they are
/// replayed against.
pub(crate) struct Shots {
    /// Created by the first shot or [`Shots::set_arena`]: a map costs 1 MiB.
    sim: Option<Box<Sim>>,
    /// Parallel to `sim.projectiles`.
    meta: Vec<Meta>,
    seq: u64,
    track_px: i64,
    /// The last [`MAX_LAG_TICKS`] + 1 ticks' frames, oldest first.
    history: VecDeque<Frame>,
}

impl Shots {
    pub fn new() -> Shots {
        Shots {
            sim: None,
            meta: Vec::new(),
            seq: 0,
            track_px: TRACK_PX,
            history: VecDeque::new(),
        }
    }

    fn sim(&mut self) -> &mut Sim {
        self.sim.get_or_insert_with(|| {
            Box::new(Sim::new(TileMap::empty(), ArenaSettings::default(), 0))
        })
    }

    pub fn set_arena(&mut self, map: TileMap, settings: ArenaSettings) {
        let sim = self.sim();
        sim.map = map;
        sim.settings = settings;
    }

    pub fn set_track_px(&mut self, px: i64) {
        self.track_px = px.max(1);
    }

    pub fn live(&self) -> usize {
        self.meta.len()
    }

    /// An empty pose list to fill for [`Shots::record`], reusing the oldest
    /// frame's.
    pub fn frame_buf(&mut self) -> Vec<Pose> {
        if self.history.len() > MAX_LAG_TICKS as usize {
            let mut f = self.history.pop_front().unwrap_or_default();
            f.poses.clear();
            f.poses
        } else {
            Vec::new()
        }
    }

    /// Records where the living NPCs are on tick `t`.
    pub fn record(&mut self, t: i64, poses: Vec<Pose>) {
        self.history.push_back(Frame {
            tick: t,
            poses,
            circles: None,
        });
        while self.history.len() > MAX_LAG_TICKS as usize + 1 {
            self.history.pop_front();
        }
    }

    /// Adds `f`, fired by a player on `freq`, at tick `now`.
    pub fn add(&mut self, f: Fire, freq: i64, now: i64) {
        if f.kind == ProjectileKind::Decoy {
            return;
        }
        let start = f.fired.clamp(now - MAX_LAG_TICKS, now);
        let seq = self.seq;
        self.seq += 1;
        let sim = self.sim();
        let s = &sim.settings;
        let life = match f.kind {
            ProjectileKind::Bomb | ProjectileKind::Thor => s.bomb_alive_time,
            ProjectileKind::Mine => s.mine_alive_time,
            _ => s.bullet_alive_time,
        };
        let px = |v: i64| v.clamp(0, super::MAP_PX - 1) as i32;
        let wire = |v: i64| v.clamp(-(i32::MAX as i64) / 1000, i32::MAX as i64 / 1000) as i32;
        let pos = Pos::from_pixels(px(f.at.0), px(f.at.1));
        let bomb = matches!(
            f.kind,
            ProjectileKind::Bomb | ProjectileKind::Mine | ProjectileKind::Thor
        );
        sim.projectiles.push(Projectile {
            id: seq as u32,
            owner: 0,
            freq: freq.clamp(0, u16::MAX as i64) as u16,
            kind: f.kind,
            level: f.level.min(3),
            pos,
            vel: Vel::from_wire(wire(f.vel.0), wire(f.vel.1)),
            spawn_tick: start as u32,
            end_tick: (start as u32).wrapping_add(life),
            prev_pos: pos,
            bouncing: !bomb && f.bounces > 0,
            bounces_left: if bomb { f.bounces } else { 0 },
            emp: f.emp,
            proximity: false,
            shrap: f.shrapnel.min(MAX_SHRAPNEL),
            shrap_level: f.shrapnel_level.min(3),
            shrap_bouncing: false,
            armed: false,
            prox: None,
            rng_seed: (seq as u32) ^ 0x9e37_79b9,
            launch_rotation: 0,
        });
        self.meta.push(Meta {
            pid: f.pid,
            freq,
            seq,
            at: start,
            travel: 0,
            bouncing: bomb && f.bounces > 0,
        });
    }

    /// Drops the oldest projectiles past [`MAX_PROJECTILES`], in one pass.
    fn trim(&mut self) {
        let Some(excess) = self.meta.len().checked_sub(MAX_PROJECTILES + 1) else {
            return;
        };
        // sequence numbers are unique: drop every one up to the excess-th smallest
        let mut seqs: Vec<u64> = self.meta.iter().map(|m| m.seq).collect();
        let cut = *seqs.select_nth_unstable(excess).1;
        let keep: Vec<bool> = self.meta.iter().map(|m| m.seq > cut).collect();
        let mut k = keep.iter();
        self.meta.retain(|_| *k.next().expect("one flag each"));
        if let Some(sim) = self.sim.as_mut() {
            let mut k = keep.iter();
            sim.projectiles
                .retain(|_| *k.next().expect("one flag each"));
        }
    }

    /// Steps every projectile up to tick `now` (a new one from its fire
    /// tick), against the frames recorded for each tick, applying each hit
    /// to `to` as it is made. A step after a gap (ticks never stepped)
    /// replays at most [`MAX_LAG_TICKS`] ticks, and a tick with no frame has
    /// no NPCs.
    pub fn step(&mut self, now: i64, to: &mut dyn Targets) {
        self.trim();
        let Some(from) = self.meta.iter().map(|m| m.at + 1).min() else {
            return;
        };
        let mut scratch = Vec::new();
        for k in from.max(now - MAX_LAG_TICKS)..=now {
            let frame = self.history.iter_mut().rev().find(|f| f.tick == k);
            let circles: &[Circle] = match frame {
                Some(f) => f.circles.get_or_insert_with(|| {
                    let mut v = Vec::new();
                    to.circles(&f.poses, &mut v);
                    v
                }),
                None => &[],
            };
            let Some(sim) = self.sim.as_mut().filter(|s| !s.projectiles.is_empty()) else {
                break;
            };
            sim.tick = k as u32;
            let mut i = 0;
            while i < sim.projectiles.len() {
                let m = &mut self.meta[i];
                if m.at >= k {
                    i += 1;
                    continue;
                }
                m.at = k;
                let out = sim.step_projectile(i);
                let pr = &sim.projectiles[i];
                let (p0, p1) = (milli(pr.prev_pos), milli(pr.pos));
                m.travel = m
                    .travel
                    .saturating_add(isqrt(sq(p1.0 - p0.0) + sq(p1.1 - p0.1)));
                let gone = matches!(out, oss_sim::Outcome::Vanish)
                    || m.travel > self.track_px.saturating_mul(1000);
                if gone {
                    sim.projectiles.swap_remove(i);
                    self.meta.swap_remove(i);
                    continue;
                }
                let (meta, kind) = (*m, pr.kind);
                let bomb = pr.is_bomb_like();
                let live = kind != ProjectileKind::Burst || pr.armed;
                let contact = if live {
                    first_contact(circles, p0, p1, meta.freq, to)
                } else {
                    None
                };
                let explode_at = match (contact, out) {
                    (Some(_), _) if bomb => Some(pr.prev_pos),
                    (Some(c), _) => {
                        let age = (k as u32).wrapping_sub(pr.spawn_tick);
                        to.hit(Hit {
                            npc: c.npc,
                            pid: meta.pid,
                            part: c.part,
                            weapon: weapon(kind),
                            damage: direct_damage(&sim.settings, kind, pr.level, age) as i64,
                        });
                        None
                    }
                    (None, oss_sim::Outcome::Explode { at, .. }) if bomb => Some(at),
                    (None, oss_sim::Outcome::Explode { .. }) => None,
                    (None, _) => {
                        i += 1;
                        continue;
                    }
                };
                let Some(at) = explode_at else {
                    sim.projectiles.swap_remove(i);
                    self.meta.swap_remove(i);
                    continue;
                };
                let blast = Blast::new(&sim.settings, kind, pr.level, pr.emp, meta.bouncing);
                sim.detonate(i, at, None, &mut scratch);
                scratch.clear();
                self.meta.swap_remove(i);
                while self.meta.len() < sim.projectiles.len() {
                    self.meta.push(Meta {
                        seq: self.seq,
                        at: k,
                        travel: 0,
                        ..meta
                    });
                    self.seq += 1;
                }
                let at = milli(at);
                let shooter = to.shooter(meta.pid, k).map(|p| px_dist(at, p));
                blast_hits(circles, &sim.settings, at, &blast, shooter, meta, kind, to);
            }
            // shrapnel may have pushed it past the cap
            self.trim();
        }
    }
}

/// A projectile's first contact: its NPC and circle.
#[derive(Debug, Clone, Copy)]
struct Contact {
    npc: usize,
    part: Option<usize>,
}

/// The NPC a projectile moving from `p0` to `p1` enters first, and the
/// circle: an open part's before the body's, whichever it touches first.
/// Circles that are not open now ([`Targets::open`]) are passed through.
fn first_contact(
    circles: &[Circle],
    p0: (i64, i64),
    p1: (i64, i64),
    freq: i64,
    to: &dyn Targets,
) -> Option<Contact> {
    let mut best: Option<(i64, Contact)> = None;
    let mut k = 0;
    while k < circles.len() {
        let c0 = circles[k];
        let (mut part, mut body) = (None::<(i64, usize)>, None::<i64>);
        let mut j = k;
        while j < circles.len() && circles[j].npc == c0.npc {
            let c = circles[j];
            if c.freq != freq
                && let Some(s) = entry(p0, p1, c)
                && to.open(c.npc, c.life, c.part)
            {
                match c.part {
                    Some(p) if part.is_none_or(|(b, _)| s < b) => part = Some((s, p)),
                    Some(_) => {}
                    None => body = Some(s),
                }
            }
            j += 1;
        }
        // NPCs are ranked by where the shot first enters them; within one,
        // a part it touches counts before the body
        let hit = match (part, body) {
            (Some((s, p)), b) => Some((b.map_or(s, |b| b.min(s)), Some(p))),
            (None, Some(s)) => Some((s, None)),
            (None, None) => None,
        };
        if let Some((s, p)) = hit
            && best.is_none_or(|b| s < b.0)
        {
            best = Some((
                s,
                Contact {
                    npc: c0.npc,
                    part: p,
                },
            ));
        }
        k = j;
    }
    best.map(|(_, c)| c)
}

/// Where along `p0`→`p1` (in millionths) the segment enters circle `c`, if
/// it does; 0 if `p0` is already inside.
fn entry(p0: (i64, i64), p1: (i64, i64), c: Circle) -> Option<i64> {
    let (fx, fy) = ((p0.0 - c.x) as i128, (p0.1 - c.y) as i128);
    let r = c.r as i128;
    let c0 = fx * fx + fy * fy - r * r;
    if c0 <= 0 {
        return Some(0);
    }
    let (dx, dy) = ((p1.0 - p0.0) as i128, (p1.1 - p0.1) as i128);
    let a = dx * dx + dy * dy;
    let b = 2 * (dx * fx + dy * fy);
    if a == 0 || b >= 0 {
        return None;
    }
    let disc = b * b - 4 * a * c0;
    if disc < 0 {
        return None;
    }
    let num = -b - (disc as u128).isqrt() as i128;
    let den = 2 * a;
    if num > den {
        return None;
    }
    Some((num.max(0) * 1_000_000 / den) as i64)
}

/// A blast's hits. Every open circle of each NPC (not on the shooter's
/// freq) is considered, and the nearest counts: the NPC is hit once, on it.
/// oss-sim damages a ship by the distance from the explosion to its centre;
/// a circle larger than the NPC's ship is measured as a ship-sized target at
/// its edge, so the distance is the centre distance less the circle's
/// radius beyond the ship's (`Ship:Radius`), at least 0. A circle the size
/// of the ship takes what that ship would.
#[allow(clippy::too_many_arguments)]
fn blast_hits(
    circles: &[Circle],
    settings: &ArenaSettings,
    at: (i64, i64),
    blast: &Blast,
    shooter: Option<i64>,
    meta: Meta,
    kind: ProjectileKind,
    to: &mut dyn Targets,
) {
    let mut k = 0;
    while k < circles.len() {
        let c0 = circles[k];
        let mut near: Option<(i64, Option<usize>)> = None;
        let mut j = k;
        while j < circles.len() && circles[j].npc == c0.npc {
            let c = circles[j];
            let ship_r = settings.ships[c.ship % 8].radius_pixels() as i64;
            let beyond = (c.r.div_euclid(1000) - ship_r).max(0);
            let d = (px_dist(at, (c.x, c.y)) - beyond).max(0);
            if c.freq != meta.freq
                && near.is_none_or(|(b, _)| d < b)
                && to.open(c.npc, c.life, c.part)
            {
                near = Some((d, c.part));
            }
            j += 1;
        }
        if let Some((d, part)) = near {
            let damage = blast.damage_at(d, shooter);
            if damage > 0 {
                to.hit(Hit {
                    npc: c0.npc,
                    pid: meta.pid,
                    part,
                    weapon: weapon(kind),
                    damage,
                });
            }
        }
        k = j;
    }
}

/// The npc spec's weapon name of a projectile kind, for armor.
fn weapon(kind: ProjectileKind) -> &'static str {
    match kind {
        ProjectileKind::Bomb | ProjectileKind::Mine => "bomb",
        ProjectileKind::Thor => "thor",
        ProjectileKind::Shrapnel => "shrapnel",
        ProjectileKind::Burst => "burst",
        _ => "bullet",
    }
}

/// A position in milli-pixels.
fn milli(p: Pos) -> (i64, i64) {
    (p.x.div_euclid(1000), p.y.div_euclid(1000))
}

/// The distance between two milli-pixel points in whole pixels, as oss-sim
/// measures a blast: between whole pixels.
fn px_dist(a: (i64, i64), b: (i64, i64)) -> i64 {
    let (dx, dy) = (
        a.0.div_euclid(1000) - b.0.div_euclid(1000),
        a.1.div_euclid(1000) - b.1.div_euclid(1000),
    );
    isqrt(sq(dx) + sq(dy))
}

fn sq(v: i64) -> i64 {
    v.saturating_mul(v)
}

fn isqrt(v: i64) -> i64 {
    (v.max(0) as u64).isqrt() as i64
}
