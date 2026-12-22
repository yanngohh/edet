//! **The count: a purchase made with no node answering signs one, and it
//! orders the member's offline promises among themselves.**
//!
//! A purchase made with a node answering signs nothing of it and draws cover
//! as any purchase does, first come. A purchase made with none is co-signed by
//! a seller that checked the buyer's pass, and carries `OfflineTerms`: the
//! epoch of that pass and a stretch `(lo, hi]` of the buyer's count, the
//! running total of cover it has promised offline, in minor units, from where
//! its wallet stands as far as the part it expects covered. The ledger
//! records each stretch it books inside its cover window (`Member.count`),
//! and such a purchase draws cover in the order of its buyer's count, not in
//! the order the purchases arrive:
//!
//! ```text
//! cover = min(r, free(lo, hi], (room − held(lo))⁺)
//! ```
//!
//! `r` is what the netting and the buyer's balance leave, `free` the part of
//! the stretch no recorded stretch claims, `room` what the buyer's capacity
//! carries once the seller's receipt has released what it pays down
//! (`covered_after_release`), and `held(lo)` the part of the count between the
//! settled floor and `lo` that nothing recorded claims: what the member's
//! earlier offline promises, not yet ordered, may still need. So the seller
//! promised first keeps the cover whichever purchase reaches the ledger
//! first, a stretch signed as an IOU from the start (`lo == hi`) stays one,
//! and a part of the count two stretches claim is drawn once, by the first to
//! be booked, the rest of the later an IOU. **Nobody is sanctioned**: the
//! count settles an overlap and that is all. Between members, and against
//! the buyer's own purchases made online, cover stays first come: a buyer
//! may spend online the cover an offline seller expected, and that seller is
//! left an IOU.
//!
//! **The cover window** (`Params::cover_window_epochs`, governed, never
//! shorter than the longest pass life): an offline purchase ordered within
//! it of its pass's epoch draws cover as above; ordered after it, it is
//! booked as an IOU with no cover and claims nothing of the count. A purchase
//! may still be booked so until its own window closes, at most
//! `OFFLINE_WINDOW_EPOCHS` past its pass's epoch.
//!
//! **The settled floor** (`floor_now`) is the end of the highest recorded
//! stretch whose cover window has passed. Its invariant: **for a single
//! device that signs its stretches in the order of its count, each from
//! above both the ledger's top and its own promises still inside their
//! windows, every point of the count below the floor that no recorded
//! stretch claims belongs to a promise past its cover window.** A stretch
//! lies below a recorded one only if it was signed first, under a pass read
//! no later, and so its window closed no later. What the count holds back
//! for an unarrived promise is therefore released once the window of a
//! promise above it that reached the ledger has passed, and the wallet that
//! signs its next stretch from the ledger's top once none of its own is
//! inside its window holds back nothing for a promise whose window has
//! passed. A stretch that starts below the floor is booked as an IOU with no
//! cover and claims nothing: another device's, or a restored wallet's, under
//! a pass read before the stretch that settled it was booked.
//!
//! **What is kept, and for how long.** Above the settled floor, each recorded
//! stretch and the epoch of its pass; pieces whose passes were read in one
//! checkpoint and that meet are kept as one (`CHECKPOINT_EPOCHS`). The floor
//! moves at the member's own offline purchases only, so a count nobody
//! writes is read as it stands.
//!
//! **The ledger verifies no pass**: it reads the epoch an offline purchase
//! says its pass was read at, bounds the purchase's window by it, dates the
//! cover window from it, and books a purchase whose buyer a vote suspended
//! after that epoch as an IOU with no cover rather than refusing it, so the
//! seller keeps its claim.

use edet_kernel::constants as k;

use crate::apply::member;
use crate::errors::*;
use crate::state::State;
use crate::types::*;

/// **The highest point a count may reach**, in minor units: `2^62`, past
/// which a stretch is refused (`ET-CNT-001`). Far above any total of cover a
/// member promises offline, and far enough below `u64::MAX` that no sum of
/// two counts the ledger reads overflows.
pub const MAX_COUNT: u64 = 1 << 62;

/// **The longest window an offline purchase carries**, in epochs, counted
/// from the epoch of its pass: the longest window any transaction carries
/// (`k::MAX_TX_LIFETIME_EPOCHS`). A pass is read at or before the epoch the
/// ledger stands at, so such a window never ends further ahead than a
/// transaction's may, and no node refuses the purchase for arriving early.
/// Kernel bounds, never a live dial.
pub const OFFLINE_WINDOW_EPOCHS: u64 = k::MAX_TX_LIFETIME_EPOCHS;

/// **How long an exit waits after its request**, in epochs: the longest
/// window an offline purchase carries, and one epoch (`apply::exit`). A pass
/// read before the request was ordered names an epoch at or before the
/// request's, so every offline purchase it carries is ordered, or past its
/// window, by the epoch before this delay ends, and the second `Exit` finds
/// it booked. The same wait keeps a row found empty seated
/// (`apply::retire_empty_rows`). Kernel bounds, never a live dial.
pub const EXIT_DELAY_EPOCHS: u64 = OFFLINE_WINDOW_EPOCHS + 1;

/// **The epochs of one checkpoint**: recorded pieces that meet, whose passes
/// were read in one checkpoint, are kept as one stretch, stamped with the
/// later pass's epoch, so an honest wallet's run of purchases is one entry
/// per checkpoint rather than one per purchase. A merged stretch settles up
/// to a checkpoint later than its oldest piece would have.
pub const CHECKPOINT_EPOCHS: u64 = 8;

/// **What a stretch claims of its member's count**, read dry: the floor the
/// count settles to now, what of the count below the stretch nothing
/// recorded claims (`held`), and what of the stretch nothing recorded claims
/// (`free`).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Claim {
    pub stretch: Stretch,
    pub pass_epoch: u64,
    pub floor: u64,
    pub held: u64,
    pub free: u64,
}

/// **The refusals an offline purchase's terms meet on their own**, reading
/// nothing of any member: a stretch that starts past its end, is longer than
/// the purchase `amount`, or reaches past `MAX_COUNT` (`ET-CNT-001`); a pass
/// read at an epoch past today's, a window that ends past
/// `OFFLINE_WINDOW_EPOCHS` after the pass, a term no debt could be booked
/// under, or arbiters named (`ET-CNT-004`). A purchase made with a node
/// answering meets none. An amount the purchase cannot book (`None`) is
/// refused next, for what it is (`ET-CTR-004`).
///
/// **An offline purchase names no panel.** A panel is read off its arbiters'
/// rows when the purchase is booked, and a seller with no node answering can
/// read none of them, nor know they will still be seated then; so a
/// purchase made with no node answering carries no arbitration terms, and its
/// buyer has no arbitration remedy on it.
///
/// **An offline purchase names a term**, inside the bounds a booked debt
/// meets (`Params.min_maturity_epochs` to `k::MAX_HORIZON_EPOCHS`), whatever
/// the netting and the buyer's balance would pay when it was signed: what
/// they pay when it is ordered is the buyer's to move after the pass, and a
/// purchase with no term that then books anything is refused
/// (`cover::term_refusal`). With a term the rest is booked, an IOU at worst,
/// so the seller's claim stands on nothing the buyer does after its pass. A
/// repayment in kind made offline names one too, which it never reads.
pub(crate) fn screen(
    state: &State,
    offline: Option<OfflineTerms>,
    names_a_panel: bool,
    amount: Option<u64>,
    maturity_epochs: u64,
    not_after: u64,
) -> Res<()> {
    let Some(o) = offline else { return Ok(()) };
    let s = o.stretch;
    if s.lo > s.hi || amount.is_some_and(|a| s.len() > a) || s.hi > MAX_COUNT {
        return Err(Error(ET_CNT_BAD_STRETCH));
    }
    if names_a_panel
        || o.pass_epoch > state.epoch
        || not_after > o.pass_epoch.saturating_add(OFFLINE_WINDOW_EPOCHS)
        || !(state.params.min_maturity_epochs.max(1)..=k::MAX_HORIZON_EPOCHS).contains(&maturity_epochs)
    {
        return Err(Error(ET_CNT_OFFLINE));
    }
    Ok(())
}

/// **Whether an offline purchase under a pass read at `pass_epoch` is still
/// inside its cover window**: ordered no later than the cover window past
/// that epoch (`Params::cover_window_epochs`).
pub fn within_cover_window(state: &State, pass_epoch: u64) -> bool {
    state.epoch <= pass_epoch.saturating_add(state.params.cover_window_epochs())
}

/// **The floor `count` settles to now**: the end of the highest recorded
/// stretch whose cover window has passed, or the floor it holds. Below it,
/// a single device's promises that no recorded stretch claims are all past
/// their windows (the module note), so nothing there is held back.
fn floor_now(state: &State, count: &Count) -> u64 {
    count
        .stretches
        .values()
        .rev()
        .find(|r| !within_cover_window(state, r.pass_epoch))
        .map_or(count.settled, |r| r.hi.max(count.settled))
}

/// **Where a member's count stands now**, in minor units, read for its own
/// wallet and for its pass, never by a rule: the floor the count settles to
/// now (`floor`), the highest point the ledger has recorded (`top`, where an
/// honest single device's next stretch starts when none of its own promises
/// is inside its cover window), and what of the count between the two no
/// recorded stretch claims (`held`): the member's own offline promises not
/// yet ordered, which a stretch from `top` may not draw the cover of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Figures {
    pub floor: u64,
    pub top: u64,
    pub held: u64,
}

impl Figures {
    /// The figures of `count` as the ledger stands.
    pub fn of(state: &State, count: &Count) -> Figures {
        let floor = floor_now(state, count);
        let top = count.top().max(floor);
        Figures { floor, top, held: count.held(floor, top) }
    }

    /// **The ceiling of the count**: `top` and what a stretch signed from it
    /// would draw at most of `capacity` (the raw cut into the member, minor
    /// units) once `held` is set aside, rounded down to eighths of its power
    /// of two (`round_down`), never past `MAX_COUNT`. A stretch signed from
    /// `top` to no further than this, and ordered inside its cover window, is
    /// covered as far as the capacity it finds then, less only what was
    /// drawn since by other members and by the member's own purchases made
    /// online.
    pub fn ceiling(&self, capacity: u64) -> u64 {
        self.top
            .saturating_add(round_down(capacity.saturating_sub(self.held)))
            .min(MAX_COUNT)
    }
}

/// **`x` rounded down to eighths of its power of two**: its four highest
/// significant bits kept and the rest cleared, so the figure loses less than
/// an eighth of itself and moves only where `x` crosses one of sixteen steps
/// per doubling. A pass states the ceiling's allowance this way: validators
/// a few heights apart, reading capacities that moved a little, sign the same
/// bytes unless one crossed a step.
pub fn round_down(x: u64) -> u64 {
    if x < 16 {
        return x;
    }
    let shift = 63 - x.leading_zeros() - 3;
    x >> shift << shift
}

/// **What an offline purchase's terms claim of `count`**, or `None` where
/// they claim nothing: the purchase is ordered past its cover window, or its
/// stretch starts below the floor the count settles to now. Either is booked
/// as an IOU with no cover; neither is a refusal. Asked of a buyer that
/// signed the purchase: it reads the buyer's own count.
pub(crate) fn claim(state: &State, count: &Count, terms: OfflineTerms) -> Option<Claim> {
    if !within_cover_window(state, terms.pass_epoch) {
        return None;
    }
    let floor = floor_now(state, count);
    let Stretch { lo, hi } = terms.stretch;
    if lo < floor {
        return None;
    }
    Some(Claim {
        stretch: terms.stretch,
        pass_epoch: terms.pass_epoch,
        floor,
        held: count.held(floor, lo),
        free: count.free(lo, hi),
    })
}

/// **The claim an offline purchase's terms make on `id`'s count**: `None`
/// for a party with no row, which never buys offline (`ET-CNT-004` first).
pub(crate) fn claim_of(state: &State, id: Option<MemberId>, terms: OfflineTerms) -> Res<Option<Claim>> {
    match id {
        Some(id) => Ok(claim(state, &member(state, id)?.count, terms)),
        None => Ok(None),
    }
}

/// **`count` with `claim` recorded**: the floor moved to where it settles,
/// what lies below it dropped, and each piece of the stretch no recorded
/// stretch claims recorded with its pass's epoch, joined to a neighbour it
/// meets whose pass was read in the same checkpoint.
fn recorded(count: &Count, claim: &Claim) -> Count {
    let mut stretches = count.stretches.clone();
    let mut next = Count { settled: claim.floor, stretches: stretches.split_off(&claim.floor) };
    let Stretch { lo, hi } = claim.stretch;
    let mut pieces: Vec<(u64, u64)> = Vec::new();
    let mut at = lo;
    let start = next
        .stretches
        .range(..=lo)
        .next_back()
        .filter(|(_, r)| r.hi > lo)
        .map_or(lo, |(&a, _)| a);
    for (&a, r) in next.stretches.range(start..hi) {
        if a > at {
            pieces.push((at, a));
        }
        at = at.max(r.hi);
    }
    if at < hi {
        pieces.push((at, hi));
    }
    for (a, b) in pieces {
        join(&mut next, a, b, claim.pass_epoch);
    }
    next
}

/// Record `(lo, hi]` under a pass read at `pass_epoch`, joined to a neighbour
/// it meets whose pass was read in the same checkpoint.
fn join(count: &mut Count, lo: u64, hi: u64, pass_epoch: u64) {
    let bucket = pass_epoch / CHECKPOINT_EPOCHS;
    let (mut lo, mut hi, mut stamp) = (lo, hi, pass_epoch);
    if let Some((&a, &r)) = count.stretches.range(..lo).next_back() {
        if r.hi == lo && r.pass_epoch / CHECKPOINT_EPOCHS == bucket {
            count.stretches.remove(&a);
            lo = a;
            stamp = stamp.max(r.pass_epoch);
        }
    }
    if let Some(&r) = count.stretches.get(&hi) {
        if r.pass_epoch / CHECKPOINT_EPOCHS == bucket {
            count.stretches.remove(&hi);
            hi = r.hi;
            stamp = stamp.max(r.pass_epoch);
        }
    }
    count.stretches.insert(lo, Recorded { hi, pass_epoch: stamp });
}

/// **Record `claim` on `id`'s count**: one write of the member's row, made
/// only where the count moves.
pub(crate) fn record(state: &mut State, id: MemberId, claim: &Claim) -> Res<()> {
    let current = &member(state, id)?.count;
    let next = recorded(current, claim);
    if &next != current {
        crate::apply::member_mut(state, id)?.count = next;
    }
    Ok(())
}

/// **Whether `id` is a buyer the community's vote suspended after the pass
/// `offline` names was read**: a purchase it signed under that pass is booked
/// as an IOU with no cover rather than refused, so its seller keeps its
/// claim. Asked once the buyer's signature has been.
pub(crate) fn suspended_after_pass(state: &State, id: MemberId, offline: Option<OfflineTerms>) -> bool {
    let Some(o) = offline else { return false };
    state
        .members
        .get(&id)
        .is_some_and(|m| m.status == MemberStatus::Suspended && m.suspended_at.is_some_and(|at| o.pass_epoch <= at))
}
