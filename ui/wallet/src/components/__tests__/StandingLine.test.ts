/**
 * **What the levy lent from a member and owes it back is part of where it
 * stands, said once in the headline.** A member whose whole negative debt
 * was lent read "You owe nothing, and the community owes you nothing."
 * directly above "Owed back to you: 76.00"; the headline now says what is
 * owed back, and the block below it explains it without the figure.
 *
 * Mutation that bites: drop `levied` from the headline; the first case reads
 * the old sentence again.
 */
import { beforeAll, describe, expect, it } from 'vitest';
import { addMessages, init } from 'svelte-i18n';
import { render } from '@testing-library/svelte';

import StandingLine from '../StandingLine.svelte';

const said = (member: { debt: number; balance: number; levied?: number | null }) => {
    const { container } = render(StandingLine, { props: { member: { owes: [], ...member } as never } });
    return container.textContent ?? '';
};

beforeAll(() => {
    addMessages('en', {});
    init({ fallbackLocale: 'en', initialLocale: 'en' });
});

describe('the headline, beside what is owed back', () => {
    it('says what is owed back where the member owes nothing and holds nothing', () => {
        const t = said({ debt: 0, balance: 0, levied: 76 });
        expect(t).toBe('You owe nothing; 76.00 you lent is owed back to you.');
        expect(t).not.toContain('the community owes you nothing');
    });

    it('says it after any other standing, once', () => {
        expect(said({ debt: 0, balance: 120, levied: 76 })).toBe('The community owes you 120.00. You lent 76.00, which is owed back to you.');
        expect(said({ debt: 80, balance: 0, levied: 76 })).toBe('You owe 80.00. You lent 76.00, which is owed back to you.');
    });

    it('is the plain standing where nothing is owed back', () => {
        expect(said({ debt: 0, balance: 0, levied: 0 })).toBe('You owe nothing, and the community owes you nothing.');
        expect(said({ debt: 0, balance: 0 })).toBe('You owe nothing, and the community owes you nothing.');
    });
});
