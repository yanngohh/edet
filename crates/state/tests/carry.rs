//! **The carry: a covered debt that falls due unpaid is carried one more term
//! by negative debt parked past its stamp** (`sale::carry`).
//!
//! The members holding negative debt past its stamp, the largest holding
//! first, pay the community the row's covered part as far as they reach, and
//! each holds its piece for a term: the hold divided among the pieces, the
//! guarantee on each, the debtor's standing still consumed and the debtor not
//! in default. What nobody reached, and what the seller lent past the cover,
//! stay on the row, due when they were. Falling due again, a piece goes back
//! to the community, its holder is credited what it is still owed, stamped
//! that day, and the default runs as it always has.
//!
//! Every other suite founds with the levy off (`common::Chain::founded_with`);
//! this one founds with it on, as every real chain runs, at the genesis window
//! of three terms. **Every transition is audited** by the driver, so a carry
//! that broke conservation, a hold or a guarantee halts the probe that made it.

mod common;

use common::*;
use edet_kernel::constants as k;
use edet_state::errors::*;
use edet_state::state::State;
use edet_state::tx::Tx;
use edet_state::types::*;
use std::collections::BTreeMap;

/// The chain's term: a carried row falls due one term after the boundary that
/// carried it.
const TERM: u64 = k::MIN_MATURITY_EPOCHS;
/// A covered term long enough that nothing bought on it falls due in a scene.
const LONG: u64 = 300;

/// One seed member, `0`, standing behind everybody; then `members` accounts.
fn chain(members: usize) -> Chain {
    let mut c = Chain::founded(1, members);
    c.st.params.lapse = true;
    c
}

/// `buyer` buys `amount` from `seller` on `term`; the row's id.
fn sell(c: &mut Chain, seller: MemberId, buyer: MemberId, amount: f64, term: u64) -> ContractId {
    let id = c.st.next_contract;
    c.ok(
        Tx::Sale {
            seller: Party::Member(seller),
            buyer: Party::Member(buyer),
            amount,
            maturity_epochs: term,
            arb: None,
            offline: None,
        },
        &[key(seller as usize), key(buyer as usize)],
    );
    id
}

/// What `m` holds past its parts' stamps.
fn parked(c: &Chain, m: MemberId) -> u64 {
    let epoch = c.st.epoch;
    let mm = &c.st.members[&m];
    mm.pos_parts
        .iter()
        .filter(|&&(stamp, _)| stamp <= epoch)
        .map(|&(_, a)| a)
        .sum::<u64>()
        .min(mm.pos)
}

fn pos(c: &Chain, m: MemberId) -> u64 {
    c.st.members[&m].pos
}

/// What `m` owes the community as legs of defaults it stood behind.
fn legs(c: &Chain, m: MemberId) -> u64 {
    c.st.contracts
        .values()
        .filter(|x| x.debtor == m && x.owed == Owed::Community)
        .filter(|x| matches!(x.status, ContractStatus::Active | ContractStatus::Expired))
        .map(|x| x.community_part())
        .sum()
}

/// What the seed members have committed on their arcs, live holds and the
/// pool together.
fn committed(c: &Chain) -> u64 {
    c.st.committed.values().sum()
}

/// **The scene**: H sold P `float` on a long term at the founding and holds
/// it, parked past its stamp by day 100; D, backed for 500, buys 300 from S on
/// the chain's term that day, covered whole, and never pays. Returns the
/// chain, D's row and `(d, s, h, p)`.
fn scene(float: f64) -> (Chain, ContractId, [MemberId; 4]) {
    let (d, s, h, p) = (1u64, 2u64, 3u64, 4u64);
    let mut c = chain(8);
    c.back(0, p, 2000.0);
    sell(&mut c, h, p, float, LONG);
    c.goto(100);
    assert_eq!(parked(&c, h), State::to_minor(float), "H's float is parked past its stamp");
    c.back(0, d, 500.0);
    let row = sell(&mut c, s, d, 300.0, TERM);
    let r = &c.st.contracts[&row];
    assert!(r.covered && r.uncovered == 0 && r.owed == Owed::Purchase, "covered whole: {r:?}");
    (c, row, [d, s, h, p])
}

/// **A covered debt falling due unpaid is carried a term by the negative debt
/// parked past its stamp.** The day after D's date, H's parked float has paid
/// the community D's 300 and holds the row: owed to H whole, due a term on,
/// with the hold it had. D owes what it owed, is in no default and has taken
/// no new debt today; the seed member owes nothing; the two sides are still
/// one quantity.
///
/// Mutation that bites: drop `sale::carry` from `apply::sweep_cranks`; the
/// row defaults onto the seed member.
#[test]
fn a_covered_debt_falling_due_unpaid_is_carried_a_term_by_parked_negative_debt() {
    let (mut c, row, [d, s, h, _]) = scene(600.0);
    let before = c.st.contracts[&row].clone();
    let committed_before = committed(&c);
    c.goto(before.maturity_epoch + 1);
    let r = c.st.contracts[&row].clone();
    assert!(r.carried(), "carried: {r:?}");
    assert_eq!((r.creditor, r.owed, r.status), (h, Owed::Creditor, ContractStatus::Active));
    assert_eq!(r.maturity_epoch, c.st.epoch + TERM, "for one term from the boundary that carried it");
    assert_eq!((r.outstanding, r.uncovered), (before.outstanding, 0), "the whole covered part");
    assert_eq!((&r.held, r.pooled), (&before.held, before.pooled), "the hold where it was");
    assert_eq!(committed(&c), committed_before, "and the seed behind it");
    assert_eq!(pos(&c, h), State::to_minor(300.0), "H paid the community 300 of its float");
    assert_eq!(parked(&c, h), pos(&c, h), "from its parts stamped first");
    let dm = &c.st.members[&d];
    assert_eq!((dm.debt_out, dm.rep.open_default), (State::to_minor(300.0), 0), "D owes 300 and is in no default");
    assert_eq!(dm.rep.d_in_minor, 0, "and took on no new debt today");
    assert_eq!(legs(&c, 0), 0, "the seed member stepped in for nothing");
    assert_eq!(pos(&c, s), State::to_minor(300.0), "S keeps what it was paid");
}

/// **A parked holding carries what it reaches, and only what is parked.** H
/// holds 100 parked past its stamp and 500 it was paid since; nobody else
/// holds anything parked. D's 300 falls due: H's parked 100 carries a piece of
/// 100, a row of its own, and the 200 nobody reached stays on D's row, owed to
/// the community with its slice of the hold, and defaults onto the seed member
/// that day. H keeps the 500 it was paid since.
///
/// Mutations that bite: read a holder's whole balance for its reach in
/// `sale::carry` (`parked` returning `pos`); H's young parts carry all 300.
/// Leave the row its whole hold beside the piece (the audit refuses the hold
/// counted twice).
#[test]
fn a_parked_holding_short_of_the_covered_part_carries_what_it_reaches() {
    let (mut c, row, [d, _, h, p]) = scene(100.0);
    sell(&mut c, h, p, 500.0, LONG);
    assert_eq!((pos(&c, h), parked(&c, h)), (State::to_minor(600.0), State::to_minor(100.0)));
    let next = c.st.next_contract;
    c.default_on(row);
    let piece = c.st.contracts[&next].clone();
    assert!(piece.carried() && piece.creditor == h, "H's piece: {piece:?}");
    assert_eq!((piece.outstanding, piece.holds()), (State::to_minor(100.0), State::to_minor(100.0)));
    let r = &c.st.contracts[&row];
    assert_eq!((r.creditor, r.outstanding), (0, State::to_minor(200.0)), "the rest, subrogated to the seed member");
    assert_eq!(legs(&c, 0), State::to_minor(200.0), "which owes the community its share of the rest");
    assert_eq!(pos(&c, h), State::to_minor(500.0), "H keeps what it was paid since");
    assert_eq!(c.st.members[&d].debt_out, State::to_minor(300.0), "D owes what it owed, in two rows");
}

/// What every row of `debtor` holds, summed: the arcs and the seed of the
/// fixed holds, and the pooled draws by seed arc (`Contract.sources`).
type Holds = (BTreeMap<(usize, usize), u64>, BTreeMap<usize, u64>, BTreeMap<usize, u64>);

fn holds_of(c: &Chain, debtor: MemberId) -> Holds {
    let (mut arcs, mut seed, mut pooled) = (BTreeMap::new(), BTreeMap::new(), BTreeMap::new());
    for x in c.st.contracts.values().filter(|x| x.debtor == debtor && x.covered) {
        for &(k, a) in &x.held.edges {
            *arcs.entry(k).or_insert(0) += a;
        }
        for &(u, a) in &x.held.seed {
            *seed.entry(u).or_insert(0) += a;
        }
        for &(u, a) in &x.sources {
            *pooled.entry(u).or_insert(0) += a;
        }
    }
    (arcs, seed, pooled)
}

/// **A debt three holders reach is carried in three pieces.** H1, H2 and H3
/// hold 150, 120 and 100 parked; D's 300, covered on two seed members' arcs,
/// falls due. H1 carries 150 on D's own row, H2 120 and H3 the last 30 on rows
/// of their own: each a flow cut from the hold by route, the three summing to
/// the hold arc for arc and seed for seed, and the two sides one quantity (the
/// driver audits every step). D is then paid 150, which pays H1's piece, the
/// first due, whole; when the pieces fall due again H2's and H3's go back to
/// the community, their holders are credited, and they default onto the seed
/// members while H1's stays paid. Run for a debtor drawing on the pool and for
/// a seed member, whose own debt holds arcs of its own.
///
/// Mutations that bite: let a pooled part draw the whole of each source it
/// reaches in `split_hold` (the parts draw more than the hold, and the audit
/// halts); let a fixed part take the whole of each route it reaches (the
/// parts no longer sum to the hold, and the seed member's debt is not
/// carried).
#[test]
fn a_debt_three_holders_reach_is_carried_in_three_pieces() {
    for seed_debtor in [false, true] {
        let (h1, h2, h3, s, p, y) = (3u64, 4u64, 5u64, 6u64, 7u64, 8u64);
        let mut c = Chain::founded_with(&[SEED, SEED, SEED], 8);
        c.st.params.lapse = true;
        // A seed member's own debt is a fixed hold; any other debtor's draws
        // on the pool.
        let d = if seed_debtor { 2u64 } else { 9u64 };
        c.back(0, p, 2000.0);
        for (h, amount) in [(h1, 150.0), (h2, 120.0), (h3, 100.0)] {
            sell(&mut c, h, p, amount, LONG);
        }
        c.goto(100);
        c.back(0, d, 150.0);
        c.back(1, d, 150.0);
        let row = sell(&mut c, s, d, 300.0, TERM);
        let before = c.st.contracts[&row].clone();
        assert!(before.covered && before.uncovered == 0, "covered whole: {before:?}");
        assert_eq!(before.pooled > 0, !seed_debtor, "pooled for a member, fixed for a seed member");
        let held_before = holds_of(&c, d);
        let next = c.st.next_contract;
        c.goto(before.maturity_epoch + 1);

        let pieces = [row, next, next + 1];
        let expect = [(h1, 150.0), (h2, 120.0), (h3, 30.0)];
        for (&id, &(h, amount)) in pieces.iter().zip(&expect) {
            let x = &c.st.contracts[&id];
            assert!(x.carried() && x.creditor == h, "seed debtor {seed_debtor}: piece {id}: {x:?}");
            assert_eq!((x.outstanding, x.holds()), (State::to_minor(amount), State::to_minor(amount)));
        }
        assert_eq!(holds_of(&c, d), held_before, "seed debtor {seed_debtor}: the pieces hold what the row held");
        assert_eq!(c.st.members[&d].debt_out, State::to_minor(300.0), "D owes what it owed");
        assert_eq!(
            (pos(&c, h1), pos(&c, h2), pos(&c, h3)),
            (0, 0, State::to_minor(70.0)),
            "each paid its piece from what it held parked"
        );

        c.back(1, y, 500.0);
        sell(&mut c, d, y, 150.0, LONG);
        assert_eq!(c.st.contracts[&row].status, ContractStatus::Settled, "D's receipt paid H1's piece, due first");
        assert_eq!(pos(&c, h1), State::to_minor(150.0), "to H1");
        assert!(c.st.contracts[&next].carried() && c.st.contracts[&(next + 1)].carried());

        c.goto(c.st.contracts[&next].maturity_epoch + 1);
        for (id, h) in [(next, h2), (next + 1, h3)] {
            assert_eq!(c.st.contracts[&id].status, ContractStatus::Expired, "seed debtor {seed_debtor}: piece {id}");
            assert_ne!(c.st.contracts[&id].creditor, h, "subrogated away from its holder");
        }
        assert_eq!(pos(&c, h2), State::to_minor(120.0), "H2 is credited its piece");
        assert_eq!(pos(&c, h3), State::to_minor(100.0), "H3 its piece, beside what it kept");
        assert_eq!(c.st.contracts[&row].status, ContractStatus::Settled, "and H1's piece stays paid");
        assert_eq!(c.st.members[&d].rep.open_default, State::to_minor(150.0), "D in default for the two pieces");
    }
}

/// **What the seller lent past the cover stays its claim, due when it was.**
/// D, backed for 200, buys 300 from S with a panel: 200 covered, 100 S's own
/// IOU. At the date H carries the covered 200 on a row of its own, with the
/// hold; the row S sold on keeps its id, its panel and S's 100, uncovered, and
/// defaults that day as S's own loss. D owes what it owed, counted once.
///
/// Mutations that bite: carry the row whole, its IOU part with it (the audit
/// refuses a carried row that leaves anything at its creditor's risk); count
/// the carried part as new debt on D's counters, as booking it through
/// `open_obligation` would.
#[test]
fn what_the_seller_lent_past_the_cover_stays_its_claim_due_when_it_was() {
    let (d, s, h, p, x) = (1u64, 2u64, 3u64, 4u64, 5u64);
    let mut c = chain(8);
    c.back(0, p, 2000.0);
    sell(&mut c, h, p, 600.0, LONG);
    c.goto(100);
    c.back(0, d, 200.0);
    let row = c.st.next_contract;
    c.ok(
        Tx::Sale {
            seller: Party::Member(s),
            buyer: Party::Member(d),
            amount: 300.0,
            maturity_epochs: TERM,
            arb: Some(ArbTermsWire {
                arbiters: [x].into_iter().collect(),
                quorum: 1,
                window_epochs: 2 * TERM,
                award_cap: 300.0,
            }),
            offline: None,
        },
        &[key(s as usize), key(d as usize)],
    );
    let before = c.st.contracts[&row].clone();
    assert_eq!((before.covered_part(), before.uncovered), (State::to_minor(200.0), State::to_minor(100.0)));
    let next = c.st.next_contract;
    c.goto(before.maturity_epoch + 1);

    let remnant = c.st.contracts[&row].clone();
    assert_eq!((remnant.creditor, remnant.owed), (s, Owed::Creditor), "S's claim");
    assert_eq!((remnant.outstanding, remnant.uncovered), (State::to_minor(100.0), State::to_minor(100.0)));
    assert!(!remnant.covered && remnant.holds() == 0, "uncovered, holding nothing");
    assert_eq!(remnant.status, ContractStatus::Expired, "due when it was, in default today");
    assert!(remnant.arb.is_some(), "with its panel");

    let carried = c.st.contracts[&next].clone();
    assert!(carried.carried() && carried.creditor == h, "the covered part is H's: {carried:?}");
    assert_eq!(carried.outstanding, State::to_minor(200.0));
    assert_eq!((&carried.held, carried.pooled, &carried.sources), (&before.held, before.pooled, &before.sources));
    assert!(carried.arb.is_none(), "the panel stays with the sale it binds");

    let dm = &c.st.members[&d];
    assert_eq!(dm.debt_out, State::to_minor(300.0), "D owes what it owed");
    assert_eq!(dm.rep.open_default, State::to_minor(100.0), "in default for S's part alone");
    assert_eq!(dm.rep.d_in_minor, 0, "and took on nothing new today");
}

/// **A debtor that never pays draws no cover by being carried, nor after.**
/// D spends its whole capacity on S and never pays. Carried, its hold stands
/// on the row, so its capacity stays spent and a second purchase is not
/// covered; handed back and defaulted, the piece keeps it spent.
///
/// Mutation that bites: release the row's hold at the carry and leave it the
/// holder's uncovered claim; D's capacity comes back and it buys on cover
/// again.
#[test]
fn a_debtor_that_never_pays_draws_no_cover_while_carried_or_after() {
    let (d, s, h, p, y) = (1u64, 2u64, 3u64, 4u64, 5u64);
    let mut c = chain(8);
    c.back(0, p, 2000.0);
    sell(&mut c, h, p, 600.0, LONG);
    c.goto(100);
    c.back(0, d, 300.0);
    let cap = c.cap(d);
    let row = sell(&mut c, s, d, cap, TERM);
    assert_eq!(c.cap(d), 0.0, "D spent its whole capacity");
    c.goto(c.st.contracts[&row].maturity_epoch + 1);
    assert_eq!(c.cap(d), 0.0, "D's standing stays consumed while it is carried");
    assert!(c.st.contracts[&row].carried(), "carried by H");
    let again = sell(&mut c, y, d, 50.0, TERM);
    assert!(!c.st.contracts[&again].covered, "a second purchase is an IOU");
    c.goto(c.st.contracts[&row].maturity_epoch + 1);
    assert_eq!(c.st.contracts[&row].status, ContractStatus::Expired, "handed back, it defaults");
    assert_eq!(c.cap(d), 0.0, "and D's standing stays consumed after");
}

/// **Carried once: falling due again, the row goes back to the community.**
/// A term after H carried it, D still has not paid. H is credited the 300 it
/// is owed, stamped that day, so it is parked again; the row is a purchase
/// again and defaults onto the seed member as it would have at its date. H
/// holds more than enough parked to carry it a second time, and does not.
///
/// Mutations that bite: hand back before carrying in `sale::carry` (the row
/// handed back is carried again); credit the holder a part stamped a window
/// ahead (its claim comes back young, out of the levy's parked tier).
#[test]
fn a_carried_row_falling_due_again_goes_back_to_the_community_and_defaults() {
    let (mut c, row, [d, _, h, _]) = scene(600.0);
    c.goto(c.st.contracts[&row].maturity_epoch + 1);
    let carried = c.st.contracts[&row].clone();
    assert!(carried.carried());
    c.goto(carried.maturity_epoch + 1);
    let r = c.st.contracts[&row].clone();
    assert_eq!(r.status, ContractStatus::Expired, "a default once it falls due again: {r:?}");
    assert_eq!(r.creditor, 0, "subrogated to the seed member, not carried again");
    assert_eq!(pos(&c, h), State::to_minor(600.0), "H is credited what it was owed");
    assert_eq!(parked(&c, h), pos(&c, h), "parked again, stamped the day it came back");
    assert_eq!(legs(&c, 0), State::to_minor(300.0), "the seed member owes its share, as at the date");
    assert_eq!(c.st.members[&d].rep.open_default, State::to_minor(300.0), "D is in default");
}

/// **While carried, the debtor's receipts pay the holder, and the hold
/// follows them down.** A buyer pays D 100 for goods: the 100 goes to H, D's
/// row and its hold fall by 100, and the seed is given back that much.
///
/// Mutation that bites: leave the row's creditor the seller at the carry;
/// D's receipt goes to S, which never paid for it.
#[test]
fn the_debtors_receipts_pay_the_holder_and_the_hold_follows_them_down() {
    let (mut c, row, [d, s, h, _]) = scene(600.0);
    let y = 5u64;
    c.goto(c.st.contracts[&row].maturity_epoch + 1);
    assert!(c.st.contracts[&row].carried());
    let (h_was, s_was, committed_was) = (pos(&c, h), pos(&c, s), committed(&c));
    c.back(0, y, 500.0);
    sell(&mut c, d, y, 100.0, LONG);
    let r = c.st.contracts[&row].clone();
    assert_eq!(r.outstanding, State::to_minor(200.0), "D's receipt paid its row");
    assert_eq!(r.holds(), State::to_minor(200.0), "and the hold followed it down");
    assert_eq!(pos(&c, h) - h_was, State::to_minor(100.0), "to H, which holds the row");
    assert_eq!(pos(&c, s), s_was, "and nothing to S");
    assert_eq!(committed(&c), committed_was, "the seed holds Y's new 100 where it held D's paid 100");
}

/// **A carried row is not extended.** Its holder is made whole when it falls
/// due again and the seed members stand behind it, so H and D together may
/// not move its date: refused as a debt to the community is.
///
/// Mutation that bites: drop `Contract::carried` from `apply::extend`'s
/// refusal.
#[test]
fn a_carried_row_is_not_extended() {
    let (mut c, row, [d, _, h, _]) = scene(600.0);
    c.goto(c.st.contracts[&row].maturity_epoch + 1);
    let due = c.st.contracts[&row].maturity_epoch;
    c.err(
        Tx::Extend { contract: row, new_maturity_epoch: due + 5 },
        &[key(d as usize), key(h as usize)],
        ET_CTR_BAD_STATE,
    );
    assert_eq!(c.st.contracts[&row].maturity_epoch, due);
}

/// **A first purchase carried keeps its guarantee, and its loss lands on the
/// inviter as at its date.** I invites N and stands behind its first
/// purchase; N never pays. H carries it with I still standing behind it, so I
/// may not leave; falling due again, it is handed back and the loss lands on
/// I, as a leg, and not on the seed member whose arcs the hold runs over.
///
/// Mutation that bites: drop the guarantee at the carry; the loss lands on
/// the seed member and I may leave.
#[test]
fn a_first_purchase_carried_keeps_its_guarantee_and_its_loss_lands_on_the_inviter() {
    let (h, p, i, x) = (3u64, 4u64, 5u64, 6u64);
    let mut c = chain(8);
    c.back(0, p, 2000.0);
    sell(&mut c, h, p, 600.0, LONG);
    c.goto(100);
    c.back(0, i, 1000.0);
    let nk = stranger_key(1);
    let row = c.st.next_contract;
    c.ok(
        Tx::Sale {
            seller: Party::Member(i),
            buyer: Party::Key(nk),
            amount: 200.0,
            maturity_epochs: TERM,
            arb: None,
            offline: None,
        },
        &[nk, key(i as usize)],
    );
    let r = c.st.contracts[&row].clone();
    assert!(r.covered && r.guarantor == Some(i), "covered on I's guarantee: {r:?}");
    // I spends what it was paid, so nothing but its guarantee keeps it here.
    let paid = State::from_minor(pos(&c, i));
    sell(&mut c, x, i, paid, 0);
    c.goto(r.maturity_epoch + 1);
    let carried = c.st.contracts[&row].clone();
    assert!(carried.carried() && carried.creditor == h, "carried by H: {carried:?}");
    assert_eq!(carried.guarantor, Some(i), "I still stands behind it");
    c.ask_to_leave(i, &[key(i as usize)]);
    c.err(Tx::Exit { member: i }, &[key(i as usize)], ET_SED_GUARANTOR);
    c.goto(carried.maturity_epoch + 1);
    let r = c.st.contracts[&row].clone();
    assert_eq!((r.status, r.creditor), (ContractStatus::Expired, i), "the piece is I's");
    assert_eq!(legs(&c, i), r.outstanding, "and so is the leg");
    assert_eq!(legs(&c, 0), 0, "the seed member owes nothing");
}

/// **A holder that leaves mid-carry leaves what it is owed to the reserve.**
/// H's whole holding carries D's row, so H holds nothing and leaves. What D
/// pays on the row, and what the row owes when it falls due again, go to the
/// reserve (`State::recovered`), as an IOU a creditor left behind is paid;
/// the default then runs as at the date, and the two sides stay one quantity
/// at every step (the driver audits each).
///
/// Mutation that bites: credit an exited holder at the hand-back
/// (`pay_unstaked` without its exit check); the credit is refused half way
/// and the audit halts on a broken balance.
#[test]
fn a_holder_that_leaves_mid_carry_leaves_what_it_is_owed_to_the_reserve() {
    let (mut c, row, [d, _, h, _]) = scene(300.0);
    let y = 5u64;
    c.goto(c.st.contracts[&row].maturity_epoch + 1);
    assert!(c.st.contracts[&row].carried() && pos(&c, h) == 0, "H's whole holding carries it");
    c.ask_to_leave(h, &[key(h as usize)]);
    c.ok(Tx::Exit { member: h }, &[key(h as usize)]);
    c.back(0, y, 500.0);
    sell(&mut c, d, y, 100.0, LONG);
    assert_eq!(c.st.recovered, State::to_minor(100.0), "D's payment goes to the reserve");
    c.goto(c.st.contracts[&row].maturity_epoch + 1);
    assert_eq!(c.st.contracts[&row].status, ContractStatus::Expired);
    assert_eq!(c.st.recovered, State::to_minor(300.0), "and what the row still owed");
    assert_eq!(legs(&c, 0), State::to_minor(200.0), "the seed member owes what D left unpaid");
}

/// **A seed member carrying a debt its own seed covers ends where its share
/// would leave it.** U sold and holds the most parked negative debt; D's 300,
/// covered on U's seed, falls due and U carries it. Handed back a term on, U
/// pays its share of the default from what it was credited: it ends 300
/// lower, owing no leg, exactly as if the default had landed at the date.
///
/// Mutation that bites: none narrower than the hand-back's credit; drop it
/// and U ends 300 short of its share (the audit halts first, on the balance).
#[test]
fn a_seed_member_carrying_a_debt_on_its_own_seed_ends_where_its_share_would_leave_it() {
    let (u, d, s, p) = (0u64, 1u64, 2u64, 3u64);
    let mut c = chain(8);
    c.back(u, p, 2000.0);
    sell(&mut c, u, p, 600.0, LONG);
    c.goto(100);
    let held = pos(&c, u);
    c.back(u, d, 500.0);
    let row = sell(&mut c, s, d, 300.0, TERM);
    c.goto(c.st.contracts[&row].maturity_epoch + 1);
    let r = c.st.contracts[&row].clone();
    assert!(r.carried() && r.creditor == u, "U carries it: {r:?}");
    c.goto(r.maturity_epoch + 1);
    assert_eq!(c.st.contracts[&row].status, ContractStatus::Expired);
    assert_eq!(pos(&c, u), held - State::to_minor(300.0), "U paid its share from its balance");
    assert_eq!(legs(&c, u), 0, "and owes no leg");
}

/// **A holder and its debtor gain nothing together.** H sells its accomplice
/// D 300 on cover, D never pays, and H's own parked float carries the row.
/// When it falls due again H is credited it parked, D defaults onto the seed
/// member, D's standing stays consumed: H holds what it would have held had
/// D defaulted at its date, as parked as it was, and the seed member owes the
/// whole share. The carry moved the date by a term and nothing else.
///
/// Mutation that bites: credit the holder a part stamped a window ahead at
/// the hand-back; H's float comes back young, out of the levy's parked tier.
#[test]
fn a_holder_and_its_debtor_gain_nothing_together() {
    let (d, h, p) = (1u64, 3u64, 4u64);
    let mut c = chain(8);
    c.back(0, p, 2000.0);
    sell(&mut c, h, p, 600.0, LONG);
    c.goto(100);
    c.back(0, d, 300.0);
    let row = sell(&mut c, h, d, 300.0, TERM);
    assert_eq!(c.cap(d), 0.0, "D spent its whole capacity");
    let (held, was_parked) = (pos(&c, h), parked(&c, h));
    assert_eq!((held, was_parked), (State::to_minor(900.0), State::to_minor(600.0)));
    c.goto(c.st.contracts[&row].maturity_epoch + 1);
    assert!(c.st.contracts[&row].carried() && c.st.contracts[&row].creditor == h, "H carries its own buyer");
    c.goto(c.st.contracts[&row].maturity_epoch + 1);
    assert_eq!(c.st.contracts[&row].status, ContractStatus::Expired);
    assert_eq!((pos(&c, h), parked(&c, h)), (held, was_parked), "H ends as it began, as parked");
    assert_eq!(legs(&c, 0), State::to_minor(300.0), "the seed member owes the whole share");
    assert_eq!(c.cap(d), 0.0, "and D's standing stays consumed");
}

/// **The audit holds a carried row to a term from today.** Carried a term
/// out and moved by nothing after, a carried row due later than that was
/// written by nothing the carry or `Extend` does: the cold audit refuses it,
/// and so does the delta behind a warm cache.
///
/// Mutation that bites: drop the date clause from `invariants::carried_row`.
#[test]
fn the_audit_refuses_a_carried_row_due_past_a_term_from_today() {
    use edet_state::invariants::{audit, audit_with_cache, AuditCache};

    let (mut c, row, _) = scene(600.0);
    c.goto(c.st.contracts[&row].maturity_epoch + 1);
    let mut st = c.st.clone();
    let mut cache = AuditCache::default();
    audit_with_cache(&mut st, &mut cache).expect("the scene is legal");
    audit_with_cache(&mut st, &mut cache).expect("and stays legal");
    assert!(st.contracts[&row].carried());
    st.contracts.get_mut(&row).unwrap().maturity_epoch = st.epoch + TERM + 1;
    let cold = audit(&st).expect_err("a carried row due past a term");
    assert!(cold.0.contains("past the term"), "{}", cold.0);
    let full = cache.full_audits();
    let warm = audit_with_cache(&mut st, &mut cache).expect_err("and the cached audit sees it too");
    assert!(warm.0.contains("past the term"), "{}", warm.0);
    assert_eq!(cache.full_audits(), full, "by the delta, not the whole audit");
}

/// **A carried row's debtor lends its holder no seat.** A seat is drawn on a
/// buyer that chose to owe its seller (`State::drawn_sponsor`); D never bought
/// from H, so D is no candidate for a seat drawn for H while H holds its row.
///
/// Mutation that bites: drop `Contract::carried` from
/// `State::draw_candidates_except`.
#[test]
fn a_carried_rows_debtor_lends_its_holder_no_seat() {
    let (mut c, row, [d, s, h, _]) = scene(600.0);
    assert!(c.st.draw_candidates(s).contains(&d), "D owes S, which sold to it");
    c.goto(c.st.contracts[&row].maturity_epoch + 1);
    assert!(c.st.contracts[&row].carried() && c.st.contracts[&row].creditor == h);
    assert!(!c.st.draw_candidates(h).contains(&d), "D never chose to owe H");
}

/// **The holder buying from its debtor nets the piece.** A carried row is
/// owed to H whole, as an IOU is owed to its seller, so H buying from D pays D
/// in kind before anything else moves. H's float is exactly the piece, so H
/// has nothing else to pay with: netted, the piece is settled and no row is
/// booked; not netted, H could only owe D a new IOU beside it.
///
/// Mutation that bites: in `sale::nettable_rows`, net only a row in default.
#[test]
fn the_holder_buying_from_its_debtor_nets_the_piece() {
    let (mut c, row, [d, _, h, _]) = scene(300.0);
    c.goto(c.st.contracts[&row].maturity_epoch + 1);
    let piece = c.st.contracts[&row].clone();
    assert!(piece.carried() && piece.creditor == h, "H carries D's row: {piece:?}");
    assert_eq!((piece.outstanding, pos(&c, h)), (State::to_minor(300.0), 0), "the whole of H's float");
    let (d_was, committed_was) = (pos(&c, d), committed(&c));
    let next = sell(&mut c, d, h, 300.0, LONG);
    assert_eq!(c.st.contracts[&row].status, ContractStatus::Settled, "netted in kind");
    assert!(!c.st.contracts.contains_key(&next), "and nothing booked");
    assert_eq!((pos(&c, d), pos(&c, h)), (d_was, 0), "no balance moved");
    assert_eq!(committed_was - committed(&c), piece.holds(), "the piece's hold is given back");
}

/// S's draw on the pool: seed member 1 stands behind S for `DRAW`, S buys that
/// much from X on the chain's term, and seed member 1 then owes past its
/// declaration, so its arc has no room left and the flow S draws on it is the
/// one route a buyer backed by seed member 1 alone can be covered on
/// (`medium.rs`'s `a_cover_the_receipt_takes_the_room_of_is_read_at_the_half_
/// the_room_carries`). Seed members 0 and 1; S 2, X 4, Y 5. Returns S's row.
fn a_draw_on_a_spent_arc(c: &mut Chain) -> ContractId {
    let (a, b, s, x, y) = (0u64, 1u64, 2u64, 4u64, 5u64);
    c.back(b, s, DRAW);
    for m in [x, y] {
        c.back(a, m, 500.0);
    }
    let row = sell(c, x, s, DRAW, TERM);
    c.back(a, s, 200.0);
    sell(c, y, b, 150.0, LONG);
    row
}

/// What S draws on seed member 1's spent arc.
const DRAW: f64 = 70.0;

/// **A purchase from a carried piece's debtor is covered at the release its
/// receipt makes.** H carries S's draw, owed to H whole and still drawing on
/// the pool, and T's only capacity is that draw rerouted. T buys 100 from S:
/// S's receipt pays H's piece, the hold follows it down, and what the draw
/// gives back is the route T's cover ran on. Read as if paying a holder freed
/// nothing, the cover was more than the reservation then found, after S had
/// been paid: refused, with the books already wrong.
///
/// Mutation that bites: in `sale::pooled_part`, count as given back only what
/// a row owes the community.
#[test]
fn a_purchase_from_a_carried_pieces_debtor_is_covered_at_the_release_its_receipt_makes() {
    let (b, s, t, h, p) = (1u64, 2u64, 3u64, 6u64, 7u64);
    let mut c = Chain::founded_with(&[SEED, 100.0], 6);
    c.st.params.lapse = true;
    c.back(0, p, 2000.0);
    sell(&mut c, h, p, 600.0, LONG);
    c.goto(100);
    c.back(b, t, DRAW);
    let row = a_draw_on_a_spent_arc(&mut c);
    assert_eq!(c.cap(t), DRAW, "T's capacity is S's draw rerouted");
    c.goto(c.st.contracts[&row].maturity_epoch + 1);
    let piece = c.st.contracts[&row].clone();
    assert!(piece.carried() && piece.creditor == h && piece.pooled > 0, "H carries S's draw on the pool: {piece:?}");
    let h_was = pos(&c, h);
    let booked = sell(&mut c, s, t, 100.0, TERM);
    let r = c.st.contracts[&booked].clone();
    assert!(r.covered_part() > 0, "T is covered for some of it: {r:?}");
    assert_eq!(r.pooled, r.covered_part(), "and the cover is reserved whole");
    let paid = piece.outstanding - c.st.contracts[&row].outstanding;
    assert_eq!(paid, r.covered_part(), "S was paid the cover, and it paid H's piece");
    assert_eq!(pos(&c, h) - h_was, paid, "which reached H");
}

/// **The holder buying more than its piece is covered at the release the
/// netting makes.** T carries S's draw, which is the one route T's own cover
/// runs on. Buying 100 from S, T nets the piece first, which gives the draw
/// back before anything is received, and so takes that route away: the rest
/// is S's IOU, covered by nothing. Read as if the netting freed nothing, the
/// cover found the route still standing, and the reservation found nothing
/// after S had been paid: refused, with the books already wrong.
///
/// Mutation that bites: in `sale::pooled_part`, give back nothing for what the
/// netting pays.
#[test]
fn the_holder_buying_more_than_its_piece_is_covered_at_the_release_the_netting_makes() {
    let (a, b, s, t, p) = (0u64, 1u64, 2u64, 3u64, 7u64);
    let mut c = Chain::founded_with(&[SEED, 100.0], 6);
    c.st.params.lapse = true;
    c.back(a, p, 2000.0);
    c.back(b, t, 100.0);
    sell(&mut c, t, p, DRAW, LONG);
    c.goto(100);
    assert_eq!(parked(&c, t), State::to_minor(DRAW), "T's float is parked");
    let row = a_draw_on_a_spent_arc(&mut c);
    c.goto(c.st.contracts[&row].maturity_epoch + 1);
    let piece = c.st.contracts[&row].clone();
    assert!(piece.carried() && piece.creditor == t && piece.pooled > 0, "T carries S's draw on the pool: {piece:?}");
    let booked = sell(&mut c, s, t, 100.0, TERM);
    assert_eq!(c.st.contracts[&row].status, ContractStatus::Settled, "the piece netted in kind");
    let r = &c.st.contracts[&booked];
    assert_eq!(r.original, State::to_minor(100.0 - DRAW), "and the rest booked");
    assert_eq!((r.covered_part(), r.uncovered), (0, r.original), "as S's IOU: {r:?}");
    assert_eq!(c.cap(t), 0.0, "the netting took T's one route away");
}

/// **A piece whose guarantee a re-denomination rounds to nothing is its
/// holder's IOU, and is not handed back.** D's 300 is held half on each seed
/// member; H1's parked 149.99 carries the first piece, H2's parked 0.02 the
/// second, one minor unit on each seed member's route, and the 149.99 nobody
/// reached defaults that day. The seed then votes the unit down by two thirds:
/// H1's piece is floored with its hold to 99.99 and stays carried, while each
/// of H2's one-unit routes floors to nothing, so its piece holds nothing and
/// moves into the uncovered tier as any obligation under one minor unit does
/// (`State::rescale`), owed to H2 alone. Unpaid at the term's end, H1's piece
/// goes back to the community and H1 is credited; H2's defaults as an IOU,
/// H2 credited nothing and no seed member standing behind it. The audit holds
/// through every step.
///
/// Mutation that bites: pass over `drop_cover` for a carried row in
/// `State::rescale`; the piece stays covered, written down to its empty hold,
/// and H2's claim is erased.
#[test]
fn a_piece_whose_guarantee_a_re_denomination_rounds_away_is_its_holders_iou() {
    let mut c = Chain::founded(2, 8);
    c.st.params.lapse = true;
    let (d, s, h1, h2, p) = (2u64, 3u64, 4u64, 5u64, 6u64);
    c.back(0, p, 2000.0);
    sell(&mut c, h1, p, 149.99, LONG);
    sell(&mut c, h2, p, 0.02, LONG);
    c.goto(100);
    c.back(0, d, 150.0);
    c.back(1, d, 150.0);
    let row = sell(&mut c, s, d, 300.0, TERM);
    c.goto(c.st.contracts[&row].maturity_epoch + 1);
    let piece = |c: &Chain, h: MemberId| {
        c.st.contracts
            .values()
            .find(|x| x.debtor == d && x.creditor == h)
            .cloned()
            .expect("a piece")
    };
    let (p1, p2) = (piece(&c, h1), piece(&c, h2));
    assert!(p1.carried() && p2.carried(), "two pieces: {p1:?} {p2:?}");
    assert_eq!((p1.outstanding, p2.outstanding), (14_999, 2));
    assert_eq!(p2.sources, vec![(0, 1), (1, 1)], "one minor unit on each seed member's route");
    let pid = c.st.next_proposal;
    c.ok(Tx::Propose { author: 0, kind: ProposalKind::Redenominate { num: 2, den: 3 } }, &[key(0)]);
    for founder in 0..2u64 {
        if c.st.proposals.get(&pid).is_none_or(|p| p.enacted) {
            break;
        }
        c.ok(Tx::Assent { member: founder, proposal: pid }, &[key(founder as usize)]);
    }
    assert!(c.st.params.last_redenom_epoch.is_some(), "the fixture must actually re-denominate");
    let (p1, p2) = (piece(&c, h1), piece(&c, h2));
    assert!(p1.carried(), "H1's piece keeps its hold: {p1:?}");
    assert_eq!((p1.outstanding, p1.holds()), (9_999, 9_999));
    assert!(!p2.carried() && !p2.covered, "H2's piece holds nothing: {p2:?}");
    assert_eq!((p2.outstanding, p2.uncovered, p2.creditor_part()), (1, 1, 1), "owed to H2 alone");
    assert_eq!((p2.owed, p2.status, p2.guarantor), (Owed::Creditor, ContractStatus::Active, None));
    let (legs0, legs1) = (legs(&c, 0), legs(&c, 1));
    c.goto(p1.maturity_epoch.max(p2.maturity_epoch) + 1);
    let (q1, q2) = (c.st.contracts[&p1.id].clone(), c.st.contracts[&p2.id].clone());
    assert_eq!((q1.creditor, q1.status), (0, ContractStatus::Expired), "H1's piece back to the community: {q1:?}");
    assert_eq!(pos(&c, h1), 9_999, "H1 credited what it was owed");
    assert_eq!(legs(&c, 0) - legs0, 9_999, "its seed member's share, as at the date");
    assert_eq!((q2.creditor, q2.status, q2.covered), (h2, ContractStatus::Expired, false), "an IOU in default: {q2:?}");
    assert_eq!(pos(&c, h2), 0, "H2 credited nothing");
    assert_eq!(legs(&c, 1), legs1, "and no seed member stands behind it");
}
