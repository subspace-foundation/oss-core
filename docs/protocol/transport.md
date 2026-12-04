# Transport (core `0x00` packets)

Licence: [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). Implemented in `oss-proto::control` (wire shapes) and `oss-net` (behaviour). Evidence for each part: [verification.md](verification.md). Per-packet pages: [packets/](packets/README.md).

SubSpace runs over UDP. Every datagram is either a **game packet**, whose first byte is a non-zero type, or a **core packet**: `0x00` followed by a subtype byte. The core layer adds connection setup, reliable in-order delivery, packing of several packets into one datagram, transfers larger than a datagram, and clock sync. Both ends implement all of it, apart from setup, which is asymmetric.

Integers are little-endian. A *tick* is 1/100 s. Server clocks are 31-bit tick counters and wrap at 2^31.

## Packet catalogue

| Subtype | Name | Layout after `00 tt` | Length | Notes |
|---|---|---|---|---|
| `01` | connect | `u32 key, u16 protocol` | 8 | `protocol` 0x0001 = SubSpace (VIE), 0x0011 = Continuum. Byte 7 must be 0. Never encrypted. |
| `02` | connect response | `u32 key` [`u8` extra] | 6 (7) | Servers send 6 bytes; accept 6 or more and ignore any extra byte. |
| `03` | reliable | `i32 seq, payload` | ≥ 7 | The payload is one complete packet (game or core). |
| `04` | ack | `i32 seq` | 6 | One per received reliable. |
| `05` | sync request | `u32 time` [`u32 sent, u32 received`] | 14 (6) | Clients send the 14-byte form. |
| `06` | sync response | `u32 echoed time, u32 responder time` | 10 | |
| `07` | disconnect | — | 2 | |
| `08` | big data, more follows | slice | ≥ 3 | Always carried in a reliable. |
| `09` | big data, last slice | slice | ≥ 3 | |
| `0A` | sized data | `i32 total, slice` | ≥ 7 | Always carried in a reliable. |
| `0B` | sized cancel | — | 2 | |
| `0C` | sized cancel ack | — | 2 | |
| `0D` | no-op | — | 2? | Ignore. |
| `0E` | cluster | (`u8 len, packet`)* | ≥ 4 | |
| `0F` | unknown | | | Ignore. |
| `10`–`13` | Continuum key exchange | | | See [encryption](encryption.md). |
| `14` | timer-mode switch | `u8 0x41, u8 on` | 4 | Sent by one modern server only. Ignore. |

A core datagram shorter than 2 bytes, or a packet that fails its length check, is dropped silently.

## Connection setup

1. The client sends `00 01` with its key and protocol word. It resends about once a second until it gets an answer, and gives up after about 10 s.
2. The server recognises a new connection only from a `00 01` (or, for Continuum, `00 11`) arriving from an unknown address. It ignores anything else from unknown addresses and sends no reply.
3. The server's encryption handler validates the request, creates the connection, sends a raw `00 02` with its key, and keys its cipher. A VIE server answers with the negated client key. A server that will not encrypt echoes the client's key back.
4. If the server has no free slot, it answers with a raw `00 07` instead.
5. The client keys its cipher from the `00 02` it receives. The negated key enables VIE. A key equal to its own key, or a key of 0, means no encryption. The client then logs in, which is game-level traffic.

**Neither datagram is authenticated, so "no encryption" is a decision, not an answer.** Anything on the network path can send a `00 02` echoing back the key it just watched the client offer, on the first connection, with no failed attempt and no step down; and any peer can offer a key of 0. `oss-net` therefore treats both ends of this as policy rather than protocol:

- `VieAcceptor` **declines** a request whose key is 0 instead of answering it. Serving unencrypted sessions is `NullAcceptor`'s job, and a server registers that one only because an operator asked. Register it behind `VieAcceptor`, so it sees only what VIE declined. (ASSS honours a zero key; the original server, subgame 1.34.14, ignores any client key below 1024 and does not.)
- `VieClientHandshake` **fails** on a `00 02` that echoes its key back, unless it asked for an unencrypted session — `VieClientHandshake::unencrypted()`, or `accept_refusal()` on a link that carries nothing secret and would otherwise not connect at all.

So an unencrypted session takes a decision at each end, and neither end can be talked into one by the other.

A repeated `00 01` from a known address is handled in one of three ways by `oss-net`'s server:

- **The same request again, no session traffic yet** (the server's `00 02` was lost): answer again, identically.
- **A different request, no session traffic yet** (a client restart, or a client stepping down to another mechanism): a new connection, which replaces the old one outright, cipher, kind of client and sequence numbers. See [encryption](encryption.md#stepping-between-mechanisms).
- **Session already established**: end the old connection and drop the request. The client keeps retrying until the old connection has gone.

Other servers differ on the second case: ASSS and Subspace Server .NET keep the first connection, re-keyed, with the kind of client it was opened as.

Continuum uses extra setup steps (`00 10`, `00 11`), described in [encryption](encryption.md).

**Open question.** The original server (subgame 1.34.14) answers a `00 01` with protocol 1 not with `00 02` but with `00 05 <u32 key>`, a packet no other server or client source describes. Nothing sent after it got a reply, in the clear or encrypted with any key derived from it, and its configuration's encryption settings made no difference. Until a real 1.34 client is watched connecting to it, this project follows the reference server and other sources (`00 02`). Source: PRIVATE's observations of the original server.

## Reliable delivery

- Each direction has its own sequence counter. It starts at 0, increases by one per reliable datagram, and is signed (negative values are invalid).
- **Receiving `00 03`**: if `seq − expected ≥ window` (32 on servers), drop it **without** acking; the sender will retransmit. Otherwise ack it, even if it is a duplicate or was already delivered. Store it, then deliver stored payloads strictly in order. Each delivered payload is processed as a complete packet, and can itself be a cluster, a big-data slice, a sized chunk or another core packet. A reliable nested directly inside a reliable is rejected.
- **Acks** are not cumulative: `00 04 seq` acknowledges exactly one packet. Senders normally batch the acks from one pass into a cluster.
- **Retransmission** uses `RTO = clamp(avg + 4·dev, 60 ms, 2000 ms)`. The estimate starts at avg 200 ms and dev 100 ms, and is updated only from acks of packets sent exactly once:
  - `dev ← (3·dev + |avg − sample|) / 4`
  - `avg ← (7·avg + sample) / 8`
- Backoff doubles: a packet sent *k* times is resent once `RTO·2^(k−1)` has passed since its last send, never more than 2000 ms.
- After 15 transmissions without an ack, the connection is dropped when the 15th send's timeout runs out: about 22 s after the first send at the 60 ms floor, about 26 s at 250 ms (it was 30 s at 250 ms with linear backoff).
- **Why the floor is 60 ms (it was 250).** The game sends its weapon packets and kill messages reliably, so a lost one is drawn a whole RTO late. At 250 ms the floor, not the path, set that delay on every round trip under about 200 ms: at a 100 ms round trip with 1% loss, the slowest 5% of kill messages were seen about 370 ms after they happened, against a median of about 110. `avg + 4·dev` already covers the path's own jitter, and an ack comes back on the peer's next flush (every 10 ms on the server, every frame on the client), so a lower floor adds few spurious resends: in `oss-net`'s simulation of the latency audit's lossy profiles, resends stay at what the losses need. 60 ms leaves room for a client's frame and the server's tick on top of a very short round trip. TCP's floor is 200 ms or more because receivers there may hold an ack back for up to 200 ms; nothing here does.
- **Why the backoff doubles (it was linear).** The first resend is unchanged: one RTO after the first send. Later ones, on a path that has stopped answering, wait 2, 4, 8 … times as long, up to 2 s. Linear backoff at a 60 ms floor would resend every 60–120 ms through an outage and give up after only about 7 s. With doubling, a path that stops answering gets five resends in the first 2 s (at 60, 180, 420, 900 and 1860 ms) and then about one every 2 s (the cap), and the connection gives up after about 22 s.
- Only a limited number of reliables are in flight at once; ASSS's limit grows with its bandwidth estimate.

### Urgent reliable packets

This is a sender-side choice in `oss-net`; the wire format and the receiver are unchanged.

- A reliable packet sent with `Priority::Urgent` is sent **a second time**, `Config::urgent_repeat_ms` (20 ms) after the first, unless its ack has arrived by then. It is the same datagram with the same sequence number, so any receiver that follows the rules above acks both copies and delivers it once.
- The repeat is not a retransmission: the timeout and the backoff are still counted from the first send. If the timeout runs out anyway, the timed-out resend replaces a repeat that has not gone yet. Each packet is repeated at most once. `Stats::urgent_repeats` counts them.
- The round-trip estimate still takes its sample from an urgent packet that was acked, measured from the first send. The sample can then be up to 20 ms high, when it was the repeat that got through. That bias is on the safe side (a slightly longer timeout), and it keeps the estimate moving on a connection whose reliables are mostly urgent.
- `None` turns repeats off. Other priorities of reliable packets are unaffected.
- **What to mark urgent:** reliable packets that are drawn the moment they arrive and are rare, such as a kill message or a weapon sent reliably. Not chat, files, or anything bulk: the repeat roughly doubles what a packet costs on a path whose round trip is longer than 20 ms.
- **Why a timed repeat.** A lost reliable is drawn a whole timeout late, about `RTT + 4·dev` and at least 60 ms after it should have been. With the classic encoding at a 180 ms round trip, three resent kills out of 16 took the slowest 5% of kills from 196 to 460 ms. Two cheaper-looking alternatives do not help here:
  - *Fast retransmit on evidence* (resend when acks for later packets arrive, or a gap is reported) needs later reliables in flight behind the lost one. Kills and reliable weapons are sparse, so usually there are none, and the packet waits for the timeout anyway.
  - *A tighter timeout* for small packets saves only the deviation term, about 35 ms at a 180 ms round trip, and cuts into the margin that keeps resends rare.
  A repeat 20 ms later turns one lost datagram into a 20 ms delay, whatever the round trip. Only when both copies are lost does the packet wait for the timeout, which at 3% loss is about one urgent packet in a thousand.
- **Measured in `oss-net`'s simulation** (`tests/sim.rs`), 600 reliables per run, extra delay beyond the path's own, plain reliable against urgent:

  | Path (one way), loss | p95 | p99 | worst | resends |
  |---|---|---|---|---|
  | 40 ms + 0–20 jitter, 1% | 30 → 30 ms | 30 → 30 ms | 180 → 50 ms | 8 → 3 |
  | 70 ms + 0–40 jitter, 3% | 50 → 50 ms | 280 → 60 ms | 670 → 70 ms | 27 → 8 |

  Each urgent packet was repeated once (600 repeats per run), since the round trip there is longer than 20 ms.
- **Measured in the `soak` example** with 100 players for 60 s, each broadcasting a reliable chat every 2 s (5,000 reliables a second from the server), `--chat-interval 2000`, plain against `--urgent-chat`. The figures are delivery time from the server's send:

  | One way, jitter, loss | p95 | p99 | server out |
  |---|---|---|---|
  | 50 ms, 0–20, 1% | 120 → 80 ms | 220 → 90 ms | 5.5 → 6.7 Mbit/s |
  | 90 ms, 0–40, 3% | 410 → 140 ms | 990 → 190 ms | 5.5 → 6.6 Mbit/s |

  No chat went missing in either run, and server CPU did not change measurably. The 22% more bytes is the price of marking *every* reliable urgent at this rate; marking only the rare ones that are drawn on arrival costs a small fraction of that.
- **Measured in the latency harness** (oss-client's `scripts/latency-audit.sh`): two bots with the classic encoding, 150 s per profile, each reporting a death every 7 or 11 s (34 kills per profile), with the zone sending the kill message and the client sending its death report as urgent reliables. The figures are p50/p95/p99 in ms, before → after:

  | Profile (round trip) | death reported → others see kill | weapon fired → drawn | bytes/s per bot, up / down |
  |---|---|---|---|
  | 100 ms ±20, 1% loss | 111/127/127 → 111/127/132 | 119/135/139 → 117/135/137 | 324/391 → 326/396 |
  | 180 ms ±40, 3% loss | 187/220/482 → 195/235/256 | 204/237/455 → 200/233/450 | 308/349 → 324/371 |

  At 180 ms the slowest kill went from a full timeout late (482 ms) to one repeat late (256 ms). With 34 kills, p95 is the second-slowest sample, so the 220 → 235 difference is noise. Weapons are unchanged because the zone relays them unreliably; urgent marking only affects reliables. The repeats themselves cost under 10 B/s per bot here: each kill and death report goes out at most twice, a few dozen bytes each, 34 times in 150 s. The rest of the byte difference at 180 ms comes from the runs themselves: the bots fired 533 weapons in the after run against 482 before.

## Clustering (`00 0E`)

- A sender may pack several packets of up to 255 bytes each into one datagram: `00 0E`, then a length byte and the packet, repeated.
- Anything can go in a cluster, including reliables and acks. Larger packets travel alone.
- A cluster holding a single packet is sent as that packet, unwrapped. Never send a cluster with fewer than two items; some clients ignore clusters shorter than 6 bytes.
- Cap cluster datagrams at 512 bytes. ASSS stops at 503.
- **Receivers** parse items in order and process each one recursively. They stop at a zero length or at an item that runs past the end, keeping the items already parsed.
- A cluster can also be the payload of a reliable. One server packs several small reliable messages into a single sequence number this way.

## Big data (`00 08` / `00 09`)

Used for a single packet too large for one datagram: more than 506 bytes, since 6 bytes go to the reliable header.

- **Sending**: split it into 480-byte slices. Send every slice but the last as `00 08 slice` and the last as `00 09 slice`, each reliably. (ASSS's player path can send the `00 08` body slices unreliably if the caller asked for unreliable delivery; do not reproduce that.)
- **Receiving**: append each slice to a buffer. On `00 09`, the buffer is one packet.
- Cap the buffer at 65 536 bytes. On overflow, discard everything until the `00 09`, then drop the whole packet.
- A reassembled packet starting with `0x00` is invalid.
- Senders use various slice sizes (480, 500, 512), so accept any slice length of 1 or more.

## Sized transfers (`00 0A`, `00 0B`, `00 0C`)

Used to stream files: maps, LVZ, news and uploads.

**Chunks.** Every chunk is `00 0A total slice`, sent reliably. Slices are 480 bytes except the last.

**Pacing.** The sender keeps a queue of transfers and works on one at a time. Whenever fewer than 5 reliables are unacknowledged, it queues up to 25 more chunks, so other traffic is not starved.

**Receiving.** The first chunk fixes the total; its first byte is the game packet type of the data. Data is complete once `total` bytes have arrived. If a chunk carries a different total, or would overflow the total, the transfer is abandoned. Receivers should cap the total.

**Cancelling.** Implementations disagree about direction. The behaviour that works with all of them:

- **Wanting to stop an incoming stream**: discard the partial data and send `00 0B`.
- **Receiving `00 0B`**: stop the active outgoing transfer, discard any partial incoming one, and reply `00 0C` reliably.
- **Receiving `00 0C`**: discard any partial incoming transfer.

Chunks already queued are not recalled, so after cancelling, ignore stray chunks that carry the cancelled total.

## Time sync (`00 05` / `00 06`)

- **Request**: clients send `00 05 time sent received` right after connecting and then every 5–20 s.
- **Response**: the receiver answers immediately with `00 06 echoed-time own-time`. This reply bypasses clustering and bandwidth limits.
- **Packet counts**: the sent/received counts in the request let the other side estimate packet loss.
- **Clock offset**: the classic client computes
  - `rtt = now − echoed`
  - `offset = 3·rtt/5 + server_time − now`, treated as 0 if `|offset| ≤ 10` ticks

  Server time is then estimated as local ticks + offset. Implementations may smooth this over several samples or reject slow ones.
- **oss-net's clock**: oss-net keeps the offset in milliseconds rather than whole ticks, so the client's ticks start where the server's do. Each exchange bounds it: the server stamped tick `S` at some moment between the request (sent at local `sent` ms) and the reply's arrival (`recv` ms), and its clock then read between `10·S` and `10·S + 10` ms, so
  - `10·S − recv ≤ server − local < 10·S + 10 − sent`.

  The estimate is the middle of the intersection of the last 16 samples' bounds, taken from the newest back and stopping before it would be empty. A short round trip gives narrow bounds and so counts most; samples taken at different points in the server's tick narrow the 10 ms quantisation. The middle assumes both directions are equally fast, which puts the client's clock on the server's (`rtt/2`), where the `3·rtt/5` rule puts it about `rtt/10` ahead. A new estimate within 50 ms of the current offset is slewed in at 1 ms per 50 ms (the clock runs 2% fast or slow), so ticks are never skipped or repeated; a larger change, and the first sample, apply at once. The first four requests go 1 s apart, then every `sync_interval_ms` (5 s).

  Why: a remote position is placed by the sender's tick stamp against the receiver's clock, so any difference between two clients' clocks puts a ship whole ticks early or late. With the single-sample rule, each resync stepped the clock by one or more ticks under jitter, each client's ticks were 0–10 ms off the server's, and the `rtt/10` lead differed between players with different pings (oss-core#42).
- **Server-initiated sync**: one modern server also sends `00 05` to clients. Clients answer it like any request.

## Disconnect and timeouts

**Disconnect.** `00 07` is unreliable and has no handshake. The sender may repeat it. When the receiver gets one, it tears the connection down.

**Servers drop a connection when:**

- nothing has been received for 30 s;
- a reliable reaches its retry limit;
- more than about 500 packets are queued for it.

**Clients:**

- Expect clients to time out on silence. Servers send a 1-byte game keep-alive (S2C `0x27`) to idle players every few seconds.
- A server's own outbound client connections give up after 10 s if nothing was ever received, or after 65 s of silence once traffic has started.

## Sizes

| Item | Value |
|---|---|
| Plaintext datagram to send | ≤ 512 bytes. ASSS reads only 512; most clients send up to 520. |
| Datagram to accept | ≤ 520 bytes plaintext (more under Continuum encryption overhead) |
| Reliable payload | ≤ 506 bytes |
| Cluster item | ≤ 255 bytes |
| Big / sized slice | 480 bytes |
| Big-data reassembly | ≤ 65 536 bytes |
| Per-datagram accounting overhead (IP + UDP) | 28 bytes |

## Encryption placement

Encryption is applied to the whole datagram as the last step before sending, after clustering and reliable framing. Decryption is the first step after the receiver has looked up the connection and checked for a connection request. `00 01` is never encrypted. See [encryption](encryption.md).
