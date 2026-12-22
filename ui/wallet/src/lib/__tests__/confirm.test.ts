/**
 * What a confirmation mark says, given what the validators vouched for.
 *
 * The mark's whole value is its third answer: `contradicted` says the reading
 * node is misreporting. So it must never be given where honest nodes merely
 * differ in what they could afford to compute — a list row with no capacity is
 * unconfirmed, not contradicted.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('../actors', async () => {
    const { writable } = await import('svelte/store');
    return {
        currentActorId: writable<number | null>(1),
        holdsSecret: () => true,
        heldSecret: () => new Uint8Array(32).fill(7),
        actingSecret: () => new Uint8Array(32).fill(7),
    };
});
const vouched = {
    value: null as string | null,
    asked: 0,
    reference: null as number | null,
    credentialFor: null as ((url: string) => unknown) | null,
};
vi.mock('../vouch', async (orig) => ({
    ...(await orig<typeof import('../vouch')>()),
    confirmedRead: vi.fn(
        async (
            _nodes: string[],
            _path: string,
            _chain: string,
            _figures: (b: any) => string | null,
            _same: unknown,
            credential: unknown,
            _report: unknown,
            onReference: (h: number | null) => void = () => {},
        ) => {
            vouched.asked += 1;
            vouched.credentialFor = credential as (url: string) => unknown;
            onReference(vouched.reference);
            return vouched.value;
        },
    ),
}));

vi.mock('../node', async (orig) => ({ ...(await orig<typeof import('../node')>()), refresh: vi.fn(async () => {}) }));

import { get } from 'svelte/store';
import {
    confirmIdentity,
    confirmMember,
    confirmPublic,
    identityFigures,
    LAG_GRACE_MS,
    namedByValidators,
    onContradiction,
    recordFigures,
    rowFigures,
    standingFigures,
    STRIKE_GAP_MS,
    STRIKES,
    weakest,
} from '../confirm';
import { HEIGHT_WINDOW } from '../attest';
import { currentActorId } from '../actors';
import { activeBase, customValidatorSet, networkId, networkView, refresh } from '../node';

const row = { id: 2, capacity: 100, balance: 0, debt: 5, open_default: 0 };

beforeEach(() => {
    vouched.value = null;
    vouched.asked = 0;
    vouched.reference = null;
    networkView.set(null);
});

describe('confirmMember', () => {
    it('is confirmed when the validators vouched for the figures shown', async () => {
        vouched.value = rowFigures(row);
        expect(await confirmMember('row', 2, row, 1)).toBe('confirmed');
    });

    it('reads a first mismatch as a screen a block behind: unconfirmed, and read again', async () => {
        const liars: string[] = [];
        onContradiction((url) => liars.push(url));
        vouched.value = rowFigures({ ...row, capacity: 5000 });
        expect(await confirmMember('row', 3, row, 1)).toBe('unconfirmed');
        expect(refresh).toHaveBeenCalled();
        expect(liars).toEqual([]);
    });

    it('calls a node a liar only when its figures differ from one signed value, round after round', async () => {
        const liars: string[] = [];
        onContradiction((url) => liars.push(url));
        vouched.value = rowFigures({ ...row, capacity: 5000 });
        const t0 = 1_000;
        const results: string[] = [];
        for (let i = 0; i < STRIKES; i++) results.push(await confirmMember('row', 30, row, t0 + i * STRIKE_GAP_MS));
        expect(results).toEqual([...Array(STRIKES - 1).fill('unconfirmed'), 'contradicted']);
        expect(liars).toEqual([get(activeBase)]);
    });

    it('does not count strikes closer together than the gap', async () => {
        const liars: string[] = [];
        onContradiction((url) => liars.push(url));
        vouched.value = rowFigures({ ...row, capacity: 5000 });
        for (let i = 0; i < 10; i++) expect(await confirmMember('row', 31, row, 1_000 + i * 100)).toBe('unconfirmed');
        expect(liars).toEqual([]);
    });

    it('starts again when the signed value itself moves — the row was changing, nobody lied', async () => {
        const liars: string[] = [];
        onContradiction((url) => liars.push(url));
        for (let i = 0; i < STRIKES; i++) {
            vouched.value = rowFigures({ ...row, capacity: 5000 + i });
            expect(await confirmMember('row', 32, row, 1_000 + i * STRIKE_GAP_MS)).toBe('unconfirmed');
        }
        expect(liars).toEqual([]);
    });

    it('is unconfirmed when too few vouched', async () => {
        expect(await confirmMember('row', 4, row, 1)).toBe('unconfirmed');
    });

    it('reads a row the node could not compute a capacity for as unconfirmed, never contradicted', async () => {
        vouched.value = rowFigures(row);
        const { capacity: _omitted, ...partial } = row;
        expect(await confirmMember('row', 5, partial, 1)).toBe('unconfirmed');
        expect(vouched.asked).toBe(0);
    });

    /**
     * **A node that is behind has not lied**: its figures differ from the
     * validators' because they are older, and a node restarted and catching up
     * would otherwise be read from no more. Mutation that bites: drop the
     * `behind` test in `ask`, and the third round calls it contradicted.
     */
    it('does not strike a reading node more than the window behind the validators', async () => {
        const liars: string[] = [];
        onContradiction((url) => liars.push(url));
        vouched.value = rowFigures({ ...row, capacity: 5000 });
        vouched.reference = 1_000;
        networkView.set({ height: 1_000 - HEIGHT_WINDOW - 1 } as any);
        for (let i = 0; i < STRIKES + 2; i++) expect(await confirmMember('row', 40, row, 1_000 + i * STRIKE_GAP_MS)).toBe('unconfirmed');
        expect(liars).toEqual([]);
    });

    it('strikes it again once it has been behind longer than the grace', async () => {
        const liars: string[] = [];
        onContradiction((url) => liars.push(url));
        const t0 = 2_000_000;
        // A round whose figures agree: whatever this node was, it is not behind now.
        vouched.value = rowFigures(row);
        expect(await confirmMember('row', 43, row, t0 - 1)).toBe('confirmed');
        vouched.value = rowFigures({ ...row, capacity: 5000 });
        vouched.reference = 1_000;
        networkView.set({ height: 500 } as any);
        expect(await confirmMember('row', 41, row, t0)).toBe('unconfirmed');
        const results: string[] = [];
        for (let i = 0; i < STRIKES; i++) results.push(await confirmMember('row', 41, row, t0 + LAG_GRACE_MS + i * STRIKE_GAP_MS));
        expect(results).toEqual([...Array(STRIKES - 1).fill('unconfirmed'), 'contradicted']);
        expect(liars).toEqual([get(activeBase)]);
    });

    it('strikes a node inside the window as before', async () => {
        const liars: string[] = [];
        onContradiction((url) => liars.push(url));
        vouched.value = rowFigures({ ...row, capacity: 5000 });
        vouched.reference = 1_000;
        networkView.set({ height: 1_000 - HEIGHT_WINDOW } as any);
        const results: string[] = [];
        for (let i = 0; i < STRIKES; i++) results.push(await confirmMember('row', 42, row, 9_000_000 + i * STRIKE_GAP_MS));
        expect(results).toEqual([...Array(STRIKES - 1).fill('unconfirmed'), 'contradicted']);
    });

    it('asks once per question and shown value within the window', async () => {
        vouched.value = rowFigures(row);
        await confirmMember('row', 6, row, 1);
        await confirmMember('row', 6, row, 2);
        expect(vouched.asked).toBe(1);
        await confirmMember('row', 6, { ...row, debt: 6 }, 3);
        expect(vouched.asked).toBe(2);
    });
});

/**
 * A page showing figures read on two questions carries one mark, and it is
 * the weaker answer: confirmed only when both are, contradicted when either
 * is, and still asking while either is.
 */
describe('weakest', () => {
    it('is confirmed only when every answer is', () => {
        expect(weakest('confirmed', 'confirmed')).toBe('confirmed');
        expect(weakest('confirmed', 'unconfirmed')).toBe('unconfirmed');
        expect(weakest('unconfirmed', 'confirmed')).toBe('unconfirmed');
    });

    it('is contradicted when either is, even while the other is asked', () => {
        expect(weakest('confirmed', 'contradicted')).toBe('contradicted');
        expect(weakest(null, 'contradicted')).toBe('contradicted');
    });

    it('claims nothing for the half it has not heard', () => {
        expect(weakest('confirmed', null)).toBeNull();
        expect(weakest(null, 'unconfirmed')).toBeNull();
    });
});

describe('the figures compared', () => {
    it('a record compares every contract whatever order the node listed it in', () => {
        const c = (id: number) => ({ id, debtor: 1, creditor: 2, outstanding: 10, original: 10, status: 'active', maturity_epoch: 9, covered: true, uncovered: 0 });
        expect(recordFigures({ debt: 1, owes: [c(2), c(1)], owed: [] })).toBe(recordFigures({ debt: 1, owes: [c(1), c(2)], owed: [] }));
        expect(recordFigures({ debt: 1, owes: [c(1)], owed: [] })).not.toBe(recordFigures({ debt: 1, owes: [c(1), c(2)], owed: [] }));
    });

    it('a record compares how much of each claim is the creditor\'s own', () => {
        // Honest nodes serve `uncovered` identically, like `outstanding`, and
        // it is the figure the card's split is read from: a node that moved
        // it between the two parts, total unchanged, is showing a different
        // claim.
        const c = (uncovered: number) => ({ id: 1, debtor: 1, creditor: 2, outstanding: 10, original: 10, status: 'active', maturity_epoch: 9, covered: true, uncovered });
        expect(recordFigures({ debt: 1, owes: [c(4)], owed: [] })).toBe(recordFigures({ debt: 1, owes: [c(4)], owed: [] }));
        expect(recordFigures({ debt: 1, owes: [c(4)], owed: [] })).not.toBe(recordFigures({ debt: 1, owes: [c(0)], owed: [] }));
    });

    it('standing needs every figure it shows', () => {
        expect(standingFigures({ capacity: 1, backing: 1, conferrable: 1, debt: 0 })).toBeNull();
    });

    it('a row compares the debt and the balance its one signed figure is made of', () => {
        // The row shows `debt − balance`: a node that moved an amount from one
        // to the other shows a different figure, and a row served without the
        // balance cannot be the one on screen.
        expect(rowFigures(row)).toBe(rowFigures({ ...row }));
        expect(rowFigures({ ...row, balance: 5, debt: 0 })).not.toBe(rowFigures(row));
        const { balance: _omitted, ...noBalance } = row;
        expect(rowFigures(noBalance)).toBeNull();
    });

    it('a public view is compared as the network answers it', async () => {
        const net = { chain_id: 'c', epoch: 1, cover_horizon_epochs: 365, min_maturity_epochs: 30, dust: 0.01, height: 9 };
        vouched.value = JSON.stringify(['c', 1, 365, 30, 0.01]);
        expect(await confirmPublic('terms', net, 1)).toBe('confirmed');
    });
});

/**
 * **Who a request's counterparty is, as the validators signed it.** A sale
 * names an account by id and the inbox shows it by the address the reading
 * node lists for that id; a node that listed the real seller's address on an
 * accomplice's row has the member pay the accomplice. The row's `{ id,
 * address }` is held to what the validators signed for `/member/<id>`.
 *
 * Mutation that bites: `confirmIdentity` compares `id` alone (the forged
 * address reads confirmed).
 */
describe('confirmIdentity', () => {
    const REAL = '0x' + 'aa'.repeat(20);
    const FORGED = '0x' + 'bb'.repeat(20);
    const ACCOMPLICE = 66;
    const signed = (id: number, address: string | null) => identityFigures({ id, address, capacity: 1 });

    it('is confirmed when the validators signed the address the node lists', async () => {
        vouched.value = signed(5, REAL);
        expect(await confirmIdentity(5, { id: 5, address: REAL }, 1)).toBe('confirmed');
    });

    it('does not confirm the real seller\'s address listed on an accomplice\'s row', async () => {
        // The validators signed the accomplice's own address; the node lists the seller's.
        vouched.value = signed(ACCOMPLICE, '0x' + 'cc'.repeat(20));
        expect(await confirmIdentity(ACCOMPLICE, { id: ACCOMPLICE, address: FORGED }, 1)).toBe('unconfirmed');
    });

    it('calls the node a liar once it keeps listing it, round after round', async () => {
        const liars: string[] = [];
        onContradiction((url) => liars.push(url));
        vouched.value = signed(67, '0x' + 'cc'.repeat(20));
        const results: string[] = [];
        for (let i = 0; i < STRIKES; i++) results.push(await confirmIdentity(67, { id: 67, address: FORGED }, 5_000 + i * STRIKE_GAP_MS));
        expect(results).toEqual([...Array(STRIKES - 1).fill('unconfirmed'), 'contradicted']);
        expect(liars).toEqual([get(activeBase)]);
    });

    it('is unconfirmed for a row the list does not carry, and asks nobody', async () => {
        vouched.value = signed(5, REAL);
        expect(await confirmIdentity(8, { id: 8, address: undefined }, 1)).toBe('unconfirmed');
        expect(vouched.asked).toBe(0);
    });

    it('is unconfirmed when too few vouched', async () => {
        expect(await confirmIdentity(9, { id: 9, address: REAL }, 1)).toBe('unconfirmed');
    });

    it('is asked with this member\'s credential, and without one for a device with no account', async () => {
        vouched.value = signed(10, REAL);
        await confirmIdentity(10, { id: 10, address: REAL }, 1);
        expect(vouched.credentialFor?.('http://a.test')).not.toBeNull();
        (currentActorId as any).set(null);
        try {
            vouched.value = signed(11, REAL);
            await confirmIdentity(11, { id: 11, address: REAL }, 1);
            expect(vouched.credentialFor?.('http://a.test')).toBeNull();
        } finally {
            (currentActorId as any).set(1);
        }
    });
});

describe('namedByValidators', () => {
    beforeEach(() => networkId.set('custom'));
    afterEach(() => {
        networkId.set('local');
        customValidatorSet.set('');
    });

    it('is the validators\' word and nothing the node said', () => {
        customValidatorSet.set('a'.repeat(64));
        expect(namedByValidators('confirmed')).toBe(true);
        expect(namedByValidators('unconfirmed')).toBe(false);
        expect(namedByValidators('contradicted')).toBe(false);
        expect(namedByValidators(null)).toBe(false);
    });

    it('is the reading node\'s word where nothing on the network can ever confirm', () => {
        customValidatorSet.set('');
        expect(namedByValidators(null)).toBe(true);
        expect(namedByValidators('unconfirmed')).toBe(true);
    });
});
