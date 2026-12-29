//! Deterministic quest attempts. One step represents 10 ms of arena time.
//!
//! Load a checked pack with [Engine::new], set live positions with
//! [Engine::set_position], then pass arena [Trigger]s to [Engine::step].
//! Drain [Engine::take_events] after each tick for actions and tracker changes.
//! [run_quest_json] provides the same simulation for prerecorded player tracks.
//!
//! A host keeps one engine per arena for as long as the arena lives. It adds
//! and removes players as they come and go ([Engine::add_player],
//! [Engine::remove_player]), keeps their ledgers in step with the zone's
//! ([Engine::set_player_data], after applying the engine's change events),
//! carries their repeat state between arenas ([Engine::remove_player] gives
//! it, [Engine::set_run_state] restores it), and sets the real time
//! ([Engine::set_clock]). The repeat state is one JSON object, which a host
//! stores under the player's stable identity, not their pid:
//! `{ "last_end": { <quest>: <unix seconds> }, "day": { <quest>: <day> },
//! "xp_day": { <quest>: { "<reward index>": <day> } } }`, where a day is the
//! clock's seconds divided by 86,400, rounded down. Players and a clock given
//! this way before the first tick give the same run as the same values in a
//! `run_quest` input.
//!
//! A goal's optional `sustain` duration counts consecutive qualifying seconds
//! (1–86400) per player, resetting when a tick is missed.
//!
//! The balls and flags an attempt spawns are forgotten at the end of the tick
//! in which the attempt ends. An NPC it spawns (npc 0.11.0) is kept while it
//! is alive, even after its attempt ends, so a kill on it still counts. It is
//! forgotten at the end of the first tick in which it is gone (a `despawn`
//! named it by `@ref`, or a [Trigger::Kill] or [Trigger::NpcDeath] named its
//! index) and its attempt is not running; until then `@ref` still reads it.
//! A second `Kill` or `NpcDeath` on an NPC already dead does nothing. A
//! [Trigger::NpcHp] of 0 is not a death, so a host sends `NpcDeath` when an
//! NPC's health reaches 0, or the NPC stays kept unless a `despawn` names it
//! by `@ref`.
//! Spawn indices are never reused, so a later host event about a forgotten
//! spawn is ignored, and a trigger or condition no longer sees it.
//! A [Trigger::Kill] is also the NPC's death (npc 0.12.0): one event, which
//! `npc_death` triggers match too, crediting no one.
//! A `near` naming an NPC id centres on the last [Trigger::NpcMove] for
//! that id, and has none before one; quest spawns are named by `@ref`.
//! An NPC id of the pack is dead after a death (npc 0.13.0): a second one
//! does nothing until a [Trigger::NpcMove], or a [Trigger::NpcHp] above 0,
//! brings it back.
//! Positions and distances use widened arithmetic, so no coordinate overflows.
use crate::{
    CheckContext, Problem, Severity, Value,
    engine::{JsonScripts, Rng, Scripts, ppm},
};
use serde_json::{Value as J, json};
use std::collections::{BTreeMap as Map, BTreeSet as Set, VecDeque};
use std::rc::Rc;
mod actions;
mod arena;
pub use arena::{MAX_TICKS, run_quest_json};
mod conditions;
#[cfg(test)]
mod tests;
mod triggers;

type Point = (i64, i64);

/// The ball index of the arena's own ball `id` is `ARENA_BALL + id` (npc
/// 0.19.0): a host reports a ball no quest spawned so, in a
/// [`Trigger::BallCarry`], [`Trigger::BallDrop`] or [`Trigger::BallGoal`],
/// and `run_quest`'s `arena_ball` entries become it. Its carrier counts as a
/// spawned ball's does; no ball ref names it.
///
/// A ball report counts only for a spawned ball's index or an arena ball's
/// (ids 0–255). One naming a spawned flag's index (npc 0.21.0), an index no
/// spawn has made (npc 0.22.0) or `ARENA_BALL + 256` and up does nothing:
/// it fires no trigger and starts or ends no carry. A flag report counts
/// only for a spawned flag's index or an arena flag's ([`ARENA_FLAG`]); one
/// naming a spawned ball's index or an index no spawn has made does nothing
/// (npc 0.23.0).
pub const ARENA_BALL: usize = 1 << 30;

/// The flag index of the arena's own flag `id` is `ARENA_FLAG + id` (npc
/// 0.25.0): a host reports a flag no quest spawned so, in a
/// [`Trigger::FlagPickup`] or [`Trigger::FlagDrop`], and `run_quest`'s
/// `arena_flag` entries become it. It is always valid, whatever the quests
/// spawned. Its carrier counts as a spawned flag's does, and it fires a
/// flag trigger with no `flag`; no flag ref names it. Its indices follow
/// the arena balls', so an arena flag is never an arena ball of the same
/// id: a ball report naming one does nothing.
pub const ARENA_FLAG: usize = ARENA_BALL + 256;

// An index an [`IndexRanges`] can hold: whole numbers with a next and a
// previous one, where there is one.
trait RangeIndex: Copy + Ord {
    fn next(self) -> Option<Self>;
    fn prev(self) -> Option<Self>;
}
impl RangeIndex for usize {
    fn next(self) -> Option<Self> {
        self.checked_add(1)
    }
    fn prev(self) -> Option<Self> {
        self.checked_sub(1)
    }
}
impl RangeIndex for i64 {
    fn next(self) -> Option<Self> {
        self.checked_add(1)
    }
    fn prev(self) -> Option<Self> {
        self.checked_sub(1)
    }
}

// A set of indices kept as merged ranges (first → last, both in the set,
// none touching), so indices given one after another take one entry.
#[derive(Clone)]
struct IndexRanges<K = usize>(Map<K, K>);

impl<K> Default for IndexRanges<K> {
    fn default() -> Self {
        IndexRanges(Map::new())
    }
}

impl<K: RangeIndex> IndexRanges<K> {
    fn contains(&self, k: K) -> bool {
        self.0
            .range(..=k)
            .next_back()
            .is_some_and(|(_, &last)| last >= k)
    }
    fn insert(&mut self, k: K) {
        if self.contains(k) {
            return;
        }
        let mut first = k;
        let mut last = k;
        if let Some((&s, &e)) = self.0.range(..k).next_back()
            && e.next() == Some(k)
        {
            first = s;
        }
        if let Some(e) = k.next().and_then(|n| self.0.remove(&n)) {
            last = e;
        }
        self.0.insert(first, last);
    }
    /// Takes `k` out, splitting the range it is in; whether it was in.
    fn remove(&mut self, k: K) -> bool {
        let Some((&s, &e)) = self.0.range(..=k).next_back() else {
            return false;
        };
        if e < k {
            return false;
        }
        self.0.remove(&s);
        if let Some(before) = k.prev().filter(|&b| s <= b) {
            self.0.insert(s, before);
        }
        if let Some(after) = k.next().filter(|&a| a <= e) {
            self.0.insert(after, e);
        }
        true
    }
}

// The attempt an arena ball belongs to: none, so it is never freed.
const NO_ATTEMPT: usize = usize::MAX;
type Pid = i64;
fn n(v: &J) -> i64 {
    v.as_i64().unwrap_or_default()
}
fn s(v: &J) -> &str {
    v.as_str().unwrap_or_default()
}
fn yes(v: &J) -> bool {
    v == true
}
fn list(v: &J) -> &[J] {
    v.as_array().map_or(&[], Vec::as_slice)
}
fn fields(v: &J) -> impl Iterator<Item = (&String, &J)> {
    v.as_object().into_iter().flatten()
}
fn fixed(v: &J) -> i64 {
    ppm(&Value::from_json(v))
}
// Distances are compared in i128. A square that saturates is beyond any i64 radius.
fn close(a: Point, b: Point, r: i64) -> bool {
    let dx = i128::from(a.0) - i128::from(b.0);
    let dy = i128::from(a.1) - i128::from(b.1);
    let r = i128::from(r);
    dx.saturating_mul(dx).saturating_add(dy.saturating_mul(dy)) <= r * r
}

mod host;
pub use host::{Action, Npc, Spot, Trigger};

/// A tracker update, host request or ledger change.
#[derive(Debug)]
pub enum Event {
    /// Action with resolved fields and spawn indices.
    Action(Action, J),
    /// Stage entry.
    Stage(J),
    /// Progress including optional and hidden goals.
    Goal(J),
    /// Attempt lifecycle, world or player change.
    Change(J),
}
impl Event {
    /// Consume this event in the run_quest wire format.
    pub fn into_json(self) -> J {
        match self {
            Self::Action(_, v) | Self::Stage(v) | Self::Goal(v) | Self::Change(v) => v,
        }
    }
}

#[derive(Default)]
struct Progress {
    met: bool,
    count: i64,
    per: Map<Pid, i64>,
    edges: Set<i64>,
    gates: Map<Pid, usize>,
    held: i64,
    streaks: Map<Option<Pid>, (i64, i64)>,
}

impl Progress {
    // Repeated events within a tick count only once. A gap breaks the streak.
    fn sustained(&mut self, pid: Option<Pid>, tick: i64, seconds: i64) -> bool {
        let (last, count) = self.streaks.entry(pid).or_insert((-1, 0));
        if *last == tick {
            return false;
        }
        *count = if *last + 1 == tick { *count + 1 } else { 1 };
        *last = tick;
        if *count == seconds * 100 {
            *count = 0;
            true
        } else {
            false
        }
    }
}
#[derive(Default)]
struct Attempt {
    id: usize,
    q: Rc<J>,
    members: Vec<Pid>,
    leader: Option<Pid>,
    anchor: String,
    start: i64,
    since: i64,
    stage: usize,
    entries: usize,
    pending: Option<usize>,
    done: bool,
    // `@<ref>` names, an NPC's and a ball's or flag's in one map: the check
    // binds each name of a file once, whatever spawns it, so they never meet.
    refs: Map<String, usize>,
    stats: Map<Pid, [i64; 3]>,
    timers: Map<String, (i64, i64)>,
    progress: Vec<Progress>,
}
impl Attempt {
    // Keep the slot visible to nested start actions while the attempt is stepped.
    fn reservation(&self) -> Self {
        Self {
            q: self.q.clone(),
            members: self.members.clone(),
            ..Default::default()
        }
    }
    fn name(&self) -> &str {
        s(&self.q["id"])
    }
    fn area<'a>(&'a self, name: &'a str) -> &'a str {
        if name.starts_with('@') {
            &self.anchor
        } else {
            name
        }
    }
    fn leader(&self) -> Option<Pid> {
        self.leader
            .filter(|p| self.members.contains(p))
            .or_else(|| self.members.first().copied())
    }
}
struct Player {
    data: J,
    pos: Point,
    track: Vec<(i64, Point)>,
    present: bool,
    alive: bool,
    last: Map<String, i64>,
    day: Map<String, i64>,
    xp_day: Map<(String, usize), i64>,
}
/// An NPC the host reports by id (npc 0.12.0).
#[derive(Clone)]
struct Named {
    /// The position of its last `npc_move`, none before one.
    pos: Option<Point>,
    /// Its health, from full, apart from any quest spawn of that id.
    hp: i64,
    /// Dead after a death (npc 0.13.0): a second one does nothing until an
    /// `npc_move`, or an `npc_hp` above 0, brings it back.
    dead: bool,
    /// Its NPCs by the host's `instance` number (npc 0.20.0), once an entry
    /// gives one: from then on the id is read from them, not as one NPC.
    insts: Option<Instances>,
}

/// The NPCs of one id by the host's `instance` number (npc 0.20.0). Only
/// the living ones keep state; a dead one needs none, so the dead numbers
/// are kept as merged ranges, and a host that numbers every spawn afresh
/// leaves one range, not an entry per death.
#[derive(Clone, Default)]
struct Instances {
    /// The living ones: their position, once a move gave one, and health.
    living: Map<i64, (Option<Point>, i64)>,
    /// The dead numbers, as ranges.
    dead: IndexRanges<i64>,
}
impl Instances {
    /// The lowest health among the living ones, full with none.
    fn lowest(&self) -> i64 {
        self.living
            .values()
            .map(|&(_, hp)| hp)
            .min()
            .unwrap_or(crate::engine::PPM)
    }
    fn is_dead(&self, k: i64) -> bool {
        self.dead.contains(k)
    }
    /// Number `k` dies: it leaves the living, and joins the dead ranges.
    fn die(&mut self, k: i64) {
        self.living.remove(&k);
        self.dead.insert(k);
    }
    /// Number `k`, dead, is brought back: it leaves the dead ranges, and
    /// starts afresh.
    fn revive(&mut self, k: i64) {
        if self.dead.remove(k) {
            self.living.insert(k, (None, crate::engine::PPM));
        }
    }
}
impl Default for Named {
    fn default() -> Self {
        Named {
            pos: None,
            hp: crate::engine::PPM,
            dead: false,
            insts: None,
        }
    }
}

struct Spawn {
    id: String,
    pos: Point,
    hp: i64,
    /// The attempt that spawned it, if any.
    inst: Option<usize>,
    /// Despawned or dead (npc 0.11.0): forgotten at the end of a tick in which
    /// its attempt is not running.
    gone: bool,
    /// Dead: a second death does nothing (npc 0.11.0).
    dead: bool,
}
/// An arena with its own random streams, attempts, timers and player ledgers.
pub struct Engine {
    tick: i64,
    clock: i64,
    /// The arena's spectator frequency (npc 0.17.0): no one on it is a party mate.
    spec_freq: i64,
    pack: String,
    /// Pack path to pack id, for a merged pack ([`Engine::set_file_packs`]).
    file_packs: Map<String, String>,
    rng: Rng,
    scripts: Box<dyn Scripts>,
    quests: Map<String, Rc<J>>,
    players: Map<Pid, Player>,
    running: Vec<Attempt>,
    serial: usize,
    places: Map<String, (String, J)>,
    // The map's tile-form regions from the input, for names no pack place takes.
    regions: Map<String, crate::engine::Region>,
    areas: Set<String>,
    inside: Set<(Pid, String)>,
    // Quest spawns by index, kept while alive or while their attempt runs (npc 0.11.0);
    // `spawned` and `balls_made` count every index handed out, never reused.
    npcs: Map<usize, Spawn>,
    spawned: usize,
    // NPCs the host reports by id (npc 0.12.0), limited to the ids in
    // `known_npcs`.
    named_npcs: Map<String, Named>,
    known_npcs: Set<String>,
    // Live balls and flags by index: the attempt that spawned it, and its
    // carrier; and (npc 0.19.0) the arena's own balls a host reported, at
    // ARENA_BALL + id, with NO_ATTEMPT.
    balls: Map<usize, (usize, Option<Pid>)>,
    balls_made: usize,
    // The indices below `balls_made` that a spawn_flag made: a ball entry
    // naming one does nothing (npc 0.21.0), and a flag entry counts only for
    // one (npc 0.23.0). Kept as ranges, so it grows by a run of flags, not
    // by each flag.
    flags_made: IndexRanges,
    // Attempts that ended this tick, whose balls are freed when the tick ends.
    ended: Vec<usize>,
    schedule: Map<String, i64>,
    world: Map<String, Option<i64>>,
    until: Map<String, Vec<String>>,
    next: Vec<J>,
    loot: Map<String, J>,
    values: Map<String, J>,
    banners: Map<String, String>,
    log: Vec<Event>,
    queue: VecDeque<(String, Pid)>,
    queue_limit: usize,
    /// Warnings found when loading the pack.
    pub warnings: Vec<Problem>,
}
impl Engine {
    /// Replace the conformance script answers with host conditions.
    pub fn set_scripts(&mut self, scripts: Box<dyn Scripts>) {
        self.scripts = scripts
    }
    /// Queue up to this many excess quest starts in FIFO order. Zero (default) refuses them.
    pub fn set_queue_limit(&mut self, limit: usize) {
        self.queue_limit = limit
    }
    /// Drain events in execution order.
    pub fn take_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.log)
    }
    fn emit(&mut self, kind: &str, mut v: J) {
        v["ev"] = kind.into();
        v["tick"] = self.tick.into();
        self.log.push(match kind {
            "stage" => Event::Stage(v),
            "goal" => Event::Goal(v),
            "action" => Event::Action(Action::from_row(&v).expect("checked action"), v),
            _ => Event::Change(v),
        })
    }
    // Seconds since the Unix epoch; a hostile clock saturates.
    fn now(&self) -> i64 {
        self.clock.saturating_add(self.tick / 100)
    }
    fn day(&self) -> i64 {
        self.now().div_euclid(86400)
    }
    fn schedule(&mut self, id: &str, start: &J) {
        let dt = n(&start["every_s"])
            + self
                .rng
                .below(&format!("schedule:{id}"), 1 + n(&start["jitter_s"]));
        self.schedule.insert(id.into(), self.tick + 100 * dt);
    }
    fn start(&mut self, q: Rc<J>, pid: Option<Pid>) {
        let id = s(&q["id"]);
        let event = q["kind"] == "event";
        let start = &q["start"];
        let mut a = Attempt {
            q: q.clone(),
            id: self.serial,
            start: self.tick,
            since: self.tick,
            leader: pid,
            ..Default::default()
        };
        let mut active = self.running.iter().filter(|b| !b.done && b.name() == id);
        let why = if event {
            active.next().map(|_| "running")
        } else {
            let Some((m, p)) = pid
                .and_then(|m| self.players.get(&m).map(|p| (m, p)))
                .filter(|(_, p)| p.present)
            else {
                return;
            };
            if active.clone().any(|b| b.members.contains(&m)) {
                Some("active")
            } else if active.count() >= 2 {
                let waiting = (id.to_owned(), m);
                if self.queue.contains(&waiting) {
                    return;
                }
                if self.queue.len() < self.queue_limit {
                    self.queue.push_back(waiting);
                    return;
                }
                Some("limit")
            } else if (q["repeat"] == "never" && p.data["quests"][id] == "done")
                || (q["repeat"] == "daily" && p.day.get(id) == Some(&self.day()))
            {
                Some("repeat")
            } else if p
                .last
                .get(id)
                // a restored end may be anywhere (`set_run_state`): saturate
                .is_some_and(|t| self.tick < t.saturating_add(100 * n(&q["cooldown_s"])))
            {
                Some("cooldown")
            } else {
                None
            }
        };
        let mut row = json!({"quest":id,"pid":pid});
        if let Some(reason) = why {
            row["why"] = reason.into();
            self.emit("refused", row);
            return;
        }
        let picks = list(&start["pick_region"]);
        if !picks.is_empty() {
            a.anchor =
                s(&picks[self.rng.below(&format!("pick:{id}"), picks.len() as i64) as usize]).into()
        } else {
            a.anchor = s(&start["region"]).into()
        }
        if !self.condition(s(&q["requires"]), &a, pid) {
            row["why"] = "requires".into();
            self.emit("refused", row);
            return;
        }
        match s(&q["who"]) {
            "nearby" | "arena" => {
                a.members = self
                    .players
                    .iter()
                    .filter(|(_, p)| p.present && (q["who"] == "arena" || self.nearby(&a, p)))
                    .map(|(&m, _)| m)
                    .collect()
            }
            _ => {
                if let Some(m) = pid {
                    a.members.push(m);
                    // npc 0.17.0: a spectating starter takes part alone, so no
                    // spectator is picked (mates share the starter's frequency);
                    // the party is fixed here
                    let spectating = n(&self.players[&m].data["freq"]) == self.spec_freq;
                    if q["who"] == "party" && !spectating {
                        let p = &self.players[&m];
                        for (&k, x) in &self.players {
                            if a.members.len() >= n(&q["party_max"]) as usize {
                                break;
                            }
                            if k != m
                                && x.present
                                && x.alive
                                && n(&x.data["freq"]) == n(&p.data["freq"])
                                && close(p.pos, x.pos, n(&q["join_range"]))
                            {
                                a.members.push(k)
                            }
                        }
                    }
                }
            }
        }
        for f in self.until.remove(id).unwrap_or_default() {
            self.flag(&f, false, None)
        }
        for m in &a.members {
            self.players.get_mut(m).unwrap().data["quests"][id] = "active".into()
        }
        let mut row = json!({"quest":id,"inst":a.id,"pids":a.members});
        if !picks.is_empty() {
            row["region"] = a.anchor.clone().into()
        }
        self.serial += 1;
        self.emit("start", row);
        let index = self.running.len();
        self.running.push(a.reservation());
        self.enter(&mut a, 0);
        self.running[index] = a;
    }
    fn enter(&mut self, a: &mut Attempt, index: usize) {
        if a.entries >= 8 {
            a.pending = Some(index);
            return;
        }
        a.entries += 1;
        a.since = self.tick;
        a.stage = index;
        let q = a.q.clone();
        let st = &q["stage"][index];
        a.progress = (0..list(&st["rules"]).len() + list(&st["goals"]).len())
            .map(|_| Progress::default())
            .collect();
        a.timers.clear();
        self.emit("stage", json!({"inst":a.id,"stage":st["id"]}));
        self.actions(a, &st["on_enter"]);
    }
    fn goto(&mut self, a: &mut Attempt, id: &str) {
        if let Some(i) = list(&a.q["stage"]).iter().position(|st| st["id"] == id) {
            self.enter(a, i)
        } else {
            self.end(a, true, J::Null)
        }
    }
    fn end(&mut self, a: &mut Attempt, ok: bool, extra: J) {
        let mut row = json!({"inst":a.id,"quest":a.name(),"pids":a.members});
        for (k, v) in fields(&extra) {
            row[k] = v.clone()
        }
        self.emit(if ok { "complete" } else { "fail" }, row);
        a.done = true;
        if ok {
            self.actions(a, &a.q.clone()["rewards"]["on_complete"])
        }
        let day = self.day();
        for m in &a.members {
            let p = self.players.get_mut(m).unwrap();
            p.data["quests"][a.name()] = if ok { "done" } else { "failed" }.into();
            if ok {
                p.day.insert(a.name().into(), day);
            }
            p.last.insert(a.name().into(), self.tick);
        }
        self.ended.push(a.id);
    }
    // At the end of a tick: forget the balls of attempts that ended, and (npc
    // 0.11.0) the NPCs despawned or dead whose attempt is not running. A live
    // NPC is kept after its attempt ends, so a kill on it still counts.
    fn free(&mut self) {
        let ended = std::mem::take(&mut self.ended);
        if !ended.is_empty() {
            self.balls.retain(|_, (inst, _)| !ended.contains(inst));
        }
        let running: Set<usize> = self.running.iter().map(|a| a.id).collect();
        self.npcs
            .retain(|_, x| !x.gone || x.inst.is_some_and(|inst| running.contains(&inst)));
    }
}
