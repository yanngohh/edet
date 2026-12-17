//! Tests of snapshot bundles: certified, exported, imported, and converted at a halt.

use std::collections::BTreeMap;

use serde::Serialize;

use crate::block::Block;
use crate::engine_malachite::certificate::{certified_bundle, certify};
use crate::engine_malachite::snapshot::{
    certified_state, export_snapshot, import_snapshot, upgrade_home, SnapshotBundle,
};
use crate::replica::Replica;

/// **`upgrade` and `import-snapshot` refuse a home whose store is held**,
/// by name and before they read or write anything, and `upgrade` runs
/// once it is let go. On a running home both renamed and rewrote files
/// under the node.
///
/// Mutation that bites: drop the `try_lock` from `Store::open_as`, and
/// the `refuse_if_held` call from `import_snapshot`; both go on.
#[test]
fn upgrade_and_import_refuse_a_home_whose_store_is_held() {
    let home =
        std::env::temp_dir().join(format!("edet-held-home-{}-{:?}", std::process::id(), std::thread::current().id()));
    let _ = std::fs::remove_dir_all(&home);
    crate::engine_node::write_testnet(&home, 1).expect("a home");
    let dir = home.join("0");
    let holder = crate::store::Store::open(dir.join("edet-store")).expect("held as a running node holds it");
    let refused = upgrade_home(&dir).expect_err("upgrade refuses").to_string();
    assert!(refused.contains("held by another process"), "{refused}");
    let refused = import_snapshot(&dir, &home.join("no-such-bundle"))
        .expect_err("import refuses")
        .to_string();
    assert!(refused.contains("held by another process"), "before reading the file: {refused}");
    drop(holder);
    assert!(upgrade_home(&dir).is_ok(), "and runs once the store is let go");
    let _ = std::fs::remove_dir_all(&home);
}

/// **`upgrade` refuses a home stamped below the oldest shape it
/// converts**, before it opens the store: the refusal names both stamps,
/// says such a home is a new genesis and points to the runbook, and
/// writes nothing (the stamp and every file of the store stay as they
/// were). A home stamped with the shape stamp upgrades, and a home with no
/// stamp keeps the path it had.
///
/// Mutation that bites: let `shape::shape_of` name a shape for 15, or drop
/// the check from `upgrade_home`; the stamp-15 home is stamped as if it
/// carried a shape this build reads.
#[test]
fn upgrade_refuses_a_home_stamped_below_the_state_shape() {
    use edet_state::codec::{PROTOCOL_VERSION, STATE_SHAPE_STAMP};
    let home =
        std::env::temp_dir().join(format!("edet-shape-home-{}-{:?}", std::process::id(), std::thread::current().id()));
    let _ = std::fs::remove_dir_all(&home);
    crate::engine_node::write_testnet(&home, 1).expect("a home");
    let dir = home.join("0");
    let stamp = dir.join("edet-store").join("protocol");
    // The last stamp of the earlier shape: floats where this build reads integers.
    let earlier = 15;
    std::fs::write(&stamp, format!("{earlier}\n")).expect("an earlier stamp");
    let before = home_files(&dir);
    let refused = upgrade_home(&dir).expect_err("an earlier shape is refused").to_string();
    assert!(
        refused.contains(&format!("protocol {earlier}"))
            && refused.contains(&format!("protocol {STATE_SHAPE_STAMP}"))
            && refused.contains("new genesis")
            && refused.contains("doc/runbook.md"),
        "{refused}"
    );
    assert_eq!(home_files(&dir), before, "and nothing is written: the stamp and the store stay as they were");
    assert_eq!(std::fs::read_to_string(&stamp).expect("the stamp"), format!("{earlier}\n"));
    std::fs::write(&stamp, format!("{STATE_SHAPE_STAMP}\n")).expect("the shape stamp");
    let up = upgrade_home(&dir).expect("a home of the shape this build reads upgrades");
    assert_eq!((up.protocol, up.converted.is_none()), (PROTOCOL_VERSION, true));
    assert_eq!(std::fs::read_to_string(&stamp).expect("the stamp"), format!("{PROTOCOL_VERSION}\n"));
    std::fs::remove_file(&stamp).expect("no stamp");
    assert!(upgrade_home(&dir).is_ok(), "a home with no stamp keeps the path it had");
    let _ = std::fs::remove_dir_all(&home);
}

/// Every file under `dir`, with its bytes.
fn home_files(dir: &std::path::Path) -> BTreeMap<std::path::PathBuf, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for entry in std::fs::read_dir(&d).expect("a directory") {
            let path = entry.expect("an entry").path();
            if path.is_dir() {
                stack.push(path);
            } else {
                out.insert(path.clone(), std::fs::read(&path).expect("a file"));
            }
        }
    }
    out
}

/// A one-validator home halted at height 3 as a protocol-16 build left
/// it: its genesis state in protocol 16's shape, in the snapshot format
/// that names no shape, an older snapshot beside it, nothing in the log
/// above, the stamp 16. Returns the home, the validator's directory and
/// the state in this build's shape.
fn a_protocol_16_home(name: &str) -> (std::path::PathBuf, std::path::PathBuf, edet_state::State) {
    let home =
        std::env::temp_dir().join(format!("edet-{name}-{}-{:?}", std::process::id(), std::thread::current().id()));
    let _ = std::fs::remove_dir_all(&home);
    crate::engine_node::write_testnet(&home, 1).expect("a home");
    let dir = home.join("0");
    let app = crate::engine_node::EdetApp::at(dir.clone(), None);
    let state = crate::engine_node::genesis_state(&app.load_genesis().expect("the genesis")).expect("its state");
    let payload = edet_state::codec::encode(&edet_state::shape::s16::State::from(&state)).expect("16's bytes");
    let store = dir.join("edet-store");
    std::fs::create_dir_all(&store).expect("the store");
    crate::store::write_unshaped_snapshot(&store, "snapshot.prev.bin", 1, &payload);
    crate::store::write_unshaped_snapshot(&store, "snapshot.bin", 3, &payload);
    std::fs::write(store.join("protocol"), "16\n").expect("the stamp");
    (home, dir, state)
}

/// **`upgrade` converts a halted home of protocol 16's shape**: the
/// snapshot is read with 16's types, converted, and written in this
/// build's shape at the same height, with the commitment of the state it
/// held (φ at its constant); the original is kept byte for byte beside
/// it, the previous snapshot of the old shape is gone, and the stamp is
/// this build's. Run again, it converts nothing and writes nothing but
/// the stamp it already holds.
///
/// Mutations that bite: read 16's bytes with this build's types in
/// `shape::read`; keep the previous snapshot; skip the kept copy; write a
/// snapshot though nothing was replayed.
#[test]
fn upgrade_converts_a_halted_home_of_an_earlier_shape() {
    use edet_state::codec::{PROTOCOL_VERSION, STATE_SHAPE_STAMP};
    let (home, dir, state) = a_protocol_16_home("convert-16");
    let store = dir.join("edet-store");
    let original = std::fs::read(store.join("snapshot.bin")).expect("the snapshot");
    let up = upgrade_home(&dir).expect("a halted protocol-16 home converts");
    let (from, kept) = up.converted.clone().expect("it was converted");
    assert_eq!((from, up.height, up.replayed, up.protocol), (16, 3, 0, PROTOCOL_VERSION));
    assert_eq!(up.app_hash, edet_state::root::state_root(&state).expect("a root"), "the state it held");
    assert_eq!(kept, store.join("snapshot.shape16.bin"));
    assert_eq!(std::fs::read(&kept).expect("the kept file"), original, "kept byte for byte");
    assert!(!store.join("snapshot.prev.bin").exists(), "the previous snapshot of the old shape is gone");
    let read = crate::store::Store::open(&store)
        .expect("open")
        .read_snapshot_bytes()
        .expect("read");
    assert_eq!(read.map(|s| (s.height, s.shape)), Some((3, Some(STATE_SHAPE_STAMP))));
    assert_eq!(std::fs::read_to_string(store.join("protocol")).expect("the stamp"), format!("{PROTOCOL_VERSION}\n"));

    let before = home_files(&dir);
    let again = upgrade_home(&dir).expect("and again");
    assert!(again.converted.is_none() && again.app_hash == up.app_hash, "nothing to convert, one commitment");
    let lock = store.join(crate::store::LOCK_FILE);
    let unchanged = |files: BTreeMap<std::path::PathBuf, Vec<u8>>| {
        files.into_iter().filter(|(p, _)| p != &lock).collect::<BTreeMap<_, _>>()
    };
    assert_eq!(unchanged(home_files(&dir)), unchanged(before), "and nothing is written");
    let _ = std::fs::remove_dir_all(&home);
}

/// **A conversion interrupted after its snapshot was written is
/// finished**: the header names this build's shape, the kept copy is on
/// disk and the stamp is still 16, and `upgrade` drops the previous
/// snapshot and stamps, converting nothing twice.
///
/// Mutation that bites: drop the arm that finds the conversion done; the
/// converted snapshot is refused as contradicting the stamp.
#[test]
fn an_interrupted_conversion_is_finished() {
    let (home, dir, state) = a_protocol_16_home("convert-retry");
    let store_dir = dir.join("edet-store");
    let original = std::fs::read(store_dir.join("snapshot.bin")).expect("the snapshot");
    {
        let mut store = crate::store::Store::open(&store_dir).expect("open");
        store.write_converted_snapshot(3, &state, 16).expect("the conversion's write");
    }
    crate::store::write_unshaped_snapshot(&store_dir, "snapshot.prev.bin", 1, b"left by the interrupted run");
    let up = upgrade_home(&dir).expect("the interrupted conversion is finished");
    assert_eq!(up.converted.as_ref().map(|(from, _)| *from), Some(16));
    assert_eq!(up.app_hash, edet_state::root::state_root(&state).expect("a root"));
    assert!(!store_dir.join("snapshot.prev.bin").exists());
    assert_eq!(std::fs::read(store_dir.join("snapshot.shape16.bin")).expect("kept"), original);
    let _ = std::fs::remove_dir_all(&home);
}

/// **A home of an earlier shape is converted only at its halt, and only
/// where its snapshot says what its stamp says**; each refusal writes
/// nothing. Blocks above the snapshot were written under the old rules,
/// which this build does not run, so the build that wrote them halts the
/// home first; a snapshot whose header names another shape than the
/// stamp's is not guessed at. A home holding no snapshot and no block is
/// a genesis nobody ran: stamped, with nothing converted.
///
/// Mutation that bites: drop the halt check; the block above the
/// snapshot is replayed under this build's rules.
#[test]
fn a_change_of_shape_is_converted_only_at_the_halt() {
    let (home, dir, _) = a_protocol_16_home("convert-halt");
    let store_dir = dir.join("edet-store");
    {
        let mut store = crate::store::Store::open(&store_dir).expect("open");
        let block = Block { height: 4, time_secs: 4, app_hash: [0; 32], txs: Vec::new() };
        store.append_block(&block).expect("a block above the snapshot");
    }
    let before = home_files(&dir);
    let refused = upgrade_home(&dir).expect_err("blocks above the snapshot").to_string();
    assert!(refused.contains("up to 4") && refused.contains("--halt-at H"), "{refused}");
    assert_eq!(home_files(&dir), before, "nothing is written");
    let _ = std::fs::remove_dir_all(&home);

    let (home, dir, state) = a_protocol_16_home("convert-foreign");
    let store_dir = dir.join("edet-store");
    crate::store::Store::open(&store_dir)
        .expect("open")
        .write_snapshot(3, &state)
        .expect("this build's shape");
    let before = home_files(&dir);
    let refused = upgrade_home(&dir).expect_err("a header the stamp contradicts").to_string();
    assert!(refused.contains("must agree"), "{refused}");
    assert_eq!(home_files(&dir), before, "nothing is written");
    let _ = std::fs::remove_dir_all(&home);

    let (home, dir, _) = a_protocol_16_home("convert-fresh");
    let store_dir = dir.join("edet-store");
    for name in ["snapshot.bin", "snapshot.prev.bin"] {
        std::fs::remove_file(store_dir.join(name)).expect("no snapshot");
    }
    let up = upgrade_home(&dir).expect("a genesis nobody ran");
    assert!(up.converted.is_none() && up.height == 0);
    let _ = std::fs::remove_dir_all(&home);
}

// --- a bundle certifies the state after its last block --------------

/// Three of the dev genesis's four validators: a quorum.
fn dev_signers() -> Vec<(u64, [u8; 32])> {
    (0..3u8)
        .map(|i| (u64::from(i), crate::block::dev_consensus_secret(i)))
        .collect()
}

/// The dev genesis at height 0 and two certified empty blocks above it.
fn dev_bundle() -> SnapshotBundle {
    certified_bundle(crate::serve::dev_genesis(4), 0, vec![(30, vec![]), (31, vec![])], &dev_signers())
}

fn refused(bundle: &SnapshotBundle) -> String {
    match certified_state(bundle) {
        Ok(c) => panic!("a bundle certifying nothing was taken at height {}", c.height),
        Err(e) => e.to_string(),
    }
}

/// **A bundle certifies the state after its last block**: its height, its
/// commitment (what `/head` serves on a node there, which no block claims
/// yet) and the day of that block's time, through the envelope's bytes.
#[test]
fn a_bundle_certifies_the_state_after_its_last_block() {
    let bundle = SnapshotBundle::decode(&dev_bundle().encode().expect("encodes")).expect("decodes");
    let certified = certified_state(&bundle).expect("a certified bundle");
    let mut replica = Replica::new(crate::serve::dev_genesis(4));
    for (bytes, _) in &bundle.blocks {
        replica.commit_block(&Block::decode(bytes).expect("a block")).expect("commits");
    }
    assert_eq!((certified.height, certified.app_hash), (2, replica.app_hash()));
    assert_eq!(certified.last_time_secs, 31);
    assert_eq!(certified.halt_day, edet_kernel::constants::epoch_at(31));
    assert_eq!(
        edet_state::codec::encode(&certified.state).expect("encodes"),
        edet_state::codec::encode(&replica.state).expect("encodes")
    );
}

/// **A bundle written under another protocol is refused by name**, before
/// a byte its protocol shapes is read. A bundle is converted by nothing:
/// a change of the state's shape is crossed by `upgrade` at a halt.
///
/// Mutation that bites: decode the state before the protocol check; the
/// second bundle is refused as a state that does not decode.
#[test]
fn a_bundle_under_another_protocol_is_refused_by_name() {
    let speaks = edet_state::codec::PROTOCOL_VERSION;
    let mut bundle = dev_bundle();
    bundle.protocol = speaks + 1;
    let named = format!(
        "written under protocol {}, this build speaks {speaks}, and no conversion from {} exists",
        speaks + 1,
        speaks + 1
    );
    assert!(refused(&bundle).contains(&named), "{}", refused(&bundle));
    bundle.state = vec![0xff; 3];
    assert!(refused(&bundle).contains(&named), "{}", refused(&bundle));
}

/// **A file of an earlier envelope shape is refused by name at the read**,
/// not as bytes that do not decode: the protocol leads the envelope and is
/// read first, so a bundle whose later fields differ from this build's
/// still says which protocol wrote it.
///
/// Mutation that bites: decode the whole envelope before looking at the
/// protocol; the old-shape file ends short and is refused as "not a
/// snapshot bundle: io error: unexpected end of file".
#[test]
fn a_bundle_of_an_earlier_envelope_shape_is_refused_by_name_at_the_read() {
    #[derive(Serialize)]
    struct EarlierEnvelope {
        protocol: u32,
        chain_id: String,
        height: u64,
        state: Vec<u8>,
        blocks: Vec<(Vec<u8>, Vec<u8>)>,
    }
    let speaks = edet_state::codec::PROTOCOL_VERSION;
    let earlier = EarlierEnvelope {
        protocol: speaks - 1,
        chain_id: crate::block::DEV_CHAIN_ID.to_string(),
        height: 0,
        state: vec![1, 2, 3],
        blocks: Vec::new(),
    };
    let bytes = edet_state::codec::encode(&earlier).expect("encodes");
    let named = format!(
        "written under protocol {}, this build speaks {speaks}, and no conversion from {} exists",
        speaks - 1,
        speaks - 1
    );
    let err = SnapshotBundle::decode(&bytes).err().expect("refused").to_string();
    assert!(err.contains(&named), "{err}");
    let truncated = SnapshotBundle::decode(&bytes[..2]).err().expect("refused").to_string();
    assert!(truncated.contains("not a snapshot bundle"), "{truncated}");
}

/// **A bundle that does not certify its state is refused, and says
/// why**: blocks out of order, a certificate deciding another value, one
/// short of a quorum, a state altered under its certified block, no block
/// at all, a state of another chain than the envelope names.
///
/// Mutation that bites: drop the `value_id` comparison; the certificate
/// for another block verifies (it is a quorum's) and the bundle's own
/// block commits.
#[test]
fn a_bundle_that_certifies_nothing_is_refused() {
    let mut swapped = dev_bundle();
    swapped.blocks.swap(0, 1);
    assert!(refused(&swapped).contains("height 2 where height 1 comes next"), "{}", refused(&swapped));

    let mut other_value = dev_bundle();
    let genesis_hash = Replica::new(crate::serve::dev_genesis(4)).app_hash();
    let other = Block { height: 1, time_secs: 32, app_hash: genesis_hash, txs: Vec::new() };
    other_value.blocks[0].1 = certify(crate::block::DEV_CHAIN_ID, &other, &dev_signers());
    assert!(refused(&other_value).contains("decides another value"), "{}", refused(&other_value));

    let mut short = dev_bundle();
    let first = Block::decode(&short.blocks[0].0).expect("a block");
    short.blocks[0].1 = certify(crate::block::DEV_CHAIN_ID, &first, &dev_signers()[..2]);
    assert!(refused(&short).contains("does not verify"), "{}", refused(&short));

    let mut altered = dev_bundle();
    let mut state: edet_state::State = edet_state::codec::decode(&altered.state).expect("a state");
    state.next_proposal += 1;
    altered.state = edet_state::codec::encode(&state).expect("encodes");
    assert!(refused(&altered).contains("does not commit on the state below it"), "{}", refused(&altered));

    let mut bare = dev_bundle();
    bare.blocks.clear();
    assert!(refused(&bare).contains("certified by the block above it"), "{}", refused(&bare));

    let mut renamed = dev_bundle();
    renamed.chain_id = "edet-elsewhere".into();
    assert!(refused(&renamed).contains("its state names chain"), "{}", refused(&renamed));
}

// --- every frozen chain exports -------------------------------------

/// A home of the dev genesis that committed `blocks` certified empty
/// blocks through a real store snapshotting every `interval`, stamped
/// with this build's protocol, and the app hash its replica holds at the
/// top.
fn certified_home(name: &str, blocks: u64, interval: u64) -> (std::path::PathBuf, [u8; 32]) {
    let home = std::env::temp_dir().join(format!("edet-export-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let mut replica = Replica::open(home.join("edet-store"), crate::serve::dev_genesis(4), interval).expect("a store");
    for h in 1..=blocks {
        let block = Block { height: h, time_secs: 30 + h, app_hash: replica.app_hash(), txs: Vec::new() };
        let certificate = certify(crate::block::DEV_CHAIN_ID, &block, &dev_signers());
        replica
            .commit_block_with_certificate(&block, &certificate)
            .expect("a certified block commits");
    }
    let top = replica.app_hash();
    drop(replica);
    crate::engine_node::write_protocol_stamp(&home).expect("a stamped home");
    (home, top)
}

fn snapshots(home: &std::path::Path) -> (Option<u64>, Option<u64>) {
    let store = crate::store::Store::open_read_only(home.join("edet-store")).expect("the store");
    (
        store.read_snapshot().expect("reads").map(|(h, _)| h),
        store.read_previous_snapshot().expect("reads").map(|(h, _)| h),
    )
}

/// **A chain that stopped at a snapshot's height is exported from the
/// snapshot before it**: no certified block stands above the latest, and a
/// stopped chain commits none, so the file starts from the snapshot the
/// latest replaced, carries the interval above it, and certifies the state
/// at the top, the commitment the store's own replica holds. A home past
/// its latest snapshot is exported from the latest, as ever.
///
/// Mutation that bites: refuse where the latest has no block above it, as
/// `export_snapshot` did; the stopped chain cannot be exported.
#[test]
fn a_chain_stopped_at_a_snapshot_is_exported_from_the_snapshot_before_it() {
    let (home, top) = certified_home("stopped-at-a-snapshot", 16, 8);
    assert_eq!(snapshots(&home), (Some(16), Some(8)), "fixture: stopped at its second snapshot");
    let out = home.join("bundle.bin");
    assert_eq!(export_snapshot(&home, &out).expect("exported"), (8, 16));
    let bundle = SnapshotBundle::decode(&std::fs::read(&out).expect("the file")).expect("a bundle");
    assert_eq!((bundle.height, bundle.blocks.len()), (8, 8), "the previous snapshot and the interval above it");
    let certified = certified_state(&bundle).expect("it certifies");
    assert_eq!((certified.height, certified.app_hash), (16, top), "the state the stopped chain stands at");
    assert_eq!(bundle.head, 16, "and its exporter's head is where it stopped");
    let _ = std::fs::remove_dir_all(&home);

    let (home, top) = certified_home("past-a-snapshot", 18, 8);
    let out = home.join("bundle.bin");
    assert_eq!(export_snapshot(&home, &out).expect("exported"), (16, 18), "the latest, with a block above it");
    let bundle = SnapshotBundle::decode(&std::fs::read(&out).expect("the file")).expect("a bundle");
    assert_eq!(certified_state(&bundle).expect("it certifies").app_hash, top);
    assert_eq!(bundle.head, 18, "the file says where its exporter stood: the top it carries");
    let _ = std::fs::remove_dir_all(&home);
}

/// **An export refused says which case it is**: a home stopped at its
/// first snapshot keeps no earlier one, and a home whose previous
/// snapshot is not certified up to the latest names the height it lacks.
#[test]
fn a_home_with_no_exportable_snapshot_says_which_case_it_is() {
    let (home, _) = certified_home("first-snapshot", 8, 8);
    assert_eq!(snapshots(&home), (Some(8), None), "fixture: one snapshot, at the top");
    let why = export_snapshot(&home, &home.join("bundle.bin"))
        .expect_err("refused")
        .to_string();
    assert!(
        why.contains(
            "the snapshot is at height 8, this store holds no certified block above it and keeps no \
                      earlier snapshot"
        ),
        "{why}"
    );
    let _ = std::fs::remove_dir_all(&home);

    let (home, _) = certified_home("uncertified", 16, 8);
    std::fs::remove_file(home.join("edet-store").join("certificates.bin")).expect("the certificates");
    let why = export_snapshot(&home, &home.join("bundle.bin"))
        .expect_err("refused")
        .to_string();
    assert!(
        why.contains("the one before it, at height 8, is certified only to height 8") && why.contains("at height 9"),
        "{why}"
    );
    let _ = std::fs::remove_dir_all(&home);
}
