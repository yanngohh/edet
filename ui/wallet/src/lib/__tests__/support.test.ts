/**
 * **A listing is shares of the proceeds**, and the editor refuses what the
 * ledger would refuse (`apply::list_beneficiaries`): each share a fraction in
 * (0, 1], the shares summing to at most one the way the ledger sums them,
 * never the supporter itself, at most `MAX_BENEFICIARIES` of them.
 *
 * The limits are pinned by READING the Rust source, the way
 * `error-codes.test.ts` reads `errors.rs`: a copied number is pinned to
 * whatever was last pasted.
 */

import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

import { describe, expect, it } from 'vitest';

import { keptShare, listingEntries, MAX_BENEFICIARIES, shareProblem } from '../support';

const HERE = dirname(fileURLToPath(import.meta.url));
const APPLY_RS = join(HERE, '..', '..', '..', '..', '..', 'crates', 'state', 'src', 'apply', 'contracts.rs');

/** The ledger's own check: per member, ascending id, in `f64`. */
function ledgerAccepts(entries: [number, number][], supporter: number): boolean {
    if (entries.length > MAX_BENEFICIARIES) return false;
    const list = new Map<number, number>();
    for (const [b, w] of entries) {
        if (!Number.isFinite(w) || w <= 0 || w > 1 || b === supporter) return false;
        list.set(b, (list.get(b) ?? 0) + w);
    }
    let sum = 0;
    for (const id of [...list.keys()].sort((a, b) => a - b)) sum += list.get(id)!;
    return sum <= 1;
}

describe('the rules a listing is held to', () => {
    it('are the ledger’s own', () => {
        const src = readFileSync(APPLY_RS, 'utf8');
        const body = src.slice(src.indexOf('fn list_beneficiaries('), src.indexOf('fn arb_attest('));
        expect(body, 'list_beneficiaries is no longer where this reads it').not.toBe('');
        expect(body).toContain(`entries.len() > ${MAX_BENEFICIARIES}`);
        // Each share in (0, 1], never the supporter, and the sum at most one.
        expect(body).toMatch(/w <= 0\.0 \|\| w > 1\.0 \|\| b == supporter/);
        expect(body).toMatch(/sum::<f64>\(\) > 1\.0/);
    });

    it('take a listing of shares that sum to at most one', () => {
        expect(shareProblem([[3, 0.25], [9, 0.75]], 7)).toBeNull();
        expect(shareProblem([[3, 1]], 7)).toBeNull();
        expect(shareProblem([], 7)).toBeNull();
    });

    it('refuse a share naming the supporter: what is not shared stays with it already', () => {
        expect(shareProblem([[7, 0.5]], 7)).toBe('self');
    });

    it('refuse a share that is not a fraction in (0, 1]', () => {
        expect(shareProblem([[3, 0]], 7)).toBe('bad-share');
        expect(shareProblem([[3, -0.1]], 7)).toBe('bad-share');
        expect(shareProblem([[3, 1.01]], 7)).toBe('bad-share');
        expect(shareProblem([[3, Number.NaN]], 7)).toBe('bad-share');
    });

    it('refuse shares that sum to more than one, the same member counted once', () => {
        expect(shareProblem([[3, 0.6], [9, 0.5]], 7)).toBe('over');
        // Two entries for one member are summed, as the ledger sums them.
        expect(shareProblem([[3, 0.6], [3, 0.6]], 7)).toBe('over');
    });

    it('refuse a listing longer than one may hold', () => {
        const many = Array.from({ length: MAX_BENEFICIARIES + 1 }, (_, i): [number, number] => [100 + i, 0.001]);
        expect(shareProblem(many, 7)).toBe('too-many');
        expect(shareProblem(many.slice(1), 7)).toBeNull();
    });
});

/**
 * **What the editor sends.** It shows the member's own row — what they keep —
 * beside the others, and sends only the others, in ascending id, above the
 * floor. Rounded shares that total one on screen can total a hair more in
 * `f64`; the largest gives it up, so the ledger never refuses a listing for
 * its rounding.
 */
describe('the entries a listing is sent as', () => {
    it('leave out the supporter’s own row and anything at the floor', () => {
        const rows = [
            { member: 7, share: 0.5 },
            { member: 9, share: 0.3 },
            { member: 3, share: 0.2 },
            { member: 4, share: 0 },
        ];
        expect(listingEntries(rows, 7, 0.00005)).toEqual([
            [3, 0.2],
            [9, 0.3],
        ]);
    });

    it('are never refused for their rounding when they give everything away', () => {
        // Three four-decimal shares that total one exactly on screen, and
        // 1.0000000000000002 summed in ascending id the way the ledger sums.
        const shares = [0.2554, 0.6467, 0.0979];
        const rows = shares.map((share, i) => ({ member: i + 1, share }));
        expect(rows.reduce((s, r) => s + r.share, 0)).toBeGreaterThan(1);
        expect(ledgerAccepts(rows.map((r) => [r.member, r.share]), 99)).toBe(false);
        const entries = listingEntries(rows, 99);
        expect(ledgerAccepts(entries, 99)).toBe(true);
        expect(shareProblem(entries, 99)).toBeNull();
        // And what the largest gave up is no share anybody could see.
        entries.forEach(([, w], i) => expect(w).toBeCloseTo(shares[i], 12));
    });

    it('agree with the ledger on every waterfill a member can reach', () => {
        for (const shares of [
            [0.3333, 0.3333, 0.3334],
            [0.7, 0.2, 0.1],
            [0.0001, 0.9999],
            [0.1, 0.2, 0.3, 0.4],
        ]) {
            const rows = shares.map((share, i) => ({ member: 10 + i, share }));
            const entries = listingEntries(rows, 1);
            expect(ledgerAccepts(entries, 1), String(shares)).toBe(true);
            expect(shareProblem(entries, 1), String(shares)).toBeNull();
        }
    });
});

describe('what the supporter keeps', () => {
    it('is one less the shares, never below zero', () => {
        expect(keptShare([])).toBe(1);
        expect(keptShare([[3, 0.25], [9, 0.5]])).toBeCloseTo(0.25, 12);
        expect(keptShare([[3, 1]])).toBe(0);
        expect(keptShare([[3, 0.7], [9, 0.7]])).toBe(0);
    });
});
