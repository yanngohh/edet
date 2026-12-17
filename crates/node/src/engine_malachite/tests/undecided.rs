//! Tests of the undecided value carried between validators: its export and adoption.

use ed25519_dalek::SigningKey;
use malachitebft_app_channel::app::types::ProposedValue;
use malachitebft_core_types::{Context, NilOrVal, PolkaCertificate, Round, SignedVote, Validity, VoteType};
use malachitebft_signing::Signer as _;

use crate::block::{dev_secret, Block, SignedTx};
use crate::engine_context::{EdetAddress, EdetContext, EdetHeight, EdetSigningProvider, EdetValue, EdetValueId};
use crate::engine_malachite::undecided::{adopt_undecided, export_undecided, Backing, HeldValue, UndecidedFile};
use crate::replica::Replica;

// --- an undecided value carried: export-undecided, adopt-undecided ----

/// A prevote (or precommit) for `id` at `round` of `height`, signed by dev
/// validator `i`'s consensus key on the dev chain.
fn dev_vote(i: u8, vote_type: VoteType, height: u64, round: u32, id: EdetValueId) -> SignedVote<EdetContext> {
    let (at, r, from) = (EdetHeight::new(height), Round::new(round), EdetAddress(u64::from(i)));
    let vote = match vote_type {
        VoteType::Prevote => EdetContext::default().new_prevote(at, r, NilOrVal::Val(id), from),
        VoteType::Precommit => EdetContext::default().new_precommit(at, r, NilOrVal::Val(id), from),
    };
    let signing = EdetSigningProvider::new(
        SigningKey::from_bytes(&crate::block::dev_consensus_secret(i)),
        crate::block::DEV_CHAIN_ID.to_string(),
    );
    futures::executor::block_on(signing.sign_vote(vote))
        .unwrap()
        .expect("a held key never declines")
}

/// `block` at `round` with the prevotes of `prevoters` and the precommits
/// of `precommitters`, as a file carries it.
fn carried(block: &Block, round: u32, prevoters: &[u8], precommitters: &[u8]) -> HeldValue {
    let id = EdetValueId(block.hash().unwrap());
    let votes = |of: &[u8], t: VoteType| -> Vec<(u64, Vec<u8>)> {
        of.iter()
            .map(|&i| (u64::from(i), dev_vote(i, t, block.height, round, id).signature.0.to_vec()))
            .collect()
    };
    HeldValue {
        round,
        block: block.encode().unwrap(),
        prevotes: votes(prevoters, VoteType::Prevote),
        precommits: votes(precommitters, VoteType::Precommit),
    }
}

/// A four-validator dev testnet under a fresh scratch directory, and the
/// commitment its genesis ledger holds: what block 1 claims.
fn adopt_testnet(name: &str) -> (std::path::PathBuf, [u8; 32]) {
    let home = std::env::temp_dir().join(format!(
        "edet-adopt-{name}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&home);
    crate::engine_node::write_testnet(&home, 4).expect("a testnet");
    let dir = home.join("0");
    let genesis = crate::engine_node::EdetApp::at(dir.clone(), None)
        .load_genesis()
        .expect("its genesis");
    let state = crate::engine_node::genesis_state(&genesis).expect("its state");
    let replica = Replica::open(dir.join("edet-store"), state, 0).expect("its store");
    (home, replica.app_hash())
}

fn undecided_file(height: u64, values: Vec<HeldValue>) -> UndecidedFile {
    UndecidedFile {
        protocol: edet_state::codec::PROTOCOL_VERSION,
        chain_id: crate::block::DEV_CHAIN_ID.to_string(),
        height,
        values,
    }
}

fn write_file(home: &std::path::Path, file: &UndecidedFile) -> std::path::PathBuf {
    let path = home.join(format!("value-{}.bin", file.values.len()));
    std::fs::write(&path, file.encode().unwrap()).unwrap();
    path
}

fn adopt_refused(dir: &std::path::Path, file: &std::path::Path) -> String {
    match adopt_undecided(dir, Some(file)) {
        Ok(done) => panic!("adopted {} value(s) for height {}", done.adopted.len(), done.height),
        Err(e) => e.to_string(),
    }
}

/// **A value is adopted only where a polka (or a decision) of the set the
/// home's own ledger names backs it**, and only the values that pass are
/// written: three of four prevotes adopt a value, three precommits adopt
/// one as decided, and a value one prevote short of the quorum, one whose
/// votes name a validator outside the set, one whose signature a member of
/// the set never made, one claiming another state, one carrying an amount
/// that is not a number and one whose bytes are not its block's encoding
/// are each refused by name and never reach the cache. A second adoption
/// keeps what the cache holds and writes it once.
///
/// Mutation that bites: let `backing` accept any prevotes (skip the polka
/// certificate's check): the value one short is written. Drop the canonical
/// check from `judge_value`: the padded value is written under an id no
/// other path derives.
#[test]
fn a_value_is_adopted_only_where_a_polka_of_the_ledgers_set_backs_it() {
    let (home, app_hash) = adopt_testnet("backed");
    let dir = home.join("0");
    let block = |time_secs: u64, txs: Vec<SignedTx>| Block { height: 1, time_secs, app_hash, txs };
    let polka = block(30, vec![]);
    let decided = block(31, vec![]);
    let short = block(32, vec![]);
    let stranger = block(33, vec![]);
    let forged = block(34, vec![]);
    let elsewhere = Block { app_hash: [9; 32], ..block(35, vec![]) };
    let nan = crate::block::sign_tx(
        crate::block::DEV_CHAIN_ID,
        edet_state::Tx::DeclareSeed { member: 0, seed: f64::NAN },
        crate::block::counter_nonce(1),
        30,
        &[dev_secret(0)],
    )
    .expect("sign");
    let not_a_number = block(36, vec![nan]);
    let padded = block(37, vec![]);
    let id = |b: &Block| EdetValueId(b.hash().unwrap());

    let mut outside = carried(&stranger, 0, &[0, 1], &[]);
    let foreign = dev_vote(7, VoteType::Prevote, 1, 0, id(&stranger));
    outside.prevotes.push((7, foreign.signature.0.to_vec()));
    let mut unsigned = carried(&forged, 0, &[0, 1, 2], &[]);
    unsigned.prevotes[2].1 = dev_vote(3, VoteType::Prevote, 1, 0, id(&forged)).signature.0.to_vec();
    let mut extended = carried(&padded, 0, &[0, 1, 2], &[]);
    extended.block.push(0);
    let file = undecided_file(
        1,
        vec![
            carried(&polka, 2, &[0, 1, 2], &[]),
            carried(&decided, 1, &[], &[0, 2, 3]),
            carried(&short, 0, &[0, 1], &[]),
            outside,
            unsigned,
            carried(&elsewhere, 0, &[0, 1, 2], &[]),
            carried(&not_a_number, 0, &[0, 1, 2], &[]),
            extended,
        ],
    );
    let path = write_file(&home, &file);
    let done = adopt_undecided(&dir, Some(&path)).expect("the backed values are adopted");
    assert_eq!((done.height, done.tip, done.kept), (1, 0, 0));
    let backing_of = |b: &Block| done.adopted.iter().find(|(v, _)| *v == id(b)).map(|(_, k)| *k);
    assert_eq!(backing_of(&polka), Some(Backing { round: 2, decided: false, power: 3, total: 4 }));
    assert_eq!(backing_of(&decided), Some(Backing { round: 1, decided: true, power: 3, total: 4 }));
    assert_eq!(done.adopted.len(), 2, "{:?}", done.refused);
    let refusal = |b: &Block, says: &str| {
        let line = done.refused.iter().find(|l| l.contains(&format!("value {}", id(b))));
        assert!(line.is_some_and(|l| l.contains(says)), "value {} not refused for {says}: {:?}", id(b), done.refused);
    };
    refusal(&short, "Not enough voting power has signed the certificate: signed=2, total=4");
    refusal(&stranger, "not in the validator set");
    refusal(&forged, "Invalid polka signature");
    refusal(&elsewhere, "claims app hash");
    refusal(&not_a_number, "not a finite number");
    assert!(
        done.refused.iter().any(|l| l.contains("not the block's canonical encoding")),
        "the padded bytes: {:?}",
        done.refused
    );
    let (height, held) = crate::store::read_undecided(dir.join("edet-store")).expect("the cache is written");
    let mut held: Vec<EdetValueId> = held.iter().map(id).collect();
    held.sort();
    let mut want = vec![id(&polka), id(&decided)];
    want.sort();
    assert_eq!((height, held), (1, want.clone()), "only what passed is written");

    let again = adopt_undecided(&dir, Some(&path)).expect("adopted again");
    assert_eq!(again.kept, 2, "the cache's own blocks are kept");
    let (_, held) = crate::store::read_undecided(dir.join("edet-store")).expect("the cache");
    assert_eq!(held.len(), 2, "and not written twice");
    let _ = std::fs::remove_dir_all(&home);
}

/// **An adoption is refused, in its order, each by its own message, and
/// writes nothing**: a home a running node holds (before the file is
/// read), a home stamped with another protocol, a file written under
/// another, a file for another chain, a height the home has committed and
/// a height it is behind; and a file whose every value fails writes no
/// cache at all.
///
/// Mutation that bites: drop `refuse_if_held` from `adopt_undecided`; the
/// held home is read (the missing file is the refusal). Let `height <=
/// tip` through: the file for height 0 is judged, and no refusal says it
/// is committed.
#[test]
fn an_adoption_is_refused_by_name_and_writes_nothing() {
    let (home, app_hash) = adopt_testnet("refused");
    let dir = home.join("0");
    let value = Block { height: 1, time_secs: 30, app_hash, txs: vec![] };
    let cache = dir.join("edet-store").join("undecided.bin");

    let holder = crate::store::Store::open(dir.join("edet-store")).expect("held as a running node holds it");
    let why = adopt_refused(&dir, &home.join("no-such-file"));
    assert!(why.contains("held by another process"), "before the file is read: {why}");
    drop(holder);

    let stamp = dir.join("edet-store").join("protocol");
    std::fs::write(&stamp, "18\n").unwrap();
    let path = write_file(&home, &undecided_file(1, vec![carried(&value, 0, &[0, 1, 2], &[])]));
    assert!(adopt_refused(&dir, &path).contains("written under protocol 18"), "the home's stamp");
    crate::engine_node::write_protocol_stamp(&dir).unwrap();

    let mut other = undecided_file(1, vec![carried(&value, 0, &[0, 1, 2], &[])]);
    other.protocol += 1;
    let path = write_file(&home, &other);
    let why = adopt_refused(&dir, &path);
    assert!(why.contains(&format!("written under protocol {}", other.protocol)), "the file's protocol: {why}");

    let mut other = undecided_file(1, vec![carried(&value, 0, &[0, 1, 2], &[])]);
    other.chain_id = "edet-elsewhere".into();
    let path = write_file(&home, &other);
    assert!(adopt_refused(&dir, &path).contains("is for chain \"edet-elsewhere\""));

    let path = write_file(&home, &undecided_file(0, vec![carried(&value, 0, &[0, 1, 2], &[])]));
    assert!(adopt_refused(&dir, &path).contains("already committed"));
    let ahead = Block { height: 2, ..value.clone() };
    let path = write_file(&home, &undecided_file(2, vec![carried(&ahead, 0, &[0, 1, 2], &[])]));
    assert!(adopt_refused(&dir, &path).contains("behind, sync it first"));

    let path = write_file(&home, &undecided_file(1, vec![carried(&value, 0, &[0], &[])]));
    assert!(adopt_refused(&dir, &path).contains("nothing adopted for height 1, and nothing written"));
    assert!(!cache.exists(), "no refusal wrote the cache");
    let _ = std::fs::remove_dir_all(&home);
}

/// A consensus log at `height` holding `inputs`, at `dir/wal/consensus.wal`,
/// written by upstream's own log and entry encoding.
fn write_consensus_log(
    dir: &std::path::Path,
    height: u64,
    inputs: Vec<malachitebft_app_channel::app::consensus::Input<EdetContext>>,
) {
    std::fs::create_dir_all(dir.join("wal")).unwrap();
    let mut log = malachitebft_app_channel::app::wal::Log::open(dir.join("wal").join("consensus.wal")).unwrap();
    log.reset(height).unwrap();
    for input in inputs {
        let mut buf = Vec::new();
        malachitebft_app_channel::app::engine::wal::encode_entry(input, &crate::engine_codec::EdetCodec, &mut buf)
            .unwrap();
        log.append(&buf).unwrap();
    }
    log.flush().unwrap();
}

/// **The export carries what a running validator's consensus log backs,
/// and the stopped one adopts it**: read beside a node that holds its log
/// open, through a copy, so the live log is neither locked nor changed;
/// the value three validators prevoted is carried with their signatures,
/// the value one prevoted is said and left; the adoption on another home
/// takes the carried value, and a home whose own log holds the votes
/// adopts it without a file.
///
/// Mutation that bites: open the live log in `gather` instead of a copy;
/// the node's own lock refuses the export. Leave the polka certificate's
/// signatures out of `read_log_copy`: the value it alone backs is not
/// carried.
#[test]
fn an_export_carries_what_the_consensus_log_backs_and_another_validator_adopts_it() {
    use malachitebft_app_channel::app::consensus::Input;
    let (home, app_hash) = adopt_testnet("export");
    let (src, dst) = (home.join("0"), home.join("1"));
    let locked = Block { height: 1, time_secs: 30, app_hash, txs: vec![] };
    let certified = Block { height: 1, time_secs: 31, app_hash, txs: vec![] };
    let lone = Block { height: 1, time_secs: 32, app_hash, txs: vec![] };
    let id = |b: &Block| EdetValueId(b.hash().unwrap());
    crate::store::write_undecided(src.join("edet-store"), 1, &[locked.clone(), lone.clone()]).unwrap();
    let polka = PolkaCertificate::new(
        EdetHeight::new(1),
        Round::new(1),
        id(&certified),
        [1u8, 2, 3]
            .iter()
            .map(|&i| dev_vote(i, VoteType::Prevote, 1, 1, id(&certified)))
            .collect(),
    );
    let proposed = ProposedValue {
        height: EdetHeight::new(1),
        round: Round::new(1),
        valid_round: Round::Nil,
        proposer: EdetAddress(1),
        value: EdetValue::from_block(certified.clone()).unwrap(),
        validity: Validity::Invalid,
    };
    let mut inputs: Vec<Input<EdetContext>> = [0u8, 1, 2]
        .iter()
        .map(|&i| Input::Vote(dev_vote(i, VoteType::Prevote, 1, 0, id(&locked))))
        .collect();
    inputs.push(Input::Vote(dev_vote(3, VoteType::Prevote, 1, 0, id(&lone))));
    inputs.push(Input::ProposedValue(proposed, malachitebft_app_channel::app::types::core::ValueOrigin::Consensus));
    inputs.push(Input::PolkaCertificate(polka));
    write_consensus_log(&src, 1, inputs);
    let live = src.join("wal").join("consensus.wal");
    let before = std::fs::read(&live).unwrap();
    let running = malachitebft_app_channel::app::wal::Log::open(&live).expect("the node holds its log open");

    let out = home.join("carried.bin");
    let done = export_undecided(&src, &out).expect("exported beside the running node");
    assert_eq!(done.height, 1);
    let mut carried: Vec<(EdetValueId, Backing)> = done.carried.clone();
    carried.sort_by_key(|(v, _)| *v);
    let mut want = vec![
        (id(&locked), Backing { round: 0, decided: false, power: 3, total: 4 }),
        (id(&certified), Backing { round: 1, decided: false, power: 3, total: 4 }),
    ];
    want.sort_by_key(|(v, _)| *v);
    assert_eq!(carried, want, "{:?}", done.left);
    assert!(
        done.left
            .iter()
            .any(|l| l.contains(&format!("value {}", id(&lone))) && l.contains("signed=1")),
        "the lone prevote is said and left: {:?}",
        done.left
    );
    drop(running);
    assert_eq!(std::fs::read(&live).unwrap(), before, "the live log is untouched");

    let adopted = adopt_undecided(&dst, Some(&out)).expect("the other validator adopts it");
    let mut ids: Vec<EdetValueId> = adopted.adopted.iter().map(|(v, _)| *v).collect();
    ids.sort();
    let mut want_ids = vec![id(&locked), id(&certified)];
    want_ids.sort();
    assert_eq!(ids, want_ids);

    let own = adopt_undecided(&src, None).expect("its own log backs it");
    assert_eq!((own.kept, own.adopted.len()), (2, 2), "the cache's two blocks kept, the two backed adopted");
    let (_, held) = crate::store::read_undecided(src.join("edet-store")).expect("the cache");
    assert_eq!(held.len(), 3, "the locked value is not written twice, the certified one joins it");
    let _ = std::fs::remove_dir_all(&home);
}
