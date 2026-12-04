//! Load and soak harness for the server side of `oss-net`.
//!
//! Simulates many players connected to one [`Server`] over a lossy, jittery
//! network, with the traffic of a busy arena: position updates every 100 ms
//! relayed to nearby players, reliable chat broadcast to everyone, and players
//! leaving (politely or by vanishing) and joining. Everything runs in one thread
//! on a simulated clock, so runs are reproducible: the same arguments give the
//! same packet counts on any machine, and only the timings differ.
//!
//! Only the server's work is timed and its heap usage tracked; the simulated
//! clients and network are free. `server CPU` is the server's time divided by
//! the simulated duration: the fraction of one core a real server would need.
//!
//! ```sh
//! cargo run --release -p oss-net --example soak -- --peers 500 --seconds 60
//! cargo run --release -p oss-net --example soak -- --help
//! ```
//!
//! See `docs/performance.md` for the scenario, what is measured and results.

// The heap tracker is a global allocator wrapper, which needs `unsafe`; it only
// forwards to `System` and updates counters.
#![allow(unsafe_code)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap};
use std::process::ExitCode;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use oss_net::opensec::{Entropy, OpenSecAcceptor, OpenSecClientHandshake, ServerKey};
use oss_net::{
    Config, Connection, Event, Handshake, Limits, NullAcceptor, Priority, SendFlags, Server,
    VieAcceptor, VieClientHandshake,
};

// ---- heap tracking --------------------------------------------------------------

thread_local! {
    static IN_SERVER: Cell<bool> = const { Cell::new(false) };
}
static SERVER_ALLOCS: AtomicU64 = AtomicU64::new(0);
static SERVER_LIVE: AtomicI64 = AtomicI64::new(0);
static TOTAL_LIVE: AtomicI64 = AtomicI64::new(0);
static TOTAL_PEAK: AtomicI64 = AtomicI64::new(0);

fn in_server() -> bool {
    IN_SERVER.try_with(Cell::get).unwrap_or(false)
}

fn account(delta: i64, is_alloc: bool) {
    let live = TOTAL_LIVE.fetch_add(delta, Ordering::Relaxed) + delta;
    TOTAL_PEAK.fetch_max(live, Ordering::Relaxed);
    if in_server() {
        SERVER_LIVE.fetch_add(delta, Ordering::Relaxed);
        if is_alloc {
            SERVER_ALLOCS.fetch_add(1, Ordering::Relaxed);
        }
    }
}

struct Tracking;

unsafe impl GlobalAlloc for Tracking {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        account(layout.size() as i64, true);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        account(-(layout.size() as i64), false);
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        account(new_size as i64 - layout.size() as i64, true);
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: Tracking = Tracking;

/// Runs an oss-net call with its heap use attributed to the server.
fn srv<T>(f: impl FnOnce() -> T) -> T {
    IN_SERVER.with(|c| c.set(true));
    let r = f();
    IN_SERVER.with(|c| c.set(false));
    r
}

/// Like [`srv`], and also adds the call's time to `clock`.
fn server_work<T>(clock: &mut Duration, f: impl FnOnce() -> T) -> T {
    let t = Instant::now();
    let r = srv(f);
    *clock += t.elapsed();
    r
}

// ---- options --------------------------------------------------------------------

#[derive(Debug, Clone)]
struct Opts {
    peers: usize,
    seconds: u64,
    warmup: u64,
    loss: f64,
    latency_ms: u64,
    jitter_ms: u64,
    position_ms: u64,
    fanout: usize,
    chat_interval_ms: u64,
    urgent_chat: bool,
    churn_ms: u64,
    cipher: String,
    seed: u64,
    json: bool,
    max_cpu: Option<f64>,
    batch: Option<Batch>,
    transfer_kb: usize,
    transfer_ms: u64,
    transfer_big: bool,
    max_datagram: Option<u16>,
}

/// `--batch`: relayed positions are queued per recipient during a tick and
/// sent at the end of it, packed into packets of `header + k * entry` bytes of
/// at most `max`, the way batched positions (`0x39`/`0x3A`) or a `POS_EXT`
/// frame would carry them. `full_pct` of relayed positions still go out at
/// once as a 16-byte `0x28`, as a zone sends weapons and bounty refreshes.
#[derive(Debug, Clone, Copy)]
struct Batch {
    entry: usize,
    header: usize,
    max: usize,
    full_pct: f64,
}

impl Default for Opts {
    fn default() -> Self {
        Self {
            peers: 500,
            seconds: 60,
            warmup: 5,
            loss: 2.0,
            latency_ms: 40,
            jitter_ms: 10,
            position_ms: 100,
            fanout: 30,
            chat_interval_ms: 60_000,
            urgent_chat: false,
            churn_ms: 1_000,
            cipher: "vie".into(),
            seed: 1,
            json: false,
            max_cpu: None,
            batch: None,
            transfer_kb: 0,
            transfer_ms: 10_000,
            transfer_big: false,
            max_datagram: None,
        }
    }
}

const HELP: &str = "\
soak: load and soak test for oss-net's Server

options (defaults in brackets):
  --peers N            simulated players [500]
  --seconds N          measured duration, simulated seconds [60]
  --warmup N           unmeasured seconds before that [5]
  --loss PCT           datagram loss each way, percent [2]
  --latency MS         one-way latency [40]
  --jitter MS          extra random delay, 0..MS (reorders datagrams) [10]
  --position-ms MS     position update interval per player [100]
  --fanout N           players each position is relayed to [30]
  --chat-interval MS   reliable chat per player, broadcast to all; 0 = none [60000]
  --urgent-chat        send the chat as an urgent reliable (repeated once if
                       not acked within Config::urgent_repeat_ms) [off]
  --churn-ms MS        one player leaves and a new one joins every MS; 0 = none [1000]
  --cipher C           none | vie | opensec [vie]
  --seed N             random seed [1]
  --json               print one JSON line instead of the table
  --max-cpu PCT        exit 1 if server CPU exceeds PCT of a core (for CI)
  --batch E:H:M        relay positions batched once per tick: packets of an
                       H-byte header and E-byte entries, at most M bytes
                       (10:1:480 is 0x39; 20:13:480 a POS_EXT frame) [off]
  --batch-full PCT     with --batch, PCT of relayed positions still go out at
                       once as a full 16-byte 0x28 [0]
  --transfer KB        the server sends each player a KB-kilobyte reliable
                       transfer (a map or pack download); 0 = none [0]
  --transfer-ms MS     interval between one player's transfers [10000]
  --transfer-big       send transfers as one big packet (00 08/09) instead of
                       a sized transfer (00 0A); at most 64 KB
  --max-datagram N     both ends use the limits a granted max_datagram of N
                       sets (512..=1400): larger datagrams and slices, and a
                       64-packet reliable window [off: classic limits]
";

fn parse() -> Result<Opts, String> {
    let mut o = Opts::default();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        let mut val = || args.next().ok_or(format!("{a} needs a value"));
        let num = |v: String| v.parse::<u64>().map_err(|e| format!("{a}: {e}"));
        let flt = |v: String| v.parse::<f64>().map_err(|e| format!("{a}: {e}"));
        match a.as_str() {
            "--peers" => o.peers = num(val()?)? as usize,
            "--seconds" => o.seconds = num(val()?)?,
            "--warmup" => o.warmup = num(val()?)?,
            "--loss" => o.loss = flt(val()?)?,
            "--latency" => o.latency_ms = num(val()?)?,
            "--jitter" => o.jitter_ms = num(val()?)?,
            "--position-ms" => o.position_ms = num(val()?)?.max(10),
            "--fanout" => o.fanout = num(val()?)? as usize,
            "--chat-interval" => o.chat_interval_ms = num(val()?)?,
            "--urgent-chat" => o.urgent_chat = true,
            "--churn-ms" => o.churn_ms = num(val()?)?,
            "--cipher" => o.cipher = val()?,
            "--seed" => o.seed = num(val()?)?,
            "--json" => o.json = true,
            "--max-cpu" => o.max_cpu = Some(flt(val()?)?),
            "--batch" => {
                let v = val()?;
                let f: Vec<usize> = v
                    .split(':')
                    .map(|n| n.parse::<usize>())
                    .collect::<Result<_, _>>()
                    .map_err(|e| format!("--batch {v}: {e}"))?;
                let [entry, header, max] = f[..] else {
                    return Err(format!("--batch wants ENTRY:HEADER:MAX, got {v}"));
                };
                if entry == 0 || header == 0 || header + entry > max || max > 512 {
                    return Err(format!(
                        "--batch {v}: need 0 < entry, 0 < header, header + entry <= max <= 512"
                    ));
                }
                let full_pct = o.batch.map_or(0.0, |b| b.full_pct);
                o.batch = Some(Batch {
                    entry,
                    header,
                    max,
                    full_pct,
                });
            }
            "--batch-full" => {
                let pct = flt(val()?)?;
                match o.batch.as_mut() {
                    Some(b) => b.full_pct = pct,
                    None => return Err("--batch-full needs --batch first".into()),
                }
            }
            "--transfer" => o.transfer_kb = num(val()?)? as usize,
            "--transfer-ms" => o.transfer_ms = num(val()?)?.max(10),
            "--transfer-big" => o.transfer_big = true,
            "--max-datagram" => {
                let n = num(val()?)?;
                if !(512..=1400).contains(&n) {
                    return Err(format!("--max-datagram {n}: need 512..=1400"));
                }
                o.max_datagram = Some(n as u16);
            }
            "-h" | "--help" => return Err(HELP.into()),
            other => return Err(format!("unknown option {other}\n\n{HELP}")),
        }
    }
    if !["none", "vie", "opensec"].contains(&o.cipher.as_str()) {
        return Err(format!("unknown cipher {}", o.cipher));
    }
    if o.transfer_big && o.transfer_kb > 64 {
        return Err("--transfer-big carries at most 64 KB".into());
    }
    Ok(o)
}

// ---- simulation -----------------------------------------------------------------

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        // xorshift64*
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: u64) -> u64 {
        if n == 0 { 0 } else { self.next() % n }
    }
    fn chance(&mut self, pct: f64) -> bool {
        (self.next() % 1_000_000) as f64 / 10_000.0 < pct
    }
}

fn entropy(seed: u64) -> Entropy {
    let s = Mutex::new(Rng(seed | 1));
    Arc::new(move |b: &mut [u8]| {
        let mut r = s.lock().unwrap();
        for v in b.iter_mut() {
            *v = r.next() as u8;
        }
    })
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Dest {
    Server(u32),
    Client(u32),
}

/// A datagram on the simulated network: delivery time, destination, per-link
/// sequence number, bytes.
type InFlight = (u64, Dest, u64, Vec<u8>);

/// One simulated player.
struct Peer {
    conn: Connection,
    /// Next time to send a position update.
    next_position: u64,
    next_chat: u64,
    /// Highest chat id received (they must arrive in increasing order).
    last_chat: Option<u64>,
    chats_received: u64,
    positions_received: u64,
    /// Present for the whole measured period (for the delivery check).
    stable: bool,
    joined_at: u64,
}

const POSITION: u8 = 0x03;
const S2C_POSITION: u8 = 0x28;
/// First byte of a `--batch` packet: `0x39` for a one-byte header, else the
/// extension frame's `0x40`.
const BATCH_39: u8 = 0x39;
const EXT_40: u8 = 0x40;
const CHAT: u8 = 0x06;
/// First byte of a `--transfer` payload, followed by the time it was queued.
const TRANSFER: u8 = 0x70;

/// The `q` quantile (0..=1) of sorted `v`, or 0 if empty.
fn quantile(v: &[u64], q: f64) -> u64 {
    if v.is_empty() {
        return 0;
    }
    v[((v.len() - 1) as f64 * q).round() as usize]
}

#[derive(Default)]
struct Totals {
    server_time: Duration,
    datagrams_in: u64,
    datagrams_out: u64,
    bytes_in: u64,
    bytes_out: u64,
    packets_in: u64,
    packets_out: u64,
    positions_relayed: u64,
    chats_sent: u64,
    joins: u64,
    leaves: u64,
    timeouts: u64,
    server_allocs: u64,
}

fn main() -> ExitCode {
    let o = match parse() {
        Ok(o) => o,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    let wall = Instant::now();
    let mut rng = Rng(o.seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);

    let opensec_key = ServerKey::generate(&entropy(o.seed ^ 0x5EC));
    let mut server: Server<u32> = Server::new(Config::server());
    match o.cipher.as_str() {
        "none" => server.add_acceptor(Box::new(NullAcceptor)),
        "vie" => server.add_acceptor(Box::new(VieAcceptor::default())),
        _ => server.add_acceptor(Box::new(OpenSecAcceptor::new(
            Some(opensec_key.clone()),
            entropy(o.seed ^ 0xACC),
        ))),
    }

    let new_client = |rng: &mut Rng, now: u64| -> Connection {
        let hs: Box<dyn Handshake> = match o.cipher.as_str() {
            "opensec" => Box::new(OpenSecClientHandshake::new(
                &entropy(rng.next()),
                Some(opensec_key.public()),
            )),
            // The null acceptor answers an unencrypted session, and a handshake
            // only takes that answer if it asked for one, so "none" has to ask.
            "none" => Box::new(VieClientHandshake::unencrypted()),
            _ => Box::new(VieClientHandshake::new(rng.next() as u32)),
        };
        let mut c = Connection::client(Config::client(), hs, now);
        // A client that offers max_datagram accepts the larger limits from the
        // moment it sends CAPS; it sends with them once the grant arrives.
        if let Some(n) = o.max_datagram {
            c.accept_limits(Limits::granted(n));
        }
        c
    };

    let mut peers: BTreeMap<u32, Peer> = BTreeMap::new();
    let mut next_addr = 1u32;
    // Each direction of each player's link has its own random stream and
    // sequence numbers, so loss and jitter do not depend on the order in which
    // the server happens to emit datagrams for different players: runs with the
    // same arguments produce the same traffic.
    let mut net: BinaryHeap<Reverse<InFlight>> = BinaryHeap::new();
    let mut links: BTreeMap<(bool, u32), (Rng, u64)> = BTreeMap::new();
    let seed = o.seed;
    let mut send_net = |_: &mut Rng, net: &mut BinaryHeap<_>, now: u64, dest: Dest, d: Vec<u8>| {
        let key = match dest {
            Dest::Server(a) => (true, a),
            Dest::Client(a) => (false, a),
        };
        let (rng, seq) = links.entry(key).or_insert_with(|| {
            let mix =
                (u64::from(key.1) << 1 | u64::from(key.0)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
            (Rng((seed ^ mix) | 1), 0)
        });
        if rng.chance(o.loss) {
            return;
        }
        let at = now + o.latency_ms + rng.below(o.jitter_ms + 1);
        *seq += 1;
        net.push(Reverse((at, dest, *seq, d)));
    };

    let measure_from = o.warmup * 1_000;
    let end = measure_from + o.seconds * 1_000;
    // After `end`, stop new traffic and let reliable data drain.
    let drain_until = end + 10_000;
    let mut t = Totals::default();
    let mut chat_id = 0u64;
    // Server-side record of chats sent to each address.
    let mut chats_to: BTreeMap<u32, u64> = BTreeMap::new();
    let mut connected: Vec<u32> = Vec::new();
    let mut last_churn = 0u64;
    let mut heap_at_start = 0i64;
    let mut allocs_at_start = 0u64;
    let mut pos_pkt = [0u8; 22];
    pos_pkt[0] = POSITION;
    let mut s2c_pos = [0u8; 16];
    let mut outbox: Vec<(u32, Vec<u8>)> = Vec::with_capacity(4096);
    let mut reasons: BTreeMap<String, u64> = BTreeMap::new();
    s2c_pos[0] = S2C_POSITION;
    // `--batch`: each recipient's packet being filled this tick, indexed by
    // address (addresses are handed out from 1 upward), as a zone would index
    // it by player id.
    let mut pending: Vec<Vec<u8>> = Vec::new();
    let mut full_rng = Rng(o.seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut entry_buf = [0u8; 512];
    // `--transfer`: next transfer time per address; completion times (ms) of
    // transfers queued in the measured period; delivery latency (ms) of chats
    // sent in it.
    let mut next_transfer: BTreeMap<u32, u64> = BTreeMap::new();
    let mut transfers_sent = 0u64;
    let mut transfer_times: Vec<u64> = Vec::new();
    let mut chat_latency: Vec<u64> = Vec::new();
    let mut transfer_buf = vec![0u8; o.transfer_kb * 1024];

    // Stagger joins over the first two seconds.
    let join_gap = (2_000 / o.peers.max(1) as u64).max(1);
    let mut to_join = o.peers;

    let mut now = 0u64;
    while now < drain_until {
        now += 10;
        let measuring = now > measure_from && now <= end;
        if now == measure_from + 10 {
            t = Totals::default();
            heap_at_start = SERVER_LIVE.load(Ordering::Relaxed);
            allocs_at_start = SERVER_ALLOCS.load(Ordering::Relaxed);
            for p in peers.values_mut() {
                p.stable = p.conn.is_connected();
                p.chats_received = 0;
                p.last_chat = None;
            }
            chats_to.clear();
        }

        // Joins and churn.
        while to_join > 0 && now >= (o.peers - to_join) as u64 * join_gap {
            to_join -= 1;
            let addr = next_addr;
            next_addr += 1;
            peers.insert(
                addr,
                Peer {
                    conn: new_client(&mut rng, now),
                    next_position: now + rng.below(o.position_ms),
                    next_chat: now + rng.below(o.chat_interval_ms.max(1)),
                    last_chat: None,
                    chats_received: 0,
                    positions_received: 0,
                    stable: false,
                    joined_at: now,
                },
            );
            if measuring {
                t.joins += 1;
            }
        }
        if o.churn_ms > 0 && now <= end && now >= 3_000 && now - last_churn >= o.churn_ms {
            last_churn = now;
            let ids: Vec<u32> = peers.keys().copied().collect();
            if let Some(&victim) = ids.get(rng.below(ids.len() as u64) as usize) {
                let mut p = peers.remove(&victim).unwrap();
                // Half leave politely; half vanish and must time out.
                if rng.below(2) == 0 {
                    p.conn.disconnect();
                    while let Some(d) = p.conn.poll_transmit() {
                        send_net(&mut rng, &mut net, now, Dest::Server(victim), d);
                    }
                }
                if measuring {
                    t.leaves += 1;
                }
                to_join += 1;
            }
        }

        // Deliver due datagrams.
        while let Some(Reverse((at, ..))) = net.peek() {
            if *at > now {
                break;
            }
            let Reverse((_, dest, _, d)) = net.pop().unwrap();
            match dest {
                Dest::Server(addr) => {
                    if measuring {
                        t.datagrams_in += 1;
                        t.bytes_in += d.len() as u64;
                    }
                    server_work(&mut t.server_time, || server.handle_datagram(now, addr, &d));
                }
                Dest::Client(addr) => {
                    if let Some(p) = peers.get_mut(&addr) {
                        p.conn.handle_datagram(now, &d);
                    }
                }
            }
        }

        // Clients: traffic and events.
        let traffic = now <= end;
        for (&addr, p) in peers.iter_mut() {
            p.conn.tick(now);
            if p.conn.is_connected() && traffic {
                if now >= p.next_position {
                    p.next_position += o.position_ms;
                    pos_pkt[1..5].copy_from_slice(&(now as u32).to_le_bytes());
                    p.conn.send(&pos_pkt, false);
                }
                if o.chat_interval_ms > 0 && now >= p.next_chat {
                    p.next_chat += o.chat_interval_ms;
                    p.conn.send(&[CHAT, 2, 0, 0xFF, 0xFF, b'h', b'i', 0], true);
                }
            }
            while let Some(e) = p.conn.poll_event() {
                if matches!(e, Event::Connected)
                    && let Some(n) = o.max_datagram
                {
                    // The CAPS_ACK granting it, in a real session.
                    p.conn.use_limits(Limits::granted(n));
                }
                if let Event::Packet(pk) = e {
                    match pk[0] {
                        TRANSFER if pk.len() >= 9 => {
                            let sent = u64::from_le_bytes(pk[1..9].try_into().unwrap());
                            if sent > measure_from && sent <= end {
                                transfer_times.push(now - sent);
                            }
                        }
                        S2C_POSITION => p.positions_received += 1,
                        BATCH_39 | EXT_40 => {
                            if let Some(b) = o.batch {
                                p.positions_received += ((pk.len() - b.header) / b.entry) as u64;
                            }
                        }
                        CHAT if pk.len() >= 9 => {
                            let id = u64::from_le_bytes(pk[1..9].try_into().unwrap());
                            assert!(
                                p.last_chat.is_none_or(|l| id > l),
                                "chat out of order for {addr}"
                            );
                            p.last_chat = Some(id);
                            p.chats_received += 1;
                            let sent = u64::from_le_bytes(pk[9..17].try_into().unwrap());
                            if sent > measure_from && sent <= end {
                                chat_latency.push(now - sent);
                            }
                        }
                        _ => {}
                    }
                    p.conn.recycle(pk);
                }
            }
            while let Some(d) = p.conn.poll_transmit() {
                send_net(&mut rng, &mut net, now, Dest::Server(addr), d.clone());
                p.conn.recycle(d);
            }
        }
        peers.retain(|_, p| !p.conn.is_closed());

        // Server: tick, application logic (relay positions, broadcast chat),
        // transmit. The whole step is timed (the relay logic is trivial next to
        // the transport); only oss-net calls count towards the server's heap.
        let step = Instant::now();
        srv(|| server.tick(now));
        while let Some((from, e)) = srv(|| server.poll_event()) {
            match e {
                Event::Connected => {
                    // Sorted, so relay targets do not depend on event order.
                    let i = connected.partition_point(|&a| a < from);
                    connected.insert(i, from);
                    if let Some(n) = o.max_datagram {
                        // The server grants max_datagram and switches as it
                        // sends CAPS_ACK.
                        if let Some(c) = server.connection_mut(&from) {
                            srv(|| c.use_limits(Limits::granted(n)));
                        }
                    }
                    if o.transfer_kb > 0 {
                        next_transfer.insert(from, now + rng.below(o.transfer_ms));
                    }
                }
                Event::Disconnected(reason) => {
                    connected.retain(|&a| a != from);
                    next_transfer.remove(&from);
                    if let Some(b) = pending.get_mut(from as usize) {
                        *b = Vec::new();
                    }
                    if measuring || now > end {
                        *reasons.entry(format!("{reason:?}")).or_insert(0u64) += 1;
                    }
                    if measuring && matches!(reason, oss_net::DisconnectReason::Timeout) {
                        t.timeouts += 1;
                    }
                }
                Event::Packet(pk) => {
                    if measuring {
                        t.packets_in += 1;
                    }
                    match pk[0] {
                        POSITION if !connected.is_empty() => {
                            let i = connected.iter().position(|&a| a == from).unwrap_or(0);
                            s2c_pos[1..5].copy_from_slice(&pk[1..5]);
                            s2c_pos[5] = from as u8;
                            let n = o.fanout.min(connected.len() - 1);
                            let flags = SendFlags {
                                reliable: false,
                                priority: Priority::Normal,
                                droppable: true,
                            };
                            let mut sent = 0u64;
                            for k in 1..=n {
                                let to = connected[(i + k) % connected.len()];
                                let Some(b) = o.batch else {
                                    srv(|| server.send_with(&to, &s2c_pos, flags));
                                    sent += 1;
                                    continue;
                                };
                                if full_rng.chance(b.full_pct) {
                                    srv(|| server.send_with(&to, &s2c_pos, flags));
                                    sent += 1;
                                    continue;
                                }
                                // Encode an entry from the position, as a zone
                                // would; this is inside the timed step.
                                let entry = &mut entry_buf[..b.entry];
                                for (j, e) in entry.iter_mut().enumerate() {
                                    *e = s2c_pos[1 + j % 15];
                                }
                                if pending.len() <= to as usize {
                                    pending.resize_with(to as usize + 1, Vec::new);
                                }
                                let buf = &mut pending[to as usize];
                                if buf.len() + b.entry > b.max {
                                    srv(|| server.send_with(&to, buf, flags));
                                    sent += 1;
                                    buf.clear();
                                }
                                if buf.is_empty() {
                                    buf.push(if b.header == 1 { BATCH_39 } else { EXT_40 });
                                    buf.resize(b.header, 0);
                                }
                                buf.extend_from_slice(entry);
                            }
                            if measuring {
                                t.positions_relayed += n as u64;
                                t.packets_out += sent;
                            }
                        }
                        CHAT => {
                            chat_id += 1;
                            let mut msg = [0u8; 24];
                            msg[0] = CHAT;
                            msg[1..9].copy_from_slice(&chat_id.to_le_bytes());
                            msg[9..17].copy_from_slice(&now.to_le_bytes());
                            let flags = SendFlags {
                                reliable: true,
                                priority: if o.urgent_chat {
                                    Priority::Urgent
                                } else {
                                    Priority::Normal
                                },
                                droppable: false,
                            };
                            for &to in &connected {
                                if srv(|| server.send_with(&to, &msg, flags)) {
                                    *chats_to.entry(to).or_default() += 1;
                                }
                            }
                            if measuring {
                                t.chats_sent += connected.len() as u64;
                                t.packets_out += connected.len() as u64;
                            }
                        }
                        _ => {}
                    }
                    srv(|| server.recycle(pk));
                }
                _ => {}
            }
        }
        // Large reliable transfers due this tick.
        if now <= end {
            for (to, at) in next_transfer.iter_mut() {
                if *at > now {
                    continue;
                }
                *at += o.transfer_ms;
                transfer_buf[0] = TRANSFER;
                transfer_buf[1..9].copy_from_slice(&now.to_le_bytes());
                let Some(c) = server.connection_mut(to) else {
                    continue;
                };
                if o.transfer_big {
                    srv(|| c.send(&transfer_buf, true));
                } else {
                    let data = transfer_buf.clone();
                    srv(|| c.send_sized(data));
                }
                if measuring {
                    transfers_sent += 1;
                }
            }
        }
        // End of the tick: what each recipient's batch holds goes out now.
        let flags = SendFlags {
            reliable: false,
            priority: Priority::Normal,
            droppable: true,
        };
        for (to, buf) in pending
            .iter_mut()
            .enumerate()
            .filter(|(_, b)| !b.is_empty())
        {
            let to = to as u32;
            srv(|| server.send_with(&to, buf, flags));
            buf.clear();
            if measuring {
                t.packets_out += 1;
            }
        }
        while let Some((to, d)) = srv(|| server.poll_transmit()) {
            if measuring {
                t.datagrams_out += 1;
                t.bytes_out += d.len() as u64;
            }
            outbox.push((to, d));
        }
        t.server_time += step.elapsed();
        for (to, d) in outbox.drain(..) {
            send_net(&mut rng, &mut net, now, Dest::Client(to), d.clone());
            let r = Instant::now();
            srv(|| server.recycle(d));
            t.server_time += r.elapsed();
        }
        if now == end {
            t.server_allocs = SERVER_ALLOCS.load(Ordering::Relaxed) - allocs_at_start;
        }
    }

    // Delivery check: players present for the whole run got every chat the
    // server queued for them, in order.
    // Chats still queued on the server when the drain period ended (the link
    // was saturated) are reported separately from chats that were lost.
    let mut stable = 0;
    let mut missing = 0u64;
    let mut backlog = 0u64;
    let mut dropped_stable = 0u64;
    for (addr, p) in &peers {
        if p.stable && p.joined_at <= measure_from {
            stable += 1;
            let sent = chats_to.get(addr).copied().unwrap_or(0);
            let short = sent.saturating_sub(p.chats_received);
            let Some(conn) = server.connection(addr) else {
                // The server dropped this player (see the disconnect reasons);
                // its client has not noticed yet.
                dropped_stable += 1;
                continue;
            };
            let queued = conn.queued_reliable() as u64;
            let queued = queued.min(short);
            backlog += queued;
            missing += short - queued;
        }
    }

    let secs = o.seconds as f64;
    let cpu = t.server_time.as_secs_f64() / secs * 100.0;
    let pkts = (t.packets_in + t.packets_out).max(1);
    let per_packet_ns = t.server_time.as_nanos() as f64 / pkts as f64;
    let server_heap = SERVER_LIVE.load(Ordering::Relaxed);
    let per_peer = server_heap as f64 / server.len().max(1) as f64;
    let ok = missing == 0 && o.max_cpu.is_none_or(|m| cpu <= m);

    // Large transfers: completion time from queueing to the whole payload
    // arriving, and the goodput one transfer gets; chat latency alongside.
    transfer_times.sort_unstable();
    chat_latency.sort_unstable();
    let transfer_ms_mean = if transfer_times.is_empty() {
        0.0
    } else {
        transfer_times.iter().sum::<u64>() as f64 / transfer_times.len() as f64
    };
    let goodput_kbit = if transfer_ms_mean > 0.0 {
        (o.transfer_kb * 1024 * 8) as f64 / transfer_ms_mean
    } else {
        0.0
    };
    let limits = o
        .max_datagram
        .map_or("classic".to_string(), |n| format!("max_datagram {n}"));
    let large_json = format!(
        "\"limits\":\"{limits}\",\"transfer_kb\":{},\"transfer_kind\":\"{}\",\"transfers_sent\":{transfers_sent},\"transfers_done\":{},\
\"transfer_ms_mean\":{transfer_ms_mean:.0},\"transfer_ms_p50\":{},\"transfer_ms_p95\":{},\"transfer_ms_max\":{},\"transfer_goodput_kbit\":{goodput_kbit:.0},\
\"urgent_chat\":{},\"chat_ms_p50\":{},\"chat_ms_p95\":{},\"chat_ms_p99\":{},\"chat_ms_max\":{},",
        o.transfer_kb,
        if o.transfer_big { "big" } else { "sized" },
        transfer_times.len(),
        quantile(&transfer_times, 0.5),
        quantile(&transfer_times, 0.95),
        transfer_times.last().copied().unwrap_or(0),
        o.urgent_chat,
        quantile(&chat_latency, 0.5),
        quantile(&chat_latency, 0.95),
        quantile(&chat_latency, 0.99),
        chat_latency.last().copied().unwrap_or(0),
    );

    if o.json {
        println!(
            "{{\"peers\":{},\"seconds\":{},\"cipher\":\"{}\",\"loss\":{},\"latency_ms\":{},\"jitter_ms\":{},\"fanout\":{},\"position_ms\":{},\"chat_interval_ms\":{},\"churn_ms\":{},\"seed\":{},\"batch\":\"{}\",\
\"server_cpu_pct\":{:.2},\"server_ns_per_packet\":{:.0},\"packets_in_per_s\":{:.0},\"packets_out_per_s\":{:.0},\"datagrams_in_per_s\":{:.0},\"datagrams_out_per_s\":{:.0},\"kbit_in\":{:.0},\"kbit_out\":{:.0},\
\"server_heap_bytes\":{},\"heap_per_peer\":{:.0},\"server_heap_growth\":{},\"server_allocs_per_s\":{:.1},\"joins\":{},\"leaves\":{},\"timeouts\":{},\"stable_peers\":{},\"chats_missing\":{},\"chats_still_queued\":{},\"stable_dropped_by_server\":{},\"server_disconnects\":{{{}}},{}\"wall_s\":{:.1}}}",
            o.peers,
            o.seconds,
            o.cipher,
            o.loss,
            o.latency_ms,
            o.jitter_ms,
            o.fanout,
            o.position_ms,
            o.chat_interval_ms,
            o.churn_ms,
            o.seed,
            o.batch.map_or("off".into(), |b| format!(
                "{}:{}:{} full {}%",
                b.entry, b.header, b.max, b.full_pct
            )),
            cpu,
            per_packet_ns,
            t.packets_in as f64 / secs,
            t.packets_out as f64 / secs,
            t.datagrams_in as f64 / secs,
            t.datagrams_out as f64 / secs,
            t.bytes_in as f64 * 8.0 / 1000.0 / secs,
            t.bytes_out as f64 * 8.0 / 1000.0 / secs,
            server_heap,
            per_peer,
            server_heap - heap_at_start,
            t.server_allocs as f64 / secs,
            t.joins,
            t.leaves,
            t.timeouts,
            stable,
            missing,
            backlog,
            dropped_stable,
            reasons
                .iter()
                .map(|(k, v)| format!("\"{k}\":{v}"))
                .collect::<Vec<_>>()
                .join(","),
            large_json,
            wall.elapsed().as_secs_f64(),
        );
    } else {
        println!(
            "oss-net soak: {} peers, {} s measured after {} s warm-up, cipher {}, seed {}",
            o.peers, o.seconds, o.warmup, o.cipher, o.seed
        );
        println!(
            "network: {}% loss each way, {} ms latency + 0..{} ms jitter",
            o.loss, o.latency_ms, o.jitter_ms
        );
        println!(
            "traffic: position every {} ms relayed to {} players; chat every {} ms per player to all; churn every {} ms",
            o.position_ms, o.fanout, o.chat_interval_ms, o.churn_ms
        );
        if o.transfer_kb > 0 {
            println!(
                "transfers: {} KB to each player every {} ms; transport {limits}",
                o.transfer_kb, o.transfer_ms
            );
        }
        println!();
        println!("server CPU            {cpu:>10.2} % of one core");
        println!(
            "cost per game packet  {per_packet_ns:>10.0} ns   (in + out, all transport work included)"
        );
        println!(
            "game packets in/out   {:>10.0} / {:.0} per s",
            t.packets_in as f64 / secs,
            t.packets_out as f64 / secs
        );
        println!(
            "datagrams in/out      {:>10.0} / {:.0} per s",
            t.datagrams_in as f64 / secs,
            t.datagrams_out as f64 / secs
        );
        println!(
            "bandwidth in/out      {:>10.0} / {:.0} kbit/s",
            t.bytes_in as f64 * 8.0 / 1000.0 / secs,
            t.bytes_out as f64 * 8.0 / 1000.0 / secs
        );
        println!(
            "server heap           {:>10} bytes  ({per_peer:.0} per connection, {} grown during the run)",
            server_heap,
            server_heap - heap_at_start
        );
        println!(
            "server allocations    {:>10.1} per s",
            t.server_allocs as f64 / secs
        );
        println!(
            "churn                 {:>10} joins, {} leaves, {} timed out",
            t.joins, t.leaves, t.timeouts
        );
        println!(
            "reliable delivery     {:>10} stable players, {} chats missing, {} still queued at the end",
            stable, missing, backlog
        );
        if o.transfer_kb > 0 {
            println!(
                "large transfers       {:>10} of {} sent, {} KB {} each, {limits}",
                transfer_times.len(),
                transfers_sent,
                o.transfer_kb,
                if o.transfer_big {
                    "big packets"
                } else {
                    "sized"
                },
            );
            println!(
                "transfer time         {:>10.0} ms mean, {} p50, {} p95, {} max  ({goodput_kbit:.0} kbit/s per transfer)",
                transfer_ms_mean,
                quantile(&transfer_times, 0.5),
                quantile(&transfer_times, 0.95),
                transfer_times.last().copied().unwrap_or(0),
            );
        }
        if !chat_latency.is_empty() {
            println!(
                "chat latency          {:>10} ms p50, {} p95, {} p99, {} max{}",
                quantile(&chat_latency, 0.5),
                quantile(&chat_latency, 0.95),
                quantile(&chat_latency, 0.99),
                chat_latency.last().copied().unwrap_or(0),
                if o.urgent_chat { " (urgent)" } else { "" },
            );
        }
        println!(
            "process heap peak     {:>10} bytes (server, clients and network together)",
            TOTAL_PEAK.load(Ordering::Relaxed)
        );
        println!(
            "wall time             {:>10.1} s",
            wall.elapsed().as_secs_f64()
        );
    }
    if !o.json {
        println!(
            "server disconnects    {reasons:?}; {dropped_stable} stable players dropped by the server"
        );
    }
    if ok {
        ExitCode::SUCCESS
    } else {
        eprintln!("FAILED: {missing} chats missing; server CPU {cpu:.2}%");
        ExitCode::FAILURE
    }
}
