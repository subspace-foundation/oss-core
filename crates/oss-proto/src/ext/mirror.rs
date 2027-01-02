//! Pack mirrors (`pack_http`, extension-packet 0.21.0): the rules a client
//! and a server both apply to a [`PackLocation`].
//!
//! A zone granted `pack_http` may answer `PACK_WANT` with `PACK_LOCATION`,
//! sending the client to fetch the archive over HTTPS. The client checks the
//! fetch with [`fetch_succeeds`], says it holds the pack with `PACK_HAVE`, and
//! on a failure asks once more with [`Message::PackWantNoLocation`]. The
//! server counts the pack for arena entry with [`MirrorHold`]. The network
//! fetch itself is the client's business; nothing here does I/O.
//!
//! [`Message::PackWantNoLocation`]: super::Message::PackWantNoLocation

use super::{Message, PackLocation};

/// The longest mirror URL `PACK_LOCATION` may carry, in bytes; it keeps the
/// message within the 480-byte frame limit.
pub const URL_MAX: usize = 400;
/// The longest URL a redirect may lead to, in bytes.
pub const REDIRECT_URL_MAX: usize = 2048;
/// The most redirects a client that sees them follows.
pub const MAX_REDIRECTS: usize = 3;
/// The largest archive `PACK_LOCATION` may announce: the pack format's
/// archive limit.
pub const MAX_SIZE: u32 = 4_194_304;
/// Seconds after `PACK_LOCATION` arrives by which a client gives up on the
/// fetch and falls back (the fetch limit).
pub const FETCH_LIMIT_S: u32 = 120;
/// Seconds a server holding arena entry waits after sending `PACK_LOCATION`
/// for `PACK_HAVE` or the fallback request (the mirror hold).
pub const MIRROR_HOLD_S: u32 = 150;
/// The least time with no bytes arriving before a client gives up on a fetch
/// that has stopped making progress.
pub const STALL_MIN_S: u32 = 30;

/// Whether `url` passes the mirror URL rules, with `max_len` as the length
/// limit: [`URL_MAX`] for `PACK_LOCATION`, [`REDIRECT_URL_MAX`] for a
/// redirect target (resolved against the URL it came from first).
///
/// 9 to `max_len` bytes of printable ASCII, `https://` in lower case, an
/// authority that is a host of 1–253 of letters, digits, `.` and `-` with an
/// optional `:port` of 1–65535 without leading zeros, and no `#`.
pub fn url_ok(url: &[u8], max_len: usize) -> bool {
    if url.len() < 9 || url.len() > max_len || url.iter().any(|&b| !(0x21..=0x7E).contains(&b)) {
        return false;
    }
    let Some(rest) = url.strip_prefix(b"https://") else {
        return false;
    };
    if rest.contains(&b'#') {
        return false;
    }
    let end = rest
        .iter()
        .position(|&b| b == b'/' || b == b'?')
        .unwrap_or(rest.len());
    let authority = &rest[..end];
    let (host, port) = match authority.iter().position(|&b| b == b':') {
        Some(i) => (&authority[..i], Some(&authority[i + 1..])),
        None => (authority, None),
    };
    if host.is_empty()
        || host.len() > 253
        || !host
            .iter()
            .all(|&b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
    {
        return false;
    }
    match port {
        None => true,
        Some(p) => {
            !p.is_empty()
                && p.len() <= 5
                && p[0] != b'0'
                && p.iter().all(u8::is_ascii_digit)
                && p.iter().fold(0u32, |n, &d| n * 10 + u32::from(d - b'0')) <= 65535
        }
    }
}

/// How a client treats redirects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RedirectRule {
    /// It sees each redirect: at most [`MAX_REDIRECTS`], each target checked.
    Native,
    /// It follows them as a browser does, unseen: only the final URL counts.
    Browser,
    /// It refuses every redirect, as a failure.
    Refuse,
}

/// How a fetch of a mirror URL went.
#[derive(Debug, Clone, Copy)]
pub struct Fetch<'a> {
    /// The URLs it was redirected to, in order, each already resolved (for
    /// [`RedirectRule::Browser`], whatever the browser followed; only the
    /// last counts).
    pub redirects: &'a [&'a str],
    /// The final response's status; `None` when it got none (a TLS, network
    /// or browser error, or the client gave up).
    pub status: Option<u16>,
    /// The body, after any HTTP content coding was removed.
    pub body: &'a [u8],
}

/// Whether a fetch after `loc` succeeded: the redirects pass `rule`, the
/// final status is 200, and the body is exactly `loc.size` bytes with
/// SHA-256 `loc.sha256`. `sha256` is the caller's hash function, so this
/// crate needs none.
pub fn fetch_succeeds(
    loc: &PackLocation,
    rule: RedirectRule,
    fetch: &Fetch<'_>,
    sha256: impl FnOnce(&[u8]) -> [u8; 32],
) -> bool {
    let redirects_ok = match rule {
        RedirectRule::Native => {
            fetch.redirects.len() <= MAX_REDIRECTS
                && fetch
                    .redirects
                    .iter()
                    .all(|r| url_ok(r.as_bytes(), REDIRECT_URL_MAX))
        }
        RedirectRule::Browser => fetch
            .redirects
            .last()
            .is_none_or(|r| url_ok(r.as_bytes(), REDIRECT_URL_MAX)),
        RedirectRule::Refuse => fetch.redirects.is_empty(),
    };
    redirects_ok
        && fetch.status == Some(200)
        && u32::try_from(fetch.body.len()).is_ok_and(|n| n == loc.size)
        && sha256(fetch.body) == loc.sha256
}

/// What a client does with a frame that arrived while its `PACK_WANT` for
/// `want` waits, by `PACK_LOCATION`'s rules: `Some(location)` to fetch,
/// `None` to ignore it. `want_no_location` says whether that request was the
/// fallback one.
pub fn location_for<'a>(
    granted: bool,
    want: &[u8; 32],
    want_no_location: bool,
    message: &'a Message,
) -> Option<&'a PackLocation> {
    match message {
        Message::PackLocation(loc) if granted && !want_no_location && loc.sha256 == *want => {
            Some(loc)
        }
        _ => None,
    }
}

/// A server's view of one client and one required pack it sent to a mirror,
/// for arena entry: whether it counts the pack as held, and whether the
/// mirror hold still has it wait rather than refuse entry.
#[derive(Debug, Clone)]
pub struct MirrorHold {
    sha256: [u8; 32],
    held: bool,
    location_at: Option<u64>,
    fell_back: bool,
}

impl MirrorHold {
    /// The pack whose archive hash is `sha256`, not yet sent anywhere.
    pub fn new(sha256: [u8; 32]) -> Self {
        Self {
            sha256,
            held: false,
            location_at: None,
            fell_back: false,
        }
    }

    /// The hash of the pack this hold is for.
    pub fn sha256(&self) -> &[u8; 32] {
        &self.sha256
    }

    /// The server sent `PACK_LOCATION` at `at` (seconds): the hold
    /// (re)starts.
    pub fn sent_location(&mut self, at: u64) {
        self.location_at = Some(at);
        self.fell_back = false;
    }

    /// The server sent the pack's `PACK_BLOB`: the client holds it.
    pub fn sent_blob(&mut self) {
        self.held = true;
    }

    /// A message from the client, with `granted` whether the client was
    /// granted `pack_http`. Only one about this hold's pack counts:
    /// `PACK_HAVE`, after a `PACK_LOCATION`, holds it, and the fallback
    /// request ends the hold.
    pub fn received(&mut self, granted: bool, message: &Message) {
        if !granted || self.location_at.is_none() {
            return;
        }
        match message {
            Message::PackHave { sha256 } if *sha256 == self.sha256 => self.held = true,
            Message::PackWantNoLocation { sha256 } if *sha256 == self.sha256 => {
                self.fell_back = true;
            }
            _ => {}
        }
    }

    /// Whether the server counts the client as holding the pack.
    pub fn held(&self) -> bool {
        self.held
    }

    /// Whether, at `now` (seconds), the mirror hold still has the server
    /// wait: not held, a `PACK_LOCATION` sent less than [`MIRROR_HOLD_S`]
    /// ago, and no fallback request since (after which its wait is its own).
    pub fn waiting(&self, now: u64) -> bool {
        !self.held
            && !self.fell_back
            && self
                .location_at
                .is_some_and(|at| now.saturating_sub(at) < u64::from(MIRROR_HOLD_S))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_rules_at_their_edges() {
        let long = |n: usize| {
            let mut u = b"https://a.b/".to_vec();
            u.resize(n, b'c');
            u
        };
        assert!(url_ok(&long(400), URL_MAX));
        assert!(!url_ok(&long(401), URL_MAX));
        assert!(url_ok(&long(401), REDIRECT_URL_MAX));
        for ok in [
            "https://a.b",
            "https://Mirror-2.example.org:8443/p?v=1&x=%20",
            "https://mirror.example.org:65535?q=1",
        ] {
            assert!(url_ok(ok.as_bytes(), URL_MAX), "{ok}");
        }
        for bad in [
            "https://",
            "http://mirror.example.org/",
            "HTTPS://mirror.example.org/",
            "https://u@mirror.example.org/",
            "https://mirror.example.org/#f",
            "https://mirror.example.org:65536/",
            "https://mirror.example.org:0443/",
            "https://mirror.example.org:0/",
            "https://mirror.example.org:/",
            "https:///a",
            "https://mirror_1.example.org/",
            "https://mirror.example.org/ x",
        ] {
            assert!(!url_ok(bad.as_bytes(), URL_MAX), "{bad}");
        }
        let mut host = b"https://".to_vec();
        host.resize(8 + 254, b'a');
        assert!(!url_ok(&host, REDIRECT_URL_MAX));
        host.truncate(8 + 253);
        assert!(url_ok(&host, REDIRECT_URL_MAX));
    }

    #[test]
    fn the_hold_counts_from_the_last_location() {
        let mut h = MirrorHold::new([1; 32]);
        assert!(!h.waiting(0));
        h.sent_location(20);
        assert!(h.waiting(169) && !h.waiting(170));
        h.sent_location(100);
        assert!(h.waiting(249));
        h.received(true, &Message::PackHave { sha256: [2; 32] });
        assert!(!h.held());
        h.received(true, &Message::PackHave { sha256: [1; 32] });
        assert!(h.held() && !h.waiting(101));
    }
}
