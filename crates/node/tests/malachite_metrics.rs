//! **Metrics are off until asked for, answer on loopback alone, and name what
//! the engine exports and what the node keeps.**
//!
//! `--metrics` serves the engine's Prometheus text at `/metrics` on
//! `127.0.0.1:--metrics-port` (the port `init` wrote into `config.toml` where
//! none is named). Without it nothing listens; a port that is no port, or that
//! another listener of the same process holds, is refused before the node
//! boots; the page is anonymous and the address is never anything but
//! loopback.
//!
//!   cargo nextest run -p edet-node --features malachite --test malachite_metrics
//!
//! Consensus ports 28650–28652 and 29150, metrics 29950–29952 and 29404,
//! client 7600; clear of every other engine harness.
#![cfg(feature = "malachite")]

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::time::{Duration, Instant};

mod common;
use common::{await_height, bin, node_log, run_cli_env, scratch, spawn_with, Budget};

const CONSENSUS: u16 = 28650;
const METRICS: u16 = 29950;
const CLIENT: u16 = 7600;

fn testnet(name: &str, consensus: u16, metrics: u16) -> std::path::PathBuf {
    let home = scratch(name);
    run_cli_env(
        &["malachite", "testnet", "--home", home.to_str().unwrap(), "--nodes", "1"],
        &[("EDET_CONSENSUS_BASE_PORT", consensus.to_string()), ("EDET_METRICS_BASE_PORT", metrics.to_string())],
    );
    home
}

/// One anonymous GET, raw: the status line and the body.
fn get(port: u16, path: &str) -> std::io::Result<(String, String)> {
    let addr: SocketAddr = ([127, 0, 0, 1], port).into();
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(2))?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    write!(stream, "GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")?;
    let mut raw = String::new();
    stream.read_to_string(&mut raw)?;
    let (head, body) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
    Ok((head.lines().next().unwrap_or("").to_string(), body.to_string()))
}

/// Every local address this process's host listens on at `port`, as the
/// kernel lists them.
fn listeners(port: u16) -> Vec<String> {
    let mut found = Vec::new();
    for table in ["/proc/net/tcp", "/proc/net/tcp6"] {
        let Ok(raw) = std::fs::read_to_string(table) else { continue };
        for line in raw.lines().skip(1) {
            let mut cols = line.split_whitespace();
            let (_, local, _, state) = (cols.next(), cols.next(), cols.next(), cols.next());
            if let (Some(local), Some("0A")) = (local, state) {
                if let Some((addr, p)) = local.split_once(':') {
                    if u16::from_str_radix(p, 16) == Ok(port) {
                        found.push(addr.to_string());
                    }
                }
            }
        }
    }
    found
}

/// `edet-node` with `args`, which must exit non-zero on its own: what it said
/// on stderr. A node that boots instead is killed after a minute and the test
/// fails, rather than waiting on it for ever.
fn run_cli_refused(args: &[&str]) -> String {
    let mut child = std::process::Command::new(bin())
        .args(args)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn edet-node");
    let until = Instant::now() + Duration::from_secs(60);
    loop {
        match child.try_wait().expect("wait") {
            Some(status) => {
                let mut said = String::new();
                child.stderr.take().expect("piped").read_to_string(&mut said).expect("stderr");
                assert!(!status.success(), "`edet-node {}` was expected to be refused", args.join(" "));
                return said;
            }
            None if Instant::now() > until => {
                let _ = child.kill();
                let _ = child.wait();
                panic!("`edet-node {}` booted instead of being refused", args.join(" "));
            }
            None => std::thread::sleep(Duration::from_millis(100)),
        }
    }
}

fn await_page(port: u16, budget: Duration) -> (String, String) {
    let until = Instant::now() + budget;
    loop {
        match get(port, "/metrics") {
            Ok(page) => return page,
            Err(e) if Instant::now() > until => panic!("nothing answered on 127.0.0.1:{port} within {budget:?}: {e}"),
            Err(_) => std::thread::sleep(Duration::from_millis(200)),
        }
    }
}

/// **`--metrics` serves the engine's gauges and the node's own on loopback,
/// and only there.**
///
/// A single validator commits; with `--metrics` the page answers 200 with the
/// engine's exposition (the consensus height, round and peer gauges the
/// runbook names, and the equivocation evidence it says to alert on, at zero
/// on a validator nobody equivocates to) and, under the same `moniker`, the
/// node's (`edet_`: the
/// ledger's height at least the height awaited, not halted, its tip's age,
/// the pools and the limiters' tables), and the kernel lists the listener on
/// the loopback address and on no other. Any other path is 404.
///
/// Mutation that bites: ignore the flag (serve nothing), bind the listener to
/// every interface (`0.0.0.0`), or register no node gauges.
#[test]
fn metrics_answer_on_loopback_when_asked_for() {
    let home = testnet("malachite-metrics", CONSENSUS, METRICS);
    let node = spawn_with(&home, &[0], |_| vec!["--metrics".to_string()]);
    await_height(&home, &[0], 3, Budget::within(120)).unwrap_or_else(|why| panic!("one validator commits: {why}"));
    let (status, body) = await_page(METRICS, Duration::from_secs(20));
    assert!(status.contains("200"), "the page answers: {status}\n{}", node_log(&home, 0));
    for gauge in [
        "malachitebft_core_consensus_height",
        "malachitebft_core_consensus_round",
        "malachitebft_core_consensus_connected_peers",
        "malachitebft_core_consensus_node_safety_failure",
    ] {
        assert!(body.contains(gauge), "the exposition carries {gauge}:\n{body}");
    }
    let value = |name: &str| -> Option<u64> {
        body.lines()
            .find(|l| l.starts_with(&format!("{name}{{")) && l.contains("moniker="))
            .and_then(|l| l.rsplit(' ').next())
            .and_then(|v| v.parse().ok())
    };
    // What the engine counts of the evidence it hands the application at each
    // finalization, which the application keeps none of.
    for counter in [
        "malachitebft_core_consensus_equivocation_votes_total",
        "malachitebft_core_consensus_equivocation_proposals_total",
    ] {
        assert_eq!(value(counter), Some(0), "the exposition carries {counter}, at zero:\n{body}");
    }
    let height = value("edet_ledger_height").unwrap_or_else(|| panic!("the node's height is on the page:\n{body}"));
    assert!(height >= 3, "the ledger's height is what it committed: {height}");
    assert_eq!(value("edet_ledger_halted"), Some(0), "not halted:\n{body}");
    for gauge in [
        "edet_ledger_tip_age_seconds",
        "edet_ledger_generations_total",
        "edet_mempool_transactions",
        "edet_pending_entries",
    ] {
        assert!(value(gauge).is_some(), "the exposition carries {gauge}:\n{body}");
    }
    assert!(
        body.lines()
            .any(|l| l.starts_with("edet_limiter_buckets_max{") && l.contains("table=\"read\"")),
        "the limiters' tables are on the page:\n{body}"
    );
    let (missing, _) = get(METRICS, "/elsewhere").expect("a second request");
    assert!(missing.contains("404"), "only /metrics is served: {missing}");
    assert_eq!(
        listeners(METRICS),
        vec!["0100007F".to_string()],
        "the listener is on 127.0.0.1 alone (as the kernel lists it)"
    );
    drop(node);
    let _ = std::fs::remove_dir_all(&home);
}

/// **Off by default: a node started without the flag listens on no metrics
/// port, whatever `config.toml` carries for it.**
///
/// Mutation that bites: serve whenever the port is configured.
#[test]
fn metrics_are_off_without_the_flag() {
    let home = testnet("malachite-metrics-off", CONSENSUS + 1, METRICS + 1);
    let node = spawn_with(&home, &[0], |_| Vec::new());
    await_height(&home, &[0], 3, Budget::within(120)).unwrap_or_else(|why| panic!("one validator commits: {why}"));
    assert!(get(METRICS + 1, "/metrics").is_err(), "nothing answers where metrics were not asked for");
    assert!(listeners(METRICS + 1).is_empty(), "nothing listens there");
    drop(node);
    let _ = std::fs::remove_dir_all(&home);
}

/// **`--metrics-port` is validated before the node boots.** A port that is no
/// port, one the client API holds, a flag without `--metrics`, and a bad
/// `init` port are each refused naming the flag.
///
/// Mutation that bites: drop the range check (the port would be bound blind
/// or panic), or drop the client-port comparison.
#[test]
fn a_metrics_port_that_is_no_port_is_refused() {
    let home = testnet("malachite-metrics-port", CONSENSUS + 2, METRICS + 2);
    let h = home.to_str().unwrap();
    for bad in ["0", "70000", "-1", "http"] {
        let said = run_cli_refused(&["malachite", "--home", h, "--index", "0", "--metrics", "--metrics-port", bad]);
        assert!(said.contains("--metrics-port"), "{bad}: the refusal names the flag: {said}");
    }
    let client = CLIENT.to_string();
    let said = run_cli_refused(&[
        "malachite",
        "--home",
        h,
        "--index",
        "0",
        "--metrics",
        "--metrics-port",
        &client,
        "--client-port",
        &client,
    ]);
    assert!(said.contains("--metrics-port") && said.contains("--client-port"), "one port, two listeners: {said}");
    let said =
        run_cli_refused(&["malachite", "--home", h, "--index", "0", "--metrics-port", &(METRICS + 2).to_string()]);
    assert!(said.contains("--metrics-port") && said.contains("--metrics"), "a port without the flag: {said}");
    let _ = std::fs::remove_dir_all(&home);
}

/// Where `init` writes the port: the same range.
#[test]
fn init_refuses_a_metrics_port_that_is_no_port() {
    let home = scratch("malachite-metrics-init");
    let said = run_cli_refused(&[
        "malachite",
        "init",
        "--home",
        Path::new(&home).to_str().unwrap(),
        "--genesis",
        "/nonexistent/genesis.json",
        "--key",
        "/nonexistent/key.json",
        "--listen",
        "/ip4/0.0.0.0/tcp/28659",
        "--metrics-port",
        "70000",
    ]);
    assert!(said.contains("--metrics-port"), "the refusal names the flag: {said}");
    let _ = std::fs::remove_dir_all(&home);
}

/// The value of a family's line on the node's page, optionally by one label.
fn family_value(page: &str, name: &str, label: Option<(&str, &str)>) -> Option<u64> {
    page.lines()
        .filter(|l| l.starts_with(&format!("{name}{{")) && l.contains("moniker="))
        .find(|l| label.is_none_or(|(k, v)| l.contains(&format!("{k}=\"{v}\""))))
        .and_then(|l| l.rsplit(' ').next())
        .and_then(|v| v.parse::<f64>().ok())
        .map(|v| v as u64)
}

const STORE_FILES: [&str; 5] = ["wal", "certificates", "snapshot", "undecided", "compact"];

/// **The page names the process's memory, the tables a node keeps bounded and
/// what its store has written, and the writes rise with the commits.**
///
/// One validator, snapshots every two blocks and its log kept to four, blocks
/// not paced: so a few seconds are enough for every file the store writes to
/// be written. Asked for: each new name served under the node's moniker
/// (`edet_process_resident_bytes` above zero where the system has `/proc`,
/// absent where it has not; `edet_process_malloc_arenas` and
/// `edet_process_malloc_trims_total` where the allocator is glibc's, absent
/// where it is not, and the trims counted as the node makes them; `edet_engine_stream_sequences`, `edet_outcomes`,
/// `edet_mempool_seen`, `edet_viewer_seen`; `edet_store_written_bytes_total`
/// for each of the five files and `edet_store_block_bytes_total`); between two
/// scrapes with commits between them the bytes written to the block log, to
/// the certificates, to the snapshots and to the undecided cache all rise, and
/// the payload bytes of the blocks with them; and a compaction having run, the
/// bytes it copied are counted. What the tables hold on a node nobody reads or
/// submits to is nothing.
///
/// Mutation that bites: make a gauge a constant (the block log's written bytes
/// zero, the resident set a fixed figure) and the rise, or the figure above
/// zero, is not there; drop a family from `encode_gauges` and its name is not
/// served; drop the trim thread (`engine_node::spawn_malloc_trim`) and no
/// trim is ever counted.
#[test]
fn the_page_names_memory_tables_and_the_bytes_the_store_writes_and_they_rise() {
    const CONSENSUS_NEW: u16 = 29150;
    const METRICS_NEW: u16 = 29404;
    let home = testnet("malachite-metrics-written", CONSENSUS_NEW, METRICS_NEW);
    let node = common::spawn_env(
        &home,
        &[0],
        |_| vec!["--metrics".to_string()],
        &[
            ("EDET_SNAPSHOT_INTERVAL", "2".to_string()),
            ("EDET_PRUNE_MARGIN_BLOCKS", "4".to_string()),
            ("EDET_EMPTY_BLOCK_MS", "0".to_string()),
            ("EDET_MALLOC_TRIM_MS", "100".to_string()),
        ],
    );
    await_height(&home, &[0], 3, Budget::within(120)).unwrap_or_else(|why| panic!("one validator commits: {why}"));
    let scrape = |what: &str| -> String {
        let (status, body) = await_page(METRICS_NEW, Duration::from_secs(20));
        assert!(status.contains("200"), "{what}: the page answers: {status}");
        body
    };
    let first = scrape("first");
    let at = common::read_status(&home, 0).map_or(0, |s| s.height);
    await_height(&home, &[0], at + 6, Budget::within(120))
        .unwrap_or_else(|why| panic!("and goes on committing: {why}"));
    let second = scrape("second");

    for name in [
        "edet_engine_stream_sequences",
        "edet_outcomes",
        "edet_mempool_seen",
        "edet_viewer_seen",
        "edet_store_block_bytes_total",
    ] {
        assert!(family_value(&second, name, None).is_some(), "the page serves {name}:\n{second}");
    }
    for file in STORE_FILES {
        assert!(
            family_value(&second, "edet_store_written_bytes_total", Some(("file", file))).is_some(),
            "the page serves the bytes written to {file}:\n{second}"
        );
    }
    match family_value(&second, "edet_process_resident_bytes", None) {
        Some(resident) => {
            assert!(cfg!(target_os = "linux"), "a resident set is served only where /proc/self/statm is read");
            assert!(resident > 0, "a running node has a resident set: {resident}");
        }
        None => assert!(!cfg!(target_os = "linux"), "Linux serves the resident set:\n{second}"),
    }
    let glibc = cfg!(all(target_os = "linux", target_env = "gnu"));
    match family_value(&second, "edet_process_malloc_arenas", None) {
        Some(arenas) => {
            assert!(glibc, "the arenas are counted only where glibc's malloc_info is read");
            assert!(arenas >= 1, "a running node allocates from an arena: {arenas}");
        }
        None => assert!(!glibc, "glibc serves the arena count:\n{second}"),
    }
    for name in ["edet_outcomes", "edet_mempool_seen", "edet_viewer_seen"] {
        assert_eq!(family_value(&second, name, None), Some(0), "{name}: a node nobody submits to holds nothing");
    }

    let written = |page: &str, file: &str| {
        family_value(page, "edet_store_written_bytes_total", Some(("file", file))).expect("a written family")
    };
    for file in ["wal", "certificates", "snapshot", "undecided"] {
        assert!(
            written(&second, file) > written(&first, file),
            "{file}: the bytes written rose with the commits ({} then {})",
            written(&first, file),
            written(&second, file)
        );
    }
    let blocks = |page: &str| family_value(page, "edet_store_block_bytes_total", None).expect("the blocks' payload");
    assert!(
        blocks(&second) > blocks(&first),
        "and so did the blocks' payload ({} then {})",
        blocks(&first),
        blocks(&second)
    );
    assert!(
        written(&second, "wal") >= blocks(&second),
        "a frame is its payload and more: {} written for {} of payload",
        written(&second, "wal"),
        blocks(&second)
    );

    // A compaction has run once the log is past its margin and a quarter of it
    // is dead, and its copies are counted.
    let mut page = second;
    let until = Instant::now() + Duration::from_secs(90);
    while written(&page, "compact") == 0 {
        assert!(Instant::now() < until, "no compaction was counted in ninety seconds:\n{page}");
        std::thread::sleep(Duration::from_millis(500));
        page = scrape("waiting for a compaction");
    }
    // The arenas are trimmed as the node runs, every 100 ms here: counted, or
    // absent off glibc.
    let trims = |page: &str| family_value(page, "edet_process_malloc_trims_total", None);
    if glibc {
        let until = Instant::now() + Duration::from_secs(60);
        while trims(&page).unwrap_or(0) < 2 {
            assert!(Instant::now() < until, "no two malloc trims were counted in sixty seconds:\n{page}");
            std::thread::sleep(Duration::from_millis(200));
            page = scrape("waiting for a trim");
        }
    } else {
        assert_eq!(trims(&page), None, "a trim is counted only where glibc's malloc_trim is called");
    }
    eprintln!(
        "metrics: resident {:?} bytes, {:?} malloc arenas, {:?} trims; written {} -> {}",
        family_value(&page, "edet_process_resident_bytes", None),
        family_value(&page, "edet_process_malloc_arenas", None),
        trims(&page),
        STORE_FILES.map(|f| format!("{f} {}", written(&first, f))).join(", "),
        STORE_FILES.map(|f| format!("{f} {}", written(&page, f))).join(", "),
    );
    eprintln!(
        "metrics: block payload {} -> {}, amplification {:.1}x",
        blocks(&first),
        blocks(&page),
        STORE_FILES.iter().map(|f| written(&page, f)).sum::<u64>() as f64 / blocks(&page) as f64
    );
    drop(node);
    let _ = std::fs::remove_dir_all(&home);
}
