/**
 * A score of 1.00 means two opposite things — nothing is known, or everything
 * is spoken for — and the wallet names each instead of showing the figure
 * (`lib/riskLabel.ts`); an open default above dust is named "in default"
 * whatever the score. Presentation only: these fixtures score through
 * `risk.ts` unchanged, and the label must land exactly where the score is at
 * its ceiling for one of those two reasons, or on a default, and nowhere else.
 *
 * Mutation that bites: test the default after the ceiling (every defaulter
 * with headroom keeps its figure, and one at its ceiling reads "at their
 * limit").
 */
import { describe, expect, it } from 'vitest';

import { conservativeInputs, memberRisk, V_BASE_FALLBACK, type RiskInputs } from '../risk';
import { riskLabel, riskLabelText } from '../riskLabel';

const K = 0.75;
const V = V_BASE_FALLBACK;
const DUST = 0.01;

const row = (over: Partial<RiskInputs> = {}): RiskInputs => ({ backing: 0, debt: 0, d_in: 0, d_out: 0, ...over });
const label = (r: RiskInputs, openDefault?: number) => riskLabel(r, memberRisk(r, K, V), openDefault, DUST);

describe('riskLabel', () => {
    it('names a fresh key "no history yet", where the score reads 1.00', () => {
        const fresh = row();
        expect(memberRisk(fresh, K, V)).toBe(1);
        expect(label(fresh)).toBe('no-history');
    });

    it('names a key nobody backs "no history yet" even while it owes IOUs', () => {
        expect(label(row({ debt: 40 }))).toBe('no-history');
    });

    it('names a seed member for their declaration, never as a stranger', () => {
        // A founder's backing excludes their own seed: the score reads 1.00.
        const founder = row();
        expect(memberRisk(founder, K, V)).toBe(1);
        expect(riskLabel(founder, memberRisk(founder, K, V), 0, DUST, 1250)).toBe('seed-member');
        expect(riskLabel(founder, memberRisk(founder, K, V), 0, DUST, 0)).toBe('no-history');
        // An open default is a record, seed or not.
        expect(riskLabel(founder, memberRisk(founder, K, V), 5, DUST, 1250)).toBe('in-default');
        expect(riskLabelText('seed-member', (k, o) => o?.default ?? k)).toBe('bound by their own seed');
    });

    it('names a member drawn to their ceiling "at their limit"', () => {
        const drawn = row({ backing: 5000, debt: 5000 });
        expect(memberRisk(drawn, K, V)).toBe(1);
        expect(label(drawn)).toBe('at-limit');
        expect(label(row({ backing: 5000, debt: 6000 }))).toBe('at-limit');
    });

    it('shows the figure for a member with headroom left', () => {
        const partly = row({ backing: 5000, debt: 4000 });
        expect(memberRisk(partly, K, V)).toBeLessThan(1);
        expect(label(partly)).toBeNull();
        expect(label(row({ backing: 50_000 }))).toBeNull();
    });

    /**
     * **An open default is named, whatever its backing or headroom**: a
     * defaulter nobody backs is no newcomer, one at its ceiling is not merely
     * at it, and one with standing elsewhere scores low beside the debt it
     * left unpaid. At dust it is no default.
     */
    it('names a member in default "in default", whatever its backing or headroom', () => {
        expect(label(row(), 25)).toBe('in-default');
        expect(label(row({ backing: 600, debt: 600 }), 600)).toBe('in-default');
        const elsewhere = row({ backing: 50_000, debt: 600 });
        expect(memberRisk(elsewhere, K, V)).toBeLessThan(0.05);
        expect(label(elsewhere, 600)).toBe('in-default');
        expect(riskLabel(null, null, 600, DUST)).toBe('in-default');
        expect(label(row(), DUST)).toBe('no-history');
        expect(label(elsewhere, DUST)).toBeNull();
    });

    /** A member's own price that moved the score off the ceiling is theirs. */
    it('keeps a figure that is not at the ceiling', () => {
        expect(riskLabel(row(), 0.7, undefined, DUST)).toBeNull();
        expect(riskLabel(row({ backing: 5000, debt: 5000 }), 0.99, undefined, DUST)).toBeNull();
    });

    it('says nothing without inputs or a score', () => {
        expect(riskLabel(null, 1, undefined, DUST)).toBeNull();
        expect(riskLabel(undefined, 1, undefined, DUST)).toBeNull();
        expect(riskLabel(row(), null, undefined, DUST)).toBeNull();
        expect(riskLabel(row(), Number.NaN, undefined, DUST)).toBeNull();
    });

    /**
     * A row rounded for this viewer is scored at its floor, so the label reads
     * the same conservative inputs the figure would have: a served backing of
     * 4096 is known only above 2048, and a debt of 3000 fills that.
     */
    it('reads the conservative inputs the score was computed from', () => {
        const served = row({ backing: 4096, debt: 3000 });
        expect(label(served)).toBeNull();
        expect(label(conservativeInputs(served, true))).toBe('at-limit');
    });

    it('lands on exactly the scores at the ceiling, over a sweep', () => {
        for (const backing of [0, 1, 100, 2500, 10_000]) {
            for (const debt of [0, 1, 50, 2500, 20_000]) {
                const r = row({ backing, debt });
                const atCeiling = memberRisk(r, K, V) === 1;
                expect(label(r) !== null, `backing ${backing}, debt ${debt}`).toBe(atCeiling);
            }
        }
    });
});

describe('riskLabelText', () => {
    const t = (_k: string, o?: { default?: string }) => o?.default ?? _k;

    it('says each label in words', () => {
        expect(riskLabelText('no-history', t)).toBe('no history yet');
        expect(riskLabelText('at-limit', t)).toBe('at their limit');
        expect(riskLabelText('in-default', t)).toBe('in default');
    });
});
