//! The world: NPCs, players and the per-tick update.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;

use super::host::*;
use super::num::*;
use super::region::{MAP_TILES, Region, TILE_PX};
use super::shots::{Circle, Fire, Hit, Pose, Shots, Targets, turn};
use crate::check::fields::{is_pack_id, tok_find};
use crate::check::{CheckContext, NpcPack, Pack, check_pack, parse_pack, standard_settings};
use crate::value::Value;

const DIFFICULTY: [(&str, i64, i64); 4] = [
    ("story", 600_000, 800_000),
    ("normal", 1_000_000, 1_000_000),
    ("hard", 1_400_000, 1_150_000),
    ("heroic", 2_000_000, 1_300_000),
];
const BARK_RANGE: i64 = 1024;
const NEAR_THREAT_RANGE: i64 = 1024;
const NEVER: i64 = -1_000_000_000;

type Pt = (i64, i64);

fn iv(v: &Value) -> i64 {
    match v {
        Value::Int(i) => *i,
        Value::Float(f) => *f as i64,
        Value::Bool(b) => *b as i64,
        _ => 0,
    }
}

/// The point `(x, y)` in map pixels, in milli-pixels, when it is on the map
/// (0–16383 on each axis); otherwise none. Every setting, spawn-parameter and
/// spawn `at` point passes through it, so positions stay small enough that
/// their products fit in `i64`.
fn on_map(x: i64, y: i64) -> Option<Pt> {
    ((0..=16_383).contains(&x) && (0..=16_383).contains(&y)).then(|| (x * 1000, y * 1000))
}

/// A point value `[x, y]`, two whole numbers in the map's pixels, in
/// milli-pixels; anything else is no point.
fn map_point(v: &Value) -> Option<Pt> {
    match v.as_list() {
        Some([Value::Int(x), Value::Int(y)]) => on_map(*x, *y),
        _ => None,
    }
}

/// A spawn parameter's point, `x,y` (npc 0.32.0): exactly two whole numbers,
/// each digits with an optional leading `-`, joined by one comma, with no
/// spaces, on the map. Any other value with a comma names no point.
fn param_point(s: &str) -> Option<Pt> {
    let whole = |p: &str| {
        let digits = p.strip_prefix('-').unwrap_or(p);
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        p.parse::<i64>().ok()
    };
    let (x, y) = s.split_once(',')?;
    on_map(whole(x)?, whole(y)?)
}

fn sv(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}

fn list(v: &Value) -> &[Value] {
    v.as_list().unwrap_or(&[])
}

fn dist2(ax: i64, ay: i64, bx: i64, by: i64) -> i64 {
    (ax - bx) * (ax - bx) + (ay - by) * (ay - by)
}

fn sq(x: i64) -> i64 {
    x * x
}

// ---------------------------------------------------------------- scripts

/// One projectile a `script:` pattern fires: a rotation, and an offset from the emitter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Shot {
    /// Rotation, 0–39; other values wrap.
    pub rot: i64,
    /// Offset from the emitter in pixels, clamped to ±[`MAX_SHOT_OFFSET`].
    pub dx: i64,
    /// Offset from the emitter in pixels, clamped to ±[`MAX_SHOT_OFFSET`].
    pub dy: i64,
}

/// What asked for a spawn: as the host's room refused it
/// ([`World::take_waiting`]), and as a place of the room is granted to it
/// ([`Room::grants`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpawnFrom {
    /// The host's [`World::spawn`].
    Host,
    /// A `run_npc` script's spawn entry.
    Script,
    /// Spawner `k` of the pack, in pack order.
    Spawner(usize),
    /// A `summon` step of NPC `npc`.
    Summon(usize),
    /// NPC `npc`'s encounter respawn, which waits and is tried again each
    /// tick until there is room.
    Respawn(usize),
    /// Module spawner `number` ([`World::spawner_add`], npc 0.31.0).
    ModuleSpawner(u64),
}

/// A spawn the host's room refused: see [`World::take_waiting`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Waiting {
    /// The NPC's id.
    pub id: String,
    /// Its prominence (0–4): the arena's `prominence.<id>` value, or its
    /// definition's.
    pub prominence: i64,
    /// What asked for it.
    pub from: SpawnFrom,
}

/// The room a host gives a world: see [`World::set_spawn_room`].
///
/// A spawn takes one of its own source's [`Room::grants`] first; otherwise
/// one of the [`Room::open`] places, if its prominence is at least
/// [`Room::min_prominence`]; otherwise it is refused.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Room {
    /// A place each for a spawn from these sources only; a source may be
    /// listed more than once, for as many places.
    pub grants: Vec<SpawnFrom>,
    /// Places for a spawn from any source.
    pub open: usize,
    /// The least prominence (0–4) of a spawn that may take an open place.
    pub min_prominence: i64,
}

impl Room {
    /// `open` places for any spawn, and no grants.
    pub fn open(open: usize) -> Room {
        Room {
            open,
            ..Room::default()
        }
    }

    /// Takes a place for a spawn of `prominence` from `from`; `false` if
    /// there is none.
    fn take(&mut self, from: SpawnFrom, prominence: i64) -> bool {
        if let Some(k) = self.grants.iter().position(|g| *g == from) {
            self.grants.remove(k);
            return true;
        }
        if self.open > 0 && prominence >= self.min_prominence {
            self.open -= 1;
            return true;
        }
        false
    }
}

/// Where a `kind = "script"` behaviour moves the NPC now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Waypoint {
    /// The point, in pixels (clamped to the map).
    pub to: (i64, i64),
    /// The speed, or `None` for the NPC's own.
    pub speed: Option<i64>,
}

/// Why a script call gave no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScriptError {
    /// The script raised an error.
    Failed(String),
    /// The script ran past its per-call budget and was stopped.
    Timeout,
}

/// Where a `script:` pattern puts its shots. It keeps only as many as the
/// emit budget allows this tick ([`ShotSink::room`]) but counts every shot
/// pushed, so the `emit` event's `dropped` is exact while a pattern that
/// makes too many shots costs no memory. A script should stop once
/// [`ShotSink::push`] returns false.
#[derive(Debug)]
pub struct ShotSink {
    kept: Vec<Shot>,
    room: usize,
    total: usize,
}

impl ShotSink {
    /// A sink that keeps up to `room` shots.
    pub fn new(room: usize) -> ShotSink {
        ShotSink {
            kept: Vec::new(),
            room,
            total: 0,
        }
    }

    /// Adds a shot; false once the budget is used up (later shots are
    /// counted as dropped).
    pub fn push(&mut self, shot: Shot) -> bool {
        self.total = self.total.saturating_add(1);
        if self.kept.len() < self.room {
            self.kept.push(Shot {
                rot: shot.rot,
                dx: shot.dx.clamp(-MAX_SHOT_OFFSET, MAX_SHOT_OFFSET),
                dy: shot.dy.clamp(-MAX_SHOT_OFFSET, MAX_SHOT_OFFSET),
            });
        }
        self.kept.len() < self.room
    }

    /// How many more shots the budget keeps.
    pub fn room(&self) -> usize {
        self.room - self.kept.len()
    }

    /// The shots kept.
    pub fn shots(&self) -> &[Shot] {
        &self.kept
    }

    /// Every shot pushed, kept or not.
    pub fn total(&self) -> usize {
        self.total
    }
}

/// The engine's calls into the zone's scripts: `script:` conditions and
/// patterns, and `kind = "script"` behaviours. The host supplies Lua; tests and
/// the conformance adapter supply fixed answers ([`JsonScripts`]).
///
/// The contract:
/// - **Determinism.** An answer may depend only on the arguments, the state
///   the host gave the scripts, and earlier calls. Logs are bit-identical only
///   if the scripts are.
/// - **When it is called.** A condition each time a skill, transition, phase
///   or dialogue option that names it is checked, possibly several times a
///   tick; a pattern once per firing; a behaviour once per tick while an NPC
///   is in that state. Within a tick the calls come in a fixed order.
/// - **Ranges.** A shot's `rot` wraps into 0–39 and its offsets are clamped
///   to ±[`MAX_SHOT_OFFSET`]; a waypoint is clamped to the map.
/// - **Budget.** Each call must return quickly. The engine cannot stop a call,
///   so the implementation enforces its own per-call budget (a Lua
///   instruction limit, say) and returns [`ScriptError::Timeout`] when it runs
///   out. A pattern stops pushing once [`ShotSink::push`] returns false.
/// - **Failure.** An error is logged as a `script_error` event (`npc`, or
///   null for a dialogue condition; `name`; `error`, `failed` or `timeout`).
///   The condition is false, the pattern fires nothing, and the behaviour
///   leaves the NPC where it is.
pub trait Scripts {
    /// A `script:<name>` condition.
    fn condition(&mut self, name: &str) -> Result<bool, ScriptError>;
    /// The projectiles of the `call`-th firing (from 0) of `script:<name>` by
    /// NPC `npc`, pushed into `out`.
    fn pattern(
        &mut self,
        name: &str,
        npc: usize,
        call: usize,
        out: &mut ShotSink,
    ) -> Result<(), ScriptError>;
    /// Where behaviour `name` moves NPC `npc`, `elapsed` ticks after it entered the state.
    fn behaviour(
        &mut self,
        name: &str,
        npc: usize,
        elapsed: i64,
    ) -> Result<Option<Waypoint>, ScriptError>;
}

/// Script answers given as the `scripts` object of a `run_npc` input: a
/// condition's value, a pattern's list of firings (each a list of shots), or a
/// behaviour's list of `{ tick, to, speed? }` waypoints. An answer
/// `{ "error": "failed" }` or `{ "error": "timeout" }` makes a call fail: as a
/// condition's answer, as one firing in a pattern's list, or as a waypoint
/// `{ tick, error }`, which fails each call while it is the last one whose
/// `tick` has come.
#[derive(Debug, Clone, Default)]
pub struct JsonScripts(pub BTreeMap<String, Value>);

/// The failure an answer stands for, if it is `{ "error": "failed" | "timeout" }`.
fn answer_failure(answer: &Value) -> Result<(), ScriptError> {
    match answer
        .as_dict()
        .map(|d| d.get("error").and_then(Value::as_str))
    {
        Some(Some("failed")) => Err(ScriptError::Failed("failed".into())),
        Some(Some("timeout")) => Err(ScriptError::Timeout),
        _ => Ok(()),
    }
}

impl Scripts for JsonScripts {
    fn condition(&mut self, name: &str) -> Result<bool, ScriptError> {
        let answer = self.0.get(name).unwrap_or(&Value::Null);
        answer_failure(answer)?;
        Ok(answer.truthy())
    }

    fn pattern(
        &mut self,
        name: &str,
        _npc: usize,
        call: usize,
        out: &mut ShotSink,
    ) -> Result<(), ScriptError> {
        let Some(Value::List(calls)) = self.0.get(name) else {
            return Ok(());
        };
        let firing = calls.get(call).unwrap_or(&Value::Null);
        answer_failure(firing)?;
        for s in list(firing) {
            out.push(Shot {
                rot: iv(s.get("rot")),
                dx: iv(s.get("dx")),
                dy: iv(s.get("dy")),
            });
        }
        Ok(())
    }

    fn behaviour(
        &mut self,
        name: &str,
        _npc: usize,
        elapsed: i64,
    ) -> Result<Option<Waypoint>, ScriptError> {
        let mut cur = None;
        for mv in list(self.0.get(name).unwrap_or(&Value::Null)) {
            if iv(mv.get("tick")) <= elapsed {
                cur = Some(mv);
            }
        }
        if let Some(mv) = cur {
            answer_failure(mv)?;
        }
        Ok(cur.map(|mv| Waypoint {
            to: (
                iv(&list(mv.get("to")).first().cloned().unwrap_or_default()),
                iv(&list(mv.get("to")).get(1).cloned().unwrap_or_default()),
            ),
            speed: mv.get("speed").as_int(),
        }))
    }
}

// ---------------------------------------------------------------- events

/// One entry of the event log: its tick, its kind (`spawn`, `hit`, `emit`, ...) and its fields.
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    /// The tick (10 ms each) it happened on.
    pub tick: i64,
    /// The kind of event, as the npc page names it.
    pub ev: &'static str,
    /// The event's fields, as the npc page lists them.
    pub fields: Vec<(&'static str, Value)>,
}

impl Event {
    /// The field `key`, or [`Value::Null`].
    pub fn get(&self, key: &str) -> &Value {
        self.fields
            .iter()
            .find(|(k, _)| *k == key)
            .map_or(&crate::value::NULL, |(_, v)| v)
    }

    /// The event as the conformance vectors write it.
    pub fn to_json(&self) -> serde_json::Value {
        let mut m = serde_json::Map::new();
        m.insert("tick".into(), self.tick.into());
        m.insert("ev".into(), self.ev.into());
        for (k, v) in &self.fields {
            m.insert((*k).into(), v.to_json());
        }
        serde_json::Value::Object(m)
    }
}

/// Converts an event field's value.
trait IntoV {
    fn v(self) -> Value;
}

impl IntoV for usize {
    fn v(self) -> Value {
        Value::Int(self as i64)
    }
}

impl IntoV for i64 {
    fn v(self) -> Value {
        Value::Int(self)
    }
}

impl IntoV for bool {
    fn v(self) -> Value {
        Value::Bool(self)
    }
}

impl IntoV for &str {
    fn v(self) -> Value {
        Value::Str(self.to_string())
    }
}

impl IntoV for String {
    fn v(self) -> Value {
        Value::Str(self)
    }
}

impl IntoV for Value {
    fn v(self) -> Value {
        self
    }
}

impl IntoV for Vec<Value> {
    fn v(self) -> Value {
        Value::List(self)
    }
}

macro_rules! fields {
    ($($k:ident = $v:expr),* $(,)?) => {
        vec![$((stringify!($k), IntoV::v($v))),*]
    };
}

/// Logs a script's failure.
fn script_error(w: &mut World, npc: Option<usize>, name: &str, e: ScriptError) {
    let error = match e {
        ScriptError::Failed(_) => "failed",
        ScriptError::Timeout => "timeout",
    };
    let npc = Value::from(npc.map(|i| i as i64));
    w.emit(
        "script_error",
        fields!(npc = npc, name = name, error = error),
    );
}

/// A `script:` condition; false if the script fails.
fn script_condition(w: &mut World, npc: Option<usize>, name: &str) -> bool {
    match w.scripts.condition(name) {
        Ok(b) => b,
        Err(e) => {
            script_error(w, npc, name, e);
            false
        }
    }
}

// ---------------------------------------------------------------- places

struct Places {
    /// The pack's places (places.toml): name → (kind, value).
    geo: BTreeMap<String, (String, Value)>,
    /// The map's regions. A place of the pack with the same name wins.
    regions: BTreeMap<String, Region>,
}

impl Places {
    /// The map region `name`, unless a place of the pack has that name.
    fn region(&self, name: &str) -> Option<&Region> {
        if self.geo.contains_key(name) {
            return None;
        }
        self.regions.get(name)
    }

    fn has(&self, name: &str) -> bool {
        self.geo.contains_key(name) || self.regions.contains_key(name)
    }

    fn point(&self, name: &str) -> Option<Pt> {
        if let Some(r) = self.region(name) {
            return Some(r.centre());
        }
        let (kind, v) = self.geo.get(name)?;
        Some(match kind.as_str() {
            "point" => (iv(&list(v)[0]), iv(&list(v)[1])),
            "circle" => (iv(v.get("x")), iv(v.get("y"))),
            "rect" | "region" => (
                iv(v.get("x")) + fdiv(iv(v.get("w")), 2),
                iv(v.get("y")) + fdiv(iv(v.get("h")), 2),
            ),
            "polygon" => {
                let ps = list(v);
                let n = ps.len().max(1) as i64;
                let sx: i64 = ps.iter().map(|p| iv(&list(p)[0])).sum();
                let sy: i64 = ps.iter().map(|p| iv(&list(p)[1])).sum();
                (fdiv(sx, n), fdiv(sy, n))
            }
            _ => return None,
        })
    }

    fn path(&self, name: &str) -> Option<Vec<Pt>> {
        let (kind, v) = self.geo.get(name)?;
        if kind != "path" {
            return None;
        }
        Some(
            list(v)
                .iter()
                .map(|p| (iv(&list(p)[0]), iv(&list(p)[1])))
                .collect(),
        )
    }

    fn kind(&self, name: &str) -> Option<&str> {
        if self.region(name).is_some() {
            return Some("region");
        }
        self.geo.get(name).map(|(k, _)| k.as_str())
    }

    fn bbox(&self, name: &str) -> (i64, i64, i64, i64) {
        if let Some(r) = self.region(name) {
            return r.bbox();
        }
        let Some((kind, v)) = self.geo.get(name) else {
            return (0, 0, 0, 0);
        };
        match kind.as_str() {
            "circle" => {
                let (x, y, r) = (iv(v.get("x")), iv(v.get("y")), iv(v.get("r")));
                (x - r, y - r, x + r, y + r)
            }
            "rect" | "region" => {
                let (x, y) = (iv(v.get("x")), iv(v.get("y")));
                (x, y, x + iv(v.get("w")) - 1, y + iv(v.get("h")) - 1)
            }
            _ => {
                let xs: Vec<i64> = list(v).iter().map(|p| iv(&list(p)[0])).collect();
                let ys: Vec<i64> = list(v).iter().map(|p| iv(&list(p)[1])).collect();
                let mn = |a: &[i64]| a.iter().copied().min().unwrap_or(0);
                let mx = |a: &[i64]| a.iter().copied().max().unwrap_or(0);
                (mn(&xs), mn(&ys), mx(&xs), mx(&ys))
            }
        }
    }

    fn inside(&self, name: &str, x: i64, y: i64) -> bool {
        if let Some(r) = self.region(name) {
            return r.contains(x, y);
        }
        let Some((kind, v)) = self.geo.get(name) else {
            return false;
        };
        match kind.as_str() {
            "circle" => sq(x - iv(v.get("x"))) + sq(y - iv(v.get("y"))) <= sq(iv(v.get("r"))),
            "rect" | "region" => {
                let (rx, ry) = (iv(v.get("x")), iv(v.get("y")));
                rx <= x && x < rx + iv(v.get("w")) && ry <= y && y < ry + iv(v.get("h"))
            }
            "polygon" => in_polygon(&polygon(v), x, y),
            _ => false,
        }
    }

    /// The map tiles of area `name`, as tile rectangles `(tx, ty, tw, th)`
    /// that do not overlap, sorted by row then column, inside the map. A
    /// region made of tiles gives its own; any other area, every tile whose
    /// centre pixel is [inside](Places::inside) it, one rectangle per run of
    /// such tiles in a row.
    fn tiles(&self, name: &str) -> Vec<(i64, i64, i64, i64)> {
        let last = MAP_TILES - 1;
        if let Some(rects) = self.region(name).and_then(Region::tile_rects) {
            return rects
                .iter()
                .filter_map(|&(tx, ty, tw, th)| {
                    let (x0, y0) = (tx.max(0), ty.max(0));
                    let (x1, y1) = ((tx + tw - 1).min(last), (ty + th - 1).min(last));
                    (x0 <= x1 && y0 <= y1).then_some((x0, y0, x1 - x0 + 1, y1 - y0 + 1))
                })
                .collect();
        }
        // a polygon's points once, not at each of up to a million tiles
        let points = match self.geo.get(name) {
            Some((kind, v)) if kind == "polygon" => Some(polygon(v)),
            _ => None,
        };
        let inside = |x, y| match &points {
            Some(ps) => in_polygon(ps, x, y),
            None => self.inside(name, x, y),
        };
        let (x0, y0, x1, y1) = self.bbox(name);
        let tile = |p: i64| p.div_euclid(TILE_PX).clamp(0, last);
        let (tx0, ty0, tx1, ty1) = (tile(x0), tile(y0), tile(x1), tile(y1));
        let mut out = Vec::new();
        for ty in ty0..=ty1 {
            let mut run: Option<i64> = None;
            for tx in tx0..=tx1 + 1 {
                let hit =
                    tx <= tx1 && inside(tx * TILE_PX + TILE_PX / 2, ty * TILE_PX + TILE_PX / 2);
                match (hit, run) {
                    (true, None) => run = Some(tx),
                    (false, Some(start)) => {
                        out.push((start, ty, tx - start, 1));
                        run = None;
                    }
                    _ => {}
                }
            }
        }
        out
    }

    fn random_point(&self, rng: &mut Rng, stream: &str, name: &str) -> Pt {
        let (x0, y0, x1, y1) = self.bbox(name);
        for _ in 0..64 {
            let x = x0 + rng.below(stream, x1 - x0 + 1);
            let y = y0 + rng.below(stream, y1 - y0 + 1);
            if self.inside(name, x, y) {
                return (x, y);
            }
        }
        self.point(name).unwrap_or((x0, y0))
    }
}

// ---------------------------------------------------------------- conditions

enum Cv {
    N(i64),
    B(bool),
    S(String),
}

/// Evaluates a condition that the checker accepted; `ctx` reads its names.
fn evaluate(text: &str, ctx: &mut dyn FnMut(&str, &str) -> Cv) -> bool {
    let toks = tok_find(text);
    let mut pos = 0;
    eval_expr(&toks, &mut pos, ctx)
}

fn peek<'a>(toks: &[&'a str], pos: usize) -> Option<&'a str> {
    toks.get(pos).copied()
}

fn eval_atom(toks: &[&str], pos: &mut usize, ctx: &mut dyn FnMut(&str, &str) -> Cv) -> bool {
    let t = toks.get(*pos).copied().unwrap_or("");
    *pos += 1;
    let (name, arg) = t.split_once(':').unwrap_or((t, ""));
    if let Some(op) = peek(toks, *pos).filter(|o| ["<", "<=", ">", ">=", "=", "!="].contains(o)) {
        *pos += 1;
        let rhs = toks.get(*pos).copied().unwrap_or("");
        *pos += 1;
        if name == "quest" {
            let lhs = match ctx(name, arg) {
                Cv::S(s) => s,
                _ => String::new(),
            };
            return match op {
                "=" => lhs == rhs,
                "!=" => lhs != rhs,
                _ => false,
            };
        }
        let raw = match ctx(name, arg) {
            Cv::N(n) => n,
            Cv::B(b) => b as i64,
            Cv::S(_) => 0,
        };
        let lhs = if name == "hp" {
            raw
        } else {
            raw.saturating_mul(PPM)
        };
        let b = num_text(rhs);
        return match op {
            "<" => lhs < b,
            "<=" => lhs <= b,
            ">" => lhs > b,
            ">=" => lhs >= b,
            "=" => lhs == b,
            _ => lhs != b,
        };
    }
    match ctx(name, arg) {
        Cv::N(n) => n != 0,
        Cv::B(b) => b,
        Cv::S(s) => !s.is_empty(),
    }
}

fn eval_factor(toks: &[&str], pos: &mut usize, ctx: &mut dyn FnMut(&str, &str) -> Cv) -> bool {
    match peek(toks, *pos) {
        Some("not") => {
            *pos += 1;
            !eval_factor(toks, pos, ctx)
        }
        Some("(") => {
            *pos += 1;
            let v = eval_expr(toks, pos, ctx);
            *pos += 1;
            v
        }
        _ => eval_atom(toks, pos, ctx),
    }
}

fn eval_term(toks: &[&str], pos: &mut usize, ctx: &mut dyn FnMut(&str, &str) -> Cv) -> bool {
    let mut v = eval_factor(toks, pos, ctx);
    while peek(toks, *pos) == Some("and") {
        *pos += 1;
        let f = eval_factor(toks, pos, ctx);
        v = f && v;
    }
    v
}

fn eval_expr(toks: &[&str], pos: &mut usize, ctx: &mut dyn FnMut(&str, &str) -> Cv) -> bool {
    let mut v = eval_term(toks, pos, ctx);
    while peek(toks, *pos) == Some("or") {
        *pos += 1;
        let t = eval_term(toks, pos, ctx);
        v = t || v;
    }
    v
}

fn hp_event(text: &str) -> Option<(String, i64)> {
    let parts: Vec<&str> = text.split_whitespace().collect();
    if parts.len() == 3 && parts[0] == "hp" {
        return Some((parts[1].to_string(), num_text(parts[2])));
    }
    None
}

fn crossed(prev: i64, now: i64, full: i64, op: &str, frac: i64) -> bool {
    let (a, b) = (prev as i128 * PPM as i128, now as i128 * PPM as i128);
    let lim = frac as i128 * full as i128;
    let f = |v: i128| match op {
        "<" => v < lim,
        "<=" => v <= lim,
        ">" => v > lim,
        _ => v >= lim,
    };
    f(b) && !f(a)
}

// ---------------------------------------------------------------- players and NPCs

/// A player of the scripted arena.
#[derive(Debug, Clone)]
pub struct Player {
    /// The player's id.
    pub pid: i64,
    /// The name dialogue shows for `$player`.
    pub name: String,
    /// Level, for XP and conditions.
    pub level: i64,
    /// Ship, 1–8, or 9, the spectator ship, while spectating (npc 0.35.0).
    pub ship: i64,
    /// Frequency (team); NPCs ignore players on their own.
    pub freq: i64,
    flags: BTreeSet<String>,
    items: BTreeMap<String, i64>,
    standing: BTreeMap<String, i64>,
    titles: BTreeSet<String>,
    quests: BTreeMap<String, String>,
    track: Vec<(i64, i64, i64)>,
    /// Alive (not dead and waiting to respawn). A spectator keeps this as it
    /// was; see [`Player::in_world`].
    pub alive: bool,
    /// In the arena.
    pub present: bool,
}

/// The spectator ship: a player on it is in spectator mode (npc 0.27.0 for
/// the quest engine, 0.35.0 for this one).
pub(crate) const SPECTATOR_SHIP: i64 = 9;

impl Player {
    /// Alive and not spectating: npc 0.35.0 treats a spectator as a dead
    /// player until they change to a ship, so no NPC targets them, and a hit
    /// or a dialogue open from them does nothing.
    pub fn in_world(&self) -> bool {
        self.alive && self.ship != SPECTATOR_SHIP
    }

    fn from_json(d: &Value) -> Player {
        let pid = iv(d.get("pid"));
        let strs = |k: &str| {
            list(d.get(k))
                .iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect()
        };
        let ints = |k: &str| {
            d.get(k).as_dict().map_or_else(BTreeMap::new, |m| {
                m.iter().map(|(a, b)| (a.clone(), iv(b))).collect()
            })
        };
        let mut track: Vec<(i64, i64, i64)> = list(d.get("track"))
            .iter()
            .map(|k| {
                let on_map = |v: &Value| iv(v).clamp(0, MAP_PX - 1);
                (iv(k.get("tick")), on_map(k.get("x")), on_map(k.get("y")))
            })
            .collect();
        if track.is_empty() {
            track.push((0, 0, 0));
        }
        track.sort_by_key(|k| k.0);
        Player {
            pid,
            name: d
                .get("name")
                .as_str()
                .map_or_else(|| format!("pilot{pid}"), String::from),
            level: if d.has("level") {
                iv(d.get("level"))
            } else {
                1
            },
            ship: if d.has("ship") { iv(d.get("ship")) } else { 1 },
            freq: iv(d.get("freq")),
            flags: strs("flags"),
            items: ints("items"),
            standing: ints("standing"),
            titles: strs("titles"),
            quests: d.get("quests").as_dict().map_or_else(BTreeMap::new, |m| {
                m.iter()
                    .map(|(a, b)| (a.clone(), sv(b).to_string()))
                    .collect()
            }),
            track,
            alive: true,
            // a player starts present (npc 0.10.0: `present` is not read)
            present: true,
        }
    }

    /// The player's position in pixels at tick `t`, along its keyframes.
    pub fn pos(&self, t: i64) -> Pt {
        let tr = &self.track;
        if t <= tr[0].0 {
            return (tr[0].1, tr[0].2);
        }
        for w in tr.windows(2) {
            let (a, b) = (w[0], w[1]);
            if a.0 <= t && t <= b.0 {
                let span = b.0 - a.0;
                if span == 0 {
                    return (b.1, b.2);
                }
                return (
                    a.1 + fdiv((b.1 - a.1) * (t - a.0), span),
                    a.2 + fdiv((b.2 - a.2) * (t - a.0), span),
                );
            }
        }
        let l = tr[tr.len() - 1];
        (l.1, l.2)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Who {
    Me,
    Charge,
    P(i64),
}

#[derive(Debug, Clone)]
struct Item {
    ms: i64,
    step: Rc<Value>,
    volley: i64,
}

#[derive(Debug, Clone)]
struct Run {
    start: i64,
    items: Vec<Item>,
    next: usize,
    end: i64,
    skill: Option<String>,
    /// The fixed aim of an untargeted volley that is waiting for the nose.
    held: Option<usize>,
    /// A host `use_skill`'s `pid` (npc 0.30.0): while the run's steps run,
    /// every selector but `self` and `charge` gives this player alone.
    pid: Option<i64>,
}

/// A hit reaction under way (npc 0.16.0).
#[derive(Debug, Clone)]
struct React {
    kind: &'static str,
    i: i64,
    from: Pt,
    k: usize,
    jink: bool,
}

/// A move the behaviour asks for in one tick.
#[derive(Debug, Clone, Copy)]
enum Req {
    /// To a point; brake to stop there, or pass through it.
    Point(i64, i64, bool),
    /// Along a direction.
    Dir(i64, i64),
}

/// How many updates a hit reaction lasts (one second).
const REACTION_TICKS: i64 = 100;

#[derive(Debug, Clone)]
struct Move {
    s: Value,
    fixed: Option<Pt>,
    /// A host path ([`World::set_path`]): the point it flies to next. Its
    /// own, so a pack's path moves keep the NPC's `move_path_i` as it was.
    host_k: Option<usize>,
    /// The host `use_skill`'s `pid` of the run whose `move` step this is
    /// (npc 0.30.0), the target while it resolves.
    pid: Option<i64>,
}

/// An attitude the host gave ([`World::set_attitude`]), until tick `until`.
#[derive(Debug, Clone)]
struct AttitudeOverride {
    to: AttitudeTo,
    attitude: Attitude,
    until: Option<i64>,
}

#[derive(Debug, Clone)]
struct PartState {
    hp: Option<i64>,
    active: bool,
    destroyed: bool,
}

#[derive(Debug, Clone, Default)]
struct Patrol {
    i: i64,
    dir: i64,
    wait_until: Option<i64>,
    done: bool,
}

#[derive(Debug, Clone)]
struct Opt {
    text: String,
    enabled: bool,
    reason: String,
}

#[derive(Debug, Clone)]
struct Npc {
    index: usize,
    id: String,
    d: Rc<Value>,
    params: BTreeMap<String, Value>,
    group: Option<String>,
    home: Pt,
    x: i64,
    y: i64,
    facing: usize,
    alive: bool,
    born: i64,
    /// Counts its spawns, resets and respawns: players' shots replayed from
    /// an earlier life must not hit it.
    life: u64,
    base_hp: i64,
    diff_hp: i64,
    diff_rate: i64,
    scale_n: i64,
    hp_max: i64,
    hp: i64,
    state: String,
    state_tick: i64,
    threat: Vec<(i64, i64)>,
    damage: BTreeMap<i64, i64>,
    target: Option<i64>,
    target_switch: i64,
    run: Option<Run>,
    bg_runs: Vec<(String, Run)>,
    cooldown: BTreeMap<String, i64>,
    gap_until: i64,
    phase: usize,
    phase_start: i64,
    seq: Option<Run>,
    shield_until: Option<i64>,
    parts: BTreeMap<String, PartState>,
    enrage: Option<&'static str>,
    engaged: bool,
    engage_tick: Option<i64>,
    engaged_set: BTreeSet<i64>,
    events_next: Vec<String>,
    last_bark: i64,
    bark_last: BTreeMap<usize, i64>,
    near: BTreeMap<i64, i64>,
    mv: Option<Move>,
    last_telegraph: Option<Pt>,
    patrol: Patrol,
    wander_goal: Option<Pt>,
    wander_wait: Option<i64>,
    orbit_k: Option<usize>,
    cycle_i: usize,
    wipe_since: Option<i64>,
    encounter: Option<&'static str>,
    hp_prev: i64,
    respawn_at: Option<i64>,
    /// Its respawn was refused for room, and was logged.
    respawn_refused: bool,
    dash_done: bool,
    state_move: Option<Move>,
    /// The host's attitudes ([`World::set_attitude`]), oldest first; a reset
    /// or respawn clears them.
    attitudes: Vec<AttitudeOverride>,
    // kept across resets
    dialog: BTreeMap<i64, Option<usize>>,
    dialog_opts: BTreeMap<i64, Vec<Opt>>,
    move_path_i: usize,
    // npc 0.16.0: flight
    heading: i64,
    vx: i64,
    vy: i64,
    turn_cap: i64,
    accel: i64,
    top: i64,
    react: Option<React>,
    hit_from: Option<Pt>,
    tell_face: Option<usize>,
    aim_goal: Option<usize>,
    want_face: Option<usize>,
    want_spin: i64,
    moved: bool,
    // npc 0.29.0, 0.30.0: host calls, cleared by a reset
    /// A host's `set_encounter_open`, in place of `late_join` until the
    /// encounter resets or is defeated.
    late_open: Option<bool>,
    /// A host's `use_skill` waiting for the main slot: its skill and `pid`.
    forced: Option<(String, Option<i64>)>,
    /// A host's `move_to`: its point, and whether it has arrived.
    host_move: Option<(Pt, bool)>,
    /// The running run's host `pid`, while its steps (or its move step) run.
    run_pid: Option<i64>,
    /// The tick the main slot was last freed: a host `use_skill` starts on a
    /// later tick.
    freed_at: i64,
}

fn threat_get(n: &Npc, pid: i64) -> Option<i64> {
    n.threat.iter().find(|(p, _)| *p == pid).map(|(_, v)| *v)
}

fn threat_set(n: &mut Npc, pid: i64, v: i64) {
    match n.threat.iter_mut().find(|(p, _)| *p == pid) {
        Some(e) => e.1 = v,
        None => n.threat.push((pid, v)),
    }
}

fn threat_remove(n: &mut Npc, pid: i64) {
    n.threat.retain(|(p, _)| *p != pid);
}

/// The NPCs by spawn index. An index is never reused: removing a dead NPC
/// (see `reap`) takes it out, and the next spawn takes the next index. The
/// NPCs held are kept in index order, so a lookup is a direct hit while no
/// NPC before it has been removed, and a binary search after.
#[derive(Default)]
struct Npcs {
    held: Vec<Npc>,
    next: usize,
}

impl Npcs {
    /// Where index `i` is in `held`.
    fn pos(&self, i: usize) -> Option<usize> {
        let first = self.held.first()?.index;
        let k = i.checked_sub(first)?;
        if self.held.get(k).is_some_and(|n| n.index == i) {
            return Some(k);
        }
        self.held.binary_search_by_key(&i, |n| n.index).ok()
    }

    fn get(&self, i: usize) -> Option<&Npc> {
        self.pos(i).map(|k| &self.held[k])
    }

    fn get_mut(&mut self, i: usize) -> Option<&mut Npc> {
        self.pos(i).map(|k| &mut self.held[k])
    }

    /// The index the next spawn takes.
    fn next_index(&self) -> usize {
        self.next
    }

    fn push(&mut self, n: Npc) {
        self.held.push(n);
        self.next += 1;
    }

    fn pop(&mut self) {
        self.held.pop();
        self.next -= 1;
    }

    fn remove(&mut self, i: usize) {
        if let Some(k) = self.pos(i) {
            self.held.remove(k);
        }
    }

    fn iter(&self) -> impl Iterator<Item = &Npc> {
        self.held.iter()
    }

    /// The indexes held, in spawn order.
    fn indexes(&self) -> Vec<usize> {
        self.held.iter().map(|n| n.index).collect()
    }
}

impl std::ops::Index<usize> for Npcs {
    type Output = Npc;
    fn index(&self, i: usize) -> &Npc {
        self.get(i).expect("an NPC index the world holds")
    }
}

impl std::ops::IndexMut<usize> for Npcs {
    fn index_mut(&mut self, i: usize) -> &mut Npc {
        self.get_mut(i).expect("an NPC index the world holds")
    }
}

impl<'a> IntoIterator for &'a mut Npcs {
    type Item = &'a mut Npc;
    type IntoIter = std::slice::IterMut<'a, Npc>;
    fn into_iter(self) -> Self::IntoIter {
        self.held.iter_mut()
    }
}

#[derive(Debug, Clone)]
struct Spawner {
    i: usize,
    d: Value,
    alive: Vec<usize>,
    started: bool,
    short_since: Option<i64>,
    /// Its last spawn was refused for the limit, and was logged.
    refused: bool,
    /// A module spawner's number (npc 0.31.0); `None` for the pack's own.
    module: Option<u64>,
}

// ---------------------------------------------------------------- the world

/// NPCs of a checked pack, stepped against an arena.
pub struct World {
    pack: Rc<RefCell<Pack>>,
    places: Places,
    rng: Rng,
    pack_id: String,
    /// Pack path to pack id, for a merged pack ([`WorldOptions::file_packs`]).
    file_packs: BTreeMap<String, String>,
    max_npcs: i64,
    emits_npc: i64,
    emits_arena: i64,
    emit_second: i64,
    emit_counts: HashMap<Option<usize>, i64>,
    script_calls: HashMap<(usize, String), usize>,
    values: BTreeMap<String, Value>,
    world_flags: BTreeSet<String>,
    scripts: Box<dyn Scripts>,
    players: Vec<Player>,
    npcs: Npcs,
    events: Vec<Event>,
    /// The current tick.
    pub t: i64,
    signals_next: Vec<(Option<usize>, String)>,
    spawns: Vec<Value>,
    script: Vec<Value>,
    sample: i64,
    ships: BTreeMap<i64, ShipFlight>,
    spawners: Vec<Spawner>,
    inputs: Vec<HostInput>,
    dropped_events: u64,
    max_events: usize,
    dropped_inputs: u64,
    max_inputs: usize,
    reap: bool,
    /// The NPCs it may still add, as the host last set it; `None` for no
    /// bound beyond its limit.
    room: Option<Room>,
    waiting: Vec<Waiting>,
    /// Weapon events for the next step, in call order.
    fires: Vec<Fire>,
    shots: Shots,
}

impl World {
    /// A world of the NPCs of `pack`, checked against `cx`, with no players
    /// yet. Fails with the checker's report if the pack has an error.
    ///
    /// If `cx` names no regions or values, the checker is given those of
    /// `opts`, so spawners and settings are checked against the same arena
    /// the world runs in.
    pub fn new(pack: &NpcPack, cx: &CheckContext, opts: WorldOptions) -> Result<World, WorldError> {
        if !is_pack_id(&opts.pack_id) || !opts.file_packs.values().all(|p| is_pack_id(p)) {
            return Err(WorldError::BadPackId);
        }
        let mut cx = cx.clone();
        if cx.regions.is_none() && !opts.regions.is_empty() {
            cx.regions = Some(opts.regions.keys().cloned().collect());
        }
        if cx.values.is_empty() {
            cx.values = opts.values.clone().into_iter().collect();
        }
        let (report, pack) = check_pack(pack, &cx);
        if !report.valid {
            return Err(WorldError::InvalidPack(Box::new(report)));
        }
        let spawners = list(&pack.borrow().spawner_data)
            .iter()
            .enumerate()
            .map(|(i, d)| Spawner {
                i,
                d: d.clone(),
                alive: Vec::new(),
                started: false,
                short_since: None,
                refused: false,
                module: None,
            })
            .collect();
        let z = opts.zone;
        let geo = pack.borrow().place_geo.clone();
        Ok(World {
            places: Places {
                geo,
                regions: opts.regions,
            },
            rng: Rng::new(opts.seed),
            pack_id: opts.pack_id,
            file_packs: opts.file_packs,
            max_npcs: z.max_per_arena.min(64).min(z.max_per_zone.min(256)),
            emits_npc: z.emits_per_npc,
            emits_arena: z.emits_per_arena,
            emit_second: -1,
            emit_counts: HashMap::new(),
            script_calls: HashMap::new(),
            values: opts
                .values
                .into_iter()
                .map(|(k, v)| (k.to_lowercase(), v))
                .collect(),
            world_flags: opts.world_flags,
            scripts: opts
                .scripts
                .unwrap_or_else(|| Box::new(JsonScripts::default())),
            players: Vec::new(),
            npcs: Npcs::default(),
            events: Vec::new(),
            t: 0,
            signals_next: Vec::new(),
            spawns: Vec::new(),
            script: Vec::new(),
            sample: opts.sample_every,
            ships: opts.ships,
            spawners,
            pack,
            inputs: Vec::new(),
            dropped_events: 0,
            max_events: opts.max_events,
            dropped_inputs: 0,
            max_inputs: opts.max_inputs,
            reap: opts.reap,
            room: None,
            waiting: Vec::new(),
            fires: Vec::new(),
            shots: Shots::new(),
        })
    }

    /// A world from a `run_npc` input (the pack's files and settings, the
    /// arena's players, spawns and scripted events): [`World::new`] with the
    /// input's options, its players added with their tracks, and its spawns
    /// and `script` entries run on their ticks. Fails if the input is not in
    /// the forms npc 0.9.0 gives (`ticks` included, which it requires), if the
    /// pack has an error, or if a region no pack place hides is in neither
    /// form. Dead NPCs are kept, as `run_npc` reports every NPC at the end.
    pub fn from_json(inp: &serde_json::Value) -> Result<World, String> {
        crate::run_input::check(inp, false)?;
        let files = inp
            .get("files")
            .and_then(|f| f.as_object())
            .into_iter()
            .flatten()
            .filter_map(|(k, v)| v.as_str().map(|t| (k.clone(), t.to_string())));
        let seed = match inp.get("seed") {
            None | Some(serde_json::Value::Null) => 0,
            Some(s) => s
                .as_u64()
                .ok_or("seed must be an integer from 0 to 2^64 - 1")?,
        };
        let get = |k: &str| inp.get(k).map(Value::from_json).unwrap_or_default();
        let pack_id = match inp.get("pack_id") {
            None => "example.pack".to_string(),
            Some(p) => p
                .as_str()
                .filter(|p| is_pack_id(p))
                .ok_or("pack_id must be a pack id")?
                .to_string(),
        };
        let zone = get("zone");
        let zget = |k: &str, d: i64| if zone.has(k) { iv(zone.get(k)) } else { d };
        // A region hidden by a pack place of the same name is not read (npc
        // 0.9.0): a malformed one is refused only once the places are known.
        let mut regions = BTreeMap::new();
        let mut malformed = Vec::new();
        if let Some(r) = get("regions").as_dict() {
            for (name, v) in r {
                match Region::from_value(v) {
                    Ok(region) => {
                        regions.insert(name.clone(), region);
                    }
                    Err(e) => malformed.push((name.clone(), e)),
                }
            }
        }
        let opts = WorldOptions {
            seed,
            pack_id,
            // npc 0.41.0: checked by run_input as pack path to pack id
            file_packs: inp
                .get("file_packs")
                .and_then(|f| f.as_object())
                .into_iter()
                .flatten()
                .filter_map(|(k, v)| v.as_str().map(|p| (k.clone(), p.to_string())))
                .collect(),
            zone: ZoneLimits {
                max_per_arena: zget("MaxPerArena", 24),
                max_per_zone: zget("MaxPerZone", 64),
                emits_per_npc: zget("EmitsPerNpc", 60),
                emits_per_arena: zget("EmitsPerArena", 160),
            },
            values: get("values").as_dict().cloned().unwrap_or_default(),
            world_flags: list(&get("world"))
                .iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect(),
            regions,
            scripts: Some(Box::new(JsonScripts(
                get("scripts").as_dict().cloned().unwrap_or_default(),
            ))),
            sample_every: iv(&get("sample_every")),
            reap: false,
            max_events: MAX_EVENTS,
            max_inputs: MAX_INPUTS,
            ships: get("ship_settings")
                .as_dict()
                .map(|m| {
                    m.iter()
                        .filter_map(|(k, row)| {
                            let d = ShipFlight::default();
                            let g =
                                |key: &str, v: i64| if row.has(key) { iv(row.get(key)) } else { v };
                            Some((
                                k.parse::<i64>().ok()?,
                                ShipFlight {
                                    initial_rotation: g("InitialRotation", d.initial_rotation),
                                    maximum_rotation: g("MaximumRotation", d.maximum_rotation),
                                    initial_thrust: g("InitialThrust", d.initial_thrust),
                                    maximum_thrust: g("MaximumThrust", d.maximum_thrust),
                                    initial_speed: g("InitialSpeed", d.initial_speed),
                                    maximum_speed: g("MaximumSpeed", d.maximum_speed),
                                },
                            ))
                        })
                        .collect()
                })
                .unwrap_or_default(),
        };
        let mut w = match World::new(&parse_pack(files), &CheckContext::from_json(inp), opts) {
            Ok(w) => w,
            Err(WorldError::InvalidPack(_)) => return Err("invalid pack".into()),
            Err(e) => return Err(e.to_string()),
        };
        if let Some((name, e)) = malformed
            .into_iter()
            .find(|(name, _)| !w.places.geo.contains_key(name))
        {
            return Err(format!("region {name}: {e}"));
        }
        // npc 0.10.0: a spawn names an NPC of the pack
        if list(&get("spawns"))
            .iter()
            .any(|s| !w.pack.borrow().npc_data.contains_key(sv(s.get("npc"))))
        {
            return Err("a spawn names an NPC the pack does not have".into());
        }
        let mut spawns: Vec<(usize, Value)> =
            list(&get("spawns")).iter().cloned().enumerate().collect();
        spawns.sort_by_key(|(i, s)| (iv(s.get("tick")), *i));
        let mut script: Vec<(usize, Value)> =
            list(&get("script")).iter().cloned().enumerate().collect();
        script.sort_by_key(|(i, s)| (iv(s.get("tick")), *i));
        w.spawns = spawns.into_iter().map(|(_, s)| s).collect();
        w.script = script.into_iter().map(|(_, s)| s).collect();
        w.players = list(&get("players"))
            .iter()
            .map(Player::from_json)
            .collect();
        Ok(w)
    }

    /// Replaces the script answers (by default those of the input's `scripts`).
    pub fn set_scripts(&mut self, scripts: Box<dyn Scripts>) {
        self.scripts = scripts;
    }

    /// The event log so far.
    pub fn events(&self) -> &[Event] {
        &self.events
    }

    /// Takes the events logged so far. A host must call this regularly (after
    /// each [`World::step`], say): the log holds at most
    /// [`WorldOptions::max_events`], and
    /// events past that are counted in [`World::dropped_events`] and lost.
    pub fn take_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }

    /// How many events were lost because the log was full.
    pub fn dropped_events(&self) -> u64 {
        self.dropped_events
    }

    /// Adds player `pid`, or updates them, with their state on this tick.
    /// Applied at the start of the next [`World::step`], in call order with
    /// the other host calls; until then nothing changes. Positions are clamped
    /// to the map.
    ///
    /// The player's position replaces any keyframe track. A change of `alive`
    /// or `present` takes effect exactly as the `death`, `respawn`, `leave` and
    /// `enter` script entries do: a death or leave clears every NPC's threat
    /// on the player. A `ship` of 9, the spectator ship, puts them in spectator
    /// mode, as a `ship_change` to 9 does (npc 0.35.0): until a ship of 1–8,
    /// the engine treats them as dead, whatever `alive` says.
    pub fn set_player(&mut self, pid: i64, state: PlayerState) {
        self.queue(HostInput::Player(pid, state));
    }

    /// Sets the flags, items, standings, titles and quests that dialogue
    /// conditions read for a player that [`World::set_player`] added (applied
    /// at the next step, after the calls before it). Dialogue actions change
    /// the world's copy and log an `action` event for the host to mirror.
    pub fn set_player_data(&mut self, pid: i64, data: PlayerData) {
        self.queue(HostInput::Data(pid, data));
    }

    /// Removes player `pid`, as a leave that is final: every NPC's threat on
    /// them is cleared and their open dialogues are closed (at the next step).
    pub fn remove_player(&mut self, pid: i64) {
        self.queue(HostInput::Remove(pid));
    }

    /// A resolved hit on NPC `npc` by player `pid`: on `part` (or the body),
    /// with `weapon` (bullet, bomb, shrapnel, burst or thor) for `damage`.
    /// Applied at the next step, as a `hit` script entry. `damage` above
    /// [`MAX_HIT_DAMAGE`] is clamped to it; a hit with negative damage is
    /// refused (nothing happens), so it can never raise health, threat or a
    /// player's share of the rewards. To restore health, use [`World::heal`].
    pub fn hit(&mut self, npc: usize, pid: i64, part: Option<&str>, weapon: &str, damage: i64) {
        self.queue(HostInput::Hit {
            npc,
            pid,
            part: part.map(String::from),
            weapon: weapon.to_string(),
            damage,
        });
    }

    /// Restores up to `amount` of NPC `npc`'s health (at the next step),
    /// never above its maximum, and logs a `heal` event with the amount
    /// gained, as a skill's `heal` step does. It adds no threat and counts
    /// toward no player's rewards. `amount` is clamped to
    /// 0–[`MAX_HIT_DAMAGE`].
    pub fn heal(&mut self, npc: usize, amount: i64) {
        self.queue(HostInput::Heal(npc, amount));
    }

    /// How many host calls were dropped because the queue was full.
    pub fn dropped_inputs(&self) -> u64 {
        self.dropped_inputs
    }

    /// Queues a host call for the next step, unless the queue is full.
    fn queue(&mut self, inp: HostInput) {
        if self.inputs.len() + self.fires.len() >= self.max_inputs {
            self.dropped_inputs += 1;
        } else {
            self.inputs.push(inp);
        }
    }

    /// A weapon player `f.pid` fired: at the next step it becomes a
    /// projectile, stepped with the world against the arena's map
    /// ([`World::set_arena`]) and the NPCs' hit circles. The first circle it
    /// touches is hit as by [`World::hit`]: an active part's before the
    /// body's, with the weapon's damage from the arena settings. A bomb, mine
    /// or thor explodes there, or on a wall. Every circle of each NPC within
    /// its blast is considered and the nearest counts: the NPC is hit once,
    /// on that circle. The distance is the one to the circle's centre less
    /// the circle's radius beyond the `Ship:Radius` of the NPC's
    /// `stats.ship` (at least 0), as if a ship-sized target sat just inside
    /// the circle's edge; a circle no larger than that ship is measured from
    /// its centre, as oss-sim measures ships. NPCs on the player's freq are
    /// passed through. A shot fired up to [`MAX_LAG_TICKS`] before the step
    /// is replayed against where the NPCs were then, as long as they have
    /// not died, respawned or been reset since. Each hit applies as it is
    /// made, so a part an earlier hit destroyed is passed through. Steps are expected on
    /// consecutive ticks: after a gap, projectiles replay at most
    /// [`MAX_LAG_TICKS`] ticks.
    ///
    /// Weapon events apply after the step's other host calls, so a player
    /// added by [`World::set_player`] in the same step may fire; one the world
    /// does not know, or who is dead or not present, is ignored. They count toward
    /// [`WorldOptions::max_inputs`] with the other calls. At most
    /// [`MAX_PROJECTILES`] stay in flight: a new one drops the oldest.
    ///
    /// [`MAX_LAG_TICKS`]: super::MAX_LAG_TICKS
    /// [`MAX_PROJECTILES`]: super::MAX_PROJECTILES
    pub fn fire(&mut self, f: Fire) {
        if self.inputs.len() + self.fires.len() >= self.max_inputs {
            self.dropped_inputs += 1;
        } else {
            self.fires.push(f);
        }
    }

    /// The arena's map and settings for players' shots: walls stop or bounce
    /// them, and the settings give their life and damage. By default an
    /// empty map and [`ArenaSettings::default`]. Projectiles already in
    /// flight keep flying, in the new arena. NPCs' flight is not changed:
    /// they keep the ship settings they read from [`WorldOptions::ships`]
    /// when they spawned (see [`ShipFlight::from_arena`]).
    ///
    /// [`ArenaSettings::default`]: oss_sim::ArenaSettings::default
    pub fn set_arena(&mut self, map: oss_sim::TileMap, settings: oss_sim::ArenaSettings) {
        self.shots.set_arena(map, settings);
    }

    /// How far a player's projectile may travel, in pixels, before it is
    /// dropped (at least 1). By default [`TRACK_PX`], the map's width.
    ///
    /// [`TRACK_PX`]: super::TRACK_PX
    pub fn set_track_px(&mut self, px: i64) {
        self.shots.set_track_px(px);
    }

    /// How many players' projectiles are in flight.
    pub fn live_shots(&self) -> usize {
        self.shots.live()
    }

    /// Kills NPC `npc` (at the next step) through the path of a killing hit:
    /// a `death` event with `killer` `by` (or null), an encounter's defeat and
    /// respawn timer, and, with [`KillMode::Rewards`], XP and loot for the
    /// players who damaged it.
    pub fn kill(&mut self, npc: usize, by: Option<i64>, mode: KillMode) {
        self.queue(HostInput::Kill(npc, by, mode));
    }

    /// Returns NPC `npc` to its spawn state at home (at the next step). An
    /// encounter resets as it does when its players wipe, logging `encounter`
    /// `resetting` and `idle`; any other NPC logs a `reset` event.
    pub fn reset(&mut self, npc: usize) {
        self.queue(HostInput::Reset(npc));
    }

    /// Sends signal `name` to NPC `npc`, or to every NPC (at the next step,
    /// read on the step after, as a `signal` script entry).
    pub fn signal(&mut self, npc: Option<usize>, name: &str) {
        self.queue(HostInput::Signal(npc, name.to_string()));
    }

    /// Starts NPC `npc`'s encounter if it is idle (at the next step).
    pub fn engage(&mut self, npc: usize) {
        self.queue(HostInput::Engage(npc));
    }

    /// Player `pid` opens NPC `npc`'s dialogue (at the next step).
    pub fn open_dialog(&mut self, npc: usize, pid: i64) {
        self.queue(HostInput::Open(npc, pid));
    }

    /// Player `pid` picks `option` of dialogue node `node` (at the next step).
    pub fn pick(&mut self, npc: usize, pid: i64, node: i64, option: i64) {
        self.queue(HostInput::Pick(npc, pid, node, option));
    }

    /// Player `pid` closes NPC `npc`'s dialogue, if it is at `node` (or any
    /// node), at the next step.
    pub fn close_dialog(&mut self, npc: usize, pid: i64, node: Option<i64>) {
        self.queue(HostInput::Close(npc, pid, node));
    }

    /// Puts living NPC `npc` in state `state` of its file (at the next step),
    /// as an `on` transition does: a `state` event with `why` `host`, and the
    /// state's movement from its start. The state it is in already is no
    /// change and no event. A quest's `npc_state` action.
    /// Refused, changing nothing, if no living NPC has that index or its
    /// file has no such state.
    pub fn set_state(&mut self, npc: usize, state: &str) -> Result<(), NpcCallError> {
        let n = self
            .npcs
            .get(npc)
            .filter(|n| n.alive)
            .ok_or(NpcCallError::UnknownNpc)?;
        if !list(n.d.get("behaviour").get("states"))
            .iter()
            .any(|s| sv(s.get("id")) == state)
        {
            return Err(NpcCallError::UnknownState);
        }
        self.queue(HostInput::State(npc, state.to_string()));
        Ok(())
    }

    /// Sends living NPC `npc` along path place `path` (at the next step): it
    /// flies to each point in turn, once, at its state's speed, in place of
    /// its state's movement, and then moves as its state says again. A
    /// skill's move, entering a phase, a later `set_path`, and a reset or
    /// respawn end it; while it lasts it takes the place of a phase's ongoing
    /// `move` too. A quest's `npc_path` action. Refused, changing nothing, if no
    /// living NPC has that index or no path place has that name.
    pub fn set_path(&mut self, npc: usize, path: &str) -> Result<(), NpcCallError> {
        if !self.npcs.get(npc).is_some_and(|n| n.alive) {
            return Err(NpcCallError::UnknownNpc);
        }
        if self.places.kind(path) != Some("path") {
            return Err(NpcCallError::UnknownPath);
        }
        self.queue(HostInput::Path(npc, path.to_string()));
        Ok(())
    }

    /// Gives NPCs an attitude toward players (at the next step), in place of
    /// their file's `attitude` for those players: `of` an NPC or every NPC
    /// of a faction living then, `to` one player, a team or everyone, for
    /// `ticks` ticks or until a reset or respawn. For each player the latest
    /// attitude given that applies to them counts. An NPC turned friendly
    /// toward a player forgets its threat on them, though a social pull or
    /// an encounter's engage can add them again. A quest's `npc_attitude`
    /// action. Refused, changing nothing, if `of` names no living NPC by
    /// index, or `ticks` is below 1.
    pub fn set_attitude(
        &mut self,
        of: AttitudeOf,
        attitude: Attitude,
        to: AttitudeTo,
        ticks: Option<i64>,
    ) -> Result<(), NpcCallError> {
        if let AttitudeOf::Npc(i) = of
            && !self.npcs.get(i).is_some_and(|n| n.alive)
        {
            return Err(NpcCallError::UnknownNpc);
        }
        if ticks.is_some_and(|t| t < 1) {
            return Err(NpcCallError::BadDuration);
        }
        self.queue(HostInput::Attitude(of, attitude, to, ticks));
        Ok(())
    }

    /// NPC `i`'s attitude toward player `pid`: the latest the host gave that
    /// applies to them and has not run out, else its file's.
    fn attitude_for(&self, i: usize, pid: i64) -> Attitude {
        let n = &self.npcs[i];
        let freq = self.player(pid).map(|p| p.freq);
        n.attitudes
            .iter()
            .rev()
            .find(|a| {
                a.until.is_none_or(|u| self.t < u)
                    && match a.to {
                        AttitudeTo::Everyone => true,
                        AttitudeTo::Player(p) => p == pid,
                        AttitudeTo::Team(f) => freq == Some(f),
                    }
            })
            .map_or_else(
                || Attitude::from_name(sv(n.d.get("attitude"))).unwrap_or(Attitude::Hostile),
                |a| a.attitude,
            )
    }

    /// Whether NPC `i` is of `faction`: its file's faction, bare when `i` is
    /// the world's own pack's, or `<pack_id>/<faction>` for any pack.
    fn of_faction(&self, i: usize, faction: &str) -> bool {
        let own = sv(self.npcs[i].d.get("faction"));
        if own.is_empty() {
            return false;
        }
        let pack = self.npc_pack(i);
        faction == format!("{pack}/{own}") || faction == self.flag_key(&pack, own)
    }

    /// The players.
    pub fn players(&self) -> &[Player] {
        &self.players
    }

    /// Runs tick `t`: the scripted entries and spawns due then, the spawners,
    /// respawns, and each living NPC in spawn order.
    pub fn step(&mut self, t: i64) {
        self.t = t;
        tick(self);
    }

    /// Spawns NPC `id` at a point in pixels; its index, or `None` if it is
    /// disabled, unknown, over the arena's limit or refused by the room
    /// ([`World::set_room`]). A spawn the room refused is also listed by
    /// [`World::take_waiting`] as from [`SpawnFrom::Host`]; nothing retries
    /// it, so the host spawns it again when it has room.
    pub fn spawn(
        &mut self,
        id: &str,
        at: (i64, i64),
        params: BTreeMap<String, Value>,
    ) -> Option<usize> {
        self.spawn_full(
            id,
            (at.0 * 1000, at.1 * 1000),
            params,
            None,
            None,
            SpawnFrom::Host,
        )
    }

    /// [`World::spawn`] with a spawn group and host calls (npc 0.31.0,
    /// 0.32.0).
    ///
    /// The NPC joins spawn group `group` (`None`: none), as a `run_npc`
    /// spawn's `group` does: a `who = "leader"` in its behaviour names the
    /// group's first living NPC. Social aggro still comes from the NPC
    /// file's `[behaviour.social]` `group`, not from this.
    ///
    /// `calls` take effect right after the NPC is made, in order, before its
    /// first update, each checked and refused as [`World::call`] is, but at
    /// once, not at the next step. Players are not: [`World::set_player`] is
    /// applied at the next step, so a `UseSkill` at a player added since the
    /// last step is refused as `unknown`. A spawn not made drops the calls,
    /// unreported. A call out of range is refused before the spawn, as
    /// [`NpcCallError::BadValue`], and nothing is spawned.
    pub fn spawn_with(
        &mut self,
        id: &str,
        at: (i64, i64),
        params: BTreeMap<String, Value>,
        group: Option<String>,
        calls: &[HostCall],
    ) -> Result<Option<usize>, NpcCallError> {
        if !calls.iter().all(HostCall::in_range) {
            return Err(NpcCallError::BadValue);
        }
        let m = self.spawn_full(
            id,
            (at.0 * 1000, at.1 * 1000),
            params,
            group,
            None,
            SpawnFrom::Host,
        );
        if let Some(m) = m {
            for c in calls {
                host_call(self, m, &c.entry());
            }
        }
        Ok(m)
    }

    /// Makes a host call on NPC `npc` (npc 0.29.0, 0.30.0), at the start of
    /// the next step, after the calls made before it. A call the spec
    /// refuses (an NPC not alive as `dead`, then `unknown` or `busy`, as
    /// [`HostCall`] says) changes nothing and is reported then as a
    /// `call_refused` event (`do`, `npc`, `why`); an index no NPC has had is
    /// ignored. A value out of range is refused at once, as
    /// [`NpcCallError::BadValue`].
    pub fn call(&mut self, npc: usize, call: HostCall) -> Result<(), NpcCallError> {
        if !call.in_range() {
            return Err(NpcCallError::BadValue);
        }
        self.queue(HostInput::Call(npc, call.entry()));
        Ok(())
    }

    /// Rolls the pack's loot table `table` for player `pid` now, with the
    /// whole share (npc 0.37.0), as a death rolls one for a contributor:
    /// `LootTable`, `LootScale` and the table's `generous` variant apply, and
    /// it draws from the stream `loot:host`. Unlike [`World::call`] it does
    /// not wait for a step: its `loot` events (with `table` in place of
    /// `npc`) are emitted now and given back, none with `LootTable` `off`. The
    /// player need not be alive or in the arena. A table the pack does not
    /// have is [`NpcCallError::UnknownTable`], also reported as a
    /// `call_refused` event (`do`, `table`, `why` `unknown`).
    pub fn roll_loot(&mut self, table: &str, pid: i64) -> Result<Vec<Event>, NpcCallError> {
        roll_loot(self, table, pid)
    }

    /// Starts module spawner `sp` (npc 0.31.0) at the start of the next step.
    /// Refused then, as a `call_refused` event (`do`, `number`, `why`): an
    /// NPC id not in the pack, a region that is not an area, or a parameter
    /// left unfilled as `unknown`; a number already running as `busy`; a
    /// 33rd module spawner as `limit`. Module spawners run after the pack's,
    /// in the order added. A value out of range is refused at once.
    pub fn spawner_add(&mut self, sp: &ModuleSpawner) -> Result<(), NpcCallError> {
        let entry = sp.entry().ok_or(NpcCallError::BadValue)?;
        self.queue(HostInput::Spawner(entry));
        Ok(())
    }

    /// Stops module spawner `number` (npc 0.31.0) at the start of the next
    /// step: it spawns no more, and its NPCs stay. A number not running is
    /// refused then, as a `call_refused` event (`why` `unknown`).
    pub fn spawner_stop(&mut self, number: u64) -> Result<(), NpcCallError> {
        if number > crate::run_input::MAX_SPAWNER_NUMBER {
            return Err(NpcCallError::BadValue);
        }
        let mut d = BTreeMap::new();
        d.insert("do".to_string(), Value::from("spawner_stop"));
        d.insert("number".to_string(), Value::Int(number as i64));
        self.queue(HostInput::Spawner(Value::Dict(d)));
        Ok(())
    }

    /// Bounds the NPCs this world may add, by spawn or respawn, until the
    /// next call: at most `room` more (`None`: no bound beyond its limit,
    /// the default). A spawn past it is refused as one past the limit is
    /// (`spawn_refused`, `why = "limit"`, logged once per spawner, and once
    /// per waiting respawn), and is reported by [`World::take_waiting`]. A
    /// spawn refused for the world's own limit (`ZoneLimits`) is not
    /// reported there: only the room's refusals are. A host's
    /// [`World::spawn`] refused this way returns `None`, as one past the
    /// limit does, and is listed there as from [`SpawnFrom::Host`].
    ///
    /// A host applying a limit across several worlds sets each one's room
    /// before its step. `set_room(Some(n))` is
    /// [`World::set_spawn_room`] with [`Room::open`]`(n)`; to aim places at
    /// particular spawns, or keep them for prominent NPCs, use that.
    pub fn set_room(&mut self, room: Option<usize>) {
        self.room = room.map(Room::open);
    }

    /// Bounds the NPCs this world may add until the next call, as
    /// [`World::set_room`] does, with places aimed at particular sources
    /// and an open pool for prominent NPCs only ([`Room`]). Within a step
    /// the engine spawns for its spawners, then its waiting respawns, then
    /// its NPCs' summons (from skills, phase changes and parts'
    /// `on_destroy`); a grant keeps a place for its source whatever
    /// comes first. Places not taken stay until the next call. `None`: no
    /// bound beyond its limit, the default.
    pub fn set_spawn_room(&mut self, room: Option<Room>) {
        self.room = room;
    }

    /// The spawns the room refused since the last call, once each per source
    /// and NPC id, in the order first refused. A spawner short of NPCs, and a
    /// waiting respawn, try again at their next chance; one refused again
    /// before this call is not listed twice, so the list is bounded by the
    /// pack's spawners, the module spawners running (at most 32), NPCs and
    /// ids however long the host waits to call.
    /// A refused [`World::spawn`] is listed as from [`SpawnFrom::Host`], after
    /// that call has returned `None`; it is not tried again. A waiting
    /// respawn of an NPC that is despawned or dropped before this call is
    /// not listed, nor a spawn of a module spawner stopped before it.
    pub fn take_waiting(&mut self) -> Vec<Waiting> {
        std::mem::take(&mut self.waiting)
    }

    /// Takes a place of the room for NPC `nid` from `from`; `false` if
    /// there is none.
    fn use_room(&mut self, nid: &str, from: SpawnFrom) -> bool {
        if self.room.is_none() {
            return true;
        }
        let prominence = self.prominence_of(nid);
        match &mut self.room {
            Some(r) => r.take(from, prominence),
            None => true,
        }
    }

    /// NPC `nid`'s prominence: the arena's `prominence.<id>` value, or its
    /// definition's, or 0.
    fn prominence_of(&self, nid: &str) -> i64 {
        let d = self
            .pack
            .borrow()
            .npc_data
            .get(nid)
            .map(|d| iv(d.get("prominence")));
        self.npc_prominence(nid).or(d).unwrap_or(0)
    }

    fn wait(&mut self, nid: &str, from: SpawnFrom) {
        let prominence = self.prominence_of(nid);
        if let Some(w) = self
            .waiting
            .iter_mut()
            .find(|w| w.from == from && w.id == nid)
        {
            // its prominence may have changed meanwhile
            w.prominence = prominence;
            return;
        }
        self.waiting.push(Waiting {
            id: nid.to_string(),
            prominence,
            from,
        });
    }

    /// The map tiles of an area field of NPC `npc`, as tile rectangles
    /// `(tx, ty, tw, th)` (a tile is [`TILE_PX`] pixels square) that do not
    /// overlap, sorted by row then column, within the map's
    /// [`MAP_TILES`] × [`MAP_TILES`]: for example each area of an
    /// `encounter` event's `lock`, for the host to brick.
    ///
    /// `area` is resolved as the engine resolves the NPC's own area fields:
    /// a setting reference to the setting's value, a spawn parameter to the
    /// NPC's, then the name of a circle, rect or polygon place of the pack
    /// or of a map region (a place of the pack wins over a region of the
    /// same name). A region made of tiles gives its own tiles; any other
    /// area, every tile whose centre pixel is inside it, by the same test
    /// the engine uses for a player inside an area, one rectangle per run
    /// of such tiles in a row.
    ///
    /// `None` when the world holds no NPC `npc` (one that was removed
    /// included) or `area` is not an area. An area that covers no tile's
    /// centre (one narrower than a tile can) gives no rectangles.
    pub fn area_tiles(&self, npc: usize, area: &Value) -> Option<Vec<(i64, i64, i64, i64)>> {
        self.npcs.get(npc)?;
        let name = self.resolve_area(npc, area)?;
        Some(self.places.tiles(&name))
    }

    /// Removes NPC `npc` without a death: no rewards, no respawn. A respawn
    /// of it waiting for room is dropped, and [`World::take_waiting`] no
    /// longer lists it.
    pub fn despawn(&mut self, npc: usize) {
        if let Some(n) = self.npcs.get_mut(npc) {
            n.alive = false;
            n.respawn_at = None;
            self.unwait(npc);
        }
    }

    /// Drops NPC `npc`'s waiting respawn, which will not come now.
    fn unwait(&mut self, npc: usize) {
        self.waiting.retain(|w| w.from != SpawnFrom::Respawn(npc));
    }

    /// The state of each NPC the world holds, as `run_npc` reports it at the
    /// end. A world made by [`World::new`] drops NPCs that died with no
    /// respawn at the end of their tick, so it lists only those.
    pub fn summary(&self) -> serde_json::Value {
        self.npcs
            .iter()
            .map(|n| {
                serde_json::json!({
                    "npc": n.index, "id": n.id, "alive": n.alive, "x": fdiv(n.x, 1000), "y": fdiv(n.y, 1000),
                    "hp": n.hp, "hp_max": n.hp_max, "state": n.state, "phase": n.phase, "target": n.target,
                })
            })
            .collect()
    }

    /// NPC `npc`'s motion after the last step (npc 0.16.0): its position, its
    /// velocity for that tick and its facing, read straight from the engine at
    /// any step, with no `pos` sample needed. `None` if the world holds no NPC
    /// with that index.
    pub fn motion(&self, npc: usize) -> Option<NpcMotion> {
        self.npcs
            .iter()
            .find(|n| n.index == npc)
            .map(|n| NpcMotion {
                x: n.x,
                y: n.y,
                vx: n.vx,
                vy: n.vy,
                rot: n.facing,
                alive: n.alive,
            })
    }

    fn player(&self, pid: i64) -> Option<&Player> {
        self.players.iter().find(|p| p.pid == pid)
    }

    fn player_mut(&mut self, pid: i64) -> Option<&mut Player> {
        self.players.iter_mut().find(|p| p.pid == pid)
    }

    fn live(&self, pid: i64) -> bool {
        self.player(pid).is_some_and(|p| p.in_world() && p.present)
    }

    // ---- settings

    fn std(&self, key: &str) -> Value {
        let all = standard_settings();
        let Some(def) = all.iter().find(|s| s["key"] == key) else {
            return Value::Null;
        };
        let default = Value::from_json(&def["default"]);
        let Some(v) = self
            .values
            .get(&key.to_lowercase())
            .filter(|v| !v.is_null())
        else {
            return default;
        };
        match def["type"].as_str() {
            Some("choice") => {
                let ok = def["choices"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|c| Value::from_json(c) == *v);
                if ok { v.clone() } else { default }
            }
            Some("bool") => {
                if matches!(v, Value::Bool(_)) {
                    v.clone()
                } else {
                    default
                }
            }
            _ => {
                let (lo, hi) = (
                    def["min"].as_f64().unwrap_or(f64::MIN),
                    def["max"].as_f64().unwrap_or(f64::MAX),
                );
                match v.num() {
                    Some(x) if lo <= x && x <= hi => v.clone(),
                    _ => default,
                }
            }
        }
    }

    fn std_str(&self, key: &str) -> String {
        sv(&self.std(key)).to_string()
    }

    fn std_on(&self, key: &str) -> bool {
        self.std(key).truthy()
    }

    fn npc_enabled(&self, nid: &str) -> bool {
        match self.values.get(&format!("enabled.{nid}").to_lowercase()) {
            Some(Value::Bool(b)) => *b,
            _ => true,
        }
    }

    fn npc_prominence(&self, nid: &str) -> Option<i64> {
        match self.values.get(&format!("prominence.{nid}").to_lowercase()) {
            Some(Value::Int(v)) if (0..=4).contains(v) => Some(*v),
            _ => None,
        }
    }

    /// How many of `count` projectiles NPC `i` may fire now.
    /// How many projectiles NPC `i` may still fire this second.
    fn budget_left(&mut self, i: usize) -> i64 {
        self.roll_budget();
        let mine = *self.emit_counts.get(&Some(i)).unwrap_or(&0);
        let arena = *self.emit_counts.get(&None).unwrap_or(&0);
        0.max((self.emits_npc - mine).min(self.emits_arena - arena))
    }

    fn roll_budget(&mut self) {
        let sec = fdiv(self.t, 100);
        if sec != self.emit_second {
            self.emit_second = sec;
            self.emit_counts.clear();
        }
    }

    fn budget(&mut self, i: usize, count: i64) -> i64 {
        self.roll_budget();
        let mine = *self.emit_counts.get(&Some(i)).unwrap_or(&0);
        let arena = *self.emit_counts.get(&None).unwrap_or(&0);
        let ok = 0.max(
            count
                .min(self.emits_npc - mine)
                .min(self.emits_arena - arena),
        );
        self.emit_counts.insert(Some(i), mine + ok);
        self.emit_counts.insert(None, arena + ok);
        ok
    }

    fn emit(&mut self, ev: &'static str, fields: Vec<(&'static str, Value)>) {
        if self.events.len() >= self.max_events {
            self.dropped_events += 1;
            return;
        }
        self.events.push(Event {
            tick: self.t,
            ev,
            fields,
        });
    }

    // ---- resolving places for one NPC

    fn param(&self, i: usize, v: &str) -> Option<String> {
        self.npcs[i]
            .params
            .get(&v[1..])
            .and_then(|x| x.as_str().map(String::from))
    }

    fn setting_value(&self, v: &Value) -> Value {
        self.values
            .get(&sv(v.get("setting")).to_lowercase())
            .cloned()
            .unwrap_or_default()
    }

    fn resolve_point(&self, i: usize, v: &Value, words: &[&str]) -> Option<Pt> {
        match v {
            Value::Null => None,
            Value::List(_) => map_point(v),
            Value::Dict(_) => match self.setting_value(v) {
                p @ Value::List(_) => map_point(&p),
                Value::Str(s) if self.places.has(&s) => {
                    self.places.point(&s).map(|(x, y)| (x * 1000, y * 1000))
                }
                _ => None,
            },
            Value::Str(s) => {
                let n = &self.npcs[i];
                if words.contains(&s.as_str()) {
                    return match s.as_str() {
                        "target" => self.target_pos(i),
                        "telegraph" => n.last_telegraph,
                        "home" => Some(n.home),
                        _ => self.group_point(i),
                    };
                }
                let mut name = s.clone();
                if s.starts_with('$') {
                    name = self.param(i, s)?;
                    if name.contains(',') {
                        return param_point(&name);
                    }
                }
                if self.places.has(&name) {
                    return self.places.point(&name).map(|(x, y)| (x * 1000, y * 1000));
                }
                None
            }
            _ => None,
        }
    }

    fn resolve_path(&self, i: usize, v: &Value) -> Option<Vec<Pt>> {
        let mut v = v.clone();
        if v.is_null() {
            return None;
        }
        if v.as_dict().is_some() {
            v = self.setting_value(&v);
        }
        if let Value::Str(s) = &v
            && s.starts_with('$')
        {
            v = self.param(i, s).map_or(Value::Null, Value::Str);
        }
        match &v {
            // a value that isn't a list of map points is no path
            Value::List(l) => l.iter().map(map_point).collect(),
            Value::Str(s) if self.places.kind(s) == Some("path") => self
                .places
                .path(s)
                .map(|p| p.into_iter().map(|(x, y)| (x * 1000, y * 1000)).collect()),
            _ => None,
        }
    }

    fn resolve_area(&self, i: usize, v: &Value) -> Option<String> {
        let mut v = v.clone();
        if v.is_null() {
            return None;
        }
        if v.as_dict().is_some() {
            v = self.setting_value(&v);
        }
        if let Value::Str(s) = &v
            && s.starts_with('$')
        {
            v = self.param(i, s).map_or(Value::Null, Value::Str);
        }
        match &v {
            Value::Str(s)
                if matches!(
                    self.places.kind(s),
                    Some("circle" | "rect" | "polygon" | "region")
                ) =>
            {
                Some(s.clone())
            }
            _ => None,
        }
    }

    // ---- spawning

    fn spawn_full(
        &mut self,
        nid: &str,
        at: Pt,
        params: BTreeMap<String, Value>,
        group: Option<String>,
        by: Option<usize>,
        from: SpawnFrom,
    ) -> Option<usize> {
        let spawner = match from {
            SpawnFrom::Spawner(k) => Some(k),
            SpawnFrom::ModuleSpawner(m) => self.spawners.iter().position(|s| s.module == Some(m)),
            _ => None,
        };
        let d = Rc::new(self.pack.borrow().npc_data.get(nid)?.clone());
        if !self.npc_enabled(nid) {
            return None;
        }
        let full = self.npcs.iter().filter(|m| m.alive).count() as i64 >= self.max_npcs;
        let no_room = !full && !self.use_room(nid, from);
        if no_room {
            self.wait(nid, from);
        }
        if full || no_room {
            // a spawner logs a refusal once, until one of its spawns succeeds
            let logged =
                spawner.is_some_and(|k| std::mem::replace(&mut self.spawners[k].refused, true));
            if !logged {
                self.emit("spawn_refused", fields!(id = nid, why = "limit"));
            }
            return None;
        }
        if let Some(k) = spawner {
            self.spawners[k].refused = false;
        }
        let index = self.npcs.next_index();
        let mut n = Npc {
            index,
            id: nid.to_string(),
            d: d.clone(),
            params,
            group,
            home: at,
            x: at.0,
            y: at.1,
            facing: 20,
            alive: true,
            born: self.t,
            life: 0,
            base_hp: 0,
            diff_hp: 0,
            diff_rate: 0,
            scale_n: 1,
            hp_max: 1,
            hp: 1,
            state: String::new(),
            state_tick: 0,
            threat: Vec::new(),
            damage: BTreeMap::new(),
            target: None,
            target_switch: NEVER,
            run: None,
            bg_runs: Vec::new(),
            cooldown: BTreeMap::new(),
            gap_until: 0,
            phase: 0,
            phase_start: 0,
            seq: None,
            shield_until: None,
            parts: BTreeMap::new(),
            enrage: None,
            engaged: false,
            engage_tick: None,
            engaged_set: BTreeSet::new(),
            events_next: Vec::new(),
            last_bark: NEVER,
            bark_last: BTreeMap::new(),
            near: BTreeMap::new(),
            mv: None,
            last_telegraph: None,
            patrol: Patrol::default(),
            wander_goal: None,
            wander_wait: None,
            orbit_k: None,
            cycle_i: 0,
            wipe_since: None,
            encounter: None,
            hp_prev: 0,
            respawn_at: None,
            respawn_refused: false,
            dash_done: false,
            state_move: None,
            dialog: BTreeMap::new(),
            dialog_opts: BTreeMap::new(),
            heading: 180_000,
            vx: 0,
            vy: 0,
            turn_cap: 0,
            accel: 0,
            top: 0,
            react: None,
            hit_from: None,
            tell_face: None,
            aim_goal: None,
            want_face: None,
            want_spin: 0,
            moved: false,
            late_open: None,
            forced: None,
            host_move: None,
            run_pid: None,
            freed_at: -1,
            move_path_i: 0,
            attitudes: Vec::new(),
        };
        // home needs the NPC's parameters, so resolve it with the NPC in place
        self.npcs.push(n.clone());
        let enc = d.get("encounter");
        let home = if !enc.is_null() && !enc.get("home").is_null() {
            self.resolve_point(index, enc.get("home"), &[])
        } else {
            None
        };
        self.npcs.pop();
        n.home = home.unwrap_or(at);
        (n.x, n.y) = if !enc.is_null() && home.is_some() {
            n.home
        } else {
            at
        };
        self.npcs.push(n);
        self.reset_npc(index);
        let prom = self.npc_prominence(nid);
        let _prominence = prom.unwrap_or(iv(d.get("prominence")));
        let n = &self.npcs[index];
        let mut f = fields!(
            npc = index,
            id = nid,
            x = fdiv(n.x, 1000),
            y = fdiv(n.y, 1000),
            hp = n.hp
        );
        if let Some(b) = by {
            f.push(("by", b.v()));
        }
        self.emit("spawn", f);
        script_behaviour(self, index);
        if !enc.is_null() {
            self.npcs[index].encounter = Some("idle");
        }
        Some(index)
    }

    fn reset_npc(&mut self, i: usize) {
        // a respawned or reset NPC is not where players' replayed shots saw it
        self.npcs[i].life += 1;
        let diff = self.std_str("Difficulty");
        let (dh, dr) = DIFFICULTY
            .iter()
            .find(|x| x.0 == diff)
            .map_or((PPM, PPM), |x| (x.1, x.2));
        let t = self.t;
        {
            let n = &mut self.npcs[i];
            let d = n.d.clone();
            n.base_hp = iv(d.get("stats").get("hp"));
            n.diff_hp = dh;
            n.diff_rate = dr;
            n.scale_n = 1;
        }
        let hp_max = self.scaled_hp(i);
        let n = &mut self.npcs[i];
        let d = n.d.clone();
        n.hp_max = hp_max;
        n.hp = hp_max;
        n.state = sv(d.get("behaviour").get("initial")).to_string();
        n.state_tick = t;
        n.threat.clear();
        n.damage.clear();
        n.target = None;
        n.target_switch = NEVER;
        n.run = None;
        n.bg_runs.clear();
        n.cooldown.clear();
        n.gap_until = t;
        n.phase = 0;
        n.phase_start = t;
        n.seq = None;
        n.shield_until = None;
        n.parts = list(d.get("part"))
            .iter()
            .map(|p| {
                (
                    sv(p.get("id")).to_string(),
                    PartState {
                        hp: p.get("hp").as_int(),
                        active: p.get("active").truthy(),
                        destroyed: false,
                    },
                )
            })
            .collect();
        n.enrage = None;
        n.engaged = false;
        n.engage_tick = None;
        n.engaged_set.clear();
        n.events_next.clear();
        n.last_bark = NEVER;
        n.bark_last.clear();
        n.near.clear();
        n.mv = None;
        n.attitudes.clear();
        n.late_open = None;
        n.forced = None;
        n.host_move = None;
        n.run_pid = None;
        n.freed_at = -1;
        n.last_telegraph = None;
        n.patrol = Patrol {
            i: 0,
            dir: 1,
            wait_until: None,
            done: false,
        };
        n.wander_goal = None;
        n.wander_wait = None;
        n.orbit_k = None;
        n.cycle_i = 0;
        n.wipe_since = None;
        n.encounter = if d.get("encounter").is_null() {
            None
        } else {
            Some("idle")
        };
        n.hp_prev = n.hp;
        n.respawn_at = None;
        n.dash_done = false;
        n.state_move = None;
        // npc 0.16.0: flight
        let stats = d.get("stats");
        let row = self
            .ships
            .get(&iv(stats.get("ship")))
            .copied()
            .unwrap_or_default();
        let n = &mut self.npcs[i];
        n.facing = 20;
        n.heading = 180_000;
        (n.vx, n.vy) = (0, 0);
        n.turn_cap =
            (9 * row.initial_rotation.min(row.maximum_rotation)).min(10 * iv(stats.get("turn")));
        n.accel = row.initial_thrust.min(row.maximum_thrust);
        n.top = row
            .initial_speed
            .min(row.maximum_speed)
            .min(10 * iv(stats.get("speed")));
        n.react = None;
        n.hit_from = None;
        n.tell_face = None;
        n.aim_goal = None;
    }

    fn scaled_hp(&self, i: usize) -> i64 {
        let n = &self.npcs[i];
        let sc = n.d.get("scale");
        let mut mult = n.diff_hp * ppm(&self.std("HpScale")) / PPM;
        if !sc.is_null() && self.std_on("PlayerScaling") && n.scale_n > 1 {
            mult = mult * (PPM + ppm(sc.get("hp_per_player")) * (n.scale_n - 1)) / PPM;
        }
        1.max((n.base_hp as i128 * mult as i128 / PPM as i128) as i64)
    }

    fn rate(&self, i: usize) -> i64 {
        let n = &self.npcs[i];
        let mut r = n.diff_rate;
        let sc = n.d.get("scale");
        if !sc.is_null() && self.std_on("PlayerScaling") && n.scale_n > 1 {
            r = r * (PPM + ppm(sc.get("rate_per_player")) * (n.scale_n - 1)) / PPM;
        }
        if n.enrage == Some("soft") {
            r = r * ppm(n.d.get("enrage").get("soft_rate")) / PPM;
        }
        r
    }

    fn rescale(&mut self, i: usize, count: i64) {
        let sc = self.npcs[i].d.get("scale").clone();
        if sc.is_null() || !self.std_on("PlayerScaling") {
            return;
        }
        let new = iv(sc.get("min_players")).max(iv(sc.get("max_players")).min(count));
        if new <= self.npcs[i].scale_n {
            return;
        }
        self.npcs[i].scale_n = new;
        let old = self.npcs[i].hp_max;
        let hm = self.scaled_hp(i);
        let n = &mut self.npcs[i];
        n.hp_max = hm;
        n.hp = n.hp * hm / old;
        let (hp, hp_max) = (n.hp, n.hp_max);
        self.emit(
            "scale",
            fields!(npc = i, players = new, hp = hp, hp_max = hp_max),
        );
    }

    // ---- helpers

    fn living(&self) -> Vec<i64> {
        self.players
            .iter()
            .filter(|p| p.in_world() && p.present)
            .map(|p| p.pid)
            .collect()
    }

    fn ppos(&self, pid: i64) -> Pt {
        let (x, y) = self.player(pid).map_or((0, 0), |p| p.pos(self.t));
        (x * 1000, y * 1000)
    }

    fn target_pos(&self, i: usize) -> Option<Pt> {
        // npc 0.30.0: a host use_skill's pid is its run's target
        if let Some(pid) = self.npcs[i].run_pid {
            return self.live(pid).then(|| self.ppos(pid));
        }
        let t = self.npcs[i].target?;
        self.player(t)?;
        Some(self.ppos(t))
    }

    fn group_point(&self, i: usize) -> Option<Pt> {
        let n = &self.npcs[i];
        let mine = n.d.get("behaviour").get("social");
        let mut best: Option<(i64, Pt)> = None;
        for m in self.npcs.iter() {
            let theirs = m.d.get("behaviour").get("social");
            if m.index == i || !m.alive || theirs.is_null() || mine.is_null() {
                continue;
            }
            if theirs.get("group") != mine.get("group") {
                continue;
            }
            let d = dist2(n.x, n.y, m.x, m.y);
            if best.is_none_or(|b| d < b.0) {
                best = Some((d, (m.x, m.y)));
            }
        }
        best.map(|b| b.1)
    }

    fn candidates(&self, i: usize) -> Vec<i64> {
        let mut c: Vec<i64> = self.npcs[i]
            .threat
            .iter()
            .map(|(p, _)| *p)
            .filter(|p| self.live(*p))
            .collect();
        c.sort();
        c
    }

    fn ranked(&self, i: usize) -> Vec<i64> {
        let mut r: Vec<(i64, i64)> = self.npcs[i]
            .threat
            .iter()
            .filter(|(p, _)| self.live(*p))
            .map(|(p, v)| (-v, *p))
            .collect();
        r.sort();
        r.into_iter().map(|(_, p)| p).collect()
    }

    /// A selector's players (or the NPC itself as `Who::Me`).
    fn select(&mut self, i: usize, sel: &Value) -> Vec<Who> {
        let s = sel.as_str();
        if s.is_none() || s == Some("self") {
            return vec![Who::Me];
        }
        let s = s.unwrap_or("");
        if s == "charge" {
            return vec![Who::Charge];
        }
        // npc 0.30.0: a host use_skill's pid, in place of the selector's choice
        if let Some(pid) = self.npcs[i].run_pid {
            return if self.live(pid) {
                vec![Who::P(pid)]
            } else {
                Vec::new()
            };
        }
        let cands = self.candidates(i);
        if cands.is_empty() {
            return Vec::new();
        }
        match s {
            "top_threat" => {
                let t = self.npcs[i].target;
                vec![Who::P(match t {
                    Some(t) if cands.contains(&t) => t,
                    _ => self.ranked(i)[0],
                })]
            }
            "second_threat" => {
                let r = self.ranked(i);
                vec![Who::P(if r.len() > 1 { r[1] } else { r[0] })]
            }
            "all" => cands.into_iter().map(Who::P).collect(),
            "random" => {
                let k = self.rng.below(&format!("target:{i}"), cands.len() as i64);
                vec![Who::P(cands[k as usize])]
            }
            _ => {
                let n = &self.npcs[i];
                let key: Vec<(i64, i64)> = cands
                    .iter()
                    .map(|p| {
                        let (x, y) = self.ppos(*p);
                        (dist2(n.x, n.y, x, y), *p)
                    })
                    .collect();
                if s == "nearest" {
                    vec![Who::P(key.iter().min().map_or(0, |k| k.1))]
                } else {
                    vec![Who::P(
                        key.iter().max_by_key(|k| (k.0, -k.1)).map_or(0, |k| k.1),
                    )]
                }
            }
        }
    }

    fn state_def(&self, i: usize) -> Option<Value> {
        let n = &self.npcs[i];
        list(n.d.get("behaviour").get("states"))
            .iter()
            .find(|s| sv(s.get("id")) == n.state)
            .cloned()
    }

    fn state_kind(&self, i: usize) -> String {
        self.state_def(i)
            .map(|s| sv(s.get("kind")).to_string())
            .unwrap_or_default()
    }

    fn charge_pos(&self, i: usize) -> Option<Pt> {
        let n = &self.npcs[i];
        let mut who = self
            .state_def(i)
            .map(|s| s.get("who").clone())
            .unwrap_or_default();
        if who.is_null() {
            for s in list(n.d.get("behaviour").get("states")) {
                if matches!(sv(s.get("kind")), "escort" | "follow") {
                    who = s.get("who").clone();
                    break;
                }
            }
        }
        let m = self.find_who(i, &who)?;
        Some((self.npcs[m].x, self.npcs[m].y))
    }

    fn find_who(&self, i: usize, who: &Value) -> Option<usize> {
        let mut who = who.as_str()?.to_string();
        if who.starts_with('$') {
            who = self.param(i, &who)?;
        }
        let n = &self.npcs[i];
        if who == "leader" {
            let g: Vec<&Npc> = self
                .npcs
                .iter()
                .filter(|m| m.alive && m.group.is_some() && m.group == n.group)
                .collect();
            return g.first().filter(|m| m.index != i).map(|m| m.index);
        }
        self.npcs
            .iter()
            .find(|m| m.alive && m.id == who && m.index != i)
            .map(|m| m.index)
    }

    fn aim_pos(&self, i: usize, who: Who) -> Option<Pt> {
        match who {
            Who::Me => None,
            Who::Charge => self.charge_pos(i),
            Who::P(p) => self.player(p).map(|_| self.ppos(p)),
        }
    }

    fn speed(&self, i: usize, v: &Value) -> i64 {
        if v.is_null() {
            iv(self.npcs[i].d.get("stats").get("speed"))
        } else {
            iv(v)
        }
    }

    // ---- flight (npc 0.16.0)

    /// `ship` or `drone`: the state's flight, else the NPC's.
    fn drone(&self, i: usize) -> bool {
        let st = self.state_def(i);
        let f = st
            .as_ref()
            .and_then(|s| s.get("flight").as_str().map(String::from));
        f.as_deref()
            .unwrap_or_else(|| self.npcs[i].d.get("flight").as_str().unwrap_or("ship"))
            == "drone"
    }

    /// Flies one tick toward (tx, ty) in milli-pixels; true on arrival. A ship
    /// brakes to stop there unless `brake` is false (a point it passes through).
    fn step_toward(&mut self, i: usize, tx: i64, ty: i64, speed: i64, brake: bool) -> bool {
        self.fly(i, Some(Req::Point(tx, ty, brake)), speed)
    }

    fn step_away(&mut self, i: usize, fx: i64, fy: i64, speed: i64) {
        let n = &self.npcs[i];
        let (mut dx, mut dy) = (n.x - fx, n.y - fy);
        if dx == 0 && dy == 0 {
            (dx, dy) = ROT[n.facing];
        }
        self.fly(i, Some(Req::Dir(dx, dy)), speed);
    }

    /// Flies one tick along rotation `k` (a strafe or an evade).
    fn step_rot(&mut self, i: usize, k: usize, speed: i64) {
        let (dx, dy) = ROT[k];
        self.fly(i, Some(Req::Dir(dx, dy)), speed);
    }

    /// The heading to turn toward, in millidegrees, and whether it is only the
    /// direction of travel.
    fn heading_goal(&self, i: usize, travel: Option<usize>) -> (Option<i64>, bool) {
        let n = &self.npcs[i];
        if let Some(r) = &n.react
            && r.kind == "turn"
        {
            let (fx, fy) = r.from;
            return (
                Some(rot_toward(fx - n.x, fy - n.y, n.facing) as i64 * 9000),
                false,
            );
        }
        if let Some(g) = n.aim_goal.or(n.tell_face).or(n.want_face) {
            return (Some(g as i64 * 9000), false);
        }
        if n.want_spin != 0 {
            return (Some(n.heading + n.want_spin), false);
        }
        match travel {
            Some(k) => (Some(k as i64 * 9000), true),
            None => (None, false),
        }
    }

    /// One tick of flight: a move asked for, or none (stop).
    fn fly(&mut self, i: usize, req: Option<Req>, speed: i64) -> bool {
        let drone = self.drone(i);
        let n = &mut self.npcs[i];
        n.moved = true;
        let vec = req.map(|r| match r {
            Req::Point(x, y, _) => (x - n.x, y - n.y),
            Req::Dir(dx, dy) => (dx, dy),
        });
        let mut travel = vec
            .filter(|v| *v != (0, 0))
            .map(|v| rot_toward(v.0, v.1, n.facing));
        // a ship within a pixel of its point is there: it neither turns toward it nor thrusts
        let there = !drone
            && matches!(req, Some(Req::Point(..)))
            && vec.is_some_and(|v| v.0 * v.0 + v.1 * v.1 <= 1000 * 1000);
        if there {
            travel = None;
        }
        let (goal, by_travel) = self.heading_goal(i, travel);
        let budget = speed * 10;
        let n = &mut self.npcs[i];
        if drone {
            (n.vx, n.vy) = (0, 0);
            let mut arrived = false;
            if let (Some(r), Some(v)) = (req, vec) {
                let dist = isqrt(v.0 * v.0 + v.1 * v.1);
                match r {
                    Req::Point(x, y, _) if dist <= budget => {
                        (n.x, n.y) = (x, y);
                        arrived = true;
                    }
                    _ if dist != 0 => {
                        n.x = (n.x + tdiv(v.0 * budget, dist)).clamp(0, 16_383_999);
                        n.y = (n.y + tdiv(v.1 * budget, dist)).clamp(0, 16_383_999);
                    }
                    _ => {}
                }
            }
            // as before 0.16.0, a drone faces its move only while still moving, not on the arrival tick
            if let Some(g) = goal.filter(|_| !(arrived && by_travel)) {
                n.heading = fmod(g, 360_000);
            }
            n.facing = rot_of_mdeg(n.heading);
            after_turn(n);
            return arrived;
        }
        // a ship: turn at most turn_cap, the shorter way (clockwise on a tie), without passing the goal
        if let Some(g) = goal {
            let diff = fmod(g - n.heading, 360_000);
            if diff != 0 && diff <= 180_000 {
                n.heading = fmod(n.heading + diff.min(n.turn_cap), 360_000);
            } else if diff != 0 {
                n.heading = fmod(n.heading - (360_000 - diff).min(n.turn_cap), 360_000);
            }
        }
        n.facing = rot_of_mdeg(n.heading);
        after_turn(n);
        let mut want = (0, 0);
        if let (Some(r), Some(v), false) = (req, vec, there) {
            let mut cap = n.top.min(budget);
            if let Req::Point(_, _, true) = r {
                cap = cap.min(isqrt(2 * n.accel * isqrt(v.0 * v.0 + v.1 * v.1)));
            }
            let d = travel.map_or(0, |k| (n.facing as i64 - k as i64).rem_euclid(40));
            if !(by_travel && d.min(40 - d) > 1) {
                want = limit(v, cap);
            }
        }
        let (dx, dy) = limit((want.0 - n.vx, want.1 - n.vy), n.accel);
        (n.vx, n.vy) = limit((n.vx + dx, n.vy + dy), n.top);
        let (ox, oy) = (n.x, n.y);
        (n.x, n.y) = (n.x + n.vx, n.y + n.vy);
        if !(0..=16_383_999).contains(&n.x) {
            n.x = n.x.clamp(0, 16_383_999);
            n.vx = 0;
        }
        if !(0..=16_383_999).contains(&n.y) {
            n.y = n.y.clamp(0, 16_383_999);
            n.vy = 0;
        }
        let Some(Req::Point(tx, ty, _)) = req else {
            return false;
        };
        if sq(tx - n.x) + sq(ty - n.y) <= 1000 * 1000 {
            return true;
        }
        (tx - ox) * (tx - n.x) + (ty - oy) * (ty - n.y) <= 0
    }
}

fn after_turn(n: &mut Npc) {
    if n.tell_face == Some(n.facing) {
        n.tell_face = None;
    }
}

/// `v`, scaled down to length `b` (toward zero, by the ceiling of its length)
/// when it is longer.
fn limit(v: (i64, i64), b: i64) -> (i64, i64) {
    let l2 = v.0 * v.0 + v.1 * v.1;
    if b <= 0 {
        return (0, 0);
    }
    if l2 <= b * b {
        return v;
    }
    let mut ln = isqrt(l2);
    if ln * ln != l2 {
        ln += 1;
    }
    (tdiv(v.0 * b, ln), tdiv(v.1 * b, ln))
}

/// `run_npc` on the JSON input of the conformance vectors: `{ events, npcs }`,
/// or an error text when the input is refused.
pub fn run_npc_json(inp: &serde_json::Value) -> Result<serde_json::Value, String> {
    let mut w = World::from_json(inp)?;
    let ticks = inp
        .get("ticks")
        .and_then(|t| t.as_i64())
        .ok_or("ticks must be a whole number")?;
    for t in 0..=ticks {
        w.step(t);
    }
    Ok(serde_json::json!({
        "events": w.events.iter().map(Event::to_json).collect::<Vec<_>>(),
        "npcs": w.summary(),
    }))
}

// ---------------------------------------------------------------- the engine

fn tick(w: &mut World) {
    let signals = std::mem::take(&mut w.signals_next);
    // 0. the host's calls since the last step
    for inp in std::mem::take(&mut w.inputs) {
        apply(w, inp);
    }
    let t = w.t;
    for n in &mut w.npcs.held {
        n.attitudes.retain(|a| a.until.is_none_or(|u| t < u));
    }
    for f in std::mem::take(&mut w.fires) {
        if let Some(freq) = w
            .player(f.pid)
            .filter(|p| p.in_world() && p.present)
            .map(|p| p.freq)
        {
            w.shots.add(f, freq, w.t);
        }
    }
    // 1. the script
    let due: Vec<Value> = w
        .script
        .iter()
        .filter(|s| iv(s.get("tick")) == w.t)
        .cloned()
        .collect();
    for s in due {
        script_entry(w, &s);
    }
    // 2. spawns
    let due: Vec<Value> = w
        .spawns
        .iter()
        .filter(|s| iv(s.get("tick")) == w.t)
        .cloned()
        .collect();
    for s in due {
        // the input check refuses an `at` off the map
        let Some(at) = map_point(s.get("at")) else {
            continue;
        };
        let params = s.get("params").as_dict().cloned().unwrap_or_default();
        let group = s.get("group").as_str().map(String::from);
        // npc 0.32.0: the spawn's host calls, in order, right after its NPC is
        // made and before it first updates; a spawn not made drops them
        if let Some(m) = w.spawn_full(sv(s.get("npc")), at, params, group, None, SpawnFrom::Script)
        {
            for c in list(s.get("calls")) {
                host_call(w, m, c);
            }
        }
    }
    spawners(w);
    respawns(w);
    // 3. each NPC in spawn order
    for i in w.npcs.indexes() {
        if w.npcs[i].alive {
            update(w, i, &signals);
        }
    }
    // 4. players' shots, against where the NPCs are now (and were, for a
    // shot fired in the past)
    shots(w);
    if w.sample != 0 && fmod(w.t, w.sample) == 0 {
        for i in w.npcs.indexes() {
            let n = &w.npcs[i];
            if n.alive {
                let f = fields!(
                    npc = i,
                    x = fdiv(n.x, 1000),
                    y = fdiv(n.y, 1000),
                    hp = n.hp,
                    state = n.state.clone(),
                    rot = n.facing,
                    vx = n.vx,
                    vy = n.vy
                );
                w.emit("pos", f);
            }
        }
    }
    if w.reap {
        reap(w);
    }
}

/// Records the living NPCs' hit circles for this tick, steps the players'
/// projectiles and applies their hits, in the order they were made.
fn shots(w: &mut World) {
    let mut poses = w.shots.frame_buf();
    for i in w.npcs.indexes() {
        let n = &w.npcs[i];
        if n.alive {
            poses.push(Pose {
                npc: i,
                life: n.life,
                x: n.x,
                y: n.y,
                facing: n.facing,
            });
        }
    }
    w.shots.record(w.t, poses);
    if w.shots.live() == 0 {
        return;
    }
    let mut shots = std::mem::replace(&mut w.shots, Shots::new());
    shots.step(w.t, &mut ShotTargets(w));
    w.shots = shots;
}

/// The world as players' projectiles see it: hits apply at once.
struct ShotTargets<'a>(&'a mut World);

impl Targets for ShotTargets<'_> {
    fn open(&self, npc: usize, life: u64, part: Option<usize>) -> bool {
        let Some(n) = self.0.npcs.get(npc).filter(|n| n.alive && n.life == life) else {
            return false;
        };
        part.is_none_or(|k| {
            let st = &n.parts[sv(list(n.d.get("part"))[k].get("id"))];
            st.active && !st.destroyed
        })
    }

    fn circles(&self, poses: &[Pose], out: &mut Vec<Circle>) {
        for p in poses {
            let Some(n) = self
                .0
                .npcs
                .get(p.npc)
                .filter(|n| n.alive && n.life == p.life)
            else {
                continue;
            };
            let freq = iv(n.d.get("stats").get("freq"));
            let ship = (iv(n.d.get("stats").get("ship")) - 1).clamp(0, 7) as usize;
            for (k, part) in list(n.d.get("part")).iter().enumerate() {
                let off = list(part.get("offset"));
                let (dx, dy) = turn((iv(&off[0]), iv(&off[1])), p.facing);
                out.push(Circle {
                    npc: p.npc,
                    life: p.life,
                    freq,
                    ship,
                    part: Some(k),
                    x: p.x + dx,
                    y: p.y + dy,
                    r: iv(part.get("radius")) * 1000,
                });
            }
            out.push(Circle {
                npc: p.npc,
                life: p.life,
                freq,
                ship,
                part: None,
                x: p.x,
                y: p.y,
                r: iv(n.d.get("stats").get("radius")) * 1000,
            });
        }
    }

    fn shooter(&self, pid: i64, t: i64) -> Option<(i64, i64)> {
        let (x, y) = self.0.player(pid)?.pos(t);
        Some((x * 1000, y * 1000))
    }

    fn hit(&mut self, h: Hit) {
        let w = &mut *self.0;
        let part = h
            .part
            .map(|k| sv(list(w.npcs[h.npc].d.get("part"))[k].get("id")).to_string());
        hit(
            w,
            h.npc,
            h.pid,
            part,
            h.weapon,
            h.damage.min(MAX_HIT_DAMAGE),
        );
    }
}

/// Drops the NPCs that are dead with no respawn coming, and what the world
/// keeps by their index.
fn reap(w: &mut World) {
    let gone: Vec<usize> = w
        .npcs
        .iter()
        .filter(|n| !n.alive && n.respawn_at.is_none())
        .map(|n| n.index)
        .collect();
    if gone.is_empty() {
        return;
    }
    for &i in &gone {
        w.npcs.remove(i);
        w.emit_counts.remove(&Some(i));
        w.unwait(i);
    }
    w.script_calls.retain(|(i, _), _| !gone.contains(i));
    w.signals_next
        .retain(|(i, _)| !i.is_some_and(|i| gone.contains(&i)));
}

/// A player's death (`alive` false): NPCs drop their threat on them.
fn player_death(w: &mut World, pid: i64) {
    if let Some(p) = w.player_mut(pid) {
        p.alive = false;
    }
    for n in &mut w.npcs {
        threat_remove(n, pid);
    }
}

/// A player's ship change (npc 0.35.0). A change to [`SPECTATOR_SHIP`] takes
/// them out of the world, and like a death drops them from every NPC's threat
/// at once, before any NPC's aggro or encounter trigger this tick.
fn player_ship(w: &mut World, pid: i64, ship: i64) {
    let Some(p) = w.player_mut(pid) else { return };
    let into_spectator = ship == SPECTATOR_SHIP && p.ship != SPECTATOR_SHIP;
    p.ship = ship;
    if into_spectator {
        for n in &mut w.npcs {
            threat_remove(n, pid);
        }
    }
}

/// A player leaving (`present` false): NPCs drop their threat on them.
fn player_leave(w: &mut World, pid: i64) {
    if let Some(p) = w.player_mut(pid) {
        p.present = false;
    }
    for n in &mut w.npcs {
        threat_remove(n, pid);
    }
}

/// One host call, at the start of a tick.
fn apply(w: &mut World, inp: HostInput) {
    match inp {
        HostInput::Player(pid, st) => {
            let x = st.x.clamp(0, MAP_PX - 1);
            let y = st.y.clamp(0, MAP_PX - 1);
            let t = w.t;
            let Some(p) = w.player_mut(pid) else {
                w.players.push(Player {
                    pid,
                    name: st.name,
                    level: st.level,
                    ship: st.ship,
                    freq: st.freq,
                    flags: BTreeSet::new(),
                    items: BTreeMap::new(),
                    standing: BTreeMap::new(),
                    titles: BTreeSet::new(),
                    quests: BTreeMap::new(),
                    track: vec![(t, x, y)],
                    alive: st.alive,
                    present: st.present,
                });
                return;
            };
            p.name = st.name;
            p.level = st.level;
            p.freq = st.freq;
            // the last point stays, so lead aim sees how far it moved (npc 0.16.0)
            let last = p.track[p.track.len() - 1];
            p.track = if last.0 < t {
                vec![last, (t, x, y)]
            } else {
                vec![(t, x, y)]
            };
            let (was_alive, was_present) = (p.alive, p.present);
            player_ship(w, pid, st.ship);
            if was_alive && !st.alive {
                player_death(w, pid);
            } else if !was_alive && st.alive {
                w.player_mut(pid).expect("the player").alive = true;
            }
            if was_present && !st.present {
                player_leave(w, pid);
            } else if !was_present && st.present {
                w.player_mut(pid).expect("the player").present = true;
            }
        }
        HostInput::Data(pid, d) => {
            if let Some(p) = w.player_mut(pid) {
                p.flags = d.flags;
                p.items = d.items;
                p.standing = d.standing;
                p.titles = d.titles;
                p.quests = d.quests;
            }
        }
        HostInput::Remove(pid) => {
            for n in &mut w.npcs {
                threat_remove(n, pid);
                n.dialog.remove(&pid);
                n.dialog_opts.remove(&pid);
                n.near.remove(&pid);
            }
            w.players.retain(|p| p.pid != pid);
        }
        HostInput::Hit {
            npc,
            pid,
            part,
            weapon,
            damage,
        } => {
            if damage >= 0 && w.npcs.get(npc).is_some_and(|n| n.alive) {
                hit(w, npc, pid, part, &weapon, damage.min(MAX_HIT_DAMAGE));
            }
        }
        HostInput::Heal(npc, amount) => {
            if let Some(n) = w.npcs.get_mut(npc).filter(|n| n.alive) {
                let before = n.hp;
                n.hp = n
                    .hp_max
                    .min(n.hp + amount.clamp(0, MAX_HIT_DAMAGE))
                    .max(before);
                let gained = n.hp - before;
                w.emit("heal", fields!(npc = npc, amount = gained));
            }
        }
        HostInput::Kill(npc, by, mode) => {
            if w.npcs.get(npc).is_some_and(|n| n.alive) {
                w.npcs[npc].hp = 0;
                die(w, npc, by, mode == KillMode::Rewards);
            }
        }
        HostInput::Reset(npc) => {
            if !w.npcs.get(npc).is_some_and(|n| n.alive) {
                return;
            }
            if w.npcs[npc].encounter.is_some() {
                reset_encounter(w, npc);
            } else {
                w.reset_npc(npc);
                let n = &mut w.npcs[npc];
                (n.x, n.y) = n.home;
                let f = fields!(
                    npc = npc,
                    x = fdiv(n.x, 1000),
                    y = fdiv(n.y, 1000),
                    hp = n.hp
                );
                w.emit("reset", f);
            }
        }
        HostInput::Signal(npc, name) => w.signals_next.push((npc, name)),
        HostInput::State(npc, state) => {
            let known = w.npcs.get(npc).is_some_and(|n| {
                n.alive
                    && list(n.d.get("behaviour").get("states"))
                        .iter()
                        .any(|s| sv(s.get("id")) == state)
            });
            // the state it is in already: no change and no event, as a transition
            if known && w.npcs[npc].state != state {
                enter_state(w, npc, &state, "host");
            }
        }
        HostInput::Call(npc, entry) => {
            // an index no NPC has had: the host holds no handle to it
            if npc < w.npcs.next {
                host_call(w, npc, &entry);
            }
        }
        HostInput::Spawner(entry) => spawner_call(w, &entry),
        HostInput::Path(npc, path) => {
            if w.npcs.get(npc).is_some_and(|n| n.alive) {
                let speed = w
                    .state_def(npc)
                    .map_or(Value::Null, |s| s.get("speed").clone());
                let mut s = BTreeMap::new();
                s.insert("kind".to_string(), Value::Str("path".into()));
                s.insert("path".to_string(), Value::Str(path));
                if !speed.is_null() {
                    s.insert("speed".to_string(), speed);
                }
                let n = &mut w.npcs[npc];
                n.mv = Some(Move {
                    s: Value::Dict(s),
                    fixed: None,
                    host_k: Some(0),
                    pid: None,
                });
            }
        }
        HostInput::Attitude(of, attitude, to, ticks) => {
            let until = ticks.map(|d| w.t.saturating_add(d));
            let npcs: Vec<usize> = match &of {
                AttitudeOf::Npc(i) => vec![*i],
                AttitudeOf::Faction(f) => w
                    .npcs
                    .indexes()
                    .into_iter()
                    .filter(|&i| w.of_faction(i, f))
                    .collect(),
            };
            for i in npcs {
                if !w.npcs.get(i).is_some_and(|n| n.alive) {
                    continue;
                }
                let attitudes = &mut w.npcs[i].attitudes;
                // an older one for the same players that this one outlasts never counts again
                attitudes
                    .retain(|a| a.to != to || until.is_some_and(|u| a.until.is_none_or(|v| v > u)));
                attitudes.push(AttitudeOverride {
                    to,
                    attitude,
                    until,
                });
                if attitude == Attitude::Friendly {
                    let gone: Vec<i64> = w.npcs[i]
                        .threat
                        .iter()
                        .map(|(p, _)| *p)
                        .filter(|&p| w.attitude_for(i, p) == Attitude::Friendly)
                        .collect();
                    // the tick drops or switches the target, with its events
                    w.npcs[i].threat.retain(|(p, _)| !gone.contains(p));
                }
            }
        }
        HostInput::Engage(i) => {
            if w.npcs
                .get(i)
                .is_some_and(|n| n.alive && n.encounter == Some("idle"))
            {
                engage(w, i);
            }
        }
        HostInput::Open(i, pid) => dialog_open(w, i, pid),
        HostInput::Pick(i, pid, node, option) => dialog_pick(w, i, pid, node, option),
        HostInput::Close(i, pid, node) => {
            if let Some(n) = w.npcs.get_mut(i) {
                let held = n.dialog.get(&pid).copied().flatten();
                if let Some(h) = held
                    && node.is_none_or(|node| h as i64 == node)
                {
                    n.dialog.insert(pid, None);
                }
            }
        }
    }
}

fn spawners(w: &mut World) {
    let rs = ppm(&w.std("RespawnScale"));
    for k in 0..w.spawners.len() {
        let alive: Vec<usize> = w.spawners[k]
            .alive
            .iter()
            .copied()
            .filter(|m| w.npcs.get(*m).is_some_and(|n| n.alive))
            .collect();
        w.spawners[k].alive = alive;
        let sp = w.spawners[k].clone();
        let d = &sp.d;
        let cap = if d.get("max_alive").is_null() {
            iv(d.get("group_size"))
        } else {
            iv(d.get("max_alive"))
        };
        if sp.alive.len() as i64 >= cap {
            w.spawners[k].short_since = None;
            continue;
        }
        if sp.started {
            if rs == 0 {
                continue;
            }
            if sp.short_since.is_none() {
                w.spawners[k].short_since = Some(w.t);
            }
            let since = w.spawners[k].short_since.unwrap_or(w.t);
            if w.t < since + fdiv(iv(d.get("respawn_s")) * 100 * rs, PPM) {
                continue;
            }
        }
        let region = sv(d.get("region")).to_string();
        let params = d.get("params").as_dict().cloned().unwrap_or_default();
        while (w.spawners[k].alive.len() as i64) < cap {
            let before = w.spawners[k].alive.len();
            let count = iv(d.get("group_size")).min(cap - before as i64);
            // npc 0.31.0: a module spawner draws from spawn:m<number>, apart from the pack's
            let (name, stream, from) = match sp.module {
                Some(m) => (
                    format!("spawnerm{m}"),
                    format!("spawn:m{m}"),
                    SpawnFrom::ModuleSpawner(m),
                ),
                None => (
                    format!("spawner{}", sp.i),
                    format!("spawn:{}", sp.i),
                    SpawnFrom::Spawner(sp.i),
                ),
            };
            let group = format!("{name}:{}:{}", w.t, before);
            for _ in 0..count {
                if !w.places.has(&region) {
                    break;
                }
                let (x, y) = w.places.random_point(&mut w.rng, &stream, &region);
                let m = w.spawn_full(
                    sv(d.get("npc")),
                    (x * 1000, y * 1000),
                    params.clone(),
                    Some(group.clone()),
                    None,
                    from,
                );
                if let Some(m) = m {
                    w.spawners[k].alive.push(m);
                }
            }
            if sp.started || w.spawners[k].alive.len() == before {
                break;
            }
        }
        w.spawners[k].started = true;
        w.spawners[k].short_since = None;
    }
}

fn respawns(w: &mut World) {
    for i in w.npcs.indexes() {
        let n = &w.npcs[i];
        if !n.alive && n.respawn_at.is_some_and(|r| w.t >= r) {
            let id = n.id.clone();
            if !w.use_room(&id, SpawnFrom::Respawn(i)) {
                // it waits, and tries again next tick
                w.wait(&id, SpawnFrom::Respawn(i));
                if !std::mem::replace(&mut w.npcs[i].respawn_refused, true) {
                    w.emit("spawn_refused", fields!(id = id, why = "limit"));
                }
                continue;
            }
            w.npcs[i].respawn_refused = false;
            w.npcs[i].respawn_at = None;
            w.npcs[i].alive = true;
            w.reset_npc(i);
            let n = &mut w.npcs[i];
            (n.x, n.y) = n.home;
            let f = fields!(
                npc = i,
                id = n.id.clone(),
                x = fdiv(n.x, 1000),
                y = fdiv(n.y, 1000),
                hp = n.hp,
                respawn = true
            );
            w.emit("spawn", f);
        }
    }
}

fn script_entry(w: &mut World, s: &Value) {
    let npc = iv(s.get("npc")) as usize;
    let pid = iv(s.get("pid"));
    // npc 0.31.0: a module's spawners name no NPC
    if matches!(sv(s.get("do")), "spawner_add" | "spawner_stop") {
        return spawner_call(w, s);
    }
    // npc 0.10.0: an entry whose do lists npc, naming an index the run has not
    // made yet, does nothing (the script runs before a tick's spawns)
    if crate::run_input::npc_needs(sv(s.get("do"))).contains(&"npc") && npc >= w.npcs.next {
        return;
    }
    let inp = match sv(s.get("do")) {
        "hit" => HostInput::Hit {
            npc,
            pid,
            part: s.get("part").as_str().map(String::from),
            weapon: s.get("weapon").as_str().unwrap_or("bullet").to_string(),
            damage: iv(s.get("damage")),
        },
        "death" => return player_death(w, pid),
        "leave" => return player_leave(w, pid),
        "respawn" => {
            if let Some(p) = w.player_mut(pid) {
                p.alive = true;
            }
            return;
        }
        // npc 0.35.0: 9 is spectator mode, in which the player is not in the
        // world (as after a death) until a change to a ship
        "ship_change" => return player_ship(w, pid, iv(s.get("ship"))),
        "enter" => {
            if let Some(p) = w.player_mut(pid) {
                p.present = true;
            }
            return;
        }
        "signal" => HostInput::Signal(
            s.get("npc").as_int().map(|x| x as usize),
            sv(s.get("name")).to_string(),
        ),
        "heal" => HostInput::Heal(npc, iv(s.get("amount"))),
        "reset" => HostInput::Reset(npc),
        "engage" => HostInput::Engage(npc),
        "open" => HostInput::Open(npc, pid),
        "pick" => HostInput::Pick(npc, pid, iv(s.get("node")), iv(s.get("option"))),
        "close" => HostInput::Close(npc, pid, s.get("node").as_int()),
        // npc 0.37.0: a host loot roll, rolled in its place among the entries
        "roll_loot" => {
            let _ = roll_loot(w, sv(s.get("table")), pid);
            return;
        }
        // npc 0.29.0, 0.30.0: the host calls a module makes through a handle
        d if crate::run_input::HOST_CALLS.contains(&d) => return host_call(w, npc, s),
        _ => return,
    };
    apply(w, inp);
}

/// A host call naming NPC `i` (npc 0.29.0, 0.30.0): `s` is its `do` and
/// members, as a `run_npc` script entry gives them. A refused call changes
/// nothing and is reported as `call_refused` (`do`, `npc`, `why`).
fn host_call(w: &mut World, i: usize, s: &Value) {
    let what = sv(s.get("do")).to_string();
    let refuse = |w: &mut World, why: &'static str| {
        w.emit(
            "call_refused",
            vec![("do", what.clone().v()), ("npc", i.v()), ("why", why.v())],
        );
    };
    if !w.npcs.get(i).is_some_and(|n| n.alive) {
        return refuse(w, "dead");
    }
    match what.as_str() {
        "set_state" => {
            let state = sv(s.get("state"));
            let d = w.npcs[i].d.clone();
            if !list(d.get("behaviour").get("states"))
                .iter()
                .any(|x| sv(x.get("id")) == state)
            {
                return refuse(w, "unknown");
            }
            // exactly a taken transition; its own state is no change
            if state != w.npcs[i].state {
                enter_state(w, i, state, "host");
            }
        }
        "say" => {
            let text = s.get("text").clone();
            w.emit(
                "say",
                vec![("npc", i.v()), ("text", text), ("to", "local".v())],
            );
        }
        "set_encounter_open" => {
            let Some(state) = w.npcs[i].encounter else {
                return refuse(w, "unknown");
            };
            let open = s.get("open").truthy();
            w.npcs[i].late_open = Some(open);
            let late_join = if open { "open" } else { "locked" };
            w.emit(
                "encounter",
                fields!(npc = i, state = state, late_join = late_join),
            );
        }
        "use_skill" => {
            let skill = sv(s.get("skill")).to_string();
            let d = w.npcs[i].d.clone();
            // a skill a phase runs in the background is not one for the main slot
            let background = list(d.get("phase"))
                .iter()
                .any(|ph| list(ph.get("background")).iter().any(|b| sv(b) == skill));
            if skill_def(&w.npcs[i], &skill).is_none() || background {
                return refuse(w, "unknown");
            }
            let pid = s.get("pid").as_int();
            if pid.is_some_and(|p| !w.live(p)) {
                return refuse(w, "unknown");
            }
            if forced_blocked(w, i) {
                return refuse(w, "busy");
            }
            // a second use_skill before the first starts replaces it, unreported
            w.npcs[i].forced = Some((skill, pid));
        }
        "move_to" => {
            if w.state_kind(i) == "return" {
                return refuse(w, "busy");
            }
            let on_map = |v: &Value| iv(v).clamp(0, MAP_PX - 1) * 1000;
            w.npcs[i].host_move = Some(((on_map(s.get("x")), on_map(s.get("y"))), false));
        }
        "damage" => {
            let pid = s.get("pid").as_int();
            if pid.is_some_and(|p| !w.live(p)) {
                return refuse(w, "unknown");
            }
            host_damage(w, i, pid, iv(s.get("amount")).min(MAX_HIT_DAMAGE));
        }
        _ => {}
    }
}

/// A host's damage (npc 0.37.0): `amount` as given, with no armour, part or
/// phase multiplier, to the body. Blocked as a hit is by invulnerability, a
/// shield or a friendly attitude, and with a `pid` by an encounter locked
/// against that player. With a `pid` it counts as that player's hit (threat,
/// share, `attacked` and `hit`, social aggro and the kill); with none it gives
/// no threat or share, raises nothing, and a kill is credited to no one.
fn host_damage(w: &mut World, i: usize, pid: Option<i64>, amount: i64) {
    let d = w.npcs[i].d.clone();
    let n = &w.npcs[i];
    let mut blocked = d.get("stats").get("invulnerable").truthy() || n.shield_until.is_some();
    if let Some(p) = pid
        && n.encounter == Some("engaged")
        && !lateopen(w, i)
        && !n.engaged_set.contains(&p)
    {
        blocked = true;
    }
    // with no player, only an attitude toward everyone or the file's applies
    if w.attitude_for(i, pid.unwrap_or(i64::MIN)) == Attitude::Friendly {
        blocked = true;
    }
    let pid_v = Value::from(pid);
    let hit = |kind: &'static str, amount: i64| {
        fields!(
            npc = i,
            pid = pid_v.clone(),
            part = Value::Null,
            amount = amount,
            kind = kind,
            by = "host"
        )
    };
    if blocked {
        w.emit("hit", hit("blocked", 0));
        return;
    }
    if let Some(p) = pid {
        let at = w.ppos(p);
        let n = &mut w.npcs[i];
        let th = threat_get(n, p).unwrap_or(0);
        threat_set(n, p, th + amount * 1000);
        *n.damage.entry(p).or_insert(0) += amount;
        n.events_next.push("attacked".into());
        if !n.events_next.iter().any(|e| e == "hit") {
            n.events_next.push("hit".into());
        }
        n.hit_from = Some(at);
    }
    let n = &mut w.npcs[i];
    n.hp = 0.max(n.hp - amount);
    if n.hp == 0 {
        w.emit("hit", hit("kill", amount));
        die(w, i, pid, true);
        return;
    }
    w.emit("hit", hit("hit", amount));
    if let Some(p) = pid {
        social(w, i, p);
    }
}

/// A host loot roll (npc 0.37.0): the pack's loot table `table` for player
/// `pid` with the whole share, as a death rolls one for a contributor, from
/// the stream `loot:host`. Its `loot` events name the table in place of an
/// NPC; they are emitted now and given back. A table the pack does not have
/// is refused as `unknown` (`call_refused` with `table` in place of `npc`),
/// even with `LootTable` `off`, which otherwise gives no rows.
fn roll_loot(w: &mut World, table: &str, pid: i64) -> Result<Vec<Event>, NpcCallError> {
    let Some(t) = w.pack.borrow().loot_data.get(table).cloned() else {
        w.emit(
            "call_refused",
            vec![
                ("do", "roll_loot".v()),
                ("table", Value::from(table)),
                ("why", "unknown".v()),
            ],
        );
        return Err(NpcCallError::UnknownTable);
    };
    let lt = w.std_str("LootTable");
    if lt == "off" {
        return Ok(Vec::new());
    }
    let variant = if lt == "generous" {
        t.get("variants").get("generous").clone()
    } else {
        Value::Null
    };
    let rows = loot_rows(
        w,
        pid,
        PPM,
        list(t.get("drops")),
        &variant,
        "loot:host",
        ("table", Value::from(table)),
    );
    Ok(rows
        .into_iter()
        .map(|fields| {
            let e = Event {
                tick: w.t,
                ev: "loot",
                fields,
            };
            w.emit("loot", e.fields.clone());
            e
        })
        .collect())
}

/// A host `use_skill` is refused, or dropped while it waits, in a `return` or
/// `flee` state or after a hard enrage (npc 0.30.0).
fn forced_blocked(w: &World, i: usize) -> bool {
    matches!(w.state_kind(i).as_str(), "return" | "flee") || w.npcs[i].enrage == Some("hard")
}

/// A host `use_skill` takes the main slot on the first tick it is free and its
/// skill's cooldown is over, with a target (its `pid`, or the NPC's), ignoring
/// `when`, range, the gap and the phase's list (npc 0.30.0). True when it
/// started, or when it is ready and holds the slot freed this tick: no
/// ordinary main skill starts then.
fn forced_skill(w: &mut World, i: usize) -> bool {
    let Some((skill, pid)) = w.npcs[i].forced.clone() else {
        return false;
    };
    if w.t < *w.npcs[i].cooldown.get(&skill).unwrap_or(&0) {
        return false;
    }
    if pid.is_none() && w.npcs[i].target.is_none() {
        return false;
    }
    // it starts on the tick after the slot frees; on that tick no ordinary
    // main skill takes the slot ahead of it
    if w.t <= w.npcs[i].freed_at {
        return true;
    }
    w.npcs[i].forced = None;
    if let Some(sk) = skill_def(&w.npcs[i], &skill) {
        start_skill_for(w, i, &sk, false, pid);
    }
    true
}

/// The most module spawners an arena runs at once (npc 0.31.0).
const MAX_MODULE_SPAWNERS: usize = 32;

/// A module's `spawner_add` or `spawner_stop` (npc 0.31.0). A refusal is a
/// `call_refused` with `number` in place of `npc`.
fn spawner_call(w: &mut World, s: &Value) {
    let what = sv(s.get("do")).to_string();
    let num = s.get("number").as_int().unwrap_or(0) as u64;
    let refuse = |w: &mut World, why: &'static str| {
        w.emit(
            "call_refused",
            vec![
                ("do", what.clone().v()),
                ("number", (num as i64).v()),
                ("why", why.v()),
            ],
        );
    };
    let running = w.spawners.iter().position(|sp| sp.module == Some(num));
    if what == "spawner_stop" {
        // it spawns no more; its NPCs stay
        match running {
            Some(k) => {
                w.spawners.remove(k);
                // its spawns waiting for room will not come now
                w.waiting
                    .retain(|x| x.from != SpawnFrom::ModuleSpawner(num));
            }
            None => refuse(w, "unknown"),
        }
        return;
    }
    let nid = sv(s.get("id")).to_string();
    let region = sv(s.get("region")).to_string();
    let params = s.get("params").as_dict().cloned().unwrap_or_default();
    let known = w.pack.borrow().npc_data.contains_key(&nid);
    // an area: a point, a path or gates is not one
    let area = matches!(
        w.places.kind(&region),
        Some("circle" | "rect" | "polygon" | "region" | "tiles")
    );
    let filled = w
        .pack
        .borrow()
        .npc_params
        .get(&nid)
        .is_none_or(|ps| ps.iter().all(|p| params.contains_key(p)));
    if !known || !area || !filled {
        return refuse(w, "unknown");
    }
    if running.is_some() {
        return refuse(w, "busy");
    }
    if w.spawners.iter().filter(|sp| sp.module.is_some()).count() >= MAX_MODULE_SPAWNERS {
        return refuse(w, "limit");
    }
    // an optional member given as null is as if absent
    let group_size = s.get("group_size").as_int().unwrap_or(1);
    let mut d = BTreeMap::new();
    d.insert("npc".to_string(), Value::Str(nid));
    d.insert("region".to_string(), Value::Str(region));
    d.insert("group_size".to_string(), Value::Int(group_size));
    d.insert("max_alive".to_string(), s.get("max_alive").clone());
    d.insert("respawn_s".to_string(), s.get("respawn_s").clone());
    d.insert("params".to_string(), Value::Dict(params));
    let i = w.spawners.len();
    w.spawners.push(Spawner {
        i,
        d: Value::Dict(d),
        alive: Vec::new(),
        started: false,
        short_since: None,
        refused: false,
        module: Some(num),
    });
}

// ---- damage

fn hit(w: &mut World, i: usize, pid: i64, part: Option<String>, weapon: &str, damage: i64) {
    if !w.player(pid).is_some_and(Player::in_world) {
        return;
    }
    let d = w.npcs[i].d.clone();
    let mut kind = "hit";
    let mut mult = PPM;
    let target_part = part.as_ref().and_then(|p| {
        list(d.get("part"))
            .iter()
            .find(|x| sv(x.get("id")) == p)
            .cloned()
    });
    let n = &w.npcs[i];
    let mut blocked = d.get("stats").get("invulnerable").truthy() || n.shield_until.is_some();
    if n.encounter == Some("engaged") && !lateopen(w, i) && !n.engaged_set.contains(&pid) {
        blocked = true;
    }
    if let Some(tp) = &target_part {
        let st = &n.parts[sv(tp.get("id"))];
        if !st.active || st.destroyed {
            blocked = true;
        }
        mult = ppm(tp.get("mult"));
    }
    if w.attitude_for(i, pid) == Attitude::Friendly {
        blocked = true;
    }
    let armor = d.get("stats").get("armor");
    let arm = if armor.has(weapon) {
        ppm(armor.get(weapon))
    } else {
        PPM
    };
    let dm = current_phase(&w.npcs[i]).map_or(PPM, |ph| ppm(ph.get("damage_mult")));
    let part_v = Value::from(part.clone());
    if blocked {
        w.emit(
            "hit",
            fields!(
                npc = i,
                pid = pid,
                part = part_v,
                amount = 0i64,
                kind = "blocked"
            ),
        );
        return;
    }
    let amount = fdiv(fdiv(fdiv(damage * arm, PPM) * mult, PPM) * dm, PPM);
    if mult > PPM {
        kind = "weak_point";
    }
    {
        let n = &mut w.npcs[i];
        let th = threat_get(n, pid).unwrap_or(0);
        threat_set(n, pid, th + amount * 1000);
        *n.damage.entry(pid).or_insert(0) += amount;
        n.events_next.push("attacked".into());
    }
    if amount > 0 {
        // npc 0.16.0: hit, with the attacker's position for the reaction; the last one wins
        let at = w.ppos(pid);
        let n = &mut w.npcs[i];
        if !n.events_next.iter().any(|e| e == "hit") {
            n.events_next.push("hit".into());
        }
        n.hit_from = Some(at);
    }
    if let Some(tp) = &target_part
        && !tp.get("hp").is_null()
    {
        let pid_s = sv(tp.get("id")).to_string();
        let st = w.npcs[i].parts.get_mut(&pid_s).expect("part state");
        st.hp = Some(0.max(st.hp.unwrap_or(0) - amount));
        let zero = st.hp == Some(0);
        w.emit(
            "hit",
            fields!(
                npc = i,
                pid = pid,
                part = part_v.clone(),
                amount = amount,
                kind = kind
            ),
        );
        if zero {
            let st = w.npcs[i].parts.get_mut(&pid_s).expect("part state");
            st.destroyed = true;
            st.active = false;
            w.emit("part", fields!(npc = i, part = part_v, state = "destroyed"));
            if list(tp.get("on_destroy")).iter().len() > 0 {
                start_sequence(w, i, list(tp.get("on_destroy")));
            }
        }
        social(w, i, pid);
        return;
    }
    let n = &mut w.npcs[i];
    n.hp = 0.max(n.hp - amount);
    if n.hp == 0 {
        w.emit(
            "hit",
            fields!(
                npc = i,
                pid = pid,
                part = part_v,
                amount = amount,
                kind = "kill"
            ),
        );
        die(w, i, Some(pid), true);
        return;
    }
    w.emit(
        "hit",
        fields!(
            npc = i,
            pid = pid,
            part = part_v,
            amount = amount,
            kind = kind
        ),
    );
    social(w, i, pid);
}

fn lateopen(w: &World, i: usize) -> bool {
    // npc 0.29.0: a host's set_encounter_open overrides late_join
    if let Some(open) = w.npcs[i].late_open {
        return open;
    }
    let lj = sv(w.npcs[i].d.get("encounter").get("late_join")).to_string();
    if lj == "setting" {
        return w.std_str("LateJoin") == "open";
    }
    lj == "open"
}

fn social(w: &mut World, i: usize, pid: i64) {
    let so = w.npcs[i].d.get("behaviour").get("social").clone();
    if !so.truthy() {
        return;
    }
    let (nx, ny) = (w.npcs[i].x, w.npcs[i].y);
    let r = iv(so.get("radius")) * 1000;
    for m in &mut w.npcs {
        let theirs = m.d.get("behaviour").get("social");
        if m.index == i || !m.alive || theirs.is_null() {
            continue;
        }
        if theirs.get("group") != so.get("group") {
            continue;
        }
        if dist2(nx, ny, m.x, m.y) > r * r {
            continue;
        }
        if threat_get(m, pid).is_none() {
            threat_set(m, pid, 1000);
            m.events_next.push("ally_attacked".into());
        }
    }
}

fn die(w: &mut World, i: usize, killer: Option<i64>, pay: bool) {
    w.npcs[i].alive = false;
    let killer = Value::from(killer);
    let contributors: Vec<Value> = w.npcs[i].damage.keys().map(|p| Value::Int(*p)).collect();
    w.emit(
        "death",
        fields!(npc = i, killer = killer, contributors = contributors),
    );
    if w.npcs[i].encounter.is_some() {
        w.npcs[i].encounter = Some("defeated");
        let enc = w.npcs[i].d.get("encounter").clone();
        let announce = if enc.get("announce").truthy() {
            sv(enc.get("announce").get("defeat")).to_string()
        } else {
            String::new()
        };
        w.emit(
            "encounter",
            fields!(npc = i, state = "defeated", announce = announce),
        );
        let rs = ppm(&w.std("RespawnScale"));
        if iv(enc.get("respawn")) > 0 && rs > 0 {
            w.npcs[i].respawn_at = Some(w.t + fdiv(iv(enc.get("respawn")) * 100 * rs, PPM));
        }
    }
    if pay {
        rewards(w, i);
    }
}

fn rewards(w: &mut World, i: usize) {
    let n = &w.npcs[i];
    let total: i64 = n.damage.values().sum();
    if total == 0 {
        return;
    }
    let pids: Vec<i64> = n.damage.keys().copied().collect();
    let count = pids.len() as i64;
    let bonus = PPM + 100_000 * (count - 1).min(3);
    let d = n.d.clone();
    let r = d.get("rewards");
    let xs = ppm(&w.std("XpScale"));
    for &pid in &pids {
        let level = w.player(pid).map_or(1, |p| p.level);
        let share = w.npcs[i].damage[&pid] * PPM / total;
        let (base, f) = if r.truthy() && !r.get("xp").is_null() {
            (iv(r.get("xp")), PPM)
        } else {
            let nl = iv(d.get("level"));
            let delta = level - nl;
            (
                10 * nl,
                if delta <= 0 {
                    PPM
                } else {
                    100_000.max(PPM - 90_000 * delta)
                },
            )
        };
        let xp = fdiv(
            fdiv(fdiv(fdiv(base * f, PPM) * share, PPM) * bonus, PPM) * xs,
            PPM,
        );
        if xp > 0 {
            w.emit(
                "xp",
                fields!(pid = pid, npc = i, amount = xp, reason = "kill"),
            );
        }
    }
    loot(w, i, &pids, total);
}

fn loot(w: &mut World, i: usize, pids: &[i64], total: i64) {
    let d = w.npcs[i].d.clone();
    let r = d.get("rewards");
    if !r.truthy() {
        return;
    }
    let lt = w.std_str("LootTable");
    if lt == "off" {
        return;
    }
    let (drops, variant) = if !r.get("loot").is_null() {
        let table = w
            .pack
            .borrow()
            .loot_data
            .get(sv(r.get("loot")))
            .cloned()
            .unwrap_or_default();
        let variant = if lt == "generous" {
            table.get("variants").get("generous").clone()
        } else {
            Value::Null
        };
        (list(table.get("drops")).to_vec(), variant)
    } else {
        (list(r.get("drops")).to_vec(), Value::Null)
    };
    if drops.is_empty() {
        return;
    }
    for &pid in pids {
        let share = w.npcs[i].damage[&pid] * PPM / total;
        let stream = format!("loot:{i}");
        for row in loot_rows(w, pid, share, &drops, &variant, &stream, ("npc", i.v())) {
            w.emit("loot", row);
        }
    }
}

/// One player's rolls of `drops` with `share` (millionths) from `stream`, as
/// `loot` event fields; each names its source `by` (`npc`, or since npc
/// 0.37.0 a host roll's `table`).
fn loot_rows(
    w: &mut World,
    pid: i64,
    share: i64,
    drops: &[Value],
    variant: &Value,
    stream: &str,
    by: (&'static str, Value),
) -> Vec<Vec<(&'static str, Value)>> {
    let vs = |k: &str| {
        if variant.truthy() {
            ppm(variant.get(k))
        } else {
            PPM
        }
    };
    let (cs, ps, crs) = (vs("chance_scale"), vs("points_scale"), vs("credits_scale"));
    let ls = ppm(&w.std("LootScale"));
    let mut rows = Vec::new();
    for dr in drops {
        if share < ppm(dr.get("min_share")) {
            continue;
        }
        let chance = PPM.min(fdiv(fdiv(ppm(dr.get("chance")) * ls, PPM) * cs, PPM));
        let need = chance * 100 / PPM;
        let roll = w.rng.below(stream, 100) + 1;
        let won = roll <= need;
        let mut row = vec![("pid", pid.v()), by.clone()];
        row.extend(fields!(roll = roll, need = need, won = won));
        if !dr.get("points").is_null() {
            let mut amt = fdiv(iv(dr.get("points")) * ps, PPM);
            if sv(dr.get("split")) == "share" {
                amt = fdiv(amt * share, PPM);
            }
            row.extend(fields!(kind = "points", amount = amt));
        } else if !dr.get("credits").is_null() {
            row.extend(fields!(
                kind = "credits",
                amount = fdiv(iv(dr.get("credits")) * crs, PPM)
            ));
        } else {
            row.extend(fields!(
                kind = "item",
                item = dr.get("item").clone(),
                amount = dr.get("count").clone()
            ));
        }
        rows.push(row);
    }
    rows
}

// ---- the per-NPC update

fn whens(d: &Value, with_barks: bool) -> Vec<String> {
    let mut v: Vec<String> = list(d.get("behaviour").get("on"))
        .iter()
        .map(|t| sv(t.get("when")).to_string())
        .collect();
    if with_barks {
        v.extend(
            list(d.get("dialogue").get("barks"))
                .iter()
                .map(|b| sv(b.get("when")).to_string()),
        );
    }
    v
}

fn inside_area(w: &World, area: &Option<String>, pid: i64) -> bool {
    let (x, y) = w.ppos(pid);
    area.as_ref()
        .is_some_and(|a| w.places.inside(a, fdiv(x, 1000), fdiv(y, 1000)))
}

fn update(w: &mut World, i: usize, signals: &[(Option<usize>, String)]) {
    let mut events = std::mem::take(&mut w.npcs[i].events_next);
    for (target, name) in signals {
        if target.is_none() || *target == Some(i) {
            events.push(format!("signal {name}"));
        }
    }
    let t = w.t;
    let d = w.npcs[i].d.clone();
    let beh = d.get("behaviour");
    // threat upkeep, once a second of the NPC's life
    let age = t - w.npcs[i].born;
    if age > 0 && age % 100 == 0 {
        let pids: Vec<i64> = w.npcs[i].threat.iter().map(|(p, _)| *p).collect();
        for pid in pids {
            let near = w.live(pid) && {
                let (x, y) = w.ppos(pid);
                let n = &w.npcs[i];
                dist2(n.x, n.y, x, y) <= sq(NEAR_THREAT_RANGE * 1000)
            };
            let n = &mut w.npcs[i];
            let mut v = threat_get(n, pid).unwrap_or(0);
            if near {
                v += 1000;
            }
            threat_set(n, pid, fdiv(v * 98, 100));
        }
    }
    if w.npcs[i].shield_until.is_some_and(|s| t >= s) {
        w.npcs[i].shield_until = None;
        w.emit("shield", fields!(npc = i, on = false, ms = 0i64));
    }
    let in_return = w.state_kind(i) == "return";
    // aggro
    let ar = iv(beh.get("aggro_radius"));
    if ar > 0 && w.npcs[i].threat.is_empty() && !in_return {
        let mut best: Option<(i64, i64)> = None;
        let freq = iv(d.get("stats").get("freq"));
        for pid in w.living() {
            if w.player(pid).is_some_and(|p| p.freq == freq)
                || w.attitude_for(i, pid) != Attitude::Hostile
            {
                continue;
            }
            let (x, y) = w.ppos(pid);
            let n = &w.npcs[i];
            let d2 = dist2(n.x, n.y, x, y);
            if d2 <= sq(ar * 1000) && best.is_none_or(|b| (d2, pid) < b) {
                best = Some((d2, pid));
            }
        }
        if let Some((_, pid)) = best {
            threat_set(&mut w.npcs[i], pid, 1000);
            social(w, i, pid);
        }
    }
    // encounter trigger
    let enc = d.get("encounter");
    let trigger_area = |w: &World| {
        if sv(enc.get("trigger")) != "command" {
            w.resolve_area(i, enc.get("trigger"))
        } else {
            None
        }
    };
    if !enc.is_null() && w.npcs[i].encounter == Some("idle") {
        let area = trigger_area(w);
        let any_inside = w.living().into_iter().any(|p| inside_area(w, &area, p));
        if any_inside || !w.npcs[i].threat.is_empty() {
            engage(w, i);
        }
    }
    // target
    let live: Vec<(i64, i64)> = w.npcs[i]
        .threat
        .iter()
        .copied()
        .filter(|(p, _)| w.live(*p))
        .collect();
    w.npcs[i].threat = live;
    if !w.npcs[i].threat.is_empty() {
        let top = w.ranked(i)[0];
        let n = &w.npcs[i];
        if n.target.is_none() {
            let n = &mut w.npcs[i];
            n.target = Some(top);
            n.target_switch = t;
            events.push("aggro".into());
            w.emit("aggro", fields!(npc = i, pid = top));
            if !w.npcs[i].engaged && enc.is_null() {
                w.npcs[i].engaged = true;
                w.npcs[i].engage_tick = Some(t);
                let c = w.npcs[i].threat.len() as i64;
                w.rescale(i, c);
                if !list(d.get("phase")).is_empty() && w.npcs[i].phase == 0 {
                    enter_phase(w, i, 1);
                }
            }
        } else if Some(top) != n.target
            && (n.target.is_none_or(|tg| threat_get(n, tg).is_none()) || t - n.target_switch >= 100)
        {
            let cur = n.target.and_then(|tg| threat_get(n, tg)).unwrap_or(-1);
            if threat_get(n, top).unwrap_or(0) > cur {
                let n = &mut w.npcs[i];
                n.target = Some(top);
                n.target_switch = t;
                w.emit("target", fields!(npc = i, pid = top));
            }
        }
        let sc = d.get("scale");
        if (sc.truthy() && sv(sc.get("on")) == "engaged") || (w.npcs[i].engaged && enc.is_null()) {
            let c = w.npcs[i].threat.len() as i64;
            w.rescale(i, c);
        }
    } else if w.npcs[i].target.is_some() {
        w.npcs[i].target = None;
        events.push("no_target".into());
        w.emit("target", fields!(npc = i, pid = Value::Null));
    }
    // encounter wipe
    if !enc.is_null() && w.npcs[i].encounter == Some("engaged") {
        let area = trigger_area(w);
        let alive_in = w.npcs[i]
            .engaged_set
            .iter()
            .any(|p| w.live(*p) && (area.is_none() || inside_area(w, &area, *p)));
        if !alive_in {
            if w.npcs[i].wipe_since.is_none() {
                w.npcs[i].wipe_since = Some(t);
            }
            if t - w.npcs[i].wipe_since.unwrap_or(t) >= iv(enc.get("reset_after")) * 100 {
                reset_encounter(w, i);
                return;
            }
        } else {
            w.npcs[i].wipe_since = None;
        }
    }
    // hp crossings
    let all_whens = whens(&d, true);
    if w.npcs[i].hp != w.npcs[i].hp_prev {
        let n = &w.npcs[i];
        for when in &all_whens {
            if let Some((op, frac)) = hp_event(when)
                && crossed(n.hp_prev, n.hp, n.hp_max, &op, frac)
                && !events.contains(when)
            {
                events.push(when.clone());
            }
        }
        let n = &mut w.npcs[i];
        n.hp_prev = n.hp;
    }
    // player_near / player_far
    let near_count = |w: &World, r: i64| {
        let n = &w.npcs[i];
        w.living()
            .into_iter()
            .filter(|p| {
                let (x, y) = w.ppos(*p);
                dist2(n.x, n.y, x, y) <= sq(r * 1000)
            })
            .count() as i64
    };
    for when in &all_whens {
        let parts: Vec<&str> = when.split_whitespace().collect();
        if matches!(parts.first(), Some(&"player_near" | &"player_far")) {
            let r: i64 = parts[1].parse().unwrap_or(0);
            let count = near_count(w, r);
            let was = *w.npcs[i].near.get(&r).unwrap_or(&0);
            let nn = format!("player_near {r}");
            let nf = format!("player_far {r}");
            if was == 0 && count > 0 && !events.contains(&nn) {
                events.push(nn);
            }
            if was > 0 && count == 0 && !events.contains(&nf) {
                events.push(nf);
            }
        }
    }
    for when in &all_whens {
        let parts: Vec<&str> = when.split_whitespace().collect();
        if matches!(parts.first(), Some(&"player_near" | &"player_far")) {
            let r: i64 = parts[1].parse().unwrap_or(0);
            let c = near_count(w, r);
            w.npcs[i].near.insert(r, c);
        }
    }
    // leash
    let lsh = beh.get("leash");
    if lsh.truthy() && !in_return {
        let n = &w.npcs[i];
        let mut out = false;
        if !lsh.get("radius").is_null()
            && dist2(n.x, n.y, n.home.0, n.home.1) > sq(iv(lsh.get("radius")) * 1000)
        {
            out = true;
        }
        if let Some(area) = w.resolve_area(i, lsh.get("region"))
            && !w.places.inside(&area, fdiv(n.x, 1000), fdiv(n.y, 1000))
        {
            out = true;
        }
        if out {
            events.push("leash".into());
            w.emit("leash", fields!(npc = i));
        }
    }
    // phases and enrage
    check_phase(w, i);
    check_enrage(w, i);
    // timers
    for tr in list(beh.get("on")) {
        let when = sv(tr.get("when"));
        let parts: Vec<&str> = when.split_whitespace().collect();
        let from = sv(tr.get("from"));
        let n = &w.npcs[i];
        if parts.first() == Some(&"timer")
            && (from == n.state || from == "*")
            && t - n.state_tick == fdiv(parts[1].parse::<i64>().unwrap_or(0), 10)
        {
            events.push(when.to_string());
        }
    }
    // transitions: the first entry, in order, whose event happened
    let mut switched = false;
    for tr in list(beh.get("on")) {
        let (from, when, to) = (sv(tr.get("from")), sv(tr.get("when")), sv(tr.get("to")));
        let n = &w.npcs[i];
        if (from == n.state || from == "*") && events.iter().any(|e| e == when) && to != n.state {
            enter_state(w, i, to, when);
            switched = true;
            break;
        }
    }
    if !switched && events.iter().any(|e| e == "hit") && w.npcs[i].hit_from.is_some() {
        start_reaction(w, i);
    }
    barks(w, i, &events);
    if !w.npcs[i].alive {
        return;
    }
    skills(w, i);
    if w.npcs[i].alive {
        movement(w, i);
    }
}

fn script_behaviour(w: &mut World, i: usize) {
    if let Some(st) = w.state_def(i)
        && sv(st.get("kind")) == "script"
    {
        w.emit(
            "script",
            fields!(npc = i, r#fn = st.get("fn").clone(), call = "behaviour"),
        );
        if let Some(e) = w.events.last_mut() {
            for f in &mut e.fields {
                if f.0 == "r#fn" {
                    f.0 = "fn";
                }
            }
        }
    }
}

fn enter_state(w: &mut World, i: usize, to: &str, why: &str) {
    let from = w.npcs[i].state.clone();
    w.emit(
        "state",
        vec![
            ("npc", i.v()),
            ("from", from.v()),
            ("to", to.v()),
            ("why", why.v()),
        ],
    );
    let t = w.t;
    let n = &mut w.npcs[i];
    n.state = to.to_string();
    n.state_tick = t;
    n.patrol = Patrol {
        i: 0,
        dir: 1,
        wait_until: None,
        done: false,
    };
    n.wander_goal = None;
    n.orbit_k = None;
    n.dash_done = false;
    n.state_move = None;
    n.react = None;
    n.hit_from = None;
    // npc 0.30.0: a taken transition ends a host move_to's move or hold
    n.host_move = None;
    script_behaviour(w, i);
    if w.state_kind(i) == "return" {
        let n = &mut w.npcs[i];
        n.threat.clear();
        n.target = None;
        n.run = None;
        n.bg_runs.clear();
    }
}

fn engage(w: &mut World, i: usize) {
    let enc = w.npcs[i].d.get("encounter").clone();
    let t = w.t;
    {
        let n = &mut w.npcs[i];
        n.encounter = Some("engaged");
        n.engaged = true;
        n.engage_tick = Some(t);
    }
    let area = if sv(enc.get("trigger")) != "command" {
        w.resolve_area(i, enc.get("trigger"))
    } else {
        None
    };
    let mut set: BTreeSet<i64> = w
        .living()
        .into_iter()
        .filter(|p| area.is_none() || inside_area(w, &area, *p))
        .collect();
    set.extend(w.npcs[i].threat.iter().map(|(p, _)| *p));
    for &pid in &set {
        if threat_get(&w.npcs[i], pid).is_none() {
            threat_set(&mut w.npcs[i], pid, 1000);
        }
    }
    w.npcs[i].engaged_set = set.clone();
    let announce = if enc.get("announce").truthy() {
        sv(enc.get("announce").get("engage")).to_string()
    } else {
        String::new()
    };
    let players: Vec<Value> = set.iter().map(|p| Value::Int(*p)).collect();
    w.emit(
        "encounter",
        fields!(
            npc = i,
            state = "engaged",
            players = players,
            lock = enc.get("lock").clone(),
            announce = announce
        ),
    );
    w.rescale(i, set.len() as i64);
    if !list(w.npcs[i].d.get("phase")).is_empty() && w.npcs[i].phase == 0 {
        enter_phase(w, i, 1);
    }
}

fn reset_encounter(w: &mut World, i: usize) {
    let enc = w.npcs[i].d.get("encounter").clone();
    let announce = if enc.get("announce").truthy() {
        sv(enc.get("announce").get("reset")).to_string()
    } else {
        String::new()
    };
    w.emit(
        "encounter",
        fields!(npc = i, state = "resetting", announce = announce),
    );
    w.reset_npc(i);
    let n = &mut w.npcs[i];
    (n.x, n.y) = n.home;
    n.encounter = Some("idle");
    let hp = n.hp;
    w.emit("encounter", fields!(npc = i, state = "idle", hp = hp));
}

// ---- phases

fn current_phase(n: &Npc) -> Option<Value> {
    if n.phase == 0 {
        return None;
    }
    list(n.d.get("phase")).get(n.phase - 1).cloned()
}

fn enter_phase(w: &mut World, i: usize, k: usize) {
    let d = w.npcs[i].d.clone();
    let ph = list(d.get("phase"))[k - 1].clone();
    let old = current_phase(&w.npcs[i]);
    w.npcs[i].phase = k;
    w.npcs[i].phase_start = w.t;
    w.emit(
        "phase",
        fields!(
            npc = i,
            phase = k,
            id = ph.get("id").clone(),
            banner = ph.get("banner").clone()
        ),
    );
    let mut steps: Vec<Value> = old
        .as_ref()
        .map(|o| list(o.get("on_exit")).to_vec())
        .unwrap_or_default();
    let length = if steps.is_empty() {
        0
    } else {
        steps
            .iter()
            .map(|s| iv(s.get("at_ms")))
            .max()
            .unwrap_or(0)
            .max(0)
            + 10
    };
    for s in list(ph.get("on_enter")) {
        let mut s2 = s.clone();
        s2.set("at_ms", Value::Int(iv(s.get("at_ms")) + length));
        steps.push(s2);
    }
    if w.npcs[i].run.is_some() {
        w.npcs[i].freed_at = w.t;
    }
    w.npcs[i].run = None;
    w.npcs[i].cycle_i = 0;
    let st = ph.get("state");
    if !st.is_null() && sv(st) != w.npcs[i].state {
        enter_state(w, i, sv(st), &format!("phase {k}"));
    }
    if !steps.is_empty() {
        start_sequence(w, i, &steps);
    }
    w.npcs[i].mv = None;
    let pk = format!("phase {k}");
    if !w.npcs[i].events_next.contains(&pk) {
        w.npcs[i].events_next.push(pk);
    }
}

fn check_phase(w: &mut World, i: usize) {
    let n = &w.npcs[i];
    let Some(ph) = current_phase(n) else { return };
    if n.phase >= list(n.d.get("phase")).len() {
        return;
    }
    let mut done = false;
    if !ph.get("until_hp").is_null()
        && (n.hp as i128 * PPM as i128) <= ppm(ph.get("until_hp")) as i128 * n.hp_max as i128
    {
        done = true;
    }
    if !ph.get("until_ms").is_null() && (w.t - n.phase_start) * 10 >= iv(ph.get("until_ms")) {
        done = true;
    }
    if !ph.get("until_parts").is_null()
        && list(ph.get("until_parts"))
            .iter()
            .all(|p| n.parts.get(sv(p)).is_some_and(|s| s.destroyed))
    {
        done = true;
    }
    if done {
        let k = n.phase + 1;
        enter_phase(w, i, k);
    }
}

fn check_enrage(w: &mut World, i: usize) {
    let n = &w.npcs[i];
    let en = n.d.get("enrage").clone();
    let Some(et) = n.engage_tick else { return };
    if !en.truthy() || !n.engaged {
        return;
    }
    let el = fdiv(w.t - et, 100);
    if !en.get("hard_at").is_null() && el >= iv(en.get("hard_at")) && n.enrage != Some("hard") {
        w.npcs[i].enrage = Some("hard");
        w.npcs[i].run = None;
        w.emit("enrage", fields!(npc = i, stage = "hard"));
    } else if !en.get("soft_at").is_null() && el >= iv(en.get("soft_at")) && n.enrage.is_none() {
        w.npcs[i].enrage = Some("soft");
        w.emit("enrage", fields!(npc = i, stage = "soft"));
    }
}

// ---- barks

fn barks(w: &mut World, i: usize, events: &[String]) {
    let d = w.npcs[i].d.clone();
    let dlg = d.get("dialogue");
    if !dlg.truthy() {
        return;
    }
    for (k, b) in list(dlg.get("barks")).iter().enumerate() {
        if !events.iter().any(|e| e == sv(b.get("when"))) {
            continue;
        }
        let n = &w.npcs[i];
        if w.t - n.last_bark < 2000
            || w.t - *n.bark_last.get(&k).unwrap_or(&NEVER) < iv(b.get("every_s")) * 100
        {
            continue;
        }
        let lines = list(b.get("lines"));
        let line = lines[w.rng.below(&format!("bark:{i}"), lines.len() as i64) as usize].clone();
        let n = &w.npcs[i];
        let mut to: Vec<i64> = w
            .living()
            .into_iter()
            .filter(|p| {
                let (x, y) = w.ppos(*p);
                dist2(n.x, n.y, x, y) <= sq(BARK_RANGE * 1000)
            })
            .collect();
        to.sort();
        w.npcs[i].last_bark = w.t;
        w.npcs[i].bark_last.insert(k, w.t);
        let to: Vec<Value> = to.into_iter().map(Value::Int).collect();
        w.emit("bark", fields!(npc = i, text = line, to = to));
        break;
    }
}

// ---- skills

fn skill_def(n: &Npc, sid: &str) -> Option<Value> {
    list(n.d.get("skill"))
        .iter()
        .find(|s| sv(s.get("id")) == sid)
        .cloned()
}

fn schedule(steps: &[Value], repeat: i64, gap_ms: i64) -> (Vec<Item>, i64) {
    let end = |s: &Value| match sv(s.get("do")) {
        "emit" => iv(s.get("at_ms")) + (iv(s.get("shots")) - 1) * iv(s.get("every_ms")),
        "telegraph" => iv(s.get("at_ms")) + iv(s.get("ms")),
        _ => iv(s.get("at_ms")),
    };
    let length = steps.iter().map(end).max().unwrap_or(0);
    let mut items: Vec<(i64, usize, Item)> = Vec::new();
    for r in 0..repeat {
        let base = r * (length + gap_ms);
        for (k, s) in steps.iter().enumerate() {
            let rc = Rc::new(s.clone());
            if sv(s.get("do")) == "emit" {
                for v in 0..iv(s.get("shots")) {
                    let ms = base + iv(s.get("at_ms")) + v * iv(s.get("every_ms"));
                    items.push((
                        ms,
                        k,
                        Item {
                            ms,
                            step: rc.clone(),
                            volley: v,
                        },
                    ));
                }
            } else {
                let ms = base + iv(s.get("at_ms"));
                items.push((
                    ms,
                    k,
                    Item {
                        ms,
                        step: rc,
                        volley: 0,
                    },
                ));
            }
        }
    }
    items.sort_by_key(|e| (e.0, e.1));
    let total = repeat * length + (repeat - 1) * gap_ms;
    (items.into_iter().map(|e| e.2).collect(), total)
}

fn start_sequence(w: &mut World, i: usize, steps: &[Value]) {
    let (items, total) = schedule(steps, 1, 0);
    w.npcs[i].seq = Some(Run {
        start: w.t,
        items,
        next: 0,
        end: w.t + fdiv(total, 10),
        skill: None,
        held: None,
        pid: None,
    });
}

#[derive(Clone, Copy, PartialEq)]
enum Slot {
    Main,
    Seq,
    Bg(usize),
}

fn start_skill(w: &mut World, i: usize, sk: &Value, background: bool) {
    start_skill_for(w, i, sk, background, None);
}

/// Starts skill `sk`, for a host `use_skill`'s `pid` when given (npc 0.30.0).
fn start_skill_for(w: &mut World, i: usize, sk: &Value, background: bool, pid: Option<i64>) {
    let (items, total) = schedule(
        list(sk.get("steps")),
        iv(sk.get("repeat")),
        iv(sk.get("repeat_gap_ms")),
    );
    let id = sv(sk.get("id")).to_string();
    let run = Run {
        start: w.t,
        items,
        next: 0,
        end: w.t + fdiv(total, 10),
        skill: Some(id.clone()),
        held: None,
        pid,
    };
    let rate = w.rate(i);
    let cd = w.t + iv(sk.get("cooldown_ms")) * PPM / rate / 10;
    w.npcs[i].cooldown.insert(id.clone(), cd);
    w.emit("skill", fields!(npc = i, skill = id.clone()));
    if background {
        let n = &mut w.npcs[i];
        match n.bg_runs.iter().position(|(k, _)| *k == id) {
            Some(p) => n.bg_runs[p].1 = run,
            None => n.bg_runs.push((id.clone(), run)),
        }
        let p = w.npcs[i]
            .bg_runs
            .iter()
            .position(|(k, _)| *k == id)
            .unwrap_or(0);
        advance(w, i, Slot::Bg(p));
    } else {
        w.npcs[i].run = Some(run);
        advance(w, i, Slot::Main);
        finish_main(w, i);
    }
}

fn finish_main(w: &mut World, i: usize) {
    let n = &w.npcs[i];
    let Some(run) = &n.run else { return };
    if run.next >= run.items.len() && w.t >= run.end {
        let gap = current_phase(n).map_or(0, |ph| iv(ph.get("gap_ms")));
        let rate = w.rate(i);
        let t = w.t;
        let n = &mut w.npcs[i];
        n.gap_until = t + 1 + gap * PPM / rate / 10;
        n.run = None;
        n.freed_at = t;
    }
}

fn slot_run(n: &mut Npc, slot: Slot) -> Option<&mut Run> {
    match slot {
        Slot::Main => n.run.as_mut(),
        Slot::Seq => n.seq.as_mut(),
        Slot::Bg(p) => n.bg_runs.get_mut(p).map(|r| &mut r.1),
    }
}

/// Runs the run's items that are due, with its host `pid` as the target
/// meanwhile (npc 0.30.0).
fn advance(w: &mut World, i: usize, slot: Slot) {
    let pid = slot_run(&mut w.npcs[i], slot).and_then(|r| r.pid);
    w.npcs[i].run_pid = pid;
    advance_run(w, i, slot);
    w.npcs[i].run_pid = None;
}

/// Runs the run's items that are due. The run lives in the NPC, and a step may
/// replace it (a phase change), so it is looked up again after each step.
fn advance_run(w: &mut World, i: usize, slot: Slot) {
    loop {
        let t = w.t;
        let Some(run) = slot_run(&mut w.npcs[i], slot) else {
            return;
        };
        if run.next >= run.items.len() {
            return;
        }
        let item = run.items[run.next].clone();
        if run.start + fdiv(item.ms, 10) > t {
            return;
        }
        let skill = run.skill.clone();
        let start = run.start;
        if sv(item.step.get("do")) == "emit" {
            if !emit(w, i, &item.step, item.volley, skill.as_deref(), slot) {
                // npc 0.16.0: an aimed volley waits for the nose; the rest of the run waits with it
                if let Some(run) = slot_run(&mut w.npcs[i], slot) {
                    run.start += 1;
                    run.end += 1;
                }
                return;
            }
            if let Some(run) = slot_run(&mut w.npcs[i], slot) {
                run.next += 1;
                run.held = None;
            }
            continue;
        }
        run.next += 1;
        run.held = None;
        do_step(w, i, &item.step, skill.as_deref());
        if !w.npcs[i].alive {
            return;
        }
        // the step replaced this run (a new phase, a hard enrage): it is not advanced further here
        match slot_run(&mut w.npcs[i], slot) {
            Some(r) if r.start == start && r.skill == skill => {}
            _ => return,
        }
    }
}

fn ready(w: &mut World, i: usize, sk: &Value) -> bool {
    let id = sv(sk.get("id"));
    if w.t < *w.npcs[i].cooldown.get(id).unwrap_or(&0) {
        return false;
    }
    let Some(tp) = w.target_pos(i) else {
        return false;
    };
    let n = &w.npcs[i];
    let d = isqrt(dist2(n.x, n.y, tp.0, tp.1)) / 1000;
    let range = list(sk.get("range"));
    if !(iv(&range[0]) <= d && d <= iv(&range[1])) {
        return false;
    }
    if !sk.get("when").is_null() && !evaluate(sv(sk.get("when")), &mut npc_ctx(w, i)) {
        return false;
    }
    true
}

fn npc_ctx(w: &mut World, i: usize) -> impl FnMut(&str, &str) -> Cv + '_ {
    move |name: &str, arg: &str| {
        let n = &w.npcs[i];
        match name {
            "hp" => Cv::N(n.hp * PPM / n.hp_max),
            "phase" => Cv::N(n.phase as i64),
            "players" => Cv::N(n.threat.len() as i64),
            "elapsed" => Cv::N(n.engage_tick.map_or(0, |e| fdiv(w.t - e, 100))),
            "part" => Cv::B(n.parts.get(arg).is_some_and(|p| !p.destroyed)),
            "shielded" => Cv::B(n.shield_until.is_some()),
            "enraged" => Cv::B(n.enrage.is_some()),
            "script" => Cv::B(script_condition(w, Some(i), arg)),
            _ => Cv::B(false),
        }
    }
}

fn skills(w: &mut World, i: usize) {
    let t = w.t;
    w.npcs[i].aim_goal = None;
    // npc 0.30.0: a host use_skill waiting whose pid has died or left is
    // dropped, unreported, as on a reset; this comes before the busy drop
    if let Some((_, Some(pid))) = &w.npcs[i].forced
        && !w.live(*pid)
    {
        w.npcs[i].forced = None;
    }
    // one waiting is dropped, as busy, in return or flee or after a hard enrage
    if w.npcs[i].forced.is_some() && forced_blocked(w, i) {
        w.npcs[i].forced = None;
        w.emit(
            "call_refused",
            vec![("do", "use_skill".v()), ("npc", i.v()), ("why", "busy".v())],
        );
    }
    // a running sequence (phase change, part destroyed) goes first
    if w.npcs[i].seq.is_some() {
        advance(w, i, Slot::Seq);
        let n = &mut w.npcs[i];
        if let Some(seq) = &n.seq
            && seq.next >= seq.items.len()
            && t >= seq.end
        {
            n.seq = None;
            n.gap_until = t + 1;
            n.freed_at = t;
        }
        if w.npcs[i].seq.is_some() {
            return;
        }
    }
    let ids: Vec<String> = w.npcs[i].bg_runs.iter().map(|(k, _)| k.clone()).collect();
    for sid in ids {
        let Some(p) = w.npcs[i].bg_runs.iter().position(|(k, _)| *k == sid) else {
            continue;
        };
        advance(w, i, Slot::Bg(p));
        let n = &mut w.npcs[i];
        if let Some(p) = n.bg_runs.iter().position(|(k, _)| *k == sid) {
            let r = &n.bg_runs[p].1;
            if r.next >= r.items.len() && t >= r.end {
                n.bg_runs.remove(p);
            }
        }
    }
    if w.npcs[i].run.is_some() {
        advance(w, i, Slot::Main);
        finish_main(w, i);
        return;
    }
    let free = w.npcs[i].target.is_some() && !matches!(w.state_kind(i).as_str(), "return" | "flee");
    let d = w.npcs[i].d.clone();
    let ph = current_phase(&w.npcs[i]);
    let hard = d.get("enrage").get("hard_skill").clone();
    let hard_on = w.npcs[i].enrage == Some("hard") && hard.truthy();
    if free
        && !hard_on
        && let Some(ph) = &ph
    {
        for sid in list(ph.get("background")) {
            let Some(sk) = skill_def(&w.npcs[i], sv(sid)) else {
                continue;
            };
            let running = w.npcs[i].bg_runs.iter().any(|(k, _)| k == sv(sid));
            if !running && ready(w, i, &sk) {
                start_skill(w, i, &sk, true);
            }
        }
    }
    // npc 0.30.0: a host use_skill, after the background starts; with a pid
    // it needs no target of the NPC's own
    if w.npcs[i].forced.is_some() && forced_skill(w, i) {
        return;
    }
    if !free {
        return;
    }
    if hard_on {
        if let Some(sk) = skill_def(&w.npcs[i], sv(&hard))
            && w.t >= w.npcs[i].gap_until
        {
            start_skill(w, i, &sk, false);
        }
        return;
    }
    if t < w.npcs[i].gap_until {
        return;
    }
    let ids: Vec<String> = match &ph {
        Some(ph) => list(ph.get("skills"))
            .iter()
            .map(|s| sv(s).to_string())
            .collect(),
        None => list(d.get("skill"))
            .iter()
            .map(|s| sv(s.get("id")).to_string())
            .filter(|s| hard.as_str() != Some(s.as_str()))
            .collect(),
    };
    let order = ph
        .as_ref()
        .map_or("weight".to_string(), |p| sv(p.get("order")).to_string());
    if ids.is_empty() {
        return;
    }
    if order == "cycle" {
        let k = w.npcs[i].cycle_i % ids.len();
        if let Some(sk) = skill_def(&w.npcs[i], &ids[k])
            && ready(w, i, &sk)
        {
            w.npcs[i].cycle_i += 1;
            start_skill(w, i, &sk, false);
        }
        return;
    }
    let mut choices = Vec::new();
    for s in &ids {
        if let Some(sk) = skill_def(&w.npcs[i], s)
            && ready(w, i, &sk)
        {
            choices.push(sk);
        }
    }
    if choices.is_empty() {
        return;
    }
    let sk = if order == "random" {
        let k = w.rng.below(&format!("skill:{i}"), choices.len() as i64);
        choices[k as usize].clone()
    } else {
        let total: i64 = choices.iter().map(|s| iv(s.get("weight"))).sum();
        let mut r = w.rng.below(&format!("skill:{i}"), total);
        let mut pick = choices[choices.len() - 1].clone();
        for s in &choices {
            if r < iv(s.get("weight")) {
                pick = s.clone();
                break;
            }
            r -= iv(s.get("weight"));
        }
        pick
    };
    start_skill(w, i, &sk, false);
}

fn do_step(w: &mut World, i: usize, s: &Value, skill: Option<&str>) {
    let skill_v = Value::from(skill.map(String::from));
    match sv(s.get("do")) {
        "telegraph" => {
            let mut targets = if s.get("target").truthy() {
                w.select(i, s.get("target"))
            } else {
                vec![Who::Me]
            };
            targets.truncate(iv(s.get("count")).max(0) as usize);
            let centre = if !s.get("at").is_null() {
                w.resolve_point(i, s.get("at"), &[])
            } else {
                None
            };
            for who in targets {
                let aim = if who != Who::Me {
                    w.aim_pos(i, who)
                } else {
                    None
                };
                let n = &w.npcs[i];
                let rot = if !s.get("angle_deg").is_null() {
                    rot_of_mdeg(n.facing as i64 * 9000 + iv(s.get("angle_deg")) * 1000)
                } else if let Some(a) = aim {
                    rot_toward(a.0 - n.x, a.1 - n.y, n.facing)
                } else {
                    n.facing
                };
                if sv(s.get("tell")) == "face" {
                    w.npcs[i].tell_face = Some(rot);
                }
                let n = &w.npcs[i];
                let (mut cx, mut cy) = centre.unwrap_or((n.x, n.y));
                if sv(s.get("shape")) == "circle"
                    && let Some(a) = aim
                    && s.get("at").is_null()
                {
                    (cx, cy) = a;
                }
                w.npcs[i].last_telegraph = Some(aim.unwrap_or((cx, cy)));
                let arms = iv(s.get("arms")).max(1);
                let rots: Vec<Value> = (0..arms)
                    .map(|a| Value::Int(fmod(rot as i64 + a * 40 / arms, 40)))
                    .collect();
                let f = fields!(
                    npc = i,
                    skill = skill_v.clone(),
                    shape = s.get("shape").clone(),
                    x = fdiv(cx, 1000),
                    y = fdiv(cy, 1000),
                    rot = rots,
                    size = s.get("size").clone(),
                    size2 = s.get("size2").clone(),
                    ms = s.get("ms").clone(),
                    hold_ms = s.get("hold_ms").clone(),
                    safe = s.get("safe").clone()
                );
                w.emit("telegraph", f);
            }
        }
        "emit" => {} // advance fires volleys (npc 0.16.0)
        "move" => {
            let pid = w.npcs[i].run_pid;
            w.npcs[i].mv = Some(Move {
                s: s.clone(),
                fixed: None,
                host_k: None,
                pid,
            });
        }
        d @ ("open" | "close") => {
            let part = sv(s.get("part")).to_string();
            if let Some(p) = w.npcs[i].parts.get_mut(&part) {
                p.active = d == "open";
            }
            w.emit(
                "part",
                fields!(
                    npc = i,
                    part = part,
                    state = if d == "open" { "open" } else { "closed" }
                ),
            );
        }
        "shield" => {
            w.npcs[i].shield_until = Some(w.t + fdiv(iv(s.get("ms")), 10));
            w.emit(
                "shield",
                fields!(npc = i, on = true, ms = s.get("ms").clone()),
            );
        }
        "unshield" => {
            w.npcs[i].shield_until = None;
            w.emit("shield", fields!(npc = i, on = false, ms = 0i64));
        }
        "bricks" => {
            let path = w.resolve_path(i, s.get("at")).unwrap_or_default();
            let p: Vec<Value> = path
                .iter()
                .map(|(x, y)| {
                    Value::List(vec![Value::Int(fdiv(*x, 1000)), Value::Int(fdiv(*y, 1000))])
                })
                .collect();
            w.emit(
                "bricks",
                fields!(npc = i, path = p, ms = s.get("ms").clone()),
            );
        }
        "summon" => {
            let here = (w.npcs[i].x, w.npcs[i].y);
            let at = if !s.get("at").is_null() {
                w.resolve_point(i, s.get("at"), &[])
            } else {
                Some(here)
            };
            let params = s.get("params").as_dict().cloned().unwrap_or_default();
            for _ in 0..iv(s.get("count")) {
                w.spawn_full(
                    sv(s.get("npc")),
                    at.unwrap_or(here),
                    params.clone(),
                    Some(format!("summon{i}")),
                    Some(i),
                    SpawnFrom::Summon(i),
                );
            }
        }
        "say" => w.emit(
            "say",
            fields!(
                npc = i,
                text = s.get("text").clone(),
                to = s.get("to").clone()
            ),
        ),
        "signal" => {
            let name = sv(s.get("name")).to_string();
            w.signals_next.push((None, name.clone()));
            w.emit("signal", fields!(npc = i, name = name));
        }
        "heal" => {
            let n = &w.npcs[i];
            let amt = if !s.get("amount").is_null() {
                iv(s.get("amount"))
            } else {
                ppm(s.get("fraction")) * n.hp_max / PPM
            };
            let before = n.hp;
            let n = &mut w.npcs[i];
            n.hp = n.hp_max.min(n.hp + amt);
            let gained = n.hp - before;
            w.emit("heal", fields!(npc = i, amount = gained));
        }
        "restore" => {
            for pid in list(s.get("parts")) {
                let pid = sv(pid).to_string();
                let p = list(w.npcs[i].d.get("part"))
                    .iter()
                    .find(|x| sv(x.get("id")) == pid)
                    .cloned();
                if let Some(p) = p {
                    w.npcs[i].parts.insert(
                        pid.clone(),
                        PartState {
                            hp: p.get("hp").as_int(),
                            active: p.get("active").truthy(),
                            destroyed: false,
                        },
                    );
                }
                w.emit("part", fields!(npc = i, part = pid, state = "restored"));
            }
        }
        "script" => {
            w.emit("script", vec![("npc", i.v()), ("fn", s.get("fn").clone())]);
        }
        _ => {}
    }
}

fn pt_list(v: Vec<(i64, i64)>) -> Vec<Value> {
    v.into_iter()
        .map(|(x, y)| Value::List(vec![Value::Int(x), Value::Int(y)]))
        .collect()
}

/// How many rotations apart two rotations are, the shorter way.
fn arc_rot(a: usize, b: usize) -> i64 {
    let d = (a as i64 - b as i64).abs() % 40;
    d.min(40 - d)
}

/// npc 0.16.0: where a player will be in 10 ticks at its speed over the last tick.
fn lead_point(w: &World, who: Who, tp: Pt) -> Pt {
    let Who::P(pid) = who else { return tp };
    let Some(p) = w.player(pid) else { return tp };
    if w.t == 0 {
        return tp;
    }
    let (x0, y0) = p.pos(w.t - 1);
    let (x1, y1) = p.pos(w.t);
    let on_map = |v: i64| v.clamp(0, MAP_PX - 1);
    (
        on_map(x1 + 10 * (x1 - x0)) * 1000,
        on_map(y1 + 10 * (y1 - y0)) * 1000,
    )
}

/// One volley (npc 0.16.0): it leaves the nose along the facing, once the
/// facing is within `aim_arc_deg` of its aim; until then it is held (false)
/// and asks to turn.
fn emit(w: &mut World, i: usize, s: &Value, volley: i64, skill: Option<&str>, slot: Slot) -> bool {
    let pattern = sv(s.get("pattern"));
    let pat = if pattern.starts_with("script:") {
        "script"
    } else {
        pattern
    };
    let sk = skill.and_then(|id| skill_def(&w.npcs[i], id));
    let sources: Vec<Option<String>> = match sk.as_ref().map(|sk| list(sk.get("emitters"))) {
        Some(e) if !e.is_empty() => e.iter().map(|x| Some(sv(x).to_string())).collect(),
        _ => vec![None],
    };
    if matches!(pat, "mines" | "repel") {
        for src in sources {
            fire(w, i, s, skill, src.as_deref(), false);
        }
        return true;
    }
    let who_list = if s.get("target").truthy() {
        w.select(i, s.get("target"))
    } else {
        vec![Who::Me]
    };
    let Some(&who) = who_list.first() else {
        return true;
    };
    let lead = match s.get("aim").as_str() {
        Some(a) => a == "lead",
        None => s.get("lead").truthy(),
    };
    let gi = |k: &str| iv(s.get(k));
    let facing = w.npcs[i].facing;
    let goal = if who != Who::Me {
        let Some(mut tp) = w.aim_pos(i, who) else {
            return true;
        };
        if lead {
            tp = lead_point(w, who, tp);
        }
        let n = &w.npcs[i];
        rot_toward(tp.0 - n.x, tp.1 - n.y, n.facing)
    } else if let Some(g) = slot_run(&mut w.npcs[i], slot).and_then(|r| r.held) {
        g
    } else {
        let mut off = if s.get("angle_deg").is_null() {
            0
        } else {
            gi("angle_deg") * 1000
        };
        if pat == "spiral" {
            off += (gi("start_deg") + volley * gi("step_deg")) * 1000;
        } else if pat == "sweep" {
            let sign = if gi("to_deg") >= gi("from_deg") {
                1
            } else {
                -1
            };
            off += (gi("from_deg") + sign * volley * gi("step_deg")) * 1000;
        }
        let g = rot_of_mdeg(facing as i64 * 9000 + off);
        if let Some(r) = slot_run(&mut w.npcs[i], slot) {
            r.held = Some(g);
        }
        g
    };
    if 9 * arc_rot(goal, facing) > gi("aim_arc_deg") {
        let n = &mut w.npcs[i];
        if n.aim_goal.is_none() {
            n.aim_goal = Some(goal);
        }
        return false;
    }
    for src in sources {
        fire(w, i, s, skill, src.as_deref(), who != Who::Me && lead);
    }
    true
}

/// Reports one volley from the nose and charges the budget.
fn fire(w: &mut World, i: usize, s: &Value, skill: Option<&str>, src: Option<&str>, lead: bool) {
    let pattern = sv(s.get("pattern")).to_string();
    let pat = if pattern.starts_with("script:") {
        "script"
    } else {
        pattern.as_str()
    };
    let gi = |k: &str| iv(s.get(k));
    let n = &w.npcs[i];
    let k = n.facing;
    let r = iv(n.d.get("stats").get("radius"));
    let nx = fdiv((n.x + r * ROT[k].0).clamp(0, 16_383_999), 1000);
    let ny = fdiv((n.y + r * ROT[k].1).clamp(0, 16_383_999), 1000);
    let mut f: Vec<(&'static str, Value)> = fields!(
        npc = i,
        skill = Value::from(skill.map(String::from)),
        pattern = pattern.clone(),
        weapon = s.get("weapon").clone(),
        level = s.get("level").clone()
    );
    if let Some(src) = src {
        f.push(("from", src.v()));
    }
    let mut xy = Some((nx, ny));
    let mut at: Option<Vec<(i64, i64)>> = None;
    let mut call: Option<usize> = None;
    let count: i64 = match pat {
        "aimed" | "bomb" | "thor" | "sweep" => 1,
        "spread" | "ring" => gi("count"),
        "spiral" => gi("arms"),
        "rain" => {
            let cols = gi("columns");
            let mut gaps: BTreeSet<i64> = BTreeSet::new();
            while (gaps.len() as i64) < gi("gaps") {
                gaps.insert(w.rng.below(&format!("gaps:{i}"), cols));
            }
            let c = cols - gaps.len() as i64;
            at = Some(vec![(nx, ny); c as usize]);
            xy = None;
            c
        }
        "script" => {
            let name = pattern["script:".len()..].to_string();
            let key = (i, name.clone());
            let c = *w.script_calls.get(&key).unwrap_or(&0);
            w.script_calls.insert(key, c + 1);
            let mut sink = ShotSink::new(w.budget_left(i) as usize);
            if let Err(e) = w.scripts.pattern(&name, i, c, &mut sink) {
                // a failed call fires nothing and reports no emit
                script_error(w, Some(i), &name, e);
                return;
            }
            at = Some(vec![(nx, ny); sink.kept.len()]);
            call = Some(c);
            sink.total as i64
        }
        "mines" => {
            let (c, sp) = (gi("count"), gi("spacing"));
            let layout = sv(s.get("layout")).to_string();
            let tp = if layout == "at" {
                let sel = if s.get("target").truthy() {
                    w.select(i, s.get("target"))
                } else {
                    vec![]
                };
                sel.first().and_then(|who| w.aim_pos(i, *who))
            } else {
                None
            };
            let n = &w.npcs[i];
            let (px, py) = (fdiv(n.x, 1000), fdiv(n.y, 1000));
            at = Some(match layout.as_str() {
                "around" => {
                    if c > 1 {
                        (0..c)
                            .map(|k| {
                                let r = ROT[(40 * k / c) as usize];
                                (px + fdiv(r.0 * sp, 1000), py + fdiv(r.1 * sp, 1000))
                            })
                            .collect()
                    } else {
                        vec![(px, py)]
                    }
                }
                "trail" => {
                    let (bx, by) = ROT[(n.facing + 20) % 40];
                    (0..c)
                        .map(|k| (px + fdiv(bx * sp * k, 1000), py + fdiv(by * sp * k, 1000)))
                        .collect()
                }
                _ => {
                    let tp = tp.unwrap_or((n.x, n.y));
                    (0..c)
                        .map(|_| (fdiv(tp.0, 1000), fdiv(tp.1, 1000)))
                        .collect()
                }
            });
            c
        }
        _ => 0,
    };
    let mut rot: Vec<i64> = if matches!(pat, "mines" | "repel") {
        vec![]
    } else {
        vec![k as i64; count.max(0) as usize]
    };
    if pat == "script" {
        // the shots kept, of the ones the script made
        rot.truncate(at.as_ref().map_or(0, Vec::len));
    }
    // the budget: count the projectiles, and keep the first ones it allows
    let ok = w.budget(i, count);
    let mut dropped = None;
    if ok < count {
        if let Some(a) = &mut at {
            a.truncate(ok as usize);
        }
        rot.truncate(ok as usize);
        dropped = Some(count - ok);
    }
    if let Some((x, y)) = xy {
        f.push(("x", x.v()));
        f.push(("y", y.v()));
    }
    if let Some(a) = at {
        f.push(("at", pt_list(a).v()));
    }
    if let Some(c) = call {
        f.push(("call", c.v()));
    }
    f.push((
        "rot",
        rot.into_iter().map(Value::Int).collect::<Vec<_>>().v(),
    ));
    if lead {
        f.push(("lead", true.v()));
    }
    if let Some(dr) = dropped {
        f.push(("dropped", dr.v()));
    }
    w.emit("emit", f);
}

// ---- movement

/// Step 3.11: the behaviour asks for a heading and a move, and the NPC flies
/// them (npc 0.16.0); with no move asked for it stops (a ship brakes).
fn movement(w: &mut World, i: usize) {
    {
        let n = &mut w.npcs[i];
        n.moved = false;
        n.want_face = None;
        n.want_spin = 0;
    }
    plan(w, i);
    if !w.npcs[i].moved {
        w.fly(i, None, 0);
    }
    let n = &mut w.npcs[i];
    if let Some(r) = &mut n.react {
        r.i += 1;
        if r.i >= REACTION_TICKS {
            n.react = None;
        }
    }
}

fn face_target(w: &mut World, i: usize) {
    if let Some(tp) = w.target_pos(i) {
        let n = &mut w.npcs[i];
        n.want_face = Some(rot_toward(tp.0 - n.x, tp.1 - n.y, n.facing));
    }
}

/// A hit no transition answered: the state's reaction, for [`REACTION_TICKS`] updates.
fn start_reaction(w: &mut World, i: usize) {
    let st = w.state_def(i);
    let kind = st
        .as_ref()
        .and_then(|s| s.get("hit").as_str().map(String::from))
        .unwrap_or_else(|| {
            match w.state_kind(i).as_str() {
                "chase" | "guard" => "turn",
                "wander" | "patrol" => "evade",
                _ => "none",
            }
            .to_string()
        });
    let jink = st
        .as_ref()
        .is_some_and(|s| s.get("evade").as_str() == Some("jink"));
    let n = &mut w.npcs[i];
    let Some((fx, fy)) = n.hit_from.take() else {
        return;
    };
    let kind: &'static str = match kind.as_str() {
        "turn" => "turn",
        "evade" => "evade",
        "flinch" => "flinch",
        _ => return,
    };
    n.react = Some(React {
        kind,
        i: 0,
        from: (fx, fy),
        k: rot_toward(n.x - fx, n.y - fy, n.facing),
        jink,
    });
}

fn plan(w: &mut World, i: usize) {
    let t = w.t;
    if let Some(mut mv) = w.npcs[i].mv.take() {
        // npc 0.30.0: a host use_skill's pid stays the target while its move step resolves
        w.npcs[i].run_pid = mv.pid;
        let done = move_step(w, i, &mut mv);
        w.npcs[i].run_pid = None;
        // a step may have set a new move meanwhile; keep this one only if not done and none was set
        if !done && w.npcs[i].mv.is_none() {
            w.npcs[i].mv = Some(mv);
        }
        return;
    }
    // npc 0.30.0: a host move_to replaces the movement, as a move step does,
    // and holds at its point
    if let Some(((tx, ty), arrived)) = w.npcs[i].host_move {
        let sp = w.speed(i, &Value::Null);
        let there = w.step_toward(i, tx, ty, sp, true);
        if there && !arrived {
            if let Some(hm) = &mut w.npcs[i].host_move {
                hm.1 = true;
            }
            w.emit(
                "arrive",
                fields!(npc = i, x = fdiv(tx, 1000), y = fdiv(ty, 1000)),
            );
        }
        return;
    }
    if let Some(r) = w.npcs[i].react.clone()
        && r.kind != "turn"
    {
        // replaces movement and pauses its progress, waits included
        let n = &mut w.npcs[i];
        if let Some(wu) = &mut n.patrol.wait_until {
            *wu += 1;
        }
        if let Some(ww) = &mut n.wander_wait {
            *ww += 1;
        }
        if r.kind == "evade" {
            let mut k = r.k;
            if r.jink {
                k = if r.i < REACTION_TICKS / 2 {
                    (k + 5) % 40
                } else {
                    (k + 35) % 40
                };
            }
            let sp = w.speed(
                i,
                w.state_def(i)
                    .as_ref()
                    .map_or(&Value::Null, |s| s.get("speed")),
            );
            w.step_rot(i, k, sp);
        }
        return;
    }
    let ph = current_phase(&w.npcs[i]);
    let st = w.state_def(i);
    let kind = st
        .as_ref()
        .map(|s| sv(s.get("kind")).to_string())
        .unwrap_or_default();
    if let Some(ph) = &ph
        && ph.get("move").truthy()
        && kind != "return"
    {
        move_kind(w, i, ph.get("move"));
        return;
    }
    let Some(st) = st else { return };
    let sp = w.speed(i, st.get("speed"));
    match kind.as_str() {
        "patrol" => {
            let Some(path) = w.resolve_path(i, st.get("path")) else {
                return;
            };
            if path.is_empty() || w.npcs[i].patrol.done {
                return;
            }
            if let Some(wu) = w.npcs[i].patrol.wait_until {
                if t < wu {
                    return;
                }
                w.npcs[i].patrol.wait_until = None;
            }
            let k = w.npcs[i].patrol.i as usize;
            let (px, py) = path[k.min(path.len() - 1)];
            let pt = &w.npcs[i].patrol;
            let nxt = pt.i + pt.dir;
            let brake = iv(st.get("wait_ms")) != 0
                || (!(0 <= nxt && nxt < path.len() as i64) && sv(st.get("loop")) != "loop");
            if w.step_toward(i, px, py, sp, brake) {
                let wait = iv(st.get("wait_ms"));
                let pt = &mut w.npcs[i].patrol;
                if wait != 0 {
                    pt.wait_until = Some(t + fdiv(wait, 10));
                }
                let nxt = pt.i + pt.dir;
                if 0 <= nxt && nxt < path.len() as i64 {
                    pt.i = nxt;
                } else if sv(st.get("loop")) == "loop" {
                    pt.i = 0;
                } else if sv(st.get("loop")) == "pingpong" {
                    pt.dir = -pt.dir;
                    pt.i += pt.dir;
                } else {
                    pt.done = true;
                    w.npcs[i].events_next.push("arrived".into());
                }
            }
        }
        "wander" => {
            let Some(area) = w.resolve_area(i, st.get("region")) else {
                return;
            };
            if w.npcs[i].wander_wait.is_some_and(|ww| t < ww) {
                return;
            }
            if w.npcs[i].wander_goal.is_none() {
                let (x, y) = w
                    .places
                    .random_point(&mut w.rng, &format!("wander:{i}"), &area);
                w.npcs[i].wander_goal = Some((x * 1000, y * 1000));
            }
            let g = w.npcs[i].wander_goal.unwrap_or_default();
            if w.step_toward(i, g.0, g.1, sp, true) {
                w.npcs[i].wander_goal = None;
                w.npcs[i].wander_wait = Some(t + fdiv(iv(st.get("pause_ms")), 10));
            }
        }
        "guard" => {
            face_target(w, i);
            if let Some(at) = w.resolve_point(i, st.get("at"), &[]) {
                let n = &w.npcs[i];
                if dist2(n.x, n.y, at.0, at.1) > sq(iv(st.get("radius")) * 1000) {
                    w.step_toward(i, at.0, at.1, sp, true);
                }
            }
        }
        "chase" => {
            let sel = w.select(i, st.get("target"));
            let tp = if sel.is_empty() {
                None
            } else {
                let sel2 = w.select(i, st.get("target"));
                w.aim_pos(i, sel2[0])
            };
            let Some(tp) = tp else { return };
            let n = &mut w.npcs[i];
            n.want_face = Some(rot_toward(tp.0 - n.x, tp.1 - n.y, n.facing));
            let d = isqrt(dist2(n.x, n.y, tp.0, tp.1));
            let keep = list(st.get("keep"));
            let (lo, hi) = (iv(&keep[0]) * 1000, iv(&keep[1]) * 1000);
            let strafe = sv(st.get("strafe"));
            if d > hi {
                w.step_toward(i, tp.0, tp.1, sp, true);
            } else if d < lo {
                w.step_away(i, tp.0, tp.1, sp);
            } else if strafe == "cw" || strafe == "ccw" {
                // npc 0.16.0: circle the target inside the band
                let n = &w.npcs[i];
                let out = rot_toward(n.x - tp.0, n.y - tp.1, n.facing);
                let k = if strafe == "cw" {
                    (out + 10) % 40
                } else {
                    (out + 30) % 40
                };
                w.step_rot(i, k, sp);
            }
        }
        "flee" => {
            if !st.get("to").is_null()
                && let Some(to) = w.resolve_point(i, st.get("to"), &["group"])
            {
                w.step_toward(i, to.0, to.1, sp, true);
                return;
            }
            let sel = w.select(i, st.get("from"));
            let fp = sel.first().and_then(|s| w.aim_pos(i, *s));
            if let Some(fp) = fp {
                w.step_away(i, fp.0, fp.1, sp);
            }
        }
        "follow" => {
            if let Some(m) = w.find_who(i, st.get("who")) {
                let off = list(st.get("offset"));
                let (mx, my) = (w.npcs[m].x, w.npcs[m].y);
                w.step_toward(
                    i,
                    mx + iv(&off[0]) * 1000,
                    my + iv(&off[1]) * 1000,
                    sp,
                    true,
                );
            }
        }
        "escort" => {
            let path = if st.get("path").is_null() {
                None
            } else {
                w.resolve_path(i, st.get("path"))
            };
            match path {
                Some(path) if !path.is_empty() && !w.npcs[i].patrol.done => {
                    let k = (w.npcs[i].patrol.i as usize).min(path.len() - 1);
                    let last = k + 1 >= path.len();
                    if w.step_toward(i, path[k].0, path[k].1, sp, last) {
                        let pt = &mut w.npcs[i].patrol;
                        if (pt.i + 1) < path.len() as i64 {
                            pt.i += 1;
                        } else {
                            pt.done = true;
                        }
                    }
                }
                _ => {
                    if let Some(m) = w.find_who(i, st.get("who")) {
                        let (mx, my) = (w.npcs[m].x, w.npcs[m].y);
                        w.step_toward(i, mx, my, sp, true);
                    }
                }
            }
        }
        "dash" | "warp" => {
            // once per entry into the state, toward a target fixed when it starts
            if !w.npcs[i].dash_done {
                let mut mv = w.npcs[i].state_move.take().unwrap_or(Move {
                    s: st.clone(),
                    fixed: None,
                    host_k: None,
                    pid: None,
                });
                let done = move_step(w, i, &mut mv);
                w.npcs[i].state_move = Some(mv);
                if done {
                    w.npcs[i].dash_done = true;
                }
            }
        }
        "hold" | "orbit" => {
            move_kind(w, i, &st);
        }
        "script" => {
            let el = t - w.npcs[i].state_tick;
            let name = sv(st.get("fn"));
            match w.scripts.behaviour(name, i, el) {
                Ok(Some(wp)) => {
                    let speed = w.speed(i, &Value::from(wp.speed));
                    let (x, y) = (wp.to.0.clamp(0, MAP_PX - 1), wp.to.1.clamp(0, MAP_PX - 1));
                    w.step_toward(i, x * 1000, y * 1000, speed, true);
                }
                Ok(None) => {}
                Err(e) => script_error(w, Some(i), name, e),
            }
        }
        "return" => {
            let home = w.npcs[i].home;
            if w.step_toward(i, home.0, home.1, sp, true) {
                let n = &mut w.npcs[i];
                if st.get("heal").truthy() && n.hp < n.hp_max {
                    n.hp = n.hp_max;
                    n.hp_prev = n.hp;
                    w.emit("heal", fields!(npc = i, amount = 0i64, full = true));
                }
                if !w.npcs[i].events_next.iter().any(|e| e == "home_reached") {
                    w.npcs[i].events_next.push("home_reached".into());
                    w.emit("home", fields!(npc = i));
                }
            }
        }
        _ => {}
    }
}

fn overshoot(w: &World, i: usize, m: &Value, to: Pt) -> Pt {
    if sv(m.get("kind")) == "dash" && m.get("overshoot").truthy() {
        let n = &w.npcs[i];
        let (dx, dy) = (to.0 - n.x, to.1 - n.y);
        let dist = isqrt(dx * dx + dy * dy);
        if dist != 0 {
            let o = iv(m.get("overshoot")) * 1000;
            return (to.0 + tdiv(dx * o, dist), to.1 + tdiv(dy * o, dist));
        }
    }
    to
}

fn move_kind(w: &mut World, i: usize, m: &Value) -> bool {
    let k = sv(m.get("kind")).to_string();
    let sp = w.speed(i, m.get("speed"));
    match k.as_str() {
        "hold" => {
            let face = m.get("face").as_str().unwrap_or("none");
            if face == "target" {
                face_target(w, i);
            } else if face == "spin" && m.get("spin_dps").truthy() {
                w.npcs[i].want_spin = iv(m.get("spin_dps")) * 10;
            }
            if let Some(at) = w.resolve_point(i, m.get("at"), &[]) {
                w.step_toward(i, at.0, at.1, sp, true);
            }
            false
        }
        "orbit" => {
            let Some(c) = w.resolve_point(i, m.get("center"), &[]) else {
                return false;
            };
            let r = iv(m.get("radius"));
            let n = &mut w.npcs[i];
            let ok = *n
                .orbit_k
                .get_or_insert_with(|| rot_toward(n.x - c.0, n.y - c.1, 0));
            let (tx, ty) = (c.0 + ROT[ok].0 * r, c.1 + ROT[ok].1 * r);
            if w.step_toward(i, tx, ty, sp, false) {
                let step = if m.get("dir").as_str().unwrap_or("cw") == "cw" {
                    1
                } else {
                    39
                };
                w.npcs[i].orbit_k = Some((ok + step) % 40);
            }
            false
        }
        "to" | "dash" => {
            let Some(to) = w.resolve_point(i, m.get("to"), &["target", "telegraph", "home"]) else {
                return true;
            };
            let to = overshoot(w, i, m, to);
            w.step_toward(i, to.0, to.1, sp, true)
        }
        "warp" => {
            if let Some(to) = w.resolve_point(i, m.get("to"), &["target", "home"]) {
                let n = &mut w.npcs[i];
                (n.x, n.y) = to;
                (n.vx, n.vy) = (0, 0);
                let (x, y) = (fdiv(n.x, 1000), fdiv(n.y, 1000));
                w.emit("warp", fields!(npc = i, x = x, y = y));
            }
            true
        }
        "path" => {
            let path = w.resolve_path(i, m.get("path")).unwrap_or_default();
            let k = w.npcs[i].move_path_i;
            if k >= path.len() {
                w.npcs[i].move_path_i = 0;
                return true;
            }
            if w.step_toward(i, path[k].0, path[k].1, sp, true) {
                w.npcs[i].move_path_i = k + 1;
                if k + 1 >= path.len() {
                    w.npcs[i].move_path_i = 0;
                    return true;
                }
            }
            false
        }
        _ => true,
    }
}

fn move_step(w: &mut World, i: usize, mv: &mut Move) -> bool {
    let s = mv.s.clone();
    let kind = sv(s.get("kind"));
    if mv.fixed.is_none() && matches!(kind, "to" | "dash") {
        let Some(to) = w.resolve_point(i, s.get("to"), &["target", "telegraph", "home"]) else {
            return true;
        };
        mv.fixed = Some(overshoot(w, i, &s, to));
    }
    if matches!(kind, "to" | "dash") {
        let f = mv.fixed.unwrap_or_default();
        let sp = w.speed(i, s.get("speed"));
        return w.step_toward(i, f.0, f.1, sp, true);
    }
    if let Some(k) = mv.host_k {
        // a host path, by its own point index
        let path = w.resolve_path(i, s.get("path")).unwrap_or_default();
        let Some(&(x, y)) = path.get(k) else {
            return true;
        };
        let sp = w.speed(i, s.get("speed"));
        if w.step_toward(i, x, y, sp, true) {
            mv.host_k = Some(k + 1);
            return k + 1 >= path.len();
        }
        return false;
    }
    move_kind(w, i, &s)
}

// ---- dialogue

impl World {
    /// The pack of NPC `i`'s file ([`WorldOptions::file_packs`]).
    fn npc_pack(&self, i: usize) -> String {
        let id = self.npcs.get(i).map_or("", |n| n.id.as_str());
        self.file_packs
            .get(&format!("server/npcs/{id}.npc.toml"))
            .unwrap_or(&self.pack_id)
            .clone()
    }

    /// The key of title `id` of pack `pack` (npc 0.41.0): bare for the
    /// world's own pack, `<pack>:<id>` for another, as that pack's quest
    /// grants it.
    fn title_key(&self, pack: &str, id: &str) -> String {
        if pack == self.pack_id {
            id.to_string()
        } else {
            format!("{pack}:{id}")
        }
    }

    /// The key of flag `flag` of pack `pack`: bare for the world's own
    /// pack, `<pack>/<flag>` for another.
    fn flag_key(&self, pack: &str, flag: &str) -> String {
        if pack == self.pack_id {
            flag.to_string()
        } else {
            format!("{pack}/{flag}")
        }
    }
}

/// A dialogue condition's player terms, for player `pid` talking to NPC `i`:
/// a bare faction and flag are the NPC's pack's.
fn player_ctx<'a>(w: &'a mut World, pid: i64, i: usize) -> impl FnMut(&str, &str) -> Cv + 'a {
    let pack_id = w.npc_pack(i);
    move |name: &str, arg: &str| {
        let flag = w.flag_key(&pack_id, arg);
        let Some(p) = w.players.iter().find(|p| p.pid == pid) else {
            return Cv::B(false);
        };
        match name {
            "level" => Cv::N(p.level),
            "ship" => Cv::N(p.ship),
            "items" => Cv::N(*p.items.get(arg).unwrap_or(&0)),
            "standing" => {
                let key = if arg.contains('/') {
                    arg.to_string()
                } else {
                    format!("{pack_id}/{arg}")
                };
                Cv::N(*p.standing.get(&key).unwrap_or(&0))
            }
            "flag" => Cv::B(p.flags.contains(&flag)),
            "title" => Cv::B(p.titles.contains(&w.title_key(&pack_id, arg))),
            "world" => Cv::B(w.world_flags.contains(arg)),
            "quest" => Cv::S(p.quests.get(arg).cloned().unwrap_or_else(|| "none".into())),
            "script" => Cv::B(script_condition(w, None, arg)),
            _ => Cv::B(false),
        }
    }
}

fn subst(w: &World, i: usize, pid: i64, text: &str) -> String {
    let d = &w.npcs[i].d;
    let p = w.player(pid);
    text.replace("$greeting", sv(d.get("dialogue").get("greeting")))
        .replace("$player", p.map_or("", |p| p.name.as_str()))
        .replace("$level", &p.map_or(0, |p| p.level).to_string())
        .replace("$name", sv(d.get("name")))
}

fn send_node(w: &mut World, i: usize, pid: i64, node_id: &str) {
    let d = w.npcs[i].d.clone();
    let nodes = list(d.get("dialogue").get("node"));
    let Some(k) = nodes.iter().position(|nd| sv(nd.get("id")) == node_id) else {
        return;
    };
    let nd = &nodes[k];
    let mut opts = Vec::new();
    for o in list(nd.get("options")) {
        let ok = o.get("if").is_null() || evaluate(sv(o.get("if")), &mut player_ctx(w, pid, i));
        opts.push(Opt {
            text: subst(w, i, pid, sv(o.get("text"))),
            enabled: ok,
            reason: if ok {
                String::new()
            } else {
                sv(o.get("else_text")).to_string()
            },
        });
    }
    let ov: Vec<Value> = opts
        .iter()
        .map(|o| {
            let mut m = BTreeMap::new();
            m.insert("text".to_string(), Value::Str(o.text.clone()));
            m.insert("enabled".to_string(), Value::Bool(o.enabled));
            m.insert("reason".to_string(), Value::Str(o.reason.clone()));
            Value::Dict(m)
        })
        .collect();
    w.npcs[i].dialog.insert(pid, Some(k));
    w.npcs[i].dialog_opts.insert(pid, opts);
    let text = subst(w, i, pid, sv(nd.get("text")));
    w.emit(
        "dialog",
        fields!(npc = i, pid = pid, node = k, text = text, options = ov),
    );
}

fn dialog_open(w: &mut World, i: usize, pid: i64) {
    let Some(n) = w.npcs.get(i) else { return };
    let d = n.d.clone();
    let dlg = d.get("dialogue");
    let alive = w.player(pid).is_some_and(Player::in_world);
    if !n.alive
        || !dlg.truthy()
        || !dlg.get("node").truthy()
        || w.attitude_for(i, pid) == Attitude::Hostile
        || !alive
    {
        return;
    }
    let (x, y) = w.ppos(pid);
    if dist2(n.x, n.y, x, y) > sq(iv(dlg.get("talk_range")) * 1000) || threat_get(n, pid).is_some()
    {
        return;
    }
    send_node(w, i, pid, sv(dlg.get("start")));
}

fn dialog_pick(w: &mut World, i: usize, pid: i64, node: i64, option: i64) {
    let Some(n) = w.npcs.get(i) else { return };
    let held = n.dialog.get(&pid).copied().flatten();
    if !n.alive || held.is_none() || held.map(|h| h as i64) != Some(node) {
        return;
    }
    if option == 255 {
        w.npcs[i].dialog.insert(pid, None);
        return;
    }
    let opts = n.dialog_opts.get(&pid).cloned().unwrap_or_default();
    let d = n.d.clone();
    let nd = list(d.get("dialogue").get("node"))[node as usize].clone();
    if !(0 <= option && (option as usize) < opts.len()) || !opts[option as usize].enabled {
        return;
    }
    let o = list(nd.get("options"))[option as usize].clone();
    w.npcs[i].dialog.insert(pid, None);
    let doing = o.get("do").as_str().map(String::from);
    if let Some(doing) = &doing {
        let mut act = fields!(npc = i, pid = pid, r#do = doing.clone());
        act[2].0 = "do";
        if !o.get("arg").is_null() {
            act.push(("arg", o.get("arg").clone()));
        }
        if !o.get("amount").is_null() {
            act.push(("amount", o.get("amount").clone()));
        }
        if doing == "give_item" || doing == "take_item" {
            act.push(("count", o.get("count").clone()));
        }
        w.emit("action", act);
        let arg = sv(o.get("arg")).to_string();
        let count = iv(o.get("count"));
        let amount = iv(o.get("amount"));
        let pack_id = w.npc_pack(i);
        let flag = w.flag_key(&pack_id, &arg);
        let xs = ppm(&w.std("XpScale"));
        match doing.as_str() {
            "give_xp" => {
                w.emit(
                    "xp",
                    fields!(
                        pid = pid,
                        npc = i,
                        amount = fdiv(amount * xs, PPM),
                        reason = "dialogue"
                    ),
                );
            }
            "signal" => w.signals_next.push((Some(i), arg.clone())),
            _ => {
                if let Some(p) = w.player_mut(pid) {
                    match doing.as_str() {
                        "set_flag" => {
                            p.flags.insert(flag);
                        }
                        "clear_flag" => {
                            p.flags.remove(&flag);
                        }
                        "give_item" => *p.items.entry(arg.clone()).or_insert(0) += count,
                        "take_item" => {
                            let e = p.items.entry(arg.clone()).or_insert(0);
                            *e = 0.max(*e - count);
                        }
                        "standing" => {
                            let e = p.standing.entry(format!("{pack_id}/{arg}")).or_insert(0);
                            *e = (-1000i64).max(1000i64.min(*e + amount));
                        }
                        "start_quest" => {
                            p.quests.insert(arg.clone(), "active".into());
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    if !o.get("go").is_null() {
        send_node(w, i, pid, sv(o.get("go")));
    } else {
        w.emit("dialog_close", fields!(npc = i, pid = pid));
    }
}

/// A polygon place's points.
fn polygon(v: &Value) -> Vec<Pt> {
    list(v)
        .iter()
        .map(|p| (iv(&list(p)[0]), iv(&list(p)[1])))
        .collect()
}

/// Whether `(x, y)` is inside the polygon `ps`, by the even-odd rule.
fn in_polygon(ps: &[Pt], x: i64, y: i64) -> bool {
    let n = ps.len();
    let mut inside = false;
    for i in 0..n {
        let (xi, yi) = ps[i];
        let (xj, yj) = ps[(i + 1) % n];
        if (yi > y) != (yj > y) {
            let lhs = (x - xi) * (yj - yi);
            let rhs = (y - yi) * (xj - xi);
            if if yj > yi { lhs < rhs } else { lhs > rhs } {
                inside = !inside;
            }
        }
    }
    inside
}
