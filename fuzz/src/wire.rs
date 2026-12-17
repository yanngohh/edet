//! The three decoders a block, a transaction and a snapshot arrive through.

use edet_node::block::{deterministic_validity, envelope_bytes, shape_validity, Block, SignedTx};
use edet_state::codec::{self, STATE_SHAPE_STAMP};
use edet_state::invariants::audit;
use edet_state::shape;

use crate::scene;

/// The chain id every signature in this crate is bound to: `State::default`'s.
pub const CHAIN: &str = "edet-dev";

/// **`Block::decode`**, the bytes a proposer streams and a peer syncs.
///
/// A block that decodes is held to the rules every voter asks of one: the
/// shape rules must answer (an `Err` is an answer), the signatures must be
/// checkable, and the rules that read the state must answer against one. And it
/// round-trips: what the codec wrote reads back, and writes the same bytes.
pub fn block_decode(data: &[u8]) {
    let Ok(block) = Block::decode(data) else { return };
    let encoded = block.encode().expect("a block that decoded encodes");
    let again = Block::decode(&encoded).expect("what the codec wrote reads back");
    assert_eq!(again.encode().expect("a block that decoded encodes"), encoded, "the encoding is a fixed point");
    assert_eq!(block.hash().expect("hashes"), again.hash().expect("hashes"), "and so is the hash");
    let _ = block.amounts_finite();
    // The rules a voter runs before anything is verified, then the ones that
    // read the parent state, then the signatures: the order the engine asks.
    if shape_validity(&block).is_ok() {
        let _ = block.verify_txs(CHAIN);
        let _ = deterministic_validity(&block, scene::dev_state());
    }
    for stx in &block.txs {
        let _ = envelope_bytes(stx);
    }
}

/// **`/tx`'s body**: the envelope a wallet posts as JSON.
///
/// What parses must be an envelope the node can take apart without panicking,
/// and one the ingress's claim holds of: JSON has no literal for a number that
/// is not finite, so a parsed envelope carries none (`Tx::amounts_finite`). It
/// is also the consensus codec's to write and read back, and JSON's own: what
/// the node writes of an envelope, it reads as the same one. The reader is
/// built with `float_roundtrip`, so that last holds of every finite double,
/// however large.
pub fn tx_json(data: &[u8]) {
    let Ok(stx) = serde_json::from_slice::<SignedTx>(data) else { return };
    assert!(stx.tx.amounts_finite(), "JSON carried an amount that is not a finite number into an envelope");
    let _ = envelope_bytes(&stx);
    let _ = stx.id(CHAIN);
    let _ = stx.hash();
    let _ = stx.is_authenticated(CHAIN);
    let _ = stx.verify(CHAIN);
    let wire = codec::encode(&stx).expect("an envelope that parsed encodes");
    let back: SignedTx = codec::decode(&wire).expect("what the codec wrote reads back");
    assert_eq!(codec::encode(&back).expect("encodes"), wire, "the consensus encoding is a fixed point");
    let json = serde_json::to_vec(&stx).expect("an envelope that parsed writes");
    let again: SignedTx = serde_json::from_slice(&json).expect("what was written reads back");
    assert_eq!(codec::encode(&again).expect("encodes"), wire, "and the envelope that JSON reads back is the same one");
}

/// The id space the audit is built for in `state_decode`: sixteen million.
pub const FLOW_N: usize = 1 << 24;

fn audited(state: &edet_state::State) {
    if state.flow_n() <= FLOW_N {
        let _ = audit(state);
    } else {
        // The clause the audit asks first, without the build behind it.
        let _ = edet_state::invariants::id_space_holds(state);
    }
}

/// **A snapshot's state**: `shape::read` for every shape this build reads, the
/// stamp that names the current one and each retired one, and the snapshot
/// file's header over the same bytes.
///
/// A state that decodes is audited. The audit may answer `Err`; it may not
/// panic, and it may not take the process with it.
///
/// **The id space is the audit's to refuse, and its size the fuzzer's.** The
/// flows the audit builds are sized by `next_member` (`State::flow_n`): past
/// `State::MAX_MEMBER_IDS` the audit refuses the state before it builds
/// anything (`invariants::id_space_holds`, its first clause), and below it a
/// state naming a large id space is audited by an allocation of that size, as
/// a ledger that large would be. A fuzzing process runs under a memory limit,
/// so `FLOW_N` bounds the id space the audit is built for here; a state past
/// it is still asked the clause.
pub fn state_decode(data: &[u8]) {
    for &shape_stamp in shape::RETIRED.iter().chain([&STATE_SHAPE_STAMP]) {
        if let Ok(state) = shape::read(shape_stamp, data) {
            audited(&state);
        }
    }
    // The file's header, the digest checked: a state behind a header that
    // passes is read with the shape the header names.
    if let Ok(snapshot) = edet_node::fuzzing::snapshot_bytes(data) {
        if let Some(stamp) = snapshot.shape.or(Some(STATE_SHAPE_STAMP)) {
            if let Ok(state) = shape::read(stamp, &snapshot.payload) {
                audited(&state);
            }
        }
    }
}
