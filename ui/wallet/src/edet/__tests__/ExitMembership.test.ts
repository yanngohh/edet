/**
 * **Leaving takes two acts, says what it gives up, and asks a fresh proof
 * before the second is sent.** The first act asks to leave: it is free, it
 * names the day the member can leave (`EXIT_DELAY_EPOCHS` ahead, so every
 * purchase signed against the account with no node answering reaches the
 * ledger first), it is confirmed in a dialog and asks no proof, and Stay
 * calls it off. Once that day has come the second act leaves, and an exit is
 * terminal: the button opens the proof dialog, the plan built only once it is
 * proved (`guarded.ts::exitPlan`), and purchases still waiting on this device
 * are named first.
 *
 * A member may leave while others still owe it IOUs, and what they pay on
 * them goes to the community's reserve once it has (`sale::receive`), so the
 * card names the IOUs before the buttons. A suspended member may not spend
 * the negative debt it holds, and its exit sweeps it into the reserve
 * (`apply::exit`), so the card names that too; an active member is refused
 * until it spends it, and is told nothing of it here. The help for leaving,
 * read by both, says both cases.
 *
 * Mutations that bite: drop the `givenUp` sentence from `AccountActions.svelte`
 * (the IOUs are not named); send the first act without its dialog, or the
 * second without `reauth.ask` (an exit is submitted with nobody asked); offer
 * the second act before its day (the ledger refuses it with ET-LIF-005); send
 * anything but `Stay` from Stay; drop the waiting-purchases warning; drop the
 * `balanceGivenUp` sentence (the suspended member's balance is not named), or
 * read it whatever the status; write the help's clause for an active member
 * alone (a suspended reader is told to spend what it may not).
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
import { myMember, networkView } from '../../lib/node';
import { clearActor } from '../../lib/actors';
import { waitingPurchases, type WaitingPurchase } from '../../lib/cosigned';
import { resetProofForTests } from '../../lib/reauth';
import { asMember, type ContractView, type MemberDetail, type NetworkView } from '../../lib/api';

beforeAll(() => {
    addMessages('en', {});
    init({ fallbackLocale: 'en', initialLocale: 'en' });
});

beforeEach(() => {
    sendMock.mockClear();
    vi.mocked(clearActor).mockClear();
    resetProofForTests();
    window.localStorage.clear();
    networkView.set({ epoch: 100, chain_id: 'edet-test-1' } as unknown as NetworkView);
    waitingPurchases.set([]);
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

    it('asks to leave in a dialog that names the day, with no proof, and leaves nothing yet', async () => {
        myMember.set(detail([]));
        const { container } = render(AccountActions);
        expect(button(container, 'Leave the community')).toBeUndefined();
        await fireEvent.click(button(container, 'Ask to leave'));
        await waitFor(() => expect(container.textContent).toContain('Ask to leave?'));
        expect(container.textContent).toMatch(/You can leave from .+\. Until then you trade as before, and Stay calls it off/);
        expect(sendMock).not.toHaveBeenCalled();
        const asks = [...container.querySelectorAll('button')].filter((b) => b.textContent?.trim() === 'Ask to leave');
        await fireEvent.click(asks[asks.length - 1]);
        await waitFor(() => expect(sendMock).toHaveBeenCalledOnce());
        expect((sendMock.mock.calls[0][0] as { tx: unknown }).tx).toEqual({ Exit: { member: 1 } });
        expect(container.textContent).not.toContain('You leave the community for good');
        expect(clearActor).not.toHaveBeenCalled();
    });

    it('sends nothing when asking to leave is cancelled', async () => {
        myMember.set(detail([]));
        const { container } = render(AccountActions);
        await fireEvent.click(button(container, 'Ask to leave'));
        await waitFor(() => expect(container.textContent).toContain('Ask to leave?'));
        await fireEvent.click(button(container, 'Cancel'));
        await waitFor(() => expect(container.textContent).not.toContain('Ask to leave?'));
        expect(sendMock).not.toHaveBeenCalled();
    });

    it('while the wait runs, names the day and offers Stay alone, which calls it off', async () => {
        myMember.set(detail([], { exit_at: 131 }));
        const { container } = render(AccountActions);
        expect(container.textContent).toMatch(/You asked to leave\. You can leave from .+; until then, Stay calls it off\./);
        expect(button(container, 'Leave the community')).toBeUndefined();
        expect(button(container, 'Ask to leave')).toBeUndefined();
        await fireEvent.click(button(container, 'Stay'));
        await waitFor(() => expect(sendMock).toHaveBeenCalledOnce());
        expect((sendMock.mock.calls[0][0] as { tx: unknown }).tx).toEqual({ Stay: { member: 1 } });
    });

    it('once the day has come, asks a fresh proof before the exit is sent, and sends it once proved', async () => {
        myMember.set(detail([iou(1)], { exit_at: 100 }));
        const { container } = render(AccountActions);
        expect(container.textContent).toContain('You asked to leave, and the wait is over: you can leave now, or stay.');
        expect(button(container, 'Stay')).toBeDefined();
        await fireEvent.click(button(container, 'Leave the community'));
        await waitFor(() => expect(container.textContent).toContain('You leave the community for good'));
        expect(sendMock).not.toHaveBeenCalled();
        await fireEvent.click(button(container, 'Confirm'));
        await waitFor(() => expect(sendMock).toHaveBeenCalledOnce());
        expect((sendMock.mock.calls[0][0] as { tx: unknown }).tx).toEqual({ Exit: { member: 1 } });
        await waitFor(() => expect(clearActor).toHaveBeenCalledOnce());
    });

    it('sends nothing when the proof is cancelled', async () => {
        myMember.set(detail([], { exit_at: 90 }));
        const { container } = render(AccountActions);
        await fireEvent.click(button(container, 'Leave the community'));
        await waitFor(() => expect(container.textContent).toContain('You leave the community for good'));
        await fireEvent.click(button(container, 'Cancel'));
        await waitFor(() => expect(container.textContent).not.toContain('You leave the community for good'));
        expect(sendMock).not.toHaveBeenCalled();
    });

    it('names the purchases still waiting on this device before the member leaves', async () => {
        myMember.set(detail([], { exit_at: 100 }));
        const { container } = render(AccountActions);
        expect(container.textContent).not.toContain('Purchases signed with no node answering still wait');
        // Set once the card reads the store: its first reader loads what this device keeps.
        waitingPurchases.set([
            {
                digestHex: 'aa',
                role: 'seller',
                counterparty: asMember(4),
                amount: 5,
                maturityEpochs: 30,
                notAfterEpoch: 120,
                createdSecs: 0,
                envelope: {} as WaitingPurchase['envelope'],
                code: 'x',
            },
        ]);
        await waitFor(() =>
            expect(container.textContent).toContain(
                'Purchases signed with no node answering still wait on this device: if you leave before they reach the ledger, it refuses them.',
            ),
        );
    });
});
