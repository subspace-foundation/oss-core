# Extension frame and capability handshake

Licence: [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). Implemented in `oss-proto` (`ext`, `ext::voice`, `ext::pos`, `ext::rate`, `ext::compress`). The normative text is the `extension-packet` and `voice-menu` pages of the [Open SubSpace extension spec](https://github.com/subspace-foundation/subspace-extensions) (`extension-packet` 0.5.1, `voice-menu` 0.1.0, `position-rate` 0.1.0, `compression` 0.1.0, draft); this page summarises what the codec does. Its conformance vectors run in `crates/oss-proto/tests/ext_vectors.rs`.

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
| `0x02` | `CAPS_ACK` | S2C | `u8 ext_protocol`, capability list, `u8 pack_count`, pack entries each followed by `u8 pack_flags` (bit 0 required, bit 1 optional, exactly one) and `u16 pack_idx` |
| `0x03` | `PACK_WANT` | C2S | `sha256[32]` |
| `0x04` | `PACK_BLOB` | S2C | `sha256[32]`, `u32 zip_len`, archive (normally a long frame in a sized transfer) |
| `0x05` | `PACK_UNAVAILABLE` | S2C | `sha256[32]`, `u8 reason` (1 not found, 2 refused, 3 busy) |
| `0x06` | `COMPRESSED` | both | `u8 algorithm` (`0x01` zstd), `u32 raw_len` (1–16 MiB), one zstd frame: a whole packet, compressed. Control (`pack_idx` `0xFFFF`), sent reliably; see [Compression](#compression) |
| `0x10` | `DATA` | both | opaque, owned by the pack at `pack_idx` |
| `0x11` | `TILE_LAYER` | S2C | `u8 kind` and its fields: the live tile overlay, see [tile-layer.md](tile-layer.md). The frame carries it as bytes (`Message::TileLayer`); `ext::tile` reads it |
| `0x12` | `SHIP_VISUAL` | S2C | `u16 pid`, `u16 radius_px` (0–1024, 0 the stock radius), `u8 ship_kind` (0–7), `u8 vis_flags`; bit 0 set: `u16 sprite_id` (1–65535) and `u16 sheet_pack_idx` (the receiver's `pack_idx` of the sheet's pack, never `0xFFFF`) follow. Out-of-range values are `malformed` both ways (`ShipVisual`, `ShipSprite`) |

`0x13` is reserved for `POS_EXT`, extended positions for peers granted `positions_ext`: designed in [positions-ext.md](positions-ext.md) and implemented in `ext::pos` (`Message::PosExt`).

A pack entry is `u8 id_len` (1–64), the id (lower-case letters, digits, `.`, `-`, `_`), `u16` major, minor and patch, and the archive's `sha256[32]`. Bytes after a body's last field are ignored, so later minor versions can append fields.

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

In `CAPS`, unknown capabilities are skipped and unknown ids in a list are dropped. In `CAPS_ACK`, every capability must be known and a list must name exactly one id. A `CAPS_ACK` may only grant what the `CAPS` offered (`ext::check_ack`): a client that receives one granting more ignores it and stays classic. A granted `position_rate` delay must be at least the offered one.

## Compression

With `compress` granted (zstd is the only algorithm), either side may send a large reliable packet as a `COMPRESSED` frame instead (`ext::compress`). `compress` returns the frame only when the rules allow it and it is shorter than the packet; otherwise the packet goes as it is. `decompress` returns the packet inside, which is then handled as if it had arrived reliably by itself (an inner `0x40` frame as if by sized transfer); without the grant it returns `None` and the frame is ignored, so a peer that did not negotiate compression is unaffected.

- **What is compressed:** reliable packets of at least 1024 bytes. Never core type `0x00`, C2S position `0x03`, S2C positions and map packets (`0x05`, `0x28`, `0x39`, `0x3A`, `0x2A`: maps stay zlib), `CAPS` and `CAPS_ACK`, `PACK_BLOB` and `POS_EXT` (already compact), or `COMPRESSED` itself.
- **What is accepted:** one zstd frame with no dictionary, a window of at most 8 MiB, a content size (if given) equal to `raw_len`, output of exactly `raw_len` bytes and a matching checksum (if present), and nothing after the frame. Decoding stops as soon as the output would pass `raw_len`, so a small frame cannot expand into a large allocation: block headers are checked before any block is decoded, and an RLE or raw block that would overrun is refused without decoding it.
- **Errors**, in the spec's order: short body `truncated`; other algorithm, `raw_len` 0 or a bad frame header `malformed`; `raw_len` over 16 MiB or output past it `oversize`; an undecodable block or checksum mismatch `malformed`; input ending early (including inside the checksum) `truncated`; short output or trailing bytes `length_mismatch`; an inner packet that is never compressed `malformed`.

The codec uses `ruzstd` (MIT, pure Rust, `no_std`), behind the `zstd` feature, which is on by default. Without it the sending rules, body and header checks stay available and only `compress` and `decompress` are absent.

## Position rate

A client granted `position_rate` sends positions every granted `delay` ticks instead of the arena's `Misc:SendPositionDelay`, when that is shorter; the settings packet is unchanged, so classic clients keep the arena's rate. The server sends every packet of such a fast sender only to recipients that hold the capability and see the sender on screen. Every other recipient, including radar-only ones, gets a plain position only when `ext::rate::Thinner::due` says so: one per classic interval, on a fixed grid of `floor(time / interval)` slots. Packets with a weapon, and packets sent to every player, are always due.

## Errors

Every decode error means the frame is dropped. An unknown `proto` or `msg` (`ExtError::is_ignorable`) must be ignored silently, and no extension error is a reason for a client to disconnect. The decoder checks in the spec's order so that the error matches the vectors: type, `proto`, header length, size limit and long flag, `len`, `msg`, `pack_idx`, then the body field by field.

## Voice Menu `DATA`

The first pack's payloads (`ext::voice`), carried in `DATA` on its `pack_idx`:

| Type | Name | Direction | Body |
|---|---|---|---|
| `0x01` | `PLAY_REQ` | C2S | `u8 clip_id` (1–N) |
| `0x02` | `PLAY` | S2C | `u8 clip_id`, `u16 pid` of the player who asked |
| `0x03` | `NACK` | S2C | `u8 reason` (1 invalid clip, 2 too fast) |

The server alone judges the clip id and the per-player rate (by default one request per 2 seconds), and never relays a `PLAY` from a client.
