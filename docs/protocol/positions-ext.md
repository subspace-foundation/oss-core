# Extended positions (`POS_EXT`): design

Licence: [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). **Status: codec implemented (`oss_proto::ext::pos`); server relay and client decoder not yet.** This page proposes the record, the batching and the one rule for clients that have the capability ([implementation and follow-up](#implementation-and-follow-up)). The normative draft is the `positions-ext` page of the [Open SubSpace extension spec](https://github.com/subspace-foundation/subspace-extensions). Load figures are in [performance.md](../performance.md#extended-positions-pos_ext).

## What it is for

The original position packets were sized for 1990s modems: 16-bit time that wraps every 11 minutes, whole-pixel positions, a bounty that fits in a byte in the common form, and one packet per relayed position. Batched positions (`0x39`/`0x3A`, [game-packets.md](game-packets.md)) cut the packet count but keep the limits and add new ones (10-bit time, 14-bit coordinates, no bounty), so a zone must still send about half of all positions in full.

`POS_EXT` is one extension message, sent only to peers that negotiated `positions_ext` ([extension.md](extension.md)). It carries every position the zone relays to that peer, at full precision, batched into as few frames as each tick needs.

## Compatibility

- **Continuum and other original clients are unchanged.** They never send `CAPS`, so a server never sends them a `0x40` frame. They keep receiving S2C `0x28` and `0x05` and keep sending C2S `0x03`.
- A server MUST NOT send `POS_EXT` to a peer whose `CAPS_ACK` did not grant `positions_ext`.
- **Physics stays at 100 Hz.** `POS_EXT` changes how relayed positions are encoded, not the simulation rate or how often a client sends its own position.
- **Client to server is unchanged in this version.** A client keeps sending C2S `0x03`; the server's validation (`oss-sim`) reads that. An extended C2S position can follow in a later version if a need is measured.

## The choice for clients with the capability: `POS_EXT` only

Once a server has sent `CAPS_ACK` granting `positions_ext`, it sends that peer **every** relayed position as `POS_EXT`, and **no** S2C `0x28`, `0x05`, `0x39` or `0x3A`. Before the grant (the first round trip after login) the peer gets the original packets, so a client MUST accept both until its `CAPS_ACK` arrives.

The alternative was to keep sending the original packets as well ("legacy also") and use `POS_EXT` only for what they cannot say. That was rejected:

- **Two streams for one ship cannot be ordered.** A 16-bit `0x28` time and a 32-bit `POS_EXT` time describe the same ship; a client receiving both would need rules for which wins, and every implementation would get them slightly differently. One stream, one clock, newest wins.
- **It costs both.** Every relayed position would be sent twice, or split by a rule the client must mirror. The measured point of `POS_EXT` is to send fewer, fuller packets; sending the legacy ones too spends that saving.
- **No bounty refresh.** Batched entries have no bounty, so a batching server sends a full packet to each recipient whenever it has not told that recipient a player's bounty recently. In the soak's quarter-map arena that keeps **56%** of positions in full packets. A `POS_EXT` record always carries the bounty, so nothing has to go out in full.
- **Weapons and energy fit.** The record's tail carries the weapon word and energy, so weapon fire and teammates' energy do not force a fallback to `0x05`/`0x28` either.
- **One code path per recipient.** The server chooses the encoding once per peer, at the grant, not per position.

The cost is that a client must handle both encodings for its first round trip, and that weapon fire waits for the end of the server tick (at most 10 ms) instead of going out the moment it arrives. Both are judged acceptable: the first is a few lines, and the server already works in 10 ms ticks.

## The message

`msg` `0x13`, S2C, a control message (`pack_idx` `0xFFFF`), sent unreliably and droppable. Each frame stands alone: losing one loses those records, not later ones.

| Size | Type | Field | Meaning |
|---|---|---|---|
| 4 | u32 | `base_time` | server ticks (1/100 s); wraps after about 497 days |
| 1 | u8 | `count` | records that follow, 1–255 |
| … | record × `count` | | below |

### Record (19 bytes, plus the tail its flags announce)

| Offset | Size | Type | Field | Meaning |
|---|---|---|---|---|
| 0 | 2 | u16 | `pid` | player id (the full 16 bits; no byte/word split) |
| 2 | 2 | i16 | `dt` | the position was valid at `base_time + dt` ticks |
| 4 | 3 | i24 | `x` | pixels × 256 (±32,768 pixels; a map is 16,384) |
| 7 | 3 | i24 | `y` | pixels × 256 |
| 10 | 2 | i16 | `vx` | pixels per 10 s, as the original packets |
| 12 | 2 | i16 | `vy` | pixels per 10 s |
| 14 | 1 | u8 | `rotation` | 0–39 |
| 15 | 1 | u8 | `status` | the original status bits |
| 16 | 2 | u16 | `bounty` | |
| 18 | 1 | u8 | `flags` | which tail fields follow, below |

**Why not the plainer 23-byte record.** The first proposal gave every record a `u32 time` and `i32` coordinates: the same fields, 23 bytes. It was measured as well (below). The transport's cost follows bytes and datagrams far more than packet count, so those four bytes per record decide whether `POS_EXT` saves CPU under OpenSec or costs it: the 23-byte record is 10% dearer than the original packets there, the 19-byte one 4% cheaper. One `u32` per frame plus a signed 16-bit offset per record loses nothing (the offset spans ±5 minutes; one tick's records span a few hundred milliseconds), and 24 bits at 1/256 pixel cover twice the largest map.

Tail fields, in this order, each present only when its flag bit is set:

| Bit | Size | Field |
|---|---|---|
| 0 | 2 | `energy` (u16), as the original energy-only tail |
| 1 | 10 | the original 10-byte extra position data, which starts with energy; a record never sets bits 0 and 1 together (`malformed`) |
| 2 | 2 | weapon word, as in S2C `0x05` |
| 3 | 1 | `latency` (u8, ticks), as in the original packets |
| 4–6 | | reserved: MUST be 0. A record with any set is `malformed` and the rest of the frame is dropped, since its length is unknown |
| 7 | 1 + n | an extension: `u8 len`, then `len` bytes a receiver that does not know them skips |

Little-endian throughout, like everything else on the wire; `i24` is three bytes, two's complement. A record's position is the ship's at `base_time + dt`; a receiver keeps, per `pid`, the record with the newest time (compared modulo 2^32) and ignores older ones.

**Sizes.** A record with no tail is 19 bytes, against 16 for `0x28`, 21 for `0x05` and 10 or 11 for a batched entry; with energy and a weapon it is 23. The soak models an average of 20.

### Batching

A server collects each recipient's records during a tick and sends them at the end of it, as few frames as fit: each frame at most the datagram frame limit, 480 bytes, or `max_datagram − 32` when that capability is granted. With the 8-byte frame header, `base_time` and `count` (13 bytes), a 480-byte frame holds 24 records with no tail, 23 at the soak's average.

## Measured cost

Summarised from [performance.md](../performance.md#extended-positions-pos_ext), where the method and every run are. 500 players, all in ships, a quarter of the map (about 350 recipients per position), VIE:

| Encoding | Position packets out per s | Datagrams out per s | Transport CPU, VIE | Transport CPU, OpenSec | Zone CPU |
|---|---|---|---|---|---|
| original (`0x28`/`0x05`) | 1,719,773 | 87,825 | 4.45% | 10.72% | 2.8% |
| batched (`0x39`/`0x3A`, 56% still full) | 1,016,128 | 67,707 | 4.19% | 9.27% | 6.1% |
| `POS_EXT`, 23-byte record | 116,127 | 114,377 | 3.15% | 11.80% | not built |
| **`POS_EXT`, 19-byte record** | **104,751** | **102,261** | **2.72%** | **10.26%** | **8.8%** (measured) |

On this machine every row fits the 20% budget; on the machine the budget was set against, the original encoding needs about 27% of a core with VIE, so the relative change is what carries over: **`POS_EXT` cuts the position packets by 94% and the transport's CPU by 36–39% with VIE and 4% with OpenSec.** It does not by itself close the budget on that machine, and it is not a replacement for deciding how much a crowded arena relays.

The zone's share was estimated at 2.8–6.1%, between the original encoding and batching. Measured with the real encoder in oss-server's soak ([oss-server#27](https://github.com/subspace-foundation/oss-server/issues/27)) it is **8.8%**. The relay allocates about 8 times per frame, 794,000 times a second, because `PosExt::batch` and `Frame::encode` return new `Vec`s. An encoder that writes into the caller's buffer ([oss-core#15](https://github.com/subspace-foundation/oss-core/issues/15)) and an allocation-free flush ([oss-server#29](https://github.com/subspace-foundation/oss-server/issues/29)) are the fix. Until then `POS_EXT` costs the zone more than it saves the transport. The wire format is not the cause and does not change.

## Implementation and follow-up

- **Codec:** `oss_proto::ext::pos`. `PosExt` and `PosRecord` encode and decode the frame body, and `Message::PosExt` carries it in the extension frame. `PosExt::batch` packs a tick's records, in order, into as few messages as fit the datagram frame limit (at most 255 records each). `is_newer` is the modulo-2^32 time order a receiver keeps the newest record by. The decoder never panics and allocates nothing beyond what the body's bytes can hold.
- **Vectors:** 34 decode and 19 encode cases in `crates/oss-proto/tests/vectors/extensions/positions-ext/`, run by `tests/ext_vectors.rs`. They were written from the spec page by an encoder independent of the codec. They are proposed for the spec repository in [subspace-extensions#15](https://github.com/subspace-foundation/subspace-extensions/issues/15).
- **Still to do**, tracked by [oss-core#10](https://github.com/subspace-foundation/oss-core/issues/10):
  - the server's relay: [oss-server#26](https://github.com/subspace-foundation/oss-server/issues/26) (done);
  - the client's decoder: [oss-client#42](https://github.com/subspace-foundation/oss-client/issues/42);
  - a `POS_EXT` mode in the zone soak: [oss-server#27](https://github.com/subspace-foundation/oss-server/issues/27) (done; the zone's share is measured above);
  - an encoder that writes `POS_EXT` frames into a caller's buffer: [oss-core#15](https://github.com/subspace-foundation/oss-core/issues/15), for an allocation-free relay: [oss-server#29](https://github.com/subspace-foundation/oss-server/issues/29).
