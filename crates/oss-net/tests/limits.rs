//! Negotiated transport limits (a granted `max_datagram`): larger datagrams and
//! slices and a 64-packet reliable window, switched on with
//! `Connection::accept_limits` and `Connection::use_limits`.

#![cfg(feature = "opensec")]

use oss_net::opensec::{Entropy, OpenSecAcceptor, OpenSecClientHandshake, ServerKey};
use oss_net::{Config, Connection, Event, Limits, Server, VieAcceptor, VieClientHandshake};
use std::sync::{Arc, Mutex};

const ADDR: u32 = 1;

fn entropy(seed: u8) -> Entropy {
    let n = Mutex::new(seed);
    Arc::new(move |b: &mut [u8]| {
        let mut n = n.lock().unwrap();
        for v in b.iter_mut() {
            *n = n.wrapping_mul(29).wrapping_add(7);
            *v = *n;
        }
    })
}

/// A connected client and server, with VIE or OpenSec.
fn pair(opensec: bool) -> (Connection, Server<u32>) {
    let mut server = Server::new(Config::server());
    let mut client = if opensec {
        let key = ServerKey::generate(&entropy(1));
        server.add_acceptor(Box::new(OpenSecAcceptor::new(
            Some(key.clone()),
            entropy(2),
        )));
        let hs = OpenSecClientHandshake::new(&entropy(3), Some(key.public()));
        Connection::client(Config::client(), Box::new(hs), 0)
    } else {
        server.add_acceptor(Box::new(VieAcceptor::default()));
        Connection::client(Config::client(), Box::new(VieClientHandshake::new(5)), 0)
    };
    for now in (0..100).step_by(10) {
        while let Some(d) = client.poll_transmit() {
            server.handle_datagram(now, ADDR, &d);
        }
        while let Some((_, d)) = server.poll_transmit() {
            client.handle_datagram(now, &d);
        }
        client.tick(now);
        server.tick(now);
    }
    while client.poll_event().is_some() {}
    while server.poll_event().is_some() {}
    assert!(client.is_connected());
    (client, server)
}

/// What [`run`] saw: when the payload arrived, the largest datagram each way.
struct Run {
    done_at: Option<u64>,
    largest_down: usize,
    largest_up: usize,
}

/// Runs the pair for up to `ms` with 40 ms one-way latency, dropping
/// server-to-client datagrams for which `drop(n)` is true (`n` counts them),
/// until the client receives a packet of `len` bytes.
fn run(
    client: &mut Connection,
    server: &mut Server<u32>,
    len: usize,
    ms: u64,
    drop: impl Fn(u64) -> bool,
) -> Run {
    let mut r = Run {
        done_at: None,
        largest_down: 0,
        largest_up: 0,
    };
    let mut down: Vec<(u64, Vec<u8>)> = Vec::new();
    let mut up: Vec<(u64, Vec<u8>)> = Vec::new();
    let mut n = 0u64;
    let mut now = 1_000;
    while now < 1_000 + ms && r.done_at.is_none() {
        now += 10;
        for (_, d) in down.extract_if(.., |(at, _)| *at <= now) {
            client.handle_datagram(now, &d);
        }
        for (_, d) in up.extract_if(.., |(at, _)| *at <= now) {
            server.handle_datagram(now, ADDR, &d);
        }
        client.tick(now);
        server.tick(now);
        while let Some(e) = client.poll_event() {
            if matches!(e, Event::Packet(ref p) if p.len() == len) {
                r.done_at = Some(now - 1_000);
            }
        }
        while let Some((_, d)) = server.poll_transmit() {
            r.largest_down = r.largest_down.max(d.len());
            n += 1;
            if !drop(n) {
                down.push((now + 40, d));
            }
        }
        while let Some(d) = client.poll_transmit() {
            r.largest_up = r.largest_up.max(d.len());
            up.push((now + 40, d));
        }
    }
    r
}

fn payload(len: usize) -> Vec<u8> {
    let mut p: Vec<u8> = (0..len).map(|i| (i * 7 + 1) as u8).collect();
    p[0] = 0x70;
    p
}

#[test]
fn classic_limits_are_the_config() {
    let (client, mut server) = pair(false);
    let classic = |max_datagram, window| Limits {
        max_datagram,
        chunk: 480,
        window,
    };
    assert_eq!(client.limits(), (classic(520, 32), classic(512, 24)));
    let s = server.connection_mut(&ADDR).unwrap();
    assert_eq!(s.limits(), (classic(520, 32), classic(512, 24)));
}

#[test]
fn granted_limits_follow_n() {
    assert_eq!(
        Limits::granted(1200),
        Limits {
            max_datagram: 1200,
            chunk: 1168,
            window: 64
        }
    );
    assert_eq!(Limits::granted(512).chunk, 480);
}

#[test]
fn limits_never_shrink() {
    let (mut client, _server) = pair(false);
    client.use_limits(Limits::granted(1200));
    let after = client.limits();
    client.use_limits(Limits::granted(600));
    client.accept_limits(Limits::granted(512));
    assert_eq!(client.limits(), after);
    assert_eq!(after.1.max_datagram, 1200);
    assert_eq!(after.1.window, 64);
}

#[test]
fn accepting_keeps_sending_classic() {
    let (mut client, _server) = pair(false);
    client.accept_limits(Limits::granted(1200));
    let (accept, send) = client.limits();
    assert_eq!((accept.max_datagram, accept.window), (1200, 64));
    assert_eq!((send.max_datagram, send.chunk, send.window), (512, 480, 24));
}

/// Reliables buffered out of order before the receive window grows are kept
/// and delivered in order once the gap is filled, including ones that had
/// wrapped around the old ring.
#[test]
fn growing_the_window_keeps_buffered_packets() {
    let (mut client, mut server) = pair(false);
    let drain = |client: &mut Connection, got: &mut Vec<u8>| {
        while let Some(e) = client.poll_event() {
            if let Event::Packet(p) = e {
                got.push(p[1]);
            }
        }
    };
    // Move the next expected sequence number to 50, off a multiple of the
    // old 32-packet window.
    let mut got = Vec::new();
    for i in 0..50u8 {
        server.send(&ADDR, &[0x71, i], true);
    }
    for now in (2_000..4_000).step_by(10) {
        server.tick(now);
        client.tick(now);
        while let Some((_, d)) = server.poll_transmit() {
            client.handle_datagram(now, &d);
        }
        while let Some(d) = client.poll_transmit() {
            server.handle_datagram(now, ADDR, &d);
        }
    }
    drain(&mut client, &mut got);
    assert_eq!(got.len(), 50);
    got.clear();
    // One reliable per datagram: sequence numbers 50..74, all at one
    // instant, so none is due for a resend while they are collected.
    let mut datagrams = Vec::new();
    for i in 50..74u8 {
        server.send(&ADDR, &[0x71, i], true);
        server.tick(5_000);
        while let Some((_, d)) = server.poll_transmit() {
            datagrams.push(d);
        }
    }
    assert_eq!(datagrams.len(), 24, "the classic send window holds 24");
    // Deliver 50 and 51, hold back 52, deliver 53..74: buffered out of order,
    // in old slots 21..31 and (wrapped) 0..9.
    for (i, d) in datagrams.iter().enumerate() {
        if i != 2 {
            client.handle_datagram(6_000, d);
        }
    }
    drain(&mut client, &mut got);
    assert_eq!(got, [50, 51]);
    client.accept_limits(Limits::granted(1200));
    client.handle_datagram(6_010, &datagrams[2]);
    drain(&mut client, &mut got);
    assert_eq!(got, (50..74).collect::<Vec<u8>>());
}

/// After the switch the receiver accepts a reliable 63 past the one it expects,
/// which the classic window would have dropped.
#[test]
fn granted_window_accepts_further_ahead() {
    let (mut client, mut server) = pair(false);
    client.accept_limits(Limits::granted(1200));
    server
        .connection_mut(&ADDR)
        .unwrap()
        .use_limits(Limits::granted(1200));
    let mut datagrams = Vec::new();
    for i in 0..64u8 {
        server.send(&ADDR, &[0x72, i], true);
        server.tick(2_000 + u64::from(i) * 10);
        while let Some((_, d)) = server.poll_transmit() {
            datagrams.push(d);
        }
    }
    assert_eq!(datagrams.len(), 64, "the granted send window holds 64");
    for d in &datagrams[1..] {
        client.handle_datagram(3_000, d);
    }
    client.handle_datagram(3_000, &datagrams[0]);
    let mut got = Vec::new();
    while let Some(e) = client.poll_event() {
        if let Event::Packet(p) = e {
            got.push(p[1]);
        }
    }
    assert_eq!(got, (0..64).collect::<Vec<u8>>());
}

/// With the grant on both ends, big and sized transfers use datagrams up to N,
/// encryption included, and never more.
#[test]
fn granted_transfers_fill_but_never_exceed_n() {
    for opensec in [false, true] {
        for sized in [false, true] {
            let (mut client, mut server) = pair(opensec);
            let g = Limits::granted(1200);
            client.use_limits(g);
            server.connection_mut(&ADDR).unwrap().use_limits(g);
            let p = payload(60_000);
            let conn = server.connection_mut(&ADDR).unwrap();
            if sized {
                conn.send_sized(p.clone());
            } else {
                conn.send(&p, true);
            }
            let r = run(&mut client, &mut server, p.len(), 10_000, |_| false);
            assert!(r.done_at.is_some(), "opensec {opensec} sized {sized}");
            assert!(r.largest_down <= 1200, "{} > 1200", r.largest_down);
            assert!(r.largest_down > 1100, "{} too small", r.largest_down);
        }
    }
}

/// Without a grant, a sized transfer under OpenSec still fits in 512 bytes on
/// the wire: slices are cut to leave room for the cipher's overhead.
#[test]
fn classic_transfers_fit_512_with_overhead() {
    for sized in [false, true] {
        let (mut client, mut server) = pair(true);
        let p = payload(20_000);
        let conn = server.connection_mut(&ADDR).unwrap();
        if sized {
            conn.send_sized(p.clone());
        } else {
            conn.send(&p, true);
        }
        let r = run(&mut client, &mut server, p.len(), 20_000, |_| false);
        assert!(r.done_at.is_some());
        assert!(r.largest_down <= 512, "{} > 512", r.largest_down);
    }
}

/// A client that offered (and so accepts the larger limits) but was not
/// granted them interoperates with a classic server, in both directions.
#[test]
fn offer_without_grant_interoperates() {
    let (mut client, mut server) = pair(false);
    client.accept_limits(Limits::granted(1200));
    let p = payload(30_000);
    server.connection_mut(&ADDR).unwrap().send_sized(p.clone());
    client.send(&payload(5_000), true);
    let r = run(&mut client, &mut server, p.len(), 20_000, |n| n % 9 == 0);
    assert!(r.done_at.is_some());
    assert!(r.largest_down <= 512 && r.largest_up <= 512);
    let mut up = false;
    while let Some((_, e)) = server.poll_event() {
        up |= matches!(e, Event::Packet(ref p) if p.len() == 5_000);
    }
    assert!(up, "the client's big packet reached the server");
}

/// Under loss, a large transfer completes much sooner with the grant.
#[test]
fn granted_transfer_is_faster_under_loss() {
    let time = |granted: bool| {
        let (mut client, mut server) = pair(false);
        if granted {
            let g = Limits::granted(1200);
            client.use_limits(g);
            server.connection_mut(&ADDR).unwrap().use_limits(g);
        }
        let p = payload(64 * 1024);
        server.connection_mut(&ADDR).unwrap().send_sized(p.clone());
        let r = run(&mut client, &mut server, p.len(), 60_000, |n| n % 20 == 7);
        r.done_at.expect("transfer completes")
    };
    let classic = time(false);
    let granted = time(true);
    assert!(
        granted * 3 < classic,
        "granted {granted} ms vs classic {classic} ms"
    );
}
