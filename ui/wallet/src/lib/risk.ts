/**
 * The advisory risk score, client side.
 *
 *   confidence = B / (B + K·V_base)
 *   headroom   = max(0, (B − Debt) / B)
 *   λ_b        = ½ + ½·min(1, D_out / D_in)
 *   R          = 1 − confidence · headroom · λ_b
 *
 * where `B` is the member's BACKING — the capacity they can still draw plus the
 * covered credit they carry that the seed still stands behind
 * (`MemberSummary.backing`).
 *
 * Mirrors `crates/kernel/src/risk.rs` term for term (the tests pin the same
 * fixtures the kernel asserts, so the two cannot drift). Consensus enforces
 * the cut bound; this score is advisory — it is what the wallet's acceptance
 * policy reads to decide accept / hold / reject on an incoming request, which
 * is exactly why a client scoring differently from the kernel would be
 * automating a decision the protocol never described.
 *
 * **Backing, never the residual capacity.** `capacity` answers "how much
 * more", so it has the member's own covered debt taken off already, and a
 * headroom of `(Cap − Debt)/Cap` took that debt off twice: a member who had
 * drawn 40% of their covered capacity scored 0.87 and was declined by machine.
 *
 * It reads only quantities this model produces. A trust mass `τ` and a
 * governor brake `g` went with the trust-fixed-point machinery, and a score
 * whose inputs the node no longer served scored every request `NaN`, so the
 * wallet held everything. Fail-safe, and still broken. Backing carries what
 * `τ` was reaching for and carries it better, because it is a cut rather than
 * a fixed point: it cannot be raised by minting identities or by trading with
 * oneself.
 */

import type { MemberSummary, ParamsView } from './api';

/**
 * Confidence: what the community has actually put behind this account, on a
 * scale set by `K·V_base` rather than by a bare constant — so it survives
 * re-denomination unchanged, where `B/(B+K)` would silently re-price every
 * score in the community the first time the unit changed.
 *
 * Zero backing gives zero confidence, so a fresh key scores maximum risk.
 * That says the community has said NOTHING about this account — not that
 * something is known against it — which is why `decideBand` holds a cold start
 * for a human instead of auto-declining it.
 */
export function confidence(backing: number, k: number, vBase: number): number {
    const scale = Math.max(0, k * vBase);
    if (!(backing > 0)) return 0;
    const denom = backing + scale;
    if (!(denom > 0)) return 0;
    return Math.min(1, Math.max(0, backing / denom));
}

/** Free headroom as a fraction: max(0, (backing − debt)/backing), zero when
 *  backing is. Backing, not the residual capacity, which already has the
 *  member's covered debt taken off. */
export function headroom(backing: number, debt: number): number {
    if (!(backing > 0)) return 0;
    return Math.min(1, Math.max(0, (backing - debt) / backing));
}

/** Debt-velocity factor λ_b; 1 when nothing was acquired this window (a pure
 *  accumulator is discounted to ½). */
export function lambdaB(dIn: number, dOut: number): number {
    if (!(dIn > 0)) return 1;
    return 0.5 + 0.5 * Math.min(1, dOut / dIn);
}

/** R = 1 − confidence · headroom · λ_b, clamped to [0, 1]. Nothing brakes the
 *  headroom — a cut is its own ceiling — so it is what is left of the member's
 *  own backing and nothing else. */
export function riskScore(conf: number, headroom: number, lambda: number): number {
    const c = Math.min(1, Math.max(0, conf));
    const h = Math.min(1, Math.max(0, headroom));
    const l = Math.min(1, Math.max(0, lambda));
    return Math.min(1, Math.max(0, 1 - c * h * l));
}

/** The risk inputs a member row carries (all served by /members). */
export interface RiskInputs {
    /** `MemberSummary.backing` — never `capacity`. */
    backing: number;
    debt: number;
    d_in: number;
    d_out: number;
}

/** Score a member as the party who would take on the debt. */
export function memberRisk(m: RiskInputs, riskK: number, vBase: number): number {
    return riskScore(confidence(m.backing, riskK, vBase), headroom(m.backing, m.debt), lambdaB(m.d_in, m.d_out));
}

/**
 * **A rounded row, read at the bound that makes it riskier.**
 *
 * With `SealAmounts` on, a node serves another member's amounts rounded UP to
 * a power of two (`edet_kernel::bucket::pow2_bucket`), so a served `b` means
 * the true figure lies in `(b/2, b]` (and a served 0 is exactly 0). Scored as
 * served, a bucket overstates backing by up to half and the rule would sign on
 * a confidence nobody has. So the quantities that LOWER risk are taken at their
 * floor — backing and repayments at half — and the ones that raise it at their
 * ceiling, which is the bucket itself: debt and acquisitions as served.
 *
 * An exact row (the viewer's own, or any row for a validator) passes through.
 */
export function conservativeInputs(m: RiskInputs, rounded: boolean): RiskInputs {
    if (!rounded) return m;
    return { backing: m.backing / 2, debt: m.debt, d_in: m.d_in, d_out: m.d_out / 2 };
}

/** K, the reference constant of the score — a governed parameter. The
 *  fallback mirrors the kernel genesis value (kernel::constants::RISK_K) and
 *  is used only until /params has answered once. */
export const RISK_K_FALLBACK = 0.75;
/** V_base, the denomination the score's scale is expressed in. Mirrors
 *  `kernel::constants::BASE_CAPACITY`, and likewise only a fallback. */
export const V_BASE_FALLBACK = 1000;

export function riskK(params: ParamsView | null): number {
    const v = params?.governed.find((p) => p.key === 'RiskK')?.value;
    return typeof v === 'number' && Number.isFinite(v) && v > 0 ? v : RISK_K_FALLBACK;
}

export function vBase(params: ParamsView | null): number {
    const v = params?.v_base;
    return typeof v === 'number' && Number.isFinite(v) && v > 0 ? v : V_BASE_FALLBACK;
}

/**
 * The risk inputs of a member row, or null when any is absent.
 *
 * Absent is not zero: an anonymous read omits every one of these, and a list
 * view omits `backing` beside every `capacity` it could not afford to compute.
 * A missing input reads as "unknown", never as a manufactured score — and a
 * row without `backing` in particular is never scored off `capacity` instead,
 * which is the double-counted reading the score exists not to make.
 */
export function riskInputsOf(m: MemberSummary | null | undefined): RiskInputs | null {
    if (!m) return null;
    if (m.backing === undefined || m.debt === undefined || m.d_in === undefined || m.d_out === undefined) {
        return null;
    }
    return { backing: m.backing, debt: m.debt, d_in: m.d_in, d_out: m.d_out };
}

/** Convenience: score a member row straight off the members list, or null
 *  when there is no row or any input is absent (`riskInputsOf`). `rounded`
 *  says the row's amounts are pow2-rounded for this viewer, and scores them
 *  at the conservative bound (`conservativeInputs`). */
export function riskOf(
    m: MemberSummary | null | undefined,
    params: ParamsView | null,
    rounded = false,
): number | null {
    const inputs = riskInputsOf(m);
    if (inputs === null) return null;
    return memberRisk(conservativeInputs(inputs, rounded), riskK(params), vBase(params));
}
