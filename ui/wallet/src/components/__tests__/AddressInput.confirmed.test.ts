/**
 * **The seller a form shows is the one the validators named.** The input marks
 * a resolved member as vouched or not, says so when nobody vouched for the
 * node's answer, and never reads that as "no member".
 *
 * A keyed buyer (no account) names a seller by the key their code carries and
 * is shown no name for it: the page of members is the node's word.
 *
 * Mutations that bite: map `unreachable` with `unconfirmed` back to the plain
 * unreachable hint (the second case); show the vouched check beside a member
 * the page of members named (the first case); show the page's member beside a keyed seller (the last case).
 */
import { beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { addMessages, init } from 'svelte-i18n';
import { fireEvent, render } from '@testing-library/svelte';

import en from '../../locales/en.json';

const lookup = vi.fn();
vi.mock('../../lib/resolve', async (orig) => ({
    ...(await orig<typeof import('../../lib/resolve')>()),
    resolveCounterparty: (...a: unknown[]) => lookup(...a),
}));

import AddressInput from '../AddressInput.svelte';
import { addressOfKey, buildPayQrPayload, mintInvite } from '../../lib/invite';

const ADDR = `0x${'12'.repeat(20)}`;

beforeAll(() => {
    addMessages('en', en as never);
    init({ fallbackLocale: 'en', initialLocale: 'en' });
});

beforeEach(() => lookup.mockReset());

async function enter(): Promise<HTMLElement> {
    const { container } = render(AddressInput, { props: { label: 'Seller' } });
    await fireEvent.input(container.querySelector('input') as HTMLInputElement, { target: { value: ADDR } });
    await vi.waitFor(() => expect(container.textContent).not.toContain('Looking up'));
    return container;
}

describe('an address typed or scanned', () => {
    it('is checked off only where the validators named the member', async () => {
        lookup.mockResolvedValue({ kind: 'member', member: 3, address: ADDR, confirmed: true });
        expect((await enter()).querySelector('.resolved i')?.textContent).toBe('check_circle');
        lookup.mockResolvedValue({ kind: 'member', member: 3, address: ADDR, confirmed: false });
        expect((await enter()).querySelector('.resolved i')?.textContent).toBe('warning');
    });

    it('says the validators have not vouched, not that nobody holds it', async () => {
        lookup.mockResolvedValue({ kind: 'unreachable', why: 'no validator vouched for the answer', unconfirmed: true });
        const text = (await enter()).textContent ?? '';
        expect(text).toContain('have not vouched');
        expect(text).not.toContain('No member with this address');
    });

    it('is refused where the code\'s key is not the confirmed row\'s', async () => {
        lookup.mockResolvedValue({ kind: 'mismatch' });
        expect((await enter()).textContent).toContain('carries a different key');
    });
});

describe('a seller\'s code scanned by a device with no account', () => {
    it('names them by the key it carries and shows no name the validators did not attest', async () => {
        const inv = mintInvite(new Uint8Array(32).fill(7), 'c', 1_800_000_000);
        const code = buildPayQrPayload('c', addressOfKey('c', inv.keyHex), inv);
        lookup.mockResolvedValue({ kind: 'member', member: 3, address: ADDR, confirmed: false });
        const { container } = render(AddressInput, { props: { label: 'Seller', byKey: true } });
        await fireEvent.input(container.querySelector('input') as HTMLInputElement, { target: { value: code } });
        await vi.waitFor(() => expect(container.textContent).toContain('Named by this key'));
        expect(container.querySelector('.resolved')).toBeNull();
        expect(container.textContent).not.toContain('check_circle');
    });
});
