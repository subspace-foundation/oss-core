# Conformance suite

Licence: [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). Implementation: `crates/oss-conformance` (MIT), binary `oss-conformance`.

The suite lets any implementation of the SubSpace/Continuum protocol show that it behaves correctly, whether it is a client, bot, server or library, and in any language. It has three parts:

| Part | Command | What it checks |
|---|---|---|
| Vectors | `oss-conformance vectors -- <your adapter>` | 4,072 offline checks from published test vectors |
| Live server | `oss-conformance server HOST:PORT` | a running server, with the suite acting as a client |
| Live directory | `oss-conformance directory --bind ADDR` | a zone's directory registration, with the suite acting as a directory server |
| Live billing | `oss-conformance biller --bind ADDR [--zone HOST:PORT]` | a zone's SSC billing client, with the suite acting as the billing server |
| Live client | `oss-conformance client --bind ADDR` | a client that connects to the suite, which acts as a zone |

The exit status is 0 if nothing failed, 1 if a check failed, and 2 on usage or I/O errors. `--verbose` lists every check; otherwise only failures are listed after the per-group counts.

```sh
cargo install --path crates/oss-conformance        # or: cargo run -p oss-conformance -- ...
oss-conformance list                               # check groups and counts
oss-conformance vectors                            # oss-core itself (should be all PASS)
oss-conformance vectors -- python3 my_adapter.py   # your implementation
oss-conformance server zone.example:5000 --name Tester --password secret
oss-conformance client --bind 0.0.0.0:5000         # then point your client at this address
oss-conformance directory --bind 0.0.0.0:4991 --zone 127.0.0.1:5000   # list this address as the zone's directory server
oss-conformance biller --bind 0.0.0.0:1850 --zone 127.0.0.1:5000      # point the zone's [Billing] IP/Port here
```

## Vectors and the adapter protocol

To be checked against the vectors, an implementation provides an *adapter*: a program that reads one request per line on standard input and writes one response per line on standard output, flushing after each.

**Value formats:**

- Byte strings are hex in wire order.
- 32-bit integers are 8 hex digits, most significant first (`checksum.exe 0000002a`).
- Counters are decimal.

**Special responses:**

- `error` means the input is invalid and must be rejected.
- `unsupported` means the implementation does not provide that command; its checks are skipped, not failed.

A minimal adapter can therefore answer `unsupported` to everything and add commands one at a time.

| Request | Response | Vectors |
|---|---|---|
| `hello` | any line starting `hello` | (sent first by some harnesses) |
| `vie.connect_request <client key>` | the C2S `00 01` packet | VIE key exchange, reference server |
| `vie.server_key <client key>` | the key the server answers with in `00 02` | reference server, edge cases included |
| `vie.encrypt <server key> <plaintext>` | ciphertext | 768 packets, reference server |
| `vie.decrypt <server key> <ciphertext>` | plaintext | 768 packets, reference server |
| `checksum.exe <key>` | the ASSS/nullspace VIE exe checksum | 32 keys |
| `checksum.c2s_position_valid <packet>` | `yes` or `no` | 48 C2S `0x03` packets, reference server |
| `checksum.s2c_weapon <packet>` | the correct checksum byte (offset 12) | 40 S2C `0x05` packets |
| `checksum.settings <key> <settings packet>` | settings checksum | 2 packets × 7 keys, reference server |
| `settings.locate <Section:Key>` | every location of the key in the settings packet, as `bitoffset:bitlength`, space-separated | 1,692 keys from 2 configurations, reference server |
| `checksum.crc32 <bytes>` | CRC-32 (the S2C `0x29` map checksum) | 4 maps |
| `checksum.map <key> <.lvl file>` | security map checksum | 4 seeded synthetic maps, 132 keys, reference server |
| `opensec.client_hello <ephemeral secret> <caps> [identity secret]` | client hello (with the identity key and `CLIENT_AUTH` if given) | OpenSec |
| `opensec.server_hello <ephemeral secret> <static secret or -> <caps> <client hello>` | server hello | OpenSec |
| `opensec.client_keys <ephemeral secret> <client hello> <server hello> [identity secret]` | `<c2s key> <s2c key>` | OpenSec |
| `opensec.seal <key> <c2s or s2c> <counter> <plaintext>` | record | OpenSec |
| `opensec.open <key> <c2s or s2c> <counter> <record>` | plaintext, or `error` if tampered | OpenSec |
| `packet.roundtrip <s2c, c2s or core> <packet>` | the packet decoded and encoded again | 68 S2C, 37 C2S and 16 core canonical encodings (every length form of the packets whose form is chosen by length), plus the 2 reference settings packets |
| `packet.roundtrip <s2b or b2s> <packet>` | a billing packet decoded and encoded again | 12 packets as the reference server sends them, short forms included |
| `packet.roundtrip directory <packet>` | a zone registration decoded and encoded again | 7 packets the reference server built |
| `relay.frame <frame>` | the frame decoded and encoded again, or `error` | 13 relay frames |
| `npc.check_npc_pack <input>` | the result of `check_npc_pack` on the input, both as one line of JSON | 166 cases of the npc spec's vectors |
| `npc.run_npc <input>` | the result of `run_npc` on the input (`events`, `npcs`), both as one line of JSON | 145 cases of the npc spec's vectors |

**`packet.roundtrip`.** This tests the codec end to end: decoding must accept the packet, and encoding the decoded value must give back exactly the same bytes. An implementation that only reads packets can still pass by echoing the input for packets it accepts and answering `error` for ones it rejects. That still shows it accepts every canonical form.

**`npc.check_npc_pack`.** The rest of the line after the command is the vector's `input` object, as compact JSON; the answer is the result object (`valid`, `problems`, `npcs`, `quests`, `settings`) as JSON on one line. It is compared as JSON, so key order and spacing do not matter and numbers compare by value. The cases are the npc spec's own vectors (`conformance/vectors/npc/` in subspace-extensions), copied unchanged; `oss-npc` is the reference.

**`npc.run_npc`.** The same, for `run_npc`: the input holds the pack's files, the arena's players, spawns, scripted events and the number of ticks, and the answer is the event log and each NPC's final state. An input the npc page refuses (a malformed input since npc 0.9.0, a reference to what the run lacks or a `ticks` above 8,640,000 since npc 0.10.0, a pack that is not valid, a region in neither form) is answered with the result `{"error":"bad_input"}` (npc 0.8.0), compared as JSON like any other. These are the `run-*.json` files except the quest engine's (`run-quest*.json`).

**`settings.locate`.** This is the check server implementers most need: building a settings packet from configuration means putting every key at its exact bit position. The vectors list each key's position as the reference server writes it.

**Sources.** The vectors come from three places:

- running unmodified reference implementations: the ASSS 1.4.4 server modules, compiled as-is, and nullspace's MIT exe checksum;
- this project's own specifications (OpenSec, the relay protocol);
- this project's canonical packet encodings.

Each file's header in `crates/oss-conformance/vectors/` says which. The suite embeds the files, so the binary is self-contained. The copies are tested against the vectors the oss-core crates themselves are tested with.

## Live server checks

The suite connects to the server as a SubSpace (VIE) client.

**Ping port:**

| Check | Requirement |
|---|---|
| `ping-port` | a 4-byte datagram to game port + 1 gets an 8-byte answer: the population, then the 4 bytes echoed |
| `ping-population` | once the suite's player is in an arena, the population counts it. Servers may cache the figure, so the suite allows 10 s |

**Transport,** using hand-built datagrams:

| Check | Requirement |
|---|---|
| `connect` | `00 01 <key> 01 00` gets a `00 02` answer (the request is resent every second) |
| `connect-repeat` | the same `00 01` again, before any session traffic, gets another `00 02` with the same key |
| `connect-key` | the answer carries the VIE server key for that client key, or the client key itself (no encryption) |
| `sync` | `00 05` gets a `00 06` echoing its time |
| `sync-clock` | the server time in `00 06` advances by about 50 ticks over half a second |
| `reliable-ack` | a `00 03` reliable packet is acknowledged with `00 04` and its sequence number |
| `reliable-payload` | the packet inside the reliable is handled once |
| `duplicate-reliable-acked` | sending the same reliable again is acknowledged again |
| `duplicate-reliable-ignored` | and its payload is not handled a second time |
| `cluster` | both packets inside a `00 0E` cluster are handled (the cluster is resent, with fresh times, until one attempt is answered in full) |
| `reliable-out-of-order-acked`, `reliable-order` | a pair of reliables sent higher sequence first, 100 ms apart, is both acknowledged, and the payloads are handled in sequence order rather than arrival order (an unacknowledged one is retransmitted, and a pair whose answers went missing is retried with fresh sequence numbers) |
| `unknown-core-ignored` | `00 0D` and `00 0F` are ignored and the session keeps answering |
| `disconnect` | after `00 07`, the server ignores the old session |

**Session,** over a full `oss-net` connection:

| Check | Requirement |
|---|---|
| `login-response` | C2S `0x09` gets S2C `0x0A`. If the name is unknown (code 1), the suite logs in again as a new user |
| `login-exe-checksum` | the `0x0A` announces `0xF1429CE8`, the CRC-32 of `SUBSPACE.EXE` 1.34. A VIE client compares it and offers the player an update when it disagrees |
| `login-code-checksum` | the `0x0A` announces the exe checksum routine at key 0, which for 1.34 is `0x281CC948`. A VIE client recomputes and compares it, so **zero here is a mismatch, not a "not supplied"**: the client quits with security violation `0x17` milliseconds after a login the server thinks succeeded. Both checksums are skipped, with a reason, when the server sends `0xFFFFFFFF` in both -- the staff marker, which the client skips. **A staff account therefore cannot catch a wrong value; re-run with an ordinary one** |
| `arena-player-id`, `arena-settings`, `arena-settings-size`, `arena-self-listed`, `arena-map-filename`, `arena-entered` | after C2S `0x01`: the player id, the 1428-byte settings packet, a `0x03` listing this player, the `0x29` map name, and `0x02` |
| `arena-order` | player id, then settings, then `0x02` last (the reference order, which clients rely on) |
| `map-download`, `map-crc`, `map-parses` | C2S `0x0C` gets S2C `0x2A`. Its zlib contents match the CRC-32 announced in `0x29` and parse as a level |
| `security` | if the server sends `0x18` with a key, the suite answers with correct checksums (skipped otherwise) |
| `session-kept` | after the security answer and two seconds of position updates, the session is still open |

If the server refuses the login (for example because the name needs a password), the arena checks are skipped. Use `--name` and `--password`.

## Live directory checks

The suite listens as a directory server (UDP, normally port 4991) and checks the first zone registration that arrives, against the rules directory servers apply ([directory.md](protocol/directory.md)).

| Check | Requirement |
|---|---|
| `registration`, `decodes` | a datagram of at least 94 bytes arrives and decodes as a registration |
| `ip-zero` | the IP field is 0 |
| `version-134` | the version is 134 |
| `score-keeping` | 0 or 1 |
| `name` | printable, non-empty and NUL-terminated within its 32 bytes |
| `registered-port` | with `--zone`, the registered game port is the zone's real one. Without it a wrong port could pass `ping-reachable` if something else answers there |
| `password-length` | at most 15 characters. Directory servers ignore the rest, and some reject longer passwords, although the reference server will send one |
| `description` | ends with a NUL, and the datagram is at most 480 bytes |
| `ping-reachable` | the zone answers a ping on the registered game port + 1 |
| `repeat-interval` | with `--repeat`, the next registration arrives about 60 s later |

## Live billing checks

The suite listens as an SSC billing server, and the zone under test connects to it as a client: the standard transport, with every packet reliable (see [billing.md](protocol/billing.md)). It answers with VIE, which is what `oss-biller` serves and what `billing_ssc`'s connector asks for, and accepts an unencrypted link behind that for a zone that asks for one. Until 2026-11-16 it offered only the unencrypted acceptor, so a zone asking to encrypt was answered with a refusal and ran in the clear. With `--zone`, the suite also logs a player into the zone over a normal client connection, and plays the biller's part of that login.

| Check | Requirement |
|---|---|
| `connect` | the zone completes the transport handshake with the biller |
| `server-connect`, `server-connect-fields` | its first packet is S2B `0x02`, with a server name and a non-zero port. The biller never acknowledges it |
| `capabilities` | S2B `0x15`. Optional: the reference zone sends it about 5 s after connecting |
| `user-login` | with `--zone`: a player logging into the zone produces S2B `0x04` for that name |
| `user-login-client-data` | a SubSpace (VIE) client's login carries no client data (86 bytes) |
| `user-login-relayed` | once the biller accepts (B2S `0x01`, result 0), the player gets a successful login response |
| `user-logoff` | when the player disconnects, S2B `0x05` arrives with the same connection id |

## Live client checks

The suite listens as a zone and checks the first client that connects. It accepts VIE and OpenSec. Continuum's encryption is not public, so Continuum clients are reported as skipped.

| Check | Requirement |
|---|---|
| `connect-request` | the first datagram is `00 01 <key> 01 00` or an OpenSec hello |
| `handshake` | the session is established |
| `login`, `login-name` | C2S `0x09` (or `0x24`) arrives with a non-empty name |
| `acks` | the reliable login response is acknowledged within 5 s, and the suite reports how long it took. The budget is deliberately far above any measured time: a bot acknowledges in about 30 ms, while `oss-client` takes about a second because one frame early in start-up blocks while its window's swapchain comes up, and the acknowledgement waits for that frame to end. The check exists to catch a client that does not acknowledge at all, so it is the reported time, not the budget, that is worth reading |
| `go-arena` | C2S `0x01` follows the login response |
| `arena-acks` | every reliable of the arena entry (sent packed in clusters) and of the map transfer is acknowledged within 3 s |
| `map-request` | C2S `0x0C` after the `0x29` map name. Skipped if the client already has the map |
| `position`, `position-checksum` | C2S `0x03` updates arrive, all with correct checksums |
| `security-response` | S2C `0x18` with a key gets C2S `0x1A` |
| `security-settings-checksum` | correct for the settings packet the suite sent (the reference server's) |
| `security-exe-checksum` | the ASSS/nullspace VIE exe checksum. Skipped for OpenSec clients, whose value is client-defined, and skipped when the client reports `0`, which is the protocol's "no executable checksum computed" and what the original SubSpace 1.34 client sends — there is nothing to compare, so the suite asserts nothing rather than printing a pass it did not earn. A wrong non-zero value is still a failure. `oss-server` reads a zero the same way. **A pass means the client agrees with the same 1990s transcription this suite carries, not that it is SubSpace 1.34** — [checksums.md](protocol/checksums.md#what-the-vie-exe-checksum-proves) says why |
| `security-map-checksum` | correct for the map the suite served (`synth-a-plain.lvl`, a seeded synthetic map). Skipped if the client reports 0 |
| `time-sync` | the client sends a 14-byte `00 05` time sync request |

## Verified results

| Implementation | Vectors | Live |
|---|---|---|
| oss-core (reference adapter, in process and as a child process) | 4,072 pass | — |
| `oss-bot-sdk` (`examples/greeter.rs`) as a client | — | 15 pass |
| A zone built on `oss-net` (in the suite's tests) | — | all pass |
| `oss-server` (bundled default zone, 2026-11-08) | — | 28 pass, 1 skipped: it sent no security request within 2 s. Directory registration not yet implemented |
| `oss-server` with `billing_ssc` and its in-progress `directory` module (2026-11-08) | — | billing: all 8 pass; directory (with `--zone`): 9 pass, 1 skipped (`repeat-interval` not requested) |
| Registrations built by the reference server (`directory.txt`) | — | The default registration passes all 8 checks. One with a 30-character password fails `password-length`, as directory servers would refuse it |
