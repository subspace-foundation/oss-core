# Live tile overlay (`TILE_LAYER`)

Licence: [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). **Status: codec implemented (`oss_proto::ext::tile`). The server module and the client's drawing and collision are not done yet.** The normative draft is the `tile-layer` page (0.1.0) of the [Open SubSpace extension spec](https://github.com/subspace-foundation/subspace-extensions). This page sums up the wire format and how this crate implements it.

## What it is

A zone module can change the map while the arena runs: walls that appear, break or move. The map file is never changed. Instead the server keeps an **overlay**, one cell per tile position (1024 × 1024), and sends every change to the clients that negotiated `tile_layer` ([extension.md](extension.md)).

A cell holds one of these values:

| Value | Meaning |
|---|---|
| `0` | no overlay: the map tile applies |
| `1`–`160` | a wall tile of that number |
| `171` | the safe-zone tile |

Every other value is refused. The **effective tile** is the overlay value when it is not 0, and otherwise the map tile. Clients draw and collide with the effective tile. An overlay can therefore cover map tiles but cannot remove a map wall. The map checksum is still computed over the downloaded map alone.

Clients without the capability see no overlay. A zone whose overlay changes where ships can go should admit only clients that have it. A server must not treat a client without the capability as cheating because it flew through an overlay wall.

## The message

`msg` `0x11` is server to client and a control message (`pack_idx` `0xFFFF`). It is sent reliably, so clients apply the messages in order. It is little-endian. The first byte is `kind`:

| kind | Name | Fields after `kind` |
|---|---|---|
| 1 | `SET` | `u16 count` (1–65535), then `count` × (`u16 x`, `u16 y`, `u8 tile`) |
| 2 | `FILL` | `u16 x`, `u16 y`, `u16 w` (1–1024), `u16 h` (1–1024), `u8 tile`; the rectangle must lie inside the map |
| 3 | `RESET` | none: every cell becomes 0 |

Coordinates run from 0 to 1023. A `SET` applies its changes in order, so when a position appears twice the later value wins. Bytes after the last field are ignored.

**Whole or nothing.** Any fault in a body refuses the whole message, and an overlay keeps what it had. The errors are:

- `truncated`: the body ended early. For a `SET`, `count` is checked against the bytes present before any change is read.
- `unknown_kind`: an unknown `kind`. It is ignored, like an unknown `msg`.
- `malformed`: a field is out of range.

**Lifetime.** The overlay starts empty with the arena. On entering an arena, a client that has the capability first gets the whole non-empty overlay as `SET` and `FILL` messages, and after that every change. A client's copy is discarded when it leaves the arena or gets a new map.

## In this crate

- `ext::tile::TileLayer`: `decode(body)`, `encode()`, and `frame()`, which wraps the body in a control frame.
    - `decode` never panics. It allocates nothing beyond what the body's bytes can hold: a `count` that claims more changes than are present is refused before the vector is sized.
    - `encode` refuses what `decode` would refuse.
- `TileLayer::sets(changes, max_frame)` splits a list of changes, in order, into `SET` messages that each fit the frame limit. That is 93 changes per message at the default limit of 480 bytes.
- `ext::tile::Overlay` is the overlay itself:
    - `apply`, and `apply_body`, which decodes and applies whole or not at all.
    - `get`, `effective(x, y, map_tile)`, and `cells()`, the number of non-zero cells.
    - Storage is one byte per cell (1 MiB, the size of the map's own grid). It is allocated on the first non-zero value and freed by `RESET`, so an arena without an overlay costs nothing.
- `ExtError::UnknownKind` reports an unknown `kind`. It is ignorable (`is_ignorable`), like an unknown `msg`.
- At the frame level, `Message::TileLayer` still carries the body as bytes, as the `extension-packet` vectors require.

## Tests

- **Unit tests** in `ext/tile.rs` cover:
    - round trips through a frame;
    - every truncation of a `SET` and a `FILL`;
    - a lying `count`;
    - batching at the frame limit;
    - overlay cell counting and freeing;
    - a hand-built bad message leaving the overlay unchanged.
- **Conformance vectors** for the `tile-layer` page are vendored in `crates/oss-proto/tests/vectors/extensions/tile-layer/` and run by `tests/ext_vectors.rs`: 28 decode, 11 encode and 13 apply cases. Two of the encode cases are wrong in the spec commit and are reported as [subspace-extensions#18](https://github.com/subspace-foundation/subspace-extensions/issues/18). The harness lists them as known-bad with the result this codec gives, and fails as soon as a fixed copy makes them pass.
