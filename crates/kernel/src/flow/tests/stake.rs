//! Tests of staking and decay: decay never releases live collateral, and every stake halves
//! in the same epochs whatever its size.

use crate::flow::queries::capacity_of;
use crate::flow::reserve::release;
use crate::flow::stake::{decay, reserved_total, DECAYS};
use crate::flow::{reserve, Committed, Edges, Remainders, Reservations, ReservedCursor, STAKE_SUB_UNITS};

use super::{back, founded, Rng, SEED};

#[test]
fn decay_never_releases_live_collateral() {
    let (mut e, seeds) = founded(6);
    let (mut r, mut c) = (Reservations::new(), Committed::new());
    let (n, debtor) = (60, 10);
    back(&mut e, &seeds, 0, debtor, n);
    let held = reserve(&e, &mut r, &mut c, &seeds, debtor, n, 2000).expect("within the cut");
    let mut free_before = capacity_of(&e, &r, &c, &seeds, debtor, n);
    assert_eq!(free_before, 500);
    let mut parts = Remainders::new();
    for _ in 0..24 {
        decay(&mut e, &mut parts, &r, 977, 1000);
        let free = capacity_of(&e, &r, &c, &seeds, debtor, n);
        assert_eq!(reserved_total(&r), 2000, "an outstanding obligation keeps its collateral");
        assert!(free <= free_before, "free capacity may only shrink under decay");
        assert_eq!(e[&(0, debtor)], free + 2000, "the stake is its reservation plus what is free");
        free_before = free;
    }
    assert_eq!(e[&(0, debtor)], 2000);
    release(&mut r, &mut c, &held);
    assert_eq!(capacity_of(&e, &r, &c, &seeds, debtor, n), 2000);
}

#[test]
fn a_fully_reserved_stake_does_not_decay_at_all() {
    let (mut e, seeds) = founded(6);
    let (mut r, mut c) = (Reservations::new(), Committed::new());
    let (n, debtor) = (60, 10);
    back(&mut e, &seeds, 0, debtor, n);
    assert!(reserve(&e, &mut r, &mut c, &seeds, debtor, n, SEED).is_some());
    let mut parts = Remainders::new();
    for _ in 0..50 {
        decay(&mut e, &mut parts, &r, 977, 1000);
    }
    assert!(parts.is_empty(), "a stake held at its reservation carries nothing below it");
    assert_eq!(e[&(0, debtor)], SEED);
    assert_eq!(capacity_of(&e, &r, &c, &seeds, debtor, n), 0);
}

/// **Every stake halves in the same epochs, whatever its size.** At the
/// genesis 998 per 1,000 a stake halves in ln 2 / -ln 0.998, 346.2 epochs:
/// 1.00, 10.00, 100.00 and 1,000.00, the part below a minor unit carried,
/// each carry half or less from epoch 347, and the reading every query
/// takes, floored to a whole minor unit, reaches half no sooner than a
/// unit's rounding allows (epoch 337 for 1.00). Floored to whole minor
/// units each epoch, `w x 998 / 1000` is `w - 1` for every stake of 500
/// units or less: 1.00 read half at epoch 50 and was gone at 100, and
/// 10.00 read 40% at 346.
///
/// Mutation that bites: drop the carried part in `decay` (floor `w x num /
/// den` on the minor unit); 1.00 halves at epoch 50.
#[test]
fn every_stake_halves_in_the_same_epochs_whatever_its_size() {
    let sub = STAKE_SUB_UNITS as u128;
    for w in [100u64, 1_000, 10_000, 100_000] {
        let mut e: Edges = [((0, 1), w)].into();
        let mut parts = Remainders::new();
        let carried = |e: &Edges, parts: &Remainders| {
            e.get(&(0, 1))
                .map_or(0, |&now| now as u128 * sub + parts.get(&(0, 1)).copied().unwrap_or(0) as u128)
        };
        let (mut t, mut read_half) = (0u64, None);
        while carried(&e, &parts) * 2 > w as u128 * sub {
            decay(&mut e, &mut parts, &Reservations::new(), 998, 1000);
            t += 1;
            if read_half.is_none() && e.get(&(0, 1)).is_none_or(|&now| now * 2 <= w) {
                read_half = Some(t);
            }
        }
        assert!((346..=347).contains(&t), "a stake of {w} carried half at epoch {t}");
        let read_half = read_half.unwrap_or(t);
        let unit = 1.0 / (w as f64 * 0.5 * -(0.998f64).ln());
        assert!(read_half as f64 >= 346.2 - unit - 1.0, "a stake of {w} read half at {read_half}");
        assert!(parts.keys().all(|k| e.contains_key(k)), "a part only below a stake that is there");
    }
}

/// **Decay as the tree computed it before its `u64` path**, frozen: the
/// function copied whole, renamed and nothing else. What the probes below
/// hold today's decay to.
fn frozen_decay(edges: &mut Edges, parts: &mut Remainders, reserved: &Reservations, num: u64, den: u64) {
    if den == 0 || num >= den {
        return;
    }
    let sub = STAKE_SUB_UNITS as u128;
    let mut held = ReservedCursor::new(reserved);
    let old = std::mem::take(parts);
    let mut part = old.iter().peekable();
    let mut kept: Vec<((usize, usize), u32)> = Vec::new();
    for (k, w) in edges.iter_mut() {
        let floor = held.at(*k);
        while part.peek().is_some_and(|(&pk, _)| pk < *k) {
            part.next();
        }
        let below = match part.peek() {
            Some((&pk, &p)) if pk == *k => p as u128,
            _ => 0,
        };
        // u128 so a large stake times the sub-units and the numerator cannot
        // wrap; the result is at most the stake, so the whole part fits back.
        let exact = (*w as u128 * sub + below) * num as u128 / den as u128;
        if exact < floor as u128 * sub {
            *w = floor;
        } else {
            *w = (exact / sub) as u64;
            let rest = (exact % sub) as u32;
            if *w > 0 && rest > 0 {
                kept.push((*k, rest));
            }
        }
    }
    *parts = kept.into_iter().collect();
    edges.retain(|_, w| *w > 0);
}

/// **A stake decays alike on either side of the wide product**: the `u64`
/// path and the `u128` one answer the same stake and part, to the bit, at
/// every stake from nothing to the largest a `u64` holds, at and around
/// the stake where `(w · 10^6 + below) · num` stops fitting a `u64`, at
/// every part from nothing to a unit less one, with floors under, at, over
/// and far over what the stake decays to, for the governed denominator
/// and for others. Both paths must be taken many times, or the comparison
/// says nothing.
///
/// Mutations that bite: multiply with `wrapping_mul` in `decayed` (a
/// product past a `u64` wraps into a small stake); stand a stake at its
/// floor only where the decayed figure is strictly below the floor's
/// sub-units less one.
#[test]
fn a_stake_decays_alike_on_either_side_of_the_wide_product() {
    let mut rng = Rng(0x3C6E_F372_FE94_F82B);
    let (mut narrow, mut wide) = (0u64, 0u64);
    for round in 0..200_000u64 {
        let den = match round % 4 {
            0 | 1 => 1_000,
            2 => 1 + rng.below(1_000_000),
            // Past 2^44 the wide product itself overflows, as it did.
            _ => 1 + rng.next() % (1 << 44),
        };
        let num = match rng.below(4) {
            0 => den - 1,
            1 => 0,
            _ => rng.next() % den,
        };
        let below = match rng.below(4) {
            0 => 0,
            1 => (STAKE_SUB_UNITS - 1) as u32,
            _ => rng.below(STAKE_SUB_UNITS) as u32,
        };
        // The largest stake whose product fits, for this numerator.
        let edge = u64::MAX
            .checked_div(num)
            .map_or(u64::MAX, |q| q.saturating_sub(below as u64) / STAKE_SUB_UNITS);
        let w = match rng.below(6) {
            0 => edge.saturating_add(rng.below(5)).saturating_sub(2),
            1 => u64::MAX - rng.below(3),
            2 => rng.below(3),
            3 => rng.next(),
            _ => rng.below(edge.saturating_add(2).max(1)),
        };
        let fits = w
            .checked_mul(STAKE_SUB_UNITS)
            .and_then(|x| x.checked_add(below as u64))
            .and_then(|x| x.checked_mul(num))
            .is_some();
        let stands = ((w as u128 * STAKE_SUB_UNITS as u128 + below as u128) * num as u128
            / den as u128
            / STAKE_SUB_UNITS as u128) as u64;
        let floor = match rng.below(6) {
            0 => 0,
            1 => stands,
            2 => stands.saturating_add(1),
            3 => stands.saturating_sub(1),
            4 => u64::MAX - rng.below(3),
            _ => rng.next() % w.saturating_add(1),
        };
        let key = (0usize, 1usize);
        let mut e: Edges = [(key, w)].into();
        let mut parts: Remainders = if below > 0 { [(key, below)].into() } else { Remainders::new() };
        let reserved: Reservations = if floor > 0 { [(key, floor)].into() } else { Reservations::new() };
        let (mut fe, mut fp) = (e.clone(), parts.clone());
        frozen_decay(&mut fe, &mut fp, &reserved, num, den);
        if w > 0 {
            decay(&mut e, &mut parts, &reserved, num, den);
            assert_eq!((&e, &parts), (&fe, &fp), "w {w}, part {below}, floor {floor}, {num}/{den}");
        }
        narrow += fits as u64;
        wide += !fits as u64;
    }
    assert!(narrow > 50_000 && wide > 50_000, "{narrow} decayed narrow, {wide} wide");
}

/// **The whole decay is the frozen decay's**: over random stake graphs,
/// parts (one beside no stake now and then), and reservations under, at
/// and over their stakes, decayed for thirty epochs at random rates, the
/// stakes, their parts and which stakes are gone are what the frozen decay
/// leaves, epoch after epoch. The epochs must rebuild the parts map and
/// write it in place, and empty stakes and not, or it says little.
///
/// Mutations that bite: leave a part that goes in place (drop the `gone`
/// push for a slot that does not stay), or keep it when the map is
/// rebuilt; skip the stakes' `retain` always.
#[test]
fn the_decay_leaves_what_the_frozen_decay_leaves() {
    let mut rng = Rng(0xA54F_F53A_5F1D_36F1);
    let mut emptied = 0u32;
    let before = DECAYS.with(|d| d.get());
    for _ in 0..300 {
        let n = 2 + rng.below(30) as usize;
        let mut e = Edges::new();
        for _ in 0..rng.below(6 * n as u64) {
            let (c, d) = (rng.below(n as u64) as usize, rng.below(n as u64) as usize);
            let w = match rng.below(4) {
                0 => 1 + rng.below(3),
                1 => rng.next() >> rng.below(64),
                _ => 1 + rng.below(100_000),
            };
            if c != d && w > 0 {
                e.insert((c, d), w);
            }
        }
        let mut parts = Remainders::new();
        let mut reserved = Reservations::new();
        // Now and then a part beside no stake, which the decay drops.
        if rng.below(4) == 0 {
            parts.insert((n, n + 1), 1 + rng.below(STAKE_SUB_UNITS - 1) as u32);
        }
        for (&k, &w) in &e {
            if rng.below(2) == 0 {
                parts.insert(k, 1 + rng.below(STAKE_SUB_UNITS - 1) as u32);
            }
            if rng.below(3) == 0 {
                reserved.insert(k, rng.below(w.saturating_add(2)).max(1));
            }
        }
        let (mut fe, mut fp) = (e.clone(), parts.clone());
        let (num, den) = if rng.below(2) == 0 { (998, 1_000) } else { (rng.below(1_000), 1_000) };
        for epoch in 0..30 {
            let before = fe.len();
            frozen_decay(&mut fe, &mut fp, &reserved, num, den);
            decay(&mut e, &mut parts, &reserved, num, den);
            assert_eq!((&e, &parts), (&fe, &fp), "epoch {epoch} at {num}/{den}");
            emptied += (fe.len() < before) as u32;
        }
    }
    assert!(emptied > 100, "only {emptied} epochs emptied a stake");
    let (whole, in_place, kept) = DECAYS.with(|d| d.get());
    let (whole, in_place, kept) = (whole - before.0, in_place - before.1, kept - before.2);
    assert!(whole > 300 && in_place > 300 && kept > 300, "{whole} rebuilt, {in_place} in place, {kept} emptied none");
}
