# oss-npc

NPC packs for SubSpace zones: the pack checker of the npc spec (`check_npc_pack`), with the NPC engine to follow. Pure Rust with no I/O, so it builds to wasm.

```
oss-npc check <pack dir> [--map x.lvl]
```

checks a pack folder (the folder that holds `server/`) and prints its problems. With `--map`, place names are also checked against the map's regions.
