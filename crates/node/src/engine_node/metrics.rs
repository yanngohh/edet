//! The metrics page: its listener, the node gauges it serves, and the allocator trim that
//! keeps the resident set honest.

use malachitebft_app_channel::app::config::MetricsConfig;

/// **`--metrics-port` is a TCP port: 1 to 65535.** The one reading of the
/// flag, `malachite init` and `malachite` alike, so a number that is no port
/// is a refusal that names the flag and not a panic or a blind bind.
pub fn parse_metrics_port(raw: &str) -> Result<u16, String> {
    match raw.parse::<u16>() {
        Ok(port) if port != 0 => Ok(port),
        _ => Err(format!("--metrics-port {raw}: a TCP port from 1 to 65535")),
    }
}

/// **Where the metrics page is served, if it is.** Off unless `--metrics` (or
/// `enabled = true` under `[metrics]`) asks for it; the address is always
/// loopback, so the page reaches nobody a reverse proxy or an operator's
/// shell does not choose to hand it to. `--metrics-port` replaces the port
/// `config.toml` carries; it names where `--metrics` serves, so without
/// either asking for the page it is refused rather than ignored. A
/// non-loopback `listen_addr` in `config.toml` is refused, and so is a port
/// another listener of this process holds (`taken`: the consensus address, the
/// client API).
pub fn metrics_listener(
    flag: bool,
    port: Option<u16>,
    config: &MetricsConfig,
    taken: &[(&str, Option<u16>)],
) -> Result<Option<std::net::SocketAddr>, String> {
    if !flag && !config.enabled {
        return match port {
            Some(_) => Err("--metrics-port names where --metrics serves the page; without --metrics nothing is \
                            served on it"
                .to_string()),
            None => Ok(None),
        };
    }
    if !config.listen_addr.ip().is_loopback() {
        return Err(format!(
            "[metrics] listen_addr {} in config.toml is not a loopback address: the page is anonymous and is served \
             on 127.0.0.1 alone (put a proxy in front of it to carry it elsewhere)",
            config.listen_addr
        ));
    }
    let port = port.unwrap_or(config.listen_addr.port());
    if let Some((who, _)) = taken.iter().find(|(_, held)| *held == Some(port)) {
        return Err(format!("--metrics-port {port} is the port of {who}: one port, two listeners"));
    }
    Ok(Some(std::net::SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, port))))
}

/// Bind `addr` and serve the engine's registry at `/metrics` for the life of
/// the process: the consensus height and round, the peers, the sync and
/// network counters Malachite registers. Bound here, so a taken port is the
/// caller's error.
pub(super) async fn serve_metrics(addr: std::net::SocketAddr) -> eyre::Result<()> {
    async fn page() -> ([(axum::http::header::HeaderName, &'static str); 1], String) {
        let mut body = String::new();
        malachitebft_app_channel::app::metrics::export(&mut body);
        ([(axum::http::header::CONTENT_TYPE, "application/openmetrics-text; version=1.0.0; charset=utf-8")], body)
    }
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .map_err(|e| eyre::eyre!("the metrics page cannot be bound on {addr} ({e}): is --metrics-port taken?"))?;
    println!("metrics: serving http://{addr}/metrics");
    let app = axum::Router::new().route("/metrics", axum::routing::get(page));
    tokio::spawn(async move {
        if let Err(e) = axum::serve(listener, app).await {
            say!("WARN: the metrics page stopped: {e}");
        }
    });
    Ok(())
}

/// **The node's own gauges on the metrics page**, beside the engine's, under
/// the same `moniker` label: the ledger's height, its tip's age, its
/// generations and whether it halted, the two pools, the rate limiters'
/// tables, and each open corridor's line (`serve::Gauges`). Read at each
/// scrape and nowhere else, so nothing on the commit path keeps them; the
/// node is held weakly, and one an embedder stopped says nothing.
pub(super) fn register_node_gauges(moniker: &str, node: &std::sync::Arc<crate::serve::Node>) {
    use malachitebft_app_channel::app::metrics::SharedRegistry;
    let node = std::sync::Arc::downgrade(node);
    let gauges = NodeGauges(Box::new(move || node.upgrade().map(|n| n.gauges())));
    SharedRegistry::global()
        .with_moniker(moniker)
        .with_prefix("edet", |registry| registry.register_collector(Box::new(gauges)));
}

/// What `register_node_gauges` reads at a scrape.
pub(super) struct NodeGauges(pub(super) Box<dyn Fn() -> Option<crate::serve::Gauges> + Send + Sync>);

impl std::fmt::Debug for NodeGauges {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("NodeGauges")
    }
}

impl malachitebft_app_channel::app::metrics::prometheus::collector::Collector for NodeGauges {
    fn encode(
        &self,
        encoder: malachitebft_app_channel::app::metrics::prometheus::encoding::DescriptorEncoder,
    ) -> std::fmt::Result {
        let Some(gauges) = (self.0)() else { return Ok(()) };
        let now_secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let process = Process { resident: resident_bytes(), arenas: malloc_arenas(), trims: malloc_trims() };
        encode_gauges(&gauges, now_secs, std::time::Instant::now(), process, encoder)
    }
}

/// What the page says of the process itself, read at the scrape: each is
/// `None` on a system that has nothing to read, and its gauge is absent there.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Process {
    pub(super) resident: Option<u64>,
    pub(super) arenas: Option<u64>,
    pub(super) trims: Option<u64>,
}

/// **This process's resident set in bytes**: the second field of
/// `/proc/self/statm`, in pages, times the page size. Linux's: anywhere else
/// there is nothing to read and the gauge is absent from the page.
fn resident_bytes() -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        let statm = std::fs::read_to_string("/proc/self/statm").ok()?;
        let pages: u64 = statm.split_whitespace().nth(1)?.parse().ok()?;
        // SAFETY: sysconf reads a system constant and writes nothing.
        let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        u64::try_from(page).ok().filter(|p| *p > 0).map(|p| pages * p)
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

/// How often the node trims its malloc arenas (`spawn_malloc_trim`).
pub(super) const MALLOC_TRIM_EVERY: std::time::Duration = std::time::Duration::from_secs(30);

/// Trims made since the process started (`spawn_malloc_trim`).
static MALLOC_TRIMS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// **Every `every` the node hands the system back what its malloc arenas hold
/// free** (`malloc_trim(0)`), on a thread of its own, off the commit path.
/// glibc gives a thread its own arena at its first allocation, up to eight a
/// core, and an arena keeps the pages it once grew to after they are freed: a
/// validator runs some thirty-five threads, and what their arenas keep is a
/// resident set that climbs past what an hour's soak allows
/// (`tests/malachite_soak.rs`). Over the second half of half an hour of it the
/// busiest validator grows about 10 MiB untrimmed and about 4 trimmed. Fewer
/// arenas bound it too, by making the threads queue for their locks, and the
/// reads pay: a burst of `/network` is answered at about a fifth of the
/// default's rate with two arenas and four fifths with eight, where a trim
/// costs none of it. A trim takes each arena's lock in turn, returns its free
/// pages and leaves every thread its arena. One thread a process however often
/// a node is started in it; spawned once the harness overrides are vetted,
/// since a harness shortens `every` (`EDET_MALLOC_TRIM_MS`); a thread that
/// cannot start is said, and the node runs on. glibc's: musl and Android have
/// no `malloc_trim`.
pub(super) fn spawn_malloc_trim(every: std::time::Duration) {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        static SPAWNED: std::sync::Once = std::sync::Once::new();
        SPAWNED.call_once(|| {
            let spawned = std::thread::Builder::new().name("malloc-trim".into()).spawn(move || loop {
                std::thread::sleep(every);
                // SAFETY: malloc_trim walks the allocator's own arenas, each
                // under its own lock.
                unsafe { libc::malloc_trim(0) };
                MALLOC_TRIMS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            });
            if let Err(e) = spawned {
                say!("malloc: the trim thread did not start ({e}): what the arenas free stays with them");
            }
        });
    }
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    let _ = every;
}

/// The trims `spawn_malloc_trim` has made, where glibc's allocator is the
/// process's; `None` elsewhere, and the counter is absent from the page.
fn malloc_trims() -> Option<u64> {
    cfg!(all(target_os = "linux", target_env = "gnu")).then(|| MALLOC_TRIMS.load(std::sync::atomic::Ordering::Relaxed))
}

/// **The malloc arenas this process holds**: the `<heap nr=` entries of the
/// report glibc's `malloc_info` writes, one an arena, read into a memory
/// stream that is closed and freed here. glibc's default, eight a core at the
/// most, each kept and trimmed (`spawn_malloc_trim`). glibc's: anywhere else
/// there is nothing to read and the gauge is absent from the page.
pub(super) fn malloc_arenas() -> Option<u64> {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        let mut buf: *mut libc::c_char = std::ptr::null_mut();
        let mut len: libc::size_t = 0;
        // SAFETY: open_memstream writes the two locations it is handed, which
        // live until the stream is closed below.
        let stream = unsafe { libc::open_memstream(&mut buf, &mut len) };
        if stream.is_null() {
            return None;
        }
        // SAFETY: malloc_info writes its report to an open stream.
        let written = unsafe { libc::malloc_info(0, stream) } == 0;
        // SAFETY: the stream is open and closed once; closing leaves the
        // report in `buf`, `len` bytes of it.
        let closed = unsafe { libc::fclose(stream) } == 0;
        let arenas = (written && closed && !buf.is_null()).then(|| {
            // SAFETY: `buf` holds the `len` bytes the closed stream wrote.
            let report = unsafe { std::slice::from_raw_parts(buf.cast::<u8>(), len) };
            String::from_utf8_lossy(report).matches("<heap nr=").count() as u64
        });
        // SAFETY: the buffer is the stream's, the caller's to free once after
        // the close; freeing a null pointer does nothing.
        unsafe { libc::free(buf.cast()) };
        arenas
    }
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    {
        None
    }
}

/// **The page's lines for `gauges`**, ages read against `now_secs` (the tip,
/// dated by the proposer) and `now` (a corridor's line, read by this node).
/// A family with nothing to say (no corridor open, no line read) is left off.
pub(super) fn encode_gauges(
    g: &crate::serve::Gauges,
    now_secs: u64,
    now: std::time::Instant,
    process: Process,
    mut encoder: malachitebft_app_channel::app::metrics::prometheus::encoding::DescriptorEncoder,
) -> std::fmt::Result {
    use malachitebft_app_channel::app::metrics::prometheus::encoding::{DescriptorEncoder, EncodeMetric};
    use malachitebft_app_channel::app::metrics::prometheus::metrics::counter::ConstCounter;
    use malachitebft_app_channel::app::metrics::prometheus::metrics::gauge::ConstGauge;
    use malachitebft_app_channel::app::metrics::prometheus::metrics::MetricType;

    fn int(v: u64) -> i64 {
        i64::try_from(v).unwrap_or(i64::MAX)
    }
    fn gauge(e: &mut DescriptorEncoder, name: &str, help: &str, v: u64) -> std::fmt::Result {
        ConstGauge::new(int(v)).encode(e.encode_descriptor(name, help, None, MetricType::Gauge)?)
    }
    /// One family by `label`: a gauge, or a counter where `counter` (the
    /// encoder names it `_total`).
    fn family(
        e: &mut DescriptorEncoder,
        (name, help, label, counter): (&str, &str, &str, bool),
        rows: &[(&str, u64)],
    ) -> std::fmt::Result {
        if rows.is_empty() {
            return Ok(());
        }
        let kind = if counter { MetricType::Counter } else { MetricType::Gauge };
        let mut f = e.encode_descriptor(name, help, None, kind)?;
        for &(value, v) in rows {
            let labels = [(label, value)];
            let m = f.encode_family(&labels)?;
            if counter {
                ConstCounter::new(v).encode(m)?;
            } else {
                ConstGauge::new(int(v)).encode(m)?;
            }
        }
        Ok(())
    }

    let e = &mut encoder;
    gauge(e, "ledger_height", "the height of the last block this node's ledger committed", g.height)?;
    gauge(
        e,
        "ledger_history_floor",
        "the lowest height this node's store still holds, what it serves a syncing peer from: a node whose height is \
         below every peer's floor cannot take the blocks it missed by sync",
        g.history_floor,
    )?;
    gauge(
        e,
        "ledger_tip_age_seconds",
        "seconds since the committed tip was dated, by this node's clock: about one on a chain that runs, which \
         commits a block a second idle",
        now_secs.saturating_sub(g.tip_secs),
    )?;
    ConstCounter::new(g.generation).encode(e.encode_descriptor(
        "ledger_generations",
        "blocks that wrote what a read serves (one carrying a transaction, or closing an epoch) since the process \
         started",
        None,
        MetricType::Counter,
    )?)?;
    gauge(e, "ledger_halted", "1 once the replica has halted: every read answers 503", u64::from(g.halted))?;
    gauge(e, "mempool_transactions", "signed transactions waiting for a block", g.mempool as u64)?;
    gauge(e, "pending_entries", "entries of the pending pool collecting signatures", g.pending as u64)?;
    if let Some(resident) = process.resident {
        gauge(
            e,
            "process_resident_bytes",
            "this process's resident set, from /proc/self/statm (Linux only: absent elsewhere)",
            resident,
        )?;
    }
    if let Some(arenas) = process.arenas {
        gauge(
            e,
            "process_malloc_arenas",
            "the malloc arenas this process holds, from malloc_info: glibc's default, eight a core at the most \
             (glibc only: absent elsewhere)",
            arenas,
        )?;
    }
    if let Some(trims) = process.trims {
        ConstCounter::new(trims).encode(e.encode_descriptor(
            "process_malloc_trims",
            "times this process handed the system back what its malloc arenas held free, every 30 s (glibc only: \
             absent elsewhere)",
            None,
            MetricType::Counter,
        )?)?;
    }
    gauge(
        e,
        "engine_stream_sequences",
        "transport sequence numbers the engine's proposal assemblies hold for streams in flight",
        g.stream_sequences,
    )?;
    gauge(
        e,
        "outcomes",
        "keys of the commit-outcome table, two a transaction (serve::OUTCOME_CAP at the most)",
        g.outcomes as u64,
    )?;
    gauge(
        e,
        "mempool_seen",
        "envelopes the mempool remembers to turn a re-gossip away (mempool::SEEN_CAP at the most)",
        g.mempool_seen as u64,
    )?;
    gauge(e, "viewer_seen", "verified viewer signatures held inside their windows", g.viewer_seen as u64)?;
    gauge(
        e,
        "cover_index_present",
        "whether the committed ledger keeps its cover index: absent, a cover search no ball holds is the whole search",
        g.cover_present as u64,
    )?;
    for (name, help, v) in [
        ("cover_index_builds", "cover indices built from nothing since the process started", g.cover.builds),
        (
            "cover_index_unheard_drops",
            "cover indices dropped for a write they did not hear (an epoch boundary's decay among them)",
            g.cover.unheard,
        ),
        (
            "cover_index_budget_drops",
            "cover indices dropped for a relabel past its budget: a write that flipped a whole region's reach",
            g.cover.overflows,
        ),
        ("cover_index_answered", "cover searches the index answered", g.cover.guided),
        ("cover_index_declined", "cover searches the index declined, today's search answering", g.cover.declined),
    ] {
        ConstCounter::new(v).encode(e.encode_descriptor(name, help, None, MetricType::Counter)?)?;
    }
    ConstCounter::new(g.exclusions).encode(e.encode_descriptor(
        "proposer_exclusions",
        "envelopes this node's proposer left out of a block since the process started: applied, each would have \
         left a state the audit refuses",
        None,
        MetricType::Counter,
    )?)?;
    family(
        e,
        (
            "store_written_bytes",
            "bytes this process has written to each file of the store: frames, snapshots, the undecided cache, \
             and the copies a compaction makes",
            "file",
            true,
        ),
        &[
            ("wal", g.store.wal),
            ("certificates", g.store.certificates),
            ("snapshot", g.store.snapshot),
            ("undecided", g.store.undecided),
            ("compact", g.store.compact),
        ],
    )?;
    ConstCounter::new(g.store.block_payload).encode(e.encode_descriptor(
        "store_block_bytes",
        "payload bytes of the blocks appended to the log: write amplification is the bytes written over these",
        None,
        MetricType::Counter,
    )?)?;
    let tables = |pick: fn(&crate::serve::Table) -> u64| -> Vec<(&str, u64)> {
        g.limiters.iter().map(|(name, t)| (*name, pick(t))).collect()
    };
    family(
        e,
        ("limiter_buckets", "buckets a rate limiter's table holds, by table", "table", false),
        &tables(|t| t.held as u64),
    )?;
    family(
        e,
        ("limiter_buckets_max", "the most buckets a rate limiter's table holds, by table", "table", false),
        &tables(|t| t.max as u64),
    )?;
    family(
        e,
        (
            "limiter_full_refusals",
            "keys a rate limiter's table turned away because every bucket it held was mid-throttle, by table",
            "table",
            true,
        ),
        &tables(|t| t.refused_full),
    )?;
    let open: Vec<&crate::serve::CorridorGauge> = g
        .corridors
        .iter()
        .filter(|c| edet_state::corridor::path_safe(&c.partner))
        .collect();
    let in_flight: Vec<(&str, u64)> = open.iter().map(|c| (c.partner.as_str(), c.sends_in_flight as u64)).collect();
    family(
        e,
        ("corridor_sends_in_flight", "this ledger's sends neither settled nor lost, by partner", "partner", false),
        &in_flight,
    )?;
    let read: Vec<(&crate::serve::CorridorGauge, crate::corridor::LineRead)> =
        open.iter().filter_map(|c| c.line.map(|line| (*c, line))).collect();
    let ages: Vec<(&str, u64)> = read
        .iter()
        .map(|(c, line)| (c.partner.as_str(), now.saturating_duration_since(line.at).as_secs()))
        .collect();
    family(
        e,
        (
            "corridor_line_age_seconds",
            "seconds since this node's corridor service last read the partner's line with evidence that counted, \
             by partner",
            "partner",
            false,
        ),
        &ages,
    )?;
    let unhandled: Vec<(&str, u64)> = read
        .iter()
        .map(|(c, line)| (c.partner.as_str(), line.next_send.saturating_sub(c.handled)))
        .collect();
    family(
        e,
        (
            "corridor_unhandled_sends",
            "the partner's sends its line held at that read that this ledger has not handled, by partner",
            "partner",
            false,
        ),
        &unhandled,
    )
}
