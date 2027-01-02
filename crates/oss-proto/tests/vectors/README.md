# Reference vectors

Data files produced by running unmodified reference implementations (ASSS 1.4.4 modules compiled as-is, and nullspace's MIT checksum routine) on synthetic or public-default inputs. They are inputs and outputs only, no code. Each file's header lines (`#`) describe its record format.

- `position-checksum.txt`: C2S 0x03 / S2C 0x05 checksums.
- `clientset-*.txt`: full S2C 0x0F settings packets for two configurations, settings checksums for several keys, and the bit offset/length/value of every named setting.
- `vie-exe-checksum.txt`: the VIE exe checksum **as nullspace computes it**, which is what ASSS and subgame expect in the security response. See `docs/protocol/verification.md` on what that is and is not evidence of.
- `directory.txt`: zone-to-directory registration packets (`directory.c`).
- `billing-ssc.txt`: `sizeof` and field offsets of every SSC billing struct (`packets/billing.h`), and packets as `billing_ssc.c` sends them.

## Extension spec vectors (`extensions/`)

`extensions/` holds the Open SubSpace extension spec's conformance vectors,
copied unchanged from `conformance/vectors/` of
[subspace-foundation/subspace-extensions](https://github.com/subspace-foundation/subspace-extensions)
at commit `47efcc7308b3b3bd9a1155dbf2bf2b02037510b0` (spec 0.1.0, draft). That
repository is MIT-licensed, like this one. The files are vendored rather than
fetched so the tests run offline and always check the same cases;
`tests/ext_vectors.rs` runs every case against `oss_proto::ext` and checks the
case counts, so a partial copy fails. To update them, copy the files again
from a newer commit and change the commit above and the counts in the test.

- `extension-packet/decode.json`, `encode.json`, `handshake.json`: the
  extension frame and the `CAPS`/`CAPS_ACK` grant check. `decode.json` and
  `encode.json` are from `d02f396fd80d77da3bbfff9681a3acf396e74ce5`
  (`extension-packet` 0.2.0, draft: `SHIP_VISUAL` gained `sheet_pack_idx`
  and bounds on `radius_px` and `sprite_id`); `handshake.json` is unchanged
  there. All three were updated from
  `616d369fab5b5c6df215b0582316e2d2c4383f04` (`extension-packet` 0.3.0,
  draft: the `position_rate` capability), which 0.4.0 left unchanged.
  `encode.json` was then updated from
  `fb6b6664d027dd798ea6c889ac41b6f0a173703a` (`extension-packet` 0.5.0,
  draft: the `COMPRESSED` message), and `decode.json` from
  `0f743f9b690044fb1a75bbeda3a843945194d6d1` (`extension-packet` 0.5.1,
  draft: the unknown-msg case moved from `0x06` to `0x07`).
  `decode.json` and `handshake.json` were then updated from
  `9f4c656` (`extension-packet` 0.6.0, draft: capability `commands` and
  `msg` `0x14`–`0x16`, whose bodies the frame carries as bytes); see the
  `commands/` entry for the full id.
  All three were then updated from
  `4fa2cd18e109356597b689499bbb6163f4c856fa` (`extension-packet` 0.7.0,
  draft: capability `personal_packs`).
  `decode.json`, `encode.json`, `handshake.json` and `transport.json` were
  then updated, and `pack-list.json` (the `assemble_pack_list` operation)
  added, from `d9ffd28` on subspace-extensions branch `t/63-pack-list`
  (`extension-packet` 0.8.0, draft: capability `pack_list` and `PACK_LIST`,
  subspace-extensions#63). Replace it with the merge commit once that merges;
  the files are identical.
  `decode.json` and `encode.json` were then updated from `026c506` on
  subspace-extensions branch `t/67-pack-settings` (`extension-packet` 0.9.0,
  draft: capability `pack_settings` and `msg` `0x18`–`0x1A`,
  subspace-extensions#67). Replace it with the merge commit once that merges.
  `decode.json`, `encode.json` and `pack-list.json` were then updated from
  `5c65d94ff0fd638aa6b64706171aefc3251d3bfe` on subspace-extensions main
  (`extension-packet` 0.10.0, draft: `msg` `0x1B` `PACK_LIST_ADD`, the
  catalogue update, subspace-extensions#101).
  `decode.json` and `encode.json` were then updated from
  `b1b4d67d799226f28d135946551f8bc7251d6f56` on subspace-extensions main
  (`extension-packet` 0.12.0, draft: capabilities `own_graphics` and
  `animated_banners`, `msg` `0x1C` `BANNER_SEQ` and `0x1D` `BANNER_SEQ_SET`).
  The source for `decode.json`, `encode.json` and `hud-policy.json` at
  `extension-packet` 0.13.0 (`hud_layout` and `HUD_POLICY`) is `cb7266d`.
  `pack-signatures.json` (`extension-packet` 0.17.0: capability
  `pack_signatures` and signed pack entries in `CAPS_ACK`, `PACK_LIST` and
  `PACK_LIST_ADD`) is from `ea12f61`.
  `decode.json` and `encode.json` at `extension-packet` 0.19.0 (capability
  `level_file_swap` and `LEVEL_FILE`) are from `21d9cd8`.
  `decode.json`, `encode.json` and `handshake.json` at `extension-packet`
  0.20.0 (capability `pack_cues` and `msg` `0x21` `CUE`; the unknown-msg case
  moved from `0x21` to `0x22`) are from
  `84745b94a9d63fc0a69fd6e06b8a9bbd9ec937d8`.
  `decode.json`, `encode.json` and `handshake.json` at `extension-packet`
  0.21.0 (capability `pack_http`, `msg` `0x22` `PACK_LOCATION` and `0x23`
  `PACK_HAVE`, `PACK_WANT`'s `want_flags`; the unknown-msg case moved from
  `0x22` to `0x24`), and the new `pack-location.json` and
  `mirror-hold.json`, are from `c760ce7d66e89b878309028c0a126b88b0dd3b30`.
- `banners/messages.json`, `assemble.json`, `frame-at.json`: the `banners`
  0.1.0 (draft) bodies, assembling a sequence from its parts, and the frame
  shown at a time, from the same commit `b1b4d67`.
- `pack-cues/cue.json`: the `pack-cues` 0.1.0 (draft) `CUE` bodies, from
  `84745b94a9d63fc0a69fd6e06b8a9bbd9ec937d8`.
- `pack-settings/messages.json`, `entries.json`, `chunks.json`, `writes.json`:
  the `pack-settings` 0.1.0 (draft) bodies, entries lists, chunking and the
  server's write rule, from the same commit `026c506`.
- `commands/messages.json`, `encode.json`, `answer.json`: the `commands`
  0.1.0 (draft) bodies (`CMD_LIST_REQ`, `CMD_LIST`, `CMD_LIST_CHANGED`) and
  which `CMD_LIST` answers a request, from
  `9f4c65672d5a7b584fa4cfeaa2cc76cd9455ffa5`.
- `extension-packet/transport.json`: the core transport limits a granted
  `max_datagram` sets, from `f0b115f0c95e46c61358572b16602b30a144a515`
  (`extension-packet` 0.4.0, draft).
- `compression/decompress.json`, `may_compress.json`: decoding a
  `COMPRESSED` body (including hostile frames: bombs, oversize, truncated)
  and the sending rules, from `fb6b6664d027dd798ea6c889ac41b6f0a173703a`
  (`compression` 0.1.0, draft).
- `position-rate/thin.json`: the thinning rule for a fast sender's positions,
  from `616d369fab5b5c6df215b0582316e2d2c4383f04` (`position-rate` 0.1.0, draft).
- `bots/messages.json`, `room.json`, `fill.json`: bots `DATA` payloads with skill, senses and fill bots, the limits with fill bots counted, and filling teams (`bots` 0.5.1, draft; `messages.json` and `fill.json` are 0.5.0, unchanged in 0.5.1), from subspace-extensions commit 66c014bfde262ecdf88cf499581a5a8d9686602a (subspace-extensions#458, after #457 for subspace-extensions#365).
- `bots/names.json`, `who-plays.json`: the name rules and the placement that makes room for pilots (`bots` 0.2.0, draft, unchanged through 0.5.1), from subspace-extensions commit 0fbc7fdfb886bc908c3c2846fc7f7fb73038bbae (subspace-extensions#121).
- `shop/messages.json`, `handle.json`: shop `DATA` payloads and the request rules. `messages.json` is `shop` 0.3.0 (draft: item keys at the end of `CATALOG`), from subspace-extensions commit 005fc96 (subspace-extensions#217, closing #215). Before that, `shop` 0.1.1, from subspace-extensions commit 669df742f59738504fbc44ac46872baf3b0ba859 (subspace-extensions#61, closing #59: `encode-result-unknown-status` lost a stray byte). `handle.json` is unchanged since 159ee66 (subspace-extensions#17).
- `voice-menu/messages.json`, `phrases.json`, `square.json`: Voice Menu `DATA` payloads, the phrase table and the map square (`voice-menu` 0.2.0, draft), from subspace-extensions commit 76a7f71 (subspace-extensions#57, closing #56).
- `positions-ext/decode.json`, `encode.json`: `POS_EXT` frame bodies. These
  were written here, from the spec page's layout by an encoder independent of
  `ext::pos`, and are proposed to the spec repository unchanged in
  subspace-extensions#15. Once they merge there, they are vendored from that
  commit like the rest.
- `tile-layer/messages.json`, `apply.json`: `TILE_LAYER` bodies and applying
  them to an overlay. These come from later commits than the rest; the other
  directories stay at the commit above until their own pages are updated.
  `apply.json` is from `159ee66cfd3dd7be811414c96f51a9c150dba5c8` (`tile-layer`
  0.1.0, draft) and is unchanged since. `messages.json` is from
  `d02f396fd80d77da3bbfff9681a3acf396e74ce5` (`tile-layer` 0.1.1, draft), which
  fixed two wrong `encode` cases
  ([subspace-extensions#18](https://github.com/subspace-foundation/subspace-extensions/issues/18)).
