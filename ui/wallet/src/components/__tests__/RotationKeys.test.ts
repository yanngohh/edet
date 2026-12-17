/**
 * **A guardian sees the key a recovery hands the membership to.**
 *
 * The hole: a `RotateRequest` card said only "Rotate X's membership to a new
 * key (guardian recovery)". A guardian who signs it hands X's standing and
 * debts to whoever holds the new key, and nothing on the card named it, so a
 * thief who talked one guardian into opening the request had every other
 * guardian sign blind.
 *
 * Mutations that bite: drop `<RotationKeys>` from `Requests.svelte`'s cards,
 * or render the summary alone here (no key on the card); drop a key from
 * `txSummary.ts::rotationKeys` (a two-key rotation shows one).
 */
import { beforeAll, describe, expect, it } from 'vitest';
import { addMessages, init } from 'svelte-i18n';
import { render } from '@testing-library/svelte';

import RotationKeys from '../RotationKeys.svelte';
import { rotationKeys } from '../../lib/txSummary';

const K1 = Array.from({ length: 32 }, (_, i) => i);
const K2 = Array.from({ length: 32 }, (_, i) => 255 - i);
const hex = (k: number[]) => k.map((b) => b.toString(16).padStart(2, '0')).join('');

beforeAll(() => {
    addMessages('en', {});
    init({ fallbackLocale: 'en', initialLocale: 'en' });
});

describe('a rotation request card', () => {
    it('shows every new key in full, and asks the guardian to confirm it with the member out of band', () => {
        const { container } = render(RotationKeys, { props: { tx: { RotateRequest: { member: 4, new_keys: [K1, K2] } } } });
        const shown = [...container.querySelectorAll('code')].map((c) => c.textContent);
        expect(shown).toEqual([hex(K1), hex(K2)]);
        expect(container.textContent).toContain('in person or on a call before you sign');
    });

    it('says nothing on any other request', () => {
        const { container } = render(RotationKeys, { props: { tx: { RotateVeto: { member: 4 } } } });
        expect(container.textContent?.trim()).toBe('');
    });

    it('reads the keys off the request as lowercase hex', () => {
        expect(rotationKeys({ RotateRequest: { member: 4, new_keys: [K1] } })).toEqual({ member: 4, keys: [hex(K1)] });
        expect(rotationKeys({ Exit: { member: 4 } })).toBeNull();
    });
});
