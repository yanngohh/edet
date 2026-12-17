//! The windows a corridor keeps: which send numbers are handled, mirrored or
//! still to come, the days a corridor was entered, and the rate and unit
//! arithmetic the votes use.

use edet_kernel::constants as k;

use crate::errors::*;
use crate::state::State;
use crate::types::*;

use super::wire::WireMirrorStatus;
use super::MAX_CHAIN_ID_LEN;

// ----------------------------------------------------------------- window --

/// **The window**: whether `n` is at or past the watermark and short of
/// `next_mirror + k::CORRIDOR_WINDOW`, the numbers a mirror, a forward or a
/// refusal may take.
pub fn in_window(corridor: &Corridor, n: u64) -> bool {
    n >= corridor.next_mirror && n - corridor.next_mirror < k::CORRIDOR_WINDOW
}

/// Whether `n` is a number of the window this ledger has not handled: neither
/// mirrored (`handled`), forwarded (`forwards`) nor refused ahead of the
/// watermark (`refused`). What a mirror, a forward and a refusal require
/// (`ET-COR-003` otherwise).
pub fn unhandled(corridor: &Corridor, n: u64) -> bool {
    in_window(corridor, n)
        && !corridor.handled.contains_key(&n)
        && !corridor.refused.contains(&n)
        && !corridor.forwards.contains_key(&n)
}

/// **Whether `n` is a number the corridor is past**: below the watermark, or
/// mirrored, forwarded or refused ahead of it. What no later block mends, so
/// a node's ingress refuses it before anything is spent on it
/// (`screen_mirror`); a number past the window's far edge may yet come inside
/// it.
pub fn is_past(corridor: &Corridor, n: u64) -> bool {
    n < corridor.next_mirror
        || corridor.handled.contains_key(&n)
        || corridor.refused.contains(&n)
        || corridor.forwards.contains_key(&n)
}

/// **The numbers of the window this ledger has not handled, in order**: the
/// partner's line as this ledger sees it, at most `k::CORRIDOR_WINDOW` long.
/// What a node's service reads of the partner.
pub fn unhandled_numbers(corridor: &Corridor) -> Vec<u64> {
    (corridor.next_mirror..corridor.next_mirror.saturating_add(k::CORRIDOR_WINDOW))
        .filter(|&n| unhandled(corridor, n))
        .collect()
}

/// **How many numbers ahead of the watermark are handled already** while it
/// waits: the mirrored records, the refused marks and the forwards still
/// ahead of it (`/corridors`' `handled_ahead`).
pub fn handled_ahead(corridor: &Corridor) -> usize {
    corridor.handled.len() + corridor.refused.len() + corridor.forwards.range(corridor.next_mirror..).count()
}

/// **How this ledger handled the partner's number `n`**, as the mirror view
/// and the mirrors page serve it (`MirrorsPage`): `mirrored` where it holds
/// the record (a run below the watermark, a record ahead of it), `refused`
/// for a number below the watermark with none or marked refused ahead of it,
/// `pending` for the rest, inside the window or past it, and for a forward
/// still waiting on its onward send's word. One definition for the server
/// and the probes.
pub fn handling_of(corridor: &Corridor, n: u64) -> WireMirrorStatus {
    if corridor.forwards.contains_key(&n) {
        WireMirrorStatus::Pending
    } else if corridor.handled.contains_key(&n) {
        WireMirrorStatus::Mirrored
    } else if corridor.refused.contains(&n) {
        WireMirrorStatus::Refused
    } else if n < corridor.next_mirror {
        if mirrored_below(corridor, n) {
            WireMirrorStatus::Mirrored
        } else {
            WireMirrorStatus::Refused
        }
    } else {
        WireMirrorStatus::Pending
    }
}

/// **The calendar day number `n` entered the window** (`Corridor.entered`):
/// the day of the last run that starts at or below `n`. The refusal's wait
/// counts from the later of this and the send's own day.
pub fn entered_day(corridor: &Corridor, n: u64) -> u64 {
    entered_day_of(&corridor.entered, n)
}

/// `entered_day` over the runs as a node copied them off the ledger.
pub fn entered_day_of(entered: &[(u64, u64)], n: u64) -> u64 {
    entered.iter().rev().find(|&&(from, _)| from <= n).map_or(0, |&(_, day)| day)
}

/// **Whether `n`, below the watermark, was mirrored**: inside one of the runs
/// (`Corridor.mirrored`). A number below the watermark in no run reads as
/// refused (or as a forward still pending, `forwards`).
pub fn mirrored_below(corridor: &Corridor, n: u64) -> bool {
    let at = corridor.mirrored.partition_point(|&(from, _, _)| from <= n);
    at > 0 && corridor.mirrored[at - 1].1 >= n
}

/// **Fold `n` into the runs of mirrored numbers below the watermark**,
/// stamped `epoch`: extending the run it touches at either end, joining the
/// two it bridges, or a run of its own, the stamp the newest of what the run
/// then holds. Sorted and disjoint before, sorted and disjoint after.
pub(super) fn fold_mirrored(corridor: &mut Corridor, n: u64, epoch: u64) {
    let runs = &mut corridor.mirrored;
    let at = runs.partition_point(|&(from, _, _)| from <= n);
    // The run before `n`, if it reaches or touches it.
    if at > 0 {
        let (_, to, e) = &mut runs[at - 1];
        if *to >= n {
            *e = (*e).max(epoch);
            return;
        }
        if *to + 1 == n {
            *to = n;
            *e = (*e).max(epoch);
            // Joined to the run after, where that starts right past `n`.
            if at < runs.len() && runs[at].0 == n + 1 {
                let (_, to_next, e_next) = runs.remove(at);
                let (_, to, e) = &mut runs[at - 1];
                *to = to_next;
                *e = (*e).max(e_next);
            }
            return;
        }
    }
    // The run after, where it starts right past `n`.
    if at < runs.len() && runs[at].0 == n + 1 {
        let (from, _, e) = &mut runs[at];
        *from = n;
        *e = (*e).max(epoch);
        return;
    }
    runs.insert(at, (n, n, epoch));
}

/// **Move the watermark past the prefix handled whole**, on calendar day
/// `today`: every number from it that is mirrored, forwarded or refused is
/// passed — a mirrored record folding into the runs below the watermark, a
/// refused one dropping its mark (a number below the watermark with no record
/// reads as refused), a forward staying where it is until its onward send's
/// word — and the numbers that thereby entered the window, `[old + W, new +
/// W)`, are recorded as having entered today unless the last run is of today
/// (`Corridor.entered`); runs no number of the window reads any more are
/// dropped.
pub(super) fn advance(corridor: &mut Corridor, today: u64) {
    let from = corridor.next_mirror;
    let mut next = from;
    loop {
        if let Some(h) = corridor.handled.remove(&next) {
            fold_mirrored(corridor, next, h.epoch);
        } else if !corridor.refused.remove(&next) && !corridor.forwards.contains_key(&next) {
            break;
        }
        next += 1;
    }
    if next == from {
        return;
    }
    corridor.next_mirror = next;
    let entering = from.saturating_add(k::CORRIDOR_WINDOW);
    match corridor.entered.last() {
        Some(&(_, day)) if day == today => {}
        _ => corridor.entered.push((entering, today)),
    }
    while corridor.entered.len() > 1 && corridor.entered[1].0 <= next {
        corridor.entered.remove(0);
    }
}

// ------------------------------------------------------------------ rates --

/// **A rate of one to one** (`Corridor.rate_ppb`): one of this ledger's minor
/// units per one of the partner's, in billionths. What the opening writes.
pub const RATE_ONE_PPB: u64 = 1_000_000_000;

/// **The highest rate a `CorridorRate` vote may set**, 2^40 billionths: about
/// 1,100 of this ledger's units per one of the partner's. A dial with a range,
/// as every governed figure has one; the rate moves past it only as either
/// side's unit does.
pub const MAX_RATE_PPB: u64 = 1 << 40;

/// **What a mirror of the partner's `amount_minor` pays here**: the amount at
/// `rate_ppb`, floored to a minor unit, `floor(amount × rate / 10^9)`, formed
/// in `u128` so no amount and rate the ledger holds can overflow it. The
/// caller asks whether it books (above dust, at most `k::MAX_AMOUNT_MINOR`).
pub fn priced(rate_ppb: u64, amount_minor: u64) -> u128 {
    amount_minor as u128 * rate_ppb as u128 / RATE_ONE_PPB as u128
}

/// **The rate once the partner's unit moved from `from` to `to`**:
/// `floor(rate × from / to)` in `u128`, since a partner that re-denominates by
/// π multiplies its `v_base` by π and our units per its unit divide by π.
/// `None` where it would be nothing or past a `u64`.
pub fn rerated(rate_ppb: u64, from: u64, to: u64) -> Option<u64> {
    if to == 0 {
        return None;
    }
    let rate = rate_ppb as u128 * from as u128 / to as u128;
    u64::try_from(rate).ok().filter(|&r| r >= 1)
}

/// **Is a step of the partner's unit from `from` to `to` one a
/// re-denomination could make?** Both figures are the partner's `v_base`
/// floored to minor units (`State::to_minor`), so each stands for a `v_base`
/// within one minor unit above it, and the step holds where some pair of such
/// `v_base` has a factor inside `k::REDENOM_BAND_LO..=REDENOM_BAND_HI`, the band
/// a re-denomination is held to (`ET-GOV-006`): `(to + 1) / from` at least the
/// lower edge and `to / (from + 1)` at most the upper, two IEEE divisions and
/// two comparisons, so no transcendental runs on the commit path. A
/// re-denomination the partner's ledger accepts is therefore never refused at
/// either edge for the flooring, the slack being one minor unit of `to` over
/// `from`. The partner's own ledger refuses a re-denomination outside the band,
/// so a unit that moved further in one step is not one the partner made, and
/// the rate does not follow it. `false` for a `from` of nothing.
pub fn unit_step_holds(from: u64, to: u64) -> bool {
    from != 0
        && (to as f64 + 1.0) / from as f64 >= k::REDENOM_BAND_LO
        && to as f64 / (from as f64 + 1.0) <= k::REDENOM_BAND_HI
}

/// Would a `CorridorRate` of `value` stay within a factor of
/// `k::DIAL_STEP_FACTOR` of the rate in force, either way? The horizon's step
/// (`ET-GOV-012`), for the same reason: a rate moved to the end of its range in
/// one vote reprices every payment across before the next vote can undo it.
pub fn rate_step_holds(in_force: u64, value: u64) -> bool {
    let (f, now, to) = (k::DIAL_STEP_FACTOR, in_force as f64, value as f64);
    to <= now * f && to * f >= now
}

// ------------------------------------------------------------------ routes --

/// A chain id as it can stand in a URL path without escaping: alphanumerics and
/// `-` `_` `.` `~`. The path a corridor's evidence names is
/// `/corridor/<chain id>/...` byte for byte, signed as sent, so an id that
/// needs an escape could not be read, attested and verified alike on both
/// ledgers.
pub fn path_safe(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~'))
}

/// **Whether a route can stand**, from this chain across the corridor to
/// `partner`: at most `k::MAX_ROUTE_HOPS` chains, each path-safe and under
/// `MAX_CHAIN_ID_LEN`, all distinct, none this chain or the partner
/// (`ET-COR-016`). Asked where a send is made and at every hub for the rest
/// of the route, as this chain's own: a route this check refuses can never
/// be carried, so a hub refuses it at once.
pub fn route_holds(state: &State, partner: &str, route: &[String]) -> Res<()> {
    let refused = Error(ET_COR_ROUTE);
    if route.len() > k::MAX_ROUTE_HOPS {
        return Err(refused);
    }
    for (i, hop) in route.iter().enumerate() {
        if hop.len() > MAX_CHAIN_ID_LEN
            || !path_safe(hop)
            || *hop == state.chain_id
            || hop == partner
            || route[..i].contains(hop)
        {
            return Err(refused);
        }
    }
    Ok(())
}

#[cfg(test)]
mod runs {
    use super::*;
    use std::collections::BTreeMap;

    fn corridor(mirrored: Vec<(u64, u64, u64)>) -> Corridor {
        Corridor {
            row: 0,
            status: CorridorStatus::Open,
            partner_set: vec![([1u8; 32], 1)],
            partner_height: 0,
            recorded_epoch: 0,
            rate_ppb: RATE_ONE_PPB,
            partner_unit: 1,
            unit_height: 0,
            rate_cooldown_until: 0,
            forwarding: false,
            next_send: 0,
            in_flight: BTreeMap::new(),
            waiting: BTreeMap::new(),
            next_mirror: 100,
            refused: Default::default(),
            entered: vec![(0, 0)],
            handled: BTreeMap::new(),
            mirrored,
            forwards: BTreeMap::new(),
        }
    }

    /// **The runs stay sorted and disjoint under every fold**: extending at
    /// either end, bridging two, a run of its own, and a number already held
    /// only moves the stamp. Mutation that bites: drop the bridging branch.
    #[test]
    fn folding_keeps_the_runs_sorted_disjoint_and_stamped_newest() {
        let mut c = corridor(vec![(0, 4, 10), (6, 6, 11), (9, 12, 12)]);
        fold_mirrored(&mut c, 5, 20);
        assert_eq!(c.mirrored, vec![(0, 6, 20), (9, 12, 12)], "5 bridges the two runs");
        fold_mirrored(&mut c, 8, 5);
        assert_eq!(c.mirrored, vec![(0, 6, 20), (8, 12, 12)], "8 extends a run at its start");
        fold_mirrored(&mut c, 7, 30);
        assert_eq!(c.mirrored, vec![(0, 12, 30)], "7 bridges again");
        fold_mirrored(&mut c, 20, 1);
        assert_eq!(c.mirrored, vec![(0, 12, 30), (20, 20, 1)], "20 is a run of its own");
        fold_mirrored(&mut c, 3, 40);
        assert_eq!(c.mirrored, vec![(0, 12, 40), (20, 20, 1)], "a number held moves the stamp alone");
        fold_mirrored(&mut c, 13, 2);
        assert_eq!(c.mirrored, vec![(0, 13, 40), (20, 20, 1)], "13 extends a run at its end");
        for n in [0, 5, 13, 20] {
            assert!(mirrored_below(&c, n), "{n} is mirrored");
        }
        for n in [14, 19, 21] {
            assert!(!mirrored_below(&c, n), "{n} is not");
        }
    }
}
