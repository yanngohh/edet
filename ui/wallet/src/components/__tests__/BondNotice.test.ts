/**
 * **A ceiling is said as a ceiling.** Where the node's price reads a book the
 * other party has not signed for yet, it quotes the class's price marked
 * `at_most` (`allowance.ts::bondNotice` → `'at-most'`), and the notice says
 * the draft sets aside at most that and nothing if it only pays down the seller's debts.
 *
 * Mutation that bites: remove the `'at-most'` branch from `BondNotice.svelte`
 * and the notice is silent over a draft that may hold capacity.
 *
 * **A shortfall is a refusal only where this member signs alone.** The ledger
 * sets a bond aside on the first signer that can (`bond::bonded_party`), so
 * with another member signing the notice says what the act rests on. Mutation
 * that bites: read `cosigned` as false and the two-signer case warns of a
 * refusal in the alert tone.
 */
import { beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { addMessages, init } from 'svelte-i18n';
import { render, waitFor } from '@testing-library/svelte';

vi.mock('../../lib/submit', async (orig) => ({
    ...(await orig<typeof import('../../lib/submit')>()),
    quoteBond: vi.fn(),
    quoteKey: vi.fn(() => 'Sale'),
    namedKeys: vi.fn(() => []),
}));

import BondNotice from '../BondNotice.svelte';
import * as submit from '../../lib/submit';
import { currentActorId } from '../../lib/actors';
import { myMember, networkView } from '../../lib/node';

const PLAN = {
    tx: { Sale: { seller: { Member: 2 }, buyer: { Member: 1 }, amount: 40, maturity_epochs: 30 } },
    signers: [{ Member: 1 }, { Member: 2 }],
} as any;
const POSITION = {
    encumbered: 0,
    headroom: 100,
    unit: 5,
    free_remaining: 0,
    saturated_epochs: 0,
    seat_reach: 50,
    established: true,
    seat_slot: false,
};

beforeAll(() => {
    addMessages('en', {});
    init({ fallbackLocale: 'en', initialLocale: 'en' });
});

beforeEach(() => {
    vi.clearAllMocks();
    currentActorId.set(1);
    networkView.set({ epoch: 100 } as any);
    myMember.set({ id: 1, operation_bond: POSITION, owed: [], owes: [] } as any);
});

describe('BondNotice', () => {
    it('says a ceiling the ledger decides when the quote is marked at most', async () => {
        vi.mocked(submit.quoteBond).mockResolvedValue({ amount: 5, release_epochs: 30, at_most: true, allowance_applies: true });
        const { container } = render(BondNotice, { props: { plan: PLAN } });
        await waitFor(() => expect(container.textContent).toContain('Sets aside at most 5.00 of the standing or the negative debt of you or the seller'));
        expect(container.textContent).toContain("nothing if it only pays down the seller's debts");
    });

    it('says the plain hold for an exact quote', async () => {
        vi.mocked(submit.quoteBond).mockResolvedValue({ amount: 5, release_epochs: 30, allowance_applies: true });
        const { container } = render(BondNotice, { props: { plan: PLAN } });
        await waitFor(() => expect(container.textContent).toContain('Sets aside 5.00 of your standing or the negative debt you hold until '));
        expect(container.textContent).not.toContain('at most');
        // The day it comes back, never a count of epochs: "for 1 epochs" read
        // wrong at the genesis release window, and the date says it anyway.
        expect(container.textContent).not.toContain('epochs');
    });

    it('warns of a refusal where the member is short and signs alone', async () => {
        vi.mocked(submit.quoteBond).mockResolvedValue({ amount: 500, release_epochs: 30, allowance_applies: true });
        const { container } = render(BondNotice, { props: { plan: { ...PLAN, signers: [{ Member: 1 }] } } });
        await waitFor(() => expect(container.textContent).toContain('Sell to pay down what you owe'));
        expect(container.querySelector('.bond-notice.short')).not.toBeNull();
    });

    it('says it rests on the other signer where one signs too', async () => {
        vi.mocked(submit.quoteBond).mockResolvedValue({ amount: 500, release_epochs: 30, allowance_applies: true });
        const { container } = render(BondNotice, { props: { plan: PLAN } });
        await waitFor(() =>
            expect(container.textContent).toContain('it goes through only if the other signer can set it aside'),
        );
        expect(container.textContent).toContain('This needs 500.00 set aside, and only 100.00');
        expect(container.querySelector('.bond-notice.short')).toBeNull();
    });
});
