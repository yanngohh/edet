/**
 * **"suspended" on the member's own header opens what it means.** The pill
 * is a button, closed by default, that shows the glossary's definition of the
 * word under the header and hides it again, as a contract's pills do; an
 * active member's pill stays a label.
 *
 * Mutations that bite: render the suspended pill as the `<span>` the other
 * statuses keep (nothing to tap); open its note by default; or make every
 * status a button (an active member's pill becomes a control).
 */
import { beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { addMessages, init } from 'svelte-i18n';
import { fireEvent, render } from '@testing-library/svelte';

vi.mock('../../lib/confirm', async (orig) => ({
    ...(await orig<typeof import('../../lib/confirm')>()),
    confirmMember: vi.fn(async () => 'confirmed'),
}));

// jsdom draws no canvas; the pay code is not what is under test.
vi.mock('qrcode', async (orig) => {
    const real = ((await orig()) as { default: typeof import('qrcode') }).default;
    return { default: { ...real, toCanvas: vi.fn(async () => {}) } };
});

import MyWallet from '../wallet/MyWallet.svelte';
import { currentActorId } from '../../lib/actors';
import { myMember, networkView } from '../../lib/node';
import type { MemberDetail } from '../../lib/api';
import en from '../../locales/en.json';

const DEFINITION = en.glossary.suspended.definition;

const detail = (over: Partial<MemberDetail> = {}): MemberDetail =>
    ({
        id: 4,
        address: '0x' + '44'.repeat(20),
        keys: [],
        status: 'suspended',
        capacity: 0,
        debt: 0,
        balance: 0,
        joined_epoch: 0,
        is_validator: false,
        consensus_key: null,
        owes: [],
        owed: [],
        balance_parts: [],
        beneficiaries: [],
        ...over,
    }) as MemberDetail;

beforeAll(() => {
    addMessages('en', en as any);
    init({ fallbackLocale: 'en', initialLocale: 'en' });
});

beforeEach(() => {
    currentActorId.set(4);
    networkView.set({ epoch: 20, chain_id: 'edet-test', dust: 0.01 } as any);
    myMember.set(detail());
});

describe("the status pill on the member's own header", () => {
    it('opens the definition of "suspended" by tap, closed by default, and closes it again', async () => {
        const { container } = render(MyWallet);
        const pill = container.querySelector('.wallet-header .pill.status-suspended') as HTMLElement;
        expect(pill.tagName, 'the suspended pill is a control').toBe('BUTTON');
        expect(pill.getAttribute('type')).toBe('button');
        expect(pill.getAttribute('aria-expanded')).toBe('false');
        expect(container.textContent).not.toContain(DEFINITION);

        await fireEvent.click(pill);
        expect(pill.getAttribute('aria-expanded')).toBe('true');
        expect(container.textContent).toContain(DEFINITION);

        await fireEvent.click(pill);
        expect(pill.getAttribute('aria-expanded')).toBe('false');
        expect(container.textContent).not.toContain(DEFINITION);
    });

    it('takes the focus, so the keyboard opens it as it opens any button', () => {
        const { container } = render(MyWallet);
        const pill = container.querySelector('.wallet-header .pill.status-suspended') as HTMLButtonElement;
        pill.focus();
        expect(document.activeElement).toBe(pill);
        expect(pill.disabled).toBe(false);
    });

    it("leaves an active member's pill a label", () => {
        myMember.set(detail({ status: 'active' }));
        const { container } = render(MyWallet);
        const pill = container.querySelector('.wallet-header .pill.status-active') as HTMLElement;
        expect(pill.tagName).toBe('SPAN');
        expect(container.querySelector('.wallet-header button.pill')).toBeNull();
        expect(container.textContent).not.toContain(DEFINITION);
    });
});
