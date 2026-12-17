//! The grid amounts sit on: the minor-unit conversions at the boundary,
//! and the rounded-down re-denomination arithmetic.

use edet_kernel::constants as k;
use edet_kernel::flow;

use super::State;

/// How close to a whole minor unit a product has to land before
/// [`State::to_minor`] reads it as that unit rather than as the unit below.
///
/// Sized between the two things it has to separate, and there are eleven
/// orders of magnitude between them: an f64 round-trip artefact is one ulp,
/// relative 2⁻⁵³ ≈ 1.1e-16, while the nearest thing an amount can be to a
/// boundary and still mean the unit below is half a unit, relative 0.5/u.
/// Anything in that gap works; 1e-9 is far enough above the noise to survive a
/// few arithmetic steps and far enough below half a unit to never move a real
/// amount.
const MINOR_SNAP: f64 = 1e-9;

/// Re-denominate one minor-unit quantity, rounded DOWN.
///
/// Down, not nearest, at every boundary into the capacity path: rounding up
/// would let a reservation claim a unit of standing no stake actually carries,
/// and the cut bound is an inequality that must never be crossed by rounding.
pub(super) fn scale_minor(v: u64, pi: f64) -> u64 {
    if !pi.is_finite() || pi <= 0.0 {
        return 0;
    }
    ((v as f64) * pi).floor().max(0.0) as u64
}

/// Re-denominate one stake and the part below it (`flow::Remainders`), as one
/// quantity, rounded DOWN to a millionth of the unit. The product is formed in
/// sub-units by one IEEE multiplication, as `scale_minor` forms a minor unit's,
/// and a stake never ends below what `scale_minor` alone would leave it.
pub(super) fn scale_stake(w: u64, part: u32, pi: f64) -> (u64, u32) {
    if !pi.is_finite() || pi <= 0.0 {
        return (0, 0);
    }
    let sub = flow::STAKE_SUB_UNITS;
    let exact = (w as f64) * (sub as f64) + part as f64;
    let scaled = (exact * pi).floor().max(0.0);
    let whole = (scaled / sub as f64).floor();
    let floor = scale_minor(w, pi);
    if whole >= u64::MAX as f64 {
        return (u64::MAX, 0);
    }
    let w2 = whole as u64;
    if w2 < floor {
        return (floor, 0);
    }
    let rest = (scaled - whole * sub as f64).floor().clamp(0.0, (sub - 1) as f64) as u32;
    (w2, rest)
}

/// Divide `target` among `items` in proportion to their amounts out of
/// `total`, exactly: the floors first, then the remainder a unit at a time by
/// largest fraction, the key breaking a tie.
pub(super) fn divide<K: Copy + Ord>(items: &[(K, u128)], target: u128, total: u128) -> Vec<(K, u128)> {
    if total == 0 {
        return items.iter().map(|&(k, _)| (k, 0)).collect();
    }
    let mut out: Vec<(K, u128)> = Vec::with_capacity(items.len());
    let mut rest: Vec<(u128, K, usize)> = Vec::with_capacity(items.len());
    let mut given: u128 = 0;
    for (i, &(k, a)) in items.iter().enumerate() {
        let exact = a * target;
        let q = exact / total;
        out.push((k, q));
        given += q;
        rest.push((exact % total, k, i));
    }
    rest.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    for &(_, _, i) in rest.iter().take((target - given) as usize) {
        out[i].1 += 1;
    }
    out
}

impl State {
    /// Minor units for a denomination amount, rounded DOWN — with the floor
    /// taken on the QUANTITY, never on an f64 artefact of it.
    ///
    /// Down, not nearest, at every boundary into the capacity path: rounding
    /// up would let a reservation claim a unit of standing that no stake
    /// actually carries, and the cut bound is an inequality that must never be
    /// crossed by rounding. That half is unchanged, and the snap below never
    /// touches it — a genuine 0.289 is a third of a unit clear of any boundary
    /// and still floors to 28.
    ///
    /// What a plain `floor` got wrong is the other half. `x * MINOR` is not the
    /// real product but the nearest double to it, and for **6.5% of minor
    /// values — 16% in the 2400–2500 band a realistic seed sits in** —
    /// `from_minor(u) * MINOR` lands one ulp BELOW `u`, so the floor takes a
    /// whole unit off a quantity that was exact to begin with.
    /// `to_minor(from_minor(29))` was 28.
    ///
    /// That is not a conservative rounding, it is a wrong answer, and it is
    /// wrong in the one direction that halts a chain: a stake capped one unit
    /// under what the creditor may confer, and §Verification invariant 1
    /// comparing the drawn flow against a cut one unit under the real one. A
    /// fully drawn community whose cut is one of those values fails its own
    /// audit, on ordinary traffic and with nothing wrong.
    ///
    /// So: snap to the nearest unit when the product is within a relative 1e-9
    /// of it, floor otherwise. `round` and `floor` are exact IEEE operations,
    /// so this stays a function of the bits and §Implementation is untouched.
    ///
    /// **This function is the BOUNDARY, and it is crossed once.** Amounts are
    /// `u64` minor units everywhere in state, so the round trip this corrects
    /// happens where a transaction's payload enters `apply` and where a view
    /// leaves `serve` — and nowhere in between. A quantity that crosses here
    /// twice is a defect: the ledger's own arithmetic never leaves the
    /// integers, which is what lets §Verification ask for exact equality
    /// instead of a tolerance.
    ///
    /// **It CLAMPS at both ends, and a clamp is not a refusal.** A NaN and a
    /// negative floor to zero, and the closing `as` cast saturates, so a finite
    /// `1e300` is `u64::MAX` minor units. Neither is a rounding of what the
    /// signer wrote, so neither may be booked: the bottom is refused by
    /// `to_minor(x) == 0` at every call site, and the top by
    /// [`State::amount_representable`], asked BEFORE this function at every
    /// ingress that books what it names — or, in `declare_seed`, by the
    /// comparison against the book that follows the conversion, which a
    /// clamped value cannot pass.
    pub fn to_minor(x: f64) -> u64 {
        if !x.is_finite() || x <= 0.0 {
            return 0;
        }
        let scaled = x * k::MINOR;
        let nearest = scaled.round();
        if nearest >= 0.0 && (scaled - nearest).abs() <= MINOR_SNAP * nearest.max(1.0) {
            return nearest as u64;
        }
        scaled.floor() as u64
    }

    /// Denomination amount for minor units. Exactly inverted by
    /// [`State::to_minor`] — see there for why that had to be made true.
    pub fn from_minor(u: u64) -> f64 {
        u as f64 / k::MINOR
    }

    /// Whether a wire amount may be booked at all: finite, non-negative, and
    /// at or under `MAX_AMOUNT_MINOR` once it is on the grid.
    ///
    /// **Asked BEFORE [`State::to_minor`], because `to_minor` clamps in both
    /// directions and a clamp is not a refusal.** Above the ceiling the cast
    /// saturates, so the conversion itself can no longer tell an amount from
    /// the largest number there is — which is why the test is stated on the
    /// conversion's OUTPUT and applied at the ingress, where refusing is still
    /// possible.
    ///
    /// It does not appear in §Verification, and must not: `rescale` at the top
    /// of the re-denomination band legitimately carries a ceiling-sized amount
    /// past it, and an audit clause here would halt a chain on a lawful
    /// re-denomination. This is an ingress bound on what a payload may name,
    /// not a property of the book.
    pub fn amount_representable(x: f64) -> bool {
        x.is_finite() && x >= 0.0 && Self::to_minor(x) <= k::MAX_AMOUNT_MINOR
    }
}
