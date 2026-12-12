# oss-npc

NPC packs for SubSpace zones: the pack checker of the npc spec (`check_npc_pack`) and its NPC engine (`run_npc`, a `World` stepped in 10 ms ticks). Pure Rust with no I/O, so it builds to wasm.

```
oss-npc check <pack dir> [--map x.lvl]
oss-npc run <input.json>
```

`check` checks a pack folder (the folder that holds `server/`) and prints its problems. With `--map`, place names are also checked against the map's regions. `run` runs `run_npc` on a JSON input in the form of the spec's conformance vectors and prints the event log and the NPCs' final state.

The engine is deterministic: integer arithmetic only, and every random choice comes from a named stream of the world's seed, so the same inputs give the same event log on every platform. `cargo bench -p oss-npc` measures a tick of 24 NPCs against 20 players.
