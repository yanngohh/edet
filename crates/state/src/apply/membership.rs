//! Membership transitions: guardians, key rotation, consensus keys, seeds
//! and exit.

use edet_kernel::constants as k;

use crate::errors::*;
use crate::state::State;
use crate::types::*;

use super::helpers::{horizon, key_is_claimed, member, member_mut, require_active, require_signed};
use super::MAX_KEYS_PER_ACCOUNT;

// ------------------------------------------------------------- membership --

pub(super) fn register_guardians(
    state: &mut State,
    member_id: MemberId,
    guardians: Vec<MemberId>,
    threshold: u32,
    veto_window_epochs: u64,
    signers: &[Key],
) -> Res<()> {
    crate::corridor::refuse_row(state, member_id)?;
    require_signed(state, member_id, signers)?;
    // The set is what is stored and what a rotation counts, so the threshold
    // is measured on the set: a guardian named twice is one guardian, and a
    // list whose distinct entries fall short of it could never be met.
    let guardians: std::collections::BTreeSet<MemberId> = guardians.into_iter().collect();
    if threshold < k::GUARDIAN_MIN || (guardians.len() as u32) < threshold {
        return Err(Error(ET_ROT_THRESHOLD));
    }
    // The window is the whole of the veto's protection: it is the time the
    // account holder has to notice a rotation they did not ask for and refuse
    // it. `veto_window_epochs: 0` made `RotateVeto` structurally unreachable —
    // request and finalize in one block — turning a threshold of compromised
    // guardians into an immediate takeover. `k::VETO_WINDOW_EPOCHS` existed
    // for exactly this and was referenced by nothing; it is the floor, and
    // `MAX_HORIZON_EPOCHS` is the ceiling that keeps the deadline arithmetic
    // in range and stops a member locking their own rotation out forever.
    if !(k::VETO_WINDOW_EPOCHS..=k::MAX_HORIZON_EPOCHS).contains(&veto_window_epochs) {
        return Err(Error(ET_ROT_BAD_WINDOW));
    }
    for &g in &guardians {
        // A guardian acts by signing, and a corridor row cannot.
        crate::corridor::refuse_row(state, g)?;
        if g == member_id {
            return Err(Error(ET_ROT_THRESHOLD));
        }
    }
    // **A seed member's guardians are seed members.** A threshold of guardians
    // acts for the member, and what a seed member does carries the
    // community's weight: its seed votes, and its declaration stands behind
    // others. So the electorate stays a listed set, and a seat on the roll is
    // recoverable only through peers on it (`rotate_request` counts the same
    // way, for a set named before the member declared a seed).
    if state.seed_members.contains_key(&member_id) && guardians.iter().any(|g| !state.seed_members.contains_key(g)) {
        return Err(Error(ET_ROT_SEED_GUARDIANS));
    }
    let m = member_mut(state, member_id)?;
    m.guardian = Some(GuardianConfig { guardians, threshold, veto_window_epochs });
    // A rotation is authorised by a specific guardian set under a specific
    // window; replacing that set withdraws the authority the request was made
    // under, so the request does not survive it. Leaving it in place inverted
    // the victim's only defence: revoking compromised guardians and installing
    // trusted ones with a shorter window left the attacker's request standing
    // AND measured it against the NEW, shorter window — making the takeover
    // finalizable sooner than if the victim had done nothing.
    m.pending_rotation = None;
    Ok(())
}

pub(super) fn rotate_request(state: &mut State, member_id: MemberId, new_keys: Vec<Key>, signers: &[Key]) -> Res<()> {
    crate::corridor::refuse_row(state, member_id)?;
    member(state, member_id)?;
    // The storage bound — see `MAX_KEYS_PER_ACCOUNT`. A rotation writes its
    // whole key list into replicated state for a single bond, so without this
    // the ledger's key index is unbounded in a transition priced once. The
    // request's own list, which reads nothing of the member.
    if new_keys.is_empty() || new_keys.len() > MAX_KEYS_PER_ACCOUNT {
        return Err(Error(ET_ADM_BAD_KEYS));
    }
    // **The guardians' signatures are counted before anything of the guardian
    // set is answered**, and a member with none is a threshold no signature
    // meets: one code, so a caller who is not a guardian learns nothing of
    // whether the member has guardians (`guardian` is the member's, its
    // guardians' and the validators' to read). And before the claim, as in
    // `resolve`: whether a key is spoken for is an answer for the threshold
    // that could rotate onto it, not for any member who names it.
    // A guardian counts for a seed member only while it is a seed member
    // itself: a set named before the member declared a seed is kept, and
    // stands short until it is named again among peers (`register_guardians`).
    let on_roll = |g: MemberId| !state.seed_members.contains_key(&member_id) || state.seed_members.contains_key(&g);
    let cfg = member(state, member_id)?.guardian.clone();
    let signing_guardians = cfg.as_ref().map_or(0, |c| {
        c.guardians
            .iter()
            .filter(|&&g| on_roll(g) && require_signed(state, g, signers).is_ok())
            .count() as u32
    });
    if cfg.as_ref().is_none_or(|c| signing_guardians < c.threshold) {
        return Err(Error(ET_ROT_THRESHOLD));
    }
    // **A key the rotation parks is a key that signed it**: the device that
    // holds it co-signs the request through the pending pool. Parking a key
    // costs its holder the registration and every payment that names it, so
    // nobody parks one they do not hold. Before the claim, like the
    // guardians: only the key's holder learns that it is spoken for.
    if !new_keys.iter().all(|nk| signers.contains(nk)) {
        return Err(Error(ET_ROT_NEW_KEY_UNSIGNED));
    }
    if new_keys.iter().any(|nk| key_is_claimed(state, nk)) {
        return Err(Error(ET_ADM_DUP_KEY));
    }
    let epoch = state.epoch;
    for &k in &new_keys {
        state.claimed.note(k, member_id);
    }
    member_mut(state, member_id)?.pending_rotation = Some(PendingRotation { new_keys, opened_epoch: epoch });
    Ok(())
}

/// The account holder's stop. It DELETES the request rather than flagging it:
/// a vetoed request has done everything it can ever do, and a request left
/// standing with a flag on it was a precondition a second veto could consume
/// again — free, and a durable replay id each time. The second veto is now
/// `ET-ROT-003`, which is what makes "every free class refuses its own second
/// call" a true sentence for this one.
pub(super) fn rotate_veto(state: &mut State, member_id: MemberId, signers: &[Key]) -> Res<()> {
    require_signed(state, member_id, signers)?;
    let m = member_mut(state, member_id)?;
    if m.pending_rotation.is_none() {
        return Err(Error(ET_ROT_NO_REQUEST));
    }
    m.pending_rotation = None;
    Ok(())
}

/// **One refusal whatever is missing.** The crank is anybody's and signed by
/// nobody, so its refusal would read the member's guardian set and pending
/// rotation, which are the member's, its guardians' and the validators' to
/// read: no guardians, no request and a veto window still open are one code,
/// `ET-ROT-004`. Its success is anybody's to see: the keys moved.
pub(super) fn rotate_finalize(state: &mut State, member_id: MemberId) -> Res<()> {
    let m = member(state, member_id)?;
    let (Some(cfg), Some(p)) = (m.guardian.clone(), m.pending_rotation.clone()) else {
        return Err(Error(ET_ROT_NOT_DUE));
    };
    if state.epoch < horizon(p.opened_epoch, cfg.veto_window_epochs) {
        return Err(Error(ET_ROT_NOT_DUE));
    }
    // **A key rotated away stays this account's**: still indexed to it, so
    // it can never be seated again — whoever still holds it, usually the
    // thief the rotation answers, would otherwise take the account's address
    // and every payment a printed code or a saved contact makes to it — and
    // retired, so it signs nothing (`Member::has_key` reads `keys` alone). A
    // key the rotation keeps stays current and is not retired.
    // **But the buyer's side of a purchase made under a pass read before the
    // request**: no pass is issued while a rotation waits, so such a pass
    // named the keys this retires, and the rotation is kept with them
    // (`LastRotation`, `Member::signs_under_pass`) until the next replaces it.
    let old_keys = member(state, member_id)?.keys.clone();
    for nk in &p.new_keys {
        state.key_index.insert(*nk, member_id);
    }
    let m = member_mut(state, member_id)?;
    let mut retired = Vec::new();
    for old in old_keys {
        if !p.new_keys.contains(&old) && !m.retired_keys.contains(&old) {
            m.retired_keys.push(old);
            retired.push(old);
        }
    }
    m.keys = p.new_keys;
    m.pending_rotation = None;
    m.last_rotation = Some(LastRotation { opened_epoch: p.opened_epoch, retired });
    Ok(())
}

/// Register, rotate or retire the key this member's validator signs consensus
/// with. **It never becomes a `keys` entry, so it can never sign a
/// transaction**, and it is not in `key_index`.
///
/// One key for both roles is a validator host compromise handing the attacker
/// every `Sale` and `DeclareSeed` that key can sign — and a
/// recovery phrase that, restored into the wallet, makes a handset a hot
/// consensus key.
///
/// **The key proves it is held** (`possession`): `proof` is its signature over
/// the chain id and this member's address. Registration parks a key in public
/// state, where it is claimed, so a key anybody could register is a key
/// anybody could take from the operator who published it, and every payment
/// that names it with it. The proof is checked BEFORE the claim, as `resolve`
/// asks a party's signature before it says a key is spoken for: only the key's
/// holder learns from a refusal that it is.
///
/// **Uniqueness is checked against both namespaces**, because a key that is
/// also a member key would put an economic signature back on the server this
/// separation exists to keep one off — and a key two members share is one
/// identity the validator set cannot resolve.
///
/// Retiring it (`None`) is refused while the member still holds voting power:
/// the set has to be able to name a key for every validator in it, and
/// `EdetValidatorSet::build` fails closed rather than shrinking the quorum. It
/// carries no key to prove and a proof of zeros, so one act has one encoding.
pub(super) fn set_consensus_key(
    state: &mut State,
    member_id: MemberId,
    key: Option<Key>,
    proof: &[u8; 64],
    signers: &[Key],
) -> Res<()> {
    crate::corridor::refuse_row(state, member_id)?;
    require_active(state, member_id)?;
    require_signed(state, member_id, signers)?;
    match key {
        Some(k) => {
            let held = member(state, member_id)?
                .address
                .is_some_and(|a| crate::possession::consensus_key_proves(&k, &state.chain_id, &a, proof));
            if !held {
                return Err(Error(ET_ADM_BAD_PROOF));
            }
            // Restating one's own key is not a collision; every other claim
            // is, a key parked in a rotation included: the finalize would
            // index it as a member key under a live consensus key, and the
            // audit halts at that block.
            let own = member(state, member_id)?.consensus_key == Some(k);
            if !own && key_is_claimed(state, &k) {
                return Err(Error(ET_VAL_KEY_IN_USE));
            }
            member_mut(state, member_id)?.consensus_key = Some(k);
            state.claimed.note(k, member_id);
        }
        None => {
            if proof.iter().any(|&b| b != 0) {
                return Err(Error(ET_ADM_BAD_PROOF));
            }
            if state.validators.contains_key(&member_id) {
                return Err(Error(ET_VAL_NO_CONSENSUS_KEY));
            }
            member_mut(state, member_id)?.consensus_key = None;
        }
    }
    Ok(())
}

// ------------------------------------------------------ seed members --

/// Resize or leave the seed member role. **It cannot be taken through this
/// door, and a declaration cannot be raised through it either.**
///
/// **A raise is refused outright** (`ET-UWR-ABOVE-CAPACITY`). Capping a
/// declaration by the declarer's own CAPACITY reads correctly one party at a
/// time and is a source of hollow cover in aggregate: capacity is conferred
/// by the community, so a member declares against it, the declaration becomes a
/// source arc feeding the next member's capacity, and that becomes their
/// declaration. Twelve joiners wash-backing each other behind a seed of 100
/// reach a declared 204,900 — and borrow 204,800 from honest creditors,
/// **labelled covered by the ledger**, with every invariant satisfied. The
/// aggregate consolation that suggests itself — "what those twelve can owe
/// together stays at 100" — is a statement about the DECLARERS as a set, and
/// the credit goes to the sybils they back, who are not in it.
/// `tests/adversarial.rs` measures both halves.
///
/// So seed now has exactly one source: a ceremony. Genesis
/// (`State::add_seed_member`) and `seed::enact` (§Governance's endorsed
/// amendment, rate-bounded and assented) are the whole of it, and the role
/// stays OPEN through the second of those rather than through this
/// transition. What a member may do here is withdraw — restating an unchanged
/// seed is still legal, since `want == current` is not a raise.
///
/// **Lowering is floored at the flow already committed through them** (§Stability). A
/// withdrawal is decay applied to a source arc and takes the same floor: the
/// debt did not shrink because the seed member changed their mind. Measured
/// without it, one of six seed members leaving a fully drawn community gives
/// capacity 12,500 against 15,000 outstanding — the cut bound broken outright.
pub(super) fn declare_seed(state: &mut State, member_id: MemberId, seed: f64, signers: &[Key]) -> Res<()> {
    crate::corridor::refuse_row(state, member_id)?;
    require_signed(state, member_id, signers)?;
    // Lowering is the recovery path, and it belongs to a suspended member too.
    // Gated on `Active`, a suspended seed member could neither lower their
    // declaration nor leave (`exit` refuses a declared seed) nor vote, while
    // their seed went on covering and every default through it landed on
    // them — a sanction that made its target a permanent involuntary seed member,
    // and a lever for whoever holds the ordinary bar. A raise is refused for
    // everybody below; an exited row has left and is refused here.
    if member(state, member_id)?.status == MemberStatus::Exited {
        return Err(Error(ET_MEM_NOT_ACTIVE));
    }
    if !seed.is_finite() || seed < 0.0 {
        return Err(Error(ET_CTR_BAD_AMOUNT));
    }
    let want = State::to_minor(seed);
    let current = state.seed_members.get(&member_id).copied().unwrap_or(0);
    if want > current {
        return Err(Error(ET_SED_ABOVE_CAPACITY));
    } else if want < state.seed_floor(member_id) {
        return Err(Error(ET_SED_BELOW_COMMITTED));
    }
    if want == 0 {
        state.seed_members.remove(&member_id);
    } else {
        state.seed_members.insert(member_id, want);
    }
    Ok(())
}

// -------------------------------------------------------------- lifecycle --

/// The member standing behind a newcomer's first purchase while its row is
/// booked: the one predicate for "a live guarantor", read by the sweep that
/// retires empty rows and by `Exit`, so the two cannot drift.
pub(super) fn guaranteeing(c: &Contract) -> Option<MemberId> {
    c.guarantor
}

/// **Leave the community, in two acts** (`Tx::Exit`).
///
/// The first `Exit` asks to leave: it records the epoch the exit falls due at
/// (`Member.exit_at`), `sale::count::EXIT_DELAY_EPOCHS` past this one, and
/// leaves everything else as it stood. A member with an exit pending trades,
/// pays and is paid as before; the validators sign it no pass, so no seller
/// takes a purchase from it with no node answering after the request. The
/// second `Exit`, at or past that epoch, leaves on today's checks: no debt, no
/// bond, no negative debt an active member could still spend, no open panel,
/// no guarantee, no declared seed, not the validator the floor keeps. Before
/// it, the second is refused (`ET-LIF-005`) and changes nothing.
///
/// **Why the wait**: a pass is read at an epoch at or before the request's,
/// and the ledger refuses an offline purchase whose window ends past that
/// epoch plus `sale::count::OFFLINE_WINDOW_EPOCHS` (`sale::count::screen`).
/// So by the epoch the exit falls due every purchase a seller took on such a
/// pass is booked or past its window, and one booked is a debt the second
/// `Exit` refuses until it is paid. Leaving in one act, a
/// member could exit the block after a seller took its purchase and leave the
/// seller with an IOU the ledger refuses for a buyer that is gone.
///
/// A member that changes its mind calls the exit off with `Tx::Stay`
/// (`stay`), which is bonded: the request is free, and a request and a call
/// that were both free would be a free write a member could repeat without
/// end.
pub(super) fn exit(state: &mut State, member_id: MemberId, signers: &[Key]) -> Res<()> {
    crate::corridor::refuse_row(state, member_id)?;
    require_signed(state, member_id, signers)?;
    // **`Exit` is priced at zero because each act destroys its own
    // precondition.** Every zero on the bond schedule has to survive "how
    // many of these can one member force in an epoch?", and an `Exit` that
    // succeeded on an already-`Exited` row answered *unlimited*: measured,
    // 500 of 500 repeated `Exit`s accepted with the free allowance at zero
    // and `bond_headroom` at 0.00, each recording a replay id in
    // `applied_by_expiry` — which `root` hashes into the state root, so this
    // was unpriced growth of the replicated state by a member with no write
    // budget at all. `bond::admits` passed them too, so the mempool screen was
    // not the bound either.
    //
    // So the request succeeds only where no exit is pending, a second one
    // before it falls due is refused, the exit only where the row has not
    // left, and the only way back to a row with no exit pending is a bonded
    // `Stay`: two free acts per paid call-off at most. Every other free class
    // refuses its own second call (`RotateVeto` ET-ROT-003, `RotateFinalize`
    // ET-ROT-004, `MarkExpired` ET-CTR-002, `ForfeitBonds` ET-BND-002).
    //
    // `Suspended` is deliberately NOT refused here. Winding down under sanction
    // is the recovery path, and it is free for the reason the module note in
    // `bond` gives: a status a member cannot leave turns a recoverable failure
    // into an absorbing one. What a suspended member may do on the way out is
    // be paid for what it sells, repay in kind (`sale::repays`) and this,
    // giving up the negative debt it holds and may not spend.
    if member(state, member_id)?.status == MemberStatus::Exited {
        return Err(Error(ET_MEM_NOT_ACTIVE));
    }
    let Some(due) = member(state, member_id)?.exit_at else {
        let due = state.epoch.saturating_add(crate::sale::count::EXIT_DELAY_EPOCHS);
        member_mut(state, member_id)?.exit_at = Some(due);
        return Ok(());
    };
    if state.epoch < due {
        return Err(Error(ET_LIF_EXIT_NOT_DUE));
    }
    let m = member(state, member_id)?;
    if m.debt_out > state.params.dust_minor() || m.rep.open_default > state.params.dust_minor() {
        return Err(Error(ET_LIF_OUTSTANDING_DEBT));
    }
    if m.bond_enc() > state.params.dust_minor() {
        return Err(Error(ET_LIF_OUTSTANDING_BONDS));
    }
    // A balance is what the community owes this member for what it sold, and
    // the debts on the other side of it are still owed to the community:
    // leaving with it would leave them owed to nobody who is here. An active
    // member spends it first. **A suspended one may not spend it** (it may not
    // buy, `sale::purchase`), so it leaves by giving it up: the exit sweeps it
    // into the reserve below, as a corridor's close sweeps its row's
    // (`corridor::sweep_row`), and negative debts plus the reserve move not
    // at all.
    let gives_up = m.pos;
    if gives_up > 0 && m.status != MemberStatus::Suspended {
        return Err(Error(ET_LIF_HOLDS_BALANCE));
    }
    // A panel both parties named may still award against this member, or to
    // it, until its window closes and the sweep marks it done. Read off the
    // book's rows with panels: an `Exit` is free and a refused one may be
    // forgotten, so it must not cost every validator a walk of the book.
    let panel_names = |c: &Contract| {
        !c.arb_awarded && c.arb.as_ref().is_some_and(|a| a.debtor == member_id || a.creditor == member_id)
    };
    let named = match state.contracts.panel_rows() {
        Some(ids) => ids.filter_map(|id| state.contracts.get(&id)).any(|c| panel_names(c)),
        None => state.contracts.values().any(|c| panel_names(c)),
    };
    if named {
        return Err(Error(ET_LIF_OPEN_PANEL));
    }
    // The loss of a guaranteed row lands on its guarantor as a leg paid by
    // what it sells, and an exited row never sells: the leg would fall on the
    // levy and every holder. The guarantee goes when the row is paid, the
    // cover dropped or the loss landed; until then the guarantor stays. Read
    // off the rows that name a guarantor, as the panel check is.
    let guarantees = |c: &Contract| guaranteeing(c) == Some(member_id);
    let guarantor = match state.contracts.guarantor_rows() {
        Some(mut ids) => ids.any(|id| state.contracts.get(&id).is_some_and(|c| guarantees(c))),
        None => state.contracts.values().any(|c| guarantees(c)),
    };
    if guarantor {
        return Err(Error(ET_SED_GUARANTOR));
    }
    // Leaving the community and leaving the SEED MEMBER role are two acts, and
    // the second has a floor the first must not be able to jump. A member
    // walking out while credit still stands on their seed would break the
    // cut bound by exactly the §Stability route, through a transition that never
    // mentions seed at all.
    if state.seed_members.contains_key(&member_id) {
        return Err(Error(ET_SED_STILL_DECLARED));
    }
    // `exit` is UNILATERAL — no governance, no other party's signature —
    // which is exactly why it needs its own floor check rather than relying
    // on whatever governance does. Checked here, before any mutation begins
    // (this function's own validate-then-mutate discipline), so a refused
    // exit leaves state untouched rather than half-unwound.
    if state.validators.contains_key(&member_id) && (state.validators.len() as u64) <= state.params.min_validators {
        return Err(Error(ET_VAL_LAST_VALIDATOR));
    }
    // Unwind support listings in both directions.
    let listed: Vec<MemberId> = member(state, member_id)?.beneficiaries.keys().copied().collect();
    for b in listed {
        if let Ok(bm) = member_mut(state, b) {
            bm.supporters_of.remove(&member_id);
        }
    }
    let listers: Vec<MemberId> = member(state, member_id)?.supporters_of.iter().copied().collect();
    for l in listers {
        if let Ok(lm) = member_mut(state, l) {
            lm.beneficiaries.remove(&member_id);
        }
    }
    state.validators.remove(&member_id);
    // What a suspended member gives up, whole: the tally the levy owes it and
    // any IOU owed to it go as every exit's do (`sale::hand_back`,
    // `sale::receive`).
    if gives_up > 0 {
        let parts = crate::sale::spend_newest(state, member_id, gives_up)?;
        state.recovered = state.recovered.saturating_add(parts.iter().map(|&(_, a)| a).sum::<u64>());
    }
    // The stake graph is deliberately NOT swept. An edge records what a
    // creditor placed behind somebody, and an exiting member's departure does
    // not un-place it; decay is what retires standing, on the one schedule
    // that applies to everybody. Sweeping here would also hand any member a
    // way to erase the evidence of who backed them, on demand.
    let m = member_mut(state, member_id)?;
    m.beneficiaries.clear();
    m.supporters_of.clear();
    m.status = MemberStatus::Exited;
    m.suspended_at = None;
    m.exit_at = None;
    Ok(())
}

/// **Call off a pending exit** (`Tx::Stay`): the member stays, as if it had
/// never asked, and may be signed a pass again. Refused where no exit is
/// pending (`ET-LIF-006`), the signature asked first. Bonded as any write a
/// member makes on its own row, since the request it undoes was free.
pub(super) fn stay(state: &mut State, member_id: MemberId, signers: &[Key]) -> Res<()> {
    require_signed(state, member_id, signers)?;
    let m = member_mut(state, member_id)?;
    if m.exit_at.is_none() {
        return Err(Error(ET_LIF_NO_EXIT));
    }
    m.exit_at = None;
    Ok(())
}
