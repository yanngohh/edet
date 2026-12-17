//! The advisory risk score. Consensus enforces the cut bound; this score only
//! drives client accept / hold / reject presentation.
//!
//! It is mirrored term for term by `ui/wallet/src/lib/risk.ts`, and the two must not
//! drift: the wallet's acceptance policy reads it to decide what to sign
//! without asking, so a client scoring differently from the kernel would be
//! automating a decision the protocol never described.
//!
//! It reads only quantities this model produces. A score built on a trust mass
//! `τ` and a governor brake `g` reads inputs no node serves, so every request
//! scores `NaN` and the wallet holds everything — fail-safe, and still broken.
//!
//! What it reads instead, where `B` is the member's BACKING — the capacity
//! they can still draw plus the covered credit they carry that the seed still
//! stands behind (`State::backing`):
//!
//! ```text
//! confidence = B / (B + K·V_base)        how much the community has said
//! headroom   = max(0, (B − Debt) / B)    how much of that is unspoken for
//! λ          = ½ + ½·min(1, D_out / D_in)  a pure accumulator is discounted
//! R          = 1 − confidence · headroom · λ
//! ```
//!
//! **Backing, never the residual capacity.** A bound on outstanding credit is
//! stated against what the community stands behind a member altogether
//! (§Standing, "which one a sentence means"): the residual has the member's own
//! covered debt subtracted already, so scoring `(Cap − Debt)/Cap` on it took
//! that debt off twice — measured, a member who had drawn 40% of their covered
//! capacity scored 0.87 and was declined automatically, and at half they scored
//! 1.00, where the same member read on their backing scores 0.71 and 0.76.
//!
//! Backing carries what `τ` was reaching for and carries it better, because
//! it is a cut rather than a fixed point: it cannot be raised by minting
//! identities or by trading with oneself.
//!
//! An open default has no term of its own. A default does not release the
//! flow it committed, and the debt stands: the defaulted piece counts in the
//! debt, and in backing only while the seed still stands behind it, until a
//! payment on its leg lifts it. So a defaulter's `B − Debt` is its capacity
//! less its uncovered debts and less what a paid leg lifted: the score is 1.00
//! for a defaulter with no standing beyond the arcs its default holds, and
//! below it only where its capacity elsewhere exceeds those, beside which the
//! wallet reads the open default itself (`autosign.ts`: no covered lane, no
//! cold start).

/// Confidence: what the community has actually put behind this account, on a
/// scale set by `K·V_base` rather than by a bare constant.
///
/// `K` is dimensionless and governed, `V_base` is the denomination, so the
/// ratio survives re-denomination unchanged — which a bare `Cap/(Cap+K)` would
/// not, since it would silently re-price every score the first time `rescale`
/// ran.
///
/// Zero backing gives zero confidence, so a fresh key scores maximum risk.
/// That is correct and must not be read as an accusation: it says the
/// community has said nothing about this account, which is exactly the
/// cold-start case a client should HOLD for a human rather than auto-decline.
pub fn confidence(backing: f64, k: f64, v_base: f64) -> f64 {
    let scale = (k * v_base).max(0.0);
    if backing <= 0.0 {
        return 0.0;
    }
    if backing + scale <= 0.0 {
        return 0.0;
    }
    (backing / (backing + scale)).clamp(0.0, 1.0)
}

/// Free headroom as a fraction: `max(0, (backing − debt)/backing)`, zero when
/// backing is. Backing, not the residual capacity: the residual already has the
/// member's covered debt taken off, and taking `debt` off it again counts that
/// debt twice.
pub fn headroom(backing: f64, debt: f64) -> f64 {
    if backing > 0.0 {
        ((backing - debt) / backing).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// Debt-velocity factor λ_b = ½ + ½·min(1, out/in); 1 when nothing was
/// acquired this window (a pure accumulator is discounted to ½).
pub fn lambda_b(d_in: f64, d_out: f64) -> f64 {
    if d_in > 0.0 {
        0.5 + 0.5 * (d_out / d_in).min(1.0)
    } else {
        1.0
    }
}

/// R = 1 − confidence · headroom · λ_b, clamped to [0, 1].
pub fn risk_score(confidence: f64, headroom: f64, lambda: f64) -> f64 {
    (1.0 - confidence.clamp(0.0, 1.0) * headroom.clamp(0.0, 1.0) * lambda.clamp(0.0, 1.0)).clamp(0.0, 1.0)
}

/// The whole score for one member, from the figures a view serves: `backing`
/// is the served `backing` (`State::backing`), never the residual `capacity`.
pub fn member_risk(backing: f64, debt: f64, d_in: f64, d_out: f64, k: f64, v_base: f64) -> f64 {
    risk_score(confidence(backing, k, v_base), headroom(backing, debt), lambda_b(d_in, d_out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::constants::{BASE_CAPACITY, RISK_K};

    #[test]
    fn no_capacity_means_maximum_risk() {
        assert_eq!(member_risk(0.0, 0.0, 0.0, 0.0, RISK_K, BASE_CAPACITY), 1.0);
    }

    /// And that is a statement about ignorance, not about evidence: it is the
    /// same score a well-backed member at their ceiling gets, which is why the
    /// client holds a cold start rather than declining it.
    #[test]
    fn a_fresh_key_and_a_drawn_ceiling_are_indistinguishable_to_the_score() {
        let fresh = member_risk(0.0, 0.0, 0.0, 0.0, RISK_K, BASE_CAPACITY);
        let drawn = member_risk(5000.0, 5000.0, 0.0, 0.0, RISK_K, BASE_CAPACITY);
        assert_eq!(fresh, drawn, "the score cannot tell them apart, so the client must not either");
    }

    #[test]
    fn well_backed_and_clear_scores_low() {
        let r = member_risk(50_000.0, 0.0, 0.0, 0.0, RISK_K, BASE_CAPACITY);
        assert!(r < 0.05, "r = {r}");
    }

    /// Backing is what confidence reads, so being backed MORE lowers risk —
    /// carried by a cut, which cannot be manufactured.
    #[test]
    fn more_backing_lowers_risk() {
        let k = RISK_K;
        let modest = member_risk(2_500.0, 0.0, 0.0, 0.0, k, BASE_CAPACITY);
        let ample = member_risk(25_000.0, 0.0, 0.0, 0.0, k, BASE_CAPACITY);
        assert!(ample < modest, "{ample} vs {modest}");
    }

    /// A default does not release the flow it committed and the debt stands,
    /// so a defaulter's headroom closes and the score follows with no term of
    /// its own.
    #[test]
    fn an_unreleased_default_raises_risk_without_a_term_for_it() {
        let clear = member_risk(2_500.0, 0.0, 0.0, 0.0, RISK_K, BASE_CAPACITY);
        let defaulted = member_risk(2_500.0, 2_400.0, 0.0, 0.0, RISK_K, BASE_CAPACITY);
        assert!(defaulted > clear);
    }

    #[test]
    fn accumulator_discount() {
        assert_eq!(lambda_b(100.0, 0.0), 0.5);
        assert_eq!(lambda_b(100.0, 100.0), 1.0);
        assert_eq!(lambda_b(0.0, 0.0), 1.0);
    }

    /// The scale is `K·V_base`, so a re-denomination leaves every score
    /// unchanged. A bare `Cap/(Cap+K)` would re-price the whole community's
    /// risk the first time `rescale` ran, silently, as a change of unit.
    #[test]
    fn the_score_survives_a_redenomination() {
        let pi = 100.0;
        let before = member_risk(2_500.0, 500.0, 10.0, 5.0, RISK_K, BASE_CAPACITY);
        let after = member_risk(2_500.0 * pi, 500.0 * pi, 10.0 * pi, 5.0 * pi, RISK_K, BASE_CAPACITY * pi);
        assert!((before - after).abs() < 1e-12, "{before} vs {after}");
    }
}
