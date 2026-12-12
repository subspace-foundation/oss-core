# oss-npc

NPC packs for SubSpace zones: the pack checker of the npc spec (`check_npc_pack`) and its NPC engine (`run_npc`, a `World` stepped in 10 ms ticks). Pure Rust with no I/O, so it builds to wasm.

```
oss-npc check <pack dir> [--map x.lvl]
oss-npc run <input.json>
```

`check` checks a pack folder (the folder that holds `server/`) and prints its problems. With `--map`, place names are also checked against the map's regions. `run` runs `run_npc` on a JSON input in the form of the spec's conformance vectors and prints the event log and the NPCs' final state.

The engine is deterministic: integer arithmetic only, and every random choice comes from a named stream of the world's seed, so the same inputs give the same event log on every platform. `cargo bench -p oss-npc` measures a tick of 24 NPCs against 20 players.

## Running NPCs in a server

A game server builds a world from typed values and drives it each tick:

- `World::new(&pack, &cx, WorldOptions { .. })` checks the pack and returns the checker's report if it is invalid. The options hold the seed, the zone's limits, setting values, world flags, the map's regions and the zone's scripts.
- Before each `step(t)`, the server calls `set_player` for every player with their position and state, and passes its staff and combat calls: `hit`, `heal`, `kill` (with or without rewards), `reset`, `signal`, `engage` and the dialogue calls. They apply at the start of the next step, in call order, as `run_npc`'s script entries do, so a host replaying an input gets a bit-identical log.
- After each step it calls `take_events`. The log and the queue of host calls are capped (`WorldOptions::max_events`, `max_inputs`), NPCs that died with no respawn are dropped (their index is not reused), and a spawner logs `spawn_refused` once until it spawns again.
- Map regions are sets of 16-pixel tiles: `Region::from_tile_rects`, `Region::from_tiles`, or `map_regions(&level)` for every named eLVL region of a map.
- The `Scripts` trait is the server's Lua. Its documentation gives the contract: determinism, when each call comes, ranges, a per-call budget the implementation enforces, and how failures are logged (`script_error`).
