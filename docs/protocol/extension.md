# Extension frame and capability handshake

Licence: [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). Implemented in `oss-proto` (`ext`, `ext::voice`, `ext::pos`, `ext::rate`, `ext::compress`, `ext::commands`, `ext::settings`, `ext::banners`). The normative text is the `extension-packet` and `voice-menu` pages of the [Open SubSpace extension spec](https://github.com/subspace-foundation/subspace-extensions) (`extension-packet` 0.19.0, `voice-menu` 0.2.0, `position-rate` 0.1.0, `compression` 0.1.0, `commands` 0.1.0, `pack-settings` 0.1.0, `banners` 0.1.0, draft); this page summarises what the codec does. Its conformance vectors run in `crates/oss-proto/tests/ext_vectors.rs`.

## Status: provisional type byte

Every Open SubSpace extension travels in one packet type, in both directions: **`0x40`** (`s2c::kind::EXT`, `c2s::kind::EXT`, `ext::TYPE`). It lies above every type the original protocol uses. **The value is provisional**: it becomes final once unmodified Continuum clients are shown to ignore an S2C `0x40` without disconnecting, and servers without extension support are shown not to kick a C2S `0x40` ([oss-core#2](https://github.com/subspace-foundation/oss-core/issues/2)). If the client test fails for `0x40` but passes for `0x26`, the type byte becomes `0x26` and nothing else on this page changes.

`S2CPacket` and `C2SPacket` decode a `0x40` packet as `Unknown`, as before, so classic code paths are unchanged; a peer that negotiated extensions passes its bytes to `ext::Frame::decode`.

## Who sends what, when

- A client that wants extensions sends `CAPS` once, reliably, right after the login response. Original clients never do, and a server MUST NOT send any extension frame to a peer that has not sent a valid `CAPS`.
- A server with extension support answers with `CAPS_ACK`. Until then the client sends nothing else on `0x40`; after 5 seconds without an answer it carries on as a classic client. Gameplay never waits for the handshake.
- Login packets are not changed, and no other new packet type is used. New features are new `msg` values, new capabilities, or pack `DATA`.

## Frame header (8 bytes, little-endian)

| Offset | Type | Field | Meaning |
|---|---|---|---|
| 0 | u8 | `type` | `0x40` |
| 1 | u8 | `proto` | `1` |
| 2 | u8 | `msg` | message, below |
| 3 | u8 | `flags` | bit 0: long (payload runs to the end of a sized transfer, `len` = 0); other bits sent as 0, ignored |
| 4 | u16 | `pack_idx` | `0xFFFF` for control messages, else the pack's session index (`DATA` only) |
| 6 | u16 | `len` | payload length (0 with the long flag) |
| 8 | | payload | |

A datagram frame is at most 480 bytes, or `max_datagram − 32` once that capability is granted; a frame in a sized transfer is at most 16 MiB. The long flag is only valid in a sized transfer.

## Messages

| msg | Name | Direction | Body |
|---|---|---|---|
| `0x01` | `CAPS` | C2S | `u8 ext_protocol`, `u8 api_version`, capability list, `u8 pack_count`, pack entries |
| `0x02` | `CAPS_ACK` | S2C | `u8 ext_protocol`, capability list, `u8 pack_count`, listed pack entries (see [Listed pack entries](#listed-pack-entries)); `pack_count` is 0 when `pack_list` is granted |
| `0x03` | `PACK_WANT` | C2S | `sha256[32]`; optional `u8 want_flags`, sent only when a bit is set: bit 0 asks for `PACK_BLOB`, not a mirror (`Message::PackWantNoLocation`), the one fallback after a failed mirror fetch; bits 1–7 ignored |
| `0x04` | `PACK_BLOB` | S2C | `sha256[32]`, `u32 zip_len`, archive (normally a long frame in a sized transfer) |
| `0x05` | `PACK_UNAVAILABLE` | S2C | `sha256[32]`, `u8 reason` (1 not found, 2 refused, 3 busy) |
| `0x06` | `COMPRESSED` | both | `u8 algorithm` (`0x01` zstd), `u32 raw_len` (1–16 MiB), one zstd frame: a whole packet, compressed. Control (`pack_idx` `0xFFFF`), sent reliably; see [Compression](#compression) |
| `0x10` | `DATA` | both | opaque, owned by the pack at `pack_idx` |
| `0x11` | `TILE_LAYER` | S2C | `u8 kind` and its fields: the live tile overlay, see [tile-layer.md](tile-layer.md). The frame carries it as bytes (`Message::TileLayer`); `ext::tile` reads it |
| `0x12` | `SHIP_VISUAL` | S2C | `u16 pid`, `u16 radius_px` (0–1024, 0 the stock radius), `u8 ship_kind` (0–7), `u8 vis_flags`; bit 0 set: `u16 sprite_id` (1–65535) and `u16 sheet_pack_idx` (the receiver's `pack_idx` of the sheet's pack, never `0xFFFF`) follow. Out-of-range values are `malformed` both ways (`ShipVisual`, `ShipSprite`) |
| `0x17` | `PACK_LIST` | S2C | `u16 total` (packs in the whole list, the same in every frame), `u8 count` (at most `total`), listed pack entries; see [Pack list](#pack-list) |
| `0x1B` | `PACK_LIST_ADD` | S2C | `u8 count` (1–255), listed pack entries: packs the zone added during the session; see [Pack list](#pack-list) |
| `0x1C` | `BANNER_SEQ` | S2C | a player's banner sequence, or the arena's banner options. The frame carries it as bytes (`Message::BannerSeq`); `ext::banners` reads it |
| `0x1D` | `BANNER_SEQ_SET` | C2S | the client's own banner sequence, as bytes (`Message::BannerSeqSet`); `ext::banners` reads it |
| `0x1E` | `HUD_POLICY` | S2C | `u8 version` (0; any other value is `malformed`, even in a body too short for the rest), `u16 pack_slots` (bits 0–9 the HUD slots packs may take; bits 10–15 sent as 0, ignored), `u8 flags` (bit 0: personal HUD styles may run). Sent only to a client granted `hud_layout`, on each arena entry; `ext::hud_policy` gives the one in force |
| `0x1F` | `STAFF_LEVELS` | S2C | `u8 version` (0), `u8 full` (1 replaces the list, 0 updates it), `u16 count`, `count` × (`u16 pid`, `u8 level`: 0 none, 1 mod, 2 smod, 3 sysop). A level above 3, a `full` other than 0 or 1, or a pid twice is `malformed`. Control, sent only when `staff_levels` was granted, in reliable datagrams within the frame limit, never in a sized transfer (`StaffLevels`; `split_staff_levels` builds the frames, `StaffList` keeps a client's tags) |
| `0x20` | `LEVEL_FILE` | S2C | `u8 version` (0), `u32 stay` (the receiver's arena stay, from 1), `u32 seq` (the file's swap number in the arena, from 1), `u8 action` (1 swap, 2 removal), `u8 name_len` (26), the name (`zlgfx-`, 16 lower-case hex digits, `.lvz`); a swap then `32 sha256`, `u32 size` (1–8388608) and the file. Any other value is `malformed`; fewer than `size` bytes of file is `truncated`. Control, sent only when `level_file_swap` was granted, reliably: a removal or a swap within the frame limit in a datagram, a larger swap in a sized transfer (`LevelFile`, `LevelFileAction`). What a client does with it, its stays, kept `seq` and level file check, is the client's |
| `0x22` | `PACK_LOCATION` | S2C | `sha256[32]`, `u32 size` (1–4194304), `u16 url_len` (9–400), the mirror URL (`https://` in lower case, a host of letters, digits, `.` and `-` with an optional port, no credentials, no `#`, printable ASCII). Anything else is `malformed`. Control, sent only when `pack_http` was granted, in answer to `PACK_WANT`: fetch the archive from the mirror and check its length and hash (`PackLocation`, `ext::mirror`) |
| `0x23` | `PACK_HAVE` | C2S | `sha256[32]`: the client fetched this archive from a mirror and holds the pack; a server counts a mirrored pack for arena entry only then (`ext::mirror::MirrorHold`) |

`0x14` `CMD_LIST_REQ` (C2S), `0x15` `CMD_LIST` and `0x16` `CMD_LIST_CHANGED` (S2C) are command discovery, control messages sent only when `commands` was granted. The frame carries their bodies as bytes (`Message::CmdListReq`, `CmdList`, `CmdListChanged`); see [Command discovery](#command-discovery).

`0x18` `SETTINGS` (S2C), `0x19` `SETTINGS_SET` (C2S) and `0x1A` `SETTINGS_RESULT` (S2C) are pack settings, control messages sent only when `pack_settings` was granted. The frame carries their bodies as bytes (`Message::Settings`, `SettingsSet`, `SettingsResult`); see [Pack settings](#pack-settings).

`0x1C`–`0x1E` are control messages sent only when `animated_banners` (`BANNER_SEQ`, `BANNER_SEQ_SET`) or `hud_layout` (`HUD_POLICY`) was granted.

`0x13` is reserved for `POS_EXT`, extended positions for peers granted `positions_ext`: designed in [positions-ext.md](positions-ext.md) and implemented in `ext::pos` (`Message::PosExt`).

A pack entry is `u8 id_len` (1–64), the id (lower-case letters, digits, `.`, `-`, `_`), `u16` major, minor and patch, and the archive's `sha256[32]`. Bytes after a body's last field are ignored, so later minor versions can append fields.

### Listed pack entries

`CAPS_ACK`, `PACK_LIST` and `PACK_LIST_ADD` list packs the same way (`AckPack`): a pack entry, then `u8 pack_flags` and `u16 pack_idx` (the pack's session index, never `0xFFFF`, unique in the list).

- `pack_flags` bit 0 is required and bit 1 optional; exactly one is set, or the entry is `malformed`.
- Bit 2 marks a **signed entry**: the 32-byte Ed25519 public key and the 64-byte signature from the pack's signature file follow `pack_idx`, 96 bytes in all (`AckPack::signature`, `PackSignature`). A zone sends them only to a client granted `pack_signatures`.
- `signature: Some` means a signature is present, not that it is valid: oss-proto does not verify it, and the zone sending one proves nothing by itself. Before a client treats the pack as signed, it checks, in this order (`pack-format` 0.16.0, "Where a signature travels"):
  1. the SHA-256 of the archive bytes it holds, received in `PACK_BLOB` or read from its cache, equals the entry's hash;
  2. the archive passes the archive checks;
  3. the manifest's `pack_id` and `version` equal the entry's;
  4. the signature verifies against the client's own trusted keys, never keys the zone sent.
- A `CAPS_ACK` that does not grant `pack_signatures` but holds a signed entry is `malformed`, both when decoding and when encoding. `split_pack_list` and `split_pack_list_add` don't know the grant, so a sender clears the signatures before splitting for a client that was not granted it.
- An unsigned entry is `1 + id_len + 6 + 32 + 3` bytes; a signed one is 96 bytes more, so fewer signed entries fit in a frame.

### Pack list

With `pack_list` granted, the `CAPS_ACK` lists no packs and the list follows in `PACK_LIST` frames, as many entries in each as fit within the frame limit and at most 255 (`split_pack_list`). An empty list is one frame with `total` 0, so the client knows the list is complete. A `PACK_LIST` whose `count` is above its `total` is `malformed`.

`PackListBuilder` puts the list back together in arrival order. A frame whose `total` differs from the first, one that would take the list past `total`, or one with a `pack_idx` already in the list is `malformed` and dropped whole, leaving the list as it was. Once the `PACK_LIST` frames reach `total` entries the list is complete.

Packs the zone adds later in the session follow in `PACK_LIST_ADD` frames (`split_pack_list_add`; an empty update sends none). They are added after the list with `PackListBuilder::add_more`. One that arrives before the list is complete, has no entries, or repeats a `pack_idx` is `malformed`.

## Capabilities

Each entry is `u8 cap_id`, `u8 value_len`, value.

| cap_id | Name | Value |
|---|---|---|
| `0x01` | `positions_ext` | none |
| `0x02` | `tile_layer` | none |
| `0x03` | `ship_visual` | none |
| `0x04` | `compress` | algorithm ids in preference order: `0x01` zstd |
| `0x05` | `max_datagram` | `u16`, 512–1400 |
| `0x06` | `transport` | transport ids in preference order: `0x01` QUIC |
| `0x07` | `login_token` | none |
| `0x08` | `position_rate` | `u8` delay, 1–100 ticks |
| `0x09` | `commands` | none: the client may ask for the commands the player may use |
| `0x0A` | `personal_packs` | list of `u8` scope ids, in preference order: `0x01` all, `0x02` hud_style (only personal HUD styles; `ext::personal_scope`). Granted, the client may run the player's own packs in this zone; not granted, they stay off |
| `0x0B` | `pack_list` | none: the pack list follows `CAPS_ACK` in `PACK_LIST` frames |
| `0x0C` | `pack_settings` | none: the zone sends each pack's settings for the player's arena; see [Pack settings](#pack-settings) |
| `0x0D` | `own_graphics` | none: the client may draw the pilot's own graphics for the pilot alone |
| `0x0E` | `animated_banners` | none: players' banners may be sequences of frames, in `BANNER_SEQ` and `BANNER_SEQ_SET` (`ext::banners`) |
| `0x0F` | `hud_layout` | none: the zone sends `HUD_POLICY` on each arena entry |
| `0x10` | `pack_signatures` | none: listed pack entries may carry the pack's signature; see [Listed pack entries](#listed-pack-entries) |
| `0x11` | `staff_levels` | none: the zone may send `STAFF_LEVELS`, the staff levels of players in the arena, for the client's player list |
| `0x12` | `level_file_swap` | none: the zone may send `LEVEL_FILE`, a live swap or removal of one of the arena's graphics files |
| `0x13` | `pack_cues` | none: the zone may send `CUE`, one of a pack's own sounds or its music (`ext::cues`) |
| `0x14` | `pack_http` | none: the zone may answer `PACK_WANT` with `PACK_LOCATION`, sending the client to a mirror; a client offers it only while its player allows mirror fetching |

In `CAPS`, unknown capabilities are skipped and unknown ids in a list are dropped. In `CAPS_ACK`, every capability must be known and a list must name exactly one id. A `CAPS_ACK` may only grant what the `CAPS` offered (`ext::check_ack`): a client that receives one granting more ignores it and stays classic. A granted `position_rate` delay must be at least the offered one.

## Compression

With `compress` granted (zstd is the only algorithm), either side may send a large reliable packet as a `COMPRESSED` frame instead (`ext::compress`). `compress` returns the frame only when the rules allow it and it is shorter than the packet; otherwise the packet goes as it is. `decompress` returns the packet inside, which is then handled as if it had arrived reliably by itself (an inner `0x40` frame as if by sized transfer); without the grant it returns `None` and the frame is ignored, so a peer that did not negotiate compression is unaffected.

- **What is compressed:** reliable packets of at least 1024 bytes. Never core type `0x00`, C2S position `0x03`, S2C positions and map packets (`0x05`, `0x28`, `0x39`, `0x3A`, `0x2A`: maps stay zlib), `CAPS` and `CAPS_ACK`, `PACK_BLOB` and `POS_EXT` (already compact), or `COMPRESSED` itself.
- **What is accepted:** one zstd frame with no dictionary, a window of at most 8 MiB, a content size (if given) equal to `raw_len`, output of exactly `raw_len` bytes and a matching checksum (if present), and nothing after the frame. Decoding stops as soon as the output would pass `raw_len`, so a small frame cannot expand into a large allocation: block headers are checked before any block is decoded, and an RLE or raw block that would overrun is refused without decoding it.
- **Errors**, in the spec's order: short body `truncated`; other algorithm, `raw_len` 0 or a bad frame header `malformed`; `raw_len` over 16 MiB or output past it `oversize`; an undecodable block or checksum mismatch `malformed`; input ending early (including inside the checksum) `truncated`; short output or trailing bytes `length_mismatch`; an inner packet that is never compressed `malformed`.

The codec uses `ruzstd` (MIT, pure Rust, `no_std`), behind the `zstd` feature, which is on by default. Without it the sending rules, body and header checks stay available and only `compress` and `decompress` are absent.

## Position rate

A client granted `position_rate` sends positions every granted `delay` ticks instead of the arena's `Misc:SendPositionDelay`, when that is shorter; the settings packet is unchanged, so classic clients keep the arena's rate. The server sends every packet of such a fast sender only to recipients that hold the capability and see the sender on screen. Every other recipient, including radar-only ones, gets a plain position only when `ext::rate::Thinner::due` says so: one per classic interval, on a fixed grid of `floor(time / interval)` slots. Packets with a weapon, and packets sent to every player, are always due.

## Command discovery

`ext::commands` reads and writes the three bodies of the `commands` page. A `CMD_LIST_REQ` holds `u32` the revision the client has, 0 for none. The server answers with a `CMD_LIST`:

- `u32` revision (never 0), `u8` flags (bit 0 `unchanged`), `u16` count (at most 1024), then the entries.
- Each entry has a name (`u8` length, 1–32 of `a-z 0-9 _ - .`, unique) and `u8` targets (bits none 1, player 2, team 4, arena 8; at least one).
- Then category (≤32 bytes), args (≤128) and summary (≤160), each behind a `u8` length, and help (≤2048 bytes, `u16` length).
- Text is UTF-8 with no control characters; only help may hold `\n`.
- The body is at most 256 KiB, so a long list goes in a sized transfer.

`commands::answer` gives `unchanged` with no entries when the held revision is current. `CMD_LIST_CHANGED` holds `u32` the new revision; the client then asks again.

## Pack settings

`ext::settings` reads and writes the three bodies of the `pack-settings` page. A zone keeps, per arena and per pack id, a revision (0 until the first write) and an **entries list**: `u8` count (≤ 64), then per entry a `u8`-length key (1–32 bytes of `a-z 0-9 . _ -`, strictly ascending) and a `u16`-length value (1–8192 bytes; in a change, 0 deletes). Keys and values together are at most 16384 bytes, so a list is at most 16577 bytes (`settings::MAX_LIST`).

Every arena entry has an **epoch** (`u32`): the server counts a player's arena entries, and a change carries the epoch of the settings it was made against, so a change sent in one arena is never applied in another.

- `SETTINGS`: `u16 pack_idx` (the receiver's), `u32 epoch`, `u32 revision`, `u8 flags` (bit 0 `can_write`, a hint for the pack's interface), then a chunk.
- `SETTINGS_SET`: `u16 pack_idx`, `u8 request` (1–255), `u32 epoch`, `u32 base` (the revision the change was made against), then a chunk of a changes list.
- `SETTINGS_RESULT`: `u16 pack_idx`, `u8 request`, `u8 status` (0 ok, 1 denied, 2 stale, 3 too_large, 4 invalid, 5 unavailable, 6 busy), `u32 revision`.
- A chunk is `u16 total`, `u16 offset`, `u16 chunk_len` and the bytes. Lists are sent as reliable datagrams within the frame limit, never in a sized transfer, so they stay in order with the arena entry: `split_settings` and `split_set` cut them (455 bytes a chunk at the default 480-byte limit, after 17 fixed bytes), and an `Assembler` joins them. A chunk at offset 0 restarts; one that does not continue the list is `malformed` and drops it.
- `Store::apply_write` is the server's rule for a completed write: denied, stale (another epoch), invalid, stale (another base), too_large in that order. A change that changes nothing is `ok` with the revision unchanged, and the server need not save or broadcast it; otherwise all changes apply at once and the revision goes up by one.

## Errors

Every decode error means the frame is dropped. An unknown `proto` or `msg` (`ExtError::is_ignorable`) must be ignored silently, and no extension error is a reason for a client to disconnect. The decoder checks in the spec's order so that the error matches the vectors: type, `proto`, header length, size limit and long flag, `len`, `msg`, `pack_idx`, then the body field by field.

## Voice Menu `DATA`

The first pack's payloads (`ext::voice`), carried in `DATA` on its `pack_idx`:

| Type | Name | Direction | Body |
|---|---|---|---|
| `0x01` | `PLAY_REQ` | C2S | `u8 clip_id` (1–N) |
| `0x02` | `PLAY` | S2C | `u8 clip_id`, `u16 pid` of the player who asked |
| `0x03` | `NACK` | S2C | `u8 reason` (1 invalid clip, 2 too fast, 3 unknown phrase, 4 silenced, 5 not allowed), then optionally `u16 seconds` left (reason 4) |
| `0x04` | `SAY_REQ` | C2S | `u8 voice`, `u8 len` (1–8), `len` letters `a`–`z`: the phrase code |
| `0x05` | `SAY` | S2C | `u16 pid`, `u8 scope` (1 global, 2 team), `u8 voice`, then the code as in `SAY_REQ` |

The server alone judges the clip id and the per-player rate (by default one request per 2 seconds), and never relays a `PLAY` or `SAY` from a client.

Phrases (0.2.0) come from the pack's phrase table, `assets/voice/phrases.txt`, which `ext::voice::PhraseTable` parses (`voice`, `menu` and `say` records, tab-separated). The server sends a phrase's text as the player's own public or team chat, with `{square}` filled by `ext::voice::square`, then `SAY` to the recipients who hold the pack.
