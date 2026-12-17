//! The client listener: an accept loop that bounds what one connection may hold.
//!
//! `axum::serve` hands hyper no timer, so hyper's own header timeout is skipped
//! with a warning, a socket that connects and says nothing is never cut, and
//! nothing caps the number of sockets; every socket costs a descriptor, and a
//! process out of them fails its next certificate append. This loop takes a
//! place from a semaphore before it accepts, so a connection past `max_connections` waits in the kernel's
//! backlog and costs the process nothing, and serves each connection with
//! hyper's timers on and one deadline of its own.
//!
//! **What one source may hold.** A source holds at most `per_source` of the
//! places, keyed as its read budget is (`core::source_key`): an IPv4 address
//! whole, an IPv6 address by the operator's prefix, and every prefix inside
//! one /48 sharing that /48's share, the coarse factor times one source's. A
//! connection past its source's share is closed as it is accepted and its
//! place handed back, so one address cannot take every place at no token
//! cost. A loopback source is not counted: it is the host itself, or a proxy
//! on it whose own `limit_conn` bounds the clients it forwards.
//!
//! Three bounds are not here. The request and the body timeouts are layers on
//! the router (`http::client_router_with`), because they answer 408 and a
//! response has to be built above the connection.
//!
//! **What a connection may hold.** Before its first request begins it has
//! `header_read` to say one (a connection that sends nothing is cut there, and
//! hyper's own timer cuts a head that arrives slowly); a request in flight is
//! bounded by the layers, never by this deadline; after a request it has `idle`
//! to send the next, and for HTTP/1 hyper's `header_read` timer, which also runs
//! between requests, is the tighter of the two whenever it is.

use std::collections::BTreeMap;
use std::io;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::connect_info::ConnectInfo;
use axum::Router;
use hyper::service::Service as _;
use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
use hyper_util::server::conn::auto;
use hyper_util::service::TowerToHyperService;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::time::Instant;

/// The most connections a listener may be configured to hold.
pub const MAX_CONNECTIONS_CEILING: usize = 1 << 20;

/// The longest any one of the listener's timeouts may be set to, in seconds.
pub const MAX_TIMEOUT_SECS: u64 = 3_600;

/// **What a client connection may hold, and for how long.**
///
/// Applied to the listener (`spawn_client`); the defaults are the realistic
/// ones for a validator behind a proxy, and the operator's flags
/// (`--client-max-connections`, `--client-header-timeout`,
/// `--client-request-timeout`, `--client-body-timeout`,
/// `--client-idle-timeout`) move them within `validate`'s range.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ListenerLimits {
    /// Connections served at once; the next waits for a place.
    pub max_connections: usize,
    /// Of those, the most one source holds at once (see the module's
    /// comment); a connection past it is closed as it is accepted.
    pub per_source: usize,
    /// To send a request's head: a connection that has begun no request by
    /// then is closed.
    pub header_read: Duration,
    /// To answer one request, body included; past it the answer is 408.
    pub request: Duration,
    /// Between two pieces of a request's body; a gap longer than this answers
    /// 408.
    pub body: Duration,
    /// How long a connection that has carried a request may stay quiet.
    pub idle: Duration,
}

impl Default for ListenerLimits {
    fn default() -> Self {
        ListenerLimits {
            max_connections: 1024,
            per_source: 32,
            header_read: Duration::from_secs(10),
            request: Duration::from_secs(30),
            body: Duration::from_secs(10),
            idle: Duration::from_secs(60),
        }
    }
}

impl ListenerLimits {
    /// Whether every figure is in range: a cap of at least one place and at most
    /// `MAX_CONNECTIONS_CEILING`, and each timeout from a second to
    /// `MAX_TIMEOUT_SECS`.
    pub fn validate(&self) -> Result<(), String> {
        if !(1..=MAX_CONNECTIONS_CEILING).contains(&self.max_connections) {
            return Err(format!(
                "a listener holds from 1 to {MAX_CONNECTIONS_CEILING} connections, not {}",
                self.max_connections
            ));
        }
        if !(1..=self.max_connections).contains(&self.per_source) {
            return Err(format!(
                "one source holds from 1 to the listener's {} connections, not {}",
                self.max_connections, self.per_source
            ));
        }
        for (name, d) in
            [("header", self.header_read), ("request", self.request), ("body", self.body), ("idle", self.idle)]
        {
            if !(1..=MAX_TIMEOUT_SECS).contains(&d.as_secs()) || d.subsec_nanos() != 0 {
                return Err(format!(
                    "the {name} timeout is a whole number of seconds from 1 to {MAX_TIMEOUT_SECS}, not {d:?}"
                ));
            }
        }
        Ok(())
    }

    /// Short figures for a probe, so a test waits seconds where a deployment
    /// waits a minute.
    #[cfg(test)]
    pub(crate) fn for_test() -> ListenerLimits {
        ListenerLimits {
            max_connections: 4,
            per_source: 4,
            header_read: Duration::from_secs(1),
            request: Duration::from_secs(3),
            body: Duration::from_secs(1),
            idle: Duration::from_secs(2),
        }
    }
}

/// What one connection is doing: how many requests are in flight, when the
/// last one ended, and whether any has begun.
struct Activity {
    started: Instant,
    /// Woken when a request begins or ends, so the connection's deadline is
    /// read again.
    changed: tokio::sync::Notify,
    state: Mutex<ActivityState>,
}

struct ActivityState {
    in_flight: usize,
    last_end: Instant,
    seen: bool,
}

/// A request in flight; dropping it, answered or cancelled, ends it.
struct InFlight(Arc<Activity>);

impl Activity {
    fn new() -> Arc<Activity> {
        let now = Instant::now();
        Arc::new(Activity {
            started: now,
            changed: tokio::sync::Notify::new(),
            state: Mutex::new(ActivityState { in_flight: 0, last_end: now, seen: false }),
        })
    }

    fn begin(self: &Arc<Self>) -> InFlight {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        s.in_flight += 1;
        s.seen = true;
        drop(s);
        self.changed.notify_one();
        InFlight(self.clone())
    }

    /// When this connection is to be closed if nothing happens before: `None`
    /// while a request is in flight.
    fn deadline(&self, limits: &ListenerLimits) -> Option<Instant> {
        let s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if s.in_flight > 0 {
            None
        } else if s.seen {
            Some(s.last_end + limits.idle)
        } else {
            Some(self.started + limits.header_read)
        }
    }
}

impl Drop for InFlight {
    fn drop(&mut self) {
        let mut s = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
        s.in_flight = s.in_flight.saturating_sub(1);
        s.last_end = Instant::now();
        drop(s);
        self.0.changed.notify_one();
    }
}

/// Whether an `accept` error belongs to the one connection (it went away
/// between the handshake and the accept) and not to the process.
fn is_connection_error(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::ConnectionRefused | io::ErrorKind::ConnectionAborted | io::ErrorKind::ConnectionReset
    )
}

/// **How the listener keys a source** (`core::source_key`): the operator's
/// IPv6 prefix and coarse factor, the read budget's own, and whether a
/// loopback source is counted (never, but by a probe that has no other).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Keying {
    pub(crate) v6_prefix: u8,
    pub(crate) coarse_factor: u16,
    pub(crate) count_loopback: bool,
}

/// **The places each source holds**, by its key and by its /48's, each entry
/// gone when its last connection closes: at most one entry a place.
struct Held {
    by: Mutex<BTreeMap<Vec<u8>, usize>>,
    fine: usize,
    coarse: usize,
}

/// A source's hold on one place, given back when the connection closes.
struct SourceHold {
    held: Arc<Held>,
    keys: Vec<Vec<u8>>,
}

impl Held {
    fn new(limits: &ListenerLimits, coarse_factor: u16) -> Arc<Held> {
        let coarse = limits
            .per_source
            .saturating_mul(usize::from(coarse_factor))
            .min(limits.max_connections);
        Arc::new(Held { by: Mutex::new(BTreeMap::new()), fine: limits.per_source, coarse })
    }

    /// A place for `source`, or none where it, or the /48 holding it, holds
    /// its share already: both counted or neither.
    fn take(self: &Arc<Self>, source: &super::core::Source) -> Option<SourceHold> {
        let mut by = self.by.lock().unwrap_or_else(|e| e.into_inner());
        let keys: Vec<(Vec<u8>, usize)> = std::iter::once((source.fine.clone(), self.fine))
            .chain(source.coarse.clone().map(|c| (c, self.coarse)))
            .collect();
        if keys.iter().any(|(key, cap)| by.get(key).copied().unwrap_or(0) >= *cap) {
            return None;
        }
        for (key, _) in &keys {
            *by.entry(key.clone()).or_default() += 1;
        }
        Some(SourceHold { held: self.clone(), keys: keys.into_iter().map(|(key, _)| key).collect() })
    }
}

impl Drop for SourceHold {
    fn drop(&mut self) {
        let mut by = self.held.by.lock().unwrap_or_else(|e| e.into_inner());
        for key in &self.keys {
            if let Some(n) = by.get_mut(key) {
                *n -= 1;
                if *n == 0 {
                    by.remove(key);
                }
            }
        }
    }
}

/// Serve `app` on `listener` until the task is dropped, holding at most
/// `limits.max_connections` connections and `limits.per_source` of them from
/// one source.
pub(crate) async fn serve(listener: TcpListener, app: Router, limits: ListenerLimits, keying: Keying) {
    let places = Arc::new(Semaphore::new(limits.max_connections));
    let held = Held::new(&limits, keying.coarse_factor);
    let mut refused: u64 = 0;
    loop {
        // A place first, then the accept: a connection past the cap stays in
        // the kernel's backlog and holds no descriptor of ours.
        let Ok(place) = places.clone().acquire_owned().await else { return };
        let (stream, remote) = match listener.accept().await {
            Ok(c) => c,
            Err(e) => {
                drop(place);
                if !is_connection_error(&e) {
                    // Out of descriptors or memory: do not spin on it.
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
                continue;
            }
        };
        let ip = remote.ip();
        let hold = if ip.is_loopback() && !keying.count_loopback {
            None
        } else {
            match held.take(&super::core::source_key(ip, keying.v6_prefix)) {
                Some(hold) => Some(hold),
                None => {
                    // Closed as it was accepted, its place handed back.
                    drop(stream);
                    drop(place);
                    refused += 1;
                    if refused.is_power_of_two() {
                        say!(
                            "client listener: {refused} connection(s) closed as they were accepted, their source \
                             holding its {} places (latest from {ip}); a source behind a proxy is the proxy's to \
                             bound (--client-max-per-source, doc/runbook.md)",
                            limits.per_source
                        );
                    }
                    continue;
                }
            }
        };
        tokio::spawn(connection(stream, remote, app.clone(), limits, (place, hold)));
    }
}

/// What one connection answers its requests with: `app`, each request
/// carrying the peer's address, which the handlers read as `ConnectInfo`.
/// **The router is shared, never layered per connection**: `Router::layer`
/// walks and re-boxes every route, a cost every accepted socket would pay
/// before it said a word, so the address travels in the request's extensions.
fn peered<B>(
    app: Router,
    remote: SocketAddr,
) -> impl Fn(
    axum::http::Request<B>,
) -> <TowerToHyperService<Router> as hyper::service::Service<axum::http::Request<B>>>::Future
where
    TowerToHyperService<Router>: hyper::service::Service<axum::http::Request<B>>,
{
    let routes = TowerToHyperService::new(app);
    move |mut req| {
        req.extensions_mut().insert(ConnectInfo(remote));
        routes.call(req)
    }
}

/// One connection, closed when it finishes, when its deadline passes, or when
/// the task is dropped.
async fn connection(
    stream: TcpStream,
    remote: SocketAddr,
    app: Router,
    limits: ListenerLimits,
    _place: (OwnedSemaphorePermit, Option<SourceHold>),
) {
    let activity = Activity::new();
    let routes = peered(app, remote);
    let tracked = {
        let activity = activity.clone();
        hyper::service::service_fn(move |req| {
            let in_flight = activity.begin();
            let answer = routes(req);
            async move {
                let answer = answer.await;
                drop(in_flight);
                answer
            }
        })
    };
    let mut builder = auto::Builder::new(TokioExecutor::new());
    builder
        .http1()
        .timer(TokioTimer::new())
        .header_read_timeout(Some(limits.header_read));
    builder.http2().timer(TokioTimer::new());
    let conn = builder.serve_connection(TokioIo::new(stream), tracked);
    tokio::pin!(conn);
    loop {
        let deadline = activity.deadline(&limits);
        let far = Instant::now() + Duration::from_secs(MAX_TIMEOUT_SECS);
        tokio::select! {
            _ = conn.as_mut() => return,
            _ = activity.changed.notified() => {}
            _ = tokio::time::sleep_until(deadline.unwrap_or(far)), if deadline.is_some() => {
                if activity.deadline(&limits).is_some_and(|d| d <= Instant::now()) {
                    return;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::serve::core::source_key;
    use axum::routing::get;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A handler's capture that counts its own clones: `Router::layer` clones
    /// every route it wraps, so the count is how many routes a connection's
    /// service construction walked.
    struct Counted(Arc<AtomicUsize>);

    impl Clone for Counted {
        fn clone(&self) -> Counted {
            self.0.fetch_add(1, Ordering::Relaxed);
            Counted(self.0.clone())
        }
    }

    fn counted_app(clones: &Arc<AtomicUsize>) -> Router {
        let mut app = Router::new();
        for i in 0..24 {
            let keep = Counted(clones.clone());
            app = app.route(
                &format!("/r{i}"),
                get(move |ConnectInfo(peer): ConnectInfo<SocketAddr>| {
                    let _keep = &keep;
                    async move { peer.to_string() }
                }),
            );
        }
        app
    }

    /// **A connection costs the router nothing.** `connection` is run on real
    /// sockets, a loopback flood of them, because the service a connection
    /// answers with is built for every accepted socket, a hostile flood's
    /// included: it shares the router and walks none of its routes. The
    /// handlers' captures are cloned no more for three hundred open
    /// connections than for none, and a request on each of a few still
    /// reaches its handler with the address of the connection it came on. The
    /// counter measures the quantity: layering a router clones every route.
    ///
    /// Mutations that bite: wrap the router in a layer per connection
    /// (`app.layer(Extension(ConnectInfo(remote)))`) either in `connection`
    /// before it calls `peered` or inside `peered`; every route is cloned for
    /// each of the connections.
    #[tokio::test]
    async fn a_connection_shares_the_router_and_carries_its_peer() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let clones = Arc::new(AtomicUsize::new(0));
        let app = counted_app(&clones);
        let built = clones.load(Ordering::Relaxed);

        // The counter reads what it claims: one layering walks the routes.
        drop(
            app.clone()
                .layer(axum::Extension(ConnectInfo(SocketAddr::from(([10, 0, 0, 1], 1))))),
        );
        assert!(clones.load(Ordering::Relaxed) >= built + 24, "the counter does not see a layered router's route walk");
        let built = clones.load(Ordering::Relaxed);

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let at = listener.local_addr().expect("addr");
        let places = Arc::new(Semaphore::new(1000));
        let mut clients = Vec::new();
        for _ in 0..300 {
            let client = TcpStream::connect(at).await.expect("connect");
            let (stream, remote) = listener.accept().await.expect("accept");
            assert_eq!(remote, client.local_addr().expect("local"));
            let place = places.clone().try_acquire_owned().expect("a place");
            tokio::spawn(connection(stream, remote, app.clone(), ListenerLimits::default(), (place, None)));
            clients.push(client);
        }
        // Let every connection task run its construction.
        for _ in 0..50 {
            tokio::task::yield_now().await;
        }
        assert_eq!(
            clones.load(Ordering::Relaxed),
            built,
            "three hundred connections walked the router's routes: the router is rebuilt per connection"
        );

        for i in [0usize, 1, 299] {
            let client = &mut clients[i];
            let peer = client.local_addr().expect("local");
            client
                .write_all(b"GET /r7 HTTP/1.1\r\nhost: x\r\nconnection: close\r\n\r\n")
                .await
                .expect("request");
            let mut text = Vec::new();
            client.read_to_end(&mut text).await.expect("response");
            let text = String::from_utf8_lossy(&text);
            assert!(text.starts_with("HTTP/1.1 200"), "connection {i}: {text}");
            assert!(text.ends_with(&peer.to_string()), "connection {i} carries its own peer {peer}: {text}");
        }
    }

    /// **A source holds its share of the places, and the /48 holding it the
    /// coarse factor's**: a third connection from a source of two is refused,
    /// a /64 whose /48 holds its share is refused though it holds none, an
    /// IPv4 source has no /48, and a place closed is a place again.
    ///
    /// Mutations that bite: count the source's key alone, or give no place
    /// back on drop.
    #[test]
    fn a_source_and_its_48_hold_their_share_of_the_places() {
        let limits = ListenerLimits { max_connections: 16, per_source: 2, ..ListenerLimits::default() };
        let held = Held::new(&limits, 2);
        let v6 = |s: &str| source_key(s.parse().unwrap(), 64);
        let a = v6("2001:db8:0:1::1");
        let (a1, a2) = (held.take(&a).expect("a first"), held.take(&a).expect("a second"));
        assert!(held.take(&a).is_none(), "a third from one source is refused");
        let b = v6("2001:db8:0:2::1");
        let b1 = held.take(&b).expect("a neighbour in the /48");
        let b2 = held.take(&b).expect("its second: the /48 holds four of four");
        assert!(held.take(&v6("2001:db8:0:3::1")).is_none(), "the /48 holds its share, so a fresh /64 in it waits");
        assert!(held.take(&v6("2001:db8:1:1::1")).is_some(), "another /48 is another share");
        let v4 = source_key("192.0.2.7".parse().unwrap(), 64);
        let (_c1, _c2) = (held.take(&v4).expect("v4"), held.take(&v4).expect("v4"));
        assert!(held.take(&v4).is_none(), "an IPv4 source holds its share and has no /48");
        drop((a1, b1));
        assert!(held.take(&a).is_some(), "a place closed is a place again, for the source and its /48");
        drop((a2, b2));
    }

    /// **On real sockets: a source past its share is closed as it is
    /// accepted, and a place closed is taken again.** Loopback is counted
    /// here, as no deployment counts it, since a probe has no other source.
    ///
    /// Mutation that bites: let the accept loop serve a connection `take`
    /// refused.
    #[tokio::test]
    async fn a_connection_past_its_sources_share_is_closed_as_it_is_accepted() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let app = Router::new().route("/", get(|| async { "ok" }));
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let at = listener.local_addr().expect("addr");
        let limits = ListenerLimits { max_connections: 8, per_source: 2, ..ListenerLimits::default() };
        let keying = Keying { v6_prefix: 64, coarse_factor: 32, count_loopback: true };
        tokio::spawn(serve(listener, app, limits, keying));

        async fn asks(client: &mut TcpStream) -> bool {
            if client.write_all(b"GET / HTTP/1.1\r\nhost: x\r\n\r\n").await.is_err() {
                return false;
            }
            let mut buf = [0u8; 256];
            matches!(
                tokio::time::timeout(Duration::from_secs(5), client.read(&mut buf)).await,
                Ok(Ok(n)) if n > 0 && buf.starts_with(b"HTTP/1.1 200")
            )
        }
        let mut one = TcpStream::connect(at).await.expect("connect");
        let mut two = TcpStream::connect(at).await.expect("connect");
        assert!(asks(&mut one).await && asks(&mut two).await, "a source's share is served");
        let mut three = TcpStream::connect(at).await.expect("the kernel completes the handshake");
        let mut buf = [0u8; 16];
        let closed = tokio::time::timeout(Duration::from_secs(5), three.read(&mut buf)).await;
        assert!(matches!(closed, Ok(Ok(0)) | Ok(Err(_))), "past the share it is closed as accepted: {closed:?}");

        drop(one);
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            let mut again = TcpStream::connect(at).await.expect("connect");
            if asks(&mut again).await {
                break;
            }
            assert!(Instant::now() < until, "the place one closed was never taken again");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(asks(&mut two).await, "and the connection that stayed is served still");
    }

    #[test]
    fn the_defaults_are_in_range_and_a_zero_is_not() {
        assert_eq!(ListenerLimits::default().validate(), Ok(()));
        let zero_cap = ListenerLimits { max_connections: 0, ..ListenerLimits::default() };
        assert!(zero_cap.validate().is_err(), "a listener with no places serves nobody");
        let over = ListenerLimits { max_connections: MAX_CONNECTIONS_CEILING + 1, ..ListenerLimits::default() };
        assert!(over.validate().is_err());
        for per_source in [0, 1025] {
            let bad = ListenerLimits { per_source, ..ListenerLimits::default() };
            assert!(bad.validate().is_err(), "one source holds from one place to the cap, not {per_source}");
        }
        for bad in [Duration::ZERO, Duration::from_millis(1500), Duration::from_secs(MAX_TIMEOUT_SECS + 1)] {
            for limits in [
                ListenerLimits { header_read: bad, ..ListenerLimits::default() },
                ListenerLimits { request: bad, ..ListenerLimits::default() },
                ListenerLimits { body: bad, ..ListenerLimits::default() },
                ListenerLimits { idle: bad, ..ListenerLimits::default() },
            ] {
                assert!(limits.validate().is_err(), "{limits:?}");
            }
        }
    }
}
