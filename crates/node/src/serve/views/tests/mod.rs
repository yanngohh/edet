//! Tests of the state views, with the fixtures they share.

use edet_state::apply;
use edet_state::types::Party;

use super::*;

// --- regression pass: the visibility matrix ------------------------

/// A sealed genesis (`seal_amounts = 1.0`) with 4 members that do NOT all
/// become validators (unlike `dev_genesis`, which seats every founder as
/// a validator — useless for testing the "authenticated but not a
/// validator, not a party" cell of the matrix): 0 is the debtor, 1 the
/// creditor, 2 an unrelated bystander member, 3 a validator uninvolved
/// in the contract. Returns the built `NodeCore` and the one contract.
fn visibility_fixture() -> (NodeCore, edet_state::types::Contract) {
    let mut st = edet_state::State::default();
    for i in 0..4u8 {
        st.add_seed_member(vec![[i; 32]], 25_000.0).expect("add member");
    }
    st.set_consensus_key(3, [0xC3u8; 32]).expect("consensus key");
    st.set_genesis_validator(3, 1).expect("member 3 is a validator");
    st.params.seal_amounts = 1.0;
    st.begin_block(60);
    apply(
        &mut st,
        edet_state::Tx::Sale {
            seller: Party::Member(1),
            buyer: Party::Member(0),
            amount: 30.0,
            maturity_epochs: 30,
            arb: None,
            offline: None,
        },
        [2u8; 32],
        30,
        &[[0u8; 32], [1u8; 32]],
        60,
    )
    .expect("accept should succeed");
    let c = st.contracts.values().next().map(|c| (**c).clone()).expect("contract created");
    let core = NodeCore::new(0, st);
    (core, c)
}

/// A leg of `member`'s own in `st`, owed `outstanding` and lent `lent`,
/// dated at epoch 0, written beside the book's rows the way a default's
/// substitution writes one (debtor == creditor, owed to the community,
/// expired).
fn insert_leg(st: &mut edet_state::State, member: u64, outstanding: f64, lent: f64) -> u64 {
    let mut c = st.contracts.values().next().map(|c| (**c).clone()).expect("a row to copy");
    let id = st.contracts.keys().max().copied().unwrap_or(0) + 1 + member;
    c.id = id;
    c.debtor = member;
    c.creditor = member;
    c.owed = Owed::Community;
    c.status = ContractStatus::Expired;
    c.covered = false;
    c.outstanding = edet_state::State::to_minor(outstanding);
    c.original = c.outstanding;
    c.uncovered = c.outstanding;
    c.lent = edet_state::State::to_minor(lent);
    c.maturity_epoch = 0;
    st.contracts.insert(id, c);
    id
}

/// `st` at `extra` epochs past the grace of a leg dated at epoch 0
/// (`LEVY_FRANCHISE_TERMS` terms after its date; at 0 still inside it).
/// Set on the state a view reads, nothing run: the replay ids the
/// fixture's trades wrote are dropped with the window they fall out of.
fn past_the_grace(st: &mut edet_state::State, extra: u64) {
    st.epoch = edet_kernel::constants::LEVY_FRANCHISE_TERMS * st.params.min_maturity_epochs + extra;
    st.applied_by_expiry = Default::default();
}

mod dry_run;
mod head;
mod members;
mod pass;
mod pending;
