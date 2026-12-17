# WebTransport gateway

Licence: [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/).

Browsers cannot send UDP datagrams. A **WebTransport gateway** lets a browser client play on an
unmodified zone anyway: the browser opens a WebTransport session (HTTP/3 over QUIC) to the gateway,
and each SubSpace datagram travels as one **WebTransport datagram**. The gateway opens one UDP socket
to the zone per browser session and forwards datagrams both ways, unchanged.

```
browser client ──WebTransport datagrams── gateway ──UDP── zone
                one datagram = one datagram        one socket per session
```

Unlike the [WebSocket relay](websocket-relay.md), nothing here is reliable or ordered below the game:
a lost datagram is lost, as on UDP, so one lost packet never holds up the ones behind it. The game's
own transport (connection setup, reliable delivery, clustering, VIE or OpenSec) runs unchanged above it.

This page describes the gateway the server repository's test-zone kit ships and the browser client
that talks to it. It documents what they do; it is not yet a versioned protocol.

## Session setup

1. The page opens `new WebTransport(url, { requireUnreliable: true })`. The URL is the gateway's
   `https://` address and path (default path `/play/transport`, default UDP port 4543).
   - A gateway without a CA-signed certificate can use a short-lived self-signed one; the page then
     passes its SHA-256 in `serverCertificateHashes` (browsers accept these only for certificates
     valid for under 14 days, ECDSA P-256).
2. The gateway checks the extended CONNECT request:
   - `:method` CONNECT, `:protocol` webtransport and `:path` equal to its configured path, else
     **404**;
   - `origin` one of its configured page origins (exact match, no trailing slash), else **403**;
   - a CONNECT that is still open, at most one WebTransport session per QUIC connection, and at
     most 64 sessions in all, else **429**.
3. The gateway opens a UDP socket to the zone. If that fails it answers **502**.
4. It answers **200** and then opens one **server-initiated unidirectional stream** carrying one record
   of 6 or 8 bytes, then closes it:

   | Offset | Size | Field |
   |---|---|---|
   | 0 | 4 | the zone's IPv4 address, `u32` **big-endian** (0 if the zone is not IPv4) |
   | 4 | 2 | the local UDP port of the gateway's socket to the zone, `u16` **big-endian** |
   | 6 | 2 | *(8-byte record only)* the largest datagram the gateway carries each way, `u16` **big-endian** |

   The client must read this record before it sends its login: the login carries the server address
   and the client's port, and some zones check them against the datagram's source (see
   `Session::set_local_endpoint` in the client). From the zone's side the client *is* that gateway
   socket, so this is the endpoint to report. A record of any other length is an error.

   The gateway's limit:
   - **6-byte record:** the gateway states no limit. The client takes it to carry 1024 bytes, what
     gateways carried before 1152 (one that carries more just gets smaller datagrams than it could).
   - **8-byte record:** the client takes the gateway at its word. A stated limit below 512 (the
     least `max_datagram` of the extension spec), 0 included, is an error the player is shown: below
     it the client would fall back to the classic 512-byte datagrams, which a gateway with that limit
     would drop.
   - **Compatibility:** a client must accept both sizes. A client that accepts only 6 bytes rejects
     the 8-byte record, so a gateway sends 8 bytes only once every client it serves accepts them.

## Datagrams

- Each WebTransport datagram on the session carries exactly one SubSpace datagram, with no framing
  and no header. The gateway forwards each one to the zone as one UDP datagram, and each UDP datagram
  from the zone back as one WebTransport datagram.
- **Size:** 1 to 1152 bytes. Larger or empty datagrams are dropped silently in both directions.
  That carries VIE and OpenSec alike, and lets a granted `max_datagram` (extension spec) download
  packs in larger slices.
  - Why 1152: the gateway's QUIC packets are 1200 bytes, and one carries a WebTransport datagram of
    up to 1177 bytes with the smallest headers. The rest is margin for the headers that can grow
    (a longer connection ID or session stream ID). The margin matters: an implementation that
    queues a datagram too large for any packet may hold every later datagram behind it.
  - The browser client offers the zone `max_datagram` of at most the smallest of 1152, the gateway's
    limit (from the record above) and `datagrams.maxDatagramSize`, read once the session is ready.
    Browsers report a smaller size before the handshake, and one that reports nothing usable is
    taken to carry 1024. So the zone never sends a datagram the gateway or the browser would drop,
    and the client never sends one either. When the smallest of these is below 512, from the
    gateway's record or from the browser, the client refuses the session with an error the player
    is shown, for the reason above.
- **Rate:** browser to zone is limited per session by a token bucket, 250 datagrams a second with a
  burst of 64; datagrams over the limit are dropped. Zone to browser is not limited.
- The browser client keeps at most 16 datagram writes in flight and drops further sends until they
  complete. A drop is not an error: the game's reliable layer resends.

## Closing

- A session closes when the CONNECT stream is reset, the QUIC connection ends (a browser's
  `close()` ends it this way or by the idle timeout), or no datagram has been forwarded to the zone
  for **45 seconds** (datagrams dropped by the rate limit and traffic from the zone do not count;
  QUIC's own idle timeout is also 45 seconds). The gateway then closes the zone socket. It sends nothing to the zone on close: the
  game's own disconnect, if any, is the client's to send before it closes.
- **Starting again from a fresh endpoint** (the security step-down, where the zone must meet the next
  attempt as a new client) is done by closing the session and opening a new one: the new session
  gets a new socket, so a new port, and a new record.

## Operating a gateway

- The gateway forwards to exactly one zone, fixed in its configuration; the browser cannot choose
  the destination.
- Its certificate can be renewed in place; the gateway looks for a new one every 10 minutes, and
  new sessions use it from then on.
- Serve the page from one of the configured origins over HTTPS. Browsers need a secure context for
  WebTransport.
