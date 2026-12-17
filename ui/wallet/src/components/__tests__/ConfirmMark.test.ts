/**
 * Confirmed is the normal state and is not written: a mark appears where the
 * figures are NOT confirmed, or contradicted. Only a screen whose subject is
 * the confirmation (Network status) asks for the word.
 *
 * An unconfirmed mark names a standing cause of this device's own
 * (`node.ts::unconfirmedCause`): on the rig a wallet declared with one node
 * of four read "Not confirmed by the validators" on every figure, as if the
 * validators had refused, when no quorum could ever reach it. A key with no
 * account read the same on a buyer's figures, which no node serves it.
 */
import { beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { addMessages, init } from 'svelte-i18n';
import { render } from '@testing-library/svelte';

vi.mock('../../lib/node', async () => {
    const { writable } = await import('svelte/store');
    return { unconfirmedCause: writable(null) };
});

import ConfirmMark from '../ConfirmMark.svelte';
import { unconfirmedCause } from '../../lib/node';
import { currentActorId } from '../../lib/actors';

// No catalogue: each string renders as the English default written beside it.
beforeAll(() => {
    addMessages('en', {});
    init({ fallbackLocale: 'en', initialLocale: 'en' });
});

beforeEach(() => {
    (unconfirmedCause as any).set(null);
    currentActorId.set(3);
});

const text = (props: Record<string, unknown>) => render(ConfirmMark, { props }).container.textContent?.trim() ?? '';

describe('ConfirmMark', () => {
    it('writes nothing for confirmed figures, or while still asking', () => {
        expect(text({ status: 'confirmed' })).toBe('');
        expect(text({ status: null })).toBe('');
    });

    it('writes the exceptions', () => {
        expect(text({ status: 'unconfirmed' })).toBe('Not confirmed by the validators');
        expect(text({ status: 'contradicted' })).toContain('do not act');
    });

    it('names a standing cause of this device\'s own', () => {
        (unconfirmedCause as any).set('lowPower');
        expect(text({ status: 'unconfirmed' })).toBe('Not confirmed: your app reads too few validators');
        (unconfirmedCause as any).set('noSet');
        expect(text({ status: 'unconfirmed' })).toBe('Not confirmed: no validator set declared');
        (unconfirmedCause as any).set('staleSet');
        expect(text({ status: 'unconfirmed' })).toBe('Not confirmed: the validator set is stale');
        // The cause says nothing about a contradiction, which is the validators' word.
        expect(text({ status: 'contradicted' })).toContain('do not act');
    });

    it('names a device with no account as why another account\'s figures stay unconfirmed', () => {
        currentActorId.set(null);
        const noAccount = 'Not confirmed: this device has no account to read them with yet';
        expect(text({ status: 'unconfirmed', account: true })).toBe(noAccount);
        // Before any network cause: with no account, no set would confirm them.
        (unconfirmedCause as any).set('lowPower');
        expect(text({ status: 'unconfirmed', account: true })).toBe(noAccount);
        // Figures every reader is served say nothing of an account.
        (unconfirmedCause as any).set(null);
        expect(text({ status: 'unconfirmed' })).toBe('Not confirmed by the validators');
        // With an account the cause is elsewhere.
        currentActorId.set(3);
        expect(text({ status: 'unconfirmed', account: true })).toBe('Not confirmed by the validators');
    });

    it('writes "Confirmed" where the screen asks for it', () => {
        expect(text({ status: 'confirmed', showConfirmed: true })).toContain('Confirmed');
    });
});
