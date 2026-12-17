/**
 * **"suspended" on a Community row opens what it means.** The pill is a
 * button of its own, beside the row's and not inside it, closed by default:
 * it shows the glossary's definition of the word under the row and hides it
 * again, and opens nothing of the member's detail. An active member's pill
 * stays a label inside the row's button.
 *
 * Mutations that bite: render the suspended pill as the `<span>` the other
 * statuses keep (nothing to tap); open its note by default; or make every
 * status a button (an active member's pill becomes a control).
 */
import { beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { addMessages, init } from 'svelte-i18n';
import { fireEvent, render } from '@testing-library/svelte';

const memberDetail = vi.fn();
vi.mock('../../lib/api', async (orig) => ({
    ...(await orig<typeof import('../../lib/api')>()),
    memberDetail: (...args: unknown[]) => memberDetail(...args),
}));
vi.mock('../../lib/confirm', async (orig) => ({
    ...(await orig<typeof import('../../lib/confirm')>()),
    confirmMember: vi.fn(async () => 'confirmed'),
}));

import Community from '../community/Community.svelte';
import { currentActorId } from '../../lib/actors';
import { membersList, myMember, networkView } from '../../lib/node';
import en from '../../locales/en.json';

const DEFINITION = en.glossary.suspended.definition;

beforeAll(() => {
    addMessages('en', en as any);
    init({ fallbackLocale: 'en', initialLocale: 'en' });
});

beforeEach(() => {
    memberDetail.mockReset();
    currentActorId.set(null);
    myMember.set(null);
    networkView.set({ epoch: 20, chain_id: 'edet-test', dust: 0.01 } as any);
    membersList.set([
        { id: 7, address: '0x' + '77'.repeat(20), status: 'suspended', debt: 0, balance: 0 },
        { id: 8, address: '0x' + '88'.repeat(20), status: 'active', debt: 0, balance: 0 },
    ] as any);
});

const rows = (container: HTMLElement) => [...container.querySelectorAll('.member-row')] as HTMLElement[];

describe('the status pill on a Community row', () => {
    it('opens the definition of "suspended" by tap, closed by default, and closes it again', async () => {
        const { container } = render(Community);
        const [suspended] = rows(container);
        const pill = suspended.querySelector('.pill.status-suspended') as HTMLElement;
        expect(pill.tagName, 'the suspended pill is a control').toBe('BUTTON');
        expect(pill.getAttribute('type')).toBe('button');
        expect(pill.parentElement?.closest('button'), 'never a button inside the row button').toBeNull();
        expect(pill.getAttribute('aria-expanded')).toBe('false');
        expect(container.textContent).not.toContain(DEFINITION);

        await fireEvent.click(pill);
        expect(pill.getAttribute('aria-expanded')).toBe('true');
        expect(suspended.textContent).toContain(DEFINITION);
        expect(memberDetail, "the member's detail stays closed").not.toHaveBeenCalled();

        await fireEvent.click(pill);
        expect(pill.getAttribute('aria-expanded')).toBe('false');
        expect(container.textContent).not.toContain(DEFINITION);
    });

    it('takes the focus, so the keyboard opens it as it opens any button', () => {
        const { container } = render(Community);
        const pill = rows(container)[0].querySelector('.pill.status-suspended') as HTMLButtonElement;
        pill.focus();
        expect(document.activeElement).toBe(pill);
        expect(pill.disabled).toBe(false);
    });

    it("leaves an active member's pill a label inside the row's button", () => {
        const { container } = render(Community);
        const active = rows(container)[1];
        const pill = active.querySelector('.pill.status-active') as HTMLElement;
        expect(pill.tagName).toBe('SPAN');
        expect(pill.closest('button.member-main')).not.toBeNull();
        expect(active.querySelector('button.pill')).toBeNull();
    });
});
