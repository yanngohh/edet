//! The purchase proper, and the machinery around it: the cover and its
//! release, the guarantee an invitation carries, the lapse of a debt and the
//! levy that takes its legs.

use std::collections::VecDeque;

use edet_kernel::constants as k;

use crate::apply::{
    debt_after, horizon, member, member_mut, open_obligation, rehold_public, require_buyer_signed, require_signed,
    resolve, seat_pair, Resolved,
};
use crate::errors::*;
use crate::state::State;
use crate::types::*;

use super::count;
use super::netting::{net_mutual, nettable_rows};
use super::receipts::{
    close_if_paid, cut, drain, obligations, pooled_part, receive, spend_newest, spend_oldest, total, write_stakes,
    Earned, Trail,
};
use super::{in_kind_part, pay_unstaked, split};

/// How much of `r` the buyer's capacity covers once the seller's own draw on
/// the pool — the part of it this sale will pay down — is released first:
/// the most of `r` the room carries, `min(r, room)`, **and a cover the room
/// will carry when it is booked**.
///
/// **Release first**, and undone: `dispatch` has no rollback, so the figure
/// the booking will take is found before anything moves. A customer whose
/// backing runs through the shop it pays would otherwise find the shop's own
/// debt holding the very arcs its cover needs; released first, the shop's
/// payment frees them. The part released depends on what the buyer is covered
/// for, so the answer is a fixed point, found shrinking: a release too large
/// for the cover it bought is narrowed to what that cover pays down.
///
/// **A sound cover.** The seller is paid the cover in new negative debt, and
/// the buyer owes the community exactly what the reservation takes, so the
/// figure returned is one the booking reserves whole: `c` is sound when, the
/// seller's receipt of `c` paid (`pooled_part`, the netting included), the
/// room still carries `c`. Paying a pooled draw down is not always room: a
/// draw that sits on a seed arc whose room its member's own debts have spent
/// is flow the buyer's cover reroutes (a reverse arc hands it back), and
/// paying it down takes that route away. So the fixed point is taken only
/// where the release the cover buys IS the release it was read at, and a
/// search that ends elsewhere is read once more at the release the cover
/// does buy; if the room fell, a sound cover is bisected for. Every figure
/// the bisection keeps is one it read sound, so what it returns is sound,
/// but not always the largest: the room can rise and then fall as the release
/// grows (a first stretch frees arcs the seller's own draws hold, a later one
/// pays down a draw the cover reroutes), so the rounds can settle at no cover
/// where a middle release carries some, and soundness need not hold all the
/// way below the largest. A rare reading returns less, and the seller holds
/// the rest as an IOU.
///
/// **A bounded search.** What the seller directs to its beneficiaries is not
/// released, so each round narrows by the share, and a small share narrows
/// slowly: rounds to the fixed point grow as one over the share, a count the
/// seller chooses. So after `RELEASE_ROUNDS` rounds the search halves instead,
/// at most `RELEASE_HALVINGS` times, for the largest release that the cover it
/// buys still pays for. Those releases are a prefix of `[0, x]`: releasing a
/// unit frees at most a unit of cover, and a unit of cover pays down at most a
/// unit, so what a release buys less what it costs never rises. Nothing
/// released pays for itself, so the search always lands on a cover the booking
/// will find.
///
/// **One build, many readings.** The readings differ only in the release, on
/// the arcs its walk names, so the buyer's network is built once
/// (`State::cover_network`) and each reading applies its release to it and
/// undoes it (`flow::Built`), answering what a fresh build answers arc for
/// arc: a seller listing nothing costs one build and one search, a listed
/// share one build and at most thirty-eight searches.
pub(crate) fn covered_after_release(
    state: &mut State,
    seller: Option<MemberId>,
    buyer: MemberId,
    paid: u64,
    netted: &[(ContractId, u64)],
    r: u64,
) -> u64 {
    covered_after_release_holding(state, seller, buyer, paid, netted, r, 0)
}

/// **`covered_after_release` with `held` of the room kept back**: the most of
/// `r` the room carries above `held`, `min(r, (room − held)⁺)`, and a cover
/// the room will carry, `held` beside it, when it is booked. `held` is what
/// the buyer's earlier offline promises, not yet ordered, may still claim
/// (`count::Claim`): an offline purchase draws none of it. Nothing is reserved for
/// it: it is a cap on this purchase, read off the room, and each reading
/// below is the room less `held`. Releasing a unit frees at most a unit of
/// room above `held` as it does of the room, so every step of the search
/// keeps its argument.
pub(crate) fn covered_after_release_holding(
    state: &mut State,
    seller: Option<MemberId>,
    buyer: MemberId,
    paid: u64,
    netted: &[(ContractId, u64)],
    r: u64,
    held: u64,
) -> u64 {
    if r == 0 {
        return 0;
    }
    let Some(mut built) = state.cover_reader(buyer, r.saturating_add(held)) else { return 0 };
    let seller_releases = |state: &State, room: u64| -> u64 {
        match seller {
            Some(s) => {
                let keep = split(state, s, buyer, paid + room.min(r)).0;
                pooled_part(state, s, keep, netted)
            }
            None => 0,
        }
    };
    let from = seller.unwrap_or(buyer);
    let mut x = seller_releases(state, r);
    for _ in 0..RELEASE_ROUNDS {
        let s = cover_above(state, &mut built, from, x, r, held);
        let p = seller_releases(state, s);
        if p == x {
            return s.min(r);
        }
        x = p;
    }
    let (mut lo, mut hi) = (0u64, x);
    for _ in 0..RELEASE_HALVINGS {
        if lo >= hi {
            break;
        }
        let mid = lo + (hi - lo).div_ceil(2);
        let s = cover_above(state, &mut built, from, mid, r, held);
        if seller_releases(state, s) >= mid {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    let s = cover_above(state, &mut built, from, lo, r, held).min(r);
    // The receipt of `s` releases `p`, not `lo`: sound if the room that is
    // left carries `s` all the same.
    let p = seller_releases(state, s);
    if p == lo || cover_above(state, &mut built, from, p, r, held) >= s {
        return s;
    }
    let (mut lo, mut hi) = (0u64, s.saturating_sub(1));
    for _ in 0..RELEASE_HALVINGS {
        if lo >= hi {
            break;
        }
        let mid = lo + (hi - lo).div_ceil(2);
        if cover_above(state, &mut built, from, seller_releases(state, mid), r, held) >= mid {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    lo
}

/// One reading of the cover above `held` the buyer `built` was built for
/// finds once `from` has released `x`: the room up to `r` past `held`, less
/// `held`.
fn cover_above(
    state: &mut State,
    built: &mut crate::state::CoverReader,
    from: MemberId,
    x: u64,
    r: u64,
    held: u64,
) -> u64 {
    cover_for(state, built, from, x, r.saturating_add(held)).saturating_sub(held)
}

/// One reading of the cover the buyer `built` was built for finds once `from`
/// has released `x`.
fn cover_for(state: &mut State, built: &mut crate::state::CoverReader, from: MemberId, x: u64, r: u64) -> u64 {
    #[cfg(test)]
    SEARCHES.with(|c| c.borrow_mut().covers += 1);
    state.residual_after_pool_release(built, from, x, r)
}

/// Rounds `covered_after_release` takes toward the fixed point before it
/// halves: a purchase whose seller directs nothing settles in one.
pub(super) const RELEASE_ROUNDS: usize = 4;

/// Halvings `covered_after_release` takes past its rounds: the release it
/// finds is within a 65,536th of the largest that pays for itself.
const RELEASE_HALVINGS: usize = 16;

/// What the searches in this module did, counted where a test can read it:
/// the one measure of a loop whose trip count the amounts could choose.
#[cfg(test)]
#[derive(Default, Clone, Copy, Debug)]
pub(crate) struct Searches {
    pub covers: u64,
    pub receipts: u64,
    /// Networks `State::cover_network` built.
    pub builds: u64,
    /// Capacity queries `State::residual_minor` answered.
    pub queries: u64,
    /// Of those, the ones asked with no limit (`u64::MAX`): each proves a cut
    /// short by a full maximum flow, and opens the pool's reverse arcs whatever
    /// the forward residual carried.
    pub unbounded: u64,
}

#[cfg(test)]
thread_local! {
    pub(crate) static SEARCHES: std::cell::RefCell<Searches> = std::cell::RefCell::new(Searches::default());
}

/// What an invitation stakes: the purchase, as far as the inviter may confer,
/// and the figure it was capped by.
#[derive(Clone, Copy)]
struct Vouch {
    stake: u64,
    conferrable: u64,
}

/// **The guarantee an invitation carries.** A key with no account buying from
/// a member is seated by that trade, and the member that seats it stands
/// behind the purchase: what it may confer (its declared seed or its own
/// capacity, read up to the amount by `State::conferrable_minor_up_to`) is
/// staked on the newcomer, up to the amount, and the row is covered as far as
/// that stake carries flow. Nothing is lent that the inviter could not have
/// staked by hand, by selling to the newcomer and being repaid in kind, so the
/// bound is the one every stake holds: a member minting invitees draws its own
/// capacity once, and a seed member its seed, and what an invitee leaves
/// unpaid is the inviter's loss (`loss::substitute`), paid from its own
/// negative debt first. Only the first purchase: a seated member's next one
/// is covered by its own standing, which the inviter's stake and whoever pays
/// it after give it. The same guarantee stands behind the first purchase of a
/// row seated as a seller, on the standing of the member that bought from it
/// (`stood_behind`). `None` where the inviter may confer nothing worth a row.
fn guarantee(state: &State, inviter: MemberId, amount: u64) -> Option<Vouch> {
    let limit = state.params.stake_read_limit(amount);
    let figure = state.conferrable_minor_up_to(inviter, limit);
    // φ of the inviter's conferrable, as every stake write reads it
    // (`Params::stake_cap`): the guarantee is a stake like any other.
    let stake = state.params.stake_cap(amount, limit, figure);
    (stake > state.params.dust_minor()).then_some(Vouch { stake, conferrable: stake })
}

/// **The guarantee a row seated as a seller carries into its first
/// purchase** (`Seat.stood`): the member that bought from it stands behind
/// that purchase, from anybody, as an inviter stands behind the one it sells
/// (`guarantee`), up to what it paid for the seating and inside the term the
/// seating opened. Only where the member is still Active: an exit keeps its
/// stakes, and an exited or suspended row may not answer for anybody's loss.
/// The caller asks it only of a buyer with no cover of its own, so the stake
/// takes the place of nothing the row already carries and the whole cover is
/// the member's to answer for. Returns the member and the stake.
fn stood_behind(state: &State, buyer: MemberId, r: u64) -> Option<(MemberId, Vouch)> {
    let stood = state.members.get(&buyer)?.seat.as_ref()?.stood?;
    if state.epoch > stood.until {
        return None;
    }
    if !state.members.get(&stood.by).is_some_and(|m| m.status == MemberStatus::Active) {
        return None;
    }
    guarantee(state, stood.by, r.min(stood.up_to)).map(|v| (stood.by, v))
}

/// **A row's first purchase spends the window its seating opened**
/// (`Seat.stood`), guaranteed or not, as soon as it books a debt: what the
/// row owes from then on is its own standing's. Run by every purchase that
/// books, a corridor send's included, and by an award, which the loser pays
/// as a purchase. A purchase paid whole from negative debt, and a repayment
/// in kind, book nothing and spend nothing.
pub(crate) fn spend_stood(state: &mut State, row: MemberId) {
    let stands = state
        .members
        .get(&row)
        .and_then(|m| m.seat.as_ref())
        .is_some_and(|s| s.stood.is_some());
    if stands {
        if let Some(seat) = state.members.get_mut(&row).and_then(|m| m.seat.as_mut()) {
            seat.stood = None;
        }
    }
}

/// **Which purchase this is**: the ordinary one both parties sign, or one of
/// the three a corridor row (`Member.corridor`) is a party to. A corridor row
/// holds no key, so what it would sign is the chain's own act and the
/// purchase differs from the ordinary one in exactly the places below and in
/// no others.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    /// Both parties named, both sign.
    Ordinary,
    /// A corridor send: the sender buys from the corridor row. The sender
    /// signs and the row signs nothing; **funded only**: what the netting, the
    /// balance and the cover leave is refused (`ET-COR-002`), never an IOU
    /// the row holds. Stakes as any purchase does.
    Send,
    /// The partner's send mirrored: the corridor row buys from the
    /// beneficiary. The seller signs (and consents to an IOU the rule leaves)
    /// and the row signs nothing; **stakes nobody**, since the payer signed
    /// nothing.
    Mirror,
    /// A refused send refunded: the corridor row buys back from the sender,
    /// who signs nothing, and a suspended sender is paid as any seller is.
    /// **Stakes nobody**, and is no sale of the sender's.
    Refund,
    /// A hub's forward: the inbound corridor row buys from the outbound one
    /// (`corridor::forward`). Nobody signs; **funded only** as a send is
    /// (`ET-COR-002`); **stakes nobody**, since the payer signed nothing;
    /// no sale of the outbound row's.
    Forward,
}

/// A purchase as `purchase` takes it: the amount already on the minor grid,
/// or `None` for one that cannot be booked (the refusal is raised where an
/// ordinary purchase raises it, after the parties are checked).
pub(crate) struct Spec {
    pub seller: Party,
    pub buyer: Party,
    pub amount: Option<u64>,
    pub maturity_epochs: u64,
    pub arb: Option<ArbTermsWire>,
    /// Whether the purchase only pays debts down (`pays_down`): the one that
    /// may be dust-sized, and that writes no record of its own.
    pub pays_a_debt: bool,
    pub mode: Mode,
    /// What an ordinary purchase made with no node answering carries
    /// (`OfflineTerms`, `count`), and the end of its window, which they
    /// bound; `None` for every other purchase, which draws cover first come.
    pub offline: Option<OfflineTerms>,
    pub not_after: u64,
}

/// **What a purchase of `amount` leaves to book**, read off the state and
/// writing nothing: the rows the seller's own IOUs to the buyer net, how much
/// of the price they take, what the buyer's negative debt pays, and the
/// remainder `r` that is covered or left an IOU. `purchase` and the bond gate
/// (`mirror_term`) ask the one function.
pub(crate) struct Remainder {
    pub candidates: Vec<ContractId>,
    /// What the netting takes of each candidate it reaches, in its order.
    pub netted: Vec<(ContractId, u64)>,
    pub nettable: u64,
    pub paid: u64,
    pub r: u64,
}

pub(crate) fn remainder(state: &State, seller: Option<MemberId>, buyer: Option<MemberId>, amount: u64) -> Remainder {
    let candidates: Vec<ContractId> = match (seller, buyer) {
        (Some(s), Some(b)) => nettable_rows(state, s, b),
        _ => Vec::new(),
    };
    let mut nettable: u64 = 0;
    let mut netted = Vec::new();
    for cid in &candidates {
        let left = amount.saturating_sub(nettable);
        if left == 0 {
            break;
        }
        let take = in_kind_part(state, &state.contracts[cid]).min(left);
        nettable += take;
        netted.push((*cid, take));
    }
    let m = amount - nettable.min(amount);
    let paid = buyer.map_or(0, |b| state.members.get(&b).map_or(0, |bm| bm.pos)).min(m);
    Remainder { candidates, netted, nettable, paid, r: m - paid }
}

/// **A term matters only where the sale books a debt**: a remainder above dust
/// is booked, under a term inside the bounds, on a buyer whose debt the row
/// can carry. Every refusal of a purchase that depends on the term and the
/// remainder alone.
pub(crate) fn term_refusal(state: &State, buyer: Option<MemberId>, maturity_epochs: u64, r: u64) -> Res<()> {
    if r <= state.params.dust_minor() {
        return Ok(());
    }
    if maturity_epochs == 0 {
        return Err(Error(ET_CTR_NO_TERM_BOOKS));
    }
    if maturity_epochs < state.params.min_maturity_epochs {
        return Err(Error(ET_CTR_MATURITY_TOO_SHORT));
    }
    if maturity_epochs > k::MAX_HORIZON_EPOCHS {
        return Err(Error(ET_CTR_MATURITY_TOO_LONG));
    }
    // The row owes what the netting and the balance leave of the price, its
    // cover and the IOU.
    if let Some(b) = buyer {
        debt_after(state, b, r)?;
    }
    Ok(())
}

/// **Whether a mirror of `amount` to `seller` by the corridor row `row` is
/// refused for its term**, which is the bond gate's question as much as the
/// purchase's: the row's balance and the seller's IOUs to it decide whether
/// the remainder books, and only a booked remainder has a term to refuse.
/// Answers the remainder, which the gate also asks whether it books.
pub(crate) fn mirror_term(
    state: &State,
    seller: Option<MemberId>,
    row: MemberId,
    amount: u64,
    maturity_epochs: u64,
) -> Res<u64> {
    let Remainder { r, .. } = remainder(state, seller, Some(row), amount);
    term_refusal(state, Some(row), maturity_epochs, r)?;
    Ok(r)
}

/// **The purchase, on the minor grid.** Every refusal comes before the first
/// write (`dispatch` has no rollback), and a row appears only beside a write
/// that succeeded.
pub(crate) fn purchase(
    state: &mut State,
    spec: Spec,
    signers: &[Key],
    sponsor: Option<crate::apply::Sponsor>,
) -> Res<Option<ContractId>> {
    let Spec { seller, buyer, amount, maturity_epochs, arb, pays_a_debt, mode, offline, not_after } = spec;
    let seller = resolve(state, &seller, signers)?;
    let buyer = resolve(state, &buyer, signers)?;
    if seller == buyer {
        return Err(Error(ET_CTR_SELF_DEAL));
    }
    // **Only an ordinary purchase is made with no node answering**: a send,
    // a refund, a forward and a mirror carry no offline terms. Its terms are
    // screened first, reading no member's row (`count::screen`): a seller's
    // wallet can tell before it hands anything over.
    let offline = if mode == Mode::Ordinary { offline } else { None };
    count::screen(state, offline, arb.is_some(), amount, maturity_epochs, not_after)?;
    // A Suspended seller may be paid, which pays down what it owes; it may
    // not extend credit of its own, which is checked below once the IOU part
    // is known. An Exited seller is refused outright.
    let seller_status = match seller {
        Resolved::Existing(id) => {
            // A corridor row signs nothing, and a refunded sender is paid
            // without having signed the settlement.
            if !matches!(mode, Mode::Send | Mode::Refund | Mode::Forward) {
                require_signed(state, id, signers)?;
            }
            member(state, id)?.status
        }
        Resolved::Fresh(_) => MemberStatus::Active,
    };
    if !matches!(seller_status, MemberStatus::Active | MemberStatus::Suspended) {
        return Err(Error(ET_MEM_NOT_ACTIVE));
    }
    // **A buyer the community's vote suspended after the pass its offline
    // purchase was signed under is booked, not refused**
    // (`count::suspended_after_pass`): an IOU with no cover, since a
    // suspended member's capacity carries nothing (`State::cover_reader`), so
    // the seller keeps its claim. Asked once the buyer has signed, with any
    // key that pass named (`require_buyer_signed`). A `Fresh` buyer signed to
    // get through `resolve` and is `Active` by construction.
    let mut suspended_buyer = false;
    if matches!(mode, Mode::Ordinary | Mode::Send) {
        if let Resolved::Existing(id) = buyer {
            require_buyer_signed(state, id, signers, offline)?;
            suspended_buyer = count::suspended_after_pass(state, id, offline);
            if !suspended_buyer {
                crate::apply::require_active(state, id)?;
            }
        }
    } else if let Resolved::Existing(id) = buyer {
        crate::apply::require_active(state, id)?;
    }
    let arb = crate::apply::check_arb(state, arb, buyer, seller)?;
    let Some(amount) = amount else {
        return Err(Error(ET_CTR_BAD_AMOUNT));
    };
    // A first purchase is never made offline: the seller could read no pass
    // for a row that is not there, nor the buyer for itself.
    if offline.is_some() && (matches!(seller, Resolved::Fresh(_)) || matches!(buyer, Resolved::Fresh(_))) {
        return Err(Error(ET_CNT_OFFLINE));
    }
    // Everything below is minor units, so the sale closes exactly:
    // `netted + paid + covered + uncovered == amount`.

    // Dry, because `dispatch` has no rollback: every figure the writes below
    // take is known before the first of them.
    let existing = |p: Resolved| match p {
        Resolved::Existing(id) => Some(id),
        Resolved::Fresh(_) => None,
    };
    // **What the buyer's count lets an offline purchase draw** (`count`):
    // inside its cover window, the part of its stretch nothing recorded
    // claims, above what its earlier offline promises, not yet ordered, may
    // still need; past the window, or from below the settled floor, nothing,
    // and the purchase is booked as an IOU. Read once the buyer has signed. A
    // purchase made with a node answering draws cover first come, as far as
    // the room carries.
    let claim = match offline {
        Some(o) => count::claim_of(state, existing(buyer), o)?,
        None => None,
    };
    let (free, held) = match (offline, claim) {
        (None, _) => (u64::MAX, 0),
        (Some(_), Some(c)) => (c.free, c.held),
        (Some(_), None) => (0, 0),
    };
    let Remainder { candidates: net_candidates, netted, nettable, paid, r } =
        remainder(state, existing(seller), existing(buyer), amount);
    // **A remainder at or below dust books nothing**, so it is covered by
    // nothing either: a cover found for it would pay the seller new negative debt and
    // hold a reservation no row owns. It is the seller's to forgo, as any
    // IOU part too small to book is.
    let books = r > state.params.dust_minor();
    let inside_horizon = maturity_epochs <= state.params.cover_horizon_epochs();
    let can_cover = books && inside_horizon && maturity_epochs > 0 && free > 0;
    let covered = match existing(buyer) {
        Some(b) if can_cover => {
            covered_after_release_holding(state, existing(seller), b, paid, &netted, r.min(free), held)
        }
        _ => 0,
    };
    // **A newcomer's first purchase is covered by the member that invites it**
    // (`guarantee`): read here, staked once the buyer has a row to stake, as
    // far as the purchase.
    let vouch = match (existing(seller), existing(buyer)) {
        (Some(s), None) if can_cover && seller_status == MemberStatus::Active => guarantee(state, s, r.min(free)),
        _ => None,
    };
    // **A row seated as a seller has its first purchase stood behind by the
    // member that bought from it** (`stood_behind`), from anybody, where the
    // row has no cover of its own: read here, staked once the seller has a
    // row to be paid in. Never behind a suspended buyer's.
    let stood = match existing(buyer) {
        Some(b) if mode == Mode::Ordinary && can_cover && covered == 0 && !suspended_buyer => {
            stood_behind(state, b, r.min(free))
        }
        _ => None,
    };
    let seller_was = existing(seller);
    // A sale that seats its seller opens that window on the new row: the
    // buyer that signed it, never the seat's sponsor, who for a drawn seat
    // or a co-signer's signed nothing of this.
    let seats_its_seller =
        mode == Mode::Ordinary && matches!(seller, Resolved::Fresh(_)) && matches!(buyer, Resolved::Existing(_));
    let uncovered = r - covered;
    // A refund's IOU is the corridor row's own, not the sender's origination.
    if seller_status == MemberStatus::Suspended && uncovered > state.params.dust_minor() && mode != Mode::Refund {
        return Err(Error(ET_MEM_SUSPENDED_NO_ORIGINATION));
    }
    term_refusal(state, existing(buyer), maturity_epochs, r)?;
    // **A corridor send is funded or it is refused**, whatever the remainder
    // is: the partner is asked to pay the whole amount, and the claim it
    // acquires must rest on cover and not on the row holding the sender's
    // promise.
    if matches!(mode, Mode::Send | Mode::Forward) && uncovered > 0 {
        return Err(Error(ET_COR_UNFUNDED));
    }

    // Past every refusal: rows may appear.
    let (seller, buyer) = seat_pair(state, seller, buyer, sponsor)?;
    if seats_its_seller {
        let until = state.epoch.saturating_add(state.params.min_maturity_epochs);
        if let Some(seat) = state.members.get_mut(&seller).and_then(|m| m.seat.as_mut()) {
            seat.stood = Some(Stood { by: buyer, until, up_to: amount });
        }
    }
    // The buyer's window, spent by this purchase if it books: guaranteed
    // below or not, what the row owes from here on is its own standing's.
    if books {
        spend_stood(state, buyer);
    }
    // The invitation's stake and the hold on it, before the seller is paid: a
    // buyer seated by this trade holds no negative debt and nets nothing, so
    // the seller's payment frees nothing a release-first reading would find.
    // The cover is the most of the purchase the room the stake gives carries.
    let mut taken: Option<Taken> = None;
    let covered = match (vouch, stood) {
        (Some(Vouch { stake, conferrable }), _) => {
            state.record_stake(seller, buyer, stake, conferrable);
            let c = covered_after_release(state, None, buyer, 0, &[], r.min(free)).min(stake);
            if c > 0 {
                taken = state.reserve_capacity_up_to_minor(buyer, c);
            }
            c
        }
        // The seller door's stake, from the member standing behind the row:
        // the row holds what it was paid and nets as any buyer does, so the
        // cover is the ordinary release-first reading on the room the stake
        // gives, reserved, as any purchase's, once the seller is paid.
        (None, Some((by, Vouch { stake, conferrable }))) => {
            state.record_stake(by, buyer, stake, conferrable);
            covered_after_release_holding(state, seller_was, buyer, paid, &netted, r.min(free), held).min(stake)
        }
        (None, None) => covered,
    };
    let uncovered = r - covered;
    let mut earned = Earned::new();
    // The netting stakes its creditor on the debtor it was paid by; where the
    // creditor is a corridor row it signed nothing, so what it would stake is
    // collected and dropped.
    let netted_total = if matches!(mode, Mode::Mirror | Mode::Refund | Mode::Forward) {
        net_mutual(state, amount, &net_candidates, Some(&mut Earned::new()), false)?
    } else {
        net_mutual(state, amount, &net_candidates, Some(&mut earned), false)?
    };
    debug_assert_eq!(netted_total, nettable.min(amount), "the netting took what the dry pass found");
    let mut incoming = spend_newest(state, buyer, paid)?;
    if covered > 0 {
        // Stamped with the window a vote has set by now, and never read again
        // for this part: what is already held keeps the window it was made
        // under. After a vote shortens it, the new part may be gone before
        // older ones, so the parts are put back in order. The buyer's new
        // debt to the community is exactly the seller's receipt.
        incoming.push((state.epoch.saturating_add(state.params.fade_epochs()), covered));
        incoming.sort_by_key(|&(gone, _)| gone);
    }
    let (keep, shares) = split(state, seller, buyer, paid + covered);
    let mut queue = VecDeque::new();
    let mut given = Vec::new();
    for (b, a) in shares {
        given.push((b, cut(&mut incoming, a)));
    }
    debug_assert_eq!(total(&incoming), keep);
    // Whoever pays stakes, and only a payer who signed: a corridor row pays
    // a mirror and a refund and signs neither, and the sender a refund pays
    // signed nothing, so its listing's shares stake nobody either.
    let payer = if matches!(mode, Mode::Mirror | Mode::Refund | Mode::Forward) { None } else { Some(buyer) };
    let supporter = if matches!(mode, Mode::Refund | Mode::Forward) { None } else { Some(seller) };
    receive(state, seller, incoming, payer, Trail::default(), None, &mut queue, &mut earned)?;
    // **The reservation, as soon as the seller's receipt has freed the room
    // the reading counted, and before any share is paid.** The reading
    // released what the SELLER's receipt retires, the netting before it
    // included (`pooled_part`), and found the room that leaves. The shares the
    // seller lists pay down their beneficiaries' draws on the pool, and a draw
    // that sits on a seed arc whose room its member's own debts have spent
    // (`State::seed_available` is net of them, what is committed is not) is
    // flow the buyer's cover reroutes: paid down, the reverse arc it handed
    // the buyer is gone, and the reservation finds the share less than the
    // reading, the buyer's cover cut by exactly what the beneficiary was
    // paid. The seller was paid the whole cover in new negative debt, so the
    // buyer would owe the community the difference with no reservation behind
    // it. Taken here the reservation meets the state the reading was a reading
    // of, so it takes the cover whole; what a share frees comes after.
    let maturity_epoch = horizon(state.epoch, maturity_epochs);
    if taken.is_none() && covered > 0 {
        taken = state.reserve_capacity_up_to_minor(buyer, covered);
    }
    let got = taken.as_ref().map_or(0, Taken::amount).min(covered);
    // Never reached by a reading that held: a seller paid the cover owes the
    // buyer's reservation the same cover, and one that found less than was
    // paid is a book already wrong, refused, for the audit to halt on.
    if got < covered {
        return Err(Error(ET_CTR_BAD_AMOUNT));
    }
    for (b, parts) in given {
        receive(state, b, parts, supporter, Trail::default(), None, &mut queue, &mut earned)?;
    }
    let arb = arb.map(|(t, cap)| t.into_stored(cap, buyer, seller, amount));
    let owed = got + uncovered;
    let mut row: Option<ContractId> = None;
    if books && owed > 0 {
        let id = open_obligation(state, buyer, seller, owed, maturity_epoch, arb, taken, state.epoch, Owed::Purchase)?;
        // Named on the row, so that a default on it lands on the inviter, or
        // on the member standing behind a row it bought from
        // (`loss::substitute`), and the row says who stood behind it.
        let guarantor = match (vouch, stood) {
            (Some(_), _) => Some(seller),
            (None, Some((by, _))) => Some(by),
            (None, None) => None,
        };
        if let Some(g) = guarantor.filter(|_| got > 0) {
            state.contracts.guarantee(&id, g).ok_or(Error(ET_CTR_UNKNOWN))?;
        }
        row = Some(id);
    } else if (paid > 0 && !pays_a_debt) || arb.is_some() || matches!(mode, Mode::Send | Mode::Forward) {
        // **Paid from the buyer's balance, and still on the record.** Nothing
        // is owed, so the row is closed as it is written: the history of a
        // purchase does not depend on how it was paid, and the panel both
        // parties agreed needs a row for its window — the buyer's remedy for
        // non-delivery is exactly this case. **A free payment down writes no
        // row of its own**, as a repayment in kind writes none: every unit it
        // carries is on the rows it paid. Its record was a durable row priced
        // by nothing: the installment floor bounds a payment down per ROW it
        // pays, never per member, so one bonded purchase of 1.00 bought a
        // hundred free records, each kept a year and hashed into every root.
        // What it records is what the balance paid; a panel on a purchase
        // that only netted records the purchase's whole amount, as its terms do.
        // **A corridor send always leaves a row**, as a purchase with a
        // panel does: the row is the record of the crossing
        // (`Contract.send`), so one paid wholly by netting records its whole
        // amount, as a panel's does.
        let recorded = if paid > 0 { paid } else { amount };
        row = Some(crate::apply::record_paid(state, buyer, seller, recorded, arb)?);
    }
    drain(state, queue, &mut earned)?;
    write_stakes(state, earned)?;
    // **What the buyer paid the seller for what it sold**, on the seller's
    // tally (`Member.sold`), which no rule reads: what the buyer's negative
    // debt paid, and what the row booked, its cover and its IOU, the
    // invitation's guarantee and a payment down alike. Not what netted the
    // seller's own IOUs, which is the seller paying in kind, and not a
    // remainder at dust that books nothing, which the seller forgoes.
    if !matches!(mode, Mode::Refund | Mode::Forward) {
        state.count_sale(seller, paid.saturating_add(if books { r } else { 0 }));
    }
    // **The stretch, recorded**, whatever the purchase drew: the part of it
    // no recorded stretch claims, so a later offline purchase of the buyer
    // over it draws none of it.
    if let Some(c) = claim {
        count::record(state, buyer, &c)?;
    }
    Ok(row)
}

/// **A repayment: the sale that only nets** (`repays` says which sale is one).
/// The seller pays its creditor in kind, earliest due first; an expired row is
/// cured by it. Both sign: every discharge is authorised by the party who
/// loses if it is wrong, and that is the creditor, whose own signature is
/// what stakes the seller. **A creditor's guardians do not sign it**: they
/// rotate a lost key first, the creditor's veto window standing, and the new
/// key signs. A debtor is never left unable to pay a creditor who cannot
/// sign: every receipt pays its receiver's debts, the IOU to that creditor
/// among them, so the debtor pays it down by selling to anybody.
///
/// **A repayment records nothing of the count**: it draws no cover, so it
/// claims none. One made with no node answering meets the same screen as an
/// offline purchase (`count::screen`), its window and its term, and is signed
/// by its buyer with any key the pass named.
pub(super) fn repay(
    state: &mut State,
    seller: MemberId,
    buyer: MemberId,
    amount: f64,
    spec: &Spec,
    signers: &[Key],
) -> Res<()> {
    require_signed(state, seller, signers)?;
    require_buyer_signed(state, buyer, signers, spec.offline)?;
    if !matches!(member(state, seller)?.status, MemberStatus::Active | MemberStatus::Suspended) {
        return Err(Error(ET_MEM_NOT_ACTIVE));
    }
    let amount = State::to_minor(amount);
    count::screen(state, spec.offline, false, Some(amount), spec.maturity_epochs, spec.not_after)?;
    let candidates = nettable_rows(state, seller, buyer);
    let netted = net_mutual(state, amount, &candidates, None, true)?;
    debug_assert_eq!(netted, amount, "`repays` admitted exactly what nets");
    Ok(())
}

/// Pay what a listing runs down from `holder`, `amount`, into its
/// beneficiaries' debts to the community, by share: each beneficiary's weight
/// is its share over the sum of the shares, floored onto the grid by one IEEE
/// operation every replica performs alike, and what a beneficiary does not owe
/// the community is not paid to it. Returns what was paid; the rest stays with
/// the holder.
///
/// **The holder is the payer**: its own negative debt pays debts it chose, as
/// a live share does, so it stakes the beneficiary it pays down; relief that
/// staked nobody would take the place of shares that stake. The levy for a
/// default's legs stakes nobody, since nobody chose them. The stake
/// is not written here, where nobody signs and every holder would cost the
/// boundary a capacity query: what each beneficiary was relieved of is kept
/// on the holder (`Member.relieved`) and staked by the next transaction the
/// holder signs (`stake_relieved`).
fn lapse_to_beneficiaries(state: &mut State, holder: MemberId, amount: u64) -> Res<u64> {
    let list: Vec<(MemberId, f64)> = member(state, holder)?.beneficiaries.iter().map(|(&b, &w)| (b, w)).collect();
    let weight: f64 = list.iter().map(|&(_, w)| w).sum();
    if list.is_empty() || weight.is_nan() || weight <= 0.0 {
        return Ok(0);
    }
    let mut paid: u64 = 0;
    for (b, w) in list {
        if !state.members.contains_key(&b) {
            continue;
        }
        let mut left = (((amount as f64) * (w / weight)).floor().max(0.0) as u64).min(amount - paid);
        if left == 0 {
            continue;
        }
        let mut relieved: u64 = 0;
        for cid in obligations(state, b) {
            if left == 0 {
                break;
            }
            let c = state.contracts.get(&cid).ok_or(Error(ET_CTR_UNKNOWN))?.clone();
            let take = left.min(c.community_part());
            if take == 0 {
                continue;
            }
            state.contracts.get_mut(&cid).ok_or(Error(ET_CTR_UNKNOWN))?.pay_down(take);
            close_if_paid(state, cid, c.outstanding)?;
            rehold_public(state, cid)?;
            left -= take;
            relieved += take;
        }
        if relieved > 0 {
            paid += relieved;
            let owed = member_mut(state, holder)?.relieved.entry(b).or_insert(0);
            *owed = owed.saturating_add(relieved);
        }
    }
    Ok(paid)
}

/// **What a signer's listing relieved, staked now that it signs.** Every member
/// among `signers` writes the stakes its run-down earned on its beneficiaries
/// since it last signed (`Member.relieved`), each capped by what it may confer
/// on the residual the transaction left, one capacity query per signer. A
/// beneficiary no longer on the ledger is skipped. Run by `apply` once a
/// transaction has succeeded; a refused one writes nothing.
pub(crate) fn stake_relieved(state: &mut State, signers: &[Key]) {
    let mut holders: Vec<MemberId> = signers
        .iter()
        .filter_map(|k| state.member_signing(k))
        .filter(|id| state.members.get(id).is_some_and(|m| !m.relieved.is_empty()))
        .collect();
    holders.sort_unstable();
    holders.dedup();
    let mut confer = crate::apply::Conferrable::default();
    for &holder in &holders {
        for &amount in state.members.get(&holder).map(|m| m.relieved.values()).into_iter().flatten() {
            confer.expect(holder, amount);
        }
    }
    for holder in holders {
        let Some(m) = state.members.get_mut(&holder) else { continue };
        let owed = std::mem::take(&mut m.relieved);
        for (b, amount) in owed {
            if state.members.contains_key(&b) {
                confer.stake(state, b, holder, amount);
            }
        }
    }
}

/// **Negative debt keeps its value unless its holder directs it.** Every part
/// of every negative debt carries an epoch, stamped when it was created
/// `Params::fade_epochs` ahead (`ParamKey::FadeTerms` terms, governed) and kept
/// wherever it is spent. A part held by a member that lists beneficiaries runs down a
/// straight line to nothing at that epoch, and what it loses pays the
/// beneficiaries' debts to the COMMUNITY, weighted by their shares, each one's
/// earliest due first, staking them from the holder at the next transaction it
/// signs (`lapse_to_beneficiaries`, `stake_relieved`). What they do not owe the
/// community stays with the holder: no other debtor is relieved by negative
/// debt nobody spent on it. Only a debt to the community: an IOU part paid
/// would hand its holder live negative debt made of directed parts, and a
/// beneficiary owing nothing receives nothing, or the value would live again
/// in an accomplice's hands (`tests/lapse.rs`).
///
/// **A vote reaches no part already held.** The window is read once, at
/// creation, and the line reads only the stamp, so a governed change to
/// `ParamKey::FadeTerms` moves negative debt created after it.
///
/// Run by the boundary before the default sweep, so the relief reaches what
/// falls due today before it is marked. Conservation holds by construction: a
/// part loses exactly what a beneficiary's debt to the community was paid.
pub(crate) fn lapse(state: &mut State, from: u64) -> Res<()> {
    if !state.params.lapse {
        return Ok(());
    }
    let epoch = state.epoch;
    if epoch <= from {
        return Ok(());
    }
    // What of a part is left at `epoch` of what it held at `from`: it runs
    // down a straight line to nothing at `gone`. Every part the boundary sees
    // was written in an earlier block, so it held what it holds at `from`.
    let keep = |a: u64, gone: u64| -> u64 {
        if gone <= epoch {
            0
        } else {
            ((a as u128) * ((gone - epoch) as u128) / ((gone - from) as u128)) as u64
        }
    };
    let ids: Vec<MemberId> = state
        .members
        .values()
        .filter(|m| !m.pos_parts.is_empty() && !m.beneficiaries.is_empty())
        .map(|m| m.id)
        .collect();
    for id in ids {
        let due: Vec<u64> = member(state, id)?
            .pos_parts
            .iter()
            .map(|&(gone, a)| a - keep(a, gone))
            .collect();
        let offered: u64 = due.iter().sum();
        if offered == 0 {
            continue;
        }
        let paid = lapse_to_beneficiaries(state, id, offered)?;
        if paid == 0 {
            continue;
        }
        // Off the parts gone first, each no further than its own line.
        let mm = member_mut(state, id)?;
        let mut left = paid;
        for (part, d) in mm.pos_parts.iter_mut().zip(due) {
            let take = left.min(d);
            part.1 -= take;
            left -= take;
        }
        debug_assert_eq!(left, 0, "a listing is paid no more than its lines offered");
        mm.pos_parts.retain(|&(_, a)| a > 0);
        mm.pos -= paid;
    }
    Ok(())
}

/// **Held negative debt lends to the seed members whose legs fall due, and to
/// nobody else, a slice at each boundary of a term, by that day's holders.** A
/// leg is a seed member's share of a default it stood behind, owed to the
/// community (`loss::substitution_leg`), and for a term it is the seed
/// member's own debt, paid by what it sells. Once it has fallen due unpaid,
/// the levy lends it over the term after its date, `T =
/// Params::min_maturity_epochs` boundaries: at each, what of it is not lent
/// yet is spread over the boundaries left in that term, a ceiling each
/// (`slice_due`), so a leg is lent in `T` equal slices, the remainder on the
/// last, one minor unit a boundary where it is smaller than `T`, and whole by
/// the term's last boundary however the sweeps fell. Each slice comes from the
/// reserve (`State::recovered`: what seed members paid back that the
/// hand-back found nobody owed, and what would have reached an exited row)
/// first, then from the holders of negative debt in `levy_order`'s tiers: the
/// seed members' balances, then every other holder's parts past their stamp,
/// then every other holder by what it still holds, each tier pro rata
/// (`loss::allocate`: largest remainder, ties by member; exited rows hold
/// nothing to take). Each holder gives up the parts stamped first of its own,
/// its tally (`Member.levied`) rises by what was taken, and nobody is staked,
/// since nobody signs the levy. While no leg is owed, nothing is taken.
///
/// **Why a term of slices.** Leg maturities are public, so a holder that
/// knows tomorrow's levy can spend its balance by a free payment down to a
/// debtor today and have the debtor buy it back on cover tomorrow. Lent whole
/// at one boundary, one such round trip moved the holder's whole share onto
/// whoever still held; lent a slice a boundary, it moves one slice, and
/// dodging the whole leg takes a round trip on every eve of the term. Cover
/// is priced by nothing, so that daily churn costs a holder with an
/// accomplice debtor nothing but its two purchases on the record a day: a
/// named cost, not a closed one
/// (`a_holder_that_empties_its_balance_on_the_eve_of_a_slice_saves_that_slice_alone`).
/// A holder pays for the time it holds, and avoids the levy by not storing
/// negative debt. A base weighted by time held and capped at what is held
/// closes nothing: the dodger holds nothing at the boundary.
///
/// **The levy lends; it does not forgive.** What it lent stays on the book as
/// the seed member's own debt, owed back to the holders it took from
/// (`Contract.lent`; `Owed::Levy` once all of it is lent): naming itself,
/// uncovered, holding nothing, in default and still paired with its piece in
/// `Member.legs`. The negative debt it destroyed and the community's part of
/// the leg are one quantity, so conservation holds by the move itself: what
/// is lent is owed to no community. The seed member's receipts pay the leg
/// first, as every expired row is paid before a live one, and within it the
/// lent part first (`receive`), into the reserve, which `hand_back` returns
/// to the holders by tally; the defaulter's payment on the piece
/// reaches the seed member and pays it the same way (`Packet::leg`). So a seed
/// member nobody buys from stays a defaulter until it pays, its own key's
/// default extracts nothing net, and the piece's hold stands against the seed
/// until the leg is PAID, a loan from the levy being no payment
/// (`State::lifted`, `a_seed_members_own_key_extracts_nothing_net`).
/// Conservation guarantees there is always enough: what is held and what the
/// reserve holds equal everything owed to the community, every leg's unlent
/// part included.
///
/// Run by the boundary after the sweep has written the day's legs, and after
/// the hand-back; `from` is the epoch the boundary's block opened at, so the
/// boundaries a sweep crosses are `(from, epoch]`.
pub(crate) fn levy_legs(state: &mut State, from: u64) -> Res<()> {
    if !state.params.lapse {
        return Ok(());
    }
    // **Only a leg that has fallen due.** A leg is written one term out, and
    // for that term it is the seed member's own debt to pay by what it sells,
    // as any debt is paid: its receipts pay it earliest due first. The levy
    // steps in from the boundary that marks it expired, so the holders of
    // negative debt lend to a seed member only where it has not paid, within
    // the term it had.
    let epoch = state.epoch;
    let term = state.params.min_maturity_epochs.max(1);
    // **Only a leg is owed to the community**: every row owed to it that still
    // owes is a pair a seed member or an inviter keeps with the piece it
    // answers (`Member.legs`, held by the audit), so the levy needs no list of
    // them.
    let mut slices: Vec<(u64, ContractId, u64)> = state
        .contracts
        .values()
        .filter(|c| c.owed == Owed::Community && c.status == ContractStatus::Expired)
        .filter_map(|c| {
            let slice = slice_due(c.maturity_epoch, term, from, epoch, c.community_part());
            (slice > 0).then_some((c.maturity_epoch, c.id, slice))
        })
        .collect();
    if slices.is_empty() {
        return Ok(());
    }
    slices.sort_unstable();
    let holders: Vec<(MemberId, u64)> = state
        .members
        .values()
        .filter(|m| m.pos > 0 && m.status != MemberStatus::Exited)
        .map(|m| (m.id, m.pos))
        .collect();
    let held = holders.iter().fold(0u64, |s, &(_, a)| s.saturating_add(a));
    let available = state.recovered.saturating_add(held);
    let mut lent: Vec<(ContractId, u64)> = Vec::new();
    let mut owed: u64 = 0;
    for (_, cid, slice) in slices {
        // Never short under conservation; a slice that did not fit would
        // wait for the next boundary rather than be lent from nothing.
        let take = slice.min(available - owed);
        if take == 0 {
            break;
        }
        owed += take;
        lent.push((cid, take));
    }
    // The reserve first, then the holders, in the levy's order
    // (`levy_order`).
    let from_recovered = owed.min(state.recovered);
    let from_holders = owed - from_recovered;
    let takes = levy_order(state, &holders, from_holders);
    // **Every take is checked before the first write**: the boundary has no
    // rollback, so a take that could fail half way would leave the reserve
    // drawn and some holders spent against legs still owed to the community,
    // and conservation broken for the audit to halt on. Each tier's
    // `allocate` gives no holder more than the tier holds of it and sums to
    // what the tier lends, so this refuses only a book that is already wrong,
    // with nothing moved.
    if takes.iter().sum::<u64>() != from_holders || holders.iter().zip(&takes).any(|(&(_, a), &t)| t > a) {
        return Err(Error(ET_CTR_BAD_AMOUNT));
    }
    state.recovered -= from_recovered;
    for (&(m, _), t) in holders.iter().zip(takes) {
        if t == 0 {
            continue;
        }
        spend_oldest(state, m, t)?;
        let mm = member_mut(state, m)?;
        mm.levied = mm.levied.saturating_add(t);
    }
    for (cid, take) in lent {
        // The leg's outstanding, its date, its default and its pair stay as
        // they are: only whom the slice is owed to moves, from the community
        // to the holders the levy took from.
        let c = state.contracts.get_mut(&cid).ok_or(Error(ET_CTR_UNKNOWN))?;
        c.lent = c.lent.saturating_add(take).min(c.outstanding);
        if c.lent == c.outstanding {
            c.owed = Owed::Levy;
        }
    }
    Ok(())
}

/// **Who lends what the reserve does not**, in the levy's order: the seed
/// members' balances first, pro rata among them; then every other holder's
/// parts past their stamp (`Member.pos_parts`, stamped at or before this
/// epoch), pro rata by that amount; then every other holder by what it still
/// holds. `holders` are `(member, balance)` in id order; the answer is each
/// one's take, in the same order, summing to `amount` where the holders hold
/// it.
///
/// **Why this order.** A balance is the counterpart of somebody's debt and
/// transient by intent, so what it bears is in proportion to how much and how
/// long it is held: a balance bears, in proportion and for as long as it is
/// held, the losses the guarantors have not yet covered, and is given back as
/// they sell. The seed members first, since the losses are theirs to carry
/// and the levy lends to them; then what has stood parked past its window;
/// then everyone. No cap and no floor: a balance nobody will spend can be
/// listed, and then it pays down what its beneficiaries owe instead. A corridor
/// row is a holder like any other: its balance is the partner's claim on this
/// community, which bears this community's losses whoever holds it.
pub(super) fn levy_order(state: &State, holders: &[(MemberId, u64)], amount: u64) -> Vec<u64> {
    let epoch = state.epoch;
    let seed = |id: MemberId| state.seed_members.get(&id).is_some_and(|&s| s > 0);
    let past = |id: MemberId| -> u64 { state.members.get(&id).map_or(0, |m| super::carry::parked(m, epoch)) };
    let mut takes = vec![0u64; holders.len()];
    let mut left = amount;
    // One tier: what each holder offers in it, after what the earlier tiers
    // took, allocated in proportion.
    let tier = |offers: Vec<u64>, takes: &mut [u64], left: &mut u64| {
        let offered = offers.iter().fold(0u64, |s, &a| s.saturating_add(a));
        let lend = (*left).min(offered);
        if lend == 0 {
            return;
        }
        for (t, a) in takes.iter_mut().zip(crate::loss::allocate(&offers, lend, offered)) {
            *t += a;
        }
        *left -= lend;
    };
    let seeds: Vec<u64> = holders.iter().map(|&(id, a)| if seed(id) { a } else { 0 }).collect();
    tier(seeds, &mut takes, &mut left);
    let aged: Vec<u64> = holders
        .iter()
        .zip(&takes)
        .map(|(&(id, a), &t)| if seed(id) { 0 } else { past(id).min(a - t) })
        .collect();
    tier(aged, &mut takes, &mut left);
    let rest: Vec<u64> = holders.iter().zip(&takes).map(|(&(_, a), &t)| a - t).collect();
    tier(rest, &mut takes, &mut left);
    takes
}

/// **What of a leg a sweep lends**: its unlent part `unlent` spread over the
/// boundaries left in its lending term `(maturity, maturity + term]`, as many
/// shares as the sweep crossed of them, `(from, epoch]`, rounded up. Each
/// boundary takes a ceiling of what is left over what is left of the term, so
/// a leg lends in `term` equal slices with the remainder on the last, one
/// minor unit a boundary where it is smaller than `term`; a sweep that crosses
/// several boundaries at once lends as many slices, and one at or past the
/// term's end lends what is left whole.
pub(super) fn slice_due(maturity: u64, term: u64, from: u64, epoch: u64, unlent: u64) -> u64 {
    if unlent == 0 {
        return 0;
    }
    let end = maturity.saturating_add(term);
    let start = from.max(maturity);
    let remaining = end.saturating_sub(start);
    let crossed = epoch.min(end).saturating_sub(start);
    if remaining == 0 || crossed >= remaining {
        return unlent;
    }
    ((unlent as u128 * crossed as u128).div_ceil(remaining as u128)) as u64
}

/// **What the seed members paid back goes back to whom the levy took from**,
/// in proportion to what each is still owed (`Member.levied`,
/// `loss::allocate`), as negative debt stamped a window ahead
/// (`Params::fade_epochs`), as a purchase's cover is, and paid like any
/// receipt, the member's own debts first (`pay_unstaked`), staking nobody.
/// Stamped today, a part handed back to a holder that lists beneficiaries
/// would be past its stamp at once and run down whole into them at the next
/// boundary, where the parts the levy took still had their windows.
/// It draws the reserve (`State::recovered`): what seed members paid on legs
/// the levy lent them (`receive`), by their own sales or by their
/// defaulters' payments on the pieces, and what would have reached an exited
/// row. An exited member is owed nothing more. What nobody is owed stays in
/// the reserve and lends the next legs first; a share that pays its own
/// receiver's lent leg on the way goes back into it, as any repayment does.
///
/// Run by the boundary before the levy, so a leg falling due today is lent
/// from what was paid back before anybody's negative debt is taken.
pub(crate) fn hand_back(state: &mut State) -> Res<()> {
    if state.recovered == 0 {
        return Ok(());
    }
    let owed: Vec<(MemberId, u64)> = state
        .members
        .values()
        .filter(|m| m.levied > 0 && m.status != MemberStatus::Exited)
        .map(|m| (m.id, m.levied))
        .collect();
    let amounts: Vec<u64> = owed.iter().map(|&(_, a)| a).collect();
    let total = amounts.iter().fold(0u64, |s, &a| s.saturating_add(a));
    let back = state.recovered.min(total);
    let shares = if back > 0 { crate::loss::allocate(&amounts, back, total) } else { Vec::new() };
    // Checked before the first write, as the levy's takes are: no share above
    // what its holder is owed, and the shares summing to what leaves the
    // reserve. Each share then leaves it as it is paid, so the reserve and the
    // holders agree at every step of the walk.
    if shares.iter().sum::<u64>() != back || owed.iter().zip(&shares).any(|(&(_, a), &s)| s > a) {
        return Err(Error(ET_CTR_BAD_AMOUNT));
    }
    let stamp = state.epoch.saturating_add(state.params.fade_epochs());
    for (&(m, _), share) in owed.iter().zip(shares) {
        if share == 0 {
            continue;
        }
        member_mut(state, m)?.levied -= share;
        state.recovered -= share;
        pay_unstaked(state, m, vec![(stamp, share)])?;
    }
    Ok(())
}
