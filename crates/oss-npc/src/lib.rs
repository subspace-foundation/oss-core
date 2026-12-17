//! NPC packs for SubSpace zones, as the npc page of the SubSpace extension
//! specs describes them (spec/npc.md).
//!
//! This crate is pure: no I/O and no networking, so it builds to wasm.
//!
//! It takes a pack's files already extracted, as text. Enforcing the pack
//! format's limits on the archive (4 MiB compressed, 256 files, 16 MiB
//! unpacked) is the caller's job; [`NpcPack::within_limits`] checks the last
//! two on extracted files.
//!
//! - [`mod@check`]: `check_npc_pack`, the pack checker. It reads a pack's NPC,
//!   places, rewards, loot, spawner and quest files and reports their problems,
//!   the NPCs and quests that passed, and the settings the pack adds.
//! - [`mod@engine`]: `run_npc`, the NPC engine: a [`World`] stepped in 10 ms ticks,
//!   built from a `run_npc` input or, in a game server, from typed values and
//!   driven by host calls.
//! - [`mod@quest`]: deterministic quests and arena events.
//!
//! ```
//! use oss_npc::{CheckContext, check, parse_pack};
//!
//! let pack = parse_pack([(
//!     "server/npcs/drone.npc.toml".to_string(),
//!     "format = 1\nid = \"drone\"\n".to_string(),
//! )]);
//! let problems = check(&pack, &CheckContext::default());
//! assert_eq!(problems[0].code, "missing_field");
//! ```

#![deny(missing_docs)]

pub mod check;
pub mod engine;
pub mod quest;
mod run_input;
mod value;

pub use check::{
    CheckContext, NpcPack, NpcSummary, PACK_MAX_BYTES, PACK_MAX_FILES, PACK_MAX_UNPACKED, Problem,
    QuestSummary, Report, SettingDecl, Severity, check, check_npc_pack_json, check_report,
    parse_pack, standard_settings,
};
pub use engine::{World, run_npc_json};
pub use value::Value;
