# oss-core fuzz targets

[cargo-fuzz](https://github.com/rust-fuzz/cargo-fuzz) targets for every decoder and for the transport. This crate is not part of the main workspace, so ordinary builds and CI don't compile libFuzzer. CI only checks that the targets compile.

| Target | What it exercises | Checks beyond "no panic" |
|---|---|---|
| `proto_c2s` | every client-to-server game packet | decoded packets re-encode to bytes that decode to the same value |
| `proto_s2c` | every server-to-client game packet, settings included | same |
| `proto_core` | core `0x00` packets | same |
| `proto_misc` | billing and directory packets | same |
| `proto_ext` | every extension frame (`oss_proto::ext`), as a sized transfer and as a datagram within a frame limit drawn from the input (the default, or a granted `max_datagram` in 512–1400) | a decoded frame re-encodes with the same `Via` to bytes that decode to the same frame, or encoding fails cleanly |
| `formats_lvl` | `.lvl` + eLVL, eLVL sections alone, region bitmaps | rewrite → parse gives the same value |
| `formats_lvz` | `.lvz` archives, section inflation, object sections | same |
| `formats_replay` | `.ossr` replays | rewrite (plain and compressed) gives the same records |
| `net_server` | `oss_net::Server` fed datagrams from four peers, with sends, big and sized transfers, and disconnects in between | no datagram over `max_send` |
| `net_client` | an established client `Connection` fed arbitrary datagrams | same |
| `net_vie` | VIE with arbitrary keys | encrypt → decrypt is the identity |
| `net_opensec` | OpenSec records against a reference replay window; server and client handshakes | exactly the right records are accepted, with their plaintext; tampered and truncated records are rejected |
| `net_relay` | WebSocket relay frames and the stream decoder | frames re-encode; any split of a stream decodes the same |

## Running

You need a nightly toolchain and `cargo install cargo-fuzz`.

```sh
cd fuzz
cargo +nightly fuzz list
cargo +nightly fuzz run net_server -- -max_total_time=300
```

**On Windows (MSVC)**, put the AddressSanitizer runtime on `PATH` first. It lives in the Visual Studio tools directory, for example `VC/Tools/MSVC/<version>/bin/Hostx64/x64`. Without it, targets exit with `STATUS_DLL_NOT_FOUND`.

**Seed corpora.** Corpora and crash artifacts are git-ignored. For the format targets, seed the corpus with real files you have locally, prefixed with a `0x00` byte (the targets use the first byte to pick a mode). Never commit those files.

**`proto_ext`** picks how the frame arrived from its first byte (`% 3`: 0 a sized transfer, 1 a datagram at the default limit, 2 a datagram whose limit the second byte places in 512–1400). A seed corpus can come from the `bytes_hex` frames of the extension-packet vectors in `crates/oss-proto/tests/vectors/extensions/extension-packet/`, each written once with each prefix. Run it with a larger `-max_len` than libFuzzer's default of 4096 bytes, so that large sized transfers and `LEVEL_FILE` frames get generated, and with `-malloc_limit_mb`, so that a length field that makes the decoder allocate more than 512 MiB at once shows up as a finding. The process as a whole grows with the corpus and the larger inputs (467 MB within 30 seconds at this `-max_len`), so its own limit, `-rss_limit_mb`, is set higher, where it catches only a real leak:

```sh
cargo +nightly fuzz run proto_ext -- -max_total_time=300 -max_len=1048576 -rss_limit_mb=2048 -malloc_limit_mb=512
```

The input's reading and the check live in `crates/oss-proto/tests/ext_round_trip/mod.rs`, which the target includes by path. `crates/oss-proto/tests/ext_frame_fuzz.rs` runs the same code on stable over those vectors and mutations of them, so CI covers it without nightly and the two cannot drift.

**Regressions.** Every crash found so far is kept as a regression test in the crate it affected (search for "fuzz" in `crates/*/tests`).
