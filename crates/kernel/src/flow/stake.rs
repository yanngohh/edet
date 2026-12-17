//! Staking and decay: how a creditor places stake, and how stakes halve over time.
//! [`stake`] writes a directed stake within what the creditor may confer; [`decay`] halves
//! every stake by a ratio, floors the sub-unit part it carries, and never releases what an
//! obligation holds.

use super::{Committed, Edges, Remainders, Reservations, ReservedCursor, STAKE_SUB_UNITS};

#[cfg(test)]
thread_local! {
    /// Decays that rebuilt the parts map, that wrote it in place, and that
    /// emptied no stake (`decay`).
    pub(super) static DECAYS: std::cell::Cell<(u64, u64, u64)> = const { std::cell::Cell::new((0, 0, 0)) };
}

/// The least a seed member may reduce their seed to: the flow currently
/// drawn through them.
///
/// A withdrawal is decay applied to a source arc, and it takes the same floor
/// stakes take — the debt did not shrink because the seed member changed their
/// mind. Without it, withdrawing while credit stands on you breaks the cut
/// bound directly.
pub fn seed_floor(committed: &Committed, seed_member: usize) -> u64 {
    committed.get(&seed_member).copied().unwrap_or(0)
}

/// Record a settled obligation as stake.
///
/// `edge = max(edge, min(amount, creditor_capacity))`. Two properties carry
/// the security, and both are in this one line:
///
/// - **A peak, not a sum.** Repeating a cycle between the same pair raises
///   nothing, so a wash loop cannot accumulate however often it runs.
/// - **Capped by the creditor's own capacity.** A lender cannot confer more
///   standing than they hold. Between two accounts of zero capacity every
///   settlement stakes zero, so no amount of traffic between them creates an
///   edge.
///
/// This is why the measure is stake rather than volume: settlement takes two
/// signatures and no delivery, so volume is free to fabricate, while a stake
/// is capped by a quantity the fabricator had to earn.
///
/// Note the direction, and what it means: the edge runs creditor to debtor, so
/// standing is evidence of having OWED and paid. Selling earns none of it.
pub fn stake(edges: &mut Edges, creditor: usize, debtor: usize, amount: u64, conferrable: u64) {
    if creditor == debtor {
        return;
    }
    let staked = amount.min(conferrable);
    if staked == 0 {
        return;
    }
    let e = edges.entry((creditor, debtor)).or_insert(0);
    *e = (*e).max(staked);
}

/// Decay every edge by `num/den`, but never below its live reservation.
///
/// Standing should reflect present backing rather than history. The floor is
/// not a refinement: without it, decay silently releases collateral from under
/// obligations that are still outstanding, and free capacity reappears that
/// nothing is behind.
///
/// Declared seed does not decay. It is a standing promise rather than
/// evidence of a past trade, and it changes only when its seed member changes
/// it — down to [`seed_floor`].
///
/// `reserved` is the TOTAL, pooled flow included: a pooled arc carries live
/// credit exactly as a fixed hold does.
///
/// **Geometric at every size**, because the part below a minor unit is carried
/// (`parts`, [`Remainders`]) rather than floored away. Floored to whole minor
/// units each epoch, `w × 998 / 1000` is `w − 1` for every stake of 500 minor
/// units or less: a stake of 1.00 was gone in 100 epochs and one of 10.00 kept
/// 40% at the 346 epochs a stake of 1,000.00 took to halve, so the small first
/// trades a community starts from faded in weeks. Carried to a millionth of a
/// unit, every stake halves in 346 epochs at 0.998, the floor costing at most a
/// millionth an epoch. A stake decayed under its reservation stands at the
/// reservation, with nothing below it.
pub fn decay(edges: &mut Edges, parts: &mut Remainders, reserved: &Reservations, num: u64, den: u64) {
    if den == 0 || num >= den {
        return;
    }
    let mut held = ReservedCursor::new(reserved);
    // **The parts map is written where it changes**, read in one walk beside
    // the stakes: a part rewritten in place, and the parts that go (beside a
    // stake now standing whole, at its floor, or emptied, or beside no stake)
    // and the parts that come, each in key order. What it holds after is what
    // a map rebuilt from every surviving part holds; only the work differs.
    let mut gone: Vec<(usize, usize)> = Vec::new();
    let mut new: Vec<((usize, usize), u32)> = Vec::new();
    let mut emptied = false;
    {
        let mut part = parts.iter_mut().peekable();
        for (k, w) in edges.iter_mut() {
            let floor = held.at(*k);
            while let Some((&pk, _)) = part.next_if(|(pk, _)| **pk < *k) {
                gone.push(pk);
            }
            let slot = part.next_if(|(pk, _)| **pk == *k).map(|(_, p)| p);
            let below = slot.as_deref().copied().unwrap_or(0);
            let rest;
            (*w, rest) = decayed(*w, below, floor, num, den);
            emptied |= *w == 0;
            let stays = *w > 0 && rest > 0;
            match slot {
                Some(p) if stays => *p = rest,
                Some(_) => gone.push(*k),
                None if stays => new.push((*k, rest)),
                None => {}
            }
        }
        gone.extend(part.map(|(&pk, _)| pk));
    }
    #[cfg(test)]
    DECAYS.with(|d| {
        let (whole, in_place, kept) = d.get();
        let rebuilt = (gone.len() + new.len()).saturating_mul(PARTS_REBUILT_PAST) > parts.len();
        d.set((whole + rebuilt as u64, in_place + !rebuilt as u64, kept + !emptied as u64));
    });
    if (gone.len() + new.len()).saturating_mul(PARTS_REBUILT_PAST) > parts.len() {
        // Most of the map moves: rebuilt in one pass from what stays and what
        // comes, both in key order, as the map is built in bulk.
        let old = std::mem::take(parts);
        if old.is_empty() {
            *parts = new.into_iter().collect();
            return finish(edges, emptied);
        }
        let mut leave = gone.iter().peekable();
        let stay = old.into_iter().filter(|(k, _)| {
            while leave.next_if(|g| *g < k).is_some() {}
            leave.next_if(|g| *g == k).is_none()
        });
        let mut come = new.into_iter().peekable();
        let mut merged: Vec<((usize, usize), u32)> = Vec::new();
        for (k, p) in stay {
            while let Some(c) = come.next_if(|(ck, _)| *ck < k) {
                merged.push(c);
            }
            merged.push((k, p));
        }
        merged.extend(come);
        *parts = merged.into_iter().collect();
    } else {
        for k in &gone {
            parts.remove(k);
        }
        parts.extend(new);
    }
    finish(edges, emptied);
}

/// What decay leaves of the stakes: those it emptied dropped, and the walk
/// that would drop them skipped where none was.
fn finish(edges: &mut Edges, emptied: bool) {
    if emptied {
        edges.retain(|_, w| *w > 0);
    }
}

/// **One part changed in eight**: past it, the decay rebuilds the parts map
/// whole rather than writing each change where it falls. A cost and never a
/// rule; both leave the same map.
const PARTS_REBUILT_PAST: usize = 8;

/// **One stake decayed**: `(w · 10^6 + below) · num / den`, the stake and the
/// part below it carried to a millionth, standing at `floor` where that falls
/// under it (with nothing below), else at its whole units and the part below
/// them. The result is at most the stake, so the whole part fits back.
///
/// **In a `u64` wherever the product fits, in a `u128` otherwise**: the integer
/// quotient of one product either way, so the two answer the same to the bit
/// (`a_stake_decays_alike_on_either_side_of_the_wide_product`). The wide one
/// is a software division a step; the narrow one a hardware division and two
/// by a constant. With the governed `den` of 1,000 the product fits for every
/// stake below about 1.8 × 10^10 minor units. A floor whose sub-units pass a
/// `u64` is above every figure that fits one.
#[inline]
fn decayed(w: u64, below: u32, floor: u64, num: u64, den: u64) -> (u64, u32) {
    const SUB: u64 = STAKE_SUB_UNITS;
    let product = w
        .checked_mul(SUB)
        .and_then(|x| x.checked_add(below as u64))
        .and_then(|x| x.checked_mul(num));
    if let Some(product) = product {
        let exact = product / den;
        return match floor.checked_mul(SUB) {
            Some(f) if exact >= f => (exact / SUB, (exact % SUB) as u32),
            _ => (floor, 0),
        };
    }
    let sub = SUB as u128;
    let exact = (w as u128 * sub + below as u128) * num as u128 / den as u128;
    if exact < floor as u128 * sub {
        (floor, 0)
    } else {
        ((exact / sub) as u64, (exact % sub) as u32)
    }
}

/// Total reservation held, for the conservation invariant.
pub fn reserved_total(reserved: &Reservations) -> u64 {
    reserved.values().sum()
}

/// Total flow drawn through the seed members, which is the community's
/// outstanding covered credit. Every covered unit crosses exactly one seed
/// arc, so this is the figure invariant 2 conserves.
pub fn committed_total(committed: &Committed) -> u64 {
    committed.values().sum()
}
