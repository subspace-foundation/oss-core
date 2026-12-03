# Transport performance: the soak harness

Licence: [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). Harness: `crates/oss-net/examples/soak.rs`.

The project's budget is **500 players in one arena using under 20% of one CPU core** on the server. The soak harness measures the share of that budget taken by the transport, `oss-net`: connection handling, reliability, clustering, encryption and buffer management for every player.

## Running it

```sh
cargo run --release -p oss-net --example soak -- --peers 500 --seconds 60
cargo run --release -p oss-net --example soak -- --peers 500 --seconds 60 --cipher opensec --json
cargo run --release -p oss-net --example soak -- --help
```

Always build with `--release`.

**Exit status.** The harness exits with status 1 if any reliable packet was lost, or if `--max-cpu PCT` is given and the server needs more than that share of a core. CI's `soak` job runs two: the default fan-out at `--max-cpu 20`, and `--fanout 82 --max-cpu 12`, the whole-map case ASSS's relay rules really produce. The crowded case (`--fanout 350`) is not gated, because it does not currently fit the budget; gating it would mean choosing a threshold it fails.

**Reproducibility.** Everything runs in one thread on a simulated clock. Each direction of each player's link has its own seeded random stream, so the same arguments produce identical traffic and identical packet, datagram and delivery counts on any machine. Only the timings vary with the hardware.

## The scenario

| Option | Default | Meaning |
|---|---|---|
| `--peers` | 500 | players connected at once (joins are staggered over the first 2 s) |
| `--seconds` / `--warmup` | 60 / 5 | measured period, after an unmeasured warm-up |
| `--loss` | 2 | % of datagrams lost, each direction |
| `--latency` / `--jitter` | 40 / 10 | one-way delay in ms, plus a uniform random 0..jitter (which reorders datagrams) |
| `--position-ms` | 100 | each player sends a 22-byte position packet this often (unreliable) |
| `--fanout` | 30 | the server relays each position, as a 16-byte S2C `0x28`, to this many other players (unreliable, droppable) |
| `--chat-interval` | 60000 | each player sends a reliable chat this often; the server broadcasts it reliably to everyone |
| `--churn-ms` | 1000 | every interval one player leaves and a new one joins. Half leave with `00 07`; half vanish and must time out |
| `--cipher` | `vie` | `none`, `vie` or `opensec` |
| `--seed` | 1 | random seed |
| `--batch` / `--batch-full` | off / 0 | relay positions batched per tick instead of one `0x28` each; see [Extended positions](#extended-positions-pos_ext) |
| `--transfer` / `--transfer-ms` | 0 / 10000 | the server sends each player a reliable transfer of this many KB this often; see [Large reliables](#large-reliables-with-a-granted-max_datagram) |
| `--transfer-big` | off | send transfers as one big packet (`00 08/09`) instead of a sized transfer (`00 0A`) |
| `--max-datagram` | off | both ends use the limits a granted `max_datagram` of N sets |

**What the fan-out means.** SubSpace servers don't send every player's position to everyone: far-away players are updated rarely or not at all. A real server's arena logic, such as radar range and weapon relay, is not simulated here; only the transport cost of the resulting traffic is measured.

The default of 30 is a smoke-test value, not a crowded arena. Running oss-server's zone harness against the real ASSS relay rules (`oss-server/docs/performance.md`) gives, for 500 players all in ships, about **82** recipients per position over a whole map, **210** over half of it and **350** over a quarter. Those are the fan-outs to use when asking whether the budget closes; see [Fan-out](#fan-out-what-asss-relay-rules-cost) below.

## What is measured

**Server CPU.** This is the wall-clock time spent in the server's step, divided by the simulated duration: the fraction of one core a real server would spend on this work. The step covers:

- `Server::handle_datagram` for every incoming datagram;
- `Server::tick` every 10 ms;
- draining events, relaying positions and broadcasting chat;
- `poll_transmit`;
- recycling buffers.

The relay logic is a few lines; nearly all of the time is transport. The simulated clients and network are not timed.

**Cost per game packet.** Server time divided by game packets in plus out.

**Server heap.** A global allocator wrapper attributes allocations made inside `oss-net` calls to the server. The output reports:

- live server heap at the end of the run;
- that heap divided by the number of connections;
- growth during the measured period;
- allocations per second during it.

Buffers the server hands out are recycled straight back, so they stay attributed to it.

**Reliable delivery.** For every player present for the whole measured period, every chat the server queued must arrive in order. After the measured period, traffic stops for a 10 s drain.

- Chats still queued on the server at the end are reported separately: a saturated link, not a loss.
- Players the server disconnected are reported with the disconnect reason.

## Results

Measured on 2026-11-08: Intel Core i9-7980XE at 2.6 GHz (4 cores visible), Windows 11, Rust 1.99.1, release build, default options. The workspace builds with the portable Poly1305 backend (see [OpenSec](#opensec)). Each run took 60 simulated seconds; repeated runs of the same configuration vary by up to about 10% in CPU time.

**Server CPU** (% of one core), with nanoseconds per game packet in brackets:

| Players | No encryption | VIE | OpenSec | OpenSec with `opensec-ring` |
|---|---|---|---|---|
| 100 | 0.4 (117) | 0.4 (134) | 0.9 (298) | 0.6 (202) |
| 250 | 1.0 (135) | 1.2 (151) | 2.5 (321) | 1.9 (243) |
| **500** | 2.6 (165) | **2.8 (178)** | **5.3 (342)** | **4.2 (268)** |
| 1,000 | 6.3 (197) | 8.1 (252) | 13.2 (412) | 10.6 (329) |

**Traffic and memory**, which are the same for every cipher apart from OpenSec's 21 bytes per datagram:

| Players | Game packets in / out per s | Datagrams out per s | Out (Mbit/s), VIE / OpenSec | Server heap per player | Allocations per s |
|---|---|---|---|---|---|
| 100 | 982 / 29,588 | 10,624 | 4.2 / 6.0 | 16–17 KB | 66 |
| 250 | 2,455 / 74,592 | 25,006 | 10.6 / 14.8 | 16–17 KB | 95 |
| 500 | 4,910 / 151,348 | 49,064 | 21.7 / 30.0 | 16–17 KB | 145 |
| 1,000 | 9,818 / 310,926 | 96,940 | 45.6 / 61.8 | 18–19 KB | 320 |

Every run lost no reliable packets. Most of the allocations come from churn, since each new connection allocates its state. Without churn, loss or jitter, VIE at 500 players makes about 28 allocations per second (from reliable broadcast bursts) and uses 2.7% of a core.

### Fan-out: what ASSS relay rules cost

Measured 2026-11-12 on the machine above, 500 players, VIE, 60 s. **The machine was not idle** (see [Measuring under load](#measuring-under-load)), so every figure is the median of three runs, each immediately preceded by its own `--fanout 30` control run, and the whole set was taken twice: once with the machine at 99% busy and again at 51%, after two of the competing jobs stopped.

| Fan-out | Arena it represents | Server CPU | busy / quiet medians | ns per packet | Packets out per s | Datagrams out per s | Packets per datagram |
|---|---|---|---|---|---|---|---|
| 30 | smoke test (control) | 2.9% | 2.94 / 2.91 | 187–189 | 151,348 | 49,064 | 3.1 |
| **82** | **whole map** | **5.3%** | 5.30 / 5.34 | 127–136 | 406,135 | 51,142 | 7.9 |
| **210** | **half the map** | **11.6%** | 11.71 / 11.63 | 112–115 | 1,033,675 | 51,676 | 20.0 |
| **350** | **a quarter of it** | **19.6%** | 20.02 / 19.59 | 114–119 | 1,719,773 | 87,825 | 19.6 |

The two conditions agree to within 2%, and the control itself barely moved (2.94% against 2.91%) across a load change from 99% to 51%. A single-threaded harness gets a core either way; what the load actually produces is the occasional burst swallowing a whole run, not a steady tax. That is why the method is a control beside every run rather than a quiet machine. The traffic columns are load-independent in any case: the harness is deterministic, so those counts are identical on any machine.

**Cost per packet falls as fan-out rises**, from about 180 ns to about 120 ns, because clustering packs more packets into each datagram. From fan-out 30 to 82 the packet rate rises 2.7 times while the datagram rate rises 4%: the extra packets ride in datagrams that were being sent anyway. Clustering saturates at about 20 packets per datagram (a full VIE datagram of 16-byte position packets), after which datagrams grow with packets again — which is why 350 is no cheaper per packet than 210.

So the estimate in oss-server's doc, which multiplied 1.8M packets/s by the fan-out-30 cost of 178 ns and got roughly 32% of a core, was **pessimistic by about half**. The measured figure is 19.6% (19.39–20.60 across both load conditions). That is essentially the whole budget, for the transport alone, with the game logic still to pay for.

With OpenSec instead of VIE, the same paired-control method gives 8.5% (fan-out 82), 16.0% (210) and 27.5% (350).

**Allocations.** At fan-out 210 and above the server used to allocate on the hot path again: 5,913/s at 210 and 28,348/s at 350, against 145/s at fan-out 30. **Fixed on 2026-11-13** by making the connection top-up target follow demand (see [Change found by the harness](#change-found-by-the-harness)); the same runs now give 172/s at 210 and 189/s at 350, which is the churn floor.

Two things are worth recording about how that was found, because both were wrong in the obvious direction:

- **It was not the shared pool.** The natural reading — one tick at fan-out 350 queues about 17,000 packets against a shared pool limited to 8 per connection, so 4,000 at 500 players — is not the mechanism. Raising `SHARED_POOL_PER_CONN` from 8 to 32 and then 64 moved the rate from 28,348/s to 27,868/s both times, a 1.7% change. Raising the per-connection top-up from 16 to 64 moved it to 206/s. A probe counting allocations by size and sampling their stacks put 99.8% of them at exactly `BUF_CAPACITY` (576 bytes) and three-quarters of those under `Connection::send_with`, where a relayed position is copied into a buffer the connection no longer has.
- **The allocations were not costing much CPU.** The guess here used to be that some of the 19.6% was allocation traffic and the figure would improve once the pool was sized for it. It did not: against a fan-out-30 control that matched the earlier run to 0.3%, fan-out 350 came back at 18.88% where the baseline runs gave 20.22–22.83%. That is within what this machine does to a single run, so the honest summary is that removing 28,000 allocations a second changed CPU by less than the noise. The cost it removes is allocator pressure and jitter, not percent of a core.

### Measuring under load

These figures were taken on a shared desktop running an unrelated six-thread job (about 5.85 of 8 logical cores) plus two other build-and-test sessions; the machine reported 99% busy. That is disclosed rather than hidden because it changes how the numbers should be read.

The method was to pair every measurement with a `--fanout 30` control run immediately before it, and to use the control as a load probe: the harness is deterministic, so the control's *traffic* is fixed and only its *timing* moves. It earned its keep. In one interleaved sequence a control came back at 5.55% / 355 ns, nearly double its neighbours (2.92–2.96%), which is a burst landing inside a single 60-second run. A lone control taken at the start of a session would not have caught that, and the run beside it would have been published as a measurement.

Repeating the whole set after two of the competing jobs stopped (99% busy down to 51%) moved every figure by under 2%, and moved the control by 0.03 points. So the figures are not artefacts of a loaded box; the load shows up as rare bursts inside individual runs, which pairing catches, rather than as a steady offset. Memory is worth a glance too, not just CPU: this machine has 18 GB, and a sibling job's 9.8 GB working set earlier in the day would have contended for bandwidth in a way CI never will.

Figures to rely on should still come from the CI `soak` job, where the runner is clean. The numbers here are good to a few percent, which is enough to locate the cliff and set a gate.

**Reading the numbers against the 20% budget:**

| Encryption | 500 players | 1,000 players |
|---|---|---|
| VIE | 3% | 8% |
| OpenSec (portable build) | 5% | 13% |
| OpenSec with `opensec-ring` | 4% | 11% |

Those are fan-out-30 figures, so they are a floor, not the budget case. At the fan-out ASSS really produces the transport takes 5.3% (whole map), 11.6% (half) or 19.6% (a quarter) with VIE. The rest of the budget is left for game logic, which oss-server measures at 6.4–7.5% for the same arenas — so the two halves fit under 20% over a whole map (about 12%), sit at about 18% over half of it, and reach about 27% in a quarter. See oss-server's `docs/performance.md` for the combined table. Cost per packet grows with player count (165 to 197 ns unencrypted), mainly from cache pressure as connection state grows.

**Overload.** With a reliable chat from each of 1,000 players every 10 s, every client must receive 100 reliable packets a second. Add 10% loss and 40-90 ms delay, and some links cannot keep up. The server then disconnects them with `QueueOverflow` (the `max_queue` limit), as designed: no packet is lost for players who stay connected. Command to reproduce:

```sh
cargo run --release -p oss-net --example soak -- --peers 1000 --loss 10 --jitter 50 --chat-interval 10000 --churn-ms 200
```

`Connection::queued_reliable()` exposes the backlog, so servers can apply back-pressure before a link reaches that limit.

## Extended positions (`POS_EXT`)

Measured 2026-12-03 for the [`POS_EXT` design](protocol/positions-ext.md): Apple M5 Max, macOS, Rust 1.100.0, release build. This is a much faster machine than the one the tables above were taken on, so compare rows with each other, not with those tables. 500 players, a quarter of the map (`--fanout 350`, about the 350 recipients per position that oss-server's zone harness produces at `--spread 4096 --max-playing 500`), 60 s. Each figure is the median of three runs. The traffic counts are deterministic.

**How the encodings are modelled.** `--batch ENTRY:HEADER:MAX` queues each recipient's relayed positions during a tick and sends them at the end of it, as packets of a `HEADER`-byte header and `ENTRY`-byte entries of at most `MAX` bytes. `--batch-full PCT` sends that share of positions at once as a 16-byte `0x28`, as a batching zone does for weapons, teammates' energy and bounty refreshes. The share is measured, not guessed. oss-server's zone harness, `--spread 4096 --max-playing 500 --compare`, sent 976,440–977,284 of 1,746,060–1,748,247 positions per second in full: **56%**.

| Encoding | `--batch` | Position packets out per s | Datagrams out per s | Out (Mbit/s, VIE) | VIE | OpenSec |
|---|---|---|---|---|---|---|
| original `0x28` | off | 1,719,773 | 87,825 | 235.8 | 4.45% | 10.72% |
| batched `0x39`, 56% full | `10:1:480 --batch-full 56` | 1,016,128 | 67,707 | 193.7 | 4.19% | 9.27% |
| `POS_EXT`, 23-byte record (+1 tail) | `24:8:480` | 116,127 | 114,377 | 337.7 | 3.15% | 11.80% |
| `POS_EXT`, 19-byte record (+1 tail) | `20:13:480` | 104,751 | 102,261 | 286.2 | **2.72%** | **10.26%** |

Every run delivered every reliable packet.

**Packet count is not what the transport pays for.** `POS_EXT` sends 94% fewer packets than the original encoding, but its records are larger. It fills each frame alone, so it sends more datagrams and more bytes. With VIE, which costs little per byte, the transport still gets 29–39% cheaper. With OpenSec, where every byte is authenticated and encrypted, the 23-byte record costs 10% *more* than the original packets. That is why the design uses the 19-byte record, a `u32` base time per frame and 24-bit coordinates: it is 4% cheaper under OpenSec and 39% under VIE. Batching with `0x39` is 6% cheaper under VIE and 14% under OpenSec, because its entries are the smallest. It is held back by the 56% that must still go out in full.

**The zone's half**, from oss-server's harness on the same machine with the same scenario (`--compare`, three runs each): 2.8% with the original packets (2.77–2.84) and 6.1% batched (6.06–6.21). Batching makes the zone, not the transport, the dearer half: it keeps a queue per recipient and remembers which bounty each recipient was last sent. `POS_EXT` needs the queue but not the bounty memory, so its zone share was estimated at 2.8–6.1%.

**Measured** with the real encoder ([oss-server#27](https://github.com/subspace-foundation/oss-server/issues/27)): oss-server's soak `--spread 4096 --max-playing 500 --compare`, 60 s, medians of six runs, same machine, load average 3.5–7 from other work.

| Encoding | Position packets out per s | Zone allocations per s | Zone CPU |
|---|---|---|---|
| original | 1,747,800 | 2,122 | 3.0% (2.93–3.08) |
| batched | 1,027,700 | 2,133 | 6.3% (6.18–6.54) |
| `POS_EXT` | 100,100 (−94.3%) | 793,600 | 8.8% (8.73–9.19) |
| `POS_EXT`, allocation-free flush | 100,100 (−94.3%) | 2,136 | **6.7%** (6.62–7.25) |

The zone's frames confirm the transport model above:
- 100,100 frames per second against the 104,751 modelled.
- 17.4 records in 365 bytes a frame on average. After the 13-byte frame header, that is 20.2 bytes a record against the modelled 20.

Re-run on the same day, the transport medians (three runs each) were 4.44% against 2.83% with VIE (−36%) and 10.78% against 10.34% with OpenSec (−4%). Modelling every frame at the measured average of 365 bytes, `--batch 20:13:365`, is the pessimistic bound: 2.96% (−33%) and 10.86% (+1%).

The first zone figure was above the estimate because of the allocations. The flush allocated about 8 times per frame: `PosExt::batch` returns new `Vec`s, and so does `Frame::encode`. The other two relays had been taken down to about 2,100 a second, none of it per packet. `PosExtWriter` encodes frames into a buffer it keeps ([oss-core#15](https://github.com/subspace-foundation/oss-core/issues/15)), and the zone's flush now reuses one ([oss-server#29](https://github.com/subspace-foundation/oss-server/issues/29)). Re-measured on the same machine with the same `--compare`, three runs, medians: allocations fell to 2,136 a second, the same as the other relays, and the zone to 6.7%. The original and batched runs alongside it gave 3.2% and 6.5%. That is above the 2.8–6.1% estimate, close to batching's 6.3–6.5%. What is left is the per-recipient queue `POS_EXT` shares with batching, not allocation.

**Against the budget**, whole server on this machine, VIE:

| Encoding | Zone | Transport | Whole server |
|---|---|---|---|
| original | 2.8% | 4.45% | about 7.3% |
| batched | 6.1% | 4.19% | about 10.3% |
| `POS_EXT`, 19-byte | 6.7% | 2.72–2.83% | about 9.5% |

The original and batched rows are the earlier runs. On the 2026-12-03 runs the original is about 7.4% (3.0 + 4.44), and the `POS_EXT` row uses those runs. With OpenSec the totals are about 13.5%, 15.4% and 17.0%. With VIE, `POS_EXT` costs the whole server more than the original packets and less than batching. With OpenSec it is still the dearest of the three, although it is the cheapest for the transport. Its zone half now costs what batching's does, and the per-recipient queue both keep is what separates them from the original's 3.0%. With the zone at 3.0%, `POS_EXT` would be about 5.8% with VIE. Everything fits 20% here, but only because the machine is fast. On the machine the budget was measured against, the original encoding needs about 27% (VIE) for this scenario, as described in [Fan-out](#fan-out-what-asss-relay-rules-cost). Only the ratios carry over: `POS_EXT` takes about 36–39% off the transport with VIE and 4% with OpenSec. It does not close the budget for a quarter-map arena on that machine by itself.

For context, the whole map (`--fanout 82`, one run) gives the same picture:

| Encoding | Packets out per s | VIE | OpenSec |
|---|---|---|---|
| original | 406,135 | 1.26% | 3.50% |
| batched, 56% full | 278,863 | 1.36% | 3.45% |
| `POS_EXT`, 23-byte | 55,338 | 1.12% | 3.78% |

## Large reliables with a granted `max_datagram`

Measured 2026-12-03 for [oss-core#6](https://github.com/subspace-foundation/oss-core/issues/6): Apple M5 Max, macOS, Rust 1.100.0, release build. A granted `max_datagram` of N (spec page `extension-packet`, "Core transport with `max_datagram`") raises the largest datagram to N, transfer slices to N − 32 and the reliable window to 64. `--max-datagram N` makes both ends switch as soon as they connect: the client with `Connection::use_limits` when it connects, the server when it sees the connection, as each would on `CAPS_ACK`.

The scenario: 50 players, 30 s, no churn, VIE, 40 ms one-way latency plus 0–10 ms jitter. Each player receives a 64 KB sized transfer every 5 s (300 transfers in the measured period) and sends a reliable chat every 2 s that the server broadcasts to all, so small reliables share each connection with the transfers. Transfer time runs from queueing the transfer on the server to the whole payload arriving at the client. Chat latency runs from the server queueing a chat to the client receiving it. Every run delivered every transfer and every chat. The counts are deterministic.

```sh
cargo run --release -p oss-net --example soak -- --peers 50 --seconds 30 --churn-ms 0 \
  --chat-interval 2000 --transfer 64 --transfer-ms 5000 --loss 2 [--max-datagram 1200]
```

| Loss each way | Limits | Transfer time, mean / p95 / max (ms) | Per transfer | Chat latency p95 / max (ms) |
|---|---|---|---|---|
| 0% | classic | 899 / 990 / 1,030 | 583 kbit/s | 100 / 150 |
| 0% | `max_datagram` 1200 | **60** / 60 / 60 | 8,738 kbit/s | 60 / 60 |
| 2% | classic | 1,604 / 2,690 / 4,740 | 327 kbit/s | 560 / 1,710 |
| 2% | `max_datagram` 1200 | **245** / 310 / 810 | 2,136 kbit/s | 260 / 810 |
| 5% | classic | 3,229 / 7,630 / 13,390 | 162 kbit/s | 1,560 / 5,380 |
| 5% | `max_datagram` 1200 | **403** / 810 / 2,560 | 1,300 kbit/s | 400 / 2,550 |

With the grant a 64 KB transfer is 57 slices of 1,168 bytes, which fit one 64-packet window: it arrives one trip after it is sent, and a loss costs one retransmission timeout (250 ms at this latency) rather than another round of a 24-packet window refilled 25 slices at a time. Classic limits need 137 slices of 480 bytes. Under loss the grant makes transfers 6.5–8× faster at the mean, and the p95 wait of chats queued behind a transfer falls to between a half and a quarter. Bytes sent by the server fell by 1% without loss and by 8–12% with it: fewer datagrams carry fewer headers, and fewer of them are retransmitted.

With `--transfer-big` (one 64 KB big packet, all slices queued at once) the classic times are 556, 1,222 and 2,418 ms mean at 0, 2 and 5% loss and the granted ones the same as sized. Without the grant, a big packet's slices sit ahead of every later reliable on the connection: chat p95 at 2% loss is 1,270 ms, against 260 ms with the grant. With OpenSec and a 1400-byte grant, 30 players, 2% loss, transfers take 206 ms mean.

**Without `--transfer`** nothing changes: the default 500-player run gives the same delivery and disconnect counts and the same CPU (0.86% against 0.89% with `--max-datagram 1200`).

**Slices are cut to fit.** N counts the whole datagram, encryption included. OpenSec adds 21 bytes, so an N − 32 slice with its 6-byte reliable header and 6-byte sized header would come to N + 1. `oss-net` now cuts a slice to what fits in `max_send` after the cipher's overhead. That also fixes the same one-byte overshoot with classic limits (a 513-byte datagram for each full sized slice under OpenSec), which receivers tolerated because they accept 520 bytes plus overhead. VIE and unencrypted sessions are unchanged.

## Change found by the harness

The first 500-player run showed about 27,700 allocations per second where the hot path should have none. Two limits caused it:

- the server's shared buffer pool was capped at 256 buffers, below one tick's worth of datagrams for 500 players;
- connections were topped up with only a few buffers, too few for bursts.

The shared pool now scales with the number of connections (8 buffers each), and connections are topped up to 16. Allocations fell to under 150 per second with churn and about 30 without, and CPU dropped by about 10%.

**The second, 2026-11-13: the top-up of 16 was itself a fan-out-30 number.** A connection takes one pooled buffer per packet queued into it and gets them back only when it flushes, so its demand over a tick is the fan-out, not a constant. At 500 players and ASSS's quarter-map fan-out that is about 36 buffers per connection per tick against a top-up of 16, and the shortfall is allocated. Sweeping fan-out puts the knee where that predicts: demand per connection per tick of 3.1 (fan-out 30) costs 146 allocations/s, 11.1 costs 567, 15.5 costs 3,112, and 35.8 costs 28,348.

A bigger constant is the wrong fix, because it is paid by every connection: a flat 64 holds the crowded case at 206/s but takes heap per player from 16.6 KB to 59.4 KB in an *empty* arena, and a flat 128 is worse on both counts (329/s, 98.0 KB). So the target now follows each connection's own recent demand — it rises to a new peak at once and decays by an eighth per top-up, with the old 16 as the floor an idle connection keeps and 256 as the cap. Allocations per second, 500 players, before and after:

| Fan-out | 30 | 82 | 210 | 350 |
|---|---|---|---|---|
| Before | 146 | — | 5,913 | 28,348 |
| After | 146 | 148 | 172 | 189 |
| Heap per player, before | 16.6 KB | — | 29.2 KB | 35.3 KB |
| Heap per player, after | 16.6 KB | 21.0 KB | 37.2 KB | 52.6 KB |

An idle arena pays nothing for this and a crowded one pays about 17 KB per player, which is the cost of holding the buffers its own traffic needs. `tests/alloc_free_crowded.rs` guards it: `alloc_free.rs` sends a handful of packets per tick, which fits under any plausible floor, so it could never have caught this.

## OpenSec

OpenSec seals every datagram with ChaCha20-Poly1305. VIE costs a few XORs per byte, so OpenSec is the largest single cost in the transport. Benchmarks: `cargo bench -p oss-net -- opensec`. Add `--features opensec-ring` to measure the `ring` backend.

### Why this repository uses the portable Poly1305 (don't "fix" it)

`.cargo/config.toml` builds the `poly1305` crate with its **portable** backend on x86 (`--cfg poly1305_backend="soft"`). That looks backwards, since the crate ships an AVX2 backend, but for game traffic the AVX2 backend is about three times slower:

- `poly1305` 0.9 picks AVX2 *at run time* when the binary was not compiled for AVX2, which is the normal case for portable x86-64 builds.
- That path costs about 0.75 µs per message on top of the useful work. Records here are 16 to 512 bytes, so the overhead dominates. The likely cause is per-message setup and calls into AVX2 functions the compiler cannot inline into the rest of the build. We measured the effect, not the mechanism.
- The AVX2 code would only pay off on messages of kilobytes, which this protocol never sends.
- When the whole build targets AVX2 (`-C target-cpu=x86-64-v3`), the penalty disappears and both backends cost the same.

So removing the setting, or "upgrading" to the AVX2 backend, would roughly double OpenSec's cost. If a future `poly1305` release changes this, re-measure with the benchmark above before changing anything.

### What was measured

Time to seal one record on this CPU:

| Implementation | 16 bytes | 64 bytes | 256 bytes | 491 bytes |
|---|---|---|---|---|
| RustCrypto, crate defaults (AVX2 Poly1305 chosen at run time) | 1,070 ns | 1,380 ns | 1,530 ns | 2,020 ns |
| RustCrypto, portable Poly1305 (**this repository's default**) | 325 ns | 353 ns | 533 ns | 1,084 ns |
| RustCrypto, `-C target-cpu=x86-64-v3` | 340 ns | — | — | 910 ns |
| `ring` (assembly), through `OpenSecCipher` (feature `opensec-ring`) | 189 ns | 198 ns | 297 ns | 428 ns |
| `ring` (assembly), bare ChaCha20-Poly1305 | 141 ns | 151 ns | 253 ns | 372 ns |
| For comparison, not usable by OpenSec: AES-256-GCM, `ring` | 93 ns | 109 ns | 163 ns | 272 ns |

Opening a record costs about the same as sealing it. Other things checked:

- **Per-connection state is cached.** Each connection keeps one keyed cipher per direction, built at the handshake. Per datagram, only what ChaCha20-Poly1305 itself requires is derived: the nonce from the counter, a one-block Poly1305 key, the encryption and the tag.
- **Our wrapper is cheap.** It inserts the 5-byte header, appends the tag and checks the replay window: about 30–50 ns on top of the cipher.
- **The ChaCha20 backend hardly matters at these sizes.** `chacha20` itself selects AVX2 or SSE2 at run time, and forcing SSE2, AVX2 or the portable code changed small-record times by under 5%.

### Is the remaining gap the floor?

Not for the portable build. `ring`'s assembly implementation of the same algorithm is two to three times faster per record, which brings OpenSec at 500 players from 5.3% to 4.2% of a core.

With `ring`, the remaining gap to VIE is 1.4 points at 500 players. That is close to the floor for ChaCha20-Poly1305 on this CPU: about 0.15 µs for a small record and 0.37 µs for a full one, roughly 57,000 times a second. AES-GCM would be a little cheaper still on CPUs with AES instructions, but OpenSec's specification fixes ChaCha20-Poly1305, which is constant-time everywhere without special hardware.

Reducing the number of records is the only other lever. Flushing every 20 ms instead of 10 ms would pack about twice as many packets into each datagram, but adds 5 ms of average delay to positions.

### What a zone operator should do and budget

1. **Keep the portable Poly1305** in the server's own build. Crates that depend on `oss-net` don't inherit this repository's `.cargo/config.toml`. In the server repository's `.cargo/config.toml`:

   ```toml
   [target.'cfg(any(target_arch = "x86", target_arch = "x86_64"))']
   rustflags = ["--cfg", 'poly1305_backend="soft"']
   ```

   A `RUSTFLAGS` environment variable replaces config-file flags, so add it there too if you use one. Alternatively, build with `-C target-cpu=x86-64-v3`, but the binary then needs an AVX2 CPU (Intel Haswell or AMD Excavator, 2013–2015, and later).
2. **Optionally enable `opensec-ring`** (`oss-net` feature) for servers. It saves about a fifth of the transport's CPU time with OpenSec. It needs a C compiler at build time and is not for wasm builds.
   - It compiles to exactly the same wire format: both backends produce the published OpenSec vectors byte for byte.
   - It isn't the default because `oss-net` otherwise stays pure Rust.
3. **Budget**, on a CPU like this 2.6 GHz desktop:

   | Encryption | 500 players | 1,000 players |
   |---|---|---|
   | VIE | 3% of a core | 8% |
   | OpenSec | 5% | 13% |
   | OpenSec with `opensec-ring` | 4% | 11% |

   For other loads, the transport costs about 0.2 µs per game packet with VIE. OpenSec adds, per datagram in or out, about 0.3–1.1 µs (portable) or 0.2–0.4 µs (`ring`), depending on datagram size. Datagrams average about 60 bytes in this scenario.
4. **ARM servers** (for example AWS Graviton) use the portable Poly1305 and NEON ChaCha20 by default; they have not been measured here.
