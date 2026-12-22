//! **φ, the fraction of a payer's conferrable one stake may carry**
//! (`ParamKey::StakeFraction`, `k::STAKE_FRACTION`). Every stake write is
//! `stake(c,d) ← max(stake, min(R, φ·Γ(c)))`, R what the payment paid down and
//! Γ(c) what the payer may confer (its declared seed for a seed member), the
//! conferrable read up to `ceil(R / φ)` (`Params::stake_read_limit`,
//! `Params::stake_cap`). Stakes only get smaller for it, so the cut bound and
//! the Sybil bound stand, and the audit holds every scene here. What it adds:
//! what a seed reaches through any one payee is at most φ of it, through a
//! path k hops deep φ^k of it, and deploying a seed takes at least 1/φ
//! first-hop payees. The invitation's guarantee is a stake like any other.
//!
//! Every other suite founds with φ off (`common::Chain::founded_with`), so a
//! probe's figures are its own rule's; this one founds at the genesis half.

mod common;

use common::*;
use edet_kernel::constants as k;
use edet_state::state::State;
use edet_state::tx::Tx;
use edet_state::types::*;

fn chain(seeds: &[f64], members: usize) -> Chain {
    let mut c = Chain::founded_with(seeds, members);
    c.st.params.stake_fraction = k::STAKE_FRACTION;
    c
}

fn stake(c: &Chain, payer: MemberId, debtor: MemberId) -> f64 {
    State::from_minor(c.st.edges.get(&(payer as usize, debtor as usize)).copied().unwrap_or(0))
}

/// **A payment stakes at most φ of what its payer may confer.** A seed member
/// of 2,500 repaid 2,500 by one debtor stakes it 1,250, half its seed; repaid
/// 1,000 by another, under that half, it stakes the whole 1,000. The debtor's
/// capacity is the stake, so one payee reaches half the seed.
///
/// Mutation that bites: cap the stake by the whole conferrable in
/// `Params::stake_cap` (answer `amount.min(figure)` whatever φ); the first
/// debtor is staked 2,500.
#[test]
fn a_payment_stakes_at_most_phi_of_what_its_payer_may_confer() {
    let mut c = chain(&[SEED], 2);
    c.back(0, 1, SEED);
    assert_eq!(stake(&c, 0, 1), SEED * k::STAKE_FRACTION, "half the seed, on one payment of the whole of it");
    assert_eq!(c.cap(1), SEED * k::STAKE_FRACTION, "and one payee reaches half the seed");
    c.back(0, 2, 1_000.0);
    assert_eq!(stake(&c, 0, 2), 1_000.0, "under φ of the conferrable, the whole payment");
}

/// **A path k hops deep reaches φ^k of the seed.** The seed member stakes P
/// half its seed; P, whose conferrable is then that half, stakes D half of
/// it, a quarter of the seed, whatever D repays P.
///
/// Mutation that bites: read the conferrable up to the amount alone in
/// `Conferrable::stake` (`Params::stake_read_limit` answering `amount`); P is
/// read short and stakes D a quarter of what D repaid.
#[test]
fn a_path_k_hops_deep_reaches_phi_to_the_k_of_the_seed() {
    let mut c = chain(&[SEED], 2);
    let (p, d) = (1u64, 2u64);
    c.back(0, p, SEED);
    assert_eq!(c.cap(p), SEED / 2.0);
    c.back(p, d, SEED);
    assert_eq!(stake(&c, p, d), SEED / 4.0, "φ of P's half");
    assert_eq!(c.cap(d), SEED / 4.0, "so D, two hops deep, reaches φ² of the seed");
}

/// **Deploying a seed takes at least 1/φ first-hop payees.** One payee draws
/// half the seed; a second payee staked the same way carries the other half,
/// and the seed is drawn whole only through both.
///
/// Mutation that bites: `Params::stake_cap` ignoring φ; the first payee draws
/// the whole seed and the second nothing.
#[test]
fn deploying_a_seed_takes_at_least_one_over_phi_payees() {
    let mut c = chain(&[SEED], 4);
    let (p1, p2, h1, h2) = (1u64, 2u64, 3u64, 4u64);
    c.back(0, p1, SEED);
    c.back(0, p2, SEED);
    let first = c.lend(h1, p1, SEED);
    assert_eq!(State::from_minor(c.st.contracts[&first].covered_part()), SEED / 2.0, "one payee draws half");
    let second = c.lend(h2, p2, SEED);
    assert_eq!(State::from_minor(c.st.contracts[&second].covered_part()), SEED / 2.0, "and the other the rest");
    assert_eq!(c.st.committed_total(), SEED, "the seed drawn whole through two payees");
}

/// **The invitation's guarantee is a stake like any other.** An inviter that
/// may confer 1,000 seats a newcomer buying 800: the guarantee stakes the
/// newcomer φ of the inviter's conferrable, 500, the purchase is covered as
/// far as that stake carries, and the rest is the seller's IOU.
///
/// Mutation that bites: read the inviter's whole conferrable in
/// `sale::guarantee`; the 800 is covered whole.
#[test]
fn the_invitations_guarantee_stakes_phi_of_the_inviters_conferrable() {
    let mut c = chain(&[SEED], 1);
    c.back(0, 1, 1_000.0);
    assert_eq!(c.cap(1), 1_000.0);
    let newcomer: Key = [0xD1; 32];
    let row = c.st.next_contract;
    c.ok(
        Tx::Sale {
            seller: Party::Member(1),
            buyer: Party::Key(newcomer),
            amount: 800.0,
            maturity_epochs: MATURITY,
            arb: None,
            offline: None,
        },
        &[newcomer, key(1)],
    );
    let r = c.st.contracts[&row].clone();
    assert_eq!(State::from_minor(r.covered_part()), 500.0, "covered as far as φ of the inviter's 1,000");
    assert_eq!(State::from_minor(r.uncovered), 300.0, "and the rest an IOU to the inviter");
    let n = c.st.member_of_key(&newcomer).expect("the purchase seats the newcomer");
    assert_eq!(stake(&c, 1, n), 500.0, "the guarantee staked φ of what the inviter may confer");
}

/// **φ is a dial a factor of two an enactment, from a sixteenth to one.**
/// From the genesis half, one is a step up and a quarter a step down; an
/// eighth is two steps, refused at the proposal; past either end is refused
/// as on any dial. Enacted, the next stake reads the value in force.
///
/// Mutation that bites: drop `StakeFraction` from `apply::dial_step_holds`;
/// an eighth is proposed in one vote.
#[test]
fn phi_is_a_dial_a_factor_of_two_an_enactment_from_a_sixteenth_to_one() {
    use edet_state::errors::*;
    let mut c = chain(&[SEED], 1);
    c.st.params.gov_cooldown_epochs = 0;
    let propose =
        |value: f64| Tx::Propose { author: 0, kind: ProposalKind::ParamChange { key: ParamKey::StakeFraction, value } };
    c.err(propose(0.05), &[key(0)], ET_GOV_OUT_OF_RANGE);
    c.err(propose(1.01), &[key(0)], ET_GOV_OUT_OF_RANGE);
    c.err(propose(0.125), &[key(0)], ET_GOV_DIAL_STEP);
    for value in [0.25, 0.125, 0.0625] {
        c.ok(propose(value), &[key(0)]);
        let pid = *c.st.proposals.keys().max().unwrap();
        c.ok(Tx::Assent { member: 0, proposal: pid }, &[key(0)]);
        assert_eq!(c.st.params.stake_fraction, value, "a step down enacts");
    }
    c.back(0, 1, SEED);
    assert_eq!(stake(&c, 0, 1), SEED / 16.0, "and the next stake reads it");
    for value in [0.125, 0.25, 0.5, 1.0] {
        c.ok(propose(value), &[key(0)]);
        let pid = *c.st.proposals.keys().max().unwrap();
        c.ok(Tx::Assent { member: 0, proposal: pid }, &[key(0)]);
    }
    assert_eq!(c.st.params.stake_fraction, 1.0, "one, the dial off, four steps up");
}
