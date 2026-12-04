//! The per-peer transport state machine.
//!
//! A [`Connection`] is sans-IO: feed it received datagrams with
//! [`Connection::handle_datagram`], drive its timers with [`Connection::tick`]
//! (every ~10 ms is typical), queue packets with [`Connection::send`] /
//! [`Connection::send_sized`], then drain [`Connection::poll_transmit`] (datagrams
//! to put on the wire, already encrypted) and [`Connection::poll_event`]
//! (connection state and received game packets). Time is a caller-supplied
//! monotonic millisecond counter.

use std::collections::VecDeque;

use crate::cipher::{Accept, Cipher, CipherContext, CipherKind, Handshake, Step};
use crate::clock::ServerClock;

/// Tunables. Defaults interoperate with existing servers and clients.
#[derive(Debug, Clone)]
pub struct Config {
    /// Largest plaintext datagram this side sends (512 keeps old servers happy).
    pub max_send: usize,
    /// Largest datagram accepted (520 is what most clients send at most).
    pub max_recv: usize,
    /// Slice size for big (`00 08/09`) and sized (`00 0A`) transfers.
    pub chunk_size: usize,
    /// Reliable receive window (packets beyond it are dropped unacknowledged).
    pub recv_window: u32,
    /// Reliable packets in flight at once.
    pub send_window: usize,
    /// Transmissions of one reliable packet before giving up on the peer.
    pub max_retries: u32,
    /// Lower bound of the retransmission timeout. The timeout itself is the
    /// measured round trip plus four deviations; the floor only matters on
    /// fast, steady paths. See `docs/protocol/transport.md`, "Reliable
    /// delivery", for why 60 ms.
    pub rto_min_ms: u64,
    /// Upper bound of the retransmission timeout, and of the wait between two
    /// sends of one reliable packet however often it has been resent.
    pub rto_max_ms: u64,
    /// Disconnect after this long without receiving anything.
    pub timeout_ms: u64,
    /// Largest reassembled big packet.
    pub max_big: usize,
    /// Largest incoming sized transfer accepted.
    pub max_sized: usize,
    /// Refill sized-transfer chunks when fewer than this many reliables are
    /// unacknowledged.
    pub sized_threshold: usize,
    /// Chunks queued per refill.
    pub sized_batch: usize,
    /// Send time-sync requests at this interval (clients); `None` to never
    /// initiate.
    pub sync_interval_ms: Option<u64>,
    /// Disconnect if more than this many packets are queued for sending.
    pub max_queue: usize,
    /// Unreliable bytes sent per flush before lower-priority traffic waits and
    /// droppable packets are discarded; `None` for no limit. A crude bandwidth
    /// cap: at a 10 ms flush interval, 1300 bytes is about 1 Mbit/s.
    pub unreliable_budget: Option<usize>,
    /// A reliable packet sent with [`Priority::Urgent`] is sent a second time
    /// this long after the first, unless it was acknowledged by then, so that
    /// one lost datagram costs this long instead of a whole retransmission
    /// timeout. `None` to send it once, as any other. See
    /// `docs/protocol/transport.md`, "Urgent reliable packets".
    pub urgent_repeat_ms: Option<u64>,
}

impl Config {
    /// Defaults for the client end of a connection (initiates time sync).
    pub fn client() -> Self {
        Self {
            sync_interval_ms: Some(5_000),
            ..Self::server()
        }
    }

    /// Defaults for the server end of a connection.
    pub fn server() -> Self {
        Self {
            max_send: 512,
            max_recv: 520,
            chunk_size: 480,
            recv_window: 32,
            send_window: 24,
            max_retries: 15,
            rto_min_ms: 60,
            rto_max_ms: 2_000,
            timeout_ms: 30_000,
            max_big: 65_536,
            max_sized: 16 << 20,
            sized_threshold: 5,
            sized_batch: 25,
            sync_interval_ms: None,
            max_queue: 500,
            unreliable_budget: None,
            urgent_repeat_ms: Some(20),
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self::client()
    }
}

/// Larger transport limits, as a granted `max_datagram` sets them (spec page
/// `extension-packet`, "Core transport with `max_datagram`").
///
/// A connection starts with its [`Config`]'s limits, which interoperate with
/// every original peer. Two peers that negotiated larger ones switch with
/// [`Connection::accept_limits`] and [`Connection::use_limits`], in the order
/// the spec gives, so neither ever sends what the other would drop. Limits only
/// grow: a call never lowers anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Largest datagram on the wire, encryption included.
    pub max_datagram: usize,
    /// Largest slice of a big packet (`00 08/09`) or sized transfer (`00 0A`).
    pub chunk: usize,
    /// Reliable window: packets accepted ahead of the next expected one, and
    /// reliables kept unacknowledged at once.
    pub window: u32,
}

impl Limits {
    /// The reliable window a granted `max_datagram` sets.
    pub const GRANTED_WINDOW: u32 = 64;

    /// Bytes of each datagram left for the core, reliable and encryption
    /// headers around a slice: `max_datagram` − `chunk`.
    pub const HEADROOM: usize = 32;

    /// The limits of a granted `max_datagram` of `n` bytes (512–1400).
    pub fn granted(n: u16) -> Self {
        let max_datagram = usize::from(n);
        Self {
            max_datagram,
            chunk: max_datagram - Self::HEADROOM,
            window: Self::GRANTED_WINDOW,
        }
    }
}

/// Why a connection ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisconnectReason {
    /// [`Connection::disconnect`] was called.
    Local,
    /// The peer sent `00 07`.
    Remote,
    /// Nothing was received for [`Config::timeout_ms`].
    Timeout,
    /// A reliable packet was sent [`Config::max_retries`] times without an ack.
    ReliableRetries,
    /// More than [`Config::max_queue`] packets were waiting to be sent.
    QueueOverflow,
    /// The peer started a new connection from the same address.
    Reconnect,
    /// Connection setup failed.
    HandshakeFailed(&'static str),
}

/// Identifies an outgoing sized transfer.
pub type TransferId = u64;

/// Something that happened on a connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// Setup finished; the session cipher is active.
    Connected,
    /// A complete game packet (first byte non-zero) arrived, from any framing:
    /// plain, reliable, cluster, big data or a finished sized transfer.
    Packet(Vec<u8>),
    /// Progress of an incoming sized transfer.
    SizedProgress {
        /// Bytes received so far.
        received: usize,
        /// Total size announced by the sender.
        total: usize,
    },
    /// An incoming sized transfer was cancelled (by either side) or was invalid.
    SizedIncomingCancelled,
    /// Every chunk of an outgoing sized transfer was acknowledged.
    SizedSent(TransferId),
    /// An outgoing sized transfer was cancelled (by the peer or locally).
    SizedCancelled(TransferId),
    /// The connection is closed; no further events follow.
    Disconnected(DisconnectReason),
}

/// Counters.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stats {
    /// Datagrams sent.
    pub datagrams_sent: u64,
    /// Datagrams received.
    pub datagrams_received: u64,
    /// Bytes sent (after encryption).
    pub bytes_sent: u64,
    /// Bytes received (before decryption).
    pub bytes_received: u64,
    /// Reliable retransmissions.
    pub retransmits: u64,
    /// Urgent reliable packets sent a second time before their timeout
    /// ([`Config::urgent_repeat_ms`]); not counted in `retransmits`.
    pub urgent_repeats: u64,
    /// Duplicate reliable packets received.
    pub duplicates: u64,
    /// Datagrams dropped as malformed, out of window or undecryptable.
    pub dropped: u64,
    /// Outgoing droppable packets discarded because of the unreliable budget.
    pub dropped_outgoing: u64,
}

/// Priority of an unreliable packet within a flush.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Priority {
    /// Sent after everything else (e.g. bulk updates).
    Low,
    /// Normal traffic.
    #[default]
    Normal,
    /// Sent before normal traffic (e.g. weapons fire).
    High,
    /// Sent immediately in its own datagram, bypassing clustering and the
    /// budget (e.g. time-critical position updates). A reliable packet with
    /// this priority is instead sent a second time shortly after the first
    /// ([`Config::urgent_repeat_ms`]), for a weapon or kill that must not
    /// wait a whole timeout when one datagram is lost.
    Urgent,
}

/// Delivery options for [`Connection::send_with`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct SendFlags {
    /// Deliver reliably and in order. Droppable is ignored, and so is the
    /// priority, except that an [`Priority::Urgent`] reliable packet is sent
    /// a second time after [`Config::urgent_repeat_ms`].
    pub reliable: bool,
    /// Ordering of unreliable packets.
    pub priority: Priority,
    /// May be discarded when [`Config::unreliable_budget`] is exhausted
    /// instead of waiting for the next flush.
    pub droppable: bool,
}

impl SendFlags {
    /// Reliable delivery.
    pub const RELIABLE: Self = Self {
        reliable: true,
        priority: Priority::Normal,
        droppable: false,
    };
    /// Unreliable, normal priority.
    pub const UNRELIABLE: Self = Self {
        reliable: false,
        priority: Priority::Normal,
        droppable: false,
    };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tag {
    None,
    Sized {
        id: TransferId,
        last: bool,
    },
    Cipher,
    /// Sent with [`Priority::Urgent`]: repeated once after
    /// [`Config::urgent_repeat_ms`].
    Urgent,
}

#[derive(Debug)]
struct InFlight {
    seq: i32,
    datagram: Vec<u8>,
    sends: u32,
    last_sent: u64,
    tag: Tag,
    /// An urgent packet's second send is still to come.
    repeat_due: bool,
}

#[derive(Debug)]
struct SizedOut {
    id: TransferId,
    data: Vec<u8>,
    offset: usize,
}

#[derive(Debug)]
struct SizedIn {
    total: usize,
    data: Vec<u8>,
}

enum State {
    Handshaking(Box<dyn Handshake>),
    Connected,
    Closed,
}

/// Maximum nesting of clusters/reliables processed recursively.
const MAX_DEPTH: u32 = 4;

/// The first this-many time-sync requests go at most 1 s apart, so the
/// clock estimate has several samples within seconds of connecting.
const SYNC_FAST: u32 = 4;
/// The reliable header (`00 03` and a 4-byte sequence number) around each
/// reliable packet.
const RELIABLE_HEADER: usize = 6;

/// How long a client connection holds the next rung of a step down when the
/// rung it left closed something on the server and the driver did not take a
/// fresh local endpoint (see [`Connection::take_fresh_endpoint`]): time for
/// the server to let go of the closed connection before the next rung's
/// request reaches the same address. When the rung left closed nothing, the
/// next one waits only for the driver's chance to rebind.
pub const FRESH_ENDPOINT_GRACE_MS: u64 = 1000;

/// A step down waiting for the driver (see [`Connection::take_fresh_endpoint`]).
#[derive(Debug, Clone, Copy)]
struct EndpointBreak {
    since: u64,
    /// The rung left closed something, so the next one, if it goes on from the
    /// same endpoint, pauses for [`FRESH_ENDPOINT_GRACE_MS`] first.
    closed: bool,
    /// The driver has had its chance to rebind. A break taken on a timer is
    /// followed at once by the driver's send, so it has; one taken on a
    /// datagram still has a tick to come before that send.
    offered: bool,
}

/// Capacity of pooled buffers: a full datagram plus cipher overhead.
const BUF_CAPACITY: usize = 576;
/// Most buffers kept for reuse per connection.
pub(crate) const POOL_LIMIT: usize = 256;

/// Free buffers, reused so a busy connection does not allocate per packet.
#[derive(Debug, Default)]
pub(crate) struct Pool {
    free: Vec<Vec<u8>>,
    /// Buffers taken since the last [`Pool::refill_target`]: what one interval
    /// between top-ups actually asked for.
    taken: usize,
    /// Decaying maximum of recent `taken`, which is the top-up target.
    demand: usize,
}

impl Pool {
    fn take(&mut self) -> Vec<u8> {
        self.taken = self.taken.saturating_add(1);
        self.free
            .pop()
            .unwrap_or_else(|| Vec::with_capacity(BUF_CAPACITY))
    }

    fn copy_of(&mut self, data: &[u8]) -> Vec<u8> {
        let mut b = self.take();
        b.extend_from_slice(data);
        b
    }

    pub(crate) fn put(&mut self, b: Vec<u8>) {
        self.put_bounded(b, POOL_LIMIT);
    }

    /// Like [`Pool::put`] with a caller-chosen size limit (a server's shared
    /// pool grows with its connection count).
    pub(crate) fn put_bounded(&mut self, mut b: Vec<u8>, limit: usize) {
        if self.free.len() < limit && b.capacity() >= BUF_CAPACITY && b.capacity() <= 4096 {
            b.clear();
            self.free.push(b);
        }
    }

    /// How many buffers to top this pool up to, from the demand recent
    /// intervals placed on it: a connection the server is pushing a crowded
    /// arena's traffic into needs one buffer per queued packet, which is a
    /// fan-out's worth per tick, not a fixed handful.
    ///
    /// The target rises to a new peak at once and falls by an eighth each
    /// interval, so a burst is served without allocating and a connection that
    /// quietens down gives the buffers back. Call once per top-up: it consumes
    /// the count.
    pub(crate) fn refill_target(&mut self, floor: usize, cap: usize) -> usize {
        let last = std::mem::take(&mut self.taken);
        self.demand = last.max(self.demand - self.demand / 8);
        // A quarter of headroom, so an interval slightly busier than the last
        // does not have to allocate.
        self.demand
            .saturating_add(self.demand / 4)
            .clamp(floor, cap)
    }

    /// Moves buffers from `other` until this pool holds `target` (or `other`
    /// runs out).
    pub(crate) fn refill_from(&mut self, other: &mut Pool, target: usize) {
        while self.free.len() < target {
            let Some(b) = other.free.pop() else { break };
            self.free.push(b);
        }
    }
}

/// Encrypts and queues datagrams; borrows only the fields it needs so callers
/// can iterate other parts of the connection at the same time.
struct Emitter<'a> {
    cipher: &'a mut Option<Box<dyn Cipher>>,
    stats: &'a mut Stats,
    transmit: &'a mut VecDeque<Vec<u8>>,
    pool: &'a mut Pool,
}

impl Emitter<'_> {
    fn emit(&mut self, mut datagram: Vec<u8>) {
        if let Some(c) = self.cipher {
            c.encrypt(&mut datagram);
        }
        self.stats.datagrams_sent += 1;
        self.stats.bytes_sent += datagram.len() as u64;
        self.transmit.push_back(datagram);
    }
}

/// Packs items into cluster datagrams (unwrapping single items).
struct Packer {
    cur: Vec<u8>,
    count: usize,
    max: usize,
}

impl Packer {
    fn add(&mut self, item: &[u8], em: &mut Emitter<'_>) {
        if item.len() > 255 {
            let b = em.pool.copy_of(item);
            em.emit(b);
            return;
        }
        if self.count > 0 && self.cur.len() + 1 + item.len() > self.max {
            self.finish(em);
        }
        if self.count == 0 {
            self.cur.clear();
            self.cur.extend_from_slice(&[0, 0x0E]);
        }
        self.cur.push(item.len() as u8);
        self.cur.extend_from_slice(item);
        self.count += 1;
    }

    fn finish(&mut self, em: &mut Emitter<'_>) {
        match self.count {
            0 => return,
            1 => {
                // A lone item goes out bare: drop the `00 0E len` prefix.
                self.cur.drain(..3);
            }
            _ => {}
        }
        let next = em.pool.take();
        em.emit(std::mem::replace(&mut self.cur, next));
        self.count = 0;
    }
}

/// Server time in ticks (1/100 s), 31 bits as the protocol uses.
pub fn ticks(now_ms: u64) -> u32 {
    ((now_ms / 10) as u32) & 0x7FFF_FFFF
}

/// One end of a SubSpace transport connection.
pub struct Connection {
    cfg: Config,
    state: State,
    cipher: Option<Box<dyn Cipher>>,
    connect_protocol: Option<u16>,
    accept_request: Vec<u8>,
    accept_replies: Vec<Vec<u8>>,
    last_recv: u64,
    session_started: bool,
    /// A step down is waiting for the driver to take a fresh endpoint; the
    /// handshake is not polled meanwhile.
    endpoint_break: Option<EndpointBreak>,
    /// The rung left closed a connection on the server and the next one is (or
    /// will be) on the same endpoint: the first plain `00 07` before the next
    /// rung is answered is that connection's goodbye, not a refusal. Some
    /// servers send one when they finish with a connection the client closed.
    goodbye_once: bool,
    // Reliable send.
    next_seq: i32,
    pending: VecDeque<(Vec<u8>, Tag)>,
    in_flight: VecDeque<InFlight>,
    rtt_avg: u64,
    rtt_dev: u64,
    // Reliable receive: slot `seq % recv_window` holds a payload waiting for
    // its turn.
    expected: i32,
    recv_ring: Vec<Option<Vec<u8>>>,
    acks: Vec<i32>,
    pool: Pool,
    // Unreliable send.
    /// Unreliable queues by priority: high, normal, low. Entries carry the
    /// droppable flag.
    unreliable: [VecDeque<(Vec<u8>, bool)>; 3],
    // Big data receive.
    big: Vec<u8>,
    big_overflow: bool,
    // Sized transfers.
    sized_out: VecDeque<SizedOut>,
    sized_in: Option<SizedIn>,
    sized_ignore_total: Option<u32>,
    next_transfer: TransferId,
    // Time sync.
    next_sync: Option<u64>,
    syncs_sent: u32,
    /// Recent requests: (echoed tick, local ms sent), to time the answers.
    sync_sent: [(u32, u64); 4],
    clock: ServerClock,
    sync_rtt: Option<u32>,
    peer_counts: Option<(u32, u32)>,
    // Output.
    transmit: VecDeque<Vec<u8>>,
    events: VecDeque<Event>,
    cipher_out: Vec<(Vec<u8>, bool)>,
    stats: Stats,
}

impl core::fmt::Debug for Connection {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Connection")
            .field(
                "state",
                &match self.state {
                    State::Handshaking(_) => "handshaking",
                    State::Connected => "connected",
                    State::Closed => "closed",
                },
            )
            .field("cipher", &self.cipher.as_ref().map(|c| c.name()))
            .field("stats", &self.stats)
            .finish_non_exhaustive()
    }
}

impl Connection {
    fn new(cfg: Config, state: State, now: u64) -> Self {
        let window = cfg.recv_window.max(1) as usize;
        Self {
            recv_ring: (0..window).map(|_| None).collect(),
            pool: Pool::default(),
            cfg,
            state,
            cipher: None,
            connect_protocol: None,
            accept_request: Vec::new(),
            accept_replies: Vec::new(),
            last_recv: now,
            session_started: false,
            endpoint_break: None,
            goodbye_once: false,
            next_seq: 0,
            pending: VecDeque::new(),
            in_flight: VecDeque::new(),
            rtt_avg: 200,
            rtt_dev: 100,
            expected: 0,
            acks: Vec::new(),
            unreliable: Default::default(),
            big: Vec::new(),
            big_overflow: false,
            sized_out: VecDeque::new(),
            sized_in: None,
            sized_ignore_total: None,
            next_transfer: 1,
            next_sync: None,
            syncs_sent: 0,
            sync_sent: [(u32::MAX, 0); 4],
            clock: ServerClock::default(),
            sync_rtt: None,
            peer_counts: None,
            transmit: VecDeque::new(),
            events: VecDeque::new(),
            cipher_out: Vec::new(),
            stats: Stats::default(),
        }
    }

    /// Starts a client connection; the handshake emits the first datagram on the
    /// first [`Connection::tick`].
    pub fn client(cfg: Config, handshake: Box<dyn Handshake>, now: u64) -> Self {
        let mut c = Self::new(cfg, State::Handshaking(handshake), now);
        c.tick(now);
        c
    }

    /// Creates the server end of a connection from an [`Accept`] result.
    pub fn server(cfg: Config, accept: Accept, now: u64) -> Self {
        let mut c = Self::new(cfg, State::Closed, now);
        match accept {
            Accept::Established(cipher) => c.establish(cipher, now),
            Accept::Pending(h) => c.state = State::Handshaking(h),
        }
        c
    }

    fn establish(&mut self, cipher: Box<dyn Cipher>, now: u64) {
        self.cipher = Some(cipher);
        self.state = State::Connected;
        self.events.push_back(Event::Connected);
        if self.cfg.sync_interval_ms.is_some() {
            self.next_sync = Some(now);
        }
    }

    /// Whether setup has finished and the connection is open.
    pub fn is_connected(&self) -> bool {
        matches!(self.state, State::Connected)
    }

    /// Whether the connection has closed. Drain [`Connection::poll_transmit`]
    /// once more to send the final `00 07`.
    pub fn is_closed(&self) -> bool {
        matches!(self.state, State::Closed)
    }

    /// Whether a client connection's handshake has stepped down to its next
    /// mechanism and wants that one to start from a fresh local endpoint: true
    /// once per step down. A driver that can should send what
    /// [`Connection::poll_transmit`] holds from the old endpoint first (the
    /// abandoned rung's closing datagrams), then rebind its socket to a new
    /// local port before the next [`Connection::tick`], and drop the old one.
    ///
    /// The server then meets the next rung as a client it has never seen, so
    /// nothing it kept from the last one is in the way. A driver that never
    /// asks is served too: the next rung starts on the same endpoint, after
    /// [`FRESH_ENDPOINT_GRACE_MS`] if the last rung closed a connection on the
    /// server, and without waiting if it did not. See [`crate::Handshake`],
    /// "Stepping between mechanisms".
    pub fn take_fresh_endpoint(&mut self) -> bool {
        let taken = self.endpoint_break.take().is_some();
        if taken {
            // Nothing for the old connection can reach a new endpoint.
            self.goodbye_once = false;
        }
        taken
    }

    /// Whether any reliable or game data has been received yet (servers treat a
    /// repeated connection request differently before and after this).
    pub fn session_started(&self) -> bool {
        self.session_started
    }

    /// Name of the active cipher, if connected.
    pub fn cipher_name(&self) -> Option<&'static str> {
        self.cipher.as_ref().map(|c| c.name())
    }

    /// Encryption family of the active cipher, if connected. Servers use it to
    /// tell SubSpace (VIE) clients from Continuum clients.
    pub fn cipher_kind(&self) -> Option<CipherKind> {
        self.cipher.as_ref().map(|c| c.kind())
    }

    /// The peer's authenticated long-term key, if the cipher has one (an
    /// OpenSec server key, for pinning on the client).
    pub fn peer_key(&self) -> Option<[u8; 32]> {
        self.cipher.as_ref().and_then(|c| c.peer_key())
    }

    /// The protocol word from the client's `00 01` request (0x0001 SubSpace,
    /// 0x0011 Continuum), on server-side connections created by [`crate::Server`].
    pub fn connect_protocol(&self) -> Option<u16> {
        self.connect_protocol
    }

    pub(crate) fn set_connect_protocol(&mut self, p: Option<u16>) {
        self.connect_protocol = p;
    }

    /// Returns a buffer obtained from [`Connection::poll_transmit`] or an
    /// [`Event::Packet`] so it can be reused. Optional, but recycling every
    /// buffer keeps a busy connection free of per-packet allocations.
    pub fn recycle(&mut self, buf: Vec<u8>) {
        self.pool.put(buf);
    }

    pub(crate) fn pool_mut(&mut self) -> &mut Pool {
        &mut self.pool
    }

    fn emitter(&mut self) -> Emitter<'_> {
        Emitter {
            cipher: &mut self.cipher,
            stats: &mut self.stats,
            transmit: &mut self.transmit,
            pool: &mut self.pool,
        }
    }

    /// Counters.
    pub fn stats(&self) -> Stats {
        self.stats
    }

    /// Reliable packets not yet acknowledged: waiting for the send window plus
    /// sent and unacknowledged. A growing value means the peer cannot keep up;
    /// servers can use it for back-pressure or metrics.
    pub fn queued_reliable(&self) -> usize {
        self.pending.len() + self.in_flight.len()
    }

    /// The limits this connection accepts from the peer and sends with now.
    pub fn limits(&self) -> (Limits, Limits) {
        let accept = Limits {
            max_datagram: self.cfg.max_recv,
            chunk: self.cfg.chunk_size,
            window: self.cfg.recv_window,
        };
        let send = Limits {
            max_datagram: self.cfg.max_send,
            chunk: self.cfg.chunk_size,
            window: self.cfg.send_window as u32,
        };
        (accept, send)
    }

    /// Starts accepting datagrams of up to `limits.max_datagram` bytes and
    /// reliables up to `limits.window` ahead. Reliables already buffered out of
    /// order are kept. Accepting more than the peer sends is harmless, so a
    /// client calls this when it offers `max_datagram` (sends `CAPS`), before it
    /// knows what is granted. Never lowers a limit.
    pub fn accept_limits(&mut self, limits: Limits) {
        self.cfg.max_recv = self.cfg.max_recv.max(limits.max_datagram);
        let old = self.recv_ring.len();
        let new = (limits.window.max(1) as usize).max(old);
        self.cfg.recv_window = self.cfg.recv_window.max(new as u32);
        if new == old {
            return;
        }
        // Slot `i` held the sequence number in `expected..expected + old` that
        // is `i` modulo `old`; move it to its slot modulo `new`.
        let mut ring: Vec<Option<Vec<u8>>> = (0..new).map(|_| None).collect();
        let base = self.expected.rem_euclid(old as i32) as usize;
        for (i, slot) in self.recv_ring.drain(..).enumerate() {
            if let Some(p) = slot {
                let ahead = (i + old - base) % old;
                let seq = self.expected.wrapping_add(ahead as i32);
                ring[seq.rem_euclid(new as i32) as usize] = Some(p);
            }
        }
        self.recv_ring = ring;
    }

    /// Starts sending with `limits`: datagrams of up to `limits.max_datagram`
    /// bytes, transfer slices of `limits.chunk`, and up to `limits.window`
    /// reliables in flight. Also accepts them ([`Connection::accept_limits`]).
    /// Call it only once the peer accepts them: a server when it sends the
    /// `CAPS_ACK` granting them, a client when it receives that `CAPS_ACK`.
    /// Never lowers a limit; packets already queued keep their slicing.
    pub fn use_limits(&mut self, limits: Limits) {
        self.accept_limits(limits);
        self.cfg.max_send = self.cfg.max_send.max(limits.max_datagram);
        self.cfg.chunk_size = self.cfg.chunk_size.max(limits.chunk);
        let window = limits.window as usize;
        if window > self.cfg.send_window {
            // Keep sized transfers filling the larger window: scale the refill
            // threshold and batch with it.
            let scale = |v: usize| v * window / self.cfg.send_window.max(1);
            self.cfg.sized_threshold = scale(self.cfg.sized_threshold);
            self.cfg.sized_batch = scale(self.cfg.sized_batch);
            self.cfg.send_window = window;
        }
    }

    /// Smoothed round-trip time from reliable acknowledgements (ms).
    pub fn rtt_ms(&self) -> u64 {
        self.rtt_avg
    }

    /// The current retransmission timeout (ms): the smoothed round trip plus
    /// four deviations, within [`Config::rto_min_ms`] and
    /// [`Config::rto_max_ms`]. A reliable packet unacknowledged this long after
    /// its first send is sent again.
    pub fn rto_ms(&self) -> u64 {
        self.rto()
    }

    /// Round-trip time of the last accepted time sync (ticks), if any.
    pub fn sync_rtt_ticks(&self) -> Option<u32> {
        self.sync_rtt
    }

    /// The peer's server time estimate for local time `now` (ticks, 31 bits):
    /// local time plus the offset learned from time sync, kept in
    /// milliseconds, so ticks start where the server's do. Small corrections
    /// are slewed in (the clock runs 2% fast or slow until it catches up),
    /// so consecutive reads never skip or repeat a tick; before the first
    /// sync this is `ticks(now)`. See `docs/protocol/transport.md`.
    pub fn server_ticks(&self, now: u64) -> u32 {
        self.clock.ticks(now)
    }

    /// The estimated server clock minus the local clock, in ms, at `now`:
    /// what [`Connection::server_ticks`] adds to local time.
    pub fn clock_offset_ms(&self, now: u64) -> i64 {
        self.clock.offset(now)
    }

    /// The (sent, received) datagram counts the peer reported in its last
    /// time-sync request, for packet-loss statistics.
    pub fn peer_counts(&self) -> Option<(u32, u32)> {
        self.peer_counts
    }

    /// Next queued event.
    pub fn poll_event(&mut self) -> Option<Event> {
        self.events.pop_front()
    }

    /// Next datagram to send (encrypted, ready for the wire).
    pub fn poll_transmit(&mut self) -> Option<Vec<u8>> {
        self.transmit.pop_front()
    }

    /// Largest plaintext datagram, leaving room for the cipher's overhead.
    fn max_plain(&self) -> usize {
        let overhead = self.cipher.as_ref().map_or(0, |c| c.overhead());
        self.cfg.max_send.saturating_sub(overhead)
    }

    /// The connection request this server-side connection was created from and
    /// the raw replies sent to it, so a duplicate request can be answered
    /// identically instead of replacing the connection.
    pub(crate) fn set_accept_record(&mut self, request: &[u8], replies: &[Vec<u8>]) {
        self.accept_request.clear();
        self.accept_request.extend_from_slice(request);
        self.accept_replies = replies.to_vec();
    }

    pub(crate) fn accept_record(&self) -> (&[u8], &[Vec<u8>]) {
        (&self.accept_request, &self.accept_replies)
    }

    fn rto(&self) -> u64 {
        (self.rtt_avg + 4 * self.rtt_dev).clamp(self.cfg.rto_min_ms, self.cfg.rto_max_ms)
    }

    /// Queues a game packet (or core packet) for sending. Packets too large for
    /// one datagram are always sent reliably, split into big-data chunks.
    pub fn send(&mut self, packet: &[u8], reliable: bool) {
        let flags = if reliable {
            SendFlags::RELIABLE
        } else {
            SendFlags::UNRELIABLE
        };
        self.send_with(packet, flags);
    }

    /// Queues a packet with explicit delivery options (priority, droppable,
    /// urgent). Packets too large for one datagram are always sent reliably.
    pub fn send_with(&mut self, packet: &[u8], flags: SendFlags) {
        if packet.is_empty() || self.is_closed() {
            return;
        }
        if packet.len() + 6 > self.max_plain() {
            self.send_big(packet);
        } else if flags.reliable {
            let b = self.pool.copy_of(packet);
            let tag = if flags.priority == Priority::Urgent {
                Tag::Urgent
            } else {
                Tag::None
            };
            self.pending.push_back((b, tag));
        } else if flags.priority == Priority::Urgent && self.is_connected() {
            let b = self.pool.copy_of(packet);
            self.emit(b);
        } else {
            let q = match flags.priority {
                Priority::High | Priority::Urgent => 0,
                Priority::Normal => 1,
                Priority::Low => 2,
            };
            let b = self.pool.copy_of(packet);
            self.unreliable[q].push_back((b, flags.droppable));
        }
    }

    fn unreliable_len(&self) -> usize {
        self.unreliable.iter().map(VecDeque::len).sum()
    }

    /// Slice size for big (`header` 2) and sized (`header` 6) transfers: the
    /// configured chunk, cut down if the slice with its own header, the
    /// reliable header and the cipher's overhead would not fit in `max_send`.
    fn slice_size(&self, header: usize) -> usize {
        let fits = self.max_plain().saturating_sub(RELIABLE_HEADER + header);
        self.cfg.chunk_size.min(fits).max(1)
    }

    fn send_big(&mut self, packet: &[u8]) {
        let n = self.slice_size(2);
        let chunks: Vec<&[u8]> = packet.chunks(n).collect();
        let last = chunks.len() - 1;
        for (i, c) in chunks.into_iter().enumerate() {
            let mut d = Vec::with_capacity(c.len() + 2);
            d.extend_from_slice(&[0, if i == last { 0x09 } else { 0x08 }]);
            d.extend_from_slice(c);
            self.pending.push_back((d, Tag::None));
        }
    }

    /// Queues a sized transfer (`00 0A` stream, e.g. a map or file download).
    /// Chunks are paced so other traffic keeps flowing. Completion is reported
    /// with [`Event::SizedSent`].
    pub fn send_sized(&mut self, data: Vec<u8>) -> TransferId {
        let id = self.next_transfer;
        self.next_transfer += 1;
        self.sized_out.push_back(SizedOut {
            id,
            data,
            offset: 0,
        });
        id
    }

    /// Stops an outgoing sized transfer (chunks already queued still go out).
    pub fn cancel_outgoing_sized(&mut self, id: TransferId) {
        if let Some(i) = self.sized_out.iter().position(|s| s.id == id) {
            self.sized_out.remove(i);
            self.events.push_back(Event::SizedCancelled(id));
        }
    }

    /// Asks the peer to stop the sized transfer it is sending us (`00 0B`).
    pub fn cancel_incoming_sized(&mut self) {
        if let Some(s) = self.sized_in.take() {
            self.sized_ignore_total = Some(s.total as u32);
            self.events.push_back(Event::SizedIncomingCancelled);
        }
        self.pending.push_back((vec![0, 0x0B], Tag::None));
    }

    /// Closes the connection, sending `00 07`.
    pub fn disconnect(&mut self) {
        self.close(DisconnectReason::Local, true);
    }

    fn close(&mut self, reason: DisconnectReason, notify_peer: bool) {
        if self.is_closed() {
            return;
        }
        let was_connected = self.is_connected();
        self.state = State::Closed;
        self.pending.clear();
        self.in_flight.clear();
        self.unreliable.iter_mut().for_each(VecDeque::clear);
        self.sized_out.clear();
        self.transmit.clear();
        if notify_peer && was_connected {
            self.emit(vec![0, 7]);
        }
        self.events.push_back(Event::Disconnected(reason));
    }

    pub(crate) fn note_recv(&mut self, now: u64, len: usize) {
        self.stats.datagrams_received += 1;
        self.stats.bytes_received += len as u64;
        self.last_recv = now;
    }

    pub(crate) fn close_with(&mut self, reason: DisconnectReason) {
        self.close(reason, true);
    }

    /// Closes without telling the peer: for a connection being replaced by a
    /// new one from the same peer, which would read a `00 07` as a refusal of
    /// the new one.
    pub(crate) fn close_quietly(&mut self, reason: DisconnectReason) {
        self.close(reason, false);
    }

    fn emit(&mut self, datagram: Vec<u8>) {
        self.emitter().emit(datagram);
    }

    fn emit_raw(&mut self, datagram: Vec<u8>) {
        self.stats.datagrams_sent += 1;
        self.stats.bytes_sent += datagram.len() as u64;
        self.transmit.push_back(datagram);
    }

    /// Handles one received datagram (as read from the socket).
    pub fn handle_datagram(&mut self, now: u64, data: &[u8]) {
        let overhead = self.cipher.as_ref().map_or(0, |c| c.overhead());
        if data.is_empty() || data.len() > self.cfg.max_recv + overhead {
            self.stats.dropped += 1;
            return;
        }
        self.note_recv(now, data.len());
        match &mut self.state {
            State::Closed => {}
            State::Handshaking(h) => {
                // The last rung's connection closing, on a server that says so:
                // not a refusal of this one, which has not been answered yet.
                if self.goodbye_once && data == [0, 7] && !h.answered() {
                    self.goodbye_once = false;
                    return;
                }
                let mut out = Vec::new();
                let step = h.on_datagram(now, data, &mut out);
                if h.take_fresh_endpoint() {
                    self.endpoint_break = Some(EndpointBreak {
                        since: now,
                        closed: !out.is_empty(),
                        offered: false,
                    });
                    self.goodbye_once = !out.is_empty();
                }
                out.into_iter().for_each(|d| self.emit_raw(d));
                self.apply_step(step, now);
            }
            State::Connected => {
                // A stray (raw, unencrypted) connection response after setup.
                if data.len() >= 6 && data[0] == 0 && data[1] == 2 {
                    return;
                }
                let mut buf = self.pool.copy_of(data);
                if let Some(c) = &mut self.cipher
                    && !c.decrypt(&mut buf)
                {
                    self.stats.dropped += 1;
                    self.pool.put(buf);
                    return;
                }
                self.process(now, &buf, 0, false);
                self.pool.put(buf);
                self.drain_cipher_out();
            }
        }
    }

    fn apply_step(&mut self, step: Step, now: u64) {
        match step {
            Step::Pending => {}
            Step::Established(c) => self.establish(c, now),
            // Nothing below this handshake to step down to.
            Step::Failed(why) | Step::StepDown(why) => {
                self.close(DisconnectReason::HandshakeFailed(why), false)
            }
        }
    }

    fn drain_cipher_out(&mut self) {
        if self.cipher_out.is_empty() {
            return;
        }
        for (p, reliable) in std::mem::take(&mut self.cipher_out) {
            if reliable {
                self.pending.push_back((p, Tag::Cipher));
            } else {
                self.unreliable[1].push_back((p, false));
            }
        }
    }

    fn deliver(&mut self, packet: &[u8]) {
        if !packet.is_empty() {
            self.session_started = true;
            let b = self.pool.copy_of(packet);
            self.events.push_back(Event::Packet(b));
        }
    }

    fn process(&mut self, now: u64, p: &[u8], depth: u32, in_reliable: bool) {
        if !self.is_connected() {
            return;
        }
        let Some(&first) = p.first() else { return };
        if first != 0 {
            self.deliver(p);
            return;
        }
        if p.len() < 2 {
            self.stats.dropped += 1;
            return;
        }
        let u32_at = |i: usize| {
            p.get(i..i + 4)
                .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        };
        match p[1] {
            0x03 if p.len() >= 7 && !in_reliable => {
                let seq = u32_at(2).unwrap_or(0) as i32;
                self.on_reliable(now, seq, &p[6..], depth);
            }
            0x04 if p.len() == 6 => {
                let seq = u32_at(2).unwrap_or(0) as i32;
                self.on_ack(now, seq);
            }
            0x05 if p.len() >= 6 => {
                let echo = u32_at(2).unwrap_or(0);
                if p.len() >= 14 {
                    self.peer_counts = Some((u32_at(6).unwrap_or(0), u32_at(10).unwrap_or(0)));
                }
                let mut r = self.pool.take();
                r.extend_from_slice(&[0, 6]);
                r.extend_from_slice(&echo.to_le_bytes());
                r.extend_from_slice(&ticks(now).to_le_bytes());
                self.emit(r);
            }
            0x06 if p.len() >= 10 => {
                let echo = u32_at(2).unwrap_or(0);
                let server = u32_at(6).unwrap_or(0);
                self.on_sync_response(now, echo, server);
            }
            0x07 if p.len() == 2 => self.close(DisconnectReason::Remote, false),
            0x08 | 0x09 if p.len() >= 3 => self.on_big(&p[2..], p[1] == 0x09),
            0x0A if p.len() >= 7 => {
                let total = u32_at(2).unwrap_or(0);
                self.on_sized(total, &p[6..]);
            }
            0x0B if p.len() == 2 => self.on_sized_cancel_request(),
            0x0C if p.len() == 2 => self.on_sized_cancel_ack(),
            0x0E if p.len() >= 4 && depth < MAX_DEPTH => {
                let mut rest = &p[2..];
                while let Some((&n, tail)) = rest.split_first() {
                    let n = usize::from(n);
                    if n == 0 || tail.len() < n {
                        if n != 0 {
                            self.stats.dropped += 1;
                        }
                        break;
                    }
                    let (item, next) = tail.split_at(n);
                    self.process(now, item, depth + 1, in_reliable);
                    rest = next;
                }
            }
            sub if sub >= 0x10 => {
                if let Some(c) = &mut self.cipher {
                    let mut ctx = CipherContext {
                        out: &mut self.cipher_out,
                    };
                    c.handle_core(now, p, &mut ctx);
                }
            }
            _ => self.stats.dropped += 1,
        }
    }

    fn on_reliable(&mut self, now: u64, seq: i32, payload: &[u8], depth: u32) {
        if seq < 0 || seq.wrapping_sub(self.expected) >= self.cfg.recv_window as i32 {
            self.stats.dropped += 1;
            return;
        }
        self.session_started = true;
        self.acks.push(seq);
        let n = self.recv_ring.len();
        let slot = seq as usize % n;
        if seq < self.expected || self.recv_ring[slot].is_some() {
            self.stats.duplicates += 1;
            return;
        }
        let b = self.pool.copy_of(payload);
        self.recv_ring[slot] = Some(b);
        loop {
            let slot = self.expected as usize % n;
            let Some(p) = self.recv_ring[slot].take() else {
                break;
            };
            self.expected = self.expected.wrapping_add(1);
            self.process(now, &p, depth + 1, true);
            self.pool.put(p);
            if self.is_closed() {
                return;
            }
        }
    }

    fn on_ack(&mut self, now: u64, seq: i32) {
        let Some(i) = self.in_flight.iter().position(|r| r.seq == seq) else {
            return;
        };
        let r = self.in_flight.remove(i).expect("index from position");
        self.pool.put(r.datagram);
        // Karn: a resent packet gives no sample. An urgent repeat is timed
        // from the first send: if the ack was for the repeat, the sample is
        // at most `urgent_repeat_ms` long, and too long is the safe side.
        if r.sends == 1 {
            let sample = now.saturating_sub(r.last_sent);
            let diff = self.rtt_avg.abs_diff(sample);
            self.rtt_dev = (3 * self.rtt_dev + diff) / 4;
            self.rtt_avg = (7 * self.rtt_avg + sample) / 8;
        }
        if let Tag::Sized { id, last: true } = r.tag {
            self.events.push_back(Event::SizedSent(id));
        }
    }

    fn on_sync_response(&mut self, now: u64, echo: u32, server: u32) {
        // When the request went: exactly, if it is one of the last few;
        // otherwise the start of the tick it echoes, which only widens the
        // sample's bounds.
        let sent = match self.sync_sent.iter().find(|s| s.0 == echo) {
            Some(&(_, at)) => at,
            None => {
                let back = ticks(now).wrapping_sub(echo) & 0x7FFF_FFFF;
                (now - now % 10).saturating_sub(back as u64 * 10)
            }
        };
        let rtt = now.saturating_sub(sent);
        if rtt > 300_000 {
            return;
        }
        self.clock.add(sent, now, server);
        self.sync_rtt = Some(((rtt + 5) / 10) as u32);
    }

    fn on_big(&mut self, slice: &[u8], last: bool) {
        if !self.big_overflow {
            if self.big.len() + slice.len() > self.cfg.max_big {
                self.big_overflow = true;
                self.big = Vec::new();
            } else {
                self.big.extend_from_slice(slice);
            }
        }
        if last {
            let whole = std::mem::take(&mut self.big);
            let overflowed = std::mem::replace(&mut self.big_overflow, false);
            if overflowed || whole.first().is_none_or(|&b| b == 0) {
                self.stats.dropped += 1;
            } else {
                self.deliver(&whole);
            }
        }
    }

    fn on_sized(&mut self, total: u32, slice: &[u8]) {
        if self.sized_in.is_none() {
            if self.sized_ignore_total == Some(total) {
                return;
            }
            self.sized_ignore_total = None;
            if total as usize > self.cfg.max_sized || slice.first().is_none_or(|&b| b == 0) {
                self.events.push_back(Event::SizedIncomingCancelled);
                self.pending.push_back((vec![0, 0x0B], Tag::None));
                self.sized_ignore_total = Some(total);
                return;
            }
            self.sized_in = Some(SizedIn {
                total: total as usize,
                data: Vec::new(),
            });
        }
        let s = self.sized_in.as_mut().expect("set above");
        if s.total != total as usize || s.data.len() + slice.len() > s.total {
            self.sized_in = None;
            self.events.push_back(Event::SizedIncomingCancelled);
            return;
        }
        s.data.extend_from_slice(slice);
        let (received, total) = (s.data.len(), s.total);
        self.events
            .push_back(Event::SizedProgress { received, total });
        if received >= total {
            let s = self.sized_in.take().expect("present");
            self.deliver(&s.data);
        }
    }

    fn on_sized_cancel_request(&mut self) {
        if let Some(s) = self.sized_out.pop_front() {
            self.events.push_back(Event::SizedCancelled(s.id));
        }
        if self.sized_in.take().is_some() {
            self.events.push_back(Event::SizedIncomingCancelled);
        }
        self.pending.push_back((vec![0, 0x0C], Tag::None));
    }

    fn on_sized_cancel_ack(&mut self) {
        self.sized_ignore_total = None;
        if self.sized_in.take().is_some() {
            self.events.push_back(Event::SizedIncomingCancelled);
        }
    }

    /// Runs timers (handshake resends, retransmissions, time sync, timeouts) and
    /// packs queued packets into datagrams. Call it regularly (every ~10 ms) and
    /// after queueing packets you want sent promptly.
    pub fn tick(&mut self, now: u64) {
        match &mut self.state {
            State::Closed => return,
            State::Handshaking(h) => {
                if let Some(b) = &mut self.endpoint_break {
                    if !b.offered {
                        b.offered = true;
                        return;
                    }
                    if b.closed && now.saturating_sub(b.since) < FRESH_ENDPOINT_GRACE_MS {
                        return;
                    }
                    // The driver did not rebind: go on from this endpoint.
                    self.endpoint_break = None;
                }
                let mut out = Vec::new();
                let step = h.poll(now, &mut out);
                if h.take_fresh_endpoint() {
                    self.endpoint_break = Some(EndpointBreak {
                        since: now,
                        closed: !out.is_empty(),
                        offered: true,
                    });
                    self.goodbye_once = !out.is_empty();
                }
                out.into_iter().for_each(|d| self.emit_raw(d));
                self.apply_step(step, now);
                if !self.is_connected() {
                    return;
                }
            }
            State::Connected => {}
        }
        if now.saturating_sub(self.last_recv) >= self.cfg.timeout_ms {
            self.close(DisconnectReason::Timeout, true);
            return;
        }
        if let Some(c) = &mut self.cipher {
            let mut ctx = CipherContext {
                out: &mut self.cipher_out,
            };
            c.poll(now, &mut ctx);
        }
        self.drain_cipher_out();
        if let (Some(at), Some(interval)) = (self.next_sync, self.cfg.sync_interval_ms)
            && now >= at
        {
            let mut p = self.pool.take();
            p.extend_from_slice(&[0, 5]);
            p.extend_from_slice(&ticks(now).to_le_bytes());
            p.extend_from_slice(&(self.stats.datagrams_sent as u32 + 1).to_le_bytes());
            p.extend_from_slice(&(self.stats.datagrams_received as u32).to_le_bytes());
            self.unreliable[0].push_back((p, false));
            let slot = self.syncs_sent as usize % self.sync_sent.len();
            self.sync_sent[slot] = (ticks(now), now);
            self.syncs_sent = self.syncs_sent.saturating_add(1);
            // The first few go 1 s apart, so the clock settles quickly.
            let interval = if self.syncs_sent < SYNC_FAST {
                interval.min(1_000)
            } else {
                interval
            };
            self.next_sync = Some(now + interval);
        }
        self.refill_sized();
        if self.pending.len() + self.in_flight.len() + self.unreliable_len() > self.cfg.max_queue {
            self.close(DisconnectReason::QueueOverflow, true);
            return;
        }
        self.flush(now);
    }

    fn refill_sized(&mut self) {
        let unacked = self.pending.len() + self.in_flight.len();
        if unacked >= self.cfg.sized_threshold {
            return;
        }
        if self.sized_out.is_empty() {
            return;
        }
        let n = self.slice_size(6);
        let Some(s) = self.sized_out.front_mut() else {
            return;
        };
        let total = s.data.len() as u32;
        let mut queued = Vec::new();
        for _ in 0..self.cfg.sized_batch {
            if s.offset >= s.data.len() {
                break;
            }
            let end = (s.offset + n).min(s.data.len());
            let mut p = Vec::with_capacity(6 + end - s.offset);
            p.extend_from_slice(&[0, 0x0A]);
            p.extend_from_slice(&total.to_le_bytes());
            p.extend_from_slice(&s.data[s.offset..end]);
            s.offset = end;
            queued.push((
                p,
                Tag::Sized {
                    id: s.id,
                    last: end == s.data.len(),
                },
            ));
        }
        let done = s.offset >= s.data.len();
        let id = s.id;
        self.pending.extend(queued);
        if done {
            self.sized_out.pop_front();
            if total == 0 {
                self.events.push_back(Event::SizedSent(id));
            }
        }
    }

    /// Packs acks, due reliables and unreliable packets into datagrams now.
    pub fn flush(&mut self, now: u64) {
        if !self.is_connected() {
            return;
        }
        // Admit pending reliables into the window.
        while self.in_flight.len() < self.cfg.send_window {
            let Some((payload, tag)) = self.pending.pop_front() else {
                break;
            };
            let mut d = self.pool.take();
            d.extend_from_slice(&[0, 3]);
            d.extend_from_slice(&self.next_seq.to_le_bytes());
            d.extend_from_slice(&payload);
            self.pool.put(payload);
            self.in_flight.push_back(InFlight {
                seq: self.next_seq,
                datagram: d,
                sends: 0,
                last_sent: 0,
                repeat_due: tag == Tag::Urgent && self.cfg.urgent_repeat_ms.is_some(),
                tag,
            });
            self.next_seq = self.next_seq.wrapping_add(1);
        }

        // Give up on the peer if a due reliable has used all its retries.
        let rto = self.rto();
        let cap = self.cfg.rto_max_ms;
        let due = |r: &InFlight| {
            r.sends == 0 || now.saturating_sub(r.last_sent) >= resend_after(rto, cap, r.sends)
        };
        if self
            .in_flight
            .iter()
            .any(|r| due(r) && r.sends >= self.cfg.max_retries)
        {
            self.close(DisconnectReason::ReliableRetries, true);
            return;
        }

        let mut packer = Packer {
            cur: self.pool.take(),
            count: 0,
            max: self.max_plain(),
        };
        let mut em = Emitter {
            cipher: &mut self.cipher,
            stats: &mut self.stats,
            transmit: &mut self.transmit,
            pool: &mut self.pool,
        };
        for &seq in &self.acks {
            let mut a = [0u8; 6];
            a[1] = 4;
            a[2..].copy_from_slice(&seq.to_le_bytes());
            packer.add(&a, &mut em);
        }
        self.acks.clear();
        let repeat_ms = self.cfg.urgent_repeat_ms.unwrap_or(u64::MAX);
        for r in &mut self.in_flight {
            if !due(r) {
                // an urgent packet's second send: once, and it leaves the
                // timeout counting from the first
                if r.repeat_due && now.saturating_sub(r.last_sent) >= repeat_ms {
                    r.repeat_due = false;
                    em.stats.urgent_repeats += 1;
                    packer.add(&r.datagram, &mut em);
                }
                continue;
            }
            if r.sends > 0 {
                em.stats.retransmits += 1;
                // a timeout resend replaces the repeat
                r.repeat_due = false;
            }
            r.sends += 1;
            r.last_sent = now;
            packer.add(&r.datagram, &mut em);
        }
        let mut budget = self.cfg.unreliable_budget.unwrap_or(usize::MAX);
        for q in &mut self.unreliable {
            while let Some((u, droppable)) = q.pop_front() {
                if u.len() > budget {
                    if droppable {
                        em.stats.dropped_outgoing += 1;
                        em.pool.put(u);
                        continue;
                    }
                    // Wait for the next flush; lower priorities wait too.
                    q.push_front((u, droppable));
                    budget = 0;
                    break;
                }
                budget -= u.len();
                packer.add(&u, &mut em);
                em.pool.put(u);
            }
        }
        packer.finish(&mut em);
        em.pool.put(packer.cur);
    }

    /// When the connection next needs [`Connection::tick`] at the latest (ms), if
    /// it has pending work. Calling `tick` more often is always fine.
    pub fn next_timeout(&self) -> Option<u64> {
        if self.is_closed() {
            return None;
        }
        let mut t = self.last_recv + self.cfg.timeout_ms;
        if let Some(s) = self.next_sync {
            t = t.min(s);
        }
        let rto = self.rto();
        for r in &self.in_flight {
            t = t.min(r.last_sent + resend_after(rto, self.cfg.rto_max_ms, r.sends.max(1)));
            if let (true, Some(ms)) = (r.repeat_due && r.sends > 0, self.cfg.urgent_repeat_ms) {
                t = t.min(r.last_sent + ms);
            }
        }
        if !self.pending.is_empty() || self.unreliable_len() > 0 || !self.acks.is_empty() {
            t = 0;
        }
        if matches!(self.state, State::Handshaking(_)) {
            t = t.min(self.last_recv + 100);
        }
        Some(t)
    }
}

/// How long after its last send a reliable packet sent `sends` times (at least
/// once) is sent again: `rto` doubled for each resend so far, never more than
/// `cap` ([`Config::rto_max_ms`]) unless `rto` itself is. Doubling keeps a
/// stalled path from being flooded at the short timeout a fast path measures,
/// and keeps the time before [`Config::max_retries`] gives up about 22 s after the first send.
fn resend_after(rto: u64, cap: u64, sends: u32) -> u64 {
    let doublings = sends.saturating_sub(1).min(16);
    (rto << doublings).min(cap.max(rto))
}
