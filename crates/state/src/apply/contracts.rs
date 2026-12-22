//! Contract transitions: opening an obligation, recording a payment,
//! extending or expiring it, and the support and arbitration that surround it.

use edet_kernel::constants as k;

use crate::errors::*;
use crate::state::State;
use crate::types::*;

use super::helpers::{contract, contract_mut, debt_after, horizon, member, member_mut, require_active, require_signed};
use super::Resolved;

// -------------------------------------------------------------- contracts --

/// Book a fresh Active row on `debtor` (row and caches) against a reservation
/// already taken — `None` for a row the community does not cover.
///
/// What the reservation carried is the covered part and the rest is
/// `uncovered`; `owed` says whom each is owed to (`Owed`). The one writer of a
/// fresh row, so the caches it moves are moved in one place.
#[allow(clippy::too_many_arguments)]
pub(crate) fn open_obligation(
    state: &mut State,
    debtor: MemberId,
    creditor: MemberId,
    amount: u64,
    maturity_epoch: u64,
    arb: Option<ArbTerms>,
    held: Option<Taken>,
    accepted_epoch: u64,
    owed: Owed,
) -> Res<ContractId> {
    // Before the row, never after it: a refusal past the insert would leave a
    // contract on the book with nothing behind it in `debt_out`, which is a
    // conservation violation minted by the refusal itself.
    let debt_out = debt_after(state, debtor, amount)?;
    // What the reservation carried, never more than the claim: the rest is
    // uncovered (`Contract::uncovered`).
    let covered = held.as_ref().map_or(0, Taken::amount).min(amount);
    let id = state.next_contract;
    state.next_contract += 1;
    state.contracts.insert(
        id,
        Contract {
            id,
            debtor,
            creditor,
            outstanding: amount,
            original: amount,
            maturity_epoch,
            status: ContractStatus::Active,
            created_epoch: state.epoch,
            accepted_epoch,
            owed,
            covered: covered > 0,
            uncovered: amount - covered,
            held: match &held {
                Some(Taken::Fixed(h)) => h.clone(),
                _ => Default::default(),
            },
            pooled: match &held {
                Some(Taken::Pooled(a, _)) => *a,
                _ => 0,
            },
            sources: match held {
                Some(Taken::Pooled(a, sources)) if a > 0 => sources,
                _ => Vec::new(),
            },
            arb,
            arb_attestations: Default::default(),
            arb_awarded: false,
            arb_award: 0,
            guarantor: None,
            lent: 0,
            send: None,
        },
    );
    let d = member_mut(state, debtor)?;
    d.debt_out = debt_out;
    d.rep.d_in_minor = d.rep.d_in_minor.saturating_add(amount);
    Ok(id)
}

/// **A purchase paid in full, on the record.** Nothing is owed, so no live
/// row is written; a closed one is, owing nothing, so every purchase paid from
/// a balance leaves its row in the history both parties read, and a panel both
/// parties agreed has a row to attest on for its window — the buyer who paid
/// in full and received nothing is exactly the case arbitration exists for.
/// Retired by `prune_closed_rows` with every closed row, once any window has
/// run.
pub(crate) fn record_paid(
    state: &mut State,
    buyer: MemberId,
    seller: MemberId,
    amount: u64,
    arb: Option<ArbTerms>,
) -> Res<ContractId> {
    let id = state.next_contract;
    state.next_contract += 1;
    state.contracts.insert(
        id,
        Contract {
            id,
            debtor: buyer,
            creditor: seller,
            outstanding: 0,
            original: amount,
            maturity_epoch: state.epoch,
            status: ContractStatus::Settled,
            created_epoch: state.epoch,
            accepted_epoch: state.epoch,
            owed: Owed::Paid,
            covered: false,
            uncovered: 0,
            held: Default::default(),
            pooled: 0,
            sources: Vec::new(),
            arb,
            arb_attestations: Default::default(),
            arb_awarded: false,
            arb_award: 0,
            guarantor: None,
            lent: 0,
            send: None,
        },
    );
    Ok(id)
}

/// Validate consented arbitration terms. Pinned on the row a purchase writes
/// and immutable after: a panel both parties named, capped and time-boxed
/// before the obligation existed, which is what makes an award an
/// authorisation by the party who loses if it is wrong rather than by a third
/// party who does not.
pub(crate) fn check_arb(
    state: &State,
    arb: Option<ArbTermsWire>,
    debtor: Resolved,
    creditor: Resolved,
) -> Res<Option<(ArbTermsWire, u64)>> {
    let Some(t) = arb else { return Ok(None) };
    // A party still being seated cannot be on the panel: every arbiter must
    // already be a member (below), and a `Fresh` party is not one yet.
    let is_party = |id: &MemberId| [debtor, creditor].contains(&Resolved::Existing(*id));
    if t.quorum == 0
        || (t.arbiters.len() as u32) < t.quorum
        || (t.arbiters.len() as u32) > k::N_ARB
        || t.window_epochs == 0
        || t.window_epochs > k::MAX_HORIZON_EPOCHS
        || !State::amount_representable(t.award_cap)
        || t.arbiters.iter().any(is_party)
    {
        return Err(Error(ET_ARB_BAD_TERMS));
    }
    for &a in &t.arbiters {
        member(state, a)?;
    }
    // Converted here and nowhere else: the refusals above are the ones
    // `to_minor` cannot make, because it clamps a NaN and a negative to zero
    // and saturates anything past the ceiling, rather than rejecting any of
    // them. The parties are bound into the stored terms once they have ids —
    // a `Fresh` party has none here.
    let cap = State::to_minor(t.award_cap);
    Ok(Some((t, cap)))
}

// ---------------------------------------------------------- the alphabet --

/// Is this partial payment below the installment floor? A payment is at least
/// a `MAX_INSTALLMENTS`th of the original unless it closes the row.
///
/// A repayment is free and was bounded by the obligation's AMOUNT — and an
/// uncovered amount is bounded by nothing but the ingress ceiling, so one
/// allowance slot bought `2^51` free durable writes of one minor unit each
/// (measured: 3,000 in a row, allowance and bonds unmoved). A floor on the
/// SHARE bounds the count without touching the recovery path.
pub(crate) fn below_installment_floor(c: &Contract, amount: u64) -> bool {
    amount < c.outstanding && (amount as u128) * (k::MAX_INSTALLMENTS as u128) < c.original as u128
}

/// **Move an IOU's date later**, by its holder and its debtor together.
///
/// Only a row owing the COMMUNITY nothing may move: a debt to the community has
/// nobody to consent for it, and a date that could be moved on the debtor's
/// word and a friend's would be a default nobody ever marks. Past its date it
/// is a default the seed members step in for, which is the recourse the
/// community signed up to. **Nor a carried row** (`Contract::carried`): its
/// holder is made whole when it falls due again and the seed members or the
/// inviter stand behind it, so its two signers would move a date only a party
/// that did not sign loses on.
///
/// **Nor a row with a party that has left.** An exit keeps the row's keys,
/// and what its debtor pays on an IOU owed to a member that has left goes to
/// the reserve (`sale/receipts.rs::receive`): that member's signature on a
/// later date consents for a loss that is no longer its own, a date moved on
/// the debtor's word and a friend's. Read after the signatures, as a signed
/// act reads its signers' own rows.
pub(super) fn extend(state: &mut State, contract_id: ContractId, new_maturity_epoch: u64, signers: &[Key]) -> Res<()> {
    let c = contract(state, contract_id)?;
    if c.status != ContractStatus::Active || c.community_part() > 0 || c.carried() {
        return Err(Error(ET_CTR_BAD_STATE));
    }
    require_signed(state, c.debtor, signers)?;
    require_signed(state, c.creditor, signers)?;
    if member(state, c.debtor)?.status == MemberStatus::Exited
        || member(state, c.creditor)?.status == MemberStatus::Exited
    {
        return Err(Error(ET_CTR_BAD_STATE));
    }
    if new_maturity_epoch <= c.maturity_epoch {
        return Err(Error(ET_CTR_BAD_AMOUNT));
    }
    if new_maturity_epoch > horizon(state.epoch, k::MAX_HORIZON_EPOCHS) {
        return Err(Error(ET_CTR_MATURITY_TOO_LONG));
    }
    contract_mut(state, contract_id)?.maturity_epoch = new_maturity_epoch;
    Ok(())
}

/// The permissionless default crank, and the point where a seed member's
/// loss stops being a bound and becomes a debt.
///
/// **A default does not release the flow it committed**, and that one line is
/// the whole sanction. The defaulter's standing stays consumed by the debt
/// they did not pay, so their capacity does not come back — which is why
/// stealing through a default costs the thief exactly what they hold, at
/// 1.00×, and cannot be repeated.
///
/// If the row was COVERED, this is also where the community pays. Its covered
/// part is owed to the community, so the seed members whose arcs carried it
/// step in by exactly what each carried, each owing the community its share (a
/// leg, its balance paying first), and the defaulter's debt subrogates to them
/// — `crate::loss` is the whole of it, the paper's §Recourse the reasoning.
/// What the community did not cover stays the creditor's own IOU, in default,
/// on the same row.
pub(super) fn mark_expired(state: &mut State, contract_id: ContractId) -> Res<()> {
    let c = contract(state, contract_id)?;
    if c.status != ContractStatus::Active {
        return Err(Error(ET_CTR_BAD_STATE));
    }
    if state.epoch <= c.maturity_epoch || c.outstanding <= state.params.dust_minor() {
        return Err(Error(ET_CTR_NOT_DUE));
    }
    // Before the first write, as every sum a transition stores: the audit
    // holds the figure to the book's expired rows (`invariants`), so it is
    // bounded by the debt the book already counts and the check never fires.
    let open_default = member(state, c.debtor)?
        .rep
        .open_default
        .checked_add(c.outstanding)
        .ok_or(Error(ET_CTR_BAD_AMOUNT))?;
    contract_mut(state, contract_id)?.status = ContractStatus::Expired;
    member_mut(state, c.debtor)?.rep.open_default = open_default;
    // **Pinned before the loss is allocated.** A pooled claim names no arcs;
    // its routes are taken out of the pool now, as it stands at this
    // boundary, and held as its own — which is what names the seed members the
    // loss lands on, and what no later request may move.
    state.pin(contract_id);
    crate::loss::substitute(state, contract_id)?;
    // What stays on the row is owed to its creditor alone from here: the
    // community's part moved onto the seed members above, and a row the
    // community never covered owed it nothing.
    let cm = contract_mut(state, contract_id)?;
    if cm.owed == Owed::Purchase && cm.community_part() == 0 {
        cm.owed = Owed::Creditor;
        // Nothing is left for a guarantor to stand behind: what it covered
        // is paid or has landed on it (`loss::substitute`).
        cm.guarantor = None;
    }
    Ok(())
}

// ------------------------------------------------------ support + arbitration --

/// **Replace the supporter's listing.** Each entry is a beneficiary and the
/// share of the supporter's sales proceeds it takes once the supporter's own
/// near debts are served (`sale::split`): a fraction in (0, 1], the shares
/// summing to at most one, nobody listing themselves.
pub(super) fn list_beneficiaries(
    state: &mut State,
    supporter: MemberId,
    entries: Vec<(MemberId, f64)>,
    signers: &[Key],
) -> Res<()> {
    require_active(state, supporter)?;
    require_signed(state, supporter, signers)?;
    if entries.len() > 64 {
        return Err(Error(ET_CAS_TOO_MANY));
    }
    let mut list = std::collections::BTreeMap::new();
    for &(b, w) in &entries {
        if !w.is_finite() || w <= 0.0 || w > 1.0 || b == supporter {
            return Err(Error(ET_CAS_BAD_WEIGHT));
        }
        // A member who has left takes nothing: `exit` unwound every listing
        // naming it, and a share sent to it would be negative debt it can
        // never spend.
        if member(state, b)?.status == MemberStatus::Exited {
            return Err(Error(ET_MEM_NOT_ACTIVE));
        }
        *list.entry(b).or_insert(0.0) += w;
    }
    if list.values().sum::<f64>() > 1.0 {
        return Err(Error(ET_CAS_BAD_WEIGHT));
    }
    // Remove stale reverse edges, then install the new listing.
    let old: Vec<MemberId> = member(state, supporter)?.beneficiaries.keys().copied().collect();
    for b in old {
        if let Ok(bm) = member_mut(state, b) {
            bm.supporters_of.remove(&supporter);
        }
    }
    for &b in list.keys() {
        member_mut(state, b)?.supporters_of.insert(supporter);
    }
    member_mut(state, supporter)?.beneficiaries = list;
    Ok(())
}

pub(super) fn arb_attest(
    state: &mut State,
    contract_id: ContractId,
    arbiter: MemberId,
    amount: f64,
    signers: &[Key],
) -> Res<()> {
    require_signed(state, arbiter, signers)?;
    let c = contract(state, contract_id)?;
    // **One code for a caller on no panel of this contract**, whether the row
    // carries one or not: a contract's panel is its parties', the validators'
    // and its arbiters' to read, and a second code would tell any signer which
    // rows have one.
    let Some(terms) = c.arb.clone().filter(|t| t.arbiters.contains(&arbiter)) else {
        return Err(Error(ET_ARB_NOT_PANEL));
    };
    // The window first, because it is the accurate reason: the sweep resolves
    // every panel whose window has closed, so an arbiter who is simply late
    // would otherwise be told an award exists when the quorum was never met.
    if state.epoch > horizon(c.created_epoch, terms.window_epochs) {
        return Err(Error(ET_ARB_WINDOW_CLOSED));
    }
    if c.arb_awarded {
        return Err(Error(ET_ARB_ALREADY_AWARDED));
    }
    if c.arb_attestations.contains_key(&arbiter) {
        return Err(Error(ET_ARB_ALREADY_ATTESTED));
    }
    // **The cheapest door there is.** An attestation is a free class, so this
    // bound is the only thing standing between one arbiter's signature and a
    // figure the sweep mints against on every node.
    if !State::amount_representable(amount) {
        return Err(Error(ET_CTR_BAD_AMOUNT));
    }
    // THE BOUNDARY: an attestation is stored on the ledger's grid, so the
    // median taken over the panel is integer arithmetic on integer inputs.
    contract_mut(state, contract_id)?
        .arb_attestations
        .insert(arbiter, State::to_minor(amount));
    Ok(())
}

/// **The award is the median of every attestation the window received**, minted
/// by the epoch sweep once the window has closed.
///
/// Minting at QUORUM instead reads correctly and decides the case by whoever
/// signs first: on a panel of sixteen with a quorum of nine, five arbiters
/// attesting the maximum before four honest ones attest zero take the median of
/// those nine — the maximum — and the remaining seven are refused as too late.
/// Five of sixteen decide, and the panel both parties agreed to is a formality
/// after the ninth signature. A median is a statement about a SET, and taking
/// it over whichever prefix arrived first measures the race rather than the
/// panel.
///
/// So attestations accumulate for the whole window, the quorum becomes the
/// floor for minting at all rather than the trigger, and nobody's signature is
/// worth more for being early. The cost is that a remedy is not available until
/// the window both parties consented to has run — which is what a window is.
///
/// Permissionless in the same sense `MarkExpired` is: the sweep runs it at
/// every epoch boundary, so nobody has to be watching for it.
pub(super) fn arb_award(state: &mut State, contract_id: ContractId) -> Res<()> {
    let c = contract(state, contract_id)?;
    let terms = c.arb.clone().ok_or(Error(ET_ARB_NO_TERMS))?;
    if c.arb_awarded {
        return Err(Error(ET_ARB_ALREADY_AWARDED));
    }
    if state.epoch <= horizon(c.created_epoch, terms.window_epochs) {
        return Err(Error(ET_ARB_WINDOW_OPEN));
    }
    if (c.arb_attestations.len() as u32) < terms.quorum {
        // The panel did not reach the quorum both parties agreed to, so there
        // is nothing to mint and nothing to say. Marked awarded regardless, so
        // the sweep stops re-asking and a late attestation cannot revive it.
        contract_mut(state, contract_id)?.arb_awarded = true;
        return Ok(());
    }
    let mut vals: Vec<u64> = c.arb_attestations.values().copied().collect();
    vals.sort_unstable();
    let n = vals.len();
    // An even panel's median is the mean of the middle pair, ROUNDED DOWN.
    // Every node computes the same integer, which is the whole reason the
    // attestations are stored on the grid: a half-unit split by an `f64`
    // average would be a value the book cannot hold, and the two ways of
    // holding it — the award row and the loser's `debt_out` — could round it
    // differently. Down rather than up because an award is minted against a
    // party who did not consent to this figure, only to the panel.
    // Summed in `u128`: the pair being averaged are two amounts, and the sum
    // of two amounts is not one. Both are bounded by `MAX_AMOUNT_MINOR`, so
    // the `u64` this returns to is exact — the wider type is what makes the
    // intermediate exact as well, in the one arithmetic on this path that no
    // party bonded for.
    let median = if n % 2 == 1 { vals[n / 2] } else { ((vals[n / 2 - 1] as u128 + vals[n / 2] as u128) / 2) as u64 };
    // Bounded by the amount the panel was consented for — read off the terms,
    // because the row's own `original` is the first seed member's share once
    // the claim has been subrogated.
    let award = median.min(terms.award_cap).min(terms.amount);
    let cm = contract_mut(state, contract_id)?;
    cm.arb_awarded = true;
    cm.arb_award = award;
    if award <= state.params.dust_minor() {
        return Ok(());
    }
    // **What an award is, stated where it is minted.** It is not a remedy "on
    // a disputed default", not "from debtor to creditor", and not "subject to
    // the debtor's capacity gate": an award runs from the original CREDITOR to
    // the original DEBTOR, which makes it **the buyer's remedy for
    // non-delivery** — the seller took on an obligation to deliver,
    // the panel both parties named at acceptance found they did not, and the
    // buyer gets a claim back. That is why there is deliberately no status check:
    // a buyer who has PAID IN FULL and received nothing is exactly the case that
    // needs it, and gating on the row still being open would close the remedy at
    // the moment it becomes due.
    //
    // It is bounded three ways, all consented at acceptance: the median of the
    // panel's attestations, the `award_cap` both parties agreed, and the original
    // amount itself — measured, a panel attesting 9999 each against a cap of 5000
    // on an original of 100 awards 100. The window runs from creation.
    //
    // **Paid as a purchase is, with the loser buying back.** From the loser's
    // balance first: a seller holding one holds what the community owes it for
    // what it sold, so the award is paid out of that at once. Then COVERED, as
    // far as the loser's residual capacity carries it: the buyer is paid at
    // once in new negative debt, and the loser owes the community that part a
    // term out, so a default on it lands on the seed members whose seed
    // reaches the loser, who stand behind its promises to deliver as to pay.
    // The rest is an IOU from the seller to the buyer in the same row
    // (`Contract::uncovered`), paid from the loser's later receipts. The
    // buyer's receipt pays down what the buyer owes, as any receipt does —
    // staking nobody, since nobody chose to pay.
    //
    // **Nothing a purchase could not do.** The loser consented to the panel
    // and its cap at acceptance, and a seller and buyer in collusion with
    // their panel take no more than the seller buying from the buyer on cover
    // would: the loser's own cut, read on the residual like any cover. Only an
    // ACTIVE loser has capacity to draw; against any other the rest is an
    // IOU, as against a seller who may not originate.
    //
    // **Owed first, paid second.** The buyer's receipt pays what the buyer
    // owes, and part of that may be the IOU of this very purchase, owed to the
    // seller — so negative debt can come back to the seller within this award. Booked
    // after, the remainder would stand beside a balance; booked before, the
    // returning negative debt pays it down, as any receipt pays its receiver's debts
    // before it is held.
    //
    // **The buyer is paid the cover whole**, as a seller is: the loser buying
    // back owes the community the cover its residual capacity carries, at the
    // chain's term, and the buyer's receipt is that cover.
    let loser = member(state, terms.creditor)?;
    let active = loser.status == MemberStatus::Active;
    let from_balance = award.min(loser.pos);
    let owed = award - from_balance;
    let mut covered = 0;
    if owed > state.params.dust_minor() {
        // Between the parties the PANEL binds, which are the parties at
        // acceptance: the row's own may have moved to a seed member at
        // substitution, and the remedy for non-delivery was never theirs to
        // owe. The reservation before the row, as a purchase takes it, so
        // the row holds exactly its covered part from the start.
        if active {
            covered = crate::sale::covered_after_release(state, None, terms.creditor, 0, &[], owed);
        }
        let taken = if covered > 0 { state.reserve_capacity_up_to_minor(terms.creditor, covered) } else { None };
        let got = taken.as_ref().map_or(0, Taken::amount).min(covered);
        // The reading and the reservation are one search on one state, with
        // nothing paid between them (the buyer is paid below): a reservation
        // that found less than was read is a book already wrong, refused for
        // the audit to halt on, and never an award paid in cover that nobody
        // reserved.
        if got < covered {
            return Err(Error(ET_CTR_BAD_AMOUNT));
        }
        let maturity_epoch = horizon(state.epoch, state.params.min_maturity_epochs);
        let kind = if got > 0 { Owed::Purchase } else { Owed::Creditor };
        open_obligation(state, terms.creditor, terms.debtor, owed, maturity_epoch, None, taken, state.epoch, kind)?;
        // Bought back as a purchase is, so it spends the window a seating
        // opened on the loser's row (`Seat.stood`) as its first purchase
        // would: what it owes from here is its own standing's.
        crate::sale::spend_stood(state, terms.creditor);
    }
    let mut parts = crate::sale::spend_newest(state, terms.creditor, from_balance)?;
    if covered > 0 {
        parts.push((state.epoch.saturating_add(state.params.fade_epochs()), covered));
        parts.sort_by_key(|&(gone, _)| gone);
    }
    if !parts.is_empty() {
        crate::sale::pay_unstaked(state, terms.debtor, parts)?;
    }
    Ok(())
}
