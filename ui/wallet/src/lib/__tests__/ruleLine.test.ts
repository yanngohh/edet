import { describe, expect, it } from 'vitest';

import { DEFAULT_POLICY, normalizePolicy, ruleLine } from '../policy';

const t = (_k: string, o?: { default?: string }) => o?.default ?? _k;
const fmt = (n: number) => n.toFixed(2);
const LABEL = 'Never sign more than';

describe('ruleLine', () => {
    it('says the rule is off when it is', () => {
        expect(ruleLine(DEFAULT_POLICY, t, fmt, LABEL)).toBe('Acceptance rule off: every incoming request waits for your signature.');
    });

    /**
     * **A rule left at a cap of 0 signs nothing**, covered or not, and the
     * line says so rather than promise the covered lane. Mutation that bites:
     * `maxAmount > 0` dropped from the branch, which reads "purchases … are
     * signed for you" over a rule the engine holds at `held: 'ceiling'`.
     */
    it('promises no signature while the cap is 0, and names the field', () => {
        const s = ruleLine(normalizePolicy({ auto: true, maxAmount: 0 }), t, fmt, LABEL);
        expect(s).toBe(
            'Acceptance rule: “Never sign more than” is 0, so no purchase is signed for you; one that would leave you an IOU is declined if the buyer scores at or above 80% risk, and the rest waits for you.',
        );
        expect(s).not.toContain('are signed for you');
    });

    it('states the cap beside the cover once there is one, and both thresholds', () => {
        const s = ruleLine(normalizePolicy({ auto: true, maxAmount: 50, accept: 0.3, reject: 0.7 }), t, fmt, LABEL);
        expect(s).toBe(
            'Acceptance rule: purchases up to 50.00 that the community covers whole are signed for you where the buyer scores at or below 30% risk, and wait for you above it; one that would leave you an IOU waits for you, or is declined if the buyer scores at or above 70%.',
        );
    });
});
