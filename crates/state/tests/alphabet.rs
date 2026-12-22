//! Every transition in §Medium, and every named rejection code, driven through
//! `apply`.
//!
//! `model.rs` proves the capacity model and `adversarial.rs` pins the attacks;
//! this is the breadth suite — the one that notices when a code becomes
//! unreachable, a guard stops guarding, or a handler mutates on its way to
//! returning an error. Each transition is audited, so nothing here can pass by
//! leaving the ledger inconsistent.

mod common;

use common::{key, repay_tx, stranger_key, Chain, MATURITY, SEED};
use edet_kernel::constants as k;
use edet_state::errors::*;
use edet_state::state::State;
use edet_state::tx::Tx;
use edet_state::types::*;

// ------------------------------------------------------------- accounts --

/// **An account is seated by its first TRADE, and that is the whole of
/// creation.**
///
/// It proves nothing but key control, which is the honest content of an
/// account nobody has vouched for — the same proof `OpenAccount` took, arriving
/// through the signature `Sale` already required from both sides. What has
/// changed is who pays for the row: the established counterparty, out of the
/// same allowance that carries every other write they make, rather than nobody.
///
/// The newcomer is worth exactly zero the moment they exist, by arithmetic
/// rather than by rule: the obligation that seated them is covered by the
/// founder's own standing, the guarantee an invitation carries
/// (`sale::guarantee`), and draws the whole of what that standing lends them.
#[test]
fn a_first_trade_is_what_seats_an_account() {
    let mut c = Chain::founded(1, 0);
    let newcomer = stranger_key(1);
    let id = c.st.next_member;

    let cid = c.st.next_contract;
    c.ok(
        Tx::Sale {
            seller: Party::Member(0),
            buyer: Party::Key(newcomer),
            amount: 400.0,
            maturity_epochs: MATURITY,
            arb: None,
            offline: None,
        },
        &[newcomer, key(0)],
    );
    assert_eq!(c.st.member_of_key(&newcomer), Some(id), "the key resolves to the account its trade seated");
    assert_eq!(c.st.members[&id].keys, vec![newcomer], "holding exactly the key that signed");
    assert_eq!(c.cap(id), 0.0, "and it is worth exactly zero");
    let seated = &c.st.contracts[&cid];
    assert!(seated.covered && seated.guarantor == Some(0), "the founder stands behind the purchase that seated them");

    // Named by key a second time, the same account answers — naming a key is
    // never a way to displace or duplicate an account that already exists.
    let again = c.st.next_contract;
    c.ok(
        Tx::Sale {
            seller: Party::Member(0),
            buyer: Party::Key(newcomer),
            amount: 10.0,
            maturity_epochs: MATURITY,
            arb: None,
            offline: None,
        },
        &[newcomer, key(0)],
    );
    assert_eq!(c.st.contracts[&again].debtor, id);
    assert_eq!(c.st.members.len(), 2, "and no second row appeared");

    // A key nobody holds and nobody signed for cannot be seated at all, which
    // is the key-control proof.
    c.err(
        Tx::Sale {
            seller: Party::Member(0),
            buyer: Party::Key(stranger_key(2)),
            amount: 10.0,
            maturity_epochs: MATURITY,
            arb: None,
            offline: None,
        },
        &[key(0)],
        ET_MEM_NOT_SIGNER,
    );
    assert_eq!(c.st.members.len(), 2, "a refused trade seats nobody");
}

/// **A refused trade leaves no row behind**, on every path that can refuse one.
///
/// `dispatch` has no rollback, so this is a property of WHERE the seating
/// happens rather than of any cleanup: `accept` and `sale` resolve their
/// parties, run every check that can fail, and seat last. A row that appeared
/// beside a failed transition would be an account somebody paid for and nobody
/// can trade with, and it would put the storage term back — growing on
/// transactions that do nothing.
#[test]
fn a_refused_trade_seats_nobody() {
    let mut c = Chain::founded(1, 1);
    c.back(0, 1, SEED);
    let before = c.st.members.len();
    let fresh = stranger_key(3);

    let refusals: Vec<(Tx, Code)> = vec![
        (
            Tx::Sale {
                seller: Party::Member(1),
                buyer: Party::Key(fresh),
                amount: 0.0,
                maturity_epochs: MATURITY,
                arb: None,
                offline: None,
            },
            ET_CTR_BAD_AMOUNT,
        ),
        (
            Tx::Sale {
                seller: Party::Member(1),
                buyer: Party::Key(fresh),
                amount: 10.0,
                maturity_epochs: 0,
                arb: None,
                offline: None,
            },
            ET_CTR_NO_TERM_BOOKS,
        ),
        (
            Tx::Sale {
                seller: Party::Member(1),
                buyer: Party::Key(fresh),
                amount: 10.0,
                maturity_epochs: k::MAX_HORIZON_EPOCHS + 1,
                arb: None,
                offline: None,
            },
            ET_CTR_MATURITY_TOO_LONG,
        ),
        (
            Tx::Sale {
                seller: Party::Member(1),
                buyer: Party::Key(fresh),
                amount: 10.0,
                maturity_epochs: MATURITY,
                arb: Some(ArbTermsWire { arbiters: [1].into(), quorum: 3, window_epochs: 10, award_cap: 1.0 }),
                offline: None,
            },
            ET_ARB_BAD_TERMS,
        ),
        (
            Tx::Sale {
                seller: Party::Member(1),
                buyer: Party::Key(fresh),
                amount: 0.0,
                maturity_epochs: MATURITY,
                arb: None,
                offline: None,
            },
            ET_CTR_BAD_AMOUNT,
        ),
        (
            Tx::Sale {
                seller: Party::Member(1),
                buyer: Party::Key(fresh),
                amount: 10.0,
                maturity_epochs: 0,
                arb: None,
                offline: None,
            },
            ET_CTR_NO_TERM_BOOKS,
        ),
    ];
    for (tx, code) in refusals {
        c.err(tx, &[fresh, key(1)], code);
        assert_eq!(c.st.members.len(), before, "a refusal must not leave an account behind: {code}");
        assert_eq!(c.st.member_of_key(&fresh), None);
    }

    // And a Suspended seller, which is the one refusal that sits AFTER the
    // netting dry pass — the last point at which `sale` can still say no, and
    // therefore the one the seating order has to clear.
    //
    // The founder co-signs so that the BOND gate is not what refuses this: a
    // suspended member's capacity is zero, so their own headroom is too, and
    // without a third signer to bill the transition would never reach dispatch
    // at all. The bill goes to the first signer in canonical order who CAN
    // pay, which is exactly the established-member-carries-the-newcomer case.
    let pid = c.st.next_proposal;
    c.ok(Tx::Propose { author: 0, kind: ProposalKind::Suspend { member: 1 } }, &[key(0)]);
    c.ok(Tx::Assent { member: 0, proposal: pid }, &[key(0)]);
    assert_eq!(c.status(1), MemberStatus::Suspended);
    c.err(
        Tx::Sale {
            seller: Party::Member(1),
            buyer: Party::Key(fresh),
            amount: 10.0,
            maturity_epochs: MATURITY,
            arb: None,
            offline: None,
        },
        &[fresh, key(1), key(0)],
        ET_MEM_SUSPENDED_NO_ORIGINATION,
    );
    assert_eq!(c.st.members.len(), before, "including the refusal past the dry pass");
}

/// **A key is a second name for its holder, never a second identity.**
///
/// Naming a party twice under two encodings is the shape a self-deal would take
/// if `resolve` compared the NAMES instead of what they resolve to: an obligation
/// to oneself is not free credit, but it puts a diagonal entry in the contagion
/// operator and tightens the community brake for everyone, which is why the
/// entry path refuses it. Both directions are checked, and so is the case where
/// the key belongs to somebody who may no longer originate — an exited account
/// cannot come back as a fresh one by naming its own key.
#[test]
fn naming_a_key_is_never_a_second_identity_for_its_holder() {
    let mut c = Chain::founded(1, 2);
    c.back(0, 1, SEED);
    c.back(0, 2, SEED);
    let fresh = stranger_key(4);

    // The same member, named both ways, on either side.
    for (debtor, creditor) in [
        (Party::Member(1), Party::Key(key(1))),
        (Party::Key(key(1)), Party::Member(1)),
        (Party::Key(key(1)), Party::Key(key(1))),
        (Party::Key(fresh), Party::Key(fresh)),
    ] {
        c.err(
            Tx::Sale {
                seller: creditor,
                buyer: debtor,
                amount: 10.0,
                maturity_epochs: MATURITY,
                arb: None,
                offline: None,
            },
            &[key(1), fresh, key(0)],
            ET_CTR_SELF_DEAL,
        );
    }
    assert_eq!(c.st.member_of_key(&fresh), None, "and the self-dealing pair seated nobody");

    // An exited account's key still resolves to THEM, so it cannot seat a fresh
    // account with a clean slate — it is refused as the account it is.
    c.ask_to_leave(2, &[key(2)]);
    c.ok(Tx::Exit { member: 2 }, &[key(2)]);
    assert_eq!(c.status(2), MemberStatus::Exited);
    let rows = c.st.members.len();
    c.err(
        Tx::Sale {
            seller: Party::Member(1),
            buyer: Party::Key(key(2)),
            amount: 10.0,
            maturity_epochs: MATURITY,
            arb: None,
            offline: None,
        },
        &[key(2), key(1)],
        ET_MEM_NOT_ACTIVE,
    );
    assert_eq!(c.st.members.len(), rows, "and no second row appeared for them");
}

/// **The censorship lever is gone, and what replaced it is the bond.**
///
/// Measured with a ledger-wide counter instead: an attacker holding no standing at all
/// opened the full 1024 accounts in one epoch for a total bond spend of ZERO,
/// after which an honest newcomer was refused `ET-ADM-004` and onboarding was
/// shut for everybody until the epoch boundary. Both halves are asserted here:
/// a ring of free keys now seats nothing at all, and the honest newcomer's
/// first trade is admitted whatever anyone else has been doing.
///
/// The refusal is `ET-BND-004` rather than a rate code — there is no rate. What
/// the attacker cannot afford is the write, and the write is priced the same
/// for everybody.
#[test]
fn a_ring_of_free_keys_seats_no_accounts_and_censors_nobody() {
    let mut c = Chain::founded(1, 0);
    let before = c.st.members.len();

    for n in 0..2000u32 {
        let mut a = [0x11u8; 32];
        a[0..4].copy_from_slice(&n.to_be_bytes());
        let mut b = [0x22u8; 32];
        b[0..4].copy_from_slice(&n.to_be_bytes());
        c.err(
            Tx::Sale {
                seller: Party::Key(b),
                buyer: Party::Key(a),
                amount: 10.0,
                maturity_epochs: MATURITY,
                arb: None,
                offline: None,
            },
            &[a, b],
            ET_BOND_NO_PAYER,
        );
    }
    assert_eq!(c.st.members.len(), before, "2000 attempts by keys with no standing seat nothing");

    // And onboarding is open for the newcomer who has somebody to trade with,
    // in the same epoch, with no counter anywhere to have been filled.
    let honest = stranger_key(7);
    c.ok(
        Tx::Sale {
            seller: Party::Member(0),
            buyer: Party::Key(honest),
            amount: 400.0,
            maturity_epochs: MATURITY,
            arb: None,
            offline: None,
        },
        &[honest, key(0)],
    );
    assert_eq!(c.st.member_of_key(&honest), Some(before as MemberId));
}

/// The storage term, stated as what it now is: account rows are bounded by
/// what the seating member could pay for, which is a quantity they had to earn
/// — **and seating does not chain**, which is the half that had to be measured
/// rather than assumed.
///
/// The old bound was a ledger-wide counter of 1024 per epoch that anyone could
/// fill; this one binds against the member doing the seating rather than against
/// everybody else. Measured with the free allowance closed, so every seat is a
/// real bond: the gate engages, and the count of rows never exceeds the count of
/// admitted writes.
///
/// **The write floor's lesson, applied to the seating channel.** That defect was a
/// write channel that DOUBLED per accomplice because `bond_headroom` read a
/// declared seed, and the entry had measured it at one length. So the question
/// here is not "how many rows can one member seat" but "can the rows they seat
/// seat more" — and the answer is no, by construction rather than by cap:
/// `bond_headroom` reads `seed_reach`, a seated row has no incident stakes, so
/// its reach is **0** and it can afford nothing. Measured over a whole wave:
/// `Σ seed_reach` of every row seated is 0, and none of them can seat another.
/// The way to earn the ability is the model's own — settle, and be staked.
#[test]
fn seating_an_account_is_bounded_by_what_the_seater_can_pay_for() {
    let mut c = Chain::founded(1, 1);
    c.back(0, 1, SEED);
    c.tighten(); // free allowance 0, so every seat is a real bond
                 // And the seat unit at the bond's, so the wave the bond admits spends
                 // member 1's whole reach on seats: with reach left, a trade naming a
                 // seated row would be seated on member 1's reach as the buyer that owes
                 // it (`State::drawn_sponsor`), which is the draw and not this channel.
    c.st.params.seat_fraction = c.st.params.bond_fraction;
    let rows_before = c.st.members.len();

    let mut seated: Vec<Key> = Vec::new();
    for n in 0..500u32 {
        let mut fresh = [0x33u8; 32];
        fresh[0..4].copy_from_slice(&n.to_be_bytes());
        match c.apply(
            Tx::Sale {
                seller: Party::Key(fresh),
                buyer: Party::Member(1),
                amount: 1.0,
                maturity_epochs: MATURITY,
                arb: None,
                offline: None,
            },
            &[fresh, key(1)],
        ) {
            Ok(()) => seated.push(fresh),
            Err(Error(ET_BOND_EXHAUSTED)) => break,
            other => panic!("unexpected at {n}: {other:?}"),
        }
    }
    assert!(!seated.is_empty(), "an established member can still bring a counterparty in");
    assert!(seated.len() < 500, "but not without limit — the gate engaged at {}", seated.len());
    assert_eq!(c.st.members.len(), rows_before + seated.len(), "one row per admitted write, and not one more");

    // The wave cannot make a second wave.
    let reach: f64 = seated
        .iter()
        .filter_map(|k| c.st.member_of_key(k))
        .map(|id| c.st.seed_reach(id))
        .sum();
    assert_eq!(reach, 0.0, "every seated row must reach zero of the seed, so Σ is 0 — got {reach}");
    for (i, s) in seated.iter().take(10).enumerate() {
        let mut next = [0x44u8; 32];
        next[0..4].copy_from_slice(&(i as u32).to_be_bytes());
        c.err(
            Tx::Sale {
                seller: Party::Key(next),
                buyer: Party::Key(*s),
                amount: 1.0,
                maturity_epochs: MATURITY,
                arb: None,
                offline: None,
            },
            &[*s, next],
            ET_BOND_EXHAUSTED,
        );
    }
    assert_eq!(c.st.members.len(), rows_before + seated.len(), "and the second wave seated nobody");
}

/// The key-list bound, on the only transition that can grow one.
///
/// A bound on a creation transition, where the list is at most eight, is
/// never checked on `RotateRequest`, where it is whatever the transaction
/// carries. Measured unbounded: **100,000 keys** into `pending_rotation`
/// and then into `key_index`, for a headroom spend of **zero** — the guardians'
/// free allowance covered the one bond, and a bond is charged per transaction
/// and says nothing about the size of its payload. Deleting the transition
/// that held the bound would have left it enforcing nothing.
#[test]
fn a_rotation_cannot_write_an_unbounded_key_list() {
    let mut c = Chain::founded(1, 3);
    for m in 1..=3 {
        c.back(0, m, SEED);
    }
    c.ok(Tx::RegisterGuardians { member: 1, guardians: vec![2, 3], threshold: 2, veto_window_epochs: 30 }, &[key(1)]);

    let too_many: Vec<Key> = (0..9u8).map(|n| [0xA0 | n; 32]).collect();
    c.err(Tx::RotateRequest { member: 1, new_keys: too_many }, &[key(2), key(3)], ET_ADM_BAD_KEYS);
    c.err(Tx::RotateRequest { member: 1, new_keys: vec![] }, &[key(2), key(3)], ET_ADM_BAD_KEYS);
    assert!(c.st.members[&1].pending_rotation.is_none(), "and nothing was parked on the way to the refusal");

    let at_the_bound: Vec<Key> = (0..8u8).map(|n| [0xB0 | n; 32]).collect();
    let signers: Vec<Key> = [key(2), key(3)].into_iter().chain(at_the_bound.iter().copied()).collect();
    c.ok(Tx::RotateRequest { member: 1, new_keys: at_the_bound }, &signers);
    assert_eq!(c.st.members[&1].pending_rotation.as_ref().expect("parked").new_keys.len(), 8);
}

/// A transition naming an account that does not exist is refused by name, not
/// by accident. A key that does not exist is a different statement — it seats
/// one — which is exactly why the alphabet carries both.
#[test]
fn a_transition_naming_an_unknown_account_is_refused() {
    let mut c = Chain::founded(1, 0);
    c.err(
        Tx::Sale {
            seller: Party::Member(0),
            buyer: Party::Member(999),
            amount: 10.0,
            maturity_epochs: MATURITY,
            arb: None,
            offline: None,
        },
        &[key(0)],
        ET_MEM_UNKNOWN,
    );
}

// ------------------------------------------------------------ contracts --

/// Nobody may owe themselves. It is not free credit, but it puts a diagonal
/// entry in the contagion operator and tightens the community brake for
/// everyone, so the entry path refuses it and the audit re-checks the book.
#[test]
fn nobody_may_owe_themselves() {
    let mut c = Chain::founded(1, 1);
    c.back(0, 1, SEED);
    c.err(
        Tx::Sale {
            seller: Party::Member(1),
            buyer: Party::Member(1),
            amount: 10.0,
            maturity_epochs: MATURITY,
            arb: None,
            offline: None,
        },
        &[key(1)],
        ET_CTR_SELF_DEAL,
    );
}

/// Amounts are bounded on both sides of every discharge: nothing at or below
/// dust, nothing above what is outstanding, nothing non-finite.
#[test]
fn a_discharge_is_bounded_by_what_is_owed() {
    let mut c = Chain::founded(1, 2);
    c.back(0, 1, SEED);
    c.back(0, 2, SEED);
    for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        c.err(
            Tx::Sale {
                seller: Party::Member(2),
                buyer: Party::Member(1),
                amount: bad,
                maturity_epochs: MATURITY,
                arb: None,
                offline: None,
            },
            &[key(1), key(2)],
            ET_CTR_BAD_AMOUNT,
        );
    }
    let cid = c.lend(2, 1, 100.0);
    // More than is owed is an ordinary sale, which books the rest and so needs
    // a term.
    c.err(repay_tx(&c.st, cid, 100.02), &[key(1), key(2)], ET_CTR_NO_TERM_BOOKS);
    c.err(repay_tx(&c.st, cid, -1.0), &[key(1), key(2)], ET_CTR_BAD_AMOUNT);
    c.repay(cid, 100.0);
}

/// **A sale whose whole amount nets is a repayment, and the ledger decides
/// which.** Nobody marks it: a sale that nets everything it carries is free and
/// books nothing, whatever term it names, and one that carries more is an
/// ordinary sale — it nets everything owed, books the rest, needs a term and
/// pays its bond. The row a repayment pays is the one due earliest, booked
/// later or not, since that is the one a creditor is waiting on and the sweep
/// will expire.
///
/// Mutation that bites: drop the sort in `sale::nettable_rows`; answer
/// `None` from `sale::repays` (the quote goes to a bond).
#[test]
fn a_sale_that_nets_entirely_is_a_repayment_and_pays_what_falls_due_first() {
    let mut c = Chain::founded(1, 2);
    c.back(0, 1, SEED);
    c.back(0, 2, SEED);
    let late = c.st.next_contract;
    c.ok(
        Tx::Sale {
            seller: Party::Member(2),
            buyer: Party::Member(1),
            amount: 100.0,
            maturity_epochs: MATURITY + 20,
            arb: None,
            offline: None,
        },
        &[key(1), key(2)],
    );
    let soon = c.lend(2, 1, 60.0);
    let owing = |c: &Chain| c.st.contracts.values().filter(|r| r.owed != Owed::Paid).count();
    let booked = owing(&c);
    let signers = [key(1), key(2)];
    let quote = |c: &Chain, tx: &Tx| edet_state::bond::bond_multiple(&c.st, tx);

    assert_eq!(quote(&c, &Tx::repayment(1, 2, 40.0)), 0.0, "a sale that nets entirely is free");
    assert_eq!(quote(&c, &Tx::repayment(1, 2, 160.01)), 1.0, "one that carries more is bonded");
    c.ok(Tx::repayment(1, 2, 40.0), &signers);
    assert_eq!(c.outstanding(soon), 20.0, "the row due first is paid, though booked second");
    assert_eq!(c.outstanding(late), 100.0, "and the later one is untouched");

    // A term on a repayment reaches nobody.
    let mut dated = Tx::repayment(1, 2, 10.0);
    if let Tx::Sale { maturity_epochs, .. } = &mut dated {
        *maturity_epochs = MATURITY;
    }
    c.ok(dated, &signers);
    assert_eq!(c.outstanding(soon), 10.0);
    assert_eq!(owing(&c), booked, "a payment books nothing owed");
    assert_eq!(
        c.st.contracts.values().filter(|r| r.owed == Owed::Paid).count(),
        0,
        "and neither writes a row of its own: a free payment down is on the row it paid"
    );

    // More than is owed, or a sale the other way, is an ordinary sale: it books
    // what it does not net, so it needs a term.
    c.err(Tx::repayment(1, 2, 110.02), &signers, ET_CTR_NO_TERM_BOOKS);
    c.err(Tx::repayment(2, 1, 10.0), &signers, ET_CTR_NO_TERM_BOOKS);
    let stranger = stranger_key(1);
    let to_a_stranger = Tx::Sale {
        seller: Party::Member(1),
        buyer: Party::Key(stranger),
        amount: 10.0,
        maturity_epochs: 0,
        arb: None,
        offline: None,
    };
    assert_eq!(quote(&c, &to_a_stranger), 1.0, "a party with no account makes it an ordinary sale");
    assert!(c.apply(to_a_stranger, &[key(1), stranger]).is_err());
    assert_eq!(owing(&c), booked, "and nothing was booked");
    assert!(!c.st.key_index.contains_key(&stranger), "or seated");

    // Closing the row due first and leaving a cent for the next is not a clean
    // netting: an ordinary sale, bonded.
    assert_eq!(quote(&c, &Tx::repayment(1, 2, 10.01)), 1.0);
    c.ok(Tx::repayment(1, 2, 110.0), &signers);
    assert_eq!(c.st.contracts[&soon].status, ContractStatus::Settled);
    assert_eq!(c.st.contracts[&late].status, ContractStatus::Settled);
}

/// A discharge is authorised by the party who LOSES if it is wrong, which is
/// the creditor. A debtor declaring their own payment is the shape a forged
/// discharge would take, and it hands one account the community's whole
/// ceiling.
#[test]
fn a_debtor_cannot_declare_their_own_payment() {
    let mut c = Chain::founded(1, 2);
    c.back(0, 1, SEED);
    c.back(0, 2, SEED);
    let cid = c.lend(2, 1, 100.0);
    c.err(repay_tx(&c.st, cid, 100.0), &[key(1)], ET_MEM_NOT_SIGNER);
    assert_eq!(c.outstanding(cid), 100.0, "and nothing moved");
}

/// The default crank is permissionless and validates against current state: it
/// fires only past maturity, and never against a contract that is not live.
///
/// **And nobody has to call it.** The epoch sweep runs it at every boundary
/// (`apply::sweep_cranks`), so an uncranked default is no longer a thing that
/// can exist — which removes the discretion that would otherwise sit with whoever
/// noticed one first. The transition stays in the alphabet and is refused for
/// every row the sweep has marked.
#[test]
fn the_default_crank_fires_only_on_a_live_overdue_claim() {
    let mut c = Chain::founded(1, 2);
    c.back(0, 1, SEED);
    c.back(0, 2, SEED);
    // A repayment nets the row due earliest, the id breaking a tie, so the
    // one to be paid is booked first.
    let paid = c.lend(2, 1, 50.0);
    let overdue = c.lend(2, 1, 100.0);

    c.err(Tx::MarkExpired { contract: overdue }, &[], ET_CTR_NOT_DUE);
    c.err(Tx::MarkExpired { contract: 12_345 }, &[], ET_CTR_UNKNOWN);
    c.repay(paid, 50.0);

    c.goto(MATURITY + 2);
    assert_eq!(c.st.contracts[&overdue].status, ContractStatus::Expired, "the sweep fired it at the boundary");
    assert_eq!(c.st.contracts[&paid].status, ContractStatus::Settled, "and left the discharged one alone");
    c.err(Tx::MarkExpired { contract: paid }, &[], ET_CTR_BAD_STATE);
    c.err(Tx::MarkExpired { contract: overdue }, &[], ET_CTR_BAD_STATE);
}

/// **There is no window in which a default is due and uncranked**, which is
/// the whole of what the sweep buys. `MarkExpired` becomes unreachable as an
/// accepted transition: the epoch it would first be legal in is the epoch the
/// sweep already ran in, so every hand call after a boundary finds the work
/// done. That is the defect closed — an uncranked default is not merely
/// unlikely, it cannot exist.
#[test]
fn no_epoch_passes_with_a_default_left_uncranked() {
    let mut c = Chain::founded(1, 3);
    for m in 1..=3 {
        c.back(0, m, SEED);
    }
    // Three claims falling due in three different epochs.
    let mut ids = Vec::new();
    for (i, d) in [1u64, 2, 3].into_iter().enumerate() {
        let id = c.st.next_contract;
        c.ok(
            Tx::Sale {
                seller: Party::Member(0),
                buyer: Party::Member(d),
                amount: 100.0,
                maturity_epochs: MATURITY + i as u64,
                arb: None,
                offline: None,
            },
            &[key(d as usize), key(0)],
        );
        ids.push(id);
    }

    for epoch in 1..MATURITY + 6 {
        c.goto(epoch);
        for &id in &ids {
            let due = c.st.contracts[&id].maturity_epoch;
            if epoch > due {
                assert_eq!(
                    c.st.contracts[&id].status,
                    ContractStatus::Expired,
                    "contract {id} was due at {due} and is still Active at epoch {epoch}"
                );
                assert_eq!(
                    c.apply(Tx::MarkExpired { contract: id }, &[]),
                    Err(Error(ET_CTR_BAD_STATE)),
                    "and there is nothing left for a hand crank to do"
                );
            }
        }
    }
}

/// `Extend` moves an IOU's date and needs both signatures, because moving it is
/// its holder's concession. It only ever moves forward, never past the
/// horizon, and never a debt owed to the community.
#[test]
fn extending_a_maturity_is_the_creditors_concession() {
    let mut c = Chain::founded(1, 2);
    c.back(0, 2, SEED);
    // Member 1 has no standing: what it buys is member 2's IOU.
    let cid = c.lend(2, 1, 100.0);
    assert_eq!(c.st.contracts[&cid].community_part(), 0);
    let due = c.st.contracts[&cid].maturity_epoch;

    // Signed by the debtor and a payer who is not the holder: refused for want
    // of the holder, not for want of a bond.
    c.err(Tx::Extend { contract: cid, new_maturity_epoch: due + 10 }, &[key(1), key(0)], ET_MEM_NOT_SIGNER);
    c.err(Tx::Extend { contract: cid, new_maturity_epoch: due }, &[key(1), key(2)], ET_CTR_BAD_AMOUNT);
    c.err(
        Tx::Extend { contract: cid, new_maturity_epoch: c.st.epoch + k::MAX_HORIZON_EPOCHS + 1 },
        &[key(1), key(2)],
        ET_CTR_MATURITY_TOO_LONG,
    );
    c.ok(Tx::Extend { contract: cid, new_maturity_epoch: due + 10 }, &[key(1), key(2)]);
    assert_eq!(c.st.contracts[&cid].maturity_epoch, due + 10);
}

// ----------------------------------------------------------- key custody --

/// The whole rotation: register a guardian set, have a threshold of it open a
/// request, wait out the window, finalize. The veto is the account holder's
/// stop, and the window is the time they have to use it.
#[test]
fn the_guardian_rotation_flow_end_to_end() {
    let mut c = Chain::founded(1, 3);
    for m in 1..=3 {
        c.back(0, m, SEED);
    }
    let fresh = stranger_key(9);

    c.err(Tx::RotateRequest { member: 1, new_keys: vec![fresh] }, &[key(2), key(3)], ET_ROT_THRESHOLD);
    c.err(
        Tx::RegisterGuardians { member: 1, guardians: vec![2], threshold: 2, veto_window_epochs: 30 },
        &[key(1)],
        ET_ROT_THRESHOLD,
    );
    c.err(
        Tx::RegisterGuardians { member: 1, guardians: vec![1, 2], threshold: 2, veto_window_epochs: 30 },
        &[key(1)],
        ET_ROT_THRESHOLD,
    );
    c.ok(Tx::RegisterGuardians { member: 1, guardians: vec![2, 3], threshold: 2, veto_window_epochs: 30 }, &[key(1)]);

    c.err(Tx::RotateFinalize { member: 1 }, &[], ET_ROT_NOT_DUE);
    c.err(Tx::RotateRequest { member: 1, new_keys: vec![fresh] }, &[key(2)], ET_ROT_THRESHOLD);
    c.ok(Tx::RotateRequest { member: 1, new_keys: vec![fresh] }, &[key(2), key(3), fresh]);
    c.err(Tx::RotateFinalize { member: 1 }, &[], ET_ROT_NOT_DUE);

    c.goto(31);
    c.ok(Tx::RotateFinalize { member: 1 }, &[]);
    assert_eq!(c.st.member_of_key(&fresh), Some(1), "the new key resolves");
    // **The old key is retired, and still the account's**: it names it for
    // good, so nobody can seat it again, and it signs nothing.
    assert_eq!(c.st.member_of_key(&key(1)), Some(1), "the old one still names the account it left");
    assert_eq!(c.st.members[&1].retired_keys, vec![key(1)]);
    assert!(!c.st.members[&1].has_key(&key(1)), "and signs nothing");
}

/// **A rotation's refusals read nothing of the member's guardian set** to a
/// signer who is not its guardian: a finalize, the crank anybody may post,
/// answers `ET-ROT-004` alike for a member with no guardians, with guardians
/// and no request, and with a request whose window is still open; a request
/// signed by a stranger is `ET-ROT-002` alike whether the member has
/// guardians or none, the signatures counted before the set is answered.
///
/// Mutation that bites: answer a member with no guardians first
/// (`ET-ROT-001`) in either transition, or a request before its window
/// (`ET-ROT-004` beside `ET-ROT-003`); the answers differ.
#[test]
fn a_rotations_refusal_reads_nothing_of_the_guardian_set() {
    let mut c = Chain::founded(1, 5);
    for m in 1..=5 {
        c.back(0, m, SEED);
    }
    let fresh = stranger_key(9);
    c.ok(Tx::RegisterGuardians { member: 1, guardians: vec![2, 3], threshold: 2, veto_window_epochs: 30 }, &[key(1)]);
    c.ok(Tx::RegisterGuardians { member: 4, guardians: vec![2, 3], threshold: 2, veto_window_epochs: 30 }, &[key(4)]);
    c.ok(Tx::RotateRequest { member: 4, new_keys: vec![fresh] }, &[key(2), key(3), fresh]);
    // Member 5 has no guardians; member 1 has guardians and no request;
    // member 4's request waits out its window.
    for member in [5, 1, 4] {
        c.err(Tx::RotateFinalize { member }, &[], ET_ROT_NOT_DUE);
    }
    let other = stranger_key(10);
    for member in [5, 1] {
        c.err(Tx::RotateRequest { member, new_keys: vec![other] }, &[key(4), other], ET_ROT_THRESHOLD);
    }
}

/// The veto is the defence, and it must survive the window it was cast in.
/// It DELETES the request: a finalize after it finds nothing to finalize, a
/// second veto finds nothing to veto, and a fresh request is what the
/// guardians would have to open again.
///
/// Mutation that bites: flag the request instead of deleting it. The second
/// veto is admitted, free, and spends a durable replay id — fifty of fifty
/// were, against one request.
#[test]
fn a_vetoed_rotation_can_never_be_finalized_and_a_veto_consumes_its_request() {
    let mut c = Chain::founded(1, 3);
    for m in 1..=3 {
        c.back(0, m, SEED);
    }
    c.ok(Tx::RegisterGuardians { member: 1, guardians: vec![2, 3], threshold: 2, veto_window_epochs: 30 }, &[key(1)]);
    c.err(Tx::RotateVeto { member: 1 }, &[key(1)], ET_ROT_NO_REQUEST);
    c.ok(Tx::RotateRequest { member: 1, new_keys: vec![stranger_key(9)] }, &[key(2), key(3), stranger_key(9)]);
    c.err(Tx::RotateVeto { member: 1 }, &[key(2)], ET_MEM_NOT_SIGNER);
    c.ok(Tx::RotateVeto { member: 1 }, &[key(1)]);
    assert!(c.st.members[&1].pending_rotation.is_none(), "the veto consumed the request");
    let ids = c.st.applied_count();
    for _ in 0..8 {
        c.err(Tx::RotateVeto { member: 1 }, &[key(1)], ET_ROT_NO_REQUEST);
    }
    assert!(c.st.applied_count() <= ids + 8, "a refused veto is priced from the allowance or forgotten");

    c.goto(31);
    c.err(Tx::RotateFinalize { member: 1 }, &[], ET_ROT_NOT_DUE);
    assert_eq!(c.st.member_of_key(&key(1)), Some(1), "the victim keeps their key");

    // The guardians may ask again, and this time nobody vetoes.
    c.ok(Tx::RotateRequest { member: 1, new_keys: vec![stranger_key(9)] }, &[key(2), key(3), stranger_key(9)]);
    c.goto(62);
    c.ok(Tx::RotateFinalize { member: 1 }, &[]);
    assert_eq!(c.st.member_of_key(&stranger_key(9)), Some(1));
}

// ----------------------------------------------------------- arbitration --

/// A panel whose window closes BEFORE the obligation falls due, which is the
/// ordinary shape: a dispute about delivery is settled before the payment is
/// owed. It no longer has to be — the panel's terms name the parties they
/// bind, so a row that becomes a seed member's claim at a default keeps its
/// panel and a window that outlives the default still reaches the remedy
/// (`loss.rs`'s probes) — but it is the shape a buyer who means to pay on time
/// wants.
fn panel_terms(arbiters: Vec<MemberId>, cap: f64) -> ArbTermsWire {
    ArbTermsWire { arbiters: arbiters.into_iter().collect(), quorum: 3, window_epochs: MATURITY - 10, award_cap: cap }
}

/// An award is authorised by a panel BOTH parties named, capped and time-boxed
/// before the obligation existed — which is what makes it an authorisation by
/// the party who loses rather than by a third party who does not. The award is
/// the median over every attestation the WINDOW received, capped, paid once at
/// the window's close: from the seller's balance first — the sale paid it —
/// and as an IOU for whatever that does not cover.
#[test]
fn an_arbitration_award_is_the_capped_median_minted_once() {
    let mut c = Chain::founded(1, 5);
    for m in 1..=5 {
        c.back(0, m, SEED);
    }
    let terms = panel_terms(vec![3, 4, 5], 500.0);
    let cid = c.st.next_contract;
    c.ok(
        Tx::Sale {
            seller: Party::Member(2),
            buyer: Party::Member(1),
            amount: 400.0,
            maturity_epochs: MATURITY,
            arb: Some(terms),
            offline: None,
        },
        &[key(1), key(2)],
    );

    c.err(Tx::ArbAttest { contract: cid, arbiter: 1, amount: 100.0 }, &[key(1)], ET_ARB_NOT_PANEL);
    c.ok(Tx::ArbAttest { contract: cid, arbiter: 3, amount: 100.0 }, &[key(3)]);
    c.err(Tx::ArbAttest { contract: cid, arbiter: 3, amount: 120.0 }, &[key(3)], ET_ARB_ALREADY_ATTESTED);
    c.ok(Tx::ArbAttest { contract: cid, arbiter: 4, amount: 300.0 }, &[key(4)]);

    // Reaching the quorum pays nothing: the window is still open, and every
    // attestation it receives is in the median.
    let held = c.st.members[&2].pos;
    c.ok(Tx::ArbAttest { contract: cid, arbiter: 5, amount: 200.0 }, &[key(5)]);
    assert_eq!(c.st.members[&2].pos, held, "a quorum is a floor, not a trigger");
    assert!(!c.st.contracts[&cid].arb_awarded);

    // The sweep pays it when the window closes, from the seller's balance, and
    // the buyer's receipt pays down what the buyer owes for the purchase.
    c.goto(MATURITY - 9);
    assert!(c.st.contracts[&cid].arb_awarded);
    assert_eq!(held - c.st.members[&2].pos, State::to_minor(200.0), "the median of 100, 300, 200 is 200");
    assert_eq!(
        c.st.contracts[&cid].outstanding,
        State::to_minor(200.0),
        "the seller who failed to deliver paid the buyer, whose debt the payment paid down"
    );

    // And a late arbiter is told the accurate thing — the window closed — not
    // that an award already exists.
    c.err(Tx::ArbAttest { contract: cid, arbiter: 3, amount: 400.0 }, &[key(3)], ET_ARB_WINDOW_CLOSED);
}

/// The window closes, and an obligation with no consented terms has the
/// channel structurally shut — there is no arbitration anyone can impose after
/// the fact.
#[test]
fn arbitration_is_shut_without_terms_and_after_the_window() {
    let mut c = Chain::founded(1, 5);
    for m in 1..=5 {
        c.back(0, m, SEED);
    }
    let plain = c.lend(2, 1, 100.0);
    c.err(Tx::ArbAttest { contract: plain, arbiter: 3, amount: 10.0 }, &[key(3)], ET_ARB_NOT_PANEL);

    let mut terms = panel_terms(vec![3, 4, 5], 500.0);
    terms.window_epochs = 10;
    let cid = c.st.next_contract;
    c.ok(
        Tx::Sale {
            seller: Party::Member(2),
            buyer: Party::Member(1),
            amount: 400.0,
            maturity_epochs: MATURITY,
            arb: Some(terms),
            offline: None,
        },
        &[key(1), key(2)],
    );
    c.goto(11);
    c.err(Tx::ArbAttest { contract: cid, arbiter: 3, amount: 10.0 }, &[key(3)], ET_ARB_WINDOW_CLOSED);
}

/// **An attestation's refusal reads nothing of which rows carry a panel**: a
/// signer on no panel of a contract is refused `ET-ARB-002` alike on a row
/// with a panel and on one with none, since a contract's panel is its
/// parties', its arbiters' and the validators' to read.
///
/// Mutation that bites: answer a row with no terms first (`ET-ARB-001`); the
/// two refusals differ.
#[test]
fn an_attestation_off_the_panel_reads_nothing_of_the_row() {
    let mut c = Chain::founded(1, 6);
    for m in 1..=6 {
        c.back(0, m, SEED);
    }
    let plain = c.lend(2, 1, 100.0);
    let cid = c.st.next_contract;
    c.ok(
        Tx::Sale {
            seller: Party::Member(2),
            buyer: Party::Member(1),
            amount: 400.0,
            maturity_epochs: MATURITY,
            arb: Some(panel_terms(vec![3, 4, 5], 500.0)),
            offline: None,
        },
        &[key(1), key(2)],
    );
    for contract in [plain, cid] {
        c.err(Tx::ArbAttest { contract, arbiter: 6, amount: 10.0 }, &[key(6)], ET_ARB_NOT_PANEL);
    }
}

/// Terms are validated at acceptance, when both parties are still signing
/// them: a panel containing a party, an impossible quorum, an unbounded window
/// or a negative cap are all refused before the obligation exists.
#[test]
fn arbitration_terms_are_validated_where_both_parties_consent_to_them() {
    let mut c = Chain::founded(1, 5);
    for m in 1..=5 {
        c.back(0, m, SEED);
    }
    let bad = [
        ArbTermsWire { arbiters: [3, 4, 5].into(), quorum: 0, window_epochs: 10, award_cap: 1.0 },
        ArbTermsWire { arbiters: [3].into(), quorum: 3, window_epochs: 10, award_cap: 1.0 },
        ArbTermsWire { arbiters: [3, 4, 5].into(), quorum: 3, window_epochs: 0, award_cap: 1.0 },
        ArbTermsWire { arbiters: [1, 4, 5].into(), quorum: 3, window_epochs: 10, award_cap: 1.0 },
        ArbTermsWire { arbiters: [3, 4, 5].into(), quorum: 3, window_epochs: 10, award_cap: -1.0 },
    ];
    for terms in bad {
        c.err(
            Tx::Sale {
                seller: Party::Member(2),
                buyer: Party::Member(1),
                amount: 100.0,
                maturity_epochs: MATURITY,
                arb: Some(terms),
                offline: None,
            },
            &[key(1), key(2)],
            ET_ARB_BAD_TERMS,
        );
    }
}

/// **What an award IS.**
///
/// An award runs from the original CREDITOR to the original DEBTOR, so it is
/// the **buyer's remedy for non-delivery** — and the case that most needs it is
/// a buyer who has PAID IN FULL and received nothing. Gating on the row still
/// being open would shut the remedy at the moment it falls due, so there is
/// deliberately no status check.
///
/// Measured here: the award fires against a SETTLED row, it is capped by the
/// ORIGINAL amount as well as by the agreed ceiling, and it is paid as a
/// purchase is, with the loser buying back — covered by the loser's capacity,
/// so the buyer is paid at once in negative debt and the loser owes the
/// community, its capacity drawn by exactly the award.
///
/// Mutation that bites: book the remainder with no reservation
/// (`apply::arb_award`) — the award is uncovered and the buyer holds nothing.
#[test]
fn an_award_is_the_buyers_remedy_and_is_covered_like_a_purchase() {
    let (mut c, cid) = awarded_scene(SEED);
    // **Measured against a control, not against a before.** The award mints
    // when the window closes, and closing it means advancing the clock, which
    // decays every stake — so a before/after comparison would credit the
    // decay to the award. The control is the same scene with no attestation,
    // aged identically.
    let mut control = c.clone_for_control();
    control.goto(MATURITY - 9);

    let minted = c.st.next_contract;
    attest_and_close(&mut c, cid);
    let (cap_before, head_before) = (control.cap(2), control.st.bond_headroom(2));

    let award = &c.st.contracts[&minted];
    assert_eq!((award.debtor, award.creditor), (2, 1), "the seller who did not deliver owes the buyer");
    assert!(
        award.original == State::to_minor(100.0),
        "capped by the ORIGINAL amount, not just the agreed ceiling of 5000: {}",
        award.original
    );
    assert!(award.covered && award.uncovered == 0, "covered in full: the loser's capacity carries it");
    assert_eq!(award.community_part(), State::to_minor(100.0), "and owed to the community");
    assert_eq!(c.cap(2), cap_before - 100.0, "the loser's capacity is drawn by exactly the award");
    assert_eq!(
        c.st.members[&1].pos,
        control.st.members[&1].pos + State::to_minor(100.0),
        "the buyer is paid at once, in negative debt"
    );
    assert!(
        (c.st.bond_headroom(2) - (head_before - 100.0)).abs() < 1e-9,
        "and the write channel is bitten by exactly the award: {} against {}",
        c.st.bond_headroom(2),
        head_before - 100.0
    );

    // Unpaid, it defaults like any covered debt: the seed member steps in and
    // holds the loser's debt.
    c.default_on(minted);
    assert_eq!(c.st.contracts[&minted].creditor, 0, "the seed member that covered it holds the claim");
    let leg = c.st.contracts.values().any(|x| x.debtor == 0 && x.owed == Owed::Community);
    assert!(leg, "and owes the community its share");
}

/// **Covered as far as the loser's capacity reaches, an IOU above it**, in one
/// row, as a purchase is; and against a loser who may not originate, an IOU.
///
/// Mutation that bites: take the reservation whatever the loser's status —
/// the suspended loser's award is covered.
#[test]
fn an_award_is_covered_up_to_the_losers_capacity_and_owed_above_it() {
    let (mut c, cid) = awarded_scene(30.0);
    let mut control = c.clone_for_control();
    control.goto(MATURITY - 9);
    let minted = c.st.next_contract;
    attest_and_close(&mut c, cid);
    let covered = State::to_minor(control.cap(2));
    let award = &c.st.contracts[&minted];
    assert!(covered > 0 && covered < State::to_minor(100.0), "the scene leaves the loser part of the award");
    assert_eq!(award.covered_part(), covered, "covered up to the loser's capacity");
    assert_eq!(award.uncovered, State::to_minor(100.0) - covered, "and the rest an IOU in the same row");
    assert_eq!(c.cap(2), 0.0);

    let (mut s, cid) = awarded_scene(SEED);
    s.st.members.get_mut(&2).unwrap().status = MemberStatus::Suspended;
    let minted = s.st.next_contract;
    attest_and_close(&mut s, cid);
    let award = &s.st.contracts[&minted];
    assert!(!award.covered && award.owed == Owed::Creditor, "a loser who may not originate draws nothing");
    assert_eq!(award.outstanding, State::to_minor(100.0));
}

/// A purchase of 100 from 2 to 1 under a panel of 3 and 4, paid in full; the
/// seller backed by `seller_backing` of the seed.
fn awarded_scene(seller_backing: f64) -> (Chain, ContractId) {
    let mut c = Chain::founded(1, 4);
    c.back(0, 1, SEED);
    c.back(0, 2, seller_backing);
    let terms = ArbTermsWire { arbiters: [3, 4].into(), quorum: 2, window_epochs: MATURITY - 10, award_cap: 5000.0 };
    let cid = c.st.next_contract;
    c.ok(
        Tx::Sale {
            seller: Party::Member(2),
            buyer: Party::Member(1),
            amount: 100.0,
            maturity_epochs: MATURITY,
            arb: Some(terms),
            offline: None,
        },
        &[key(1), key(2)],
    );
    // Paid in full. No default anywhere in the scene.
    c.repay(cid, 100.0);
    assert_eq!(c.st.contracts[&cid].status, ContractStatus::Settled);
    (c, cid)
}

/// Both arbiters attest far above the cap, and the window closes.
fn attest_and_close(c: &mut Chain, cid: ContractId) {
    c.ok(Tx::ArbAttest { contract: cid, arbiter: 3, amount: 9999.0 }, &[key(3)]);
    c.ok(Tx::ArbAttest { contract: cid, arbiter: 4, amount: 9999.0 }, &[key(4)]);
    c.goto(MATURITY - 9);
}

// ------------------------------------------------------------- lifecycle --

/// Leaving is unilateral, and it has three floors: no debt, no encumbrance, no
/// standing declared. Each is checked before anything is written, so a refused
/// exit leaves the member exactly as they were.
#[test]
fn leaving_requires_clean_books() {
    let mut c = Chain::founded(1, 2);
    c.back(0, 1, SEED);
    c.back(0, 2, SEED);
    let cid = c.lend(2, 1, 100.0);

    c.ask_to_leave(1, &[key(1)]);
    c.err(Tx::Exit { member: 1 }, &[key(1)], ET_LIF_OUTSTANDING_DEBT);
    c.err(Tx::Exit { member: 1 }, &[key(2)], ET_MEM_NOT_SIGNER);
    c.repay(cid, 100.0);

    c.st.members.get_mut(&1).unwrap().bonds.insert(9_999, State::to_minor(10.0));
    c.err(Tx::Exit { member: 1 }, &[key(1)], ET_LIF_OUTSTANDING_BONDS);
    c.st.members.get_mut(&1).unwrap().bonds.clear();

    // A seed is seated by a ceremony and by nothing else, so this
    // is how a member comes to be holding one at all.
    let pid = c.st.next_proposal;
    c.ok(Tx::Propose { author: 1, kind: ProposalKind::SeedAmendment { amount: 20.0 } }, &[key(1), key(0)]);
    c.ok(Tx::Assent { member: 0, proposal: pid }, &[key(0)]);
    assert!(c.st.proposals[&pid].enacted, "the ceremony seats the seed member");
    c.err(Tx::Exit { member: 1 }, &[key(1)], ET_SED_STILL_DECLARED);
    c.ok(Tx::DeclareSeed { member: 1, seed: 0.0 }, &[key(1)]);

    c.ok(Tx::Exit { member: 1 }, &[key(1)]);
    assert_eq!(c.status(1), MemberStatus::Exited);
    assert!(c.st.edges.contains_key(&(0, 1)), "the stake graph is deliberately not swept");
}

/// An exited account is out, and stays out for everything origination touches.
#[test]
fn an_exited_account_can_no_longer_originate() {
    let mut c = Chain::founded(1, 2);
    c.back(0, 1, SEED);
    c.back(0, 2, SEED);
    c.ask_to_leave(1, &[key(1)]);
    c.ok(Tx::Exit { member: 1 }, &[key(1)]);
    c.err(
        Tx::Sale {
            seller: Party::Member(2),
            buyer: Party::Member(1),
            amount: 10.0,
            maturity_epochs: MATURITY,
            arb: None,
            offline: None,
        },
        &[key(1), key(2)],
        ET_MEM_NOT_ACTIVE,
    );
    assert_eq!(c.cap(1), 0.0, "and capacity reads zero for them whatever the graph says");
}

// ------------------------------------------------------------ governance --

/// The whole governance path: an unknown proposal, a suspension enacted by a
/// coalition carrying the bar, and a validator seated and removed.
#[test]
fn governance_suspends_and_seats_by_coalition_weight() {
    let mut c = Chain::founded(4, 1);
    c.validator(0);
    c.back(0, 4, SEED);
    c.err(Tx::Assent { member: 0, proposal: 77 }, &[key(0)], ET_GOV_UNKNOWN_PROPOSAL);

    let pid = c.st.next_proposal;
    c.ok(Tx::Propose { author: 0, kind: ProposalKind::Suspend { member: 4 } }, &[key(0)]);
    c.ok(Tx::Assent { member: 0, proposal: pid }, &[key(0)]);
    assert_eq!(c.status(4), MemberStatus::Active, "one of four seed members is below the bar");
    c.ok(Tx::Assent { member: 1, proposal: pid }, &[key(1)]);
    assert_eq!(c.status(4), MemberStatus::Active, "two of four are exactly half, and a tie fails");
    c.ok(Tx::Assent { member: 2, proposal: pid }, &[key(2)]);
    assert_eq!(c.status(4), MemberStatus::Suspended, "three carry it");
    c.err(Tx::Assent { member: 3, proposal: pid }, &[key(3)], ET_GOV_UNKNOWN_PROPOSAL);

    // A suspended member is not eligible to be seated as a validator.
    let pid = c.st.next_proposal;
    c.err(
        Tx::Propose { author: 0, kind: ProposalKind::ValidatorPower { member: 4, power: 1 } },
        &[key(0)],
        ET_VAL_NOT_ELIGIBLE,
    );
    c.ok(Tx::Propose { author: 0, kind: ProposalKind::Unsuspend { member: 4 } }, &[key(0)]);
    c.ok(Tx::Assent { member: 0, proposal: pid }, &[key(0)]);
    c.ok(Tx::Assent { member: 1, proposal: pid }, &[key(1)]);
    c.ok(Tx::Assent { member: 2, proposal: pid }, &[key(2)]);
    assert_eq!(c.status(4), MemberStatus::Active);

    // Seating a validator takes more than two thirds, three of four: a change
    // to who orders the ledger answers to `theta_adopt_validator`. The member
    // registers the key their validator will sign with first — the ledger
    // will not seat one whose signing key it cannot name.
    c.ok(c.set_key(4, 4), &[key(4)]);
    let pid = c.st.next_proposal;
    c.ok(Tx::Propose { author: 0, kind: ProposalKind::ValidatorPower { member: 4, power: 3 } }, &[key(0)]);
    c.ok(Tx::Assent { member: 0, proposal: pid }, &[key(0)]);
    c.ok(Tx::Assent { member: 1, proposal: pid }, &[key(1)]);
    assert_eq!(c.st.validators.get(&4), None, "two of four is below the validator bar");
    c.ok(Tx::Assent { member: 2, proposal: pid }, &[key(2)]);
    assert_eq!(c.st.validators.get(&4), Some(&3));
}

/// A re-denomination outside the band is refused: it is a change of unit, and
/// one large enough to be something else is refused as something else.
#[test]
fn a_redenomination_outside_the_band_is_refused() {
    let mut c = Chain::founded(2, 0);
    for (num, den) in [(0u64, 1u64), (1, 0), (100, 1), (1, 100)] {
        c.err(Tx::Propose { author: 0, kind: ProposalKind::Redenominate { num, den } }, &[key(0)], ET_GOV_BAND);
    }
}

/// **The band is compared as a factor, at both its edges.** `e^-0.5` is
/// 0.606530..., so 0.6065 is just outside and 0.6066 just inside; `e^0.5` is
/// 1.648721..., so 1.6487 is just inside and 1.6488 just outside. The
/// comparison is one IEEE division against the two factors the kernel writes
/// down, and no `log` runs on the commit path.
///
/// Mutation that bites: swap `REDENOM_BAND_LO` and `REDENOM_BAND_HI` in
/// `apply::propose`, or widen either edge by a part in ten thousand.
#[test]
fn a_redenomination_is_admitted_inside_the_band_and_refused_just_past_either_edge() {
    let mut c = Chain::founded(2, 0);
    for (num, den) in [(6_065u64, 10_000u64), (16_488, 10_000)] {
        c.err(Tx::Propose { author: 0, kind: ProposalKind::Redenominate { num, den } }, &[key(0)], ET_GOV_BAND);
    }
    for (num, den) in [(6_066u64, 10_000u64), (16_487, 10_000)] {
        c.ok(Tx::Propose { author: 0, kind: ProposalKind::Redenominate { num, den } }, &[key(0)]);
    }
}

/// A re-denomination is exact: every denomination-valued quantity moves by π
/// together, so every comparison of an amount against a capacity has both
/// sides scaled alike and each member's real position is unchanged.
#[test]
fn a_redenomination_preserves_every_real_position() {
    let mut c = Chain::founded(2, 2);
    c.back(0, 2, SEED);
    c.back(0, 3, SEED);
    c.lend(3, 2, 300.0);

    let members: Vec<MemberId> = vec![0, 1, 2, 3];
    let caps_before: Vec<f64> = members.iter().map(|&m| c.st.gross_capacity_of_set(&[m])).collect();
    let debt_before = c.st.members[&2].debt_out;
    let committed_before = c.st.committed_total();
    let v_base_before = c.st.params.v_base;

    let pid = c.st.next_proposal;
    c.ok(Tx::Propose { author: 0, kind: ProposalKind::Redenominate { num: 3, den: 2 } }, &[key(0)]);
    c.ok(Tx::Assent { member: 0, proposal: pid }, &[key(0)]);
    assert!(!c.st.proposals[&pid].enacted, "one of two seed members is exactly the bar, and a tie fails");
    c.ok(Tx::Assent { member: 1, proposal: pid }, &[key(1)]);
    assert!(c.st.proposals[&pid].enacted, "both carry it");

    let pi = 1.5;
    for (&m, before) in members.iter().zip(&caps_before) {
        let after = c.st.gross_capacity_of_set(&[m]);
        assert!((after - pi * before).abs() < 1e-6 * (1.0 + before), "capacity rescales: {before} -> {after}");
    }
    assert_eq!(c.st.members[&2].debt_out, State::to_minor(pi * State::from_minor(debt_before)), "and so does the debt");
    assert!((c.st.committed_total() - pi * committed_before).abs() < 1e-6, "and what is committed behind it");
    assert!((c.st.params.v_base - pi * v_base_before).abs() < 1e-9);
}

/// The cooldown binds per parameter, and only where a change would actually
/// enact — banking an assent below the bar is not an amendment.
#[test]
fn the_cooldown_binds_per_parameter() {
    let mut c = Chain::founded(2, 0);
    let pid = c.st.next_proposal;
    c.ok(Tx::Propose { author: 0, kind: ProposalKind::ParamChange { key: ParamKey::RiskK, value: 1.0 } }, &[key(0)]);
    c.ok(Tx::Assent { member: 0, proposal: pid }, &[key(0)]);
    c.ok(Tx::Assent { member: 1, proposal: pid }, &[key(1)]);
    assert_eq!(c.st.params.risk_k, 1.0);

    // A DIFFERENT parameter is untouched by the first one's cooldown. The
    // visibility policy takes two thirds, so both founders carry it.
    let pid = c.st.next_proposal;
    c.ok(
        Tx::Propose { author: 0, kind: ProposalKind::ParamChange { key: ParamKey::SealAmounts, value: 1.0 } },
        &[key(0)],
    );
    c.ok(Tx::Assent { member: 0, proposal: pid }, &[key(0)]);
    c.ok(Tx::Assent { member: 1, proposal: pid }, &[key(1)]);
    assert_eq!(c.st.params.seal_amounts, 1.0);

    // The same one is not, until the cooldown elapses: an assent below the
    // bar is banked, and the one that would enact is refused.
    let pid = c.st.next_proposal;
    c.ok(Tx::Propose { author: 0, kind: ProposalKind::ParamChange { key: ParamKey::RiskK, value: 2.0 } }, &[key(0)]);
    c.ok(Tx::Assent { member: 0, proposal: pid }, &[key(0)]);
    c.err(Tx::Assent { member: 1, proposal: pid }, &[key(1)], ET_GOV_COOLDOWN);
    c.goto(c.st.params.gov_cooldown_epochs + 1);
    c.ok(Tx::Assent { member: 1, proposal: pid }, &[key(1)]);
    assert_eq!(c.st.params.risk_k, 2.0);
}

// -------------------------------------------------------- the envelope --

/// Replay, expiry and the window ceiling, checked before dispatch and in that
/// order — the window checks are meaningless against a stale epoch, which is
/// why the clock advances first.
#[test]
fn the_envelope_rules_bind_before_anything_is_dispatched() {
    let mut c = Chain::founded(1, 1);
    c.back(0, 1, SEED);
    c.goto(10);

    let tx = Tx::repayment(1, 0, 1.0);
    let id = c.tx_id();
    assert_eq!(c.apply_raw(tx.clone(), id, 5, &[key(0), key(1)]), Err(Error(ET_TX_EXPIRED)));
    assert_eq!(
        c.apply_raw(tx.clone(), id, 10 + k::MAX_TX_LIFETIME_EPOCHS + 1, &[key(0), key(1)]),
        Err(Error(ET_TX_WINDOW_TOO_LONG))
    );
    assert!(!c.st.is_applied(&id, 10 + k::MAX_TX_LIFETIME_EPOCHS + 1), "a refused envelope is not recorded at all");

    // Exactly at the ceiling is legal, and spends the id.
    let _ = c.apply_raw(tx.clone(), id, 10 + k::MAX_TX_LIFETIME_EPOCHS, &[key(0), key(1)]);
    assert!(c.st.is_applied(&id, 10 + k::MAX_TX_LIFETIME_EPOCHS));
    assert_eq!(c.apply_raw(tx, id, 10 + k::MAX_TX_LIFETIME_EPOCHS, &[key(0), key(1)]), Err(Error(ET_TX_REPLAY)));
}

/// The replay cache is bounded by the buckets it is kept in: an id can never
/// be retained longer than its own claimed window, and once it is forgotten
/// the expiry check is what refuses the replay instead. The two mechanisms
/// together are what make the cache finite AND the guarantee total.
#[test]
fn the_replay_cache_is_pruned_and_expiry_takes_over() {
    let mut c = Chain::founded(1, 1);
    c.back(0, 1, SEED);

    let id = c.tx_id();
    let _ = c.apply_raw(Tx::repayment(1, 0, 1.0), id, 2, &[key(0), key(1)]);
    assert!(c.st.is_applied(&id, 2));

    c.goto(5);
    assert!(!c.st.is_applied(&id, 2), "the id is forgotten once its window has elapsed");
    assert!(
        !c.st.applied_by_expiry.contains_key(&2),
        "and the bucket goes with it — an emptied bucket left behind is a row nothing reads"
    );
    assert_eq!(
        c.apply_raw(Tx::repayment(1, 0, 1.0), id, 2, &[key(0), key(1)]),
        Err(Error(ET_TX_EXPIRED)),
        "forgetting it reopens nothing: the window check refuses it regardless"
    );
}

/// Identical content under distinct ids is two transactions, not one — the id
/// is the envelope's identity, and the nonce is what a client varies to retry.
#[test]
fn identical_content_under_distinct_ids_applies_twice() {
    let mut c = Chain::founded(1, 2);
    c.back(0, 1, SEED);
    c.back(0, 2, SEED);
    let before = c.st.contracts.len();
    let tx = Tx::Sale {
        seller: Party::Member(2),
        buyer: Party::Member(1),
        amount: 10.0,
        maturity_epochs: MATURITY,
        arb: None,
        offline: None,
    };
    for _ in 0..2 {
        let id = c.tx_id();
        let not_after = c.st.epoch + 5;
        c.apply_raw(tx.clone(), id, not_after, &[key(1), key(2)])
            .expect("distinct ids are distinct transactions");
    }
    assert_eq!(c.st.contracts.len(), before + 2);
}

// ------------------------------------------------------------ the soup --

struct XorShift(u64);
impl XorShift {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn pick(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
}

/// Three hundred transitions drawn at random from nine arms over five
/// transitions (a sale, which is also how a repayment is made, a listing, a
/// default crank, a seed declaration and an extension), most of them refused,
/// every one of them audited.
///
/// The point is not the transitions, it is the audit inside `Chain::apply`:
/// §Verification's invariants must hold after a REFUSED transition exactly as after an
/// accepted one, because `apply` has no rollback and a handler that mutates on
/// its way to an error leaves the mutation on the ledger. Deterministic seed,
/// never randomness — a probe that finds a break on one run in ten is not a
/// gate.
#[test]
fn a_random_soup_of_transitions_never_breaks_an_invariant() {
    let mut c = Chain::founded(2, 4);
    for m in 2..6 {
        c.back(0, m, SEED);
    }
    let mut rng = XorShift(0x00E5_EED0_5EED_CAFE);
    let mut epoch = 0u64;
    for _ in 0..300 {
        let a = rng.pick(6);
        let b = rng.pick(6);
        let last = c.st.next_contract.max(1);
        let tx = match rng.pick(9) {
            0 => Tx::Sale {
                seller: Party::Member(b),
                buyer: Party::Member(a),
                amount: 10.0 + rng.pick(400) as f64,
                maturity_epochs: MATURITY + rng.pick(20),
                arb: None,
                offline: None,
            },
            1 => Tx::ListBeneficiaries { supporter: a, entries: vec![(b, 0.5)] },
            2 => Tx::repayment(a, b, 1.0 + rng.pick(200) as f64),
            3 => Tx::MarkExpired { contract: rng.pick(last) },
            4 => Tx::repayment(b, a, 1.0 + rng.pick(200) as f64),
            5 => Tx::DeclareSeed { member: a, seed: rng.pick(3000) as f64 },
            6 => Tx::Sale {
                seller: Party::Member(a),
                buyer: Party::Member(b),
                amount: 10.0 + rng.pick(300) as f64,
                maturity_epochs: MATURITY,
                arb: None,
                offline: None,
            },
            7 => Tx::ListBeneficiaries { supporter: a, entries: vec![(b, 1.0)] },
            _ => Tx::Extend { contract: rng.pick(last), new_maturity_epoch: c.st.epoch + 40 + rng.pick(40) },
        };
        let _ = c.apply(tx, &[key(a as usize), key(b as usize)]);
        if rng.pick(4) == 0 {
            epoch += rng.pick(8);
            c.goto(epoch);
        }
    }
}

// ---------------------------------------------- what the alphabet no longer has --

/// **The loss pool is not in the alphabet, and this is the gate that says so
/// (§Recourse).**
///
/// `PoolCovenant`, `PoolCommit` and `PoolClaim` were a mutualization layer
/// funded by signatures: a commitment was checked only against the member's own
/// self-declared ceiling, reserved nothing, and was displayed to creditors as
/// coverage. Measured with such a layer, 1.0 of standing pledges 1e9 and mints
/// 399.9998 of a 400 claim while an honest member's 500 minted nothing; and a
/// claim covered solely by its creditor's own arc was pool-claimable, which
/// released the defaulter and drained an honest covenanter to 200.60. Both
/// constructions are gated in `tests/loss.rs` as the model that has no pool in
/// it.
///
/// This one is deliberately at the WIRE, because a retired mechanism comes back
/// through a client or a stored transaction rather than through a call site the
/// compiler can see. Deserialization must refuse these three, and a fourth form
/// asserts the test is not passing for the trivial reason that nothing parses.
#[test]
fn the_signature_funded_coverage_layer_does_not_deserialize() {
    for wire in [
        r#"{"PoolCovenant":{"member":1,"cap_event":100.0,"cap_outstanding":200.0}}"#,
        r#"{"PoolCommit":{"member":1,"amount":1000000000.0}}"#,
        r#"{"PoolClaim":{"contract":0}}"#,
    ] {
        assert!(
            serde_json::from_str::<Tx>(wire).is_err(),
            "a retired transition must not parse — it would be applied by every node that did: {wire}"
        );
    }
    assert!(
        serde_json::from_str::<Tx>(r#"{"MarkExpired":{"contract":0}}"#).is_ok(),
        "and the alphabet that remains still parses, or the assertions above are vacuous"
    );
}

/// **Account creation is not in the alphabet either, and this is the gate at
/// the wire.**
///
/// `OpenAccount` was unbillable by construction — a key nobody knows has no
/// headroom — which is what kept it unapprovable and what left it bounded by
/// nothing but a ledger-wide per-epoch counter. That counter was a censorship
/// lever: measured, an attacker with no standing filled the whole 1024 for a
/// bond spend of zero and shut onboarding for everybody until the boundary.
///
/// At the wire for the same reason as the pool: a retired transition comes back
/// through a client or a stored transaction, not through a call site a compiler
/// can see. And a party named by key must still parse, or the assertion above
/// it is about a format nothing uses.
#[test]
fn account_creation_is_not_a_transition_any_more() {
    for wire in [
        r#"{"OpenAccount":{"keys":[[1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1]]}}"#,
        r#"{"OpenAccount":{"keys":[]}}"#,
    ] {
        assert!(
            serde_json::from_str::<Tx>(wire).is_err(),
            "a retired transition must not parse — it would be applied by every node that did: {wire}"
        );
    }
    let seating = r#"{"Sale":{"seller":{"Member":0},"buyer":{"Key":[1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1]},
        "amount":400.0,"maturity_epochs":30,"arb":null}}"#;
    assert!(
        serde_json::from_str::<Tx>(seating).is_ok(),
        "and what replaced it does parse, or the assertions above are vacuous"
    );
}

/// **Who must sign each transition, stated once and forced by the compiler.**
///
/// The client composes a pending entry from a *claimed* signer set
/// (`tx` in `ui/wallet/src/lib/api/builders.ts`, `plan.signers`), and the node takes that set on
/// trust: it verifies the signatures it is given and assembles at `min_sigs`,
/// but it never derives the set from the transaction. So a client that asks for
/// too FEW signers builds an entry that fills, submits, and is refused at apply
/// with `ET-MEM-003` — a failure the member cannot diagnose and cannot fix.
///
/// This is the "pending pool not re-verified against the alphabet"
/// Verified here, transition by transition,
/// and the match
/// below is exhaustive so a NEW transition cannot be added without somebody
/// saying who signs it — which is the only part of this that survives the next
/// change.
#[test]
fn every_transition_states_who_must_sign_it() {
    /// The parties whose signature `apply` demands, as the client claims them.
    /// `&[]` means permissionless: nobody's signature, and therefore no payer,
    /// which only works because these are priced at zero.
    fn evidence() -> edet_state::types::Evidence {
        edet_state::types::Evidence { path: "/".into(), body: Vec::new(), nonce: [0; 16], attestations: Vec::new() }
    }

    fn who_signs(tx: &Tx) -> &'static [&'static str] {
        match tx {
            // Both parties to a trade, and either may be named by KEY, in
            // which case that key must be among the signers. A sale whose
            // whole amount nets is a repayment, and its buyer signs it by its
            // own key like any other: guardians rotate a lost key first and
            // sign no repayment (`guardians.rs`).
            Tx::Sale { .. } => &["seller", "buyer"],
            // Deferring an IOU's date is its holder's concession to make.
            Tx::Extend { .. } => &["debtor", "creditor"],
            Tx::ArbAttest { .. } => &["arbiter"],
            // The member's own acts.
            Tx::DeclareSeed { .. } | Tx::Exit { .. } => &["member"],
            // Registering the key an operator's VALIDATOR signs with is the
            // member's own act, and only theirs: it is the one key on the
            // ledger that never signs a transaction, so nobody else's consent
            // is at stake.
            Tx::SetConsensusKey { .. } => &["member"],
            Tx::RegisterGuardians { .. } | Tx::RotateVeto { .. } => &["member"],
            // A pending exit called off: the member's own, as the exit is.
            Tx::Stay { .. } => &["member"],
            Tx::ListBeneficiaries { .. } => &["supporter"],
            Tx::Propose { .. } => &["author"],
            Tx::Assent { .. } => &["member"],
            // Taking a proposal back is its author's act and nobody else's.
            Tx::Withdraw { .. } => &["author"],
            // A threshold of the member's OWN guardians, which is the whole of
            // key recovery: the member is by assumption unable to sign.
            Tx::RotateRequest { .. } => &["threshold of guardians", "each new key"],
            // The three permissionless ones. Anyone may crank them, so nobody
            // is named — and that only works because they cost nothing: an
            // unpayable priced transition is refused (`ET-BND-004`).
            Tx::MarkExpired { .. } | Tx::ForfeitBonds { .. } | Tx::RotateFinalize { .. } => &[],
            // A corridor send is its sender's; a mirror its beneficiary's. The
            // other five are cranks on a partner's evidence (a forward priced
            // to the corridor row, which signs nothing).
            Tx::CorridorSend { .. } => &["sender"],
            Tx::CorridorMirror { .. } => &["seller"],
            Tx::CorridorRefuse { .. }
            | Tx::CorridorSettle { .. }
            | Tx::CorridorSetUpdate { .. }
            | Tx::CorridorPartnerUnit { .. }
            | Tx::CorridorForward { .. } => &[],
        }
    }

    // The alphabet, one of each. Hand-listed, but the match above is not: a
    // new variant fails to compile until its signers are stated.
    let alphabet: Vec<Tx> = vec![
        Tx::RegisterGuardians { member: 0, guardians: vec![], threshold: 2, veto_window_epochs: 30 },
        Tx::RotateRequest { member: 0, new_keys: vec![] },
        Tx::RotateVeto { member: 0 },
        Tx::RotateFinalize { member: 0 },
        Tx::Exit { member: 0 },
        Tx::ListBeneficiaries { supporter: 0, entries: vec![] },
        Tx::Sale {
            seller: Party::Member(0),
            buyer: Party::Member(1),
            amount: 1.0,
            maturity_epochs: 30,
            arb: None,
            offline: None,
        },
        Tx::DeclareSeed { member: 0, seed: 1.0 },
        Tx::SetConsensusKey { member: 0, key: Some([9u8; 32]), proof: [0u8; 64] },
        Tx::Sale {
            seller: Party::Member(1),
            buyer: Party::Member(0),
            amount: 1.0,
            maturity_epochs: 30,
            arb: None,
            offline: None,
        },
        Tx::repayment(0, 1, 1.0),
        Tx::Extend { contract: 0, new_maturity_epoch: 99 },
        Tx::MarkExpired { contract: 0 },
        Tx::ArbAttest { contract: 0, arbiter: 0, amount: 1.0 },
        Tx::Propose { author: 0, kind: ProposalKind::Suspend { member: 1 } },
        Tx::Assent { member: 0, proposal: 0 },
        Tx::Withdraw { author: 0, proposal: 0 },
        Tx::ForfeitBonds { member: 0 },
        Tx::CorridorSend {
            sender: 0,
            partner: "p".into(),
            beneficiary: [1u8; 32],
            amount: 1.0,
            maturity_epochs: 30,
            route: vec![],
        },
        Tx::CorridorMirror {
            partner: "p".into(),
            n: 0,
            evidence: evidence(),
            seller: Party::Member(0),
            maturity_epochs: 30,
            rate_ppb: 1_000_000_000,
        },
        Tx::CorridorRefuse { partner: "p".into(), evidence: evidence() },
        Tx::CorridorSettle { partner: "p".into(), evidence: evidence() },
        Tx::CorridorSetUpdate { partner: "p".into(), evidence: evidence() },
        Tx::CorridorPartnerUnit { partner: "p".into(), evidence: evidence() },
        Tx::CorridorForward { partner: "p".into(), n: 0, evidence: evidence() },
        Tx::Stay { member: 0 },
    ];
    assert_eq!(alphabet.len(), 26, "the alphabet is twenty-four transitions, the sale listed in three forms");

    let st = edet_state::state::State::default();
    for tx in &alphabet {
        let signers = who_signs(tx);
        // **A transition nobody signs must be free**, or the bond gate refuses
        // it for having no payer and the crank is unreachable by anybody but a
        // member willing to pay for a chore that is not theirs. The one
        // exception is the corridor forward, priced to the corridor row the
        // evidence names (`bond::mirror_row`) and free where none can be
        // (`bond::due_after`), so it is never unpayable.
        if signers.is_empty() && !matches!(tx, Tx::CorridorForward { .. }) {
            assert_eq!(
                edet_state::bond::bond_multiple(&st, tx),
                0.0,
                "{tx:?} names no signer, so it must cost nothing — otherwise ET-BND-004"
            );
        }
        if matches!(tx, Tx::CorridorForward { .. }) {
            assert_eq!(edet_state::bond::bond_multiple(&st, tx), 1.0, "a forward is priced as a mirror is");
            assert_eq!(
                edet_state::bond::due(&st, tx, &[]),
                edet_state::bond::Due::Free,
                "and free where no row can be vetted"
            );
        }
    }

    // And the converse, which is the half that would rot silently: exactly
    // eight transitions are permissionless. One more appearing here without a
    // reason is a free write channel; one disappearing is a crank that now
    // needs a volunteer to fund it.
    let permissionless: Vec<&Tx> = alphabet.iter().filter(|tx| who_signs(tx).is_empty()).collect();
    assert_eq!(
        permissionless.len(),
        8,
        "MarkExpired, ForfeitBonds, RotateFinalize and the five corridor cranks — and nothing else"
    );
}

/// **A consensus key is a claimed key.** `set_consensus_key` refused a member
/// key, and nothing refused the other direction: a rotation or a seating could
/// take a validator's consensus key as a member key, and one key was two
/// identities with the audit green.
///
/// Mutation that bites: drop the `consensus_key` clause from `key_is_claimed`.
#[test]
fn a_consensus_key_cannot_become_a_member_key() {
    let mut c = Chain::founded(3, 0);
    c.validator(0);
    let ck = common::consensus_key(0);
    c.ok(Tx::RegisterGuardians { member: 1, guardians: vec![0, 2], threshold: 2, veto_window_epochs: 30 }, &[key(1)]);
    c.err(Tx::RotateRequest { member: 1, new_keys: vec![ck] }, &[key(0), key(2), ck], ET_ADM_DUP_KEY);
    c.err(
        Tx::Sale {
            seller: Party::Member(1),
            buyer: Party::Key(ck),
            amount: 1.0,
            maturity_epochs: 30,
            arb: None,
            offline: None,
        },
        &[ck, key(1)],
        ET_ADM_DUP_KEY,
    );
    assert!(c.st.add_seed_member(vec![ck], 1.0).is_err(), "nor may a ceremony seat one");
    // And the audit refuses a state built with the overlap by hand.
    let mut st = c.st.clone();
    st.key_index.insert(ck, 1);
    st.members.get_mut(&1).expect("member 1").keys.push(ck);
    assert!(edet_state::invariants::audit(&st).is_err(), "one key, two identities, is not a state that can exist");
}
