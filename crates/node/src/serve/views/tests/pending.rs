//! Tests of the pending-signature view.

use edet_state::types::Party;

use crate::serve::core::NodeCore;
use crate::serve::pending::{Ed25519, PendingSignReq};

use super::pending;

#[test]
fn pending_view_refuses_a_non_member_viewer_and_allows_the_member_or_a_validator() {
    use ed25519_dalek::{Signer, SigningKey};

    let sk0 = SigningKey::from_bytes(&[21u8; 32]);
    let sk1 = SigningKey::from_bytes(&[22u8; 32]);
    let mut st = edet_state::State::default();
    st.add_seed_member(vec![sk0.verifying_key().to_bytes()], 25_000.0)
        .expect("member 0");
    st.add_seed_member(vec![sk1.verifying_key().to_bytes()], 25_000.0)
        .expect("member 1");
    st.add_seed_member(vec![[23u8; 32]], 25_000.0).expect("member 2 (bystander)");
    st.add_seed_member(vec![[24u8; 32]], 25_000.0).expect("member 3 (validator)");
    st.set_consensus_key(3, [0xC3u8; 32]).expect("consensus key");
    st.set_genesis_validator(3, 1).expect("member 3 is a validator");

    let tx = edet_state::Tx::Sale {
        seller: Party::Member(1),
        buyer: Party::Member(0),
        amount: 20.0,
        maturity_epochs: 30,
        arb: None,
        offline: None,
    };
    let nonce = crate::block::counter_nonce(0);
    let not_after_epoch = 30;
    let digest = crate::block::tx_digest(crate::block::DEV_CHAIN_ID, &tx, &nonce, not_after_epoch).expect("digest");
    let req = PendingSignReq {
        tx,
        nonce,
        not_after_epoch,
        required: vec![Party::Member(0), Party::Member(1)],
        min_sigs: 2,
        signer: sk0.verifying_key().to_bytes(),
        signature: sk0.sign(&digest).to_bytes().to_vec(),
        invite: None,
    };
    let core = NodeCore::new(0, st);
    let state_snapshot = core.replica.state.clone();
    let _ = core.pending().sign(&Ed25519, &state_snapshot, req, 1_000);

    // Anonymous: refused.
    assert!(pending(&core, 0, None).get("error").is_some(), "an anonymous viewer must be refused");
    // A bystander member (authenticated, not member 0, not a validator): refused.
    assert!(pending(&core, 0, Some(2)).get("error").is_some(), "a non-member viewer must be refused");
    // The member themself: allowed.
    let mine = pending(&core, 0, Some(0));
    assert!(mine.get("error").is_none(), "the member themself must be allowed");
    assert_eq!(mine["mine"].as_array().map(|a| a.len()), Some(1));
    // A validator, even though uninvolved: allowed (the validator carve-out).
    assert!(pending(&core, 0, Some(3)).get("error").is_none(), "a validator must be allowed");
}
