/**
 * **Leaving says what it gives up, and asks a fresh proof before it is sent.**
 * A member may leave while others still owe it IOUs, and what they pay on
 * them goes to the community's reserve once it has (`sale::receive`); and an
 * exit is terminal. So the card names the IOUs before the button, and the
 * button opens the proof dialog, the plan built only once it is proved
 * (`guarded.ts::exitPlan`).
 *
 * A suspended member may not spend the negative debt it holds, and its exit
 * sweeps it into the reserve (`apply::exit`), so the card names that too; an
 * active member is refused until it spends it, and is told nothing of it here.
 * The help for leaving, read by both, says both cases.
 *
 * Mutations that bite: drop the `givenUp` sentence from `AccountActions.svelte`
 * (the IOUs are not named), or send `tx.exit` without `reauth.ask` (the exit is
 * submitted with nobody asked); drop the `balanceGivenUp` sentence (the
 * suspended member's balance is not named), or read it whatever the status
 * (an active member is told it gives up a balance it is refused to leave with);
 * write the help's clause for an active member alone (a suspended reader is
 * told to spend what it may not).
 */
import { beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { addMessages, init } from 'svelte-i18n';
import { fireEvent, render, waitFor } from '@testing-library/svelte';

const sendMock = vi.fn(async (_plan: unknown) => true);
vi.mock('../../lib/submit', () => ({ send: (plan: unknown) => sendMock(plan) }));
vi.mock('../../lib/actors', async (orig) => {
    const { writable } = await import('svelte/store');
    return {
        ...(await orig<typeof import('../../lib/actors')>()),
        currentActorId: writable<number | null>(1),
        clearActor: vi.fn(),
    };
});

import AccountActions from '../AccountActions.svelte';
import { myMember } from '../../lib/node';
import { resetProofForTests } from '../../lib/reauth';
import type { ContractView, MemberDetail } from '../../lib/api';

beforeAll(() => {
    addMessages('en', {});
    init({ fallbackLocale: 'en', initialLocale: 'en' });
});

beforeEach(() => {
    sendMock.mockClear();
    resetProofForTests();
    window.localStorage.clear();
});

const iou = (id: number, over: Partial<ContractView> = {}): ContractView => ({
    id,
    debtor: 4,
    creditor: 1,
    outstanding: 10,
    original: 10,
    status: 'active',
    maturity_epoch: 40,
    created_epoch: 0,
    accepted_epoch: 0,
    owed: 'creditor',
    community_part: 0,
    creditor_part: 10,
    in_kind: 10,
    covered: false,
    uncovered: 10,
    ...over,
});

const detail = (owed: ContractView[], over: Partial<MemberDetail> = {}): MemberDetail => ({
    id: 1,
    address: '0x' + '11'.repeat(20),
    keys: [],
    status: 'active',
    debt: 0,
    balance: 0,
    joined_epoch: 0,
    is_validator: false,
    consensus_key: null,
    owes: [],
    owed,
    ...over,
});

const button = (container: HTMLElement, text: string) =>
    [...container.querySelectorAll('button')].find((b) => b.textContent?.trim() === text) as HTMLButtonElement;

describe('leaving the community', () => {
    it('names the IOUs others still owe the member, and that their payments go to the reserve', () => {
        myMember.set(detail([iou(1), iou(2, { owed: 'purchase', community_part: 30, creditor_part: 2.5, outstanding: 32.5 })]));
        const { container } = render(AccountActions);
        expect(container.textContent).toContain(
            "IOUs others still owe you (12.50) are given up: what they pay on them goes to the community's reserve.",
        );
    });

    it('names the negative debt a suspended member gives up, and that it goes to the reserve', () => {
        myMember.set(detail([iou(1)], { status: 'suspended', balance: 120 }));
        const { container } = render(AccountActions);
        expect(container.textContent).toContain(
            "You are suspended and cannot spend the negative debt you hold (120.00): leaving gives it up, and it goes to the community's reserve.",
        );
        expect(container.textContent).toContain('IOUs others still owe you (10.00) are given up');
    });

    it('says nothing of a balance to an active member, who spends it first', () => {
        myMember.set(detail([], { status: 'active', balance: 120 }));
        const { container } = render(AccountActions);
        expect(container.textContent).not.toContain('You are suspended');
    });

    it('says nothing of a balance to a suspended member holding none', () => {
        myMember.set(detail([], { status: 'suspended', balance: 0 }));
        const { container } = render(AccountActions);
        expect(container.textContent).not.toContain('You are suspended');
    });

    it('says in the help that an active member spends its negative debt first and a suspended one gives it to the reserve', () => {
        myMember.set(detail([]));
        const { container } = render(AccountActions);
        expect(container.textContent).toContain(
            "hold no negative debt while you are active — spend it first; if you are suspended, what you hold goes to the community's reserve",
        );
    });

    it('says nothing of IOUs where none is owed to the member', () => {
        myMember.set(detail([]));
        const { container } = render(AccountActions);
        expect(container.textContent).not.toContain('IOUs others still owe you');
    });

    it('asks a fresh proof before the exit is sent, and sends it once proved', async () => {
        myMember.set(detail([iou(1)]));
        const { container } = render(AccountActions);
        await fireEvent.click(button(container, 'Leave the community'));
        await waitFor(() => expect(container.textContent).toContain('You leave the community'));
        expect(sendMock).not.toHaveBeenCalled();
        await fireEvent.click(button(container, 'Confirm'));
        await waitFor(() => expect(sendMock).toHaveBeenCalledOnce());
        expect((sendMock.mock.calls[0][0] as { tx: unknown }).tx).toEqual({ Exit: { member: 1 } });
    });

    it('sends nothing when the proof is cancelled', async () => {
        myMember.set(detail([]));
        const { container } = render(AccountActions);
        await fireEvent.click(button(container, 'Leave the community'));
        await waitFor(() => expect(container.textContent).toContain('You leave the community'));
        await fireEvent.click(button(container, 'Cancel'));
        await waitFor(() => expect(container.textContent).not.toContain('You leave the community'));
        expect(sendMock).not.toHaveBeenCalled();
    });
});
