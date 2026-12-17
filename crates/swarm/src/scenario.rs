//! **The fixed conformance scenario**: one list of `(actor, intent)` steps
//! that a node and this crate's driver both play, so "the driver is
//! `apply_block_to`" is a claim somebody checked rather than a design note.
//!
//! Everything happens inside ONE epoch and nothing here advances one. A fresh
//! chain climbs ten thousand epochs a block until its clock catches up, so a
//! window computed before that catch-up is already expired when the proposer
//! includes it — and a scenario that advanced the epoch would be measuring
//! that race rather than the alphabet.
//!
//! **The scenario is a function of the epoch it will be played at**, because
//! `Extend` names an ABSOLUTE maturity by the ledger's own shape: a step
//! naming epoch 200 succeeds on a chain at epoch 0 and is refused on one at
//! wall clock, and a conformance test that hid that would be comparing two
//! different scenarios.
//!
//! There is no consent question in a script. Every counterparty here agreed by
//! being written into the step, which is why [`play`] grants every ask: what
//! the scenario tests is the ADAPTER and the transition function, and a
//! strategy's judgement would only make the two sides disagree for a reason
//! that is not about either.

use edet_state::state::State;
use edet_state::types::*;

use crate::driver::{Audit, Driver};
use crate::intent::{compose, AgentRef, Intent, Outcome};
use crate::population::World;

/// One scripted step: who acts, and what they ask for.
#[derive(Clone, Debug)]
pub struct Step {
    pub actor: MemberId,
    pub intent: Intent,
}

fn step(actor: MemberId, intent: Intent) -> Step {
    Step { actor, intent }
}

fn lend(creditor: MemberId, debtor: MemberId, amount_minor: u64, term: u64) -> Intent {
    Intent::Lend {
        creditor: AgentRef::Member(creditor),
        debtor: AgentRef::Member(debtor),
        amount_minor,
        term,
        arb: None,
    }
}

/// The scenario, over six members that already exist at genesis.
///
/// The order is the point: first trades on IOUs, the repayments in kind that
/// confer the standing, the covered purchases that standing pays for, a
/// purchase paid from a balance, a debt paid down in two parts, an extension
/// the ledger refuses on a debt nobody holds, a proposal carried by two of
/// six, steps the ledger refuses on its own terms, and a stripped envelope
/// followed by the same transaction properly signed.
///
/// **A purchase books a row only where the buyer's balance does not pay for
/// it**, so every booking counted here is by a buyer that holds none at that
/// step, and the purchases paid from a balance are written as plain steps.
/// `tests/adapter.rs` pins what each step comes to in-process, which is where
/// a drifting id shows.
pub fn conformance(epoch: u64) -> Vec<Step> {
    const T: u64 = 30;
    let mut s: Vec<Step> = Vec::new();
    let mut next: ContractId = 0;
    let mut book = |s: &mut Vec<Step>, c: MemberId, d: MemberId, amount: u64, term: u64| -> ContractId {
        s.push(step(c, lend(c, d, amount, term)));
        next += 1;
        next - 1
    };

    // Four first trades on IOUs, each repaid in kind. Nobody has any standing
    // at genesis, so this is the only edge a community with no graph can
    // write, and the repayment is what confers the standing.
    for (c, d) in [(0u64, 1u64), (2, 3), (4, 5), (1, 2)] {
        let id = book(&mut s, c, d, 10_000, T);
        s.push(step(d, Intent::Repay { contract: id, amount_minor: 10_000 }));
    }
    // The covered purchases that standing pays for, by buyers holding no
    // balance: each books a debt to the community and pays its seller the
    // cover whole, in negative debt.
    book(&mut s, 0, 1, 5_000, T);
    let owed_by_three = book(&mut s, 2, 3, 5_000, T);
    let owed_by_five = book(&mut s, 4, 5, 5_000, T);

    // A purchase paid from a balance: member 2 holds what member 3 paid it,
    // so this books nothing, and member 1's receipt pays member 1's own debt.
    s.push(step(1, lend(1, 2, 5_000, T)));

    // A debt paid down in two parts: member 5 sells to member 4, who pays with
    // the balance member 5's purchase gave it.
    s.push(step(5, Intent::Repay { contract: owed_by_five, amount_minor: 2_000 }));
    s.push(step(5, Intent::Repay { contract: owed_by_five, amount_minor: 3_000 }));

    // An extension of a debt owed to the COMMUNITY, which nobody holds and so
    // nobody may move: refused on its own terms.
    s.push(step(3, Intent::Extend { contract: owed_by_three, new_maturity_epoch: epoch + 200 }));

    // Governance. Two of six seed members carry a parameter change at the
    // half, and every one of them holds external seed, so every assent
    // counts.
    s.push(step(0, Intent::Propose(ProposalKind::ParamChange { key: ParamKey::RiskK, value: 1.25 })));
    s.push(step(0, Intent::Assent(0)));
    s.push(step(1, Intent::Assent(0)));

    // Three refusals the ledger owes on its own terms: a term below the
    // maturity floor on a purchase that books (member 3 holds no balance), a
    // term-less sale that neither nets nor is paid from a balance (member 2
    // spent its own), and a permissionless crank on a row that does not
    // exist — the last of which must leave no replay id behind, and is the
    // only one of the three that legitimately carries no signature at all.
    s.push(step(0, lend(0, 3, 1_000, T - 1)));
    s.push(step(3, Intent::Repay { contract: 1, amount_minor: 1_000 }));
    s.push(step(0, Intent::MarkExpired { contract: 9_999 }));

    // **An envelope that authorises nothing, and the same transaction
    // properly signed.** The first is refunded, unbilled and re-appliable —
    // burning its id would let anyone who saw a pending request kill the
    // genuine transaction for free.
    s.push(step(0, Intent::Stripped(Box::new(lend(0, 3, 2_000, T)))));
    book(&mut s, 0, 3, 2_000, T);

    // Ordinary traffic, every buyer one that sells nothing here, so each
    // purchase books.
    for (c, d) in [(2u64, 1u64), (0, 5), (4, 3), (2, 3), (0, 1), (4, 5)] {
        book(&mut s, c, d, 2_000, T);
    }

    // A sale that PAYS A DEBT DOWN, last: member 5 owes what it bought, and
    // selling to anybody with a balance pays it — here member 0, paying with
    // what member 5's purchase from it gave it.
    s.push(step(
        5,
        Intent::Sell { seller: AgentRef::Member(5), buyer: AgentRef::Member(0), amount_minor: 2_000, term: T },
    ));
    s
}

/// Play the scenario in-process and report what each step came to.
///
/// The driver is in `Audit::EveryTransition`, because a conformance run that
/// did not audit would be checking that two implementations agree without
/// checking that either is right.
pub fn play(st: State, steps: &[Step], epoch: u64) -> (Driver, Vec<Outcome>) {
    let members = st.members.len();
    let mut world = World::with_agents(members);
    for id in st.members.keys() {
        world.claim(*id, *id as usize);
    }
    let mut d = Driver::new(st).audit_mode(Audit::EveryTransition);
    // **Caught up to the epoch the scenario is written for**, as a fresh
    // chain's first blocks climb: the epoch clamp is per BLOCK, so one block at
    // wall clock leaves a fresh state thousands of epochs short and every
    // window computed against it is `ET-TX-003`, and the blocks come a second
    // apart on the day itself, so the climb pauses nothing (`Driver::goto`).
    d.goto(epoch);
    let mut out = Vec::with_capacity(steps.len());
    for s in steps {
        let composed = compose(&d.st, &world, s.actor, &s.intent);
        // A script IS the consent: every counterparty agreed by being written
        // into the step.
        let mut signers = composed.signers;
        signers.extend(composed.asks.iter().map(|a| a.key));
        signers.sort_by_key(|k| d.st.member_of_key(k).unwrap_or(MemberId::MAX));
        signers.dedup();
        out.push(match d.apply(composed.tx, &signers) {
            Ok(()) => Outcome::Applied,
            Err(e) => Outcome::Refused(e.0),
        });
    }
    (d, out)
}
