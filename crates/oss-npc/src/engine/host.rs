//! The types a host (a game server) uses to build and drive a [`World`].
//!
//! [`World`]: super::World

use std::collections::{BTreeMap, BTreeSet};

use super::region::Region;
use super::world::Scripts;
use crate::check::Report;
use crate::value::Value;

/// The map's size in pixels, each way: positions are clamped to `0..MAP_PX`.
pub const MAP_PX: i64 = 16384;
/// The most damage one hit may do, or one host heal restore: larger values
/// are clamped. A hit with negative damage is refused.
pub const MAX_HIT_DAMAGE: i64 = 1_000_000;
/// The most host calls queued between steps by default
/// ([`WorldOptions::max_inputs`]); later calls are counted in
/// [`World::dropped_inputs`] and dropped.
///
/// [`World::dropped_inputs`]: super::World::dropped_inputs
pub const MAX_INPUTS: usize = 1 << 16;
/// The most events the log holds by default before [`World::take_events`] is
/// called ([`WorldOptions::max_events`]); later events are counted in
/// [`World::dropped_events`] and not kept.
///
/// [`World::take_events`]: super::World::take_events
/// [`World::dropped_events`]: super::World::dropped_events
pub const MAX_EVENTS: usize = 1 << 20;
/// How far a `script:` pattern's shot may be from its emitter, in pixels,
/// each way: larger offsets are clamped.
pub const MAX_SHOT_OFFSET: i64 = 4096;

/// The zone's NPC limits (the npc page's zone limits).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ZoneLimits {
    /// The most NPCs alive in the arena at once (1–64, default 24).
    pub max_per_arena: i64,
    /// The most NPCs alive in the zone (1–256, default 64); the arena's
    /// limit is the lower of the two.
    pub max_per_zone: i64,
    /// The most projectiles one NPC may fire in a second (default 60).
    pub emits_per_npc: i64,
    /// The most projectiles the arena's NPCs may fire in a second (default 160).
    pub emits_per_arena: i64,
}

impl Default for ZoneLimits {
    fn default() -> ZoneLimits {
        ZoneLimits {
            max_per_arena: 24,
            max_per_zone: 64,
            emits_per_npc: 60,
            emits_per_arena: 160,
        }
    }
}

/// One ship's flight settings (npc 0.16.0), in the arena's own units. A ship
/// NPC turns `9 × rotation` millidegrees a tick (400 is 3.6 degrees a tick),
/// gains `thrust` milli-pixels a tick each tick (pixels/10 s per tick), and
/// tops out at `speed` milli-pixels a tick (pixels/10 s), each from the lower
/// of its pair and capped by its own `stats.turn` and `stats.speed`.
///
/// An NPC reads its ship's settings once, when it spawns, from
/// [`WorldOptions::ships`]; [`World::set_arena`] does not refresh them.
/// [`ShipFlight::from_arena`] builds that map from an arena's settings.
///
/// [`World::set_arena`]: super::World::set_arena
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShipFlight {
    /// `InitialRotation`.
    pub initial_rotation: i64,
    /// `MaximumRotation`.
    pub maximum_rotation: i64,
    /// `InitialThrust`.
    pub initial_thrust: i64,
    /// `MaximumThrust`.
    pub maximum_thrust: i64,
    /// `InitialSpeed`.
    pub initial_speed: i64,
    /// `MaximumSpeed`.
    pub maximum_speed: i64,
}

impl Default for ShipFlight {
    /// The values the spec's model uses for a ship whose settings are not given.
    fn default() -> ShipFlight {
        ShipFlight {
            initial_rotation: 400,
            maximum_rotation: 400,
            initial_thrust: 16,
            maximum_thrust: 16,
            initial_speed: 2000,
            maximum_speed: 2000,
        }
    }
}

impl ShipFlight {
    /// The flight settings of one ship of an arena's settings.
    pub fn from_settings(s: &oss_sim::ShipSettings) -> ShipFlight {
        ShipFlight {
            initial_rotation: i64::from(s.initial_rotation),
            maximum_rotation: i64::from(s.maximum_rotation),
            initial_thrust: i64::from(s.initial_thrust),
            maximum_thrust: i64::from(s.maximum_thrust),
            initial_speed: i64::from(s.initial_speed),
            maximum_speed: i64::from(s.maximum_speed),
        }
    }

    /// The eight ships' flight settings of an arena's settings, keyed 1–8.
    pub fn from_arena(a: &oss_sim::ArenaSettings) -> BTreeMap<i64, ShipFlight> {
        (1i64..)
            .zip(a.ships.iter())
            .map(|(k, s)| (k, ShipFlight::from_settings(s)))
            .collect()
    }
}

/// Everything a world needs besides its pack.
pub struct WorldOptions {
    /// The seed of every random stream.
    pub seed: u64,
    /// The pack's id, for standings written without one (default `example.pack`).
    pub pack_id: String,
    /// The pack each pack path belongs to, when the world's pack is several
    /// packs merged: pack path (such as `server/npcs/drone.npc.toml`) to
    /// pack id. A path not in it is `pack_id`'s. An NPC's dialogue keys a
    /// bare faction, flag and title by the pack of the NPC's file
    /// (`server/npcs/<id>.npc.toml`): a standing as `<pack_id>/<faction>`, a
    /// flag bare for `pack_id` and as `<pack_id>/<flag>` for any other pack,
    /// and a title bare for `pack_id` and as `<pack_id>:<id>` for any other
    /// (npc 0.41.0), as that pack's quest grants it, in the player data the
    /// host gives with [`PlayerData`]. An `action` event keeps its bare `arg`
    /// and names the NPC, so the host keys what it mirrors by that NPC's
    /// pack.
    ///
    /// [`PlayerData`]: super::PlayerData
    pub file_packs: BTreeMap<String, String>,
    /// The zone's limits.
    pub zone: ZoneLimits,
    /// The arena's setting values, key → value (keys compare without case).
    pub values: BTreeMap<String, Value>,
    /// The world flags that are set, for `world:` conditions.
    pub world_flags: BTreeSet<String>,
    /// The map's regions, by name.
    pub regions: BTreeMap<String, Region>,
    /// The zone's scripts; `None` answers every call with nothing.
    pub scripts: Option<Box<dyn Scripts>>,
    /// Log each living NPC's position every this many ticks (0: never).
    pub sample_every: i64,
    /// Drop an NPC that died with no respawn at the end of its tick, so a
    /// long-running world holds only the NPCs that can still act (default
    /// true). Its index is not reused.
    pub reap: bool,
    /// The most events the log holds between calls to `take_events`
    /// (default [`MAX_EVENTS`]).
    pub max_events: usize,
    /// The most host calls queued between two steps (default
    /// [`MAX_INPUTS`]).
    pub max_inputs: usize,
    /// Each ship's flight settings, keyed by ship 1–8 (npc 0.16.0), usually
    /// [`ShipFlight::from_arena`]; a ship not given flies with
    /// [`ShipFlight::default`]. Read once, when an NPC spawns: a later
    /// [`World::set_arena`] does not change them.
    ///
    /// [`World::set_arena`]: super::World::set_arena
    pub ships: BTreeMap<i64, ShipFlight>,
}

impl Default for WorldOptions {
    fn default() -> WorldOptions {
        WorldOptions {
            seed: 0,
            pack_id: "example.pack".into(),
            file_packs: BTreeMap::new(),
            zone: ZoneLimits::default(),
            values: BTreeMap::new(),
            world_flags: BTreeSet::new(),
            regions: BTreeMap::new(),
            scripts: None,
            sample_every: 0,
            reap: true,
            max_events: MAX_EVENTS,
            max_inputs: MAX_INPUTS,
            ships: BTreeMap::new(),
        }
    }
}

/// Why a world could not be made.
#[derive(Debug, Clone)]
pub enum WorldError {
    /// The pack has errors; the report lists them.
    InvalidPack(Box<Report>),
    /// The pack id, or one in `file_packs`, is not one (lower-case
    /// letters, digits, `.`, `_`, `-`; 1–64).
    BadPackId,
}

impl std::fmt::Display for WorldError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WorldError::InvalidPack(r) => write!(f, "invalid pack ({} problems)", r.problems.len()),
            WorldError::BadPackId => f.write_str("pack_id must be a pack id"),
        }
    }
}

impl std::error::Error for WorldError {}

/// An NPC's motion after a step (npc 0.16.0), from [`World::motion`]:
/// what a host sends as the NPC's position packet.
///
/// [`World::motion`]: super::World::motion
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NpcMotion {
    /// Position in milli-pixels.
    pub x: i64,
    /// Position in milli-pixels.
    pub y: i64,
    /// Velocity in milli-pixels a tick (pixels/10 s), the engine's own for
    /// the last tick: (0, 0) for a stopped ship and always for a drone.
    pub vx: i64,
    /// Velocity in milli-pixels a tick.
    pub vy: i64,
    /// Facing, a rotation 0–39 (0 up, clockwise).
    pub rot: usize,
    /// Whether the NPC is alive.
    pub alive: bool,
}

/// A player as the host sees them on a tick.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayerState {
    /// The name dialogue shows for `$player`.
    pub name: String,
    /// Position in pixels (clamped to the map).
    pub x: i64,
    /// Position in pixels (clamped to the map).
    pub y: i64,
    /// Ship, 1–8, or 9 while the player is spectating (npc 0.35.0): a
    /// spectator is not in the world, so the engine treats them as dead until
    /// a ship of 1–8, and their `alive` is kept for when they come out.
    pub ship: i64,
    /// Frequency; NPCs ignore players on their own.
    pub freq: i64,
    /// Level, for XP and conditions.
    pub level: i64,
    /// Alive, not dead and waiting to respawn.
    pub alive: bool,
    /// In the arena.
    pub present: bool,
}

/// A player's state that dialogue conditions read and dialogue actions change.
/// The world keeps its own copy: a host that stores these itself sets them
/// here, and reads the `action` events to mirror the changes back.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlayerData {
    /// Flags that are set.
    pub flags: BTreeSet<String>,
    /// Items held, id → count.
    pub items: BTreeMap<String, i64>,
    /// Standings, `pack/key` → value.
    pub standing: BTreeMap<String, i64>,
    /// Titles held.
    pub titles: BTreeSet<String>,
    /// Quest states, quest id → `active`, `done`, ...
    pub quests: BTreeMap<String, String>,
}

/// Whether a staff kill pays the NPC's rewards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KillMode {
    /// XP and loot to the players who damaged it, as a killing hit does.
    Rewards,
    /// No XP and no loot.
    NoRewards,
}

/// An NPC's attitude toward players ([`World::set_attitude`]), as its
/// file's `attitude` is: a hostile NPC aggroes them and will not talk, a
/// friendly one takes no damage from them, a neutral one does neither.
///
/// [`World::set_attitude`]: super::World::set_attitude
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Attitude {
    /// Aggroes the players within its `aggro_radius`, and will not talk.
    Hostile,
    /// Fights back when hit, aggroes no one.
    Neutral,
    /// Takes no damage from the players, aggroes no one.
    Friendly,
}

impl Attitude {
    /// Its name in a pack: `hostile`, `neutral` or `friendly`.
    pub fn name(self) -> &'static str {
        match self {
            Attitude::Hostile => "hostile",
            Attitude::Neutral => "neutral",
            Attitude::Friendly => "friendly",
        }
    }

    /// The attitude a pack names, `None` for any other text.
    pub fn from_name(name: &str) -> Option<Attitude> {
        match name {
            "hostile" => Some(Attitude::Hostile),
            "neutral" => Some(Attitude::Neutral),
            "friendly" => Some(Attitude::Friendly),
            _ => None,
        }
    }
}

/// The NPCs [`World::set_attitude`] changes.
///
/// [`World::set_attitude`]: super::World::set_attitude
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttitudeOf {
    /// The NPC with this index.
    Npc(usize),
    /// Every NPC of this faction, living now: a bare faction is the world's
    /// own pack's ([`WorldOptions::pack_id`]); `<pack_id>/<faction>` names a
    /// pack's in full, as an `npc_attitude` action's faction is keyed.
    Faction(String),
}

/// Whom an attitude [`World::set_attitude`] gives applies to.
///
/// [`World::set_attitude`]: super::World::set_attitude
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttitudeTo {
    /// One player.
    Player(i64),
    /// The players on this frequency.
    Team(i64),
    /// Every player.
    Everyone,
}

/// Why [`World::set_state`], [`World::set_path`] or [`World::set_attitude`]
/// refused a call; a refused call changes nothing.
///
/// [`World::set_state`]: super::World::set_state
/// [`World::set_path`]: super::World::set_path
/// [`World::set_attitude`]: super::World::set_attitude
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum NpcCallError {
    /// No living NPC has that index.
    UnknownNpc,
    /// The NPC's file has no state with that id.
    UnknownState,
    /// No path place has that name.
    UnknownPath,
    /// A duration below 1 tick.
    BadDuration,
    /// A value outside its range: a `say` text not 1–200 bytes, a `damage`
    /// below 1, or a module spawner's `max_alive`, `respawn_s`,
    /// `group_size`, number or a parameter outside the ranges
    /// [`ModuleSpawner`] gives.
    BadValue,
    /// No loot table of the pack has that id (npc 0.37.0).
    UnknownTable,
}

impl std::fmt::Display for NpcCallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            NpcCallError::UnknownNpc => "no living NPC has that index",
            NpcCallError::UnknownState => "the NPC has no state with that id",
            NpcCallError::UnknownPath => "no path place has that name",
            NpcCallError::BadValue => "a value is outside its range",
            NpcCallError::BadDuration => "a duration must be 1 tick or more",
            NpcCallError::UnknownTable => "no loot table of the pack has that id",
        })
    }
}

impl std::error::Error for NpcCallError {}

/// A host call on one NPC, as a server module makes it through the NPC's
/// handle (npc 0.29.0, 0.30.0): see [`World::call`].
///
/// [`World::call`]: super::World::call
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum HostCall {
    /// Enter that state of its `[behaviour]`, as a taken transition does
    /// (`state`, `why` `host`). Refused as `unknown` for a state it lacks.
    SetState(String),
    /// Say `text` (1–200 bytes) to players near it, as a `say` step with
    /// `to = "local"`, with no text tokens replaced.
    Say(String),
    /// Let players join its encounter under way (`true`, as `late_join =
    /// "open"`) or not (`false`, `"locked"`) until it resets or is defeated.
    /// Refused as `unknown` for an NPC with no `[encounter]`.
    SetEncounterOpen(bool),
    /// Put `skill` first for the main slot, at player `pid` when given:
    /// see the spec's `use_skill`. Refused as `unknown` or `busy`.
    UseSkill {
        /// One of its skills, not one a phase runs in the background.
        skill: String,
        /// The run's only target, a living player in the arena.
        pid: Option<i64>,
    },
    /// Fly to the point (`x`, `y` in pixels, each clamped to 0–16383) and
    /// hold there, reported once as `arrive`. Refused as `busy` in a
    /// `return` state.
    MoveTo {
        /// Pixels.
        x: i64,
        /// Pixels.
        y: i64,
    },
    /// Take `amount` (1 or more, taken as at most [`MAX_HIT_DAMAGE`]) from its
    /// body, with no armour, part or phase multiplier (npc 0.37.0). Blocked as
    /// a hit is, and with `pid` by an encounter locked against that player.
    /// With `pid` it is that player's hit (threat, share, `attacked`, `hit`,
    /// social aggro and the kill); with none it gives no threat or share,
    /// raises nothing, and its kill is credited to no one. Reported as `hit`
    /// with `by` `host`; a `pid` not a living player in the arena is refused
    /// as `unknown`.
    ///
    /// [`MAX_HIT_DAMAGE`]: super::MAX_HIT_DAMAGE
    Damage {
        /// 1 or more.
        amount: i64,
        /// The player it is credited to, a living player in the arena.
        pid: Option<i64>,
    },
}

impl HostCall {
    /// The call as a `run_npc` script entry gives it, without `npc` and `tick`.
    pub(super) fn entry(&self) -> crate::value::Value {
        use crate::value::Value;
        let mut d = BTreeMap::new();
        let mut put = |k: &str, v: Value| {
            d.insert(k.to_string(), v);
        };
        match self {
            HostCall::SetState(state) => {
                put("do", "set_state".into());
                put("state", state.as_str().into());
            }
            HostCall::Say(text) => {
                put("do", "say".into());
                put("text", text.as_str().into());
            }
            HostCall::SetEncounterOpen(open) => {
                put("do", "set_encounter_open".into());
                put("open", (*open).into());
            }
            HostCall::UseSkill { skill, pid } => {
                put("do", "use_skill".into());
                put("skill", skill.as_str().into());
                put("pid", (*pid).into());
            }
            HostCall::MoveTo { x, y } => {
                put("do", "move_to".into());
                put("x", (*x).into());
                put("y", (*y).into());
            }
            HostCall::Damage { amount, pid } => {
                put("do", "damage".into());
                put("amount", (*amount).into());
                put("pid", (*pid).into());
            }
        }
        Value::Dict(d)
    }

    /// Whether its values are in range: a `say` text of 1–200 bytes, a
    /// `damage` of 1 or more.
    pub(super) fn in_range(&self) -> bool {
        match self {
            HostCall::Say(text) => (1..=200).contains(&text.len()),
            HostCall::Damage { amount, .. } => *amount >= 1,
            _ => true,
        }
    }
}

/// A module spawner ([`World::spawner_add`], npc 0.31.0): it spawns NPC `id`
/// of the pack at random points in the area `region`, filling to
/// `max_alive` in groups of `group_size` and respawning after `respawn_s`, as
/// a pack spawner does, from its own stream `spawn:m<number>`.
///
/// [`World::spawner_add`]: super::World::spawner_add
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleSpawner {
    /// The module's number for it, 0–2147483647.
    pub number: u64,
    /// An NPC of the pack.
    pub id: String,
    /// An area place: a circle, rect, polygon or region.
    pub region: String,
    /// 1–64.
    pub max_alive: i64,
    /// 0–86400.
    pub respawn_s: i64,
    /// 1–16 (1 is a pack spawner's default).
    pub group_size: i64,
    /// Every parameter of the NPC, each text of 1–64 bytes.
    pub params: BTreeMap<String, String>,
}

impl ModuleSpawner {
    /// The call as a `run_npc` `spawner_add` entry gives it, or `None` if a
    /// value is out of range.
    pub(super) fn entry(&self) -> Option<crate::value::Value> {
        use crate::value::Value;
        let ok = self.number <= crate::run_input::MAX_SPAWNER_NUMBER
            && (1..=64).contains(&self.max_alive)
            && (0..=86_400).contains(&self.respawn_s)
            && (1..=16).contains(&self.group_size)
            && self.params.values().all(|v| (1..=64).contains(&v.len()));
        if !ok {
            return None;
        }
        let mut d = BTreeMap::new();
        d.insert("do".to_string(), Value::from("spawner_add"));
        d.insert("number".to_string(), Value::Int(self.number as i64));
        d.insert("id".to_string(), Value::from(self.id.as_str()));
        d.insert("region".to_string(), Value::from(self.region.as_str()));
        d.insert("max_alive".to_string(), Value::Int(self.max_alive));
        d.insert("respawn_s".to_string(), Value::Int(self.respawn_s));
        d.insert("group_size".to_string(), Value::Int(self.group_size));
        let params = self
            .params
            .iter()
            .map(|(k, v)| (k.clone(), Value::from(v.as_str())))
            .collect();
        d.insert("params".to_string(), Value::Dict(params));
        Some(Value::Dict(d))
    }
}

/// A host call, applied at the start of the next tick.
#[derive(Debug, Clone)]
pub(super) enum HostInput {
    Player(i64, PlayerState),
    Data(i64, PlayerData),
    Remove(i64),
    Hit {
        npc: usize,
        pid: i64,
        part: Option<String>,
        weapon: String,
        damage: i64,
    },
    Heal(usize, i64),
    Kill(usize, Option<i64>, KillMode),
    Reset(usize),
    Signal(Option<usize>, String),
    Engage(usize),
    Open(usize, i64),
    Pick(usize, i64, i64, i64),
    Close(usize, i64, Option<i64>),
    State(usize, String),
    Path(usize, String),
    /// A host call on an NPC (npc 0.29.0, 0.30.0), as a `run_npc` script
    /// entry gives it.
    Call(usize, crate::value::Value),
    /// A module's `spawner_add` or `spawner_stop` (npc 0.31.0), likewise.
    Spawner(crate::value::Value),
    Attitude(AttitudeOf, Attitude, AttitudeTo, Option<i64>),
}
