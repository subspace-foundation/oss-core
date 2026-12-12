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

mod num;
mod world;

pub use num::{PPM, ROT, Rng, fdiv, isqrt, ppm, rot_of_mdeg, rot_toward, tdiv};
pub use world::{Event, JsonScripts, Player, Scripts, Shot, Waypoint, World, run_npc_json};
