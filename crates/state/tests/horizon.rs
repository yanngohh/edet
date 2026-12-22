//! The cover horizon: a seed member's exposure in TIME, bounded from the
//! acceptance epoch and never from now. Every scene drives the real
//! transition function, audited after each call.

mod common;

use common::*;
use edet_kernel::constants as k;
use edet_state::errors::*;
use edet_state::tx::Tx;
use edet_state::types::*;

fn kk(id: MemberId) -> Key {
    key(id as usize)
}

fn accept(c: &mut Chain, creditor: MemberId, debtor: MemberId, amount: f64, maturity_epochs: u64) -> ContractId {
    let id = c.st.next_contract;
    c.ok(
        Tx::Sale {
            seller: Party::Member(creditor),
            buyer: Party::Member(debtor),
            amount,
            maturity_epochs,
            arb: None,
            offline: None,
        },
        &[kk(creditor), kk(debtor)],
    );
    id
}

/// Mutation that bites: drop the horizon test in `book`.
#[test]
fn a_claim_past_the_horizon_is_booked_uncovered_though_capacity_carries_it() {
    let mut c = Chain::founded(1, 2);
    let (u, cr, d) = (0, 1, 2);
    c.back(u, cr, 1000.0);
    c.back(cr, d, 500.0);
    let h = c.st.params.cover_horizon_epochs();
    assert_eq!(h, k::COVER_HORIZON_EPOCHS);
    let at = accept(&mut c, cr, d, 100.0, h);
    assert!(c.st.contracts[&at].covered, "at the horizon it is covered");
    let past = accept(&mut c, cr, d, 100.0, h + 1);
    assert!(!c.st.contracts[&past].covered, "one epoch past it, uncovered, with 400 of capacity to spare");
    assert_eq!(c.cap(d), 400.0, "and it reserved nothing");
}

/// The dial: refused outside its range, walked one step an enactment (the
/// cooldown waived here; `tests/governance.rs` walks it with the cooldown
/// between), and read by the next acceptance once enacted.
#[test]
fn the_horizon_is_governed_inside_its_range_and_the_next_acceptance_reads_it() {
    let mut c = Chain::founded(2, 2);
    c.st.params.gov_cooldown_epochs = 0;
    let (a, cr, d) = (0, 2, 3);
    c.back(a, cr, 1000.0);
    c.back(cr, d, 500.0);
    for bad in
        [k::MIN_TERM_EPOCHS as f64 - 1.0, k::MIN_MATURITY_EPOCHS as f64 - 1.0, k::MAX_HORIZON_EPOCHS as f64 + 1.0]
    {
        c.err(
            Tx::Propose { author: a, kind: ProposalKind::ParamChange { key: ParamKey::CoverHorizon, value: bad } },
            &[kk(a)],
            ET_GOV_OUT_OF_RANGE,
        );
    }
    for value in [183.0, 92.0, 90.0] {
        c.ok(
            Tx::Propose { author: a, kind: ProposalKind::ParamChange { key: ParamKey::CoverHorizon, value } },
            &[kk(a)],
        );
        let pid = *c.st.proposals.keys().max().unwrap();
        c.ok(Tx::Assent { member: a, proposal: pid }, &[kk(a)]);
        assert!(!c.st.proposals[&pid].enacted, "half the seed is a tie, and a tie fails");
        c.ok(Tx::Assent { member: 1, proposal: pid }, &[kk(1)]);
        assert!(c.st.proposals[&pid].enacted, "both founders enact");
    }
    assert_eq!(c.st.params.cover_horizon_epochs(), 90);
    let inside = accept(&mut c, cr, d, 100.0, 90);
    assert!(c.st.contracts[&inside].covered);
    let past = accept(&mut c, cr, d, 100.0, 91);
    assert!(!c.st.contracts[&past].covered);
}

/// **The horizon never falls inside the chain's term.** Every purchase names a
/// maturity of at least one term, so a horizon below it covers nothing: a
/// credit freeze enacted as a term. A community founded on a long term
/// refuses a horizon its static range admits, and a value stored inside the
/// term is read as the term.
///
/// Mutation that bites: drop the `CoverHorizon` term check in
/// `apply::propose`; the proposal is admitted.
#[test]
fn the_horizon_never_falls_inside_the_chains_term() {
    let mut c = Chain::founded(2, 2);
    let a = 0;
    c.st.params.min_maturity_epochs = 60;
    c.err(
        Tx::Propose { author: a, kind: ProposalKind::ParamChange { key: ParamKey::CoverHorizon, value: 45.0 } },
        &[kk(a)],
        ET_GOV_OUT_OF_RANGE,
    );
    c.st.params.cover_horizon = 45.0;
    assert_eq!(c.st.params.cover_horizon_epochs(), 60, "a stored value inside the term reads as the term");
}
