//! **A federation under a steady load for as long as it is asked to run, and
//! what it holds when it stops.** Every other harness here runs for minutes.
//! A table that grows by an entry a transaction, a stream that keeps a number
//! it should have forgotten, a buffer that is never given back: none shows in
//! a harness that ends before it matters, and each is a validator that stops a
//! day or a month in. This one keeps four validators committing a load of
//! valid signed transactions, and their members reading as wallets read, for
//! `EDET_SOAK_SECS` seconds, reads every validator's metrics page
//! (`--metrics`) once a minute, and at the end holds what it read to what the
//! code promises.
//!
//! **Run by hand, never in `just ci`** (`#[ignore]`):
//!
//!   just soak HOURS='1'
//!
//! which is `EDET_SOAK_SECS=3600` over a release build, the binary a validator
//! runs. `EDET_SOAK_TX_MS` is the pause between two transactions.
//!
//! **The load cannot run the ledger out of anything.** Each round is a
//! purchase and its mirror between two neighbours (`common::load`), so what is
//! owed is back to nothing after it. The purchase is bonded on the lower of the
//! two, three members bear one pair each, and a bond holds its bearer's
//! headroom until the epoch after the one it was charged in, and an epoch is a
//! day of the wall clock: at two transactions a second a bearer's headroom is
//! spent in about two hours, and the rest of the day is refused at the door
//! (`ET-BND-001`). So the pace is the run's (`BondBudget`): by default the
//! fastest, from `FASTEST`, at which no bearer holds more than `BOND_SHARE` of
//! its headroom over the run, read off the chain (500 ms for an hour, about
//! 11.5 s for a day); an `EDET_SOAK_TX_MS` that would hold more than all of it
//! is refused before the load starts. It is checked, not assumed: the load
//! tallies the outcome of every transaction (committed, rejected and why,
//! refused at the door, lost), and the run fails if it committed less than
//! nine in ten of what it submitted, or the last fifth of it did.
//!
//! **The reads are a wallet's** (`common::load::Readers`): each of the four
//! dev members signs a read every `READ_EVERY`, the pace of a wallet on
//! screen, of its pending requests, its own record or the parameters, at each
//! validator in turn, and opens the sealed answer with its key. With the
//! outcomes the load reads back, signed as founder 0, every read the run makes
//! is signed: one entry in the replay store of the node that took it until its
//! window closes, charged to the member's own read budget.
//!
//! **What is read each minute**, per validator, into a CSV whose path is
//! printed (the scratch directory, kept): the ledger's height, the process's
//! resident bytes, its malloc arenas and trims, the tables a validator keeps bounded
//! (`edet_outcomes` against `serve::OUTCOME_CAP`, `edet_mempool_seen` against
//! `mempool::SEEN_CAP`, `edet_viewer_seen`, the member read budgets
//! `edet_limiter_buckets{table="member_read"}`, `edet_engine_stream_sequences`),
//! and the bytes the store has written to each of its files and the payload
//! bytes of the blocks among them.
//!
//! **What is asserted at the end:**
//!   - every table within its cap at every reading, and a table that the
//!     transactions committed must have filled does reach its cap, so the gauge
//!     is reading a table and not a constant;
//!   - every signed read answered and opened; the replay store holding entries
//!     while the members read, and none once nobody has read for two windows
//!     (`2 × serve::TIMESTAMP_SKEW_SECS`, the longest an entry the node admits
//!     may live), so a node at rest holds nothing; and the member read budgets
//!     never more than the members who read;
//!   - the node trimmed its malloc arenas between every two readings
//!     (`edet_process_malloc_trims_total` rose), so the memory measured is what
//!     it keeps once it has handed back what its arenas hold free
//!     (`engine_node::spawn_malloc_trim`), and not what an environment set;
//!   - the resident set over the second half of the run grew by less than
//!     `RSS_GROWTH_PERCENT` of its size at the middle (and `RSS_GROWTH_FLOOR`
//!     bytes, so a small process is not held to its noise);
//!   - the four agreed at every height the polls caught and at every height
//!     two stores hold, none exited or logged a halt, and the stall rule of
//!     `common::Budget` held throughout;
//!   - the load committed nine in ten of what it submitted, over the run and
//!     over its last fifth;
//!   - **write amplification is reported** (the bytes the store wrote over the
//!     payload bytes of the blocks), by file and in all.
//!
//! The metrics `edet_process_resident_bytes` is Linux's, and
//! `edet_process_malloc_arenas` and `edet_process_malloc_trims_total` are
//! glibc's: on another system each is absent and its assertion is skipped,
//! saying so.
//!
//! Consensus ports 29160–29163, clients 7735–7738, metrics 29410–29413.
#![cfg(feature = "malachite")]

use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant};

mod common;
use common::load::{neighbours, Load, Readers};
use common::{
    compare_stores, fail_stop_lines, heights, http_get, read_status, run_cli_env, scratch_on_disk, spawn_env, Budget,
    Watch,
};

const NODES: usize = 4;
const CONSENSUS: u16 = 29160;
const METRICS: u16 = 29410;
const CLIENT: u16 = 7735;
/// A reading every minute.
const SCRAPE_EVERY: Duration = Duration::from_secs(60);
/// The resident set may grow by this share of what it was at the middle of the
/// run, over the second half, and by at least `RSS_GROWTH_FLOOR` bytes.
const RSS_GROWTH_PERCENT: u64 = 10;
const RSS_GROWTH_FLOOR: u64 = 16 << 20;
/// The shortest the second half of a run can be and still say anything about
/// growth: a run shorter than this reports and asserts none of it.
const RSS_MIN_SECS: u64 = 600;
/// The fastest pace the load is given: two transactions a second.
const FASTEST: Duration = Duration::from_millis(500);
/// The share of a bearer's bond headroom the default pace may hold at once.
const BOND_SHARE: f64 = 0.5;
/// How often each member reads: a wallet on screen polls every 1.5 s
/// (`POLL_MS`, `ui/wallet/src/lib/node.ts`).
const READ_EVERY: Duration = Duration::from_millis(1500);

/// **What a bearer's bonds come to over a run, and the pace that keeps them
/// within its headroom.** The first purchase of a round is bonded on the lower
/// member of its pair (`common::load`), one round of a pair every `2 × every ×
/// pairs`; a bond holds `bond_unit` of its bearer's headroom until
/// `bond_release_epochs` epochs after the one it was charged in, so a bearer
/// holds at the most the bonds of `window_secs`, the shorter of the run and
/// that many epochs. The headroom is the least live seed among the bearers (a
/// founder writes against what the ceremony seated, `State::bond_headroom`),
/// and the free allowance is left out of it: what it spares is margin.
struct BondBudget {
    window_secs: f64,
    unit: f64,
    pairs: f64,
    headroom: f64,
}

impl BondBudget {
    /// Read off a validator's `/params` and its bearers' `/member` views.
    fn read(port: u16, secs: u64, pairs: &[(u8, u8)]) -> BondBudget {
        let json = |path: &str| -> serde_json::Value {
            let (status, body) = http_get(port, path).unwrap_or_else(|e| panic!("{path}: {e}"));
            assert!(status.contains("200"), "{path}: {status}");
            serde_json::from_str(&body).unwrap_or_else(|e| panic!("{path}: {e}: {body}"))
        };
        let params = json("/params");
        let number = |key: &str| params[key].as_f64().unwrap_or_else(|| panic!("/params has no {key}: {params}"));
        let window_secs = (secs as f64).min(number("bond_release_epochs") * number("epoch_secs"));
        let headroom = pairs
            .iter()
            .map(|&(a, b)| {
                let member = json(&format!("/member/{}", a.min(b)));
                member["seed"]["live"]
                    .as_f64()
                    .unwrap_or_else(|| panic!("member {} has no live seed: {member}", a.min(b)))
            })
            .fold(f64::INFINITY, f64::min);
        BondBudget { window_secs, unit: number("bond_unit"), pairs: pairs.len() as f64, headroom }
    }

    /// What one bearer holds at the most at a pace of `every`.
    fn held(&self, every: Duration) -> f64 {
        self.window_secs / (2.0 * every.as_secs_f64() * self.pairs) * self.unit
    }

    /// The fastest pace, from `FASTEST`, at which a bearer holds no more than
    /// `share` of its headroom.
    fn pace(&self, share: f64) -> Duration {
        let every = self.window_secs * self.unit / (2.0 * self.pairs * share * self.headroom);
        Duration::from_millis((every * 1000.0).ceil() as u64).max(FASTEST)
    }
}

/// What a validator's page said at one reading.
#[derive(Debug, Clone, Default)]
struct Reading {
    at: u64,
    node: usize,
    height: u64,
    rss: Option<u64>,
    arenas: Option<u64>,
    trims: Option<u64>,
    outcomes: u64,
    mempool_seen: u64,
    viewer_seen: u64,
    member_read: u64,
    stream_sequences: u64,
    /// The bytes written to `wal`, `certificates`, `snapshot`, `undecided`,
    /// `compact`.
    written: [u64; 5],
    block_bytes: u64,
}

const FILES: [&str; 5] = ["wal", "certificates", "snapshot", "undecided", "compact"];

impl Reading {
    fn written_total(&self) -> u64 {
        self.written.iter().sum()
    }

    fn csv(&self) -> String {
        let [wal, certs, snapshot, undecided, compact] = self.written;
        format!(
            "{},{},{},{},{},{},{},{},{},{},{},{wal},{certs},{snapshot},{undecided},{compact},{}",
            self.at,
            self.node,
            self.height,
            self.rss.map_or(String::new(), |v| v.to_string()),
            self.arenas.map_or(String::new(), |v| v.to_string()),
            self.trims.map_or(String::new(), |v| v.to_string()),
            self.outcomes,
            self.mempool_seen,
            self.viewer_seen,
            self.member_read,
            self.stream_sequences,
            self.block_bytes
        )
    }
}

const CSV_HEADER: &str =
    "secs,node,height,rss_bytes,malloc_arenas,malloc_trims,outcomes,mempool_seen,viewer_seen,member_read,stream_sequences,\
                          wal_bytes,certificates_bytes,snapshot_bytes,undecided_bytes,compact_bytes,block_bytes";

/// The value of a family's line on a page, optionally by one label.
fn value(page: &str, name: &str, label: Option<(&str, &str)>) -> Option<u64> {
    page.lines()
        .filter(|l| l.starts_with(&format!("{name}{{")) && l.contains("moniker="))
        .find(|l| label.is_none_or(|(k, v)| l.contains(&format!("{k}=\"{v}\""))))
        .and_then(|l| l.rsplit(' ').next())
        .and_then(|v| v.parse::<f64>().ok())
        .map(|v| v as u64)
}

fn scrape(node: usize, at: u64) -> Result<Reading, String> {
    let (status, page) = http_get(METRICS + node as u16, "/metrics").map_err(|e| format!("node {node}: {e}"))?;
    if !status.contains("200") {
        return Err(format!("node {node}: {status}"));
    }
    let need =
        |name: &str| value(&page, name, None).ok_or_else(|| format!("node {node}'s page has no {name}:\n{page}"));
    let mut written = [0u64; 5];
    for (slot, file) in written.iter_mut().zip(FILES) {
        *slot = value(&page, "edet_store_written_bytes_total", Some(("file", file)))
            .ok_or_else(|| format!("node {node}'s page has no written bytes for {file}"))?;
    }
    Ok(Reading {
        at,
        node,
        height: need("edet_ledger_height")?,
        rss: value(&page, "edet_process_resident_bytes", None),
        arenas: value(&page, "edet_process_malloc_arenas", None),
        trims: value(&page, "edet_process_malloc_trims_total", None),
        outcomes: need("edet_outcomes")?,
        mempool_seen: need("edet_mempool_seen")?,
        viewer_seen: need("edet_viewer_seen")?,
        member_read: value(&page, "edet_limiter_buckets", Some(("table", "member_read")))
            .ok_or_else(|| format!("node {node}'s page has no member read budgets"))?,
        stream_sequences: need("edet_engine_stream_sequences")?,
        written,
        block_bytes: need("edet_store_block_bytes_total")?,
    })
}

fn soak_secs() -> u64 {
    std::env::var("EDET_SOAK_SECS").ok().and_then(|v| v.parse().ok()).unwrap_or(600)
}

fn mib(bytes: u64) -> String {
    format!("{:.1} MiB", bytes as f64 / (1u64 << 20) as f64)
}

/// **Four validators under a steady load hold their tables to their caps and
/// their memory flat, and the store's write amplification is read.**
///
/// Mutations that bite: let the outcome table keep every outcome (drop the
/// eviction at `OUTCOME_CAP`), and a run long enough to commit more than half
/// the cap in transactions ends with `the outcome table held ..., past its cap`;
/// hold 64 KiB for ever for every transaction a block carries, and a run of ten
/// minutes ends with a resident set that grew over its second half by many times
/// what is allowed. (Both at `EDET_SOAK_TX_MS=60`, ten transactions a second:
/// the default pace fills the tables in the hour.) Drop the trim thread
/// (`engine_node::spawn_malloc_trim`) and no reading counts a trim, and the run
/// ends on it. Let `replay::SeenSignatures::prune` forget nothing, and the
/// readings at rest end it on the signed reads every node still holds.
#[test]
#[ignore = "runs for EDET_SOAK_SECS: `just soak`, not in CI"]
fn a_federation_under_load_holds_its_tables_and_memory() {
    let secs = soak_secs();
    let asked = std::env::var("EDET_SOAK_TX_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .map(Duration::from_millis);
    let home = scratch_on_disk("malachite-soak");
    run_cli_env(
        &["malachite", "testnet", "--home", home.to_str().unwrap(), "--nodes", &NODES.to_string()],
        &[("EDET_CONSENSUS_BASE_PORT", CONSENSUS.to_string()), ("EDET_METRICS_BASE_PORT", METRICS.to_string())],
    );
    let ports: Vec<u16> = (0..NODES as u16).map(|i| CLIENT + i).collect();
    let peers = ports
        .iter()
        .map(|p| format!("http://127.0.0.1:{p}"))
        .collect::<Vec<_>>()
        .join(",");
    let live: Vec<usize> = (0..NODES).collect();
    let mut cluster = spawn_env(
        &home,
        &live,
        |i| {
            vec![
                "--client-port".into(),
                ports[i].to_string(),
                "--client-peers".into(),
                peers.clone(),
                "--metrics".into(),
            ]
        },
        &[],
    );
    let mut watch = Watch::new(&home, &live, Budget::STALL);
    watch
        .run_until(Duration::from_secs(300), |home, live| {
            live.iter().all(|&i| read_status(home, i).is_some_and(|s| s.height >= 5))
        })
        .unwrap_or_else(|why| panic!("the cluster never reached height 5: {why}"));
    {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("a runtime");
        rt.block_on(async {
            let client = common::client();
            common::await_health(&client, &ports, Duration::from_secs(120)).await;
            common::await_epoch_settled(&client, ports[0], Duration::from_secs(240)).await;
        });
    }

    let pairs = neighbours(NODES as u8);
    let budget = BondBudget::read(ports[0], secs, &pairs);
    let every = match asked {
        Some(every) => {
            assert!(
                budget.held(every) <= budget.headroom,
                "EDET_SOAK_TX_MS={} would hold {:.0} in bonds on one member, past its headroom of {:.0}: the load \
                 would be refused at the door until the epoch turns. {} ms keeps it to {:.0}",
                every.as_millis(),
                budget.held(every),
                budget.headroom,
                budget.pace(BOND_SHARE).as_millis(),
                budget.held(budget.pace(BOND_SHARE)),
            );
            every
        }
        None => budget.pace(BOND_SHARE),
    };

    let csv_path = home.join("soak.csv");
    let mut csv = std::fs::File::create(&csv_path).expect("the CSV");
    writeln!(csv, "{CSV_HEADER}").expect("header");
    eprintln!(
        "soak: {secs} s, a transaction every {every:?}: a bearer holds at the most {:.0} in bonds of a headroom of \
         {:.0}; readings in {}",
        budget.held(every),
        budget.headroom,
        csv_path.display()
    );

    let load = Load::start(ports.clone(), pairs, every, 1_000_000);
    let readers = Readers::start(ports.clone(), (0..NODES as u8).collect(), READ_EVERY);
    let started = Instant::now();
    let mut readings: Vec<Reading> = Vec::new();
    let mut next = started;
    // What the load had submitted and seen committed when the last fifth of
    // the run began.
    let mut fifth: Option<(u64, u64)> = None;
    loop {
        watch
            .run_for(Duration::from_secs(1))
            .unwrap_or_else(|why| panic!("the federation stopped committing after {:?}: {why}", started.elapsed()));
        let done = started.elapsed() >= Duration::from_secs(secs);
        if Instant::now() >= next || done {
            next += SCRAPE_EVERY;
            let at = started.elapsed().as_secs();
            for node in 0..NODES {
                let reading = scrape(node, at).unwrap_or_else(|why| panic!("{why}"));
                writeln!(csv, "{}", reading.csv()).expect("a row");
                readings.push(reading);
            }
            csv.flush().expect("flush");
            let (submitted, _, ok, rejected, lost) = load.stats.counts();
            let refused = load.stats.not_queued.load(std::sync::atomic::Ordering::Relaxed);
            let (opened, not_opened) = {
                let (opened, refused, unopened, unanswered) = readers.stats.counts();
                (opened, refused + unopened + unanswered)
            };
            if fifth.is_none() && at * 5 >= secs * 4 {
                fifth = Some((submitted, ok));
            }
            let last = &readings[readings.len() - NODES..];
            eprintln!(
                "soak: {at:>6} s  heights {:?}  rss {}  arenas {}  outcomes {:?}  seen {:?}  viewer {:?}  streams {:?}  \
                 load {ok}/{submitted} committed, {rejected} rejected, {refused} refused, {lost} lost  reads \
                 {opened} opened, {not_opened} not",
                last.iter().map(|r| r.height).collect::<Vec<_>>(),
                last.iter().map(|r| r.rss.map_or("-".into(), mib)).collect::<Vec<_>>().join(" "),
                last.iter()
                    .map(|r| r.arenas.map_or("-".into(), |a| a.to_string()))
                    .collect::<Vec<_>>()
                    .join(" "),
                last.iter().map(|r| r.outcomes).collect::<Vec<_>>(),
                last.iter().map(|r| r.mempool_seen).collect::<Vec<_>>(),
                last.iter().map(|r| r.viewer_seen).collect::<Vec<_>>(),
                last.iter().map(|r| r.stream_sequences).collect::<Vec<_>>(),
            );
        }
        if done {
            break;
        }
    }
    let (submitted, queued, ok, rejected, lost) = load.stats.counts();
    let codes = load.stats.codes_line();
    drop(load);
    eprintln!("soak: load {submitted} submitted, {queued} queued, {ok} committed, {rejected} rejected, {lost} lost; codes: {codes}");
    let (opened, read_refused, unopened, unanswered) = readers.stats.counts();
    let read_why = readers.stats.why_line();
    drop(readers);
    eprintln!(
        "soak: reads {opened} opened, {read_refused} refused, {unopened} not opened, {unanswered} unanswered; not \
         opened: {read_why}"
    );

    // ---- at rest ---------------------------------------------------------
    // Nobody reads from here. An entry of the replay store lives until its
    // timestamp plus the skew, and a timestamp the node admits is at most the
    // skew ahead of its clock: two skews and the chain's next block (which
    // prunes) after the last read, the store holds nothing.
    let rest = Duration::from_secs(2 * edet_node::serve::TIMESTAMP_SKEW_SECS + 10);
    watch
        .run_for(rest)
        .unwrap_or_else(|why| panic!("the federation stopped committing at rest: {why}"));
    let at = started.elapsed().as_secs();
    let resting: Vec<Reading> = (0..NODES)
        .map(|node| scrape(node, at).unwrap_or_else(|why| panic!("{why}")))
        .collect();
    for reading in &resting {
        writeln!(csv, "{}", reading.csv()).expect("a row");
    }
    csv.flush().expect("flush");
    eprintln!(
        "soak: at rest {} s after the last read: viewer seen {:?}, member read budgets {:?}",
        rest.as_secs(),
        resting.iter().map(|r| r.viewer_seen).collect::<Vec<_>>(),
        resting.iter().map(|r| r.member_read).collect::<Vec<_>>()
    );

    // Everything from here is read and reported before any of it is judged: a
    // run of hours that fails on its load or its memory has still measured its
    // tables, its write amplification and its stores, and says so.
    let mut failures: Vec<String> = Vec::new();

    // ---- agreement, liveness, no halt ------------------------------------
    if let Some(split) = watch.seen.disagreement() {
        failures.push(format!("the validators disagreed: {split:?}"));
    }
    if !cluster.exited().is_empty() {
        failures.push(format!("a node exited: {:?}", cluster.exited()));
    }
    for &i in &live {
        let stops = fail_stop_lines(&home, i);
        if !stops.is_empty() {
            failures.push(format!("node {i} stopped: {stops:?}"));
        }
    }

    // ---- the load ----------------------------------------------------------
    if ok * 10 < submitted * 9 || ok == 0 {
        failures.push(format!(
            "the load committed {ok} of {submitted} (rejected {rejected}, lost {lost}; codes: {codes}): it ran out of \
             something"
        ));
    }
    // And it was still committing at the end: the last fifth of the run, where
    // a bond or an allowance spent over hours would show.
    let (late_submitted, late_ok) = fifth.map_or((0, 0), |(s, o)| (submitted - s, ok - o));
    eprintln!("soak: the last fifth: {late_ok} of {late_submitted} committed");
    if late_submitted >= 60 && late_ok * 10 < late_submitted * 9 {
        failures.push(format!(
            "the last fifth of the run committed {late_ok} of {late_submitted} (codes: {codes}): it ran out of something"
        ));
    }

    // ---- the reads ---------------------------------------------------------
    // A wallet's pace is far inside a member's read budget, so a read refused
    // or not opened is the node's doing. A read never answered on loopback is
    // the box, at most one in a thousand.
    if opened == 0 {
        failures.push("no signed read was opened".to_string());
    }
    if read_refused + unopened > 0 {
        failures.push(format!(
            "{read_refused} signed reads refused and {unopened} not opened, of {opened} opened: {read_why}"
        ));
    }
    if unanswered * 1000 > opened {
        failures.push(format!("{unanswered} signed reads unanswered, of {opened} opened: {read_why}"));
    }
    // The store held what the members read while they read, so the gauge reads
    // the store; and it forgot all of it once nobody read.
    if readings.iter().all(|r| r.viewer_seen == 0) {
        failures.push("the replay store held nothing at any reading while the members read".to_string());
    }
    for r in resting.iter().filter(|r| r.viewer_seen != 0) {
        failures.push(format!(
            "node {} held {} signed reads {} s after the last one, past every window",
            r.node,
            r.viewer_seen,
            rest.as_secs()
        ));
    }
    // A read budget a member, never more than the members who read: the four
    // readers, founder 0 among them for the outcomes.
    let member_read = readings.iter().chain(&resting).map(|r| r.member_read).max().unwrap_or(0);
    if member_read > NODES as u64 {
        failures.push(format!("a node held {member_read} member read budgets for {NODES} members reading"));
    }

    // ---- the tables ------------------------------------------------------
    let outcome_cap = edet_node::serve::OUTCOME_CAP as u64;
    let seen_cap = edet_node::mempool::SEEN_CAP as u64;
    let streams_bound = edet_node::engine_malachite::honest_stream_sequences_bound(NODES);
    let max = |pick: fn(&Reading) -> u64| readings.iter().map(pick).max().unwrap_or(0);
    let (outcomes, seen, viewer, streams) =
        (max(|r| r.outcomes), max(|r| r.mempool_seen), max(|r| r.viewer_seen), max(|r| r.stream_sequences));
    eprintln!(
        "soak: tables, most at any reading: outcomes {outcomes} of {outcome_cap}, mempool seen {seen} of {seen_cap}, \
         viewer seen {viewer}, stream sequences {streams} of {streams_bound}"
    );
    if outcomes > outcome_cap {
        failures.push(format!("the outcome table held {outcomes}, past its cap of {outcome_cap}"));
    }
    if seen > seen_cap {
        failures.push(format!("the mempool's seen set held {seen}, past its cap of {seen_cap}"));
    }
    if streams > streams_bound {
        failures.push(format!(
            "the engine kept {streams} stream sequences, past the {streams_bound} an honest peer's streams can hold"
        ));
    }
    // A table the committed transactions must have filled is full: the gauge
    // reads a table, and the cap is the thing that bounded it. Two keys an
    // outcome, one hash a transaction; a margin for the transactions the load
    // has not yet counted.
    if ok * 2 > outcome_cap + 200 && outcomes != outcome_cap {
        failures.push(format!("{ok} transactions committed, and the outcome table reached {outcomes}, not its cap"));
    }
    if ok > seen_cap + 100 && seen != seen_cap {
        failures.push(format!("{ok} transactions committed, and the mempool's seen set reached {seen}, not its cap"));
    }

    // ---- memory ----------------------------------------------------------
    // A trim between every two readings a minute apart, the thread sleeping
    // `engine_node::MALLOC_TRIM_EVERY` (30 s) between two: the resident set
    // read below is what the node keeps once its arenas handed back what
    // they hold free.
    if cfg!(all(target_os = "linux", target_env = "gnu")) {
        for node in 0..NODES {
            let mine: Vec<&Reading> = readings.iter().filter(|r| r.node == node).collect();
            for pair in mine.windows(2) {
                let (a, b) = (pair[0], pair[1]);
                if b.at.saturating_sub(a.at) >= 55 && b.trims <= a.trims {
                    failures.push(format!(
                        "node {node} counted {:?} malloc trims at {} s and {:?} at {} s: no trim between them",
                        a.trims, a.at, b.trims, b.at
                    ));
                }
            }
        }
    } else {
        eprintln!("soak: no malloc trims on this system (edet_process_malloc_trims_total is glibc's): not asserted");
    }
    if secs < RSS_MIN_SECS {
        eprintln!("soak: {secs} s is under {RSS_MIN_SECS}: the resident set is reported and not asserted");
    }
    for node in 0..NODES {
        let mine: Vec<&Reading> = readings.iter().filter(|r| r.node == node).collect();
        let at = |t: u64| mine.iter().min_by_key(|r| r.at.abs_diff(t)).copied().expect("a reading");
        let (first, mid, last) = (at(0), at(secs / 2), mine[mine.len() - 1]);
        let (Some(a), Some(b), Some(c)) = (first.rss, mid.rss, last.rss) else {
            eprintln!("soak: node {node}: no resident set on this system (edet_process_resident_bytes is Linux's)");
            continue;
        };
        eprintln!(
            "soak: node {node}: resident start {} ({} s), mid {} ({} s), end {} ({} s); height {} -> {}",
            mib(a),
            first.at,
            mib(b),
            mid.at,
            mib(c),
            last.at,
            first.height,
            last.height
        );
        if secs >= RSS_MIN_SECS {
            let allowed = (b * RSS_GROWTH_PERCENT / 100).max(RSS_GROWTH_FLOOR);
            let grew = c.saturating_sub(b);
            if grew > allowed {
                failures.push(format!(
                    "node {node}'s resident set grew {} over the second half ({} to {}), past the {} allowed",
                    mib(grew),
                    mib(b),
                    mib(c),
                    mib(allowed)
                ));
            }
        }
    }

    // ---- write amplification ---------------------------------------------
    let finals: Vec<&Reading> = (0..NODES).filter_map(|n| readings.iter().rfind(|r| r.node == n)).collect();
    let (written, blocks): (u64, u64) =
        (finals.iter().map(|r| r.written_total()).sum(), finals.iter().map(|r| r.block_bytes).sum());
    if blocks == 0 {
        failures.push("no block payload was counted".to_string());
    }
    for (slot, file) in FILES.iter().enumerate() {
        let bytes: u64 = finals.iter().map(|r| r.written[slot]).sum();
        eprintln!(
            "soak: store wrote {} to {file}: {:.2}x the blocks' payload",
            mib(bytes),
            bytes as f64 / blocks as f64
        );
    }
    eprintln!(
        "soak: write amplification {:.2}x: {} written for {} of block payload, over four validators",
        written as f64 / blocks.max(1) as f64,
        mib(written),
        mib(blocks)
    );
    if written < blocks {
        failures.push("the store wrote less than the blocks it holds".to_string());
    }

    // ---- the stores ------------------------------------------------------
    let tops = heights(&home, &live);
    drop(cluster);
    match compare_stores(&home, &live) {
        Ok(compared) => {
            eprintln!("soak: tops {tops:?}; {compared} heights held by two or more stores, all byte for byte equal");
            if compared == 0 {
                failures.push("no height was held by two stores".to_string());
            }
        }
        Err(split) => failures.push(format!("the stores disagree: {split}")),
    }
    print_path(&csv_path);
    assert!(failures.is_empty(), "the soak failed on:\n{}", failures.join("\n"));
}

fn print_path(csv: &Path) {
    eprintln!("soak: readings kept in {}", csv.display());
}
