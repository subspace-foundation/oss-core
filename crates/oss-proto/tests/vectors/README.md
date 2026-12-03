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
  `decode.json` and `encode.json` were then updated from
  `fb6b6664d027dd798ea6c889ac41b6f0a173703a` (`extension-packet` 0.5.0,
  draft: the `COMPRESSED` message). One older case there,
  `decode-unknown-msg-0x06`, still expects `0x06` to be unknown; the test lists
  it in `KNOWN_BAD` with the result 0.5.0 actually gives, until a fixed copy
  is vendored.
- `extension-packet/transport.json`: the core transport limits a granted
  `max_datagram` sets, from `f0b115f0c95e46c61358572b16602b30a144a515`
  (`extension-packet` 0.4.0, draft).
- `compression/decompress.json`, `may_compress.json`: decoding a
  `COMPRESSED` body (including hostile frames: bombs, oversize, truncated)
  and the sending rules, from `fb6b6664d027dd798ea6c889ac41b6f0a173703a`
  (`compression` 0.1.0, draft).
- `position-rate/thin.json`: the thinning rule for a fast sender's positions,
  from `616d369fab5b5c6df215b0582316e2d2c4383f04` (`position-rate` 0.1.0, draft).
- `voice-menu/messages.json`: Voice Menu `DATA` payloads.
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
