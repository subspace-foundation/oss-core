# Changelog and API notes

For consumers of `oss-core` (oss-server, oss-client, bots, tools). Newest first. Crates are pre-1.0: names may still change, but changes are listed here.

## Unreleased

### oss-proto (`MirrorHold` takes its pack's hash)

- **Breaking:** `ext::mirror::MirrorHold::new(sha256)` takes the hash of the pack it tracks, and `received(granted, message)` no longer takes one, so a caller cannot check a message against the wrong pack. `MirrorHold::sha256()` gives it back. `MirrorHold` no longer implements `Default`. Nothing outside oss-core used it yet.
- **A hazard for servers granting `pack_http`:** the fallback request decodes as `Message::PackWantNoLocation`, not `PackWant`. A `match` on `Message` whose `PackWant` arm is followed by a wildcard drops it silently, and the client that fell back then never gets its pack. Handle both variants wherever `PACK_WANT` is answered.

### oss-proto (extension-packet 0.21.0: pack mirrors, `PACK_LOCATION` and `PACK_HAVE`)

**Breaking for code that builds `ext::Capabilities` field by field:** it gains `pack_http: bool`. oss-server and oss-client build it that way in places, so whichever change first moves either repo past this commit adds `pack_http: false`, or its own grant logic (oss-server#743, oss-client#25). Code that uses `..Default::default()` needs nothing. `Message::PackWant` is unchanged: the fallback request is its own variant, so existing `PackWant { sha256 }` patterns and constructions keep compiling; a `match` on `Message` already needs a wildcard arm (`#[non_exhaustive]`).

- **`cap::PACK_HTTP` (`0x14`)** and `Capabilities::pack_http`, a flag decoded, encoded and checked in `check_ack` like `pack_cues`.
- **`msg::PACK_LOCATION` (`0x22`)** and `Message::PackLocation(PackLocation { sha256, size, url })`: `size` 1–4194304 and `url` 9–400 bytes passing the mirror URL rules, each field checked as it is read; anything else is `Malformed`, both ways.
- **`msg::PACK_HAVE` (`0x23`)** and `Message::PackHave { sha256 }`.
- **`Message::PackWantNoLocation { sha256 }`**: `PACK_WANT` with `want_flags` bit 0. A `want_flags` byte with only reserved bits decodes as `PackWant`.
- **`ext::mirror`**: `url_ok` (the mirror URL rules, with `URL_MAX` 400 or `REDIRECT_URL_MAX` 2048), `fetch_succeeds` (redirects by `RedirectRule::Native`, `Browser` or `Refuse`, status 200, length and hash; the caller passes its SHA-256), `location_for` (whether a frame is a `PACK_LOCATION` the client acts on), and `MirrorHold`, a server's record of one client and one mirrored pack for arena entry. The constants `MAX_REDIRECTS` (3), `MAX_SIZE`, `FETCH_LIMIT_S` (120), `MIRROR_HOLD_S` (150) and `STALL_MIN_S` (30) are the page's. Nothing here does I/O.
- The vendored extension-packet vectors move to 0.21.0 (subspace-extensions c760ce7): 212 decode, 62 encode, 24 handshake, and the new `pack-location.json` (24) and `mirror-hold.json` (11), all passing; the last two run through `ext::mirror`. The unknown-msg case is now `0x24`, and so is `hud_policy_datagrams`' inline copy. `sha2` is a dev-dependency of oss-proto, for those cases' hashes.

### oss-npc, oss-conformance (npc 0.41.0: merged packs for NPCs)

- **`run_npc` takes `file_packs`** (pack path to pack id), as `run_quest` has since npc 0.36.0. `World::from_json` passes it to `WorldOptions::file_packs`, and a `file_packs` that is not an object of pack ids is `bad_input`, as for `run_quest`.
- **Behaviour change: a dialogue's `title:` condition reads the NPC's pack's title.** For an NPC whose file `WorldOptions::file_packs` gives another pack than `pack_id`, `title: <id>` now checks `<pack_id>:<id>`, the key that pack's quest grants. For `pack_id`'s own NPCs it is bare, as before. A host that already passes `file_packs` and gives players bare titles granted by another pack's quest sees those conditions change; with no `file_packs`, nothing changes. Flags and standing were already keyed by the NPC's pack.
- The vendored npc and quest vectors move to npc 0.41.0 (`vectors::NPC_VECTORS_COMMIT`, subspace-extensions eacaab1, recorded in `vectors/npc-blobs.txt`), byte-identical to the spec's files. Six new `run-dialogue` cases, all passing: `file-packs-dialogue-flags`, `file-packs-dialogue-flag-passed`, `file-packs-dialogue-standing`, `file-packs-dialogue-titles`, and the refusals `file-packs-bad-pack-id` and `file-packs-not-object`. There are 266 `run_npc` cases (was 260), and the ones that run replay identically through the host API (143, was 139). The `run_quest` and `check_npc_pack` cases are unchanged apart from their version. npc 0.40.x (music tracks, for hosts) adds no vectors.

### oss-sim (`Wormholes` and `MotionMap::with_wormholes`)

- **`Wormholes`** holds a map's wormholes as `MotionMap` keeps them, the centre tiles of at most `MotionMap::MAX_WORMHOLES` or a note that there are more. `Wormholes::scan(map)` makes one pass over the map's tiles; `is_empty()` says whether it found none.
- **`MotionMap::with_wormholes(map, &wormholes)`** builds a motion map with no scan, copying the list. Pass the `Wormholes` of the map before bricks were drawn in, and the result is the same as `MotionMap::new` over the bricked map, except where a brick covers a wormhole's tiles. `MotionMap::new` now scans through `Wormholes::scan`.
- Docs: `check_motion` counts bricks as open only when the caller hasn't drawn them into the map.

### oss-proto (bots: a saturating pilot count in `fill`)

- **Fix:** `ext::bots::fill` sums a team's pilots with a saturating add, so a `pilots` list naming a team more than once, with counts adding up past `u32::MAX`, no longer overflows (a panic in debug builds). The team counts as full.
- The bots 0.5.0 entry below also applies to exhaustive patterns: a pattern on `BotEntry` or `BotsMessage::List` with no `..` must name `fill` and `fill_teams`.

### oss-proto (extension-packet 0.20.0, pack-cues 0.1.0: the `CUE` message)

**Breaking for code that builds `ext::Capabilities` field by field:** it gains `pack_cues: bool`. oss-server (`modules/extension.rs` and its level-swap tests) and oss-client (`game/sandbox.rs`, `oss-session`) build it that way, so whichever change first moves either repo past this commit adds `pack_cues: false`, or its own grant logic (oss-server#663, oss-client#644). Code that uses `..Default::default()` needs nothing.

- **`ext::cues`**: `Cue` (`version`, `op`, `kind`, `name`), with `CueOp` (`Play`, `Loop`, `Stop`) and `CueKind` (`Sound`, `Music`). `Cue::decode` and `Cue::encode` read and write a body on their own; `cue_name_ok` and `CUE_NAME_MAX` (64) give the name rule: 1–64 bytes of `a`–`z`, `0`–`9`, `_` and `-`, or empty for a music `stop` only. Each field is checked as it is read, so a bad `version`, `op`, `kind` or `name_len` is `Malformed` even in a body too short for the rest.
- **`msg::CUE` (`0x21`)** and `Message::Cue`. Like `DATA`, it travels on its pack's `pack_idx`: on `CONTROL` it is `BadPackIdx`, both ways.
- **`cap::PACK_CUES` (`0x13`)** and `Capabilities::pack_cues`, a flag decoded, encoded and checked in `check_ack` like `level_file_swap`.
- The vendored extension-packet vectors move to 0.20.0 and the pack-cues vectors are added (subspace-extensions 84745b9): 178 decode, 57 encode, 22 handshake and 26 pack-cues cases, all passing. The unknown-msg case is now `0x22`.

### oss-conformance (npc 0.39.1: more merged-pack banner vectors)

- The vendored npc and quest vectors move to npc 0.39.1 (`vectors::NPC_VECTORS_COMMIT`, subspace-extensions 9b3c072, recorded in `vectors/npc-blobs.txt`). Four new `run_quest` cases check 0.39.0's rule, all passing with no code change: a `title` action's banner in another pack's quest, and three refusals. The refusals are a malformed bare key there (its form is still checked), a full id whose banner pack the merged `uses_banners` lacks, and a file `file_packs` maps to `pack_id` itself (`pack_id`'s own, so not in `CheckContext::foreign_files`). There are 345 `run_quest` cases (was 341), 256 of them accepted; the `run_npc` cases are unchanged apart from their version.

### oss-npc, oss-conformance (npc 0.39.0: the check leaves another pack's bare banner key to the host)

- **`CheckContext::foreign_files`** (a new field; code that builds `CheckContext` with `..CheckContext::default()` needs nothing): the quest files of another pack than the arena's, in a merged pack. A bare banner key in one has only its form checked (`bad_banner`), not resolved against the merged pack's `uses_banners`, since the engine grants it as `<pack_id>:<key>`. A full `<banner pack>/<key>` is checked as before, and a pack checked on its own is unchanged.
- **`quest::Engine::new`** fills it from its input's `file_packs`: every path whose pack is not the input's `pack_id`. Only that input reaches the check, since `set_file_packs` runs after it. A host that passes `banner_packs` to `Engine::new` and merges packs should give `file_packs` in the input too, or another pack's key that only that pack's own `uses_banners` cover is refused as `unknown_banner` or `ambiguous_banner`. A host that passes no `banner_packs` resolves no bare key at check time, and nothing changes for it.
- **For hosts resolving `<pack_id>:<key>`** (npc 0.39.0): when none of that pack's `uses_banners` has the key, or more than one does, it names no banner; grant nothing for that `grant` event.
- The vendored npc and quest vectors move to npc 0.39.0 (`vectors::NPC_VECTORS_COMMIT`, subspace-extensions 4aea42d, recorded in `vectors/npc-blobs.txt`). There are 341 `run_quest` cases (was 337), 255 of them accepted, all passing; the `run_npc` cases are unchanged apart from their version.

### oss-npc, oss-conformance (npc 0.38.0: another pack's quest grants a bare banner key by pack)

**Behaviour change for hosts that call `quest::Engine::set_file_packs`:** a quest from another pack than the input's `pack_id` that grants a banner by a bare key (`grant_banner`, or a `title` action's `banner`) now grants it as `<pack_id>:<key>`, in the `grant` event and in the player's `banners` (and `wearing`, when it is worn at once). The engine no longer resolves that key among the merged pack's `uses_banners`, which are the input's own pack's. A host that calls `set_file_packs` must resolve a `<pack_id>:<key>` banner itself, among that pack's own `uses_banners`, as that pack's install did; it is never a banner pack's id as it stands. The input's own pack's quests still resolve a bare key (`<banner pack>/<key>`, or the bare key when it resolves to nothing), and a full `<banner pack>/<key>` is given as it is. Without `set_file_packs`, nothing changes.

- The vendored npc and quest vectors move to npc 0.38.0 (`vectors::NPC_VECTORS_COMMIT`, subspace-extensions f271960, recorded in `vectors/npc-blobs.txt`), which also brings npc 0.37.1's `host-encounter-close-open-file` (the `set_encounter_open` fix in the 0.37.0 entry below already passes it). There are 337 `run_quest` cases (was 335), 254 of them accepted, and 260 `run_npc` cases (was 259), all passing; all the `run_npc` cases that run replay identically through the host API (139, was 138).

### oss-npc, oss-conformance (npc 0.37.0: a host's damage and a host loot roll)

- **`HostCall::Damage { amount, pid }`** takes `amount` (1 or more, at most `MAX_HIT_DAMAGE`) from an NPC's body, with no armour, part or phase multiplier. It is blocked, as a `hit` with amount 0 and kind `blocked`, by invulnerability, a shield or a friendly attitude; with a `pid`, an encounter locked against that player also blocks it. With a `pid` it counts as that player's hit: threat, damage share, `attacked` and `hit` (the reaction faces the player), social aggro and kill credit. With no `pid` it gives no threat or share and raises no event; its kill has `killer` null, and the players who hit the NPC before are still rewarded. Its `hit` event carries `by: "host"` and `part: null`. A `pid` that isn't a living player in the arena is refused as `unknown`, a dead NPC as `dead`. It may be one of a spawn's calls. An amount below 1 is `NpcCallError::BadValue`.
- **`World::roll_loot(table, pid)`** rolls one of the pack's loot tables for a player now, with the whole share, from the stream `loot:host`, and returns the `loot` events (with `table` in place of `npc`) it also logs. `LootTable`, `LootScale` and the table's `generous` variant apply; with `LootTable` `off` it gives no rows. The player may be dead or spectating. A table the pack lacks is `NpcCallError::UnknownTable` and a `call_refused` event (`do`, `table`, `why` `unknown`), even with `LootTable` `off`.
- **Fix:** a host's `set_encounter_open(false)` now locks an encounter whose file says `late_join = "open"` against players who join after it, for a `hit` as for a damage. Before, such a player could still hit it. The guard now reads only whether the encounter is open now, as the reference model does.
- **`run_npc`** takes `damage` (`npc`, `amount`, optional `pid`) as a script entry or a spawn's call, and `roll_loot` (`table`, `pid`) as a script entry. An amount below 1 is `bad_input`.
- The vendored npc and quest vectors move to npc 0.37.0 (`vectors::NPC_VECTORS_COMMIT`, subspace-extensions dedefb9, recorded in `vectors/npc-blobs.txt`). There are 259 `run_npc` cases (was 242), all passing, and all of the ones that run replay identically through the host API.

### oss-npc, oss-conformance (npc 0.36.0: merged packs name a quest's grants by pack)

**Behaviour change for hosts that call `quest::Engine::set_file_packs`:** a quest from another pack than the input's `pack_id` now grants its titles and looks as `<pack_id>:<id>`, in the `grant` event and in the player's `titles` and `looks`, and its `title:` condition reads them the same way. The input's own pack's titles and looks stay bare, and a banner is still given as it resolves (`<banner pack>/<key>`). A host that mirrors grants should key them by that name. Without `set_file_packs`, nothing changes.

- **`run_quest`** takes `file_packs` (pack path to pack id), as `set_file_packs` gives it; a `file_packs` that isn't an object of pack ids is `bad_input`.
- Flags, standing and `npc_attitude` factions already keyed by the quest's pack; npc 0.36.0 specifies that, and nothing about it changes here.
- NPC dialogue's `title:` condition still reads a bare title (subspace-extensions#482).
- The vendored npc and quest vectors move to npc 0.36.0 (`vectors::NPC_VECTORS_COMMIT`, subspace-extensions bd71dbe, recorded in `vectors/npc-blobs.txt`). There are 335 `run_quest` cases (was 329), all passing; the `run_npc` cases are unchanged apart from their version.

### oss-npc, oss-conformance (npc 0.35.0: spectators at run time)

**Behaviour change for hosts:** a player given ship 9, the spectator ship, in `PlayerState::ship` is now out of the world until a ship of 1–8, whatever `alive` says. Hosts that already give a spectator ship 9 need no change; a host that kept them on their last ship should give 9.

- While spectating, the engine treats a player as dead: no NPC targets, aggroes on or counts them, a hit or a dialogue open from them does nothing, and a `UseSkill` at them is refused as `unknown`. A conversation already held goes on, and its conditions read ship 9.
- Going into spectator mode drops the player from every NPC's threat at once, as a death does, so an NPC switches to its next target in the same tick.
- **`Player::in_world()`**: alive and not spectating.
- **`run_npc`** accepts the `ship_change` script entry (`pid`, `ship` 1–9); a starting ship stays 1–8.
- The vendored npc and quest vectors move to npc 0.35.0 (`vectors::NPC_VECTORS_COMMIT`, subspace-extensions 7306acc, recorded in `vectors/npc-blobs.txt`). There are 242 `run_npc` cases (was 232), all passing; the quest cases are unchanged apart from their spec version.

### oss-npc, oss-conformance (npc 0.29.0–0.32.0: host calls at run time)

**Breaking for exhaustive matches:** `SpawnFrom` has a new variant, so a `match` on it with no `_` arm must add `SpawnFrom::ModuleSpawner(_)`. `NpcCallError` gains `BadValue`; it is `#[non_exhaustive]` already.

The host calls a server module makes through an NPC's handle, as the npc spec's "Host calls at run time" gives them. A call the spec refuses changes nothing and is reported at the step as a `call_refused` event (`do`, `npc` or `number`, `why`: `dead`, `unknown`, `busy` or `limit`); a value out of range is refused at once as `NpcCallError::BadValue`.

- **`World::call(npc, HostCall)`**, applied at the start of the next step, after the calls made before it; an index no NPC has had is ignored. `HostCall` is `#[non_exhaustive]`:
  - `SetState(state)` enters the state as a taken transition does (`state`, `why` `host`);
  - `Say(text)`, 1–200 bytes, is a local `say` event, with no text tokens replaced;
  - `SetEncounterOpen(open)` sets who may join the encounter in place of its `late_join`, until it resets or is defeated, reported as an `encounter` event with `state` and `late_join`;
  - `UseSkill { skill, pid }` puts a skill first for the main slot. It starts on the first tick after the slot frees, once its cooldown is over and it has a target, and its `pid` is the only target of its steps and its `move` step;
  - `MoveTo { x, y }` flies to the point, each coordinate clamped to 0–16383, and holds there, reported once as `arrive`, until another `move_to`, a transition, a reset or a death.
- **`World::spawner_add(&ModuleSpawner)`** and **`World::spawner_stop(number)`**: module spawners. They follow a pack spawner's rules and ranges, draw from their own stream `spawn:m<number>`, run after the pack's in the order added, and are reported to a room as `SpawnFrom::ModuleSpawner(number)`; stopping one drops its spawns from `take_waiting`. At most 32 run at once.
- **`World::spawn_with(id, at, params, group, calls)`**: `World::spawn` with a spawn group, the group a `who = "leader"` reads, and host calls that take effect at once, right after the NPC is made and before its first update. Social aggro still comes from the NPC file's `[behaviour.social]` `group`. Players set since the last step are not there yet, so a `UseSkill` at one is refused as `unknown`. A spawn not made drops its calls.
- **`run_npc`** runs the new script entries (`set_state`, `say`, `set_encounter_open`, `use_skill`, `move_to`, `spawner_add`, `spawner_stop`) and a spawn's `calls`, and checks their forms as npc 0.29.0–0.32.0 say.
- A host reads each NPC's state and phase from `World::summary` (`state`, `phase`), or follows them from the `spawn`, `state` and `phase` events.
- The vendored npc vectors move from npc 0.27.0 to 0.34.0, at the same commit as the quest vectors (`vectors::NPC_VECTORS_COMMIT`, subspace-extensions 2cdd6ee, recorded in `vectors/npc-blobs.txt`). There are 232 `run_npc` cases (was 169) and 200 `check_npc_pack` cases, all passing. The quest vectors' own pin from the entry below (`QUEST_VECTORS_COMMIT`, `vectors/quest-blobs.txt`) is gone again.

### oss-npc, oss-conformance (npc 0.34.0: the record event names its quest)

- **The quest engine's `record` event** is now `{ pid, quest, board, ms, best }`: `quest` is the id of the quest whose action kept the time, as `xp`, `credits` and `loot` already carry. It is attribution only: boards stay shared, one best time per player on each named board, whichever quest or pack keeps it. Additive: a reader that ignores it is unaffected.
- The vendored quest vectors move to npc 0.34.0: 329 cases, 248 accepted and 81 refused, all passing.

### oss-proto (bots 0.5.0: filling teams)

**Breaking for code that builds `BotEntry` or `BotsMessage::List` with literals (add `fill: None` and `fill_teams: false`).** `ext::bots` follows bots 0.5.0's filling teams. 0.4.0 payloads still decode, with `fill` absent and `fill_teams` false, and a 0.4.0 reader ignores the new bit and byte. `Limits` and `room` are unchanged.

- **`BotsMessage::List` gained `fill_teams: bool`** (`flags` bit 3), and **`BotEntry` gained `fill: Option<bool>`**, from the optional `fill` byte after `machine`: how many of the last entries are the zone's fill bots. In one `LIST` either every bot has it or none does, it needs `senses`, and the fill bots come last; encoding refuses anything else as `malformed`, and decoding a `fill` byte larger than the count is `malformed`.
- **`room_with_fill(Limits, FillCount)`**: the limits for one `ADD_REQ` with `FillCount { arena, zone }` of the bots counted being fill bots, which neither `max` nor the refusal counts. `room(l)` is `room_with_fill(l, FillCount::default())`.
- **`fill(fill_teams, bots, fill_bots, matches, pilots, FillLimits)`**: fills an arena's teams up to their match sizes. It returns `Fill { play, actions, add, teams }`: the added bots' placement as `who_plays` gives it, a `FillAction` (`Keep`, `Leave`, `Back` or `Remove`) for each fill bot, the new fill bots per team, and each team's fill bots afterwards. Timing (the 3–15 s join, the 20–60 s removal after stepping aside) is left to the server.
- The bots vectors are now 0.5.1 (`messages.json`, `room.json`, and the new `fill.json`).

### oss-proto (LEVEL_FILE and the level_file_swap capability, extension-packet 0.19.0)

**Breaking for `Capabilities` struct literals (add `level_file_swap: false`).** Nothing else changes for a connection that doesn't offer it.

- **`msg::LEVEL_FILE`** (`0x20`, S2C, control) and **`Message::LevelFile(LevelFile { version, stay, seq, name, action })`**: a live swap or removal of one of the receiver's arena's graphics files. `action` is `LevelFileAction::Swap { sha256, file }` or `LevelFileAction::Remove`. Decoding checks each field as it reads it: a version other than 0, a `stay` or `seq` of 0, an action other than 1 or 2, a `name_len` other than 26, a name that isn't `zlgfx-`, 16 lower-case hex digits and `.lvz`, or a size of 0 or over 8 MiB (`LEVEL_FILE_MAX`) is `malformed`; fewer than `size` bytes of file is `truncated`; trailing bytes are ignored. Encoding refuses the same, and a swap too large for a datagram is `oversize` there (send it in a sized transfer). A body over 65535 bytes also needs the long flag: `Frame::control` sets `long: false`, so set `long: true` on the frame, or encoding returns `oversize` even in a sized transfer. `level_file_name_ok` checks a name.
- **`cap::LEVEL_FILE_SWAP`** (`0x12`) and **`Capabilities::level_file_swap`** (no value), in CAPS, CAPS_ACK and `check_ack`.
- What a client does with a frame (its stays, the kept `seq` per file, the SHA-256 and level file checks, wearing the file) is left to the client.

### oss-npc (host calls for a quest's npc_state, npc_path and npc_attitude)

New calls on `World`, so a host can carry out these quest actions on a live NPC. Each refuses a bad call with an `NpcCallError` (`UnknownNpc`, `UnknownState`, `UnknownPath`, `BadDuration`) and changes nothing; an accepted one applies at the next step, as the other host calls do. A world that gets none of these calls runs as before, and the npc vectors pass unchanged.

- **`World::set_state(npc, state)`**: the living NPC enters a state of its file, as an `on` transition does. A `state` event has `why` `host`, and the state's movement starts again from the beginning. The state it is in already is no change and no event.
- **`World::set_path(npc, path)`**: the living NPC flies along a path place once, at its state's speed, in place of its state's movement, then moves as its state says again. A skill's move, entering a phase, a later `set_path`, and a reset or respawn end it; while it lasts it also takes the place of a phase's ongoing `move`. It keeps its own place along the path, so a phase's or skill's path move goes on from where it was.
- **`World::set_attitude(of, attitude, to, ticks)`**:
  - `of` is `AttitudeOf::Npc(index)` or `AttitudeOf::Faction(name)`. A faction means its living NPCs; a bare faction is the world's own pack's, and `<pack_id>/<faction>` names one pack's, as a quest's `npc_attitude` faction is keyed.
  - `attitude` is `Attitude::{Hostile, Neutral, Friendly}`.
  - `to` is `AttitudeTo::{Player(pid), Team(freq), Everyone}`.
  - `ticks` (1 or more) is a duration, or `None` for no limit; a reset or respawn ends it either way.
  - It takes the place of the file's `attitude` for those players. A hostile NPC aggroes them and won't talk; a friendly one takes no damage from them and forgets its threat on them (a social pull or an encounter's engage can add them again). For each player, the latest attitude that applies to them counts; a new one drops older ones for the same players that it outlasts. A duration as long as `i64::MAX` ticks saturates rather than overflows.

### oss-npc (several packs merged into one world: keys by the writing file's pack)

**Breaking for struct literals (add `file_packs: BTreeMap::new()`).** `WorldOptions` is not `#[non_exhaustive]`, so code that builds one with a struct literal and no `..Default::default()` must add the new field. Nothing else changes for a world or quest engine without the map, and the npc vectors pass unchanged.

- **`WorldOptions::file_packs`**: pack path (such as `server/npcs/drone.npc.toml`) to pack id, for a world whose pack is several packs merged. A path not in it is `pack_id`'s. A value that is not a pack id is `WorldError::BadPackId`. An NPC's dialogue keys a bare faction and flag by the pack of the NPC's file, in its `standing:` and `flag:` conditions and its `standing`, `set_flag` and `clear_flag` actions. A dialogue `action` event keeps its bare `arg` and names the NPC, so a host keys what it mirrors by that NPC's pack.
- **`quest::Engine::set_file_packs(map)`**: the same map for the quest engine, so the `run_quest` input is unchanged. It refuses a value that is not a pack id and changes nothing. A quest keys a bare faction and flag by the pack of its file (`server/quests/<id>.quest.toml`), in its conditions, its `standing`, `set_flag`, `clear_flag` and `unlock` rewards, and the faction of its `npc_attitude` actions. `dialogue_condition` has no quest file, so its bare names are the input's `pack_id`'s.
- **Key forms:**
  - a standing is `<pack_id>/<faction>`, as before;
  - a flag, or an `npc_attitude` faction, of the world's own `pack_id` stays bare, as before;
  - another pack's is `<pack_id>/<name>`, in the player data a host gives and in the events it reads back.
- Quest state is not keyed by the engine: a quest's id is its file's stem, so ids are unique in a merged pack, and a host keys a quest's state by the pack of its file.

### oss-proto (extension-packet 0.18.0: staff levels)

**New on the wire, and breaking for struct literals (add `staff_levels: false`).** `Capabilities` is not `#[non_exhaustive]`, so code that builds one with a struct literal and no `..Default::default()` must add the new field. The spec's `extension-packet` vectors are vendored at 0.18.0 (`decode.json`, `encode.json` and the new `staff-levels.json`) and pass.

- **Msg `0x1F` `STAFF_LEVELS`** (S2C, control): `ext::msg::STAFF_LEVELS` and `Message::StaffLevels(StaffLevels { version, full, entries })`, each entry a `StaffEntry { pid, level }` (`ext::staff_level`: 0 none, 1 mod, 2 smod, 3 sysop). Each field is checked as it is read: a version other than 0, a `full` other than 0 or 1, a level above 3 or a pid twice is `Malformed`, fewer than `count` entries `Truncated`. Encoding refuses the same.
- **Capability `0x11` `staff_levels`**: `ext::cap::STAFF_LEVELS` and the `Capabilities::staff_levels` flag, offered and granted like `hud_layout`; `check_ack` refuses a grant the client did not offer.
- **`split_staff_levels(entries, full, max_frame)`**: the frames for a list within a frame limit, a full first part and then updates. An empty full list is one empty full frame; an empty update is no frame. Send them in reliable datagrams, never a sized transfer.
- **`StaffList`**: the tags a client keeps for its arena (`enter`, `leave`, `apply`, `apply_datagram(bytes, max_frame)` with the session's frame limit, `level`, `tag`, `iter`), and `staff_tag(level)`.
- **Personal pack scope `0x02` `hud_style`** (`ext::personal_scope::HUD_STYLE`, extension-packet 0.15.0) is now known: a `CAPS` keeps it in its `personal_packs` list and a `CAPS_ACK` may grant it. Before, a `CAPS` dropped it as an unknown scope and a `CAPS_ACK` granting it was `Malformed`.

### oss-npc, oss-conformance (npc 0.27.0: ball_lost, the spectator ship, entry kind picks the member)

**Breaking for exhaustive matches:** `quest::Trigger` has a new variant, so a `match` on it with no `_` arm must add `Trigger::BallLost`.

The vendored npc and quest vectors move to npc 0.27.0 (`vectors::NPC_VECTORS_COMMIT`), byte-identical to the spec's files: 321 quest cases, 242 accepted and 79 refused.

- **`Trigger::BallLost { pid, ball }`** and the `run_quest` `ball_lost` entry (`pid`, and `ball` or `arena_ball`, exactly one). A ball's carry ends with no drop: a ball game ended, a ball count lowered, or a ball the zone moves.
  - It ends the ball's carry whoever carries it, and fires no trigger: it meets no `ball_drop` or `ball_goal` goal, and `carried`, a `sustain` and `ball_carry` with `to` stop counting the ball.
  - On a flag's index, or an index no spawn reported, it does nothing.
- **The spectator ship:** a `ship_change` entry or trigger may give `ship` 9, for going into spectator mode. It ends the player's carries, and their `ship` reads 9. A starting ship stays 1 to 8, and 10 is refused.
- **Entry kind picks the member:** a ball entry reads only its `ball` or `arena_ball`, and a flag entry only its `flag` or `arena_flag`. Before, an entry naming a spawned flag by `flag` that also gave a `ball` moved that ball's carry, as the npc 0.26.0 model read it. A stray member's form is still checked.

### oss-npc, oss-conformance (npc 0.26.0: flag_lost, carried per carrier)

**Breaking for exhaustive matches:** `quest::Trigger` has a new variant, so a `match` on it with no `_` arm must add `Trigger::FlagLost`.

The vendored npc and quest vectors move to npc 0.26.0 (`vectors::NPC_VECTORS_COMMIT`), byte-identical to the spec's files: 296 quest cases, 221 accepted and 75 refused.

- **`Trigger::FlagLost { pid, flag }`** and the `run_quest` `flag_lost` entry (`pid`, and `flag` or `arena_flag`, exactly one). A flag's carry ends with no drop: a flag game reset, a game won, or a flag another module takes back.
  - It ends the flag's carry whoever carries it, as a `flag_drop` does.
  - It fires no trigger and meets no `flag_drop` goal; `carried`, a `sustain` and `ball_carry` with `to` stop counting the flag.
  - Naming a spawned ball's index, or an index no spawn reported, it does nothing.
- **`carried`** counts one tick per carrier, however many balls or flags they carry. Before, a player with two counted two seconds a second.
- An arena flag's entry moves only that flag's carry. Before, the carry update read `ball` first, so a `flag_pickup`, `flag_drop` or `flag_lost` giving `arena_flag` and a stray `ball` moved that ball's carry instead. An entry naming a spawned flag by `flag` still moves the carry of a `ball` it also gives, as the npc 0.26.0 model reads it.
- In `run_quest` input, only `arena_ball` and `arena_flag` name the arena's own. A raw `ball` or `flag` index at or past `ARENA_BALL` is an index no spawn reported, and does nothing. The host API still reports the arena's own by `ARENA_BALL + id` and `ARENA_FLAG + id`.

### oss-proto (extension-packet 0.17.0: signed pack entries)

**New on the wire, and breaking for struct literals.** The extension frame knows capability `0x10` `pack_signatures`, and pack entries that carry the pack's signature. The spec's `extension-packet/pack-signatures.json` is vendored and passes.

- New `ext::cap::PACK_SIGNATURES` and the `Capabilities::pack_signatures` flag, offered and granted like `hud_layout`. `check_ack` refuses a grant the client did not offer.
- **`AckPack::signature: Option<PackSignature>`** (`key: [u8; 32]`, `sig: [u8; 64]`): an entry with `pack_flags` bit 2 and its 96 bytes after `pack_idx`, in `CAPS_ACK`, `PACK_LIST` and `PACK_LIST_ADD`.
  - Code that builds an `AckPack` with a struct literal must add `signature: None`.
  - Code that builds a `Capabilities` with a struct literal, and without `..Default::default()`, must add `pack_signatures: false`.
  - Before this, the decoder ignored bit 2 and read a signed entry's 96 bytes as the next entry.
  - A `CAPS_ACK` with a signed entry and no `pack_signatures` grant is `Malformed`, when decoding and when encoding. `PACK_LIST` and `PACK_LIST_ADD` take bit 2 as they find it. An entry cut short is `Truncated`.
- `split_pack_list` and `split_pack_list_add` count a signed entry at its size, 96 bytes more.
- The signature is carried as the publisher made it: verify it against your own trusted keys before relying on it (spec page `pack-format`, "Verifying").

### oss-npc, oss-conformance (npc 0.25.0: the arena's own flags)

**Fix: a host can report the arena's own flags again.** Since npc 0.23.0 a flag report counted only for a flag a `spawn_flag` made, so a host's game flags never reached the quests. The vendored npc and quest vectors move to npc 0.25.0 (`vectors::NPC_VECTORS_COMMIT`), byte-identical to the spec's files.

- **`quest::ARENA_FLAG`** (`ARENA_BALL + 256`): a host reports the arena's own flag `id` (0–255) as `ARENA_FLAG + id` in a `Trigger::FlagPickup` or `FlagDrop`, as it does balls with `ARENA_BALL`. A `run_quest` `arena_flag` entry becomes it.
  - It is always valid, whatever the quests spawned.
  - It fires a flag trigger with no `flag`, and no flag ref names it.
  - Its carrier counts for `ball_carry` with `to`, `sustain` and `carried`, until a drop, death, ship or team change, or leaving.
  - Its indices follow the arena balls', so it is never an arena ball of the same id.
- `run_quest` input: a `flag_pickup` or `flag_drop` entry gives `flag` or `arena_flag`, exactly one, and `arena_flag` is 0–255.

### oss-npc, oss-conformance (npc 0.24.0: an NPC gone without dying)

**New: a host can say an NPC left without dying.** The vendored npc and quest vectors move to npc 0.24.0 (`vectors::NPC_VECTORS_COMMIT`), byte-identical to the spec's files.

**Breaking for exhaustive matches:** `quest::Trigger` has a new variant, so a `match` on it with no `_` arm must add `Trigger::NpcGone`.

- **`quest::Trigger::NpcGone { npc }`** (a `run_quest` `npc_gone` entry, with `instance`): an NPC of a pack id removed without dying, such as one despawned, or one removed right after its spawn. It counts no death and fires no trigger.
  - **With an `Npc::Instance`:** that instance leaves the living as after a death. Its health is no longer read, so the id's health falls back to the others' lowest, or full, crossing nothing. It is no centre for `near`. A `kill` or `npc_death` with it does nothing until an `NpcMove`, or an `NpcHp` above 0, brings it back afresh.
  - **On an id read as one NPC:** its health goes back to full, its position is forgotten, and it is dead for the next death.
  - **Does nothing:** on an id the pack lacks, on an id read by instances but named without one, or on a quest spawn's index.
- `instance` is now allowed on an `npc_gone` entry too.

### oss-npc, oss-conformance (npc 0.23.0: flag reports by index)

**Behaviour change: a flag report must name a flag.** The vendored npc and quest vectors move to npc 0.23.0 (`vectors::NPC_VECTORS_COMMIT`), byte-identical to the spec's files.

- A `flag_pickup` or `flag_drop` (a `Trigger::FlagPickup` or `FlagDrop`, or a `run_quest` entry) whose flag is a spawned ball's index, or an index no spawn has made, does nothing. It fires no trigger and starts or ends no carry. Before, it fired the flag triggers, and could start or end a ball's carry.
- The docs on `quest::ARENA_BALL` and on the ball and flag triggers say which indices a report counts for.
- **Memory:** the indices `spawn_flag` made are kept as merged ranges, so a run of flags takes one entry, not one per flag.

### oss-npc, oss-conformance (npc 0.21.0 to 0.22.1: ball reports by index)

**Behaviour change: a ball report must name a ball.** The vendored npc and quest vectors move to npc 0.22.1 (`vectors::NPC_VECTORS_COMMIT`), byte-identical to the spec's files.

- A `ball_carry`, `ball_drop` or `ball_goal` (a `Trigger::BallCarry`, `BallDrop` or `BallGoal`, or a `run_quest` entry) does nothing in the following cases. It fires no trigger and starts or ends no carry. Before, it fired the ball triggers that have no `ball`.
  - Its ball is the index a `spawn_flag` made (npc 0.21.0).
  - Its ball is an index no spawn has made (npc 0.22.0).
  - Its ball is past the arena's 256 balls.
- The arena's own balls (`quest::ARENA_BALL` + id) still count. A host that reported them by a plain index must use `ARENA_BALL` (npc 0.19.0).
- A flag's pickup and drop still come only from `flag_pickup` and `flag_drop`.

### oss-npc, oss-conformance (npc 0.20.0: several NPCs of one id)

**New: a host can tell several NPCs of one pack id apart.** The vendored npc and quest vectors move to npc 0.20.0 (`vectors::NPC_VECTORS_COMMIT`), byte-identical to the spec's files.

- **`quest::Npc::Instance { id, instance }`**: one NPC of a pack id, by the host's number for it. On `NpcMove`, `NpcHp`, `Kill` and `NpcDeath` the engine keeps each instance's health, position and death apart, and reads the id from all of them:
  - an `npc_hp` trigger reads the lowest health among the living instances;
  - a `near` is near any living instance with a position;
  - each instance's death counts once;
  - an instance brought back starts afresh.

  Once an instance is given for an id, those four triggers naming the id without one do nothing. On other triggers the instance is ignored and the id is used.

  **Breaking for exhaustive matches:** `Npc` has a new variant, so a `match` on it with no `_` arm must add `Npc::Instance`.
- **Memory:** only living instances keep state. Dead numbers are kept as merged ranges, so a host that numbers each spawn afresh holds one range, not an entry per death.
- **Input:** a `run_quest` entry may give `instance` (0–2147483647) only on an `npc_move`, `npc_hp`, `kill` or `npc_death` naming an NPC id; else `bad_input`.
- **Arena balls (npc 0.19.0), tightened:**
  - only ids 0–255 are kept, so no report past them grows memory;
  - `run` reads `arena_ball` only on `ball_carry`, `ball_drop` and `ball_goal` entries.
- **Fix:** a sustained `ball_carry` with `to` reads its `if` once a tick for a carrier of two balls. Before, a `chance` was drawn twice.

### oss-npc, oss-conformance (npc 0.19.0: the arena's own balls)

**Behaviour change: quests follow the arena's own balls, and a lost ball or flag ends its carry.** The vendored npc and quest vectors move to npc 0.19.0 (`vectors::NPC_VECTORS_COMMIT`), byte-identical to the spec's files.

- **`quest::ARENA_BALL`** (`1 << 30`): a host reports the arena's ball `id` as ball index `ARENA_BALL + id` in `Trigger::BallCarry`, `BallDrop` and `BallGoal`. Its carrier counts for `ball_carry` with `to`, `sustain` and `carried`, as a spawned ball's does, and it fires those triggers when they have no `ball`. A `ball` ref never names it. Before, only balls a quest spawned were followed.
- **A carry ends** on a player's death, ship change, team change or leaving the arena, for any ball or flag, with no `ball_drop` or `flag_drop`. Before, the player stayed the carrier and went on counting.
- **Input:** a `run_quest` `ball_carry`, `ball_drop` or `ball_goal` entry gives `ball` or `arena_ball` (0–255), exactly one; else `bad_input`.

### oss-npc, oss-conformance (npc 0.18.1)

The vendored npc and quest vectors move to npc 0.18.1 (`vectors::NPC_VECTORS_COMMIT`), byte-identical to the spec's files. Matching is unchanged. A host reports a goal's position as the pixel centre of the goal tile it scored in (16 × tile + 8), now in `Trigger::BallGoal`'s docs.

### oss-npc, oss-conformance (npc 0.18.0: ball_drop, and ball_goal's at)

The vendored npc and quest vectors move to npc 0.18.0 (`vectors::NPC_VECTORS_COMMIT`), byte-identical to the spec's files.

- **`ball_drop`**: a goal, rule or start trigger, with an optional `ball` and `at`. `Trigger::BallDrop` already existed; quests can now name it. Its `at` is the dropper's position, as for `flag_drop`.
- **`ball_goal` takes an optional `at`**, matched on where the ball scored. **API change:** `Trigger::BallGoal` gains `x: Option<i64>, y: Option<i64>`, the centre of the goal tile it scored in, in pixels (16 × tile + 8). A goal without both never fires a `ball_goal` that has `at`; one without `at` fires as before.
- The `run_quest` input's `ball_goal` entry takes the same optional `x` and `y`, whole numbers.

### oss-npc, oss-conformance (npc 0.17.0: team changes and spectators in parties)

**Behaviour change: a `party` quest matches the starter's teammates on their current frequency, and never picks a spectator.** The vendored npc and quest vectors move to npc 0.17.0 (`vectors::NPC_VECTORS_COMMIT`), byte-identical to the spec's files.

- **`Trigger::FreqChange { pid, freq }`** (`freq_change`): the host's report that a player changed team or went into spectator mode. A party starting afterwards matches on the new frequency; a party already chosen stays as it is, so the change neither drops nor adds anyone. Before, only the frequency a player entered with counted.
- **`Engine::set_spec_freq`**, and the `run_quest` input `spec_freq` (default 8025): the arena's spectator frequency. A host sets it from the arena's settings, and again when they change. A starter on it takes part alone. Before, spectators on one frequency were matched as a team.
- Input checks: a `freq_change`'s `freq` and `spec_freq` are whole numbers from 0 to 9999, else `bad_input`.

### oss-npc, oss-conformance (npc 0.16.0: ship flight, nose-only firing, hit reactions)

**Behaviour change: NPCs fly as ships and fire from the nose.** The vendored npc and quest vectors move to npc 0.16.0 (`vectors::NPC_VECTORS_COMMIT`), byte-identical to the spec's files; they also bring npc 0.15.0 (a quest `size` allows only ASCII space and tab around its operator).

- **Flight.** An NPC turns at its ship's rotation, accelerates and brakes with its thrust and keeps momentum, capped by `stats.turn` and `stats.speed`. A host passes each ship's settings in the new `WorldOptions::ships` (`ShipFlight::from_arena` reads them from an `ArenaSettings`); a ship not given flies with `ShipFlight::default`. `flight = "drone"`, on the NPC or a state, keeps the instant movement.
- **Firing.** Every projectile leaves `position + stats.radius` along the facing, which an `emit` event's `x`, `y` and `rot` now report. A volley waits until the facing is within `aim_arc_deg` of its aim, and the NPC turns to it; untargeted angles, spirals and sweeps turn the NPC. `aim = "lead"` leads the first selected player by their last tick's movement, so a host should call `set_player` every tick.
- **Hits.** A damaging hit raises `hit`; with no transition taken, the state's reaction (`turn`, `evade`, `flinch`) runs for one second. `chase` takes `strafe`.
- **Events.** `pos` samples report `rot`, `vx` and `vy` (milli-pixels a tick).

### oss-npc (quest checks for npc 0.14.0)

- `oss-npc check` reports `bad_number` for invalid LVZ object ids (0–32767) and sound ids (1–255). Write these as decimal text without signs or extra leading zeros. Music ids are unchanged.
- `bricks` and `clear_bricks` now check path names like `npc_path`. Party size expressions allow any number of leading zeros.

### oss-npc (quests follow npc 0.13.0)

The vendored npc and quest vectors are now at subspace-extensions `065e9f5` (npc 0.13.0).

- **An NPC named by id is dead after a `Trigger::Kill` or `Trigger::NpcDeath` naming it.** A second one does nothing until a `Trigger::NpcMove`, or a `Trigger::NpcHp` above 0, brings it back. An `NpcHp` of 0 leaves it dead, so a `Kill`, an `NpcHp` of 0 and an `NpcDeath` for one NPC give one death. Only the pack's NPC ids keep this state.
- **Deaths and revivals apply in the order the host sends them, within a tick too.** A revival followed by a death in the same tick is a second death. A death followed by an `NpcHp` above 0 leaves the NPC alive.

### oss-npc (quests follow npc 0.12.0)

The vendored npc and quest vectors are now at subspace-extensions `1dd3252` (npc 0.12.0). Hosts sending quest triggers need to know three changes:

- **A `near` naming an NPC id centres on the last `Trigger::NpcMove` the host sent for that id**, and has no centre before one. It never falls back to a quest spawn of that id, which a `near` names only by `@ref`. Before, a `near` by id could centre on the first spawn with that id, even a dead one.
- **A `Trigger::NpcHp` naming an id sets that id's health and gives it no position.** The health starts at 1 and is kept apart from any spawn's health. Before, it created the NPC at (0, 0), where a `near` on it could fire.
- **A `Trigger::Kill` is also the NPC's death.** It is one event: `kill` triggers match it and credit the killer, and `npc_death` triggers match it too and credit no one. A stage's rules and goals all see it once, unless a rule's stage change comes first. A quest started by an `npc_death` start trigger has no starting player, as with `Trigger::NpcDeath`, so with `auto_join` it starts for everyone present. A host no longer needs to send an `NpcDeath` after a `Kill`; one sent anyway does nothing for a quest spawn, and since npc 0.13.0 (below) for an NPC named by id.

### oss-npc (the quest engine's live-host API)

**New: a host can keep one quest `Engine` per arena for the arena's life.** Before, an engine had only the players and clock of its input, as `run_quest` needs. Players and a clock given through these calls before the first tick give the same run as the same values in the input. A test checks this on every accepted `run_quest` vector.

- **`Engine::add_player(pid, data)`** adds a player who joins. `data` takes the form and defaults of a `run_quest` input player. It returns `false`, changing nothing, if the player is already there.
- **`Engine::remove_player(pid)`** removes a player who left.
  - They leave their attempts as with `leave_arena`, then are forgotten, so a later trigger naming them does nothing.
  - Nothing of theirs stays in a running attempt or on a ball, so a pid given back later starts afresh.
  - It returns their repeat state, or `None` if they were not there.
- **`Engine::run_state(pid)` and `Engine::set_run_state(pid, state)`** read and restore a player's repeat state: `{ "last_end": { quest: unix_seconds }, "day": { quest: day }, "xp_day": { quest: { reward_index: day } } }`.
  - It covers cooldowns, `daily` repeats and `once_per_day` XP. These last between sessions and across a zone's arenas, so a host keeps the state under the player's identity and restores it when they join; otherwise leaving and coming back clears them.
  - `last_end` is in whole seconds, so after a restore a cooldown may end up to a second early.
- **`Engine::set_player_data(pid, data)`** replaces the ledger fields the zone owns: level, xp, credits, flags, standing, quests, titles, looks, banners, wearing and items.
  - Only the fields given are replaced, and a field of the wrong form gets its default.
  - The engine's own run state is kept: repeat times, daily XP and `records`.
  - A host applies the engine's change events to its ledger, then sends the zone's changes here.
- **`Engine::set_clock(unix_seconds)`** sets the clock as of the current tick; it then advances one second per 100 ticks counted from the engine's start.
- **`oss-conformance`:** `vectors/npc-blobs.txt` records the git blob id of every vendored npc and quest vector file. A test checks the files against it, so a reviewer can compare it with `git ls-tree` at `NPC_VECTORS_COMMIT`.

### oss-npc, oss-conformance (npc 0.11.0: when a quest NPC is forgotten)

**Behaviour change: a quest NPC outlives its attempt while it is alive.** The vendored npc and quest vectors move to subspace-extensions 59c70f6 (npc 0.11.0, `vectors::NPC_VECTORS_COMMIT`), byte-identical to the spec's files. 6 `run_quest` cases are new and no earlier case changes. The quest engine passes all 82 `run_quest` cases. `oss-conformance vectors` still runs 4,072 checks, because it does not run `run_quest` cases.

- **Kept while alive.** Before, the quest `Engine` freed every NPC an attempt spawned when the attempt ended. Now a live one is kept: it keeps its index, id and hp, and a `Kill` or `NpcDeath` naming it still fires triggers.
- **Forgotten once gone and its attempt over.** A quest NPC is gone once a `despawn` action names it by `@ref`, or a `Kill` or `NpcDeath` names its index. It is forgotten at the end of the first tick in which it is gone and its attempt is not running. Before, a despawned NPC was freed at the end of its tick even while its attempt ran. Now `@ref` and `npc_hp:@ref` still read it until the attempt ends.
- **Ignored.** A trigger naming a forgotten index does nothing, as one naming an index not yet made does. A second `Kill` or `NpcDeath` on an NPC already dead also does nothing.
- **What a host must do.** An `NpcHp` of 0 is not a death, and the NPC stays alive and kept. A host sends `NpcDeath` when an NPC's health reaches 0. Without it the NPC stays kept unless a `despawn` names it by `@ref`.
- **Memory.** The engine's quest NPCs are bounded by the live NPCs plus those of running attempts. Indices are never reused.

### oss-npc, oss-conformance (npc 0.10.0: run-input bounds, references and member forms)

**Behaviour change: more wrong run input is refused.** The vendored npc and quest vectors move to subspace-extensions 64c0337 (npc 0.10.0, `vectors::NPC_VECTORS_COMMIT`), byte-identical to the spec's files. 58 cases are new and no earlier case changes. The suite now has 166 `npc.check_npc_pack` cases and 145 `npc.run_npc` cases, and the quest engine passes all 76 `run_quest` cases, so `oss-conformance vectors` runs 4,072 checks.

- **Refused with `{ "error": "bad_input" }`.** Both runs now refuse:
  - a `ticks` above 8,640,000 (`run_input::MAX_RUN_TICKS`);
  - two players with one `pid`;
  - a script entry whose `pid` names no player;
  - a player member of the wrong form: `name`, `level` (1 or more), `ship` (1–8), `freq`, `flags`, `titles`, `items`, `standing`, `quests`, and for `run_quest` also `xp`, `credits`, `looks`, `banners`, `wearing`;
  - a script member of the wrong form, by its name, in any entry. A `run_quest` `npc_hp` whose `hp` is outside 0–1 is refused, where before it was accepted.

  `run_npc` also refuses a spawn of an NPC the pack does not have, and a spawn whose `params` is not an object of text or whose `group` is not text.
- **NPC indices not yet made.** An entry whose `do` or `ev` lists `npc` and names an index the run has not made yet does nothing, in `run_npc` (`World::from_json`'s script) and in the quest engine (`run_quest` and `Engine::step`). A tick's script runs before its spawns. Before, a `run_quest` `kill` on such an index still fired kill triggers with no `npc` filter.
- **Players start present, with no records.** A player's `present` member, which the spec never defined, is no longer read, in `World::from_json` or the quest engine; nor is a quest player's `records`, which the reference model never read: a run's records start empty.
- **For hosts.** `World::from_json` checks the same forms and references. `World::new` and the host calls are unchanged. Every accepted `run_npc` case (60) still replays bit-identically through the host calls.

### oss-npc, oss-conformance (npc 0.9.0: run and check inputs have defined forms)

**Behaviour change: wrong input is refused or reported, not guessed at.** The vendored npc and quest vectors move to subspace-extensions 78ad6bb (npc 0.9.0, `vectors::NPC_VECTORS_COMMIT`), byte-identical to the spec's files. npc 0.8.0 answers a refused run with the result `{ "error": "bad_input" }`, and npc 0.9.0 gives every input member a form. oss-npc follows both. 109 cases are new and no earlier case changes. The suite now has 165 `npc.check_npc_pack` cases and 115 `npc.run_npc` cases, and the quest engine passes all 49 `run_quest` cases, so `oss-conformance vectors` runs 4,041 checks.

- **`check_npc_pack`.** `CheckContext::from_json` reports a malformed input instead of skipping it, using the existing codes with `file` null:
  - a `settings` entry that is not an object, has no text `key` or `type`, or has a `min` or `max` that is not a number;
  - a `regions` that is neither a list nor an object;
  - a `files` that is not an object;
  - a `reserved_ships` entry that is not a whole number;
  - an `npc_emit_budget` that is not a whole number, `null` included;
  - a `banner_packs` that is not an object of lists of text.

  A file that is not text is `wrong_type` with `file` its path and `where` null. The settings' problems come first, then any `setting_clash`, then the others in the order above, and the check goes on without the bad value. `CheckContext` has two new fields for these, `settings_problems` and `input_problems`. They are empty in `CheckContext::default()`, so a struct literal that ends in `..CheckContext::default()` is unaffected.
- **`run_npc` and `run_quest`.** Each input's form is checked before the pack: `values`, `scripts`, `world`, `zone`, `players` (a whole `pid`, a non-empty `track` of whole `tick`, `x` and `y`), `spawns`, `script`, `ticks`, `sample_every`, `clock`, `seed` and `pack_id`.
  - `ticks` is required in both runs and must be 0 or more. Before, a negative count ran no ticks, and `run_quest` read a missing count as 0.
  - Each script entry needs a whole `tick`, its `do` or `ev`, and the members the spec lists for that kind. In a script entry, an optional member given as `null` counts as absent.
  - A `null` `seed` is refused rather than read as 0.
  - Anything else is refused.
- **`run_quest` answers.** Every refusal is now `{ "error": "bad_input" }`, including a pack that is not valid. `run_quest_json` no longer answers `{ "problems": [...] }`, and its `bad_ticks` and `bad_region` problems are gone from the run's answer. `Engine::new` still returns the problems, `bad_region` included. A `ticks` above `MAX_TICKS` is still refused.
- **Regions.** `Region::from_value` reads the pixel form strictly, as it already read the tile form: exactly `x`, `y`, `w` and `h`, each a whole number, at least 1 × 1 and on the map. Before, a missing or non-integer member read as 0 and other members were ignored. Anything that is not an object is `RegionError::BadForm`.
  - The quest engine reads a pixel-form region as a `Region` too, so a pixel rectangle off the map is refused where it used to run.
  - A region that a pack place of the same name hides is not read in `run_npc`, as `run_quest` and the model already did. A malformed hidden region no longer refuses the run.
- **For hosts.** `World::from_json` checks the same forms, so it now fails on an input without `ticks` or with any malformed member. `Engine::new` does not check the input's form, but the pack check inside it does. A file that is not text, a malformed `settings` entry or a `null` `npc_emit_budget` now makes the pack invalid; before, such a file was read as empty and such a budget as 60. A region in neither form is refused, as above. `World::new` is unchanged.
- **The centre of a pack `rect` place** in the quest engine rounds down (`div_euclid`), as the model's `//` does. With `w` and `h` at least 1 the answer is unchanged.

### oss-proto (catalogue update: extension-packet 0.13.0)

**New, additive on the wire.** The extension frame knows capability `0x0F` `hud_layout` and `msg` `0x1E` `HUD_POLICY` (extension-packet 0.13.0): a zone granted `hud_layout` tells the client which HUD slots packs may take and whether players may use personal HUD styles.

- New `ext::cap::HUD_LAYOUT` and the `Capabilities::hud_layout` flag, offered and granted like `own_graphics`. `check_ack` refuses a grant of `hud_layout` the client did not offer. `Capabilities` is not `#[non_exhaustive]`, so code that builds it with a struct literal must add the field (or use `..Default::default()`).
- New `ext::msg::HUD_POLICY`, `HudPolicy { version, pack_slots, personal_styles }` and `Message::HudPolicy`. Decoding refuses a `version` other than 0 and a body shorter than 4 bytes (`truncated`), and ignores bytes after the flags; `pack_slots` keeps the ten defined slot bits (`0x03FF`) and `personal_styles` the low bit. Encoding refuses a non-zero `version`.
- New `ext::hud_policy(granted, frames)` returns the last valid `HUD_POLICY` among `frames`, or `None` when `hud_layout` was not granted or there is none; invalid frames are skipped.
- `Message` is `#[non_exhaustive]`, so the new variant breaks no match outside the crate.
- The vendored extension-packet vectors are 0.13.0 (`hud-policy.json` is new), and `tests/ext_vectors.rs` accepts the 0.13 minor.

### oss-npc (a targeted spawn room)

**Additive.** A host can aim the room it gives a world at particular spawns, and keep part of it for prominent NPCs. Before this, `World::set_room` gave one count, spent within a step on spawners first, then waiting encounter respawns, then the NPCs' summons, so room meant for a waiting boss could go to a spawner due on the same tick.

- `World::set_spawn_room(Option<Room>)` bounds what the world may add until the next call. A `Room` has `grants`, one place each for a spawn from the listed `SpawnFrom` source (a source may repeat), `open` places for any spawn, and `min_prominence`, the least prominence an open place takes (the arena's `prominence.<id>` value, or the definition's). A spawn takes a grant of its own source first, otherwise an open place if its prominence is high enough, otherwise it is refused and listed by `World::take_waiting` as before. Places not taken stay until the next call.
- `set_room(Some(n))` is unchanged in behaviour: it is `Room::open(n)`, with no grants and no minimum. `None` is still unbounded and the default, so `run_npc` and the vectors don't change.

### oss-conformance, oss-npc (quest vectors at npc 0.7.0; tile regions in run_quest)

**Additive.** The vendored `run_quest` vectors (`vectors/quest/`) move from npc 0.3.0 to subspace-extensions 4b3fdd7 (npc 0.7.0), the commit of the npc vectors, byte-identical to the spec's files. They add six `sustain-*` cases to `run-quest-parts.json` and `region-l-shape-enter-leave` to `run-quests.json`: 27 cases in all, which oss-npc's quest engine passes.

The quest engine now takes a `run_quest` region in the tile form, `{ "tiles": [[tx, ty, tw, th], ...] }`, as `run_npc` does: a pilot is inside when their tile is one of the region's, and its centre is that of the box around its tiles. Before, every input region was read as a pixel rect, so a tile-form region had no area. A malformed tile form is refused with the problem `bad_region` (`where`: `regions.<name>`). The pixel form is unchanged, and a pack place still hides a region of the same name.

### oss-conformance, oss-npc (npc vectors at npc 0.7.0: map regions as tile sets)

**Additive, with one stricter input check.** The vendored npc vectors move to subspace-extensions 4b3fdd7 (npc 0.7.0, `vectors::NPC_VECTORS_COMMIT`), byte-identical to the spec's files. npc 0.7.0 defines a map region as a set of 16-pixel tiles, any shape, and gives the `run_npc` input's `regions` a tile form, `{ "tiles": [[tx, ty, tw, th], ...] }`, beside the pixel form; oss-npc's `Region` already follows that definition (inside by tile, the box around the tiles, its centre, at most 1024 rectangles). One change follows the spec: npc 0.7.0 says any other region value is not valid input, and `Region::from_value` now refuses a tile form with a member besides `tiles`, a `tiles` that is not a list, and a rectangle that is not exactly four whole numbers, with the new `RegionError::BadForm`. Before, it ignored the other members and read a missing or non-integer number as 0. Three `run_npc` cases are new, `region-l-shape-wander` and `region-hole-leash` in `run-behaviours.json` and `region-hole-spawner` in `run-encounters.json`; every earlier case changes only its `spec_version`. The suite now has 144 `npc.check_npc_pack` cases and 49 `npc.run_npc` cases, so `oss-conformance vectors` runs 3,954 checks; the docs' counts and the host-API replay test's count are updated to match.

### oss-conformance (npc vectors at npc 0.6.1)

**No behaviour change.** The vendored npc vectors move to subspace-extensions ee62953 (npc 0.6.1, `vectors::NPC_VECTORS_COMMIT`), byte-identical to the spec's files. That version words the `run_npc` input's failing script answer (`{ "error": "failed" | "timeout" }`) more precisely and changes no behaviour; each file's only change is its `spec_version`. The case counts are unchanged.

### oss-npc (npc 0.6.0 run inputs and the sustain check)

**Additive, with one behaviour change in checking.** The vendored npc vectors move to subspace-extensions 4fd633e (npc 0.6.0, `vectors::NPC_VECTORS_COMMIT`). They add `run-host.json`, which oss-npc now runs. The suite now has 144 `npc.check_npc_pack` cases and 46 `npc.run_npc` cases, so `oss-conformance vectors` runs 3,951 checks; the docs' counts are updated to match.

- `run_npc` accepts the script entries `heal` (`npc`, `amount`) and `reset` (`npc`), which act as `World::heal` and `World::reset` do.
- `JsonScripts` answers can fail. `{ "error": "failed" }` or `{ "error": "timeout" }` can be a condition's answer, one firing in a pattern's list, or a waypoint `{ tick, error }` that fails while it is the last one whose `tick` has come. Each failure gives `ScriptError::Failed` or `ScriptError::Timeout`.
- Track keyframes in `run_npc` and `run_quest` inputs are clamped to the map (0–16383), as the host's positions are.
- The pack checker reads a goal's `sustain` (1–86400) on `near`, `hold` and `ball_carry` goals. A sustained `ball_carry` without `to` is `missing_field`. On any other goal or a rule, `sustain` stays `unknown_key`. Before this change a valid `sustain` drew an `unknown_key` warning from `check_npc_pack`, and `run_quest` stripped it before checking. `run_quest` now takes it from the checked quest, so an out-of-range value is refused there too.

### oss-npc (players' shots hit NPCs)

**Additive.** A host can pass the players' weapon fire to the NPC engine and let it work out the hits, instead of passing ready-made hits to `World::hit`. oss-npc now depends on oss-sim.

- `World::fire(Fire)` passes a weapon event: player, fire tick, position (pixels), velocity (pixels per 10 seconds, as on the wire), `ProjectileKind`, level, bounces, EMP and shrapnel. At the next step it becomes an oss-sim projectile, stepped at 100 Hz with the world. Weapon events apply after the step's other host calls, count toward `max_inputs`. A player the world does not know, or who is dead or not present, is ignored, and so is a decoy. A bomb's shrapnel is clamped to `MAX_SHRAPNEL` (31).
- Hits: the first circle a projectile touches is hit as by `World::hit`. An active part's circle (its offset turned with the NPC's facing, written for rotation 0, up) counts before the body's (`stats.radius`). The damage is the weapon's as oss-sim computes it (`direct_damage`, before `ExactDamage` randomisation). A bomb, mine or thor explodes there, or where oss-sim explodes it (a wall, its last bounce), and damages the NPCs in its blast (`Blast::damage_at`). Every circle of an NPC is considered and the nearest counts: the NPC is hit once, on that circle. The distance is measured as for a ship of the NPC's `stats.ship` at the circle's edge: the centre distance less the circle's radius beyond that ship's `Ship:Radius`, at least 0. A circle the ship's size takes what the ship would, and a large NPC hit directly is damaged as a ship hit directly would be, so it is never immune to bombs. NPCs on the shooter's freq are passed through. Each hit applies as it is made, so a part that an earlier hit destroyed or closed is passed through by the next shot, and a dead NPC by every later one.
- Lag compensation: a shot fired up to `MAX_LAG_TICKS` (20 ticks, 200 ms) before the step is replayed from its fire tick against the NPCs' recorded circles, not hitting an NPC that has died, respawned or been reset since. An older shot counts from 200 ms ago, and a later one from the step. Steps are expected on consecutive ticks: after a gap, projectiles replay at most the last 20 ticks.
- Limits: at most `MAX_PROJECTILES` (2048) in flight, with the oldest dropped first. The limit is kept after every replayed tick, so a burst of shrapnel stays within it. A projectile is dropped after travelling `set_track_px` pixels (default `TRACK_PX`, 16,384, the map's width; the spec fixes no value).
- `World::set_arena(TileMap, ArenaSettings)` gives the map whose walls stop or bounce shots, and the settings for their life and damage. The default is an empty map with `ArenaSettings::default()`. `World::live_shots()` counts the projectiles in flight. `oss_npc::engine` re-exports oss-sim's `ArenaSettings`, `ProjectileKind` and `TileMap` for these calls.
- Tests cover hits, misses, parts (inactive, destroyed, destroyed on the same tick, turning with the NPC), freq, lag compensation (and a respawn or reset since the shot), the cap, the track limit, walls, bomb and thor blasts, bouncing bombs, shrapnel and bursts, blasts on a large NPC and on a ship-sized one (checked against oss-sim's damage to a warbird at the same spot), a non-default `Ship:Radius`, plus a property test that the same shots give a bit-identical log. On an M-series Mac the bench's 24 NPCs and 20 players take about 107 µs a tick with 200 shots in flight, against about 86 µs without them; before this change the same 24 NPCs and 20 players took about 83 µs.
- oss-sim: `World::detonate`'s documentation says it is for worlds you drive yourself, never a server's authoritative world.

### oss-sim (projectile and damage API)

**Additive only.** A consumer can fly projectiles with no ships and work out their damage as oss-sim does for ships. This is for NPC hits in oss-npc. No existing signature or behaviour changes.

- `direct_damage(settings, kind, level, age)`: a direct hit's damage by a bullet, shrapnel (weak for its first 25 ticks) or burst, before `ExactDamage` randomisation. It is 0 for bombs, mines and thors.
- `Blast::new(settings, kind, level, emp, bouncing)` gives a bomb's, mine's or thor's full damage and radius in pixels. `Blast::damage_at(distance, shooter)` gives the damage at a distance, softened when the shooter is close to their own bomb.
- `World::step_projectile(i)` flies one projectile on one tick and returns its `Outcome` (`Continue`, `Vanish`, `Explode { at, target }`). `World::detonate(i, at, target, events)` removes it and explodes it as a step does, releasing its shrapnel.
- `explode()` and the world's step use these, and a test checks the damage against the previous formulas across weapon kinds, levels, distances and settings.

### oss-npc (the engine's host API)

**Additive, with two changes to the engine's API below.** The NPC engine can be run by a game server, not only from `run_npc` inputs.

- `World::new(&NpcPack, &CheckContext, WorldOptions)` builds a world from typed values: seed, pack id, zone limits (`ZoneLimits`), setting values, world flags, map regions, scripts, position sampling, reaping and the log's size. It returns `WorldError::InvalidPack(report)` for an invalid pack. `World::from_json` is now a layer over it.
- Live players: `set_player(pid, PlayerState)`, `set_player_data(pid, PlayerData)` (flags, items, standings, titles and quests for dialogue) and `remove_player(pid)`. A change of `alive` or `present` acts as the `death`, `respawn`, `leave` and `enter` script entries do. Positions are clamped to the map.
- Staff and combat calls: `heal(npc, amount)`, `kill(npc, by, KillMode)` (the path of a killing hit, with or without rewards), `reset(npc)` (an encounter resets as on a wipe; other NPCs log a `reset` event), `signal`, `engage`, `open_dialog`, `pick` and `close_dialog`.
- **Changed:** host calls, `hit` included, now apply at the start of the next `step`, in call order, as script entries do (before, `hit` applied at once, on the last tick). Replaying every `run_npc` vector through `set_player` and these calls gives a bit-identical log.
- Hit damage is clamped to at most 1,000,000, and a hit with negative damage is refused, so it can never raise health, threat or a reward share. `heal(npc, amount)` restores health up to the NPC's maximum, logs a `heal` event and adds no threat or contribution.
- Map regions are sets of 16-pixel tiles (`Region`; a rectangle of either form must be at least 1×1 and inside the map): `from_tile_rects`, `from_tiles`, `from_bitmap`, and `map_regions(&Level)` for a map's named eLVL regions. Inside, the bounding box, the centre and random points follow the npc page's places rules; `run_npc` inputs also take `{ "tiles": [[tx, ty, tw, th], ...] }`, and the old `{ x, y, w, h }` form reads as before.
- Long runs: NPCs that died with no respawn are dropped at the end of their tick (indexes are not reused; `run_npc` keeps them, as it reports every NPC); the log holds at most `max_events` (default 2^20) between calls to `take_events`, counting the rest in `dropped_events`; a spawner logs `spawn_refused` once until one of its spawns succeeds; at most `max_inputs` host calls (default 2^16) queue between steps, counting the rest in `dropped_inputs`.
- A room the host sets: `set_room(Option<usize>)` bounds how many NPCs a world may add, by spawn or respawn, until the next call (default `None`: no bound beyond its limit), so a server can apply a limit across several worlds. A spawn past it is refused as one past the limit is (`spawn_refused`, `why = "limit"`); an encounter respawn waits and is tried again each tick, logged once. `take_waiting()` returns each spawn the room refused since the last call (`Waiting`: NPC id, prominence, and `SpawnFrom`: host, script, spawner, summon or respawn), so the server can queue spawners and keep places for prominent NPCs. `run_npc` and its vectors are unchanged.
- **Changed:** the `Scripts` trait returns `Result`s, so a script can fail or time out (logged as a `script_error` event; the answer is false, no shots or no move), and a pattern pushes its shots into a `ShotSink` that keeps only what the emit budget allows while counting the rest. Its documentation states the contract: determinism, call frequency, ranges and the per-call budget.

### oss-npc (the NPC engine)

**Additive.** `oss_npc::engine` is the NPC engine of the npc spec (`run_npc`), a port of the spec's reference model: NPCs step in 10 ms ticks against the arena's players, in integer arithmetic, with every random choice from a named SplitMix64 stream of the world's seed, so the same inputs give a bit-identical event log on every platform.

- `World::from_json` builds a world from a `run_npc` input (it checks the pack first and refuses an invalid one); `step(t)` runs one tick; `spawn`, `despawn` and `hit` are the host's calls (`hit` takes a resolved hit: player, part, weapon, damage); `events`, `take_events` and `summary` read the log and the NPCs' state.
- The engine covers behaviours (patrol, wander, guard, chase, flee, follow, escort, dash, warp, hold, orbit, script, return), threat and targets, leashes, social aggro, skills and their emit patterns with the per-NPC and per-arena emit budget, telegraphs, parts, phases, enrage, encounters (engage, wipe, reset, respawn), player scaling and difficulty, barks, dialogue with its conditions and actions, XP and loot.
- The `Scripts` trait is the engine's call into the zone's scripts (`script:` conditions and patterns, `kind = "script"` behaviours); `JsonScripts` answers from a `run_npc` input's `scripts` object.
- `run_npc_json` takes and returns the JSON of the conformance vectors, and `oss-npc run <input.json>` prints it.
- `CheckContext::from_json` also takes `regions` as an object keyed by region name, as `run_npc` inputs give them.
- A property test checks that the same inputs give a bit-identical log; the bench (`cargo bench -p oss-npc`) steps 24 NPCs against 20 players at about 80 µs a tick on an M-series Mac.
- Docs: oss-npc's entries in the README and CLAUDE.md crate lists cover the engine; the vector count is 3,927.

### oss-conformance (npc run vectors)

**Additive.** The suite also runs the npc spec's `run_npc` vectors (36 cases from the `run-*.json` files, at the same commit; the quest engine's `run_quest` vectors are not included yet). New adapter command `npc.run_npc <input JSON>`, answered with `{ events, npcs }` as one line of JSON.

### oss-npc (new: the NPC pack checker)

**New crate, additive.** `oss-npc` is the start of the NPC system: a pure crate (no I/O, builds to wasm) with `check_npc_pack`, the pack checker of the npc spec. `oss_npc::quest` is reserved for the quest engine.

- `parse_pack(files) -> NpcPack` and `check(&NpcPack, &CheckContext) -> Vec<Problem>`; `check_report` returns the whole result (validity, problems, the NPC and quest files that passed with their spawn parameters and setting references, and the settings the pack adds: the standard block, `Prominence.<id>` and `Enabled.<id>`). `check_npc_pack_json` takes and returns the JSON of the conformance vectors.
- It checks NPC files, `places.toml`, `rewards.toml`, loot tables, `spawners.toml`, and quest and world event files, in the spec's order, resolving setting references against the declared settings, place names against `places.toml` and the map's regions, and banners against the zone's banner packs.
- A command, `oss-npc check <pack dir> [--map x.lvl] [--json]`.
- Ids, parameters and similar names must match their whole text: a trailing newline is refused, where the reference model's regular expressions let one through.
- A condition may nest `not` and `(` at most 64 deep (`bad_condition` beyond that), so a hostile file cannot overflow the parser's stack. The reference model sets no limit.
- The crate takes extracted files, so the pack format's archive limits are the caller's job; `NpcPack::within_limits` checks the file count (256) and unpacked size (16 MiB) on extracted files, and `oss-npc check` applies it. The command refuses files and names that are not UTF-8.

### oss-conformance (npc check vectors)

**New, additive.** The suite runs the npc spec's `check_npc_pack` vectors (130 cases, copied unchanged from subspace-extensions `conformance/vectors/npc/` at 2f85243; `vectors::NPC_VECTORS_COMMIT`).

- New adapter command `npc.check_npc_pack <input JSON>`, answered with the result as one line of JSON.
- New `Expect::Json`, compared as JSON (numbers by value). `Expect` gains a variant, which breaks exhaustive matches outside the crate.

### oss-proto (bots 0.4.0: skill and senses)

**Breaking for code that builds these structs or variants with literals.** `ext::bots` follows bots 0.4.0: a bot's skill (0.3.0) and senses (0.4.0), each optional at the end of `ADD_REQ`, `SET_REQ` and `LIST`. 0.2.0 and 0.3.0 payloads still decode, with the missing fields `None`, and an older reader ignores the new bytes.

- New `Skill` (`Default`, `Easy`, `Normal`, `Hard`, `Expert`), `Senses` (`Default`, `Human`, `Machine`) and `ArenaSenses { default, machine }`.
- **`BotsMessage::AddReq` and `SetReq` gained `skill: Option<Skill>` and `senses: Option<Senses>`.** In `SET_REQ`, `None` leaves the bot's as it is. Encoding refuses senses without a skill.
- **`BotsMessage::List` gained `senses: ArenaSenses`** (`flags` bits 1 and 2), and **`BotEntry` gained `skill` and `senses`**, which are `Some` when the `LIST` carries them. In one `LIST`, either every bot has them or none does; a bot's senses are `Human` or `Machine`, and need its skill.
- The vendored `bots/messages.json` is 0.4.0 (200 cases), and `tests/ext_vectors.rs` accepts the 0.2 to 0.4 minors.

### oss-proto (catalogue update: extension-packet 0.10.0)

**New, additive.** The extension frame knows `msg` `0x1B` `PACK_LIST_ADD` (extension-packet 0.10.0): packs a zone adds to its list during a session, for a client granted `pack_list`, after its `PACK_LIST`.

- New `ext::msg::PACK_LIST_ADD`, `PackListAdd { packs }` and `Message::PackListAdd`. A frame needs 1–255 entries, each with a `pack_idx` unique in the frame.
- New `split_pack_list_add(packs, max_frame)` splits an update into frames, as `split_pack_list` does for the list. An empty update gives no frames.
- New `PackListBuilder::add_more` adds an update after the list, refusing one before the list is complete or one that reuses a `pack_idx`. `is_complete` and `total` still describe the `PACK_LIST` frames, while `packs` includes the added entries.
- `Message` is `#[non_exhaustive]`, so the new variant breaks no match outside the crate.
- The vendored extension-packet vectors are 0.10.0, and `tests/ext_vectors.rs` accepts the 0.10 minor.

### oss-proto (shop 0.2.0: experience and rewards)

**Breaking for code that builds these structs with literals or matches `ShopMessage` exhaustively.** `ext::shop` follows shop 0.2.x: an INVENTORY may end with the player's experience, and a new message, REWARD (`0x15`), tells a player what they just earned and why. A 0.1 payload still decodes the same, and a 0.1 reader ignores both additions.

- **`Inventory` and `ShopPlayer` gained a public field, `exp: Option<u32>`.** Struct literals must add it; `None` sends a 0.1 inventory.
- **`ShopMessage` gained a variant, `Reward(Reward)`.** An exhaustive `match` must handle it.
- New `Reward { money_delta, exp_delta, reason, text }`, `kind::REWARD`, the `reason` constants and `MAX_REWARD_TEXT` (64 bytes). A reward with both deltas 0 is malformed.
- The vendored vectors are shop 0.2.1, and `tests/ext_vectors.rs` accepts the 0.1 and 0.2 minors.

### oss-proto (pack settings: `pack-settings` 0.1.0)

**New, additive.** The extension frame knows capability `0x0C` `pack_settings` and `msg` `0x18`–`0x1A` (extension-packet 0.9.0). New `ext::settings` reads and writes their bodies, as the `pack-settings` 0.1.0 page and its vectors say.

- New `ext::cap::PACK_SETTINGS`, and `ext::msg::SETTINGS`, `SETTINGS_SET` and `SETTINGS_RESULT`.
- New `Message::Settings`, `SettingsSet` and `SettingsResult`, holding their bodies as bytes.
- `ext::settings`: `Settings`, `SettingsSet`, `SettingsResult` and `Status`; `encode_list`/`decode_list` with `Entries` and `ListKind`; `split_settings`, `split_set` and `Assembler` for chunks; `Store::apply_write` for the server's rule. `SETTINGS` and `SETTINGS_SET` carry the arena epoch, and a change from another epoch is `stale`.
- **`Capabilities` gained a public field, `pack_settings`.** Code that builds a `Capabilities` with a struct literal must add it, or use `..Capabilities::default()`.

### oss-proto (command discovery: `commands` 0.1.0)

**New, additive.** The extension frame knows capability `0x09` `commands` and `msg` `0x14`–`0x16` (extension-packet 0.6.0). New `ext::commands` reads and writes their bodies, as the `commands` 0.1.0 page and its vectors say.

- New `ext::cap::COMMANDS`, and `ext::msg::CMD_LIST_REQ`, `CMD_LIST` and `CMD_LIST_CHANGED`.
- New `Message::CmdListReq`, `CmdList` and `CmdListChanged`, holding their bodies as bytes. `Message` is `#[non_exhaustive]`.
- `ext::commands` adds `decode_req`/`encode_req`, `decode_changed`/`encode_changed`, `CmdList::decode`/`encode` with `CommandEntry`, and `answer`.
- **`Capabilities` gained a public field, `commands`.** Code that builds a `Capabilities` with a struct literal must add it, or use `..Capabilities::default()`.

### oss-net (the server clock is kept in milliseconds and slewed, not stepped)

**Behaviour change.** `Connection::server_ticks` now comes from an offset in milliseconds, estimated from the last 16 time syncs (the middle of the intersection of the bounds each one puts on the offset, so short round trips count most), so a client's ticks start where the server's do. A correction of up to 50 ms is slewed in at 2% (1 ms per 50 ms); larger ones, and the first sync, apply at once. Under jitter, a resync no longer steps the clock by whole ticks. The estimate takes the one-way delay as `rtt/2`, where the classic rule used `3·rtt/5`, so the client's clock no longer runs about `rtt/10` ahead of the server's; the uplink delay a zone computes from a client's stamps grows by that much and is now right. The first four sync requests go 1 s apart, then every `sync_interval_ms`. Nothing changes on the wire.

- New `Connection::clock_offset_ms(now)`: what `server_ticks` adds to local time.
- `sync_rtt_ticks` is now the round trip in ms, rounded to ticks.
- The old rule's snap of offsets within 10 ticks to 0 is gone.
- Design and numbers: [protocol/transport.md](protocol/transport.md#time-sync-00-05--00-06).

### oss-net (urgent reliable packets are repeated once)

**New, additive.** A reliable packet sent with `Priority::Urgent` is now sent a second time 20 ms after the first, unless it was acked by then, so a single lost datagram delays it about 20 ms instead of a whole retransmission timeout. Until now the priority of a reliable packet was ignored. Nothing changes on the wire; receivers already ack and drop duplicates.

- New `Config::urgent_repeat_ms` (default `Some(20)`; `None` turns repeats off) and `Stats::urgent_repeats`.
- **`Config` gained a public field.** Code that builds a `Config` with a struct literal must add it, or use `..Config::server()` / `..Config::client()`.
- Mark only rare packets that are drawn on arrival, such as kills and reliable weapons: on a path longer than 20 ms each one is sent twice.
- The `soak` example has `--urgent-chat` to compare the two, and reports chat p99.
- Design and numbers: [protocol/transport.md](protocol/transport.md#urgent-reliable-packets).

### oss-net (a lost reliable is resent sooner)

**Behaviour change.** The default `Config::rto_min_ms` is 60 ms; it was 250. The retransmission timeout is still the measured round trip plus four deviations, so on a lossy path a lost weapon packet or kill message is now resent after about that, rather than after at least 250 ms. Resends now back off by doubling (`RTO·2^(k−1)`, at most `rto_max_ms`), where they were linear, so a stalled path is not flooded and the connection still gives up about 22 s after the first send at the floor (about 26 s at 250 ms). New `Connection::rto_ms()` reports the current timeout. A consumer that sets `rto_min_ms` itself keeps its own value. The reasons are in [protocol/transport.md](protocol/transport.md#reliable-delivery).

### oss-proto (extension frame and capability handshake)

**New, additive.** Module `oss_proto::ext` encodes and decodes the Open SubSpace extension frame, spec 0.1.0 (draft): `Frame::decode`/`Frame::encode` with `Via::Datagram { max_frame }` or `Via::Sized`, the messages `CAPS`, `CAPS_ACK`, `PACK_WANT`, `PACK_BLOB`, `PACK_UNAVAILABLE`, `DATA`, `TILE_LAYER` and `SHIP_VISUAL`, and `check_ack`, which refuses a `CAPS_ACK` that grants anything the `CAPS` did not offer. `ext::voice::VoiceMessage` covers the Voice Menu `DATA` payloads. Errors are `ExtError`, named as in the spec (`code()`); `is_ignorable()` marks an unknown `proto` or `msg`.

- New constants `s2c::kind::EXT` and `c2s::kind::EXT` = `0x40`. **Provisional**: the type byte may move to `0x26` (see [protocol/extension.md](protocol/extension.md)).
- `S2CPacket`/`C2SPacket` are unchanged: a `0x40` packet still decodes as `Unknown`.
- All 102 spec vectors are vendored and run in `tests/ext_vectors.rs`. `serde_json` is a new dev-dependency of `oss-proto` (tests only).

### oss-bot-sdk (a bot now negotiates its encryption as the client does)

**Behaviour change.** `Encryption::default()`, and so `BotConfig::new`, is now `Encryption::Automatic`. It was the SubSpace cipher by name (`Encryption::named("vie")`). A bot now negotiates exactly as the graphical client does: it tries every mechanism that may be tried automatically, strongest first, and steps down when a server does not answer. The order is read from the registry by strength, never written out: with the built-in mechanisms it is OpenSecurity, then Subspace, and a mechanism registered between them in strength is tried between them.

- **What a bot sends first changes.** It used to open with a SubSpace connection request. It now opens with an OpenSecurity hello, every 250 ms, and against a server without OpenSecurity it asks its driver for a fresh endpoint after 1000 ms and continues with Subspace. `run` handles the fresh endpoint itself. A bot driving its own socket should honour `Session::take_fresh_endpoint()`, which the automatic order already needed.
- **The step-down time is unchanged at 1000 ms.**
- **A server key on record now takes effect with the default.** With `Automatic`, `BotConfig::pinned` limits the bot to that key's mechanism, and it never steps down from it. Under the old default, VIE by name, the key was not used. **Naming a mechanism still wins over a key on record**: `named("vie")` with an OpenSec key on record connects with VIE.
- **To keep the old behaviour, ask for it:** `.encryption(Encryption::named("vie"))`.
- `tests/mechanisms.rs` now pins the new default. It checks what the bot sends against a silent server, and that a mid-ranked mechanism lands between OpenSecurity and Subspace in its order.

### oss-bot-sdk (the bot's encryption comes from the mechanism registry)

**Breaking.** `Encryption` was a closed list of three cases, so a bot could only ever use the mechanisms this crate named. It now says only which mechanism to use, and the mechanisms themselves are a `MechanismRegistry` in the bot's configuration. A mechanism from elsewhere, including one supplied by a private module, is added with one line, `config.mechanisms.register(mechanism)?`, and needs nothing else to be tried automatically or asked for by name. **What goes on the wire, the default and the step-down time were unchanged by this entry**; `tests/mechanisms.rs` pinned each against what the library sent before the change. **The default has since changed to `Automatic`: see the entry above.**

- **`Encryption`** is now `Named(String)` (one mechanism, by the name a person would type; short names in any case, `name@domain` exactly) or `Automatic` (every automatic mechanism, strongest first, stepping down after 1000 ms of silence). New helper `Encryption::named`. (This entry kept the default at `Encryption::named("vie")`; the entry above makes it `Automatic`.)
- **New `BotConfig::mechanisms`**: the registry, `MechanismRegistry::builtin()` unless changed.
- **New `BotConfig::pinned` field and builder**: a server key on record and the mechanism that recorded it. With `Automatic` that mechanism is the only one tried; with `Named` it is used only by the mechanism named. **It does not choose the mechanism**: a key with `named("vie")` is not used.
- **`Session::new` returns `Result<Session, MechanismError>`**: it refuses a name the registry does not hold, a key recorded by a mechanism it does not hold, and an automatic order with nothing in it. **`run`** returns that as an `io::ErrorKind::InvalidInput` error before sending anything.
- **New `Session::automatic_progress()`**: under `Automatic`, which mechanism is being tried and which one won.
- **Re-exported** from `oss_net`: `Mechanism`, `MechanismId`, `MechanismRegistry`, `MechanismError`, `LadderProgress`.

| Before | Now |
|---|---|
| `Encryption::Vie` (the old default) | `Encryption::named("vie")`. **No longer the default**: `Encryption::default()` is now `Encryption::Automatic` |
| `Encryption::OpenSec { pinned: None }` | `Encryption::named("opensec")` |
| `Encryption::OpenSec { pinned: Some(key) }` | `Encryption::Automatic` or `Encryption::named("opensec")`, with `.pinned(MechanismId::new("opensec")?, key)` |
| `Encryption::OpenSecOrVie` | `Encryption::Automatic` |
| `Session::new(config, now)` | `Session::new(config, now)?` |

### oss-net (security mechanisms: one description each, and one list read by everything)

**Not breaking: everything here is new, and nothing that existed changes.** The three traits, `Fallback`, `Server::add_acceptor`, `CipherKind` and what goes on the wire are untouched. New module `oss_net::mechanism`, re-exported at the crate root. `docs/protocol/encryption.md` has a new section, "Mechanisms", with the rules.

Until now a program's list of mechanisms, its preferred order and the words it accepted were each written out by hand wherever they were needed. Adding a mechanism meant editing all of them. Now each mechanism is described once and the rest is read from that description.

- **`Mechanism`**: one mechanism, described once: an identifier, a display name, a strength, whether it may be tried automatically (`Selection`), an `Era`, and a constructor for each half (`client`, building a `Handshake` per connection from a `ClientContext`; `server`, building an `Acceptor`). `Mechanism::none()`, `vie()`, `vie_with(acceptor)` and `opensec(OpenSecSetup)` describe the built-ins.
- **`MechanismId`**: an identifier, checked when made. This project's short names (`none`, `vie`, `continuum`, `opensec`) match without regard to case; anyone else's are `name@their-domain` and match exactly. Any other short name is refused.
- **`Era`**: `SubSpace`, `Continuum` or `Modern`, declared by the mechanism: what the zone should treat the connection as.
- **`MechanismRegistry`**: what a program can speak, kept by strength whatever order it was registered in. `register` refuses a duplicate identifier or display name, and refuses `none`, or anything weaker than VIE, declared automatic. `builtin()` holds `none`, `vie` and (with the default features) `opensec`; `builtin_with_opensec(setup)` takes a server key. `supported_line()` gives `Mechanisms supported: None, Subspace, OpenSecurity`; `find` matches a typed name; `client_handshake` builds the handshake for a mechanism chosen by name.
- **`MechanismPolicy`**: what a program prefers. `automatic(&registry)` is the automatic mechanisms, strongest first; `from_names` takes an order a person wrote and refuses unknown, repeated or by-name-only names; `allow_deliberately` adds a by-name-only mechanism a server operator switched on, asked after the rest and never tried by a client on its own. `client_handshake` builds a `Ladder` (one rung only when a key is on record); `acceptors` builds the server's acceptors in order; `automatic_line()` and `enabled_line()` give the other two start-up lines.
- **`Ladder`**: `Fallback` for any number of rungs, with the same rules (down on silence or on `Step::StepDown`, never on a failure, never from a rung that has answered; abandon the rung left, ask for a fresh endpoint). `Ladder::progress()` returns a `LadderProgress` that reports the rung in use and, once established, the mechanism that won and its era.

`tests/mechanisms.rs` adds a fourth mechanism to a client and a server with one registration line each, and shows that the one line puts it in the automatic order, makes it selectable by name, adds it to the start-up line and connects. It also pins where mechanisms of other strengths land, the floor, the refused names, the name matching, and that a two-rung `Ladder` behaves exactly as `Fallback`.

### oss-proto, oss-bot-sdk (three corrections)

- **`s2c::Redirect::ip`'s doc** now says the octets go out reversed (`d c b a` for a.b.c.d), as Subspace Server .NET and live zones send them; ASSS 1.4.4 sends network order. The codec is unchanged and keeps the bytes raw. The redirect packet page explains both.
- **`login_code::NO_NAME` (`0x10`)** is documented with both readings: ASSS's refusal for a blank name, and Subspace Server .NET's success with a request for the registration form. The name is unchanged.
- **`oss-bot-sdk`**: a bot with `create_account` set retries a login answered with `NEW_USER` once, with the new-user flag. A second `NEW_USER` is now reported as `LoginFailed` instead of starting another login, which went on for ever against a server that will not create the account. Not breaking.

### oss-net (stepping down between mechanisms closes the last attempt and starts afresh)

**Breaking for anything that matches `Step` exhaustively or wraps a `Handshake`.** A client stepping down from one mechanism to the next could leave the server holding the connection its last attempt opened, and a server that keeps such a connection until it is closed then answered the next attempt and never heard its login. `docs/protocol/encryption.md` has a new section, "Stepping between mechanisms", with the whole rule.

- **New `Step::StepDown(reason)`**: the server answered in a mechanism this handshake recognises and does not speak. A `Fallback` steps down on it at once; with nothing below, the connection treats it as `Failed`.
- **Three new `Handshake` methods, all with defaults**: `answered()` (the server is talking to this rung, so the `Fallback`'s clock stops), `abandon(now, out)` (this rung is being left: close what the server holds), and `take_fresh_endpoint()` (true once per step down). **A handshake that wraps another must forward all three**; the defaults would hide the inner one's.
- **`Fallback`** steps down on silence (as before) or on `StepDown`, but not on the clock once the first rung has `answered()`; it abandons the rung it leaves and asks for a fresh endpoint.
- **New `Connection::take_fresh_endpoint()`**: after a step down the connection holds the next rung for its driver to rebind to a new local port. A driver that never asks gets the next rung on the same endpoint, at once if nothing was closed and after the new **`FRESH_ENDPOINT_GRACE_MS`** if something was, and the first plain `00 07` before the next rung is answered is taken as the closed connection's goodbye.
- **`OpenSecClientHandshake`** recognises a SubSpace server's answer to its hello (a lenient server reading the hello as its own connection request), steps down and closes it.
- **`Server`: a different connection request before the session starts now replaces the connection outright** instead of re-keying it in place, and says so: `Event::Disconnected(Reconnect)` for the old one, then `Event::Connected`. A consumer that maps addresses to players on those events lets the old one go. A connection the client closes is now let go at once rather than at the next `tick`. `tests/rekey_window.rs`'s one test of the old silent swap now pins the new behaviour; its timing measurements are unchanged.
- **`oss-bot-sdk`**: `Session::take_fresh_endpoint()`, and `run` rebinds its socket when asked.

`tests/stepping_down.rs` is the acceptance test: a server that keeps a connection's first handshake until it is closed, a first rung it answers, and a client that is heard only with a close or a fresh endpoint.

### oss-net (an unencrypted session now takes a decision at each end)

**Breaking, and it changes who can put a connection in the clear.** Three paths reached an unencrypted session with nothing configured, all inside the VIE handshake rather than below it. Each needed one unauthenticated datagram, and none of them involved breaking a cipher.

- **`VieAcceptor` declines a connection request whose client key is 0** instead of answering it. A key of 0 expands to no cipher, and the acceptor used to hand back the `NullCipher` that fell out of that, so any peer could ask a public server for no encryption and get it. Serving unencrypted sessions is `NullAcceptor`'s job; register it *behind* `VieAcceptor`, and only because an operator asked. **This is the one place `oss-net` answers a recorded reference vector differently on purpose**: ASSS honours a zero key, the original server (subgame 1.34.14) ignores any client key below 1024 and does not.
- **`VieClientHandshake` fails on a `00 02` that echoes its own key back** — the "I will not encrypt" answer — unless it asked for an unencrypted session. It used to establish a `NullCipher`, so one forged datagram from anything on the path put the session, and the player's password, in the clear on the first connection. **New `VieClientHandshake::accept_refusal()`** opts a handshake back in, for a link carrying nothing secret that would otherwise not connect at all (the zone-list lookup is the only such link in these repositories). `unencrypted()` implies it.
- **A forged `00 01` can no longer re-key a server connection into the clear.** Before a connection's session starts, a second connection request from its address re-runs the acceptors and replaces its cipher (`tests/rekey_window.rs` measures that window). With the first change there is no longer an acceptor in a default build willing to answer such a request.
- **The key `0x80000000` now resolves to VIE at both ends.** Its negation is itself, so the answer is both the VIE answer and a refusal; the reference server keys VIE with it, and the client used to read it as a refusal and run in the clear while the server encrypted.
- **Removed `cipher::vie_cipher`.** It returned a `NullCipher` for key 0 and both VIE paths called it with a key taken off the wire, which is how two of the above happened. Both now build a `VieCipher` directly. `VieCipher::new` and `NullCipher` are public, so the old behaviour is still writable — deliberately.

`tests/encryption_floor.rs` demonstrates each exposure and pins the fix; `docs/protocol/encryption.md` has a new section, and `docs/protocol/transport.md` says it at the handshake.

### docs (the three encryption eras)

Documentation only; no API change.

- **`docs/protocol/encryption.md` now opens with the three eras** — VIE, Continuum and OpenSec — what each one is, and where this project stands on each. **VIE** is expanded for the first time anywhere public: Virgin Interactive Entertainment, the game's original publisher. Linked from the README, `docs/protocol/README.md` and the protocol index.

### docs (the 31-bit checksum key space, and what an exe checksum match proves)

Documentation only; no API change beyond a field's doc comment.

- **A checksum key is a 31-bit number: `1..=0x7FFF_FFFF`.** `docs/protocol/checksums.md` gains a "key space" section with the evidence; `packets/s2c-18-security-seeds.md` states the range in the field table. A server drawing a key at random must bound the draw. Keys at or above `0x8000_0000` are outside the protocol: the implementations disagree there (the references divide a signed copy of the key, `oss-proto` divides unsigned, and the readings coincide exactly for every key in range), and a genuine SubSpace 1.34 client was measured stopping dead on one. The map-checksum description no longer presents negative keys as a live case, and `verification.md` records the case as moot rather than unconfirmed.
- **What a VIE exe checksum match proves, stated plainly:** that an implementation agrees with the same single 1990s transcription every available reference descends from — not that it is SubSpace 1.34, which nothing still measurable can establish. In `checksums.md`, with the limit noted on the `security-exe-checksum` row in `docs/conformance.md` and in `verification.md`.

### oss-proto (the Continuum security response is 42 bytes in build 0.38, 46 in 0.40)
- **Breaking: `SecurityResponse.continuum` is now `Option<(i16, Option<u32>)>`.** The map CRC-32 is optional on its own, because Continuum 0.38 sends the timer drift and stops there. A `None` CRC means the client reported none, which is not the same as reporting zero: a server must not compare it against the arena's map CRC.
- **Breaking: `SecurityResponse::CONT_LEN` is now 42**, the length build 0.38 sends — it was 46, which is what 0.40 sends. The 46-byte form, with the map CRC, is the new `SecurityResponse::CONT_CRC_LEN`. A length check written as `len != CONT_LEN` still compiles and now rejects the opposite form, so every such check needs revisiting.
- **New `SecurityResponse::is_continuum_len(len)`**, true for both, for servers that length-check before decoding.
- `decode` accepts 40, 42 and 46 bytes; `encode` writes the CRC only when there is one.

  Every captured response from a genuine Continuum 0.40 client is 46 bytes, with the map CRC-32 at offset 42; build 0.38 stops after the timer drift, for 42. A server that insists on either length logs an invalid length, leaves the challenge unanswered and kicks the other build's client a quarter of a minute later, naming the wrong cause — and insisting on 42 kicks the 0.40 client people actually play.

### docs (the `00 12` / `00 13` exchange, corrected)
- `docs/protocol/encryption.md` had `00 12` carrying a `u32` seed and the `00 13` reply at 86 bytes. Read off the 0.40 client: the reply is **88 bytes** (`00 13 00 00`, a seed, twenty `u32` words), the client **never reads the `00 12`** — no payload, no length gate — and the seed is derived locally rather than received, so nothing is echoed and nothing is re-keyed. `00 13` is client-to-server only. No server has been observed to send a `00 12`.

### oss-proto (billing permits, biller identity, arena name)
- **Breaking: `s2c::PlayerId.extra: Option<u8>` is now `arena: Option<Vec<u8>>`.**
  - Anything after the player id is the arena's name with its NUL. Continuum treats the last byte as the terminator, so a 4-byte packet is an empty name, and it drops packets over 19 bytes.
  - `PlayerId::MAX_ARENA_NAME` is 15.
  - Use `arena: None` for the 3-byte form the reference server sends.
- **Permit entries:**
  - A kind-`0x01` B2S `0x03` now decodes as the new `BillerToServer::Permit`, and a kind-`0x01` S2B `0x06` as `ServerToBiller::RemotePermit`. Both enums are `#[non_exhaustive]`, so existing matches still compile.
  - These layouts have no sound byte. Before, the first letter of the name was read as the sound.
  - `billing::PERMIT_KIND` is the kind byte.
- **`billing::BillingIdentity::parse`** splits a B2S `0x33` payload into the 128-byte SSC id and the rotating `u32` identity value. `BillerToServer::Identity` still keeps the raw bytes.
- **Docs:**
  - The pages for S2C `0x01` and `0x1C`, C2S `0x01`, core `00 02` (the 139-byte Continuum form), B2S `0x03` and `0x33`, and S2B `0x04` and `0x06` are updated, with sources.
  - Two pages were renamed to `b2s-03-zone-message-or-permit.md` and `s2b-06-remote-zone-message-or-permit.md`.

### oss-sim (validation review round 7: V1, V2, V3)
- **V1, breaking: `Context::max_ticks` is now a required `u32`, and `Context` no longer implements `Default`.**
  - Build it with `Context::new(max_ticks)`. Every other field starts strict (nothing happened), and you then set what the server saw.
  - `u32::MAX` trusts the client's clock, and the call site now has to say so.
  - `ClientClock::max_ticks` returns `u32`, which is 0 before the first `observe`, so a forgotten `observe` is strict rather than lax.
- **V2: the flash bit no longer lightens a finding.** The client sets it itself, so it explains a jump only with evidence:
  - the new `Context::portal_held` (the tracked loadout has portals); or
  - the energy signature of a warp to spawn: the ship could have reached full energy, and arrived with at most 1 point plus recharge since.

  `MotionVerdict::flash_explained` says when that happened. Otherwise a wall crossing is `ThroughWall` (100) whatever the bit says, and a flash teleport weighs at least 100. Tests cover an honest warp to spawn and an honest portal jump in the real world, and a pinned flash bit on a short wall hop.
- **V3:** the settings-coverage test counts and prints the `Use::Client` entries it couldn't check. With an oss-client checkout present, a missing file is a failure, not a skip. `OSS_CLIENT_DIR` names a checkout and makes checking it mandatory.

### oss-net (OpenSec client identities)
- **New capability `CAP_CLIENT_AUTH` (0x0002)** for servers that tie bans or accounts to a key. Proposed by SERVER and specified in `docs/protocol/opensec.md` (sections 4.6 and 6, reviewer questions 11–12).
  - The client puts its long-term identity key in the hello's padding, so the hello stays 90 bytes.
  - A server that accepts identities mixes `X25519(es, Ic)` into the keys, so a client without the private half can't complete the session.
  - Peers without it are unaffected; the existing vectors are byte-identical.
- **Server API:**
  - `OpenSecAcceptor::with_client_identities()`.
  - `Connection::peer_key()` then returns the client's key, **but only after a record from the client has authenticated.** At the `Connected` event it is still `None`, so read it when handling the login.
- **Client API:** `OpenSecClientHandshake::with_identity(key)`.
- **Other new items:**
  - `IdentityKey`, an alias of `ServerKey`, the long-term key-pair type;
  - `client_hello_with_identity` and `client_finish_with_identity`;
  - `SessionKeys::client_identity`.
- **Vectors:**
  - three new handshakes: both sides authenticated, client-only, and an identity a server ignores;
  - a low-order identity rejection;
  - an unoffered-`CLIENT_AUTH` rejection.

  `reject-client-hello` lines now carry the server's capabilities. The independent Python checker reproduces all of them.
- **Conformance:** `opensec.client_hello` and `opensec.client_keys` take an optional identity secret.

### oss-sim (validation hardened against false positives)
- **Reordered samples.** `check_motion` now checks a pair whose `next` is older than `prev` over the absolute time difference, and skips energy for it. Before, such a pair was checked over zero ticks. It is marked with the new `MotionVerdict::reordered`, and `Context::max_ticks` no longer applies to it.
- **Unaffordable spending** is now judged with the energy tolerance, like the other energy checks.
- **`Context::spent`** guidance now errs low:
  - count only shots *between* the two samples;
  - price them with the new `least_fire_cost`, which allows for flagger discounts, including ball carriers under `Soccer:UseFlagger`;
  - skip Super.
- **New `ClientClock`.** It produces `Context::max_ticks` from the highest lead the client's clock has shown over the server's. Packets bunched after a lag spike are never limited, whereas the earlier advice, "server elapsed time plus slack", gave false teleports for them. It guards against timestamp jumps; it is not a clock-rate check.
- **Docs:**
  - check about once a second against a sample a second old; a 1.5x speedhack passes every packet-to-packet check but fails that one;
  - prefer `Limits::for_loadout`;
  - don't check turret riders.
- **New tests:**
  - 20 seeds of the real simulation behind a bad connection (loss, 2–30 ticks of latency, duplicates, reordering, 1.5 s lag bursts), checked in arrival order: no findings;
  - a timestamp jump excusing a teleport is caught;
  - a late burst is not limited;
  - a 1.5x speedhack shows over one second.

### oss-net (OpenSec ready for review)
- **Wire change:** the OpenSec client hello is padded with zeros from 42 to 90 bytes, the size of the largest server hello, so a server never sends more than it received (no UDP amplification). `CLIENT_HELLO_LEN` is now 90. OpenSec isn't deployed anywhere, and both ends use `oss-net`, so nothing else changes. A 42-byte hello is now ignored.
- Clients reject a server hello that selects a capability they didn't offer, or whose static key gives a low-order X25519 result.
- The confirmation tag is compared in constant time.
- `docs/protocol/opensec.md` has been rewritten for external review. It now has:
  - a threat model with goals and non-goals;
  - exact server and client checks, in order;
  - retransmission and duplicate handling;
  - receiver pseudo-code;
  - an informal argument for each goal;
  - implementation requirements;
  - ten open questions for reviewers.
- The vectors (`tests/vectors/opensec.txt`) gained:
  - every intermediate value (public keys, X25519 outputs, OKM, confirmation tag);
  - nonces;
  - 6 client hellos a server must ignore;
  - 12 server hellos a client must reject, each breaking exactly one rule;
  - 6 replay-window sequences.
- New `tests/vectors/opensec_check.py`, an independent standard-library Python implementation written from the spec. It reproduces every vector.

### oss-sim (server-side validation)
- New `validate` module for anti-cheat: `check_motion(limits, map, prev, next, context, tolerance) -> MotionVerdict` asks whether a ship could have got from one reported state to the next, without stepping the world.
  - Bounds distance, reported speed, rotation, energy, wall passes and capability status bits over the elapsed time, all conservatively. Real flight with lossy sampling must always pass: the tests fly every ship type through walls, pillars and a wormhole with random inputs.
  - The verdict gives each quantity as a percentage of its bound, plus `findings()` and `worst()` with a rough `severity()` for trust scores.
  - `Context` carries what the server knows happened in between: a jump it caused, a refill, a nearby repel, energy spent on weapons, and a cap on elapsed time.
  - About 0.15 µs per call, and about 1.5 µs when the straight path crosses a wall. No allocation; integer only.
  - Also `Limits` (from settings or a tracked loadout), `MotionMap` (once per map), `energy_bounds`, `Sample`, `Tolerance`, `Finding` and `WallCheck`.
- New `Loadout` and `PrizeEffect`: stats, items, capabilities, gun and bomb levels, and the prize rules, without a `World`. `Loadout::spawn` replays the initial-bounty prizes from the prize seed.
  - `World::apply_prize` and `World::reset_loadout` now use it, so there is one copy of the rules. Their behaviour is unchanged.
- New `fire_cost(ship, Fired) -> i32` (milli-points) and `flagger_cost`, which the world's weapon code now uses too.
- Every `ShipSettings`, `ArenaSettings`, `FlaggerSettings` and `SoccerSettings` field is documented. That includes the fire-delay units and how the delays interact.
- Example `validate_bench`.

### oss-sim (moved here from oss-client)
- `oss-sim`, the deterministic 100 Hz ship, weapon and collision simulation, now lives in oss-core (decision U8), so the client's prediction and the server's anti-cheat run the same physics.
  - It was imported with its history (14 commits) from oss-client.
  - The crate name and public API are unchanged.
  - It stays MIT, and its behaviour follows the nullspace client (MIT), as before.
- Changes on arrival:
  - packaging metadata, a README and LICENSE;
  - the settings-coverage test reads the settings vectors from this repository, and checks the client-code claims only when an oss-client checkout sits alongside;
  - `missing_docs` is allowed in the crate for now. The API is documented progressively, starting with the new server-side validation API.

### oss-net (WebSocket relay, end to end)
- `tests/relay_e2e.rs` runs a client `Connection` through a real WebSocket relay to an `oss-net` `Server`, over loopback, with VIE and with OpenSec. It checks the subprotocol, the hello and welcome frames, 50 echoed packets and one big packet split across datagrams.
- New examples:
  - `relay_echo`: a WebSocket relay in front of an echo zone;
  - `browser`: `oss-net` compiled to WebAssembly with `web-sys`, connecting through the relay.

  Run in a real browser, the browser example completed an OpenSec session and got all 51 packets back. CI builds the browser example for wasm32.
- New dev-dependencies only, none added to the libraries: `tungstenite` on native targets; `wasm-bindgen`, `web-sys` and `js-sys` on wasm.

### Packaging (M7 groundwork)
- The published crates no longer contain `smallmap.lvl`, the reference server's GPL sample map:
  - `oss-formats` excludes `tests/fixtures`, and its test skips when the fixture is absent;
  - `oss-conformance` drops the map and its 34 checks (3,715 vector checks remain) and serves its own seeded synthetic map (`synth-a-plain.lvl`) in the live client checks.

  The repository's own tests still check `smallmap.lvl`.
- New `docs/implementing-a-client.md`: a step-by-step guide for outsiders, from connecting to answering security checks to checking a client with the conformance suite. The README now has a "Getting started" section.

### oss-conformance (billing mode)
- New mode `oss-conformance biller --bind ADDR [--zone HOST:PORT]`: the suite acts as an SSC billing server and checks the zone's billing client.
  - Checks: the connect packet and the optional capabilities announcement.
  - With `--zone`, it also checks a player's login relayed to the biller and back, and the logoff with the same connection id (8 checks).
  - Tested against the reference server's own packets; oss-server's `billing_ssc` passes all 8 end to end.
- Directory mode gains `--zone HOST:PORT` and a `registered-port` check. Without it, a zone registering the wrong port could pass `ping-reachable` whenever another program answered on that port. The `ping-reachable` result now names the address it pinged.

### oss-proto (settings layout)
- New `settings::layout() -> Vec<SettingLocation>` (`name`, `bit_offset`, `bit_len`): every named setting and its place in the settings packet. It is checked against the reference server's layout, and the conformance suite now uses it. A game simulation can use it to list the settings it does and doesn't read, mechanically (prompted by PRIVATE review L3).

### Docs (review fixes)
- `directory.md` now spells out the two sockets. The registration socket sends from any port (the reference binds port 0) and must not be bound to game port + 1. The ping socket listens on game port + 1, where the directory pings the registered port at the sender's address. The directory conformance check already followed this rule. (PRIVATE review C1.)
- `checksums.md`: the map checksum now names the original key `k` and a separate running sum (`sum += k XOR tile`), so the running sum can't be XORed by mistake. (PRIVATE review C2.)

### oss-conformance (ping port, directory mode)
- New live server checks:
  - `ping-port`: a zone answers a 4-byte ping on game port + 1 with its population and the echo;
  - `ping-population`: once the suite's player is in an arena, the population counts it (allowing for the reference server's cache).
  - oss-server passes both: 28 pass, 1 skipped.
- New mode `oss-conformance directory --bind ADDR`: the suite acts as a directory server and checks a zone's registration against the directory acceptance rules, then pings the zone on its game port + 1 (8 checks; `--repeat` also checks the 60 s interval). It is tested against the reference server's own registrations, including one whose long password directories would refuse.

### Docs (observations of the original server)
- `directory.md`:
  - zones register from an ephemeral port; directories take the game port from the packet. This corrects an earlier claim that the source port mattered;
  - new section on the zone ping port.
- `settings.md`: the original server encodes `MaxTimerDrift` as a quantised percentage while ASSS writes it raw. That is the only byte in which the original server's settings packet differs from ASSS's for the same configuration.
- `transport.md`: the original server's undocumented `00 05` answer to a VIE connection request is recorded as an open question.
- `verification.md`:
  - new levels: **Observed** (seen in the original server's traffic) and **Open**;
  - the settings packet, the map CRC-32 and the `0x29` size field are now backed by observations of the original server.

### oss-net (OpenSec backend)
- New optional feature `opensec-ring`: OpenSec records use ring's assembly ChaCha20-Poly1305 instead of RustCrypto's pure-Rust one.
  - It is two to three times faster per record (189 vs 325 ns for 16 bytes, 428 vs 1,084 ns for 491). At 500 players OpenSec drops from 5.3% to 4.2% of a core.
  - The wire format is the same: both backends produce the published OpenSec vectors and the RFC 8439 vector.
  - It is off by default because it compiles C and assembly and isn't for wasm. CI runs clippy and the tests with it.
- `docs/performance.md` has new soak results for every cipher at 100, 250, 500 and 1,000 players. It also explains why the portable Poly1305 must stay, answers whether the remaining gap is the floor (with `ring`, about 1.4 points over VIE at 500 players), and gives operators a budget.
- Docs: the biller user packet (`0x32`), identity (`0x33`) and score reset (`0x31`) pages now give the reference server's limits.

### oss-conformance (wider)
- The packet vectors now include every length form of the packets whose form is chosen by length. New: S2C `0x05` at 21 and 31 bytes, `0x28` at 16 and 18, and the one-entry 25-byte `0x29`, which must not be read as the 21-byte form. 3,749 vector checks.
- New live server checks:
  - `connect-repeat`: a repeated `00 01` is answered again with the same key;
  - `sync-clock`: the server time in `00 06` advances correctly;
  - `reliable-out-of-order-acked` and `reliable-order`: reliables arriving out of order are acknowledged and delivered in order;
  - `unknown-core-ignored`: `00 0D` and `00 0F` don't disturb the session.
- New live client check `arena-acks`: every reliable of the arena entry and the map transfer is acknowledged.
- `oss-server` passes all 26 applicable server checks; `oss-bot-sdk` passes all 15 client checks.

### Docs (per-packet pages)
- `docs/protocol/packets/` holds one page per implemented packet (135): 57 S2C, 32 C2S, 13 transport, 17 zone → biller, 12 biller → zone and 4 directory.
  - Each page gives the byte layout with offsets, the length, the oss-proto type, notes, the evidence level (23 vectors, 100 sources, 12 partly inferred) and how many conformance vectors exercise it.
  - The pages are generated by `oss-proto/tests/protocol_pages.rs`, and the test fails if a page is stale or a packet in the vectors has no page. Regenerate with `OSS_REGEN_DOCS=1`.
- New `wire::Field` and a `FIELDS` constant on every fixed-layout packet (field name, type, size and description, in wire order), with `Field::offsets`. The fixed-layout pages are rendered from it, and it can also drive dissectors or other tools.

### oss-proto (breaking: billing)
- `ServerToBiller::UserLogoff::score` is now `Option<PlayerScore>`. The reference server leaves the score out when it has none saved, which gives a 15-byte packet. The decoder used to reject that form; it now reads `None`, and encoding `None` writes the short form.
  - Senders: use `score: Some(..)` or `None` instead of truncating the bytes.
  - Billers: decode the 15-byte form instead of dropping it.
- Directory and SSC billing packets are now checked against reference-server vectors (`tests/billing_directory_vectors.rs`):
  - 7 zone registrations and 12 billing packets round-trip byte for byte;
  - every field of all 17 billing structs sits at the reference offset and size.
- `oss-conformance` runs them too (`packet.roundtrip s2b|b2s|directory`), for 3,744 vector checks in total.

### oss-net (OpenSec speed)
- At 500 players OpenSec now costs 5.3% of a core instead of 11.5% (336 instead of 738 ns per packet). The cause was the x86 backend choice of the `poly1305` dependency: its run-time AVX2 path is about three times slower than its portable backend for game-sized records. The portable backend is selected with `--cfg poly1305_backend="soft"`.
- This repository now sets that flag on x86 in `.cargo/config.toml`. Servers built from other repositories must set it themselves, or build with `-C target-cpu=x86-64-v3`.
- Measurements, the remaining floor (about 0.3 µs for a small record, 1 µs for a full one) and operator guidance are in `docs/performance.md`, section "OpenSec". `cargo bench -p oss-net -- opensec` gains seal and seal+open benchmarks.

### Docs
- `docs/protocol/verification.md` records the evidence behind every packet, transport behaviour, checksum and file format. Each item is at one of four levels:
  - **vectors**: checked byte for byte against an unmodified reference implementation;
  - **sources**: agrees with the reference server and at least one other source;
  - **partly inferred**: the fields of unknown meaning are named;
  - **project spec**.
- Every protocol and format page links to it.
- The packet tables already covered every implemented packet. Writing this page also resolved a naming conflict: S2C `0x1A` is a score reset (the client handler table and Subspace Server .NET), although ASSS names the constant `TIMEDGAME`.

### oss-conformance (new crate, MIT)
- A conformance suite any implementation can run (`docs/conformance.md`). The `oss-conformance` binary has three modes:
  - `vectors`: 3,725 offline checks from the published vectors, run through a line-based stdin/stdout adapter written in any language. They cover VIE, the exe/position/settings/map checksums, the settings layout of 1,692 keys, OpenSec, canonical encodings of every S2C/C2S/core packet, and relay frames.
  - `server HOST:PORT`: live checks of a server's transport, login, arena entry, map download and security exchange.
  - `client --bind ADDR`: live checks of a connecting client: login, acknowledgements, arena entry, map download, position checksums, time sync and security checksums.
- `oss-conformance adapter` serves the reference adapter. The library exposes `adapter::run`, `live::check_server` and `live::check_client`.
- Results: oss-core passes every vector; `oss-bot-sdk` passes the client checks; `oss-server` passes the server checks (one is skipped because it sent no security request).
- The vectors are embedded copies, tested against their sources:
  - `packets.txt` is generated from oss-proto's round-trip samples;
  - the synthetic map files are generated by oss-formats' tests;
  - both are refreshed with `OSS_REGEN_VECTORS=1`.

### oss-net
- `opensec::{seal_record, open_record, Direction}` seal and open single records at an explicit counter, for tests and interoperability.
- `opensec` re-exports `PublicKey` and `StaticSecret`, used by `server_respond` and `client_finish`.

### oss-net (performance)
- `examples/soak.rs` is a load and soak harness. It drives hundreds of simulated players through one `Server` with configurable loss, latency, jitter, position fan-out, reliable chat and churn, and reports server CPU, cost per packet, throughput, server heap and reliable delivery. Runs are reproducible.
  - Results and method: `docs/performance.md`.
  - With VIE, 500 players take about 3% of a core; with OpenSec, about 12%.
  - CI runs it with `--max-cpu 20`.
- Fixed per-packet allocations under load: the server's shared buffer pool was capped at 256 buffers. It now scales with the connection count, and connections are topped up to 16 buffers. At 500 players, allocations fell from about 27,700 to about 30 per second.
- New `Connection::queued_reliable()`: the reliable backlog (waiting plus unacknowledged), for back-pressure and metrics.

### oss-proto (breaking)
- `c2s::Rebroadcast`: the embedded packet is now private and never empty.
  - Build one with `Rebroadcast::new(target, packet) -> Option<Self>`, which returns `None` for an empty packet.
  - Read it with `packet()` or `into_packet()`.
  - `Default` is gone.
- Before this change an empty rebroadcast encoded to 3 bytes that decoding rejects. Now the encoder and decoder agree on every value, and the property test that found the mismatch still runs.

### oss-proto (property tests)
- Every packet now round-trips over arbitrary field values, tested with proptest (a dev-dependency only). Covered:
  - all S2C and C2S packets: 20,000 cases each;
  - core `0x00` packets: 20,000 cases;
  - billing and directory packets;
  - typed `Packet` impls, including the boxed ones.
- Fixed-layout packets get their generators from the packet macros. A compile-time exhaustive `match` plus a coverage test make sure every enum variant is generated.
- Constraint the tests surfaced: C2S `0x0A` (rebroadcast) must carry a non-empty inner packet. An empty one encodes to 3 bytes that the decoder rejects.

### oss-bot-sdk (new crate, MIT)
- A small layer over `oss-net` and `oss-proto` that turns a bot into one file. See the crate README and `examples/greeter.rs`, which greets players and answers `!ping`.
- `Session` is the sans-IO core. It handles:
  - connecting, with `Encryption::{Vie, OpenSec, OpenSecOrVie}`;
  - logging in, creating the account if the name is new;
  - entering an arena, then switching to the configured ship;
  - keeping the player list (`players`, `player`, `player_by_name`);
  - sending position updates;
  - answering security checks (settings, exe and map checksums, downloading the map once per arena).
- Events (`BotEvent`): `Connected`, `LoggedIn`, `LoginFailed`, `EnteredArena`, `PlayerEntered { player, initial }`, `PlayerLeft`, `Chat(ChatMessage)`, `Position`, `Kill`, `ShipChanged`, `FreqChanged`, `Packet` (anything else) and `Disconnected`.
  - Remote private messages are parsed into a sender and the text.
- Actions:
  - chat: `send_public`, `send_team`, `send_private`, `send_private_to` (in-arena or remote) and `reply`;
  - ship, team and arena: `set_ship`, `set_freq` and `go_arena`;
  - movement: `set_position` and `send_position_now`;
  - anything else: `send_packet` and `disconnect`.
- `run(addr, config, &mut handler)` is a blocking UDP loop. Closures `FnMut(&mut Session, BotEvent)` work as handlers.
- Tested against a scripted in-process zone. The greeter example was also run against the real `oss-server`: two bots logged in and entered the arena.

### oss-net (browsers)
- All three crates build for `wasm32-unknown-unknown` with default features. On that target, `os-entropy` takes its randomness from the browser's Web Crypto API (getrandom's `wasm_js` backend), so OpenSec works in browsers without extra setup.
- CI builds and lints the wasm target for every crate, and builds `oss-net` without features.
- New `relay` module: the `oss-relay.1` WebSocket relay framing for browser clients (spec in `docs/protocol/websocket-relay.md`).
  - `Frame` covers `Datagram`, `Hello`, `Welcome` and `Close`, with `decode` and `encode`, and `CloseReason`.
  - For byte streams: `StreamDecoder` (`push`, `next_frame`, `buffered`, `is_broken`) and `write_stream_frame`.
  - The codec is sans-IO and has a fuzz target, `net_relay`.

### Fuzzing
- `fuzz/`: cargo-fuzz targets for every decoder and for the transport, kept out of the workspace build (CI only checks that they compile). See `fuzz/README.md`.
  - Decoders: all C2S/S2C packets, core `0x00` packets, billing and directory packets, `.lvl`/eLVL, region bitmaps, `.lvz`, `.ossr`.
  - Transport: `Server` and an established client `Connection` fed arbitrary datagrams, interleaved with sends, big and sized transfers, and disconnects.
  - Ciphers: VIE with arbitrary keys; OpenSec records checked against a reference replay window, plus both handshakes.
  - Besides "no panic", targets check that decoded values re-encode to the same value and that no datagram exceeds `max_send`.
- Four minutes per target found no crashes, hangs or invariant failures. One harness finding: decoding a position or weapon packet keeps the received checksum, while encoding always writes a fresh one. That is intended, and now documented in the targets.

### Packaging
- crates.io-ready metadata for each crate: keywords, categories, homepage and documentation links, a README (its example compiles as a doctest), a LICENSE file, and docs.rs `all-features` for `oss-net`.
- `cargo package --workspace` passes.
- CI gains three jobs:
  - feature combinations and wasm32 checks;
  - an MSRV (1.88) check;
  - a packaging check.

### oss-net (OpenSec)
- `opensec` module, behind the default feature `opensec`. Specification: `docs/protocol/opensec.md`; vectors: `tests/vectors/opensec.txt`.
  - Server side: `OpenSecAcceptor::new(Option<ServerKey>, Entropy)`; `ServerKey` provides `from_secret`, `generate`, `public` and `secret_bytes`.
  - Client side: `OpenSecClientHandshake::new(&Entropy, pinned: Option<[u8; 32]>)` plus `.timeout(ms)`.
  - Also exposed: `OpenSecCipher` and the pure functions `server_respond` and `client_finish`.
  - Entropy: `os_entropy()` behind the feature `os-entropy`. Without that feature (e.g. for wasm), supply your own `Entropy`.
- `cipher::Fallback::new(primary, secondary, switch_after_ms)` switches handshakes when the primary gets no answer, for example OpenSec then VIE. A primary *failure* never falls back.
- New `Cipher` trait methods, both with defaults: `overhead()` (the connection shrinks packing to fit) and `peer_key()`. New `Connection::peer_key()` and `CipherKind::OpenSec`.
- `Server` now answers an exact duplicate of a connection request from a fresh connection by resending its cached reply, instead of re-keying.
- `oss-net` builds for `wasm32-unknown-unknown` with `--no-default-features --features opensec`.

### oss-formats (replay)
- `replay`: `.ossr` replay files.
  - Types: `Replay { records, truncated }` and `Record { kind: RecordKind, time_ms, data }`.
  - Record kinds: `Meta`, `ServerPacket`, `ClientPacket`, `File`, `Marker`, `Other(u8)`.
  - Reading: `Replay::parse` handles plain or zlib bodies and tolerates truncation. Helpers: `meta_value`, `files`, `duration_ms`, `seek`.
  - Writing: `to_bytes(compress)`. A streaming recorder uses `header(flags)` and `write_record(..)`.
- Docs: `docs/formats/replay.md`.

### oss-proto (directory, billing)
- `directory`: `ZoneUpdate` (server registration datagram, with an `is_acceptable()` check that mirrors directory servers), `DirPing`/`DirPong`, `ZoneListRequest`, `ZoneList`/`ZoneEntry`. Default ports `CLIENT_PORT` (4990) and `UPDATE_PORT` (4991).
- `billing`: `ServerToBiller` and `BillerToServer` enums covering every documented packet, plus `UserLogin`, `BillerLogin`, `PlayerScore` and the `login_result` codes. Each enum has `decode`, `encode` and `to_bytes`, with `Unknown` as the fallback.
- Docs: `docs/protocol/directory.md`, `docs/protocol/billing.md`.

### oss-net (send options)
- `Connection::send_with(&[u8], SendFlags)` and `Server::send_with`. `SendFlags { reliable, priority: Priority::{Low, Normal, High, Urgent}, droppable }`, plus the constants `SendFlags::RELIABLE` and `UNRELIABLE`.
  - Unreliable packets flush in priority order.
  - `Urgent` is sent at once in its own datagram.
- `Config::unreliable_budget: Option<usize>` caps unreliable bytes per flush. When the budget runs out, droppable packets are discarded (counted in `Stats::dropped_outgoing`) and the rest wait for the next flush. `send(p, reliable)` is unchanged.

### Map vectors, deny
- Synthetic map-checksum vectors run in CI with no binary fixtures: `tests/synthetic_maps.rs` regenerates the four seeded maps (verified against the recorded size and CRC-32). `smallmap.lvl`, the reference server's default map, is a committed fixture with its 33 vectors.
- **Behaviour change:** `Level::to_bytes` no longer pads the tileset before the eLVL section, so files whose metadata starts at an unaligned offset rewrite byte for byte. For new files, build the tileset with `Tileset::from_bitmap(&bmp)`, which pads to 4 bytes.
- `deny.toml`: `unmaintained = "workspace"`.

### Reference vectors (compiled C)
- Test fixtures are now generated by running the unmodified reference implementations. They cover:
  - VIE key exchange, tables and per-packet crypto: 16 keys, 1,584 records (`oss-net/tests/vectors`);
  - position, settings and VIE exe checksums, and both settings packets with every field's bit offset (`oss-proto/tests/vectors`);
  - map checksums (`oss-formats/tests/vectors`; env-gated because the maps are not committed).

  All of them match.
- **Behaviour change:** `checksum::map_checksum` now wraps coordinates modulo 1024, as the reference server does for keys ≥ `0x80000000`. The closure always receives 0..1024.
- New `Level::server_tile_grid() -> (TileGrid, GridStats)` expands big objects: large asteroid 2×2, wormhole 5×5, space station 6×6. Use it for the map checksum. Tile number constants are in `lvl::tile`.

### oss-net (hot path, cipher kind)
- `Connection::recycle(Vec<u8>)` and `Server::recycle(Vec<u8>)` return buffers from `poll_transmit` and `Event::Packet` for reuse. When callers recycle, a connected `Connection`/`Server` performs **zero heap allocations per packet** in steady state, enforced by `tests/alloc_free.rs`.
- Internals: pooled buffers, a ring buffer for reliable receive, and clusters packed straight into the outgoing datagram.
- VIE encryption is about 20× faster (155 ns per 512-byte packet).
- `cargo bench -p oss-net --bench transport` (criterion) measures VIE encrypt/decrypt, a reliable 64-byte round trip, and a 20-packet cluster pass.
- `Cipher::kind() -> CipherKind { None, Vie, Continuum, Other }`, with a default of `Other`. External ciphers should override it.
- `Connection::cipher_kind() -> Option<CipherKind>`.
- `Connection::connect_protocol() -> Option<u16>` returns the protocol word from the client's `00 01` (0x0001 SubSpace, 0x0011 Continuum) on server-side connections. Use it, or `cipher_kind`, for the login length check.

### oss-net
- `Connection` (either end, sans-IO):
  - Construction: `client(cfg, Box<dyn Handshake>, now)`, `server(cfg, Accept, now)`.
  - Driving: `handle_datagram`, `tick`, `flush`, `send(&[u8], reliable)` (anything over 506 bytes goes as reliable big data), `send_sized` / `cancel_outgoing_sized` / `cancel_incoming_sized`, `disconnect`.
  - Output: `poll_transmit`, and `poll_event` returning `Event::{Connected, Packet, SizedProgress, SizedIncomingCancelled, SizedSent, SizedCancelled, Disconnected}`.
  - Status: `stats`, `rtt_ms`, `server_ticks(now)`, `peer_counts`, `next_timeout`.
  - `Config::{client, server}` expose public tunables; `ticks(now_ms)` converts to protocol ticks.
- `Server<A>`: `new`, `add_acceptor`, `max_connections`, `handle_datagram(now, addr, &[u8])`, `tick`, `send`, `connection(_mut)`, `disconnect`, `poll_transmit -> (A, Vec<u8>)`, `poll_event -> (A, Event)`.
- `cipher`:
  - Traits: object-safe `Cipher` (including `handle_core` for in-session subtypes ≥ 0x10, and `poll`), `Handshake`, `Acceptor`.
  - Supporting types: `Accept`, `Step`, `CipherContext`.
  - Implementations and helpers: `NullCipher`, `VieAcceptor`, `NullAcceptor`, `VieClientHandshake`, `vie_cipher`, `parse_connect`.
- `vie`: `VieCipher`, `client_key_from_seed`, `server_key_for`.

### oss-proto (rng)
- `VieRng`: the shared prize/door generator, with `new(seed)` and `next_u32()`; it also implements `Iterator`.

### docs
- `docs/protocol/` adds pages on transport, encryption, game packets, settings and checksums.

### oss-formats
- `Level::parse(&[u8]) -> Result<Level, FormatError>` / `Level::to_bytes()`: `.lvl` files with optional tileset (`Tileset { bytes }`, raw BMP incl. file header), optional eLVL `Metadata`, `tiles: Vec<TileEntry>` in file order. Well-formed files rewrite byte for byte.
- `Level::tile_grid() -> TileGrid` (dense 1024x1024, `get(x, y)`, `set`, `cells()`); `Level::set_tiles_from_grid`.
- `Metadata { reserved, chunks: Vec<Chunk> }`; `Chunk::{Attribute, Region, TileData, Other}`; helpers `attribute(key)`, `attributes()`, `regions()`.
- `Region { chunks: Vec<RegionChunk> }`, `RegionChunk::{Name, Tiles, Base, NoAntiwarp, NoWeapons, NoFlagDrops, AutoWarp, Code, Other}`; helpers `name()`, `tiles() -> RegionBitmap`, `is_base()`, `no_antiwarp()`, `no_weapons()`, `no_flag_drops()`, `auto_warp()`.
- `RegionBitmap` (1 bit per tile): `contains`, `set`, `iter`, `count`, `decode(rTIL bytes)`, `encode()`.
- Crate is `no_std` + `alloc`.

### oss-proto
- `ClientSettings` (S2C `0x0F`, 1428 bytes): wire-shaped arrays (`bits`, `ships: [ShipSettings; 8]`, `longs`, `spawns: [SpawnPosition; 4]`, `shorts`, `bytes`, `prize_weights`) with named getters/setters (`ships[i].maximum_speed()`, `set_radius(..)`, `door_mode()`, ...). `decode(&[u8])`, `encode(&mut Vec<u8>)`, `to_bytes()`; exact for every byte.
- Config-name tables for servers filling settings generically: `SHIP_NAMES`, `LONG_KEYS` (+ `LONG_KEYS_X1000`), `SHORT_KEYS`, `BYTE_KEYS`, `PRIZE_WEIGHT_KEYS`, `SHIP_LONG_KEYS`, `SHIP_SHORT_KEYS`, `SHIP_BYTE_KEYS`, bitfield tables `ARENA_BITS`, `SHIP_MISC_BITS`, `SHIP_WEAPON_BITS` (`(key, lo, width)`), helpers `get_bits`/`set_bits`.
- `checksum`: `crc32`, `crc32_update`, `position_checksum`, `settings_checksum(key, &packet_bytes)`, `map_checksum(key, |x, y| tile)`, `map_crc32(&grid_cells)`, `vie_exe_checksum(key)`.
- `wire::{Reader, Writer}`, `FixedStr<N>` (NUL-padded text fields, raw bytes preserved).
- Crate is `no_std` + `alloc`.

### oss-formats (lvz)
- `Lvz::parse` / `to_bytes` (byte-exact; compressed bytes kept as stored), `Section { name, file_time, decompressed_size, stored }`, `Section::data()` (inflate), `Section::new(name, time, data)` (deflate), `Section::objects(&ObjectSection)`, `Lvz::object_sections()`.
- `ObjectSection { version, objects: Vec<ObjectData>, images: Vec<ImageDef> }`. `ObjectData` is `oss_proto::ObjectData` (re-exported), with accessors for map/screen coordinates, layer, mode, display time.
- New dependencies: `oss-proto`, `miniz_oxide` 0.8 (MIT/Zlib/Apache-2.0, `no_std` + alloc).

### oss-proto (game packets)
- `s2c` and `c2s` modules: a struct per packet type implementing `Packet` (`TYPE`, `decode(&[u8])` with type byte, `encode`, `to_bytes`), type-byte constants in `s2c::kind` / `c2s::kind`, and dispatch enums `S2CPacket` / `C2SPacket` (`decode`, `encode`, `to_bytes`, `kind()`, `From<T>` for each packet, `Unknown { kind, data }` fallback). `Settings` and `Registration` variants are boxed.
- Multi-length packets: `PlayerId.extra`, `SpecData::{ExtraData, Player}`, `MapFilename::{Single, Files}`, `GoArena.optional_graphics` (26/27), `Login` (101/165; `ContLogin` wraps the 0x24 form), `MapRequest.index`, `SecurityResponse.continuum` (40/46), `Bricks` (empty = clear).
- **Breaking:** S2C position packets now carry `tail: PositionTail { None, Energy(u16), Extra(ExtraPositionData) }` (lengths 16/18/26 and 21/23/31) instead of `extra: Option<_>`.
- Shared structures in `common`: `PlayerData` (64-byte S2C 0x03 records, concatenatable), `Brick`, `DamageData`, `ObjectToggle`, `ObjectChange`, `SmallBatchedPosition` / `LargeBatchedPosition` / `PackedMotion` (0x39/0x3A), constants `chat_type`, `prize`, `object_change`; `c2s::client_features`, `c2s::arena_type`, `s2c::login_code`.
- `wire::Raw<N>` for long raw byte fields (banners).
