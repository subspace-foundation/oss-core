//! The NPC engine: the `run_npc` operation of the npc page.
//!
//! A [`World`] holds the NPCs of a checked pack and steps them in 10 ms ticks
//! (100 Hz) against the arena's players, writing an event log. Everything is
//! integer arithmetic, and every random choice comes from a named SplitMix64
//! stream of the world's seed, so the same inputs give a bit-identical log on
//! every platform.
//!
//! This is a port of the spec's reference model (`tools/npc_run.py`): where the
//! two could disagree, the model's behaviour is kept.
//!
//! # In a game server
//!
//! [`World::new`] builds a world from a pack and [`WorldOptions`]. Before each
//! [`World::step`] the host tells it where its players are
//! ([`World::set_player`]) and passes its calls ([`World::hit`],
//! [`World::kill`], [`World::reset`], ...); they apply at the start of the
//! step, in call order, as `run_npc`'s script entries do. After it, the host
//! takes the step's events ([`World::take_events`]). A host running several
//! worlds under one limit bounds each one's spawns with [`World::set_room`],
//! or aims places at particular spawns and keeps them for prominent NPCs
//! with [`World::set_spawn_room`], and reads the spawns it refused with
//! [`World::take_waiting`].
//!
//! ```
//! use std::collections::BTreeMap;
//! use oss_npc::engine::{PlayerState, Region, WorldOptions};
//! use oss_npc::{CheckContext, World, parse_pack};
//!
//! let pack = parse_pack([(
//!     "server/npcs/drone.npc.toml".to_string(),
//!     "format = 1\nid = \"drone\"\nname = \"Drone\"\nattitude = \"hostile\"\n\
//!      [stats]\nhp = 100\nship = 3\nspeed = 200\n\
//!      [behaviour]\ninitial = \"w\"\nstates = [ { id = \"w\", kind = \"wander\", region = \"field\" } ]\n"
//!         .to_string(),
//! )]);
//! // an L of tiles: a point in its missing corner is outside
//! let field = Region::from_tile_rects(&[(100, 100, 10, 5), (100, 105, 20, 5)]).unwrap();
//! assert!(!field.contains(115 * 16, 102 * 16));
//! let opts = WorldOptions {
//!     seed: 7,
//!     regions: BTreeMap::from([("field".to_string(), field)]),
//!     ..WorldOptions::default()
//! };
//! let mut world = World::new(&pack, &CheckContext::default(), opts).unwrap();
//! let drone = world.spawn("drone", (1700, 1700), BTreeMap::new()).unwrap();
//! for t in 0..100 {
//!     world.set_player(1, PlayerState {
//!         name: "Pilot".into(), x: 4000, y: 4000, ship: 1, freq: 0, level: 1,
//!         alive: true, present: true,
//!     });
//!     world.step(t);
//!     for event in world.take_events() {
//!         let _ = event.to_json();
//!     }
//! }
//! assert_eq!(world.summary()[drone]["alive"], true);
//! ```

mod host;
mod num;
mod region;
mod shots;
mod world;

pub use host::{
    Attitude, AttitudeOf, AttitudeTo, HostCall, KillMode, MAP_PX, MAX_EVENTS, MAX_HIT_DAMAGE,
    MAX_INPUTS, MAX_SHOT_OFFSET, ModuleSpawner, NpcCallError, NpcMotion, PlayerData, PlayerState,
    ShipFlight, WorldError, WorldOptions, ZoneLimits,
};
pub use num::{PPM, ROT, Rng, fdiv, isqrt, ppm, rot_of_mdeg, rot_toward, tdiv};
pub use oss_sim::{ArenaSettings, ProjectileKind, TileMap};
pub use region::{MAP_TILES, MAX_REGION_RECTS, Region, RegionError, TILE_PX, map_regions};
pub use shots::{Fire, MAX_LAG_TICKS, MAX_PROJECTILES, MAX_SHRAPNEL, TRACK_PX};
pub use world::{
    Event, JsonScripts, Player, Room, SPECTATOR_SHIP, ScriptError, Scripts, Shot, ShotSink,
    SpawnFrom, Waiting, Waypoint, World, run_npc_json,
};
