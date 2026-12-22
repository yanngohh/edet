//! **A coordinated upgrade: every validator stops at one height, each home is
//! stamped by the new build, and the set starts again.**
//!
//! Two builds that read a block differently hold two roots for it, and the
//! next proposal's commitment stops the one that disagrees: a fail-stop in
//! the middle of a day, with a hash for a reason. The procedure this file
//! holds turns that into three operator acts (`doc/runbook.md`): `--halt-at
//! H` commits H, writes a snapshot at it and starts no further height;
//! `upgrade` stamps a stopped home with the build that will run it; and a
//! build refuses at boot any home stamped with another protocol, or with
//! none. Every step is exercised against real processes, with one build
//! playing both the old and the new, since what the mechanics claim does
//! not depend on the rules having moved.
//!
//! A second walk crosses a change of the state's shape the same way, the
//! homes written as a protocol-16 build leaves them and `upgrade` converting
//! each at the halt.
//!
//! Consensus base ports 26900 and 26950, clear of the loopback testnet's
//! 26600, `malachite_byzantine`'s 26800 and `malachite_federation`'s 27000.
//!
//!   cargo test -p edet-node --features malachite --test malachite_upgrade \
//!     -- --nocapture --test-threads=1
#![cfg(feature = "malachite")]

use std::collections::BTreeSet;
use std::process::ExitStatus;
use std::time::{Duration, Instant};

mod common;
use common::{
    await_height, node_log, observe, read_status, run_cli, run_cli_env, run_cli_out, run_cli_refused, scratch,
    spawn_env, Budget, Cluster, HANG,
};

fn base_port(port: u16) -> [(&'static str, String); 1] {
    [("EDET_CONSENSUS_BASE_PORT", port.to_string())]
}

/// Wait for every child to exit on its own. A child that goes on
/// running is the failure, named by slot: a halt that does not
/// end the process is a validator that looks stopped and votes on.
fn await_exit(cluster: &mut Cluster) -> Vec<ExitStatus> {
    let deadline = Instant::now() + HANG;
    let mut out: Vec<Option<ExitStatus>> = vec![None; cluster.0.len()];
    while Instant::now() < deadline && out.iter().any(Option::is_none) {
        for (slot, child) in cluster.0.iter_mut().enumerate() {
            if out[slot].is_none() {
                out[slot] = child.try_wait().expect("poll the child");
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    out.into_iter()
        .enumerate()
        .map(|(slot, s)| s.unwrap_or_else(|| panic!("slot {slot} never exited")))
        .collect()
}

/// Wait for every validator of `all` to stop at its halt height. Three are a
/// quorum, so they may commit it and exit before the fourth has heard: it then
/// waits on peers that are gone. One stopped validator started again without
/// the flag serves it the block; the two are half the power, so nothing is
/// committed past the halt meanwhile.
fn halt_all(home: &std::path::Path, all: &mut Cluster) -> Vec<ExitStatus> {
    let start = Instant::now();
    while all.exited().len() < 3 {
        assert!(start.elapsed() < HANG, "no quorum stopped at the halt height: {:?}", all.exited());
        std::thread::sleep(Duration::from_millis(100));
    }
    std::thread::sleep(Duration::from_secs(5));
    let stopped = all.exited();
    let _serving = (stopped.len() < all.0.len()).then(|| {
        eprintln!("only {stopped:?} stopped: validator {} serves the one left", stopped[0].0);
        spawn_env(home, &[stopped[0].0], |_| Vec::new(), &[])
    });
    await_exit(all)
}

fn stamp_of(home: &std::path::Path, index: usize) -> String {
    std::fs::read_to_string(home.join(index.to_string()).join("edet-store").join("protocol"))
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

/// **Four validators told to halt at one height all commit exactly it, with
/// one root, and exit cleanly; stamped, they resume past it together.** In
/// between, the two refusals the procedure rests on: a home at the halt
/// height started with the flag again has nothing to commit, and a home
/// stamped with another protocol is refused and told what to run.
///
/// Mutations that bite: start the next height after committing the halt
/// height, and the four run on past it; replay the log at `upgrade` without
/// writing a snapshot at the tip, and the stamp says nothing about what the
/// next start replays; drop the stamp check at boot, and the home stamped 999
/// starts as if nothing were said.
#[test]
fn every_validator_stops_at_the_halt_height_and_the_set_resumes_once_stamped() {
    let home = scratch("malachite-upgrade");
    run_cli_env(&["malachite", "testnet", "--home", home.to_str().unwrap(), "--nodes", "4"], &base_port(26900));
    let live: Vec<usize> = (0..4).collect();
    for i in &live {
        assert_eq!(
            stamp_of(&home, *i),
            edet_state::codec::PROTOCOL_VERSION.to_string(),
            "a written home carries the build's protocol"
        );
    }

    // Step one: every validator commits the halt height and stops.
    let halt = 8u64;
    let flag = |_: usize| vec!["--halt-at".to_string(), halt.to_string()];
    let mut all = spawn_env(&home, &live, flag, &[]);
    for (slot, status) in halt_all(&home, &mut all).iter().enumerate() {
        assert!(status.success(), "validator {slot} ends the halt with a clean exit, not {status}");
    }
    let mut roots = BTreeSet::new();
    for i in &live {
        let status = read_status(&home, *i).unwrap_or_else(|| panic!("validator {i} wrote its status"));
        assert_eq!(status.height, halt, "validator {i} committed exactly the halt height");
        roots.insert(status.state_hash);
        let log = node_log(&home, *i);
        assert!(log.contains(&format!("HALT-AT: committed height {halt} as asked")), "validator {i} said so:\n{log}");
    }
    assert_eq!(roots.len(), 1, "one root at the halt height: {roots:?}");
    drop(all);

    // A home at the halt height, started with the flag again, is refused.
    let mut again = spawn_env(&home, &[0], flag, &[]);
    assert!(!await_exit(&mut again)[0].success(), "nothing left to commit is a refusal");
    assert!(node_log(&home, 0).contains("has nothing left to commit before the upgrade"));
    drop(again);

    // A home stamped with a protocol this build does not speak is refused
    // and told the procedure; so is one with no stamp at all.
    let stamp = home.join("0").join("edet-store").join("protocol");
    std::fs::write(&stamp, "999\n").expect("write a foreign stamp");
    let mut foreign = spawn_env(&home, &[0], |_| Vec::new(), &[]);
    assert!(!await_exit(&mut foreign)[0].success(), "a foreign stamp is a refusal");
    let log = node_log(&home, 0);
    assert!(log.contains("written under protocol 999"), "the refusal names the stamp:\n{log}");
    assert!(log.contains("malachite upgrade --home"), "and the procedure:\n{log}");
    drop(foreign);
    std::fs::remove_file(&stamp).expect("remove the stamp");
    let mut unstamped = spawn_env(&home, &[0], |_| Vec::new(), &[]);
    assert!(!await_exit(&mut unstamped)[0].success(), "no stamp is a refusal");
    assert!(node_log(&home, 0).contains("carries no protocol stamp"));
    drop(unstamped);

    // Step two: each home stamped by the build that will run it. The halt
    // left a snapshot at the tip, so nothing is replayed.
    for i in &live {
        let dir = home.join(i.to_string());
        run_cli(&["malachite", "upgrade", "--home", dir.to_str().unwrap()]);
        assert_eq!(stamp_of(&home, *i), edet_state::codec::PROTOCOL_VERSION.to_string(), "home {i} is stamped");
    }

    // Step three: started without the flag, the set resumes past the halt
    // height and agrees.
    let resumed = spawn_env(&home, &live, |_| Vec::new(), &[]);
    await_height(&home, &live, halt + 5, Budget::within(180))
        .unwrap_or_else(|why| panic!("the stamped set must resume past the halt height: {why}"));

    // And `upgrade` on a home whose node is running is refused, by name,
    // before it snapshots or prunes anything under the node.
    let running = home.join("0");
    let refused = run_cli_refused(&["malachite", "upgrade", "--home", running.to_str().unwrap()]);
    assert!(refused.contains("held by another process"), "the refusal names the holder:\n{refused}");
    let seen = observe(&home, &live, 1, Budget::within(60))
        .unwrap_or_else(|why| panic!("a height they all reported after the upgrade: {why}"));
    if let Some(split) = seen.disagreement() {
        panic!("validators disagreed after the upgrade: {split}");
    }
    assert!(seen.common_heights().iter().any(|&h| h > halt), "the common heights run past the halt");

    drop(resumed);
    let _ = std::fs::remove_dir_all(&home);
}

/// A snapshot file as a build before the shape was named wrote it: the
/// magic, the height, the digest of the two with the state, the state.
fn unshaped_snapshot(height: u64, payload: &[u8]) -> Vec<u8> {
    use sha2::{Digest, Sha256};
    let digest: [u8; 32] = Sha256::new()
        .chain_update(height.to_le_bytes())
        .chain_update(payload)
        .finalize()
        .into();
    [&b"EDETSNP2"[..], &height.to_le_bytes(), &digest, payload].concat()
}

/// **Across a change of the state's shape, the set converts at the halt and
/// resumes.** Four validators halt at one height; each home is then written
/// as a protocol-16 build leaves it (the snapshots in 16's shape, in the
/// format that names no shape, the stamp 16); `upgrade` converts each,
/// keeps the snapshot it held and prints the commitment the four held at the
/// halt, the same on every home; and the set starts again and agrees past it.
///
/// Mutations that bite: convert with this build's types in `shape::read`
/// (`upgrade` refuses the snapshot); skip the stamp after a conversion (the
/// start refuses the home).
#[test]
fn across_a_change_of_shape_the_set_converts_at_the_halt_and_resumes() {
    use edet_node::store::Store;
    use edet_state::shape::s16;
    let home = scratch("malachite-upgrade-shape");
    run_cli_env(&["malachite", "testnet", "--home", home.to_str().unwrap(), "--nodes", "4"], &base_port(26950));
    let live: Vec<usize> = (0..4).collect();
    let halt = 8u64;
    let flag = |_: usize| vec!["--halt-at".to_string(), halt.to_string()];
    let mut all = spawn_env(&home, &live, flag, &[]);
    for (slot, status) in halt_all(&home, &mut all).iter().enumerate() {
        assert!(status.success(), "validator {slot} ends the halt with a clean exit, not {status}");
    }
    drop(all);
    let roots: BTreeSet<String> = live
        .iter()
        .map(|i| read_status(&home, *i).expect("a status").state_hash)
        .collect();
    assert_eq!(roots.len(), 1, "one root at the halt height: {roots:?}");
    let root = roots.into_iter().next().expect("the root");

    // Each home as a protocol-16 build would have left it.
    for i in &live {
        let store_dir = home.join(i.to_string()).join("edet-store");
        let store = Store::open_read_only(&store_dir).expect("the store");
        let (at, state) = store.read_snapshot().expect("read").expect("the halt's snapshot");
        assert_eq!(at, halt, "home {i}'s snapshot is at the halt");
        let previous = store.read_previous_snapshot().expect("read");
        drop(store);
        let bytes = |s: &edet_state::State| edet_state::codec::encode(&s16::State::from(s)).expect("16's bytes");
        std::fs::write(store_dir.join("snapshot.bin"), unshaped_snapshot(at, &bytes(&state))).expect("write");
        if let Some((h, s)) = previous {
            std::fs::write(store_dir.join("snapshot.prev.bin"), unshaped_snapshot(h, &bytes(&s))).expect("write");
        }
        std::fs::write(store_dir.join("protocol"), "16\n").expect("the stamp");
    }

    // `upgrade` converts each, and each prints the one commitment.
    for i in &live {
        let dir = home.join(i.to_string());
        let said = run_cli_out(&["malachite", "upgrade", "--home", dir.to_str().unwrap()]);
        assert!(
            said.contains(&format!("converted the state at height {halt} from the shape of protocol 16")),
            "{said}"
        );
        assert!(said.contains(&root), "home {i} prints the commitment held at the halt ({root}):\n{said}");
        assert!(dir.join("edet-store").join("snapshot.shape16.bin").exists(), "home {i} keeps the snapshot it held");
        assert!(!dir.join("edet-store").join("snapshot.prev.bin").exists(), "and none of the old shape is read");
    }

    let resumed = spawn_env(&home, &live, |_| Vec::new(), &[]);
    await_height(&home, &live, halt + 5, Budget::within(180))
        .unwrap_or_else(|why| panic!("the converted set must resume past the halt height: {why}"));
    let seen = observe(&home, &live, 1, Budget::within(60))
        .unwrap_or_else(|why| panic!("a height they all reported after the conversion: {why}"));
    if let Some(split) = seen.disagreement() {
        panic!("validators disagreed after the conversion: {split}");
    }
    drop(resumed);
    let _ = std::fs::remove_dir_all(&home);
}
