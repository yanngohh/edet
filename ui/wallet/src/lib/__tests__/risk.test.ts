/**
 * The client's risk score must mirror `crates/kernel/src/risk.rs` term for
 * term. These fixtures are the same ones the kernel asserts, so the two cannot
 * drift — and drift here is not cosmetic: the wallet's acceptance policy reads
 * this score to decide what to sign without asking, so a client scoring
 * differently from the kernel automates a decision the protocol never made.
 */
import { describe, expect, it } from 'vitest';

import {
    confidence,
    conservativeInputs,
    headroom,
    lambdaB,
    memberRisk,
    riskInputsOf,
    riskOf,
    riskScore,
    V_BASE_FALLBACK,
} from '../risk';

const K = 0.75;
const V = V_BASE_FALLBACK;

describe('the score mirrors the kernel', () => {
    it('gives maximum risk to an account nobody has backed', () => {
        expect(memberRisk({ backing: 0, debt: 0, d_in: 0, d_out: 0 }, K, V)).toBe(1);
    });

    /// The property the client's cold-start rule exists for: the score cannot
    /// tell "nothing is known" from "everything is spoken for".
    it('cannot tell a fresh key from a fully drawn ceiling', () => {
        const fresh = memberRisk({ backing: 0, debt: 0, d_in: 0, d_out: 0 }, K, V);
        const drawn = memberRisk({ backing: 5000, debt: 5000, d_in: 0, d_out: 0 }, K, V);
        expect(fresh).toBe(drawn);
    });

    it('scores a well-backed, unencumbered member low', () => {
        expect(memberRisk({ backing: 50_000, debt: 0, d_in: 0, d_out: 0 }, K, V)).toBeLessThan(0.05);
    });

    it('lowers risk as backing rises — backing is what confidence reads', () => {
        const modest = memberRisk({ backing: 2_500, debt: 0, d_in: 0, d_out: 0 }, K, V);
        const ample = memberRisk({ backing: 25_000, debt: 0, d_in: 0, d_out: 0 }, K, V);
        expect(ample).toBeLessThan(modest);
    });

    /// A default does not release the flow it committed and the debt stands,
    /// so the defaulter's headroom closes and the score follows with no term
    /// of its own.
    it('raises risk for an unreleased default without a term for it', () => {
        const clear = memberRisk({ backing: 2_500, debt: 0, d_in: 0, d_out: 0 }, K, V);
        const defaulted = memberRisk({ backing: 2_500, debt: 2_400, d_in: 0, d_out: 0 }, K, V);
        expect(defaulted).toBeGreaterThan(clear);
    });

    it('discounts a pure accumulator', () => {
        expect(lambdaB(100, 0)).toBe(0.5);
        expect(lambdaB(100, 100)).toBe(1);
        expect(lambdaB(0, 0)).toBe(1);
    });

    /// The scale is K·V_base, so a re-denomination leaves every score
    /// unchanged. A bare Cap/(Cap+K) would re-price the whole community's risk
    /// the first time the unit changed — silently, as a change of unit.
    it('survives a re-denomination unchanged', () => {
        const pi = 100;
        const before = memberRisk({ backing: 2_500, debt: 500, d_in: 10, d_out: 5 }, K, V);
        const after = memberRisk(
            { backing: 2_500 * pi, debt: 500 * pi, d_in: 10 * pi, d_out: 5 * pi },
            K,
            V * pi,
        );
        expect(after).toBeCloseTo(before, 12);
    });
});

describe('the pieces', () => {
    it('clamps confidence and returns zero without backing', () => {
        expect(confidence(0, K, V)).toBe(0);
        expect(confidence(-5, K, V)).toBe(0);
        expect(confidence(1e12, K, V)).toBeLessThanOrEqual(1);
    });

    it('clamps headroom and returns zero without backing', () => {
        expect(headroom(0, 0)).toBe(0);
        expect(headroom(100, 150)).toBe(0);
        expect(headroom(100, 25)).toBeCloseTo(0.75, 12);
    });

    it('clamps the assembled score into [0, 1]', () => {
        expect(riskScore(2, 2, 2)).toBe(0);
        expect(riskScore(-1, -1, -1)).toBe(1);
    });
});

describe('riskOf', () => {
    /// Authenticated reads: an unauthenticated caller gets NO risk
    /// fields at all. A missing input must read as "unknown" and never as a
    /// manufactured zero-risk score, or an anonymous read would score every
    /// stranger as safe.
    it('returns null when the row omits its risk fields', () => {
        expect(riskOf({ id: 1, backing: 10, debt: 0 } as never, null)).toBeNull();
        // A row that carries capacity and no backing — a node that did not
        // compute it, or one predating the field — is unknown, and never
        // scored off capacity instead.
        expect(riskOf({ id: 1, capacity: 2_500, debt: 0, d_in: 0, d_out: 0 } as never, null)).toBeNull();
        expect(riskOf(null, null)).toBeNull();
        expect(riskOf(undefined, null)).toBeNull();
    });

    it('scores a complete row', () => {
        const r = riskOf({ id: 1, backing: 2_500, debt: 0, d_in: 0, d_out: 0 } as never, null);
        expect(r).not.toBeNull();
        expect(r as number).toBeGreaterThan(0);
        expect(r as number).toBeLessThan(1);
    });
});

/**
 * **Backing, never the residual capacity.** The residual has the member's own
 * covered debt taken off already, so a headroom of `(Cap − Debt)/Cap` took that
 * debt off twice — the defect `crates/kernel/src/risk.rs` records, measured as
 * a member who had drawn 40% of their covered capacity being declined by
 * machine.
 */
describe('the score reads backing', () => {
    it('does not count covered debt twice', () => {
        // Backing 5,000, of which 2,000 is already drawn as covered debt: the
        // residual capacity the node serves beside it is 3,000.
        const backing = 5_000;
        const debt = 2_000;
        const onBacking = memberRisk({ backing, debt, d_in: 0, d_out: 0 }, K, V);
        const onResidual = memberRisk({ backing: backing - debt, debt, d_in: 0, d_out: 0 }, K, V);
        expect(onBacking).toBeLessThan(onResidual);
        // Headroom is the undrawn share of the backing: 60%, not a third.
        expect(headroom(backing, debt)).toBeCloseTo(0.6, 12);
    });

    it('reads a served row by its backing field', () => {
        const row = { id: 1, capacity: 3_000, backing: 5_000, debt: 2_000, d_in: 0, d_out: 0 } as never;
        expect(riskInputsOf(row)).toEqual({ backing: 5_000, debt: 2_000, d_in: 0, d_out: 0 });
        expect(riskOf(row, null)).toBeCloseTo(memberRisk({ backing: 5_000, debt: 2_000, d_in: 0, d_out: 0 }, K, V), 12);
    });
});

/**
 * **A rounded row is read at the bound that makes it riskier.** A served
 * pow2 bucket `b` means the true figure is in `(b/2, b]`: backing and
 * repayments are taken at their floor, debt and acquisitions at the bucket.
 */
describe('a rounded row', () => {
    const served = { backing: 4_096, debt: 512, d_in: 128, d_out: 128 };

    it('passes an exact row through untouched', () => {
        expect(conservativeInputs(served, false)).toEqual(served);
    });

    it('halves what lowers risk and keeps what raises it', () => {
        expect(conservativeInputs(served, true)).toEqual({ backing: 2_048, debt: 512, d_in: 128, d_out: 64 });
    });

    it('never scores a rounded row safer than the same row read exactly', () => {
        const row = { id: 1, ...served } as never;
        expect(riskOf(row, null, true)!).toBeGreaterThan(riskOf(row, null, false)!);
    });

    it('keeps a zero a zero', () => {
        const zero = { backing: 0, debt: 0, d_in: 0, d_out: 0 };
        expect(conservativeInputs(zero, true)).toEqual(zero);
    });
});
