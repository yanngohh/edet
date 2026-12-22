//! Tests of the node bootstrap: peers, genesis, the home, the gauges and the process
//! limits.

use std::fs;
use std::path::PathBuf;

use ed25519_dalek::{SigningKey, VerifyingKey};
use malachitebft_app_channel::app::config::{DiscoveryConfig, MetricsConfig};
use multiaddr::{Multiaddr, PeerId};

use edet_state::state::DEV_ROOT_SALT;
use edet_state::State;

use crate::engine_context::{EdetAddress, EdetContext, EdetSigningProvider};

use super::app::{
    consensus_outcome, descriptor_plan, descriptors_needed, halted_by_a_panic, refuse_harness_overrides, ClientApi,
    EdetApp, DESCRIPTOR_RESERVE, HARNESS_OVERRIDES,
};
use super::genesis::{
    check_founding_validators_seed, check_seed_total, dev_seed_members, genesis_state, genesis_state_for,
    genesis_warnings, is_dev_chain, refuse_published_dev_keys, seed_concentration_warning, EdetGenesis,
    EdetGenesisEntry, EdetGenesisSeedMember, EdetPrivateKeyFile, EdetRecovery, GENESIS_KEYS,
};
use super::home::{
    check_protocol_stamp, protocol_stamp_path, read_protocol_stamp, refuse_permissive_key_file, write_private_key,
    write_protocol_stamp,
};
use super::identity::{check_against_ledger, drop_staged_claimed_elsewhere, resolve_member};
use super::init::{add_peer, init_home, keygen, keygen_proving, parse_member_address, write_testnet};
use super::metrics::{encode_gauges, malloc_arenas, metrics_listener, parse_metrics_port, NodeGauges, Process};
use super::peers::{
    admitted_peers, crowded_addresses, peer_id_in, peer_id_of_public, peer_id_of_secret, resolve_peer_names,
    split_by_dialer,
};
use super::{consensus_base_port, make_config, EdetConfig};

/// **The node's gauges read as the page serves them** (`encode_gauges`):
/// every family under `edet_`, a counter named `_total`, the tip's age
/// and a line's read against the clocks handed in, the unhandled sends
/// those the partner's line names past what this ledger handled, a
/// corridor whose line was never read said only by what the ledger holds,
/// and a partner no label can carry left off. A node gone says nothing.
///
/// Mutations that bite: drop a family from `encode_gauges`, count the
/// unhandled sends from zero, or read a line's age off the tip's clock.
#[test]
fn the_nodes_gauges_read_as_the_page_serves_them() {
    use malachitebft_app_channel::app::metrics::prometheus::collector::Collector;
    use malachitebft_app_channel::app::metrics::prometheus::encoding::{text::encode, DescriptorEncoder};
    use malachitebft_app_channel::app::metrics::prometheus::registry::Registry;

    #[derive(Debug)]
    struct Fixed(crate::serve::Gauges, u64, std::time::Instant, Process);
    impl Collector for Fixed {
        fn encode(&self, encoder: DescriptorEncoder) -> std::fmt::Result {
            encode_gauges(&self.0, self.1, self.2, self.3, encoder)
        }
    }
    let page = |collector: Box<dyn Collector>| {
        let mut registry = Registry::default();
        registry.sub_registry_with_prefix("edet").register_collector(collector);
        let mut text = String::new();
        encode(&mut text, &registry).expect("the page encodes");
        text
    };
    let now = std::time::Instant::now();
    let corridor = |partner: &str, sends_in_flight, handled, line| crate::serve::CorridorGauge {
        partner: partner.to_string(),
        sends_in_flight,
        handled,
        line,
    };
    let read = crate::corridor::LineRead { next_send: 13, at: now - std::time::Duration::from_secs(30) };
    let gauges = crate::serve::Gauges {
        height: 42,
        history_floor: 9,
        tip_secs: 1_000,
        generation: 7,
        halted: false,
        mempool: 3,
        pending: 2,
        limiters: vec![("read", crate::serve::Table { held: 5, max: 10_000, refused_full: 9 })],
        outcomes: 11,
        mempool_seen: 12,
        exclusions: 15,
        viewer_seen: 13,
        stream_sequences: 14,
        store: crate::store::Written {
            wal: 100,
            certificates: 200,
            snapshot: 300,
            undecided: 400,
            compact: 500,
            block_payload: 60,
        },
        corridors: vec![
            corridor("edet-lan-b", 4, 10, Some(read)),
            corridor("edet-lan-c", 0, 0, None),
            corridor("a b", 1, 0, Some(read)),
        ],
        cover_present: true,
        cover: edet_state::state::CoverCounts { builds: 16, unheard: 17, overflows: 18, guided: 19, declined: 20 },
    };
    let process = Process { resident: Some(123_456), arenas: Some(35), trims: Some(4) };
    let text = page(Box::new(Fixed(gauges.clone(), 1_005, now, process)));
    for line in [
        "edet_ledger_height 42",
        "edet_ledger_history_floor 9",
        "edet_ledger_tip_age_seconds 5",
        "edet_ledger_generations_total 7",
        "edet_ledger_halted 0",
        "edet_mempool_transactions 3",
        "edet_pending_entries 2",
        "edet_process_resident_bytes 123456",
        "edet_process_malloc_arenas 35",
        "edet_process_malloc_trims_total 4",
        "edet_engine_stream_sequences 14",
        "edet_outcomes 11",
        "edet_mempool_seen 12",
        "edet_proposer_exclusions_total 15",
        "edet_cover_index_present 1",
        "edet_cover_index_builds_total 16",
        "edet_cover_index_unheard_drops_total 17",
        "edet_cover_index_budget_drops_total 18",
        "edet_cover_index_answered_total 19",
        "edet_cover_index_declined_total 20",
        "edet_viewer_seen 13",
        "edet_store_written_bytes_total{file=\"wal\"} 100",
        "edet_store_written_bytes_total{file=\"certificates\"} 200",
        "edet_store_written_bytes_total{file=\"snapshot\"} 300",
        "edet_store_written_bytes_total{file=\"undecided\"} 400",
        "edet_store_written_bytes_total{file=\"compact\"} 500",
        "edet_store_block_bytes_total 60",
        "edet_limiter_buckets{table=\"read\"} 5",
        "edet_limiter_buckets_max{table=\"read\"} 10000",
        "edet_limiter_full_refusals_total{table=\"read\"} 9",
        "edet_corridor_sends_in_flight{partner=\"edet-lan-b\"} 4",
        "edet_corridor_sends_in_flight{partner=\"edet-lan-c\"} 0",
        "edet_corridor_line_age_seconds{partner=\"edet-lan-b\"} 30",
        "edet_corridor_unhandled_sends{partner=\"edet-lan-b\"} 3",
    ] {
        assert!(text.lines().any(|l| l == line), "{line:?} is on the page:\n{text}");
    }
    assert!(!text.contains("partner=\"edet-lan-c\"} 30") && !text.contains("unhandled_sends{partner=\"edet-lan-c\""));
    assert!(!text.contains("partner=\"a b\""), "a partner no label carries is left off:\n{text}");

    let quiet = crate::serve::Gauges { corridors: Vec::new(), ..gauges };
    let text = page(Box::new(Fixed(quiet, 999, now, Process::default())));
    assert!(!text.contains("process_resident_bytes"), "no resident set to read, none said:\n{text}");
    assert!(!text.contains("process_malloc_arenas"), "no arenas to count, none said:\n{text}");
    assert!(!text.contains("process_malloc_trims"), "no trims to count, none said:\n{text}");
    assert!(text.contains("edet_ledger_tip_age_seconds 0"), "a tip dated ahead of this clock is no age:\n{text}");
    assert!(!text.contains("corridor"), "no corridor, no corridor family:\n{text}");
    let gone = page(Box::new(NodeGauges(Box::new(|| None))));
    assert!(!gone.contains("edet_"), "a node gone says nothing:\n{gone}");
}

/// **The arenas are counted off glibc's own report**: a thread's first
/// allocation takes an arena of its own while the limit allows, and a test
/// binary sets none, so eight threads allocating together leave more than
/// one; elsewhere there is no report and no figure.
///
/// Mutation that bites: answer a constant one, or count a tag the report
/// does not write.
#[test]
fn the_arenas_are_counted_off_the_allocators_report() {
    if !cfg!(all(target_os = "linux", target_env = "gnu")) {
        assert_eq!(malloc_arenas(), None, "nothing to read off glibc");
        return;
    }
    let gate = std::sync::Arc::new(std::sync::Barrier::new(8));
    let held: Vec<_> = (0..8)
        .map(|_| {
            let gate = gate.clone();
            std::thread::spawn(move || {
                gate.wait();
                let blocks: Vec<Vec<u8>> = (0..256).map(|i| vec![1u8; 512 + i]).collect();
                gate.wait();
                blocks.len()
            })
        })
        .collect();
    for t in held {
        assert_eq!(t.join().expect("a thread"), 256);
    }
    let arenas = malloc_arenas().expect("glibc reports its arenas");
    assert!(arenas >= 2, "eight threads allocating at once, no limit set, took arenas of their own: {arenas}");
}

/// **The metrics page is off unless asked for, and only ever loopback.**
///
/// Mutation that bites: serve whenever the config carries a port, take the
/// config's address as it stands, or drop the `taken` comparison.
#[test]
fn the_metrics_page_is_off_unless_asked_and_loopback_alone() {
    let off = MetricsConfig { enabled: false, listen_addr: "127.0.0.1:29500".parse().unwrap() };
    assert_eq!(metrics_listener(false, None, &off, &[]), Ok(None), "off by default");
    assert!(metrics_listener(false, Some(29501), &off, &[]).is_err(), "a port for a page nobody asked for");
    assert_eq!(
        metrics_listener(true, None, &off, &[]),
        Ok(Some("127.0.0.1:29500".parse().unwrap())),
        "the config's port"
    );
    assert_eq!(
        metrics_listener(true, Some(29501), &off, &[]),
        Ok(Some("127.0.0.1:29501".parse().unwrap())),
        "the flag's port"
    );
    let open = MetricsConfig { enabled: true, listen_addr: "127.0.0.1:29502".parse().unwrap() };
    assert_eq!(metrics_listener(false, None, &open, &[]), Ok(Some("127.0.0.1:29502".parse().unwrap())));
    let wide = MetricsConfig { enabled: false, listen_addr: "0.0.0.0:29500".parse().unwrap() };
    assert!(metrics_listener(true, None, &wide, &[]).is_err(), "never an interface beyond loopback");
    assert_eq!(metrics_listener(false, None, &wide, &[]), Ok(None), "and off stays off");
    let held = metrics_listener(true, Some(7001), &off, &[("--client-port", Some(7001))]).unwrap_err();
    assert!(held.contains("--client-port"), "{held}");
    for bad in ["0", "65536", "-1", "x", ""] {
        assert!(parse_metrics_port(bad).unwrap_err().contains("--metrics-port"), "{bad}");
    }
    assert_eq!(parse_metrics_port("65535"), Ok(65535));
}

fn genesis(chain_id: &str, root_salt: Option<[u8; 32]>) -> EdetGenesis {
    let validators: Vec<EdetGenesisEntry> = (0..3u64)
        .map(|i| EdetGenesisEntry {
            address: EdetAddress(i),
            public_key: [i as u8 + 1; 32],
            consensus_key: Some([0xC0 | (i as u8 + 1); 32]),
            voting_power: 1,
            consensus_proof: None,
        })
        .collect();
    EdetGenesis {
        seed_members: dev_seed_members(&validators),
        validators,
        chain_id: chain_id.to_string(),
        root_salt,
        min_validators: None,
        seal_amounts: None,
        term: None,
        allow_blocking_power: false,

        recovery: None,
    }
}

/// **A genesis names a consensus key only as its holder proved it, where
/// it carries the proof**: four founders each with the key's signature
/// over this chain and the member's address load; the proof is hex in the
/// file and reads back the same; a genesis without one loads too (one
/// written before the proofs were asked stays bootable) and writes no
/// field for it; a proof signed for another chain, for another member or
/// by another key is refused by name, and so is a proof beside no key.
///
/// Mutation that bites: drop the check from `genesis_state`; every wrong
/// proof loads.
#[test]
fn a_genesis_proof_is_checked_wherever_it_is_carried() {
    use edet_state::possession::prove_consensus_key;
    const CHAIN: &str = "edet-proving";
    let secret = |i: u64| [0x50 + i as u8; 32];
    let entry = |i: u64| {
        let public_key = crate::block::pubkey_of(&[0x10 + i as u8; 32]);
        let address = State::address_of(CHAIN, &public_key);
        EdetGenesisEntry {
            address: EdetAddress(i),
            public_key,
            consensus_key: Some(crate::block::pubkey_of(&secret(i))),
            voting_power: 1,
            consensus_proof: Some(prove_consensus_key(&secret(i), CHAIN, &address)),
        }
    };
    let mut g = genesis(CHAIN, Some([7; 32]));
    g.validators = (0..4).map(entry).collect();
    g.seed_members = dev_seed_members(&g.validators);
    genesis_state(&g).expect("every key proved by its holder");

    let json = serde_json::to_value(&g).expect("json");
    assert_eq!(json["validators"][0]["consensus_proof"].as_str().map(str::len), Some(128), "hex in the file");
    let back: EdetGenesis = serde_json::from_value(json).expect("reads back");
    assert_eq!(back.validators[0].consensus_proof, g.validators[0].consensus_proof);

    let mut unproved = g.clone();
    unproved.validators[1].consensus_proof = None;
    genesis_state(&unproved).expect("a genesis written before the proofs were asked stays bootable");
    assert!(serde_json::to_value(&unproved).expect("json")["validators"][1]
        .get("consensus_proof")
        .is_none());

    let address = |i: usize| State::address_of(CHAIN, &g.validators[i].public_key);
    for (what, proof) in [
        ("another chain", prove_consensus_key(&secret(1), "edet-elsewhere", &address(1))),
        ("another member", prove_consensus_key(&secret(1), CHAIN, &address(2))),
        ("another key", prove_consensus_key(&secret(9), CHAIN, &address(1))),
    ] {
        let mut wrong = g.clone();
        wrong.validators[1].consensus_proof = Some(proof);
        let refused = genesis_state(&wrong).expect_err(what).to_string();
        assert!(refused.contains("genesis entry 1") && refused.contains("does not prove"), "{what}: {refused}");
    }
    let mut keyless = g.clone();
    keyless.validators[3].consensus_key = None;
    keyless.validators[3].voting_power = 0;
    let refused = genesis_state(&keyless).expect_err("a proof for no key").to_string();
    assert!(refused.contains("no consensus key"), "{refused}");
}

// ------------------------------------------------ the ceremony ----

/// A fresh directory per call. Tests inside one binary run in PARALLEL by
/// default, so a name derived from the process alone is one directory two
/// probes write different key files into.
fn tempdir() -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "edet-ceremony-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("tmp dir");
    dir
}

/// A genesis naming `n` validators whose consensus keys are the ones in
/// `keys`, so a probe can `init` against a real chain id.
fn federation_genesis(keys: &[[u8; 32]]) -> EdetGenesis {
    let validators: Vec<EdetGenesisEntry> = keys
        .iter()
        .enumerate()
        .map(|(i, k)| EdetGenesisEntry {
            address: EdetAddress(i as u64),
            public_key: [i as u8 + 1; 32],
            consensus_key: Some(*k),
            voting_power: 1,
            consensus_proof: None,
        })
        .collect();
    EdetGenesis {
        seed_members: dev_seed_members(&validators),
        validators,
        chain_id: "edet-federation-probe".to_string(),
        root_salt: Some([9u8; 32]),
        min_validators: None,
        seal_amounts: None,
        term: None,
        allow_blocking_power: false,

        recovery: None,
    }
}

/// A validator that halted on an invariant exits non-zero: the loop's
/// `Err` reaches `main`, which returns it.
#[test]
fn a_halted_consensus_loop_is_a_failed_process() {
    let halted = consensus_outcome(Ok(Err("invariant violated at height 7: I2".to_string())));
    assert!(halted.is_err(), "a fail-stop must reach the exit status, not end the process cleanly");
    assert!(format!("{:?}", halted.unwrap_err()).contains("invariant violated at height 7"));
    assert!(consensus_outcome(Ok(Ok(()))).is_ok(), "a loop whose channel closed ends cleanly");
}

/// **A consensus loop that panicked halts the replica and names the
/// panic**, and the process exits non-zero: a real task's panic, joined,
/// reaches the replica as a halt at the height it was deciding (every
/// read 503) and the error carries what the panic said. Before, it was a
/// `JoinError` with no `HALT:` line and the replica still serving.
///
/// Mutation that bites: drop the `halt_for_panic` call from
/// `halted_by_a_panic`; nothing halts.
#[test]
fn a_consensus_loop_that_panicked_halts_the_replica_and_names_the_panic() {
    let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
    let joined = rt.block_on(async { tokio::spawn(async { panic!("attempt to multiply with overflow") }).await });
    let payload = joined.expect_err("the task panicked").into_panic();
    let mut replica = crate::replica::Replica::new(State::default());
    let why = halted_by_a_panic(&mut replica, payload.as_ref());
    assert!(why.contains("attempt to multiply with overflow"), "{why}");
    let halt = replica.halted().cloned().expect("the replica is halted");
    assert_eq!((halt.cause, halt.height), (crate::replica::HaltCause::Invariant, 1));
    assert!(consensus_outcome(Ok(Err(why))).is_err(), "and the process exits non-zero");
}

/// **A harness override is refused on a release build of a real chain**,
/// naming every one that is set; a debug build or the dev chain honours
/// them, which is where every harness runs. The release binary honoured
/// each on any chain, so a variable left in a validator's environment
/// moved its clock, its pace or the history it kept.
///
/// Mutation that bites: drop the refusal from `refuse_harness_overrides`.
#[test]
fn a_harness_override_is_refused_on_a_release_build_of_a_real_chain() {
    let set =
        |names: &'static [&'static str]| move |name: &str| names.contains(&name).then(|| std::ffi::OsString::from("1"));
    let refused = refuse_harness_overrides("edet-pilot", false, set(&["EDET_CLOCK_SKEW_SECS", "EDET_EMPTY_BLOCK_MS"]))
        .expect_err("a release build of a real chain refuses")
        .to_string();
    assert!(refused.contains("EDET_CLOCK_SKEW_SECS, EDET_EMPTY_BLOCK_MS"), "{refused}");
    let alone = refuse_harness_overrides("edet-pilot", false, set(&["EDET_CONFLICTING_PROPOSALS"]))
        .expect_err("the second-value override is refused on a real chain too")
        .to_string();
    assert!(alone.contains("EDET_CONFLICTING_PROPOSALS"), "named: {alone}");
    for name in HARNESS_OVERRIDES {
        let alone = |n: &str| (n == name).then(|| std::ffi::OsString::from("1"));
        assert!(refuse_harness_overrides("edet-pilot", false, alone).is_err(), "{name} alone");
    }
    assert!(refuse_harness_overrides("edet-pilot", false, set(&[])).is_ok(), "nothing set");
    assert!(refuse_harness_overrides("edet-pilot", true, set(&["EDET_SNAPSHOT_INTERVAL"])).is_ok(), "debug");
    assert!(
        refuse_harness_overrides(crate::block::DEV_CHAIN_ID, false, set(&["EDET_PRUNE_MARGIN_BLOCKS"])).is_ok(),
        "the dev chain"
    );
}

/// A key file is a validator's identity in some chain's genesis. Replacing
/// one silently makes every certificate it signed unverifiable against a
/// validator set it can no longer sign for.
#[test]
fn keygen_refuses_to_overwrite() {
    let dir = tempdir();
    let path = dir.join("priv_validator_key.json");
    keygen(&path).expect("the first one is written");
    let err = keygen(&path).expect_err("the second must refuse").to_string();
    assert!(err.contains("already exists"), "the refusal must say what it found: {err}");
}

/// **`keygen --prove` signs for one member on one chain**: the proof it
/// returns verifies for the key it wrote, for the member address and the
/// chain id it was given and for no other, and the file it wrote is the
/// key the proof is for. An address parses as the wallet shows it, with or
/// without the `0x`.
///
/// Mutation that bites: sign the message without the chain id; the proof
/// verifies on another chain.
#[test]
fn keygen_proving_proves_the_key_it_wrote_for_one_member_on_one_chain() {
    let dir = tempdir();
    let path = dir.join("next_validator_key.json");
    let member = [7u8; 20];
    let (public, proof) = keygen_proving(&path, "edet-chain", &member).expect("a key and its proof");
    let file: EdetPrivateKeyFile = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(crate::block::pubkey_of(&file.secret), public, "the proof is for the key in the file");
    let proves =
        |chain: &str, member: &[u8; 20]| edet_state::possession::consensus_key_proves(&public, chain, member, &proof);
    assert!(proves("edet-chain", &member));
    assert!(!proves("edet-other", &member), "not on another chain");
    assert!(!proves("edet-chain", &[8u8; 20]), "not for another member");
    assert!(keygen_proving(&path, "edet-chain", &member).is_err(), "and it still refuses to overwrite");

    let hex = "07".repeat(20);
    assert_eq!(parse_member_address(&format!("0x{hex}")), Some(member));
    assert_eq!(parse_member_address(&hex), Some(member));
    for bad in ["", "0x", &hex[2..], &format!("{hex}00"), &format!("0x{}zz", &hex[2..])] {
        assert_eq!(parse_member_address(bad), None, "{bad:?}");
    }
}

/// Two `keygen`s are two identities. A constant secret here would make every
/// operator in a federation the same validator, which the genesis would
/// then refuse as a duplicate key — but only if somebody noticed.
#[test]
fn keygen_mints_a_fresh_key_each_time() {
    let dir = tempdir();
    let a = keygen(&dir.join("a.json")).expect("a");
    let b = keygen(&dir.join("b.json")).expect("b");
    assert_ne!(a, b);
}

/// **The whole ceremony, end to end**: two operators mint keys, an author
/// writes a genesis naming both, each operator writes their home, and the
/// node's own loaders read every file back. This is what an operator used
/// to have to hand-write.
#[test]
fn init_writes_a_home_the_node_can_load() {
    let dir = tempdir();
    let keys = [keygen(&dir.join("k0.json")).expect("k0"), keygen(&dir.join("k1.json")).expect("k1")];
    let genesis_file = dir.join("genesis.json");
    fs::write(&genesis_file, serde_json::to_string_pretty(&federation_genesis(&keys)).unwrap()).unwrap();

    let ids = [peer_id_of_public(&keys[0]).unwrap(), peer_id_of_public(&keys[1]).unwrap()];
    for i in 0..2usize {
        init_home(
            &dir.join(format!("node{i}")),
            &genesis_file,
            &dir.join(format!("k{i}.json")),
            &format!("/ip4/0.0.0.0/tcp/{}", 27100 + i),
            &[format!("/ip4/127.0.0.1/tcp/{}/p2p/{}", 27100 + (1 - i), ids[1 - i])],
            None,
            29800 + i,
            false,
            None,
        )
        .expect("init writes a home");
    }

    // Every read the node makes at boot, made here.
    for (i, want) in keys.iter().enumerate() {
        let raw = fs::read_to_string(dir.join(format!("node{i}/config/config.toml"))).unwrap();
        assert!(raw.contains(&ids[1 - i].to_string()), "the config lists the peer whichever side dials: {raw}");
        let app = EdetApp::at(dir.join(format!("node{i}")), None);
        let config = app.load_config().expect("config loads, peers resolve");
        assert!(!config.consensus.p2p.discovery.enabled);
        assert!(config.consensus.p2p.persistent_peers_only, "only a configured peer is let in");
        // The pair keeps one connection: the lower id dials, the other
        // names it by its id alone, which is never dialed.
        let dials = ids[i] < ids[1 - i];
        let got: Vec<String> = config.consensus.p2p.persistent_peers.iter().map(|p| p.to_string()).collect();
        let entry = if dials {
            format!("/ip4/127.0.0.1/tcp/{}/p2p/{}", 27100 + (1 - i), ids[1 - i])
        } else {
            format!("/p2p/{}", ids[1 - i])
        };
        assert_eq!(got, vec![entry], "node {i} dials exactly when its peer id is the lower");
        let genesis = app.load_genesis().expect("genesis loads");
        assert_eq!(genesis.chain_id, "edet-federation-probe");
        let key = app.load_private_key_file().expect("key loads at 0600");
        let public = crate::block::pubkey_of(&key.secret);
        assert_eq!(&public, want, "each home holds its own operator's key");
        assert_eq!(app.get_address(&VerifyingKey::from_bytes(&public).unwrap()), EdetAddress(i as u64));
    }
}

/// The public half `keygen` printed has to actually reach the ceremony,
/// or the home says which member it runs for (`--member`). Without
/// either, `get_address` could only panic at boot; here the message can
/// say which file holds the wrong key.
#[test]
fn init_refuses_a_key_the_genesis_does_not_name() {
    let dir = tempdir();
    let named = keygen(&dir.join("named.json")).expect("named");
    let stranger = dir.join("stranger.json");
    keygen(&stranger).expect("stranger");
    let genesis_file = dir.join("genesis.json");
    fs::write(&genesis_file, serde_json::to_string_pretty(&federation_genesis(&[named])).unwrap()).unwrap();

    let err =
        init_home(&dir.join("node"), &genesis_file, &stranger, "/ip4/0.0.0.0/tcp/27110", &[], None, 29810, false, None)
            .expect_err("must refuse")
            .to_string();
    assert!(err.contains("not one this genesis names"), "the refusal must say what is wrong: {err}");
}

/// A member key on a server is an economic identity on a server, and this
/// is the door it would come through: an operator who put the wrong file
/// in `--key`.
#[test]
fn init_refuses_a_member_key_on_the_host() {
    let dir = tempdir();
    let consensus = keygen(&dir.join("c.json")).expect("c");
    let mut genesis = federation_genesis(&[consensus]);
    // The member key the genesis names, written where a consensus key
    // belongs.
    let member_secret = [42u8; 32];
    genesis.validators[0].public_key = crate::block::pubkey_of(&member_secret);
    let genesis_file = dir.join("genesis.json");
    fs::write(&genesis_file, serde_json::to_string_pretty(&genesis).unwrap()).unwrap();
    let member_file = dir.join("member.json");
    write_private_key(&member_file, member_secret).unwrap();

    let err = init_home(
        &dir.join("node"),
        &genesis_file,
        &member_file,
        "/ip4/0.0.0.0/tcp/27120",
        &[],
        None,
        29820,
        false,
        None,
    )
    .expect_err("must refuse")
    .to_string();
    assert!(err.contains("MEMBER key"), "the refusal must name what it found: {err}");
}

/// A listen address is the interface to bind, which is always a literal.
/// Refused here as well as at boot, because here the message can say that
/// peers may be names and this may not.
#[test]
fn init_refuses_a_dns_listen_address() {
    let dir = tempdir();
    let k = keygen(&dir.join("k.json")).expect("k");
    let genesis_file = dir.join("genesis.json");
    fs::write(&genesis_file, serde_json::to_string_pretty(&federation_genesis(&[k])).unwrap()).unwrap();

    let err = init_home(
        &dir.join("node"),
        &genesis_file,
        &dir.join("k.json"),
        "/dns4/validator.example/tcp/27130",
        &[],
        None,
        29830,
        false,
        None,
    )
    .expect_err("must refuse")
    .to_string();
    assert!(err.contains("listen"), "the refusal must say which address: {err}");
}

/// The dev concessions — the published root salt and the dev-key tripwire
/// — key on the chain id, so a home written against a harness genesis is a
/// home that runs on published keys.
#[test]
fn init_refuses_a_harness_genesis_without_dev() {
    let dir = tempdir();
    let k = keygen(&dir.join("k.json")).expect("k");
    let mut g = federation_genesis(&[k]);
    g.chain_id = crate::block::DEV_CHAIN_ID.to_string();
    let genesis_file = dir.join("genesis.json");
    fs::write(&genesis_file, serde_json::to_string_pretty(&g).unwrap()).unwrap();

    let err = init_home(
        &dir.join("node"),
        &genesis_file,
        &dir.join("k.json"),
        "/ip4/0.0.0.0/tcp/27140",
        &[],
        None,
        29840,
        false,
        None,
    )
    .expect_err("must refuse")
    .to_string();
    assert!(err.contains("harness chain"), "the refusal must say what kind of chain: {err}");
}

/// A peer named by DNS is written through unchanged, because
/// `resolve_peer_names` reads it once at boot. `init` refusing one would
/// make the whole boot-time resolution pointless.
#[test]
fn init_writes_a_named_peer_through_for_boot_to_resolve() {
    let dir = tempdir();
    // Two fixed secrets; the node takes the lower peer id so that it is the
    // side that dials, and the peer's id is the higher.
    let (mine, theirs) = {
        let (a, b) = ([0x51u8; 32], [0x52u8; 32]);
        if peer_id_of_secret(&a) < peer_id_of_secret(&b) {
            (a, b)
        } else {
            (b, a)
        }
    };
    write_private_key(&dir.join("k.json"), mine).expect("k");
    let genesis_file = dir.join("genesis.json");
    let g = federation_genesis(&[crate::block::pubkey_of(&mine), crate::block::pubkey_of(&theirs)]);
    fs::write(&genesis_file, serde_json::to_string_pretty(&g).unwrap()).unwrap();
    let peer = format!("/dns4/localhost/tcp/27151/p2p/{}", peer_id_of_secret(&theirs));
    init_home(
        &dir.join("node"),
        &genesis_file,
        &dir.join("k.json"),
        "/ip4/0.0.0.0/tcp/27150",
        std::slice::from_ref(&peer),
        Some("kept"),
        29850,
        false,
        None,
    )
    .expect("init");

    let raw = fs::read_to_string(dir.join("node/config/config.toml")).unwrap();
    assert!(raw.contains(&peer), "the name is written as given: {raw}");
    let config = EdetApp::at(dir.join("node"), None).load_config().expect("boot resolves it");
    assert_eq!(config.moniker, "kept");
    assert_eq!(
        config.consensus.p2p.persistent_peers[0].to_string(),
        format!("/ip4/127.0.0.1/tcp/27151/p2p/{}", peer_id_of_secret(&theirs))
    );
}

/// `init` refuses a peer id the genesis does not carry: a pasted id that
/// belongs to nobody is a dial the handshake refuses for ever, quietly,
/// and the refusal lists the ids the ceremony did produce.
#[test]
fn init_refuses_a_peer_the_genesis_does_not_name() {
    let dir = tempdir();
    let k = keygen(&dir.join("k.json")).expect("k");
    let genesis_file = dir.join("genesis.json");
    fs::write(&genesis_file, serde_json::to_string_pretty(&federation_genesis(&[k])).unwrap()).unwrap();
    let stranger = peer_id_of_secret(&[0x53u8; 32]);
    let err = init_home(
        &dir.join("node"),
        &genesis_file,
        &dir.join("k.json"),
        "/ip4/0.0.0.0/tcp/27160",
        &[format!("/ip4/127.0.0.1/tcp/27161/p2p/{stranger}")],
        None,
        29860,
        false,
        None,
    )
    .expect_err("must refuse")
    .to_string();
    assert!(err.contains("no genesis validator's"), "the refusal must say what is wrong: {err}");
    assert!(err.contains(&peer_id_of_public(&k).unwrap().to_string()), "and list the ids that exist: {err}");
    assert!(!dir.join("node/config").exists(), "a refused init writes no home");
}

// -------------------------------------------- one dialer per pair ----

/// **Over the whole set, every pair has exactly one dialer.** Sixteen
/// validators, each listing the other fifteen; the rule applied on every
/// side must leave each unordered pair dialed from exactly one end. The
/// property is over PAIRS, and a probe on one node cannot see it.
///
/// Mutation that bites: keep an entry whose id is lower too, or drop the
/// comparison and keep them all. Some pair is then dialed from both ends.
#[test]
fn every_pair_of_validators_has_exactly_one_dialer() {
    const N: usize = 16;
    let ids: Vec<PeerId> = (0..N)
        .map(|i| peer_id_of_secret(&crate::block::dev_consensus_secret(i as u8)))
        .collect();
    let addr = |j: usize| -> Multiaddr {
        format!("/ip4/127.0.0.1/tcp/{}/p2p/{}", 26600 + j, ids[j])
            .parse()
            .expect("a multiaddr")
    };
    let mut dialers = std::collections::HashMap::new();
    for (i, own) in ids.iter().enumerate() {
        let peers: Vec<Multiaddr> = (0..N).filter(|&j| j != i).map(addr).collect();
        let (dials, dialed_by) = split_by_dialer(own, &peers).expect("every entry carries an id");
        assert_eq!(dials.len() + dialed_by.len(), N - 1, "nothing is lost or invented");
        for d in dials {
            let j = (0..N).find(|&j| addr(j) == d).expect("a configured peer");
            *dialers.entry((i.min(j), i.max(j))).or_insert(0) += 1;
        }
    }
    for i in 0..N {
        for j in i + 1..N {
            assert_eq!(dialers.get(&(i, j)).copied().unwrap_or(0), 1, "pair ({i}, {j}) has exactly one dialer");
        }
    }
}

/// **Every node names every peer to the gate, and dials only the ones the
/// rule gives it.** Sixteen validators, each listing the other fifteen:
/// what `admitted_peers` hands the transport names each other id exactly
/// once, an entry carries an address exactly where this node dials, and
/// every other entry is the id alone, `/p2p/<peer id>`, the one form
/// upstream recognises and never dials. Read by upstream's own functions
/// too: the id `peer_id_from_multiaddr` takes from each entry, the
/// `/ip4/A/tcp/P/p2p/ID` this node dials as much as the `/p2p/ID` that
/// dials it, is the one the entry names, which is what the gate admits
/// across a disconnect (`engine_halt::tests::the_peer_gate_admits_every_configured_id_and_refuses_at_its_identity`),
/// and `is_peer_id_only`, which keeps an entry from being dialed, holds
/// exactly for the ids alone.
///
/// Mutation that bites: hand the transport `dials` alone, as before the
/// gate; every dialer is refused by the peer it dials. Hand it every entry
/// whole; every pair is dialed from both ends.
#[test]
fn every_node_names_every_peer_to_the_gate_and_dials_only_the_ones_above_it() {
    use multiaddr::Protocol;
    const N: usize = 16;
    let ids: Vec<PeerId> = (0..N)
        .map(|i| peer_id_of_secret(&crate::block::dev_consensus_secret(i as u8)))
        .collect();
    let addr = |j: usize| -> Multiaddr {
        format!("/ip4/127.0.0.1/tcp/{}/p2p/{}", 26600 + j, ids[j])
            .parse()
            .expect("a multiaddr")
    };
    for (i, own) in ids.iter().enumerate() {
        let peers: Vec<Multiaddr> = (0..N).filter(|&j| j != i).map(addr).collect();
        let (dials, dialed_by) = split_by_dialer(own, &peers).expect("every entry carries an id");
        let handed = admitted_peers(dials.clone(), &dialed_by);
        let named: Vec<PeerId> = handed.iter().filter_map(peer_id_in).collect();
        let mut unique = named.clone();
        unique.sort();
        unique.dedup();
        assert_eq!((named.len(), unique.len()), (N - 1, N - 1), "node {i} names each other id once");
        for entry in &handed {
            let id = peer_id_in(entry).expect("every entry names its peer");
            let addressed = entry.iter().any(|p| !matches!(p, Protocol::P2p(_)));
            assert_eq!(addressed, id > *own, "node {i}: {entry} carries an address exactly where it dials");
            if !addressed {
                assert_eq!(entry.iter().count(), 1, "node {i}: {entry} is the id alone");
            }
            assert_eq!(
                malachitebft_discovery::util::peer_id_from_multiaddr(entry),
                Some(id),
                "node {i}: upstream's gate reads {entry} as the peer it names"
            );
            assert_eq!(
                malachitebft_discovery::util::is_peer_id_only(entry),
                !addressed,
                "node {i}: upstream dials {entry} exactly where this node means to"
            );
        }
    }
}

/// A peer without a `/p2p/<peer id>` cannot be placed on either side of
/// the rule, and dialing it anyway is the two-connection case again.
#[test]
fn a_peer_without_a_peer_id_is_refused() {
    let local = peer_id_of_secret(&crate::block::dev_consensus_secret(0));
    let peers: Vec<Multiaddr> = vec!["/ip4/127.0.0.1/tcp/1".parse().unwrap()];
    let err = split_by_dialer(&local, &peers).expect_err("must refuse").to_string();
    assert!(err.contains("/p2p/"), "the refusal must say what is missing: {err}");
}

/// An entry naming this node is a config copied from another operator;
/// upstream would skip the self-dial silently.
#[test]
fn a_peer_naming_this_node_is_refused() {
    let local = peer_id_of_secret(&crate::block::dev_consensus_secret(0));
    let peers: Vec<Multiaddr> = vec![format!("/ip4/127.0.0.1/tcp/1/p2p/{local}").parse().unwrap()];
    let err = split_by_dialer(&local, &peers).expect_err("must refuse").to_string();
    assert!(err.contains("own peer id"), "{err}");
}

/// The id `keygen` prints from the secret and the id `init` derives from
/// the genesis's public key are one id, or an operator's entry never
/// matches the dial.
#[test]
fn a_secret_and_its_public_key_derive_the_same_peer_id() {
    let secret = crate::block::dev_consensus_secret(7);
    assert_eq!(peer_id_of_secret(&secret), peer_id_of_public(&crate::block::pubkey_of(&secret)).unwrap());
}

/// **A testnet home dials by the rule a ceremony home does.** `make_config`
/// names every peer by id, the file lists all of them, and loading node
/// `i` dials exactly the peers whose id is above its own and names the
/// rest by their id alone, so the gate admits them and nothing dials them.
#[test]
fn a_testnet_home_lists_every_peer_and_dials_the_ones_above_it() {
    let dir = tempdir();
    write_testnet(&dir, 4).expect("a testnet");
    let id = |j: usize| peer_id_of_secret(&crate::block::dev_consensus_secret(j as u8));
    let base = consensus_base_port();
    for i in 0..4usize {
        let raw = fs::read_to_string(dir.join(format!("{i}/config/config.toml"))).unwrap();
        for j in (0..4).filter(|&j| j != i) {
            assert!(raw.contains(&id(j).to_string()), "node {i} lists peer {j} whichever side dials: {raw}");
        }
        let config = EdetApp::at(dir.join(i.to_string()), None).load_config().expect("loads");
        let want: Vec<String> = (0..4)
            .filter(|&j| j != i && id(j) > id(i))
            .map(|j| format!("/ip4/127.0.0.1/tcp/{}/p2p/{}", base + j, id(j)))
            .chain((0..4).filter(|&j| j != i && id(j) < id(i)).map(|j| format!("/p2p/{}", id(j))))
            .collect();
        let got: Vec<String> = config.consensus.p2p.persistent_peers.iter().map(|p| p.to_string()).collect();
        assert_eq!(got, want, "node {i} dials exactly the peers above it and names the rest");
        assert!(config.consensus.p2p.persistent_peers_only);
    }
}

/// **A testnet declares the set its nodes serve.** `write_testnet` returns
/// the fingerprint `just dev` hands each wallet as its declaration
/// (`EDET_VALSET`), and it is the one node 0's genesis state serves at
/// `/network` (`replica::validator_set_of`): a wallet anchored on any other
/// finds no node serving it and confirms nothing.
///
/// Mutation that bites: return the fingerprint of the genesis validators with
/// their power left out of it, or of a set one validator short.
#[test]
fn a_testnet_declares_the_set_its_nodes_serve() {
    let dir = tempdir();
    let declared = write_testnet(&dir, 3).expect("a testnet");
    let genesis = EdetApp::at(dir.join("0"), None).load_genesis().expect("its genesis");
    let state = super::genesis::genesis_state(&genesis).expect("its state");
    let served = crate::attest::set_fingerprint(&crate::replica::validator_set_of(&state));
    assert_eq!(declared, served, "the declared set is the served set");
}

// ------------------------------------------- the consensus port ----

/// **The descriptor limit holds what the node may hold, and is raised
/// only as far as it must.** The default node, its client listener and
/// upstream's transport, needs 2,080 (1,024 client places, 800 the
/// transport's, 256 beside): a soft limit of 1,024 under a hard one of
/// 524,288 is raised to four times what it was asked to cover, a soft
/// limit that covers it is left alone, and a hard limit under it refuses
/// the boot naming `LimitNOFILE`. A node with no client listener needs
/// the transport's and the reserve.
///
/// Mutations that bite: leave the consensus transport out of the sum, or
/// raise past the hard limit.
#[test]
fn the_descriptor_limit_holds_what_the_node_may_hold() {
    let discovery = DiscoveryConfig::default();
    let client = ClientApi::default();
    assert_eq!(client.limits.max_connections, 1024);
    let needed = descriptors_needed(Some(&client), &discovery);
    assert_eq!(needed, 1024 + 800 + DESCRIPTOR_RESERVE);
    assert_eq!(descriptors_needed(None, &discovery), 800 + DESCRIPTOR_RESERVE);
    assert_eq!(descriptor_plan(1024, 524_288, needed), Ok(Some(4 * needed)), "raised past it, with room");
    assert_eq!(descriptor_plan(1024, 4096, needed), Ok(Some(4096)), "raised to the hard limit");
    assert_eq!(descriptor_plan(65_536, 524_288, needed), Ok(None), "a limit that covers it is left alone");
    let refused = descriptor_plan(1024, 2048, needed).expect_err("a hard limit under what it may hold");
    assert!(refused.contains("LimitNOFILE") && refused.contains(&needed.to_string()), "{refused}");
}

/// **The transport keeps upstream's limits and its cap per address.** A
/// home of four validators keeps upstream's fifty places inbound and
/// outbound (four times that of each limit before a peer identifies),
/// five connections an address, no reconnect throttle and no discovery.
///
/// Mutations that bite: size `num_inbound_peers` to the set (thirty-two
/// places fill from seven addresses); set `max_connections_per_ip` to
/// `num_inbound_peers` (a flooder holds fifty from one address).
#[test]
fn the_transport_keeps_upstreams_limits_and_its_cap_per_address() {
    let dir = tempdir();
    write_testnet(&dir, 4).expect("a testnet");
    let upstream = DiscoveryConfig::default();
    for i in 0..4usize {
        let discovery = EdetApp::at(dir.join(i.to_string()), None)
            .load_config()
            .expect("loads")
            .consensus
            .p2p
            .discovery;
        assert_eq!(
            (discovery.num_inbound_peers, discovery.num_outbound_peers),
            (upstream.num_inbound_peers, upstream.num_outbound_peers),
            "node {i}: upstream's places"
        );
        assert_eq!(upstream.num_inbound_peers, 50, "upstream's fifty, which the flood harness reads");
        assert_eq!(discovery.max_connections_per_ip, 5, "node {i}: upstream's cap per address");
        assert_eq!(discovery.ip_throttle_duration, std::time::Duration::ZERO, "node {i}: no reconnect throttle");
        assert!(!discovery.enabled);
    }
}

/// **Peers listed at one address beyond the cap are named**, an IPv4
/// address whole and an IPv6 one by its /64, and an address at the cap is
/// not.
#[test]
fn peers_crowded_at_one_address_beyond_the_cap_are_named() {
    let id = |n: u8| peer_id_of_secret(&[n; 32]);
    let seven: Vec<Multiaddr> = (1..=7u8)
        .map(|n| {
            format!("/ip4/10.0.0.1/tcp/{}/p2p/{}", 26600 + n as u16, id(n))
                .parse()
                .expect("a multiaddr")
        })
        .collect();
    assert_eq!(crowded_addresses(&seven, 5), vec![("10.0.0.1".parse().unwrap(), 7)]);
    assert!(crowded_addresses(&seven[..5], 5).is_empty(), "five at one address is the cap, not above it");
    let v6: Vec<Multiaddr> = (1..=6u8)
        .map(|n| {
            format!("/ip6/2001:db8:0:1::{n}/tcp/26600/p2p/{}", id(n))
                .parse()
                .expect("a multiaddr")
        })
        .collect();
    assert_eq!(
        crowded_addresses(&v6, 5),
        vec![("2001:db8:0:1::".parse().unwrap(), 6)],
        "six hosts of one /64 are one address to upstream"
    );
}

/// **A peer entry says where its validator is, wherever it enters.** At
/// boot (after a name is read), at `init` and at `add-peer`, an entry of
/// the id alone is refused, and an address or a name is not.
///
/// Mutation that bites: drop `refuse_an_entry_without_an_address` from
/// `resolve_peer_names`; the boot reads the entry.
#[test]
fn a_peer_entry_without_an_address_is_refused_at_boot_init_and_add_peer() {
    let id = peer_id_of_secret(&[0x61u8; 32]);

    // At boot: the literal, the name and the id alone.
    let mut c = config_with_peer(&format!("/ip4/127.0.0.1/tcp/26600/p2p/{id}"));
    resolve_peer_names(&mut c).expect("an address is an entry");
    let mut c = config_with_peer(&format!("/ip6/::1/tcp/26600/p2p/{id}"));
    resolve_peer_names(&mut c).expect("an IPv6 address is an entry");
    let mut c = config_with_peer(&format!("/p2p/{id}"));
    let err = resolve_peer_names(&mut c).expect_err("must refuse").to_string();
    assert!(err.contains("carries no /ip4/ or /ip6/ address"), "the refusal says what is missing: {err}");

    // At init: the id alone names no host, a name does.
    let dir = tempdir();
    let (mine, theirs) = {
        let (a, b) = ([0x62u8; 32], [0x63u8; 32]);
        if peer_id_of_secret(&a) < peer_id_of_secret(&b) {
            (a, b)
        } else {
            (b, a)
        }
    };
    write_private_key(&dir.join("k.json"), mine).expect("k");
    let genesis_file = dir.join("genesis.json");
    let g = federation_genesis(&[crate::block::pubkey_of(&mine), crate::block::pubkey_of(&theirs)]);
    fs::write(&genesis_file, serde_json::to_string_pretty(&g).unwrap()).unwrap();
    let init = |peer: String, home: &str| {
        init_home(
            &dir.join(home),
            &genesis_file,
            &dir.join("k.json"),
            "/ip4/0.0.0.0/tcp/27170",
            &[peer],
            None,
            29870,
            false,
            None,
        )
    };
    let theirs_id = peer_id_of_secret(&theirs);
    let err = init(format!("/p2p/{theirs_id}"), "refused")
        .expect_err("must refuse")
        .to_string();
    assert!(err.contains("names no host"), "the refusal says what is missing: {err}");
    assert!(!dir.join("refused/config").exists(), "a refused init writes no home");
    init(format!("/dns4/localhost/tcp/27171/p2p/{theirs_id}"), "named").expect("a name is a host");

    // At add-peer: the same, on a home already written.
    let fifth = peer_id_of_secret(&[0x64u8; 32]);
    let err = add_peer(&dir.join("named"), &format!("/p2p/{fifth}"))
        .expect_err("must refuse")
        .to_string();
    assert!(err.contains("names no host"), "the refusal says what is missing: {err}");
    add_peer(&dir.join("named"), &format!("/ip4/198.51.100.7/tcp/26600/p2p/{fifth}")).expect("an address is an entry");
}

// ----------------------------------------------------- peer names ----

/// A config carrying one persistent peer, so a probe can say what the
/// transport would be handed.
fn config_with_peer(peer: &str) -> EdetConfig {
    let mut c = make_config(0, 2);
    c.consensus.p2p.persistent_peers = vec![peer.parse().expect("a multiaddr")];
    c
}

/// **The transport never dials a name.** This is the property `just
/// audit` carries RUSTSEC-2026-0119 on, and it is a fact about the code
/// rather than about the configurations this repo happens to write.
///
/// Mutation that bites: have `resolve_peer_names` return `Ok(())` before
/// it rewrites anything. The peer reads back as `/dns4/localhost/...` and
/// the name reaches libp2p.
#[test]
fn a_dns_peer_is_resolved_at_boot_and_never_dialed_by_name() {
    let mut c = config_with_peer("/dns4/localhost/tcp/1");
    resolve_peer_names(&mut c).expect("localhost resolves on any machine that has a loopback");
    let peer = c.consensus.p2p.persistent_peers[0].to_string();
    assert_eq!(peer, "/ip4/127.0.0.1/tcp/1", "the name must be gone by the time the transport sees it");
}

/// The trailing `/p2p/<peer id>` is what tells the transport WHO it
/// expects to find at the address, so a rewrite that dropped it would
/// turn an authenticated dial into an anonymous one.
#[test]
fn resolving_a_peer_keeps_every_other_component() {
    let id = "12D3KooWDpJ7As7BWAwRMfu1VU2WCqNjvq387JEYKDBj4kx6nXTN";
    let mut c = config_with_peer(&format!("/dns4/localhost/tcp/26600/p2p/{id}"));
    resolve_peer_names(&mut c).expect("resolves");
    assert_eq!(c.consensus.p2p.persistent_peers[0].to_string(), format!("/ip4/127.0.0.1/tcp/26600/p2p/{id}"));
}

/// A `/dnsaddr/` resolves through a TXT lookup to FURTHER multiaddrs, so
/// there is no `(host, port)` to hand the system resolver and nothing to
/// rewrite. Refused rather than passed through, because passing it
/// through is exactly the case where libp2p resolves it itself.
#[test]
fn a_dnsaddr_peer_is_refused() {
    let mut c = config_with_peer("/dnsaddr/bootstrap.example/tcp/1");
    let err = resolve_peer_names(&mut c).expect_err("must refuse").to_string();
    assert!(err.contains("dnsaddr"), "the refusal must name what it refused: {err}");
}

/// Discovery learns addresses from peers at run time, and a discovered
/// address may be a name — so no boot-time rewrite can reach it.
#[test]
fn discovery_cannot_be_enabled() {
    let mut c = make_config(0, 2);
    c.consensus.p2p.discovery.enabled = true;
    let err = resolve_peer_names(&mut c).expect_err("must refuse").to_string();
    assert!(err.contains("discovery"), "the refusal must name discovery: {err}");
}

/// A name that does not resolve is a node that cannot reach its peer, and
/// saying so at boot is better than a silent half-connected mesh. `.invalid`
/// is reserved by RFC 2606 and resolves nowhere by construction.
#[test]
fn an_unresolvable_name_refuses_to_boot() {
    let mut c = config_with_peer("/dns4/no-such-validator.invalid/tcp/26600");
    let err = resolve_peer_names(&mut c).expect_err("must refuse").to_string();
    assert!(err.contains("no-such-validator.invalid"), "the refusal must name the host: {err}");
}

/// A listen address is an interface to bind rather than an endpoint to
/// reach, and a name is never one.
#[test]
fn a_dns_listen_address_is_refused() {
    let mut c = make_config(0, 2);
    c.consensus.p2p.listen_addr = "/dns4/localhost/tcp/26600".parse().expect("a multiaddr");
    let err = resolve_peer_names(&mut c).expect_err("must refuse").to_string();
    assert!(err.contains("listen address"), "the refusal must say which address: {err}");
}

/// A peer that already names a literal is left exactly as written: this
/// function rewrites names, and every testnet home in the tree is
/// `/ip4/`.
#[test]
fn a_literal_peer_passes_through_untouched() {
    let before = make_config(0, 3);
    let mut after = before.clone();
    resolve_peer_names(&mut after).expect("no name to resolve");
    assert_eq!(before, after);
}

/// The state-root salt is what keeps an inclusion proof from disclosing
/// the records next to the one being proved
/// (the paper's §Implementation). The dev value is
/// published, so a real chain inheriting it would publish that property
/// away — silently, since everything would still agree and every proof
/// would still verify. It has to fail at boot instead.
#[test]
fn a_real_chain_may_not_boot_without_its_own_root_salt() {
    let err = genesis_state(&genesis("edet-pilot", None)).expect_err("must refuse");
    let msg = err.to_string();
    assert!(msg.contains("root_salt"), "the error must name the missing field: {msg}");
    assert!(msg.contains("genesis init"), "and say where one comes from: {msg}");
}

/// **A release build refuses, at every load of a real chain's founding
/// genesis, what `genesis init` refuses** (G3): a file edited after the
/// ceremony to one validator with power, to a floor of one, to a
/// validator at a third of the power the file does not record as chosen,
/// or to a founding validator with no seed founds nothing; the
/// recorded choice founds the third. Four founders at power 1 seeding
/// 1,000 each, what the ceremony writes, found in either build; each
/// edited file founds in a debug build (the corridor harnesses' single
/// validator chains) and on the dev chain.
///
/// Mutation that bites: drop the `check_founding_ceremony` call from
/// `genesis_state_for`; every edited file founds in a release build.
#[test]
fn a_release_build_refuses_a_founding_the_ceremony_would_not_write() {
    let founded = || {
        let mut g = genesis("edet-pilot", Some([7; 32]));
        g.validators = (0..4u64)
            .map(|i| EdetGenesisEntry {
                address: EdetAddress(i),
                public_key: [i as u8 + 1; 32],
                consensus_key: Some([0xC0 | (i as u8 + 1); 32]),
                voting_power: 1,
                consensus_proof: None,
            })
            .collect();
        g.seed_members = g
            .validators
            .iter()
            .map(|v| EdetGenesisSeedMember { address: v.address, seed: 1000.0 })
            .collect();
        g
    };
    genesis_state_for(&founded(), false).expect("what the ceremony writes founds in a release build");
    let refused = |edit: &dyn Fn(&mut EdetGenesis)| {
        let mut g = founded();
        edit(&mut g);
        genesis_state_for(&g, true).expect("a debug build founds it");
        let mut dev = g.clone();
        dev.chain_id = crate::block::DEV_CHAIN_ID.into();
        genesis_state_for(&dev, false).expect("and so does the dev chain");
        genesis_state_for(&g, false)
            .expect_err("a release build refuses it")
            .to_string()
    };
    let why = refused(&|g| (1..4).for_each(|i| g.validators[i].voting_power = 0));
    assert!(why.contains("names 1 validator(s) with voting power") && why.contains("at least 4"), "{why}");
    let why = refused(&|g| g.min_validators = Some(1));
    assert!(why.contains("names min_validators 1"), "{why}");
    let why = refused(&|g| g.validators[0].voting_power = 6);
    assert!(why.contains("validator 0 holds 6 of the 9") && why.contains("--allow-blocking-power"), "{why}");
    let mut chosen = founded();
    chosen.validators[0].voting_power = 6;
    chosen.allow_blocking_power = true;
    genesis_state_for(&chosen, false).expect("the file records the ceremony's choice");
    let json = serde_json::to_value(&chosen).expect("json");
    assert_eq!(json["allow_blocking_power"], true, "written when chosen");
    assert!(
        serde_json::to_value(founded())
            .expect("json")
            .get("allow_blocking_power")
            .is_none(),
        "and only then"
    );
    let why = refused(&|g| g.seed_members.retain(|s| s.address.0 != 3));
    assert!(why.contains("validator 3 has voting power and declares a seed of 0"), "{why}");
}

#[test]
fn a_real_chain_carrying_its_own_salt_boots_with_it() {
    let salt = [7u8; 32];
    let state = genesis_state(&genesis("edet-pilot", Some(salt))).expect("boots");
    assert_eq!(state.root_salt, salt);
}

/// A dev chain falls back: its privacy is already nil (`block::dev_secret`
/// is published), and reproducible roots across runs are worth more there
/// than a secret that would not be one.
#[test]
fn a_dev_chain_falls_back_to_the_published_salt() {
    let state = genesis_state(&genesis("edet-dev", None)).expect("boots");
    assert_eq!(state.root_salt, DEV_ROOT_SALT);
}

/// The presence-vs-value half. The guard above only ever saw the
/// `None` case, so the cheapest way past it — copy a dev genesis, change
/// the chain id, keep the salt — booted a real chain on the published
/// value with everything still agreeing. The field being SET is not the
/// property; the value not being the published one is.
#[test]
fn a_real_chain_may_not_boot_on_the_published_dev_salt() {
    let err = genesis_state(&genesis("edet-pilot", Some(DEV_ROOT_SALT))).expect_err("must refuse");
    let msg = err.to_string();
    assert!(msg.contains("dev root_salt"), "the error must name what is wrong with the value: {msg}");
    assert!(msg.contains("genesis init"), "and say where a real one comes from: {msg}");
}

/// An all-zero salt is an unset field wearing the shape of a set one —
/// the natural result of hand-writing a genesis file or of a serializer
/// default. Refused on every chain, dev included: nothing legitimately
/// produces it.
#[test]
fn an_all_zero_salt_is_refused_as_unset() {
    for chain in ["edet-pilot", "edet-dev"] {
        let err = genesis_state(&genesis(chain, Some([0u8; 32]))).expect_err("must refuse");
        assert!(err.to_string().contains("all-zero"), "chain {chain}: {err}");
    }
}

/// The prefix half. `starts_with("edet-dev")` is true of ordinary
/// real chain ids — a community named "devon", a "development fund" —
/// and treating them as dev chains disables BOTH the salt requirement
/// here and the published-dev-key tripwire in `EdetApp::start`. The test
/// is exact equality, so these are real chains and must supply their own
/// salt.
#[test]
fn a_chain_id_that_merely_begins_with_the_dev_prefix_is_not_a_dev_chain() {
    for chain in ["edet-devon-mutual-credit", "edet-development-fund", "edet-dev-2", "edet-dev "] {
        assert!(!is_dev_chain(chain), "{chain} must not be treated as the harness dev chain");
        let err = genesis_state(&genesis(chain, None)).expect_err("must refuse a real chain with no salt");
        assert!(err.to_string().contains("root_salt"), "chain {chain}: {err}");
    }
    assert!(is_dev_chain(crate::block::DEV_CHAIN_ID), "the one harness chain id must still be exempt");
}

/// The second protection the prefix match silently disabled: a chain
/// merely NAMED like a dev chain kept its published-entropy validator
/// keys, for the life of the chain, with no boot-time complaint. The
/// tripwire fires on exact chain-id equality, so only the harness chain
/// is exempt.
#[test]
fn published_dev_keys_are_refused_on_every_chain_but_the_harness_one() {
    let dev_keyed = |chain: &str| EdetGenesis {
        seed_members: Vec::new(),
        validators: vec![EdetGenesisEntry {
            address: EdetAddress(0),
            public_key: crate::block::pubkey_of(&crate::block::dev_secret(0)),
            consensus_key: Some(crate::block::pubkey_of(&crate::block::dev_consensus_secret(0))),
            voting_power: 1,
            consensus_proof: None,
        }],
        chain_id: chain.to_string(),
        root_salt: Some([9u8; 32]),
        min_validators: None,
        seal_amounts: None,
        term: None,
        allow_blocking_power: false,

        recovery: None,
    };

    refuse_published_dev_keys(&dev_keyed("edet-dev")).expect("the harness chain legitimately uses dev keys");
    for chain in ["edet-devon-mutual-credit", "edet-development-fund", "edet-pilot"] {
        let err = refuse_published_dev_keys(&dev_keyed(chain)).expect_err("must refuse");
        assert!(err.to_string().contains("dev key"), "chain {chain}: {err}");
    }
}

/// The salt has to actually reach the root, or none of the above buys
/// anything: two chains identical but for their salt must not share one.
#[test]
fn the_genesis_salt_reaches_the_state_root() {
    let a = genesis_state(&genesis("edet-pilot", Some([1u8; 32]))).expect("boots");
    let b = genesis_state(&genesis("edet-pilot", Some([2u8; 32]))).expect("boots");
    assert_ne!(
        crate::block::state_hash(&a).expect("root"),
        crate::block::state_hash(&b).expect("root"),
        "the genesis salt must be reflected in the state root"
    );
}

/// **The term is the ceremony's, inside its range.** Absent, the kernel's;
/// named, it is the chain's shortest maturity and its negative debt's life;
/// below the floor or past the cover horizon the file does not load.
#[test]
fn the_genesis_term_is_the_chains_and_stays_inside_its_range() {
    let with = |term| EdetGenesis { term, ..genesis("edet-pilot", Some([1u8; 32])) };
    let st = genesis_state(&with(None)).expect("boots");
    assert_eq!(st.params.min_maturity_epochs, edet_kernel::constants::MIN_MATURITY_EPOCHS);
    let st = genesis_state(&with(Some(21))).expect("boots");
    assert_eq!(st.params.min_maturity_epochs, 21);
    assert_eq!(st.params.lapse_epochs(), 21, "negative debt is stamped in the chain's term");
    let floor = edet_kernel::constants::MIN_TERM_EPOCHS;
    let horizon = edet_kernel::constants::COVER_HORIZON_EPOCHS;
    for bad in [0, floor - 1, horizon + 1] {
        let err = genesis_state(&with(Some(bad))).expect_err("out of range");
        assert!(err.to_string().contains("term"), "term {bad}: {err}");
    }
}

// ------------------------------------------------ two keys, not one --

/// **A validator signs with a key that is not its member key**, and the
/// genesis file is where that separation is made or lost.
///
/// A genesis entry carrying ONE key would seat it as the member's own
/// (`add_seed_member(vec![entry.public_key], seed)`) and hand it to
/// `EdetValidatorSet::build` to verify certificates — making the
/// unencrypted secret in `priv_validator_key.json`, on an internet-facing
/// host, the economic identity that signs `Sale` and
/// `DeclareSeed`, and making a restore of that founder's recovery phrase
/// into the wallet a hot consensus key on a handset.
#[test]
fn a_genesis_entry_may_not_use_one_key_for_both_roles() {
    let mut g = genesis("edet-pilot", Some([7u8; 32]));
    g.validators[1].consensus_key = Some(g.validators[1].public_key);
    let err = genesis_state(&g).expect_err("must refuse");
    assert!(err.to_string().contains("both its member identity and its validator"), "{err}");
}

/// Power with no consensus key is a validator the ledger cannot name a
/// signing key for — which `EdetValidatorSet::build` refuses to construct
/// a set from, so it must never be written into one.
#[test]
fn a_genesis_validator_needs_a_consensus_key() {
    let mut g = genesis("edet-pilot", Some([7u8; 32]));
    g.validators[2].consensus_key = None;
    let err = genesis_state(&g).expect_err("must refuse");
    assert!(err.to_string().contains("no consensus_key"), "{err}");

    // Power zero is the legitimate case: a founder who seeds and
    // runs nothing.
    g.validators[2].voting_power = 0;
    let state = genesis_state(&g).expect("a founder with no validator is fine");
    assert!(!state.validators.contains_key(&2));
    assert_eq!(state.members[&2].consensus_key, None);
}

/// The dev-key tripwire reads BOTH keys. It read one while there was one,
/// and a published consensus key secures a real chain exactly as little as
/// a published member key does.
#[test]
fn the_dev_key_tripwire_covers_the_consensus_key_too() {
    let mut g = genesis("edet-pilot", Some([7u8; 32]));
    g.validators[0].consensus_key = Some(crate::block::pubkey_of(&crate::block::dev_consensus_secret(3)));
    let err = refuse_published_dev_keys(&g).expect_err("must refuse");
    assert!(err.to_string().contains("dev key"), "{err}");
}

/// **A consensus key any other account on the host can read is refused at
/// boot**, and edet writes it 0600 in the first place.
///
/// Refused rather than silently repaired: a key that has been readable is a
/// key that may already have been read, and `chmod`-ing it here would hide
/// that from the operator who has to decide whether to rotate.
#[cfg(unix)]
#[test]
fn a_world_readable_consensus_key_refuses_to_boot() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("edet-keymode-{}", std::process::id()));
    fs::create_dir_all(&dir).expect("tmp dir");
    let path = dir.join("priv_validator_key.json");
    write_private_key(&path, [3u8; 32]).expect("write");
    assert_eq!(
        fs::metadata(&path).expect("stat").permissions().mode() & 0o777,
        0o600,
        "edet must write the consensus key owner-only"
    );
    refuse_permissive_key_file(&path).expect("0600 boots");

    for mode in [0o644, 0o640, 0o604, 0o666] {
        fs::set_permissions(&path, PermissionsExt::from_mode(mode)).expect("chmod");
        let err = refuse_permissive_key_file(&path).expect_err("must refuse mode {mode:o}");
        assert!(err.to_string().contains("readable by other accounts"), "{err}");
    }
    fs::remove_dir_all(&dir).ok();
}

// ---------------------------------------------------- the founding roll --

/// **A ceremony seats the whole roll at once, so the ceiling is a question
/// about the SUM.** Every transition that names an amount refuses one the
/// boundary cannot express, and each of those was written for a payload
/// two parties signed. Genesis has no such payload: three founders each
/// well inside the ceiling declare past it between them, and the roll is
/// what governance weight, the amendment rate and every capacity in the
/// community are a fraction of.
#[test]
fn a_founding_roll_past_the_ceiling_is_refused() {
    let ceiling = State::from_minor(edet_kernel::constants::MAX_AMOUNT_MINOR);
    check_seed_total([ceiling]).expect("the ceiling itself is a legal roll");
    check_seed_total([ceiling / 3.0, ceiling / 3.0, ceiling / 3.0]).expect("and so is a roll that shares it");

    let err = check_seed_total([ceiling / 2.0, ceiling / 2.0, ceiling / 2.0]).expect_err("must refuse");
    assert!(err.contains("between them"), "the message must name the total: {err}");

    let mut g = genesis("edet-pilot", Some([7u8; 32]));
    for seed_member in &mut g.seed_members {
        seed_member.seed = ceiling / 2.0;
    }
    let err = genesis_state(&g).expect_err("and a boot on such a file must refuse too");
    assert!(err.to_string().contains("between them"), "{err}");
}

/// **A genesis file is said to found what it founds**: a clean file says
/// nothing; a key this build does not read is named, one sentence each,
/// and the empty roll it leaves behind is said apart from it; a recovered
/// genesis, whose roll is its copied ledger's, is not said to seed
/// nothing. Nothing is refused, so the file still loads.
///
/// Mutation that bites: drop the unknown-key loop from `genesis_warnings`
/// (the typo is silent), or the `recovery.is_none()` test (a recovered
/// chain is said to seed nothing).
#[test]
fn a_genesis_file_says_what_it_does_not_found() {
    let said = |value: &serde_json::Value| {
        let raw = value.to_string();
        let parsed: EdetGenesis = serde_json::from_str(&raw).expect("still loads");
        genesis_warnings(&raw, &parsed)
    };
    let clean = serde_json::to_value(genesis("edet-pilot", Some([7u8; 32]))).expect("a genesis");
    assert!(said(&clean).is_empty(), "a file written by `genesis init` says nothing: {:?}", said(&clean));

    // The report's file: the roll misspelt, so it founds a community that
    // seeds nothing and no key of it is read.
    let mut typo = clean.clone();
    let roll = typo.as_object_mut().expect("an object").remove("seed_members").expect("a roll");
    typo["seed-members"] = roll;
    let said_of_typo = said(&typo);
    assert_eq!(said_of_typo.len(), 2, "the key and the empty roll, apart: {said_of_typo:?}");
    assert!(said_of_typo[0].contains("\"seed-members\""), "the key is named: {}", said_of_typo[0]);
    assert!(said_of_typo[1].contains("seed NOTHING"), "the roll is said: {}", said_of_typo[1]);
    let parsed: EdetGenesis = serde_json::from_value(typo.clone()).expect("a file with the typo still loads");
    assert!(genesis_state(&parsed).is_ok(), "nothing is refused");

    // Two unknown keys are two sentences.
    let mut two = clean.clone();
    two["seed-members"] = serde_json::json!([]);
    two["minvalidators"] = serde_json::json!(4);
    let said_of_two = said(&two);
    assert_eq!(said_of_two.len(), 2, "{said_of_two:?}");
    assert!(said_of_two.iter().any(|w| w.contains("\"seed-members\"")));
    assert!(said_of_two.iter().any(|w| w.contains("\"minvalidators\"")));

    // A recovered genesis keeps its copied ledger's roll.
    let mut recovered = genesis("edet-pilot-2", Some([7u8; 32]));
    recovered.seed_members.clear();
    recovered.recovery = Some(EdetRecovery {
        from_chain_id: "edet-pilot".into(),
        height: 1,
        app_hash: [0; 32],
        day: 1,
        bundle: String::new(),
        assents: vec![],
    });
    let recovered = serde_json::to_value(recovered).expect("a genesis");
    assert!(said(&recovered).is_empty(), "{:?}", said(&recovered));
}

/// **The list of keys a genesis file may carry is the struct's**: a field
/// added to `EdetGenesis` and not to `GENESIS_KEYS` would be said to be
/// unknown in the file that carries it.
///
/// Mutation that bites: drop a name from `GENESIS_KEYS`.
#[test]
fn the_genesis_keys_are_the_structs_fields() {
    let mut full = genesis("edet-pilot", Some([7u8; 32]));
    full.min_validators = Some(4);
    full.seal_amounts = Some(1.0);
    full.term = Some(30);
    full.allow_blocking_power = true;
    full.recovery = Some(EdetRecovery {
        from_chain_id: "edet-pilot-0".into(),
        height: 1,
        app_hash: [0; 32],
        day: 1,
        bundle: String::new(),
        assents: vec![],
    });
    let value = serde_json::to_value(full).expect("a genesis");
    let mut written: Vec<&str> = value.as_object().expect("an object").keys().map(String::as_str).collect();
    written.sort_unstable();
    let mut listed = GENESIS_KEYS.to_vec();
    listed.sort_unstable();
    assert_eq!(written, listed);
}

/// The per-seed half, which the sum cannot make: `to_minor` saturates,
/// so one founder naming `1e300` would otherwise be counted as `u64::MAX`
/// and reported as an oversized ROLL rather than as the mis-typed figure
/// it is.
#[test]
fn a_founding_seed_the_boundary_cannot_name_is_refused_by_itself() {
    let mut g = genesis("edet-pilot", Some([7u8; 32]));
    g.seed_members[0].seed = 1e300;
    let err = genesis_state(&g).expect_err("must refuse");
    let msg = err.to_string();
    assert!(msg.contains("declares a seed of"), "the message must name the seed member: {msg}");
    assert!(msg.contains("at most"), "and what the ledger can name: {msg}");
}

// ------------------------------------------- who a node is, and when --

/// **A validator the ledger seats after genesis resolves by its
/// declaration, and a founder by its genesis entry.** Resolving against
/// the genesis alone refuses the first and every restart on a rotated key.
///
/// Mutation that bites: resolve from the genesis alone (drop the
/// `(Some(d), _)` arm).
#[test]
fn a_node_resolves_by_its_declaration_or_the_entry_its_key_founded() {
    let founders: Vec<[u8; 32]> = (0..4u8).map(|i| crate::block::pubkey_of(&[0x51 ^ i; 32])).collect();
    let g = federation_genesis(&founders);
    let late = crate::block::pubkey_of(&[0x77; 32]);

    assert_eq!(resolve_member(None, &[founders[1]], &g).unwrap(), EdetAddress(1));
    assert_eq!(resolve_member(Some(1), &[founders[1], late], &g).unwrap(), EdetAddress(1), "a staged key");
    assert_eq!(resolve_member(Some(7), &[late], &g).unwrap(), EdetAddress(7), "seated after genesis");

    let err = resolve_member(None, &[late], &g).expect_err("nobody to be").to_string();
    assert!(err.contains("--member"), "the message names the way in: {err}");
    let err = resolve_member(Some(2), &[founders[1]], &g)
        .expect_err("contradicts the genesis")
        .to_string();
    assert!(err.contains("member 1"), "{err}");
    let err = resolve_member(Some(0), &[g.validators[0].public_key], &g)
        .expect_err("member key")
        .to_string();
    assert!(err.contains("MEMBER key"), "{err}");
}

/// **The replayed ledger refuses a home on the wrong member and states a
/// follower.** A key the ledger registers to somebody else is refused at
/// boot; a member not seated yet, a stale key and a member without power
/// boot and say they follow.
#[test]
fn the_ledger_refuses_another_members_key_and_states_a_follower() {
    let founders: Vec<[u8; 32]> = (0..4u8).map(|i| crate::block::pubkey_of(&[0x61 ^ i; 32])).collect();
    let g = federation_genesis(&founders);
    let st = genesis_state(&g).expect("a legal genesis");
    let fresh = crate::block::pubkey_of(&[0x78; 32]);

    let voting = check_against_ledger(EdetAddress(1), &[founders[1]], &st, 0).expect("its own key");
    assert!(voting.contains("votes"), "{voting}");

    let err = check_against_ledger(EdetAddress(2), &[founders[1]], &st, 0).expect_err("member 1's key");
    assert!(err.to_string().contains("member 1"), "{err}");
    let err = check_against_ledger(EdetAddress(1), &[g.validators[0].public_key], &st, 0);
    assert!(err.expect_err("a member key").to_string().contains("MEMBER key"));

    let unseated = check_against_ledger(EdetAddress(9), &[fresh], &st, 0).expect("a late validator boots");
    assert!(unseated.contains("not on the ledger"), "{unseated}");
    let stale = check_against_ledger(EdetAddress(1), &[fresh], &st, 0).expect("a stale key boots");
    assert!(stale.contains("does not hold"), "{stale}");
}

/// **A staged key the ledger gave to another member costs the node that
/// key, never its start.** Member 3 holds the key validator 1 staged for
/// its rotation; the node still boots and votes on its primary. A PRIMARY
/// registered to somebody else is still the wrong home, and still refused.
///
/// Mutation that bites: `drop_staged_claimed_elsewhere` keeping every key
/// (validator 1 then refuses to boot, "member 3's").
#[test]
fn a_staged_key_another_member_holds_is_dropped_and_the_node_still_boots() {
    let founders: Vec<[u8; 32]> = (0..4u8).map(|i| crate::block::pubkey_of(&[0x61 ^ i; 32])).collect();
    let g = federation_genesis(&founders);
    let mut st = genesis_state(&g).expect("a legal genesis");
    let primary = SigningKey::from_bytes(&[0x61 ^ 1; 32]);
    let staged = SigningKey::from_bytes(&[0x79; 32]);
    st.set_consensus_key(3, staged.verifying_key().to_bytes())
        .expect("registered for member 3");

    let kept = drop_staged_claimed_elsewhere(EdetAddress(1), vec![primary.clone(), staged], &st);
    let publics: Vec<[u8; 32]> = kept.iter().map(|k| k.verifying_key().to_bytes()).collect();
    assert_eq!(publics, [founders[1]], "the staged key member 3 holds is dropped");
    let role = check_against_ledger(EdetAddress(1), &publics, &st, 0).expect("and the node boots");
    assert!(role.contains("votes"), "{role}");

    let kept = drop_staged_claimed_elsewhere(EdetAddress(2), vec![primary], &st);
    assert_eq!(kept.len(), 1, "a primary is never dropped");
    let publics: Vec<[u8; 32]> = kept.iter().map(|k| k.verifying_key().to_bytes()).collect();
    let err = check_against_ledger(EdetAddress(2), &publics, &st, 0).expect_err("member 1's key");
    assert!(err.to_string().contains("member 1"), "{err}");
}

/// **A rotated validator signs each height with the key the ledger names
/// there**, reading a key staged after boot, and a key it does not hold
/// falls back to the primary rather than failing the signer. The key is what
/// the last commit published for the height it decides next
/// (`KeyRing::publish`): a height other than that one names no key, so it is
/// signed with the primary and attested by nothing.
///
/// Mutation that bites: `sign_at` ignoring the ring; `named_at` answering
/// the published key whatever the height (the stale height is attested).
#[test]
fn a_ring_signs_each_height_with_the_key_the_ledger_names() {
    use crate::engine_context::{EdetHeight, EdetValueId, KeyRing};
    use malachitebft_core_types::{Context, NilOrVal, Round};
    use malachitebft_signing::{Signer as _, Verifier as _};

    let dir = tempdir();
    let old = SigningKey::from_bytes(&[0x21; 32]);
    let new = SigningKey::from_bytes(&[0x22; 32]);
    let staged = dir.join("next_validator_key.json");
    let (old_pk, new_pk) = (old.verifying_key(), new.verifying_key());
    let unheld = crate::block::pubkey_of(&[0x23; 32]);

    let ring = std::sync::Arc::new(KeyRing::new(3, vec![old.clone()], Some(staged.clone())));
    let named = move |h: u64| {
        Some(if h < 10 {
            old_pk.to_bytes()
        } else if h < 20 {
            new_pk.to_bytes()
        } else {
            unheld
        })
    };
    let signer = EdetSigningProvider::with_ring(old, "edet-ring-probe".to_string(), ring.clone());
    // Staged AFTER the ring was built, as an operator stages it under a
    // running node.
    write_private_key(&staged, [0x22; 32]).expect("stage");

    let vote = |h: u64| {
        EdetContext::default().new_prevote(
            EdetHeight::new(h),
            Round::new(0),
            NilOrVal::Val(EdetValueId([h as u8; 32])),
            EdetAddress(3),
        )
    };
    let signed_by = |h: u64| {
        ring.publish(h, named(h));
        let v = vote(h);
        let sig = futures::executor::block_on(signer.sign_vote(v.clone()))
            .expect("signs")
            .expect("a held key never declines")
            .signature;
        let by = |pk: &VerifyingKey| {
            futures::executor::block_on(signer.verify_signed_vote(&v, &sig, pk))
                .expect("verifies")
                .is_valid()
        };
        (by(&old_pk), by(&new_pk))
    };
    assert_eq!(signed_by(9), (true, false), "before the rotation's height, the old key");
    assert_eq!(signed_by(10), (false, true), "from it, the staged key the ledger now names");
    assert_eq!(signed_by(25), (true, false), "a key it does not hold: the primary, and no error");
    assert_eq!(ring.publics().len(), 2);

    // Published for 11, asked for 10 (a read of the head taken before the
    // commit that moved it): no key, so the primary, and no attestation.
    ring.publish(11, named(11));
    assert!(ring.attest(10, &[7u8; 32]).is_none(), "a height not published is attested by nothing");
    assert_eq!(ring.attest(11, &[7u8; 32]).map(|(k, _)| k), Some(new_pk.to_bytes()), "the published one is");
    let v = vote(10);
    let sig = futures::executor::block_on(signer.sign_vote(v.clone()))
        .expect("signs")
        .expect("signed")
        .signature;
    assert!(futures::executor::block_on(signer.verify_signed_vote(&v, &sig, &old_pk))
        .expect("verifies")
        .is_valid());
}

/// **A ring signs a corridor read's credential with the key the ledger
/// names, and nothing that is not a credential**; after a rotation it
/// attests under the key it moved from as well, and before one under no
/// other key.
///
/// Mutation that bites: drop the domain check from `sign_read`; a 32-byte
/// digest (a vote's or an attestation's shape) is signed.
#[test]
fn a_ring_signs_a_credential_and_nothing_else_and_attests_under_the_key_it_rotated_from() {
    use crate::engine_context::KeyRing;
    let old = SigningKey::from_bytes(&[0x51; 32]);
    let new = SigningKey::from_bytes(&[0x52; 32]);
    let (old_pk, new_pk) = (old.verifying_key().to_bytes(), new.verifying_key().to_bytes());
    let ring = KeyRing::new(3, vec![old, new], None);
    ring.publish(12, Some(new_pk));

    let credential =
        crate::serve::viewer_auth_message("edet-partner", "GET", "/corridor/x/send/0", &[0u8; 32], 1, "00");
    let (key, sig) = ring.sign_read(12, &credential).expect("a credential is signed");
    assert_eq!(key, new_pk, "with the key the ledger names now");
    let verifying = VerifyingKey::from_bytes(&key).expect("a key");
    assert!(verifying
        .verify_strict(&credential, &ed25519_dalek::Signature::from_bytes(&sig))
        .is_ok());
    for other in [&[7u8; 32][..], b"edet-view-v5", b"edet-view-v5x\nrest", b"edet-attest-v1\n..."] {
        assert!(ring.sign_read(12, other).is_none(), "{other:?} is no credential");
    }

    let digest = [9u8; 32];
    let prior = ring.attest_prior(12, &digest);
    assert_eq!(prior.iter().map(|(k, _)| *k).collect::<Vec<_>>(), vec![old_pk], "after: the key it moved from");
    ring.publish(5, Some(old_pk));
    let before = ring.attest_prior(5, &digest);
    assert_eq!(before.iter().map(|(k, _)| *k).collect::<Vec<_>>(), vec![new_pk], "the other key the ring holds");
    let single = KeyRing::new(3, vec![SigningKey::from_bytes(&[0x51; 32])], None);
    single.publish(12, Some(old_pk));
    assert!(single.attest_prior(12, &digest).is_empty(), "one key, no prior attestation");
    assert!(single.holds(&old_pk), "a ring holds the key it loaded");
    assert!(!single.holds(&new_pk), "and no other: a credential for another node's key is not its own");
}

/// **A submission sealed to a consensus key opens in the ring that holds
/// it**, the staged key included (read on a miss, as a signature's is), and
/// in no ring that does not: the wallet seals to the key that attested its
/// last attested read, which after a rotation is the staged one.
///
/// Mutation that bites: look the key up among the held keys without
/// loading the staged file; the envelope to the new key does not open.
#[test]
fn a_ring_opens_what_is_sealed_to_a_key_it_holds_and_nothing_else() {
    use crate::engine_context::KeyRing;
    use crate::serve::sealed::{open, seal, SealError};

    let dir = tempdir();
    let old = SigningKey::from_bytes(&[0x41; 32]);
    let new_pk = SigningKey::from_bytes(&[0x42; 32]).verifying_key().to_bytes();
    let staged = dir.join("next_validator_key.json");
    let ring = KeyRing::new(3, vec![old.clone()], Some(staged.clone()));
    write_private_key(&staged, [0x42; 32]).expect("stage");

    let chain = "edet-ring-probe";
    for to in [old.verifying_key().to_bytes(), new_pk] {
        let env = seal(chain, &to, b"{\"amount\":30}").expect("seal");
        assert_eq!(open(chain, &env, |to, epk| ring.agree(to, epk)).expect("opens"), b"{\"amount\":30}".to_vec());
    }
    let stranger = crate::block::pubkey_of(&[0x43; 32]);
    let env = seal(chain, &stranger, b"{}").expect("seal");
    assert_eq!(open(chain, &env, |to, epk| ring.agree(to, epk)), Err(SealError::NotMine));
}

/// **Half the seed is said at the founding.** Every bar is strict, so a
/// member holding half is one no act passes without, and more than half
/// carries a half-class act alone; `genesis init` warns
/// (the function it asks returns the sentence, the caller prints it) when
/// a seed member holds half or more of the roll, and says nothing below.
///
/// Mutation that bites: compare `2 *` against `>` instead of `>=`. The
/// ceremony's own call is pinned by `a_founding_seed_member_holding_half_is_warned_by_the_ceremony`
/// in `tests/malachite_federation.rs`.
#[test]
fn a_founding_seed_member_holding_half_is_warned() {
    let roll = |seeds: &[(u64, f64)]| -> Vec<EdetGenesisSeedMember> {
        seeds
            .iter()
            .map(|&(a, seed)| EdetGenesisSeedMember { address: EdetAddress(a), seed })
            .collect()
    };
    let said = seed_concentration_warning(&roll(&[(0, 5000.0), (1, 5000.0)]))
        .expect("two equal founders: each holds exactly half");
    assert!(said.contains("half"), "the sentence names the half: {said}");
    assert!(said.contains("seed member 0"), "and names the member: {said}");
    assert!(
        seed_concentration_warning(&roll(&[(0, 3000.0), (1, 1000.0), (2, 1000.0), (3, 1000.0)])).is_some(),
        "a member holding three fifths"
    );
    assert!(seed_concentration_warning(&roll(&[(0, 5000.0)])).is_some(), "a sole seed member holds all of it");
    assert!(
        seed_concentration_warning(&roll(&[(0, 4999.0), (1, 5000.0), (2, 1.0)])).is_some(),
        "the largest of three holding exactly half"
    );
    assert!(
        seed_concentration_warning(&roll(&[(0, 4000.0), (1, 3000.0), (2, 3000.0)])).is_none(),
        "below half nobody is named"
    );
    assert!(seed_concentration_warning(&roll(&[])).is_none(), "no seed member, nothing to hold half of");
}

/// **A founding validator seeds, at least at the establishment
/// floor**, or it could never pay to rotate its own consensus key. An
/// unpowered founder is not asked.
///
/// Mutation that bites: drop the call from `genesis init`, or compare
/// against zero instead of the floor.
#[test]
fn a_founding_validator_must_seed_at_the_floor() {
    let founders: Vec<[u8; 32]> = (0..4u8).map(|i| crate::block::pubkey_of(&[0x31 ^ i; 32])).collect();
    let mut g = federation_genesis(&founders);
    g.validators.push(EdetGenesisEntry {
        address: EdetAddress(4),
        public_key: [0x55; 32],
        consensus_key: None,
        voting_power: 0,
        consensus_proof: None,
    });
    let floor = edet_kernel::constants::BASE_CAPACITY * edet_state::bond::ESTABLISHED_FRACTION;
    let roll = |seeds: &[(u64, f64)]| -> Vec<EdetGenesisSeedMember> {
        seeds
            .iter()
            .map(|&(a, seed)| EdetGenesisSeedMember { address: EdetAddress(a), seed })
            .collect()
    };

    check_founding_validators_seed(&g.validators, &roll(&[(0, floor), (1, floor), (2, 5000.0), (3, floor)]))
        .expect("every powered founder at the floor; the unpowered one is not asked");
    let err = check_founding_validators_seed(&g.validators, &roll(&[(0, 5000.0), (1, 5000.0), (3, 5000.0)]))
        .expect_err("validator 2 seeds nothing");
    assert!(err.contains("validator 2"), "{err}");
    let err = check_founding_validators_seed(
        &g.validators,
        &roll(&[(0, 5000.0), (1, 5000.0), (2, floor - 1.0), (3, 5000.0)]),
    )
    .expect_err("below the floor the seed does not establish it");
    assert!(err.contains("validator 2"), "{err}");
}

/// **A build runs only a home stamped with the protocol it speaks.** A
/// home it wrote passes; one stamped by another protocol, or by nothing,
/// is refused with the procedure named. The engine harness
/// (`tests/malachite_upgrade.rs`) walks the same three answers through a
/// real boot.
///
/// Mutation that bites: answer `Ok` to a missing stamp; a home written
/// before stamps starts under rules nobody recorded.
#[test]
fn a_home_is_run_only_by_the_build_whose_protocol_stamps_it() {
    let home =
        std::env::temp_dir().join(format!("edet-stamp-{}-{:?}", std::process::id(), std::thread::current().id()));
    let _ = fs::remove_dir_all(&home);
    fs::create_dir_all(&home).expect("a scratch home");
    let unstamped = check_protocol_stamp(&home).expect_err("no stamp is a refusal").to_string();
    assert!(unstamped.contains("carries no protocol stamp") && unstamped.contains("upgrade --home"), "{unstamped}");
    assert_eq!(read_protocol_stamp(&home).expect("readable"), None);

    write_protocol_stamp(&home).expect("stamp it");
    assert_eq!(read_protocol_stamp(&home).expect("readable"), Some(edet_state::codec::PROTOCOL_VERSION));
    check_protocol_stamp(&home).expect("a home this build stamped runs");

    fs::write(protocol_stamp_path(&home), "999\n").expect("a foreign stamp");
    let foreign = check_protocol_stamp(&home)
        .expect_err("another protocol is a refusal")
        .to_string();
    assert!(foreign.contains("written under protocol 999") && foreign.contains("--halt-at"), "{foreign}");
    fs::write(protocol_stamp_path(&home), "not a number\n").expect("a broken stamp");
    assert!(check_protocol_stamp(&home).is_err(), "a stamp that names no version is refused too");
    let _ = fs::remove_dir_all(&home);
}
