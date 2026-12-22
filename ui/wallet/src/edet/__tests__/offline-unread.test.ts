/**
 * **Not read is not empty.** With no node answering and nothing kept of the
 * acting identity on this device (`lib/kept.ts`), My Wallet says its account
 * has not been read yet instead of a spinner that waits for an answer nobody
 * gives, and Transactions says its history has not been read instead of
 * "Nothing yet"; once the history was read, from a node or off the device,
 * an empty one says "Nothing yet" as before.
 *
 * Mutations that bite: leave `!$offline` out of My Wallet's spinner (it spins
 * for ever); read Transactions' empty state off the list alone (an identity
 * with two purchases reads "Nothing yet").
 */
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { addMessages, init } from 'svelte-i18n';
import { render } from '@testing-library/svelte';

import en from '../../locales/en.json';

vi.mock('../../lib/confirm', async (orig) => ({
    ...(await orig<typeof import('../../lib/confirm')>()),
    confirmMember: vi.fn(async () => 'confirmed'),
}));

import MyWallet from '../wallet/MyWallet.svelte';
import Transactions from '../transactions/Transactions.svelte';
import { currentActorId } from '../../lib/actors';
import { ownRead } from '../../lib/kept';
import { contractsList, firstLoadDone, myMember, networkView, nodeUp } from '../../lib/node';

const NOT_READ_ACCOUNT = 'Your account has not been read on this device yet. It is read as soon as a node answers.';
const NOT_READ_HISTORY = 'Your history has not been read on this device yet. It is read as soon as a node answers.';
const NOTHING_YET = 'Nothing yet — tap + to record your first purchase.';

beforeAll(() => {
    addMessages('en', en as never);
    init({ fallbackLocale: 'en', initialLocale: 'en' });
});

beforeEach(() => {
    currentActorId.set(4);
    myMember.set(null);
    contractsList.set([]);
    ownRead.set(null);
    firstLoadDone.set(false);
    networkView.set({ epoch: 100, chain_id: 'edet-test', dust: 0.01 } as never);
    nodeUp.set(false);
});

afterEach(() => {
    nodeUp.set(true);
    ownRead.set(null);
});

describe('My Wallet with no node answering and nothing kept', () => {
    it('says the account has not been read yet, and does not spin', () => {
        const { container } = render(MyWallet);
        expect(container.textContent).toContain(NOT_READ_ACCOUNT);
        expect(container.querySelector('.mdc-circular-progress')).toBeNull();
    });

    it('spins while a node may still answer', () => {
        nodeUp.set(true);
        const { container } = render(MyWallet);
        expect(container.textContent).not.toContain(NOT_READ_ACCOUNT);
        expect(container.querySelector('.mdc-circular-progress')).not.toBeNull();
    });
});

describe('Transactions', () => {
    it('with the history never read says so, never "Nothing yet"', () => {
        const { container } = render(Transactions);
        expect(container.textContent).toContain(NOT_READ_HISTORY);
        expect(container.textContent).not.toContain(NOTHING_YET);
    });

    it('with a history read and empty says "Nothing yet"', () => {
        ownRead.set({ actor: 4, at: 1_000, kept: true });
        const { container } = render(Transactions);
        expect(container.textContent).toContain(NOTHING_YET);
        expect(container.textContent).not.toContain(NOT_READ_HISTORY);
    });

    it('with what was kept lists it', () => {
        ownRead.set({ actor: 4, at: 1_000, kept: true });
        contractsList.set([
            {
                id: 9,
                debtor: 4,
                creditor: 2,
                outstanding: 5,
                original: 5,
                status: 'active',
                maturity_epoch: 130,
                created_epoch: 100,
                accepted_epoch: 100,
                owed: 'community',
                community_part: 5,
                creditor_part: 0,
                in_kind: 0,
                covered: true,
                uncovered: 0,
            } as never,
        ]);
        const { container } = render(Transactions);
        expect(container.textContent).not.toContain(NOT_READ_HISTORY);
        expect(container.textContent).not.toContain(NOTHING_YET);
    });
});
