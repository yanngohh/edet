/**
 * **The page that starts an extension.** Either party of an IOU opens it from
 * the row, sees whom it is with, how much and the date it stands at, names the
 * days to add, sees the new date, and sends it for signature. It builds the
 * ledger's `Extend`, signed by the debtor and the creditor, and hands it to
 * the one write path (`submit.ts::send`), which parks it for the other side.
 *
 * Mutations that bite: build the plan from the typed days without the row's
 * date (the first case reads the wrong epoch); drop `problem !== null` from
 * the button's `disabled` (the far case reads an enabled one); show the form on
 * a row `canExtend` refuses (the covered and expired cases); pass no status
 * of the other party (the departed creditor's case); drop the close
 * dispatch from Cancel (the last case).
 */
import { beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { addMessages, init } from 'svelte-i18n';
import { fireEvent, render } from '@testing-library/svelte';

vi.mock('../../lib/confirm', async (orig) => ({
    ...(await orig<typeof import('../../lib/confirm')>()),
    confirmMember: vi.fn(async () => 'confirmed'),
}));

const submit = vi.hoisted(() => ({
    send: vi.fn(async () => true),
    quoteBond: vi.fn(async () => null),
}));
vi.mock('../../lib/submit', async (orig) => ({ ...(await orig<typeof import('../../lib/submit')>()), ...submit }));

import ExtendContract from '../contracts/ExtendContract.svelte';
import { currentActorId } from '../../lib/actors';
import { contractsList, membersList, myMember, networkView } from '../../lib/node';
import { asMember, type ContractView, type TxPlan } from '../../lib/api';
import { MAX_HORIZON_EPOCHS } from '../../lib/extend';
import en from '../../locales/en.json';

const row = (over: Partial<ContractView> = {}): ContractView => ({
    id: 7,
    debtor: 2,
    creditor: 5,
    outstanding: 30,
    original: 30,
    status: 'active',
    maturity_epoch: 100,
    created_epoch: 10,
    accepted_epoch: 10,
    owed: 'creditor',
    community_part: 0,
    creditor_part: 30,
    in_kind: 30,
    covered: false,
    uncovered: 30,
    ...over,
});

beforeAll(() => {
    addMessages('en', en as never);
    init({ fallbackLocale: 'en', initialLocale: 'en' });
});

beforeEach(() => {
    submit.send.mockClear();
    currentActorId.set(2);
    myMember.set({ id: 2, owes: [], owed: [] } as never);
    networkView.set({ epoch: 60, min_maturity_epochs: 30, epoch_secs: 86_400 } as never);
    contractsList.set([row()]);
    membersList.set([]);
});

const button = (container: HTMLElement, label: string) =>
    [...container.querySelectorAll('button')].find((b) => b.textContent?.includes(label)) as HTMLButtonElement;
const days = (container: HTMLElement) => container.querySelector('input') as HTMLInputElement;

describe('the extension page', () => {
    it('shows the row it moves and sends the debtor’s and the creditor’s Extend for the days typed', async () => {
        const { container } = render(ExtendContract, { props: { id: 7 } });
        const text = container.textContent ?? '';
        // The amount, the date it stands at, and the title.
        expect(text).toContain('Extend contract #7');
        expect(text).toContain('30.00');
        expect(text).toContain('40 days left');
        // One term is the default: the new date is shown before anything is signed.
        expect(days(container).value).toBe('30');
        expect(text).toContain('New due date:');

        await fireEvent.input(days(container), { target: { value: '45' } });
        await fireEvent.click(button(container, 'Send for signature'));
        await vi.waitFor(() => expect(submit.send).toHaveBeenCalledTimes(1));
        const plan = (submit.send.mock.calls[0] as unknown as [TxPlan])[0];
        expect(plan.tx).toEqual({ Extend: { contract: 7, new_maturity_epoch: 145 } });
        expect(plan.signers).toEqual([asMember(2), asMember(5)]);
    });

    it('is the same request when the creditor starts it', async () => {
        currentActorId.set(5);
        myMember.set({ id: 5, owes: [], owed: [] } as never);
        const { container } = render(ExtendContract, { props: { id: 7 } });
        await fireEvent.click(button(container, 'Send for signature'));
        await vi.waitFor(() => expect(submit.send).toHaveBeenCalledTimes(1));
        const plan = (submit.send.mock.calls[0] as unknown as [TxPlan])[0];
        expect(plan.tx).toEqual({ Extend: { contract: 7, new_maturity_epoch: 130 } });
        expect(plan.signers).toEqual([asMember(2), asMember(5)]);
    });

    it('sends nothing for a date past the horizon, and says so', async () => {
        const { container } = render(ExtendContract, { props: { id: 7 } });
        // 60 + 10,000 is the latest day; 100 + 9,901 is one past it.
        await fireEvent.input(days(container), { target: { value: String(60 + MAX_HORIZON_EPOCHS - 100 + 1) } });
        const send = button(container, 'Send for signature');
        expect(send.disabled).toBe(true);
        expect(container.textContent).toContain('further out than the community allows');
        expect(container.textContent).not.toContain('New due date:');
        await fireEvent.click(send);
        expect(submit.send).not.toHaveBeenCalled();
        // The last day is taken.
        await fireEvent.input(days(container), { target: { value: String(60 + MAX_HORIZON_EPOCHS - 100) } });
        expect(button(container, 'Send for signature').disabled).toBe(false);
    });

    it('sends nothing with no days, or none that move the date', async () => {
        const { container } = render(ExtendContract, { props: { id: 7 } });
        for (const value of ['', '0']) {
            await fireEvent.input(days(container), { target: { value } });
            expect(button(container, 'Send for signature').disabled, JSON.stringify(value)).toBe(true);
        }
    });

    it.each([
        ['a covered row', { owed: 'purchase', community_part: 30, creditor_part: 0 } as Partial<ContractView>],
        ['a row in default', { status: 'expired' } as Partial<ContractView>],
        ['a settled row', { status: 'settled' } as Partial<ContractView> ],
    ])('offers nothing to send for %s', (_name, over) => {
        contractsList.set([row(over)]);
        const { container } = render(ExtendContract, { props: { id: 7 } });
        expect(container.textContent).toContain('can no longer be extended');
        expect(button(container, 'Send for signature')).toBeUndefined();
    });

    it('offers nothing to send when the creditor has left, and tells the debtor why', () => {
        membersList.set([{ id: 5, address: null, status: 'exited' } as never]);
        const { container } = render(ExtendContract, { props: { id: 7 } });
        expect(container.textContent).toContain('has left the community');
        expect(container.textContent).toContain('goes to the reserve now');
        expect(container.textContent).not.toContain('can no longer be extended');
        expect(button(container, 'Send for signature')).toBeUndefined();
    });

    it('offers nothing to a member who is neither party', () => {
        currentActorId.set(9);
        const { container } = render(ExtendContract, { props: { id: 7 } });
        expect(container.textContent).toContain('can no longer be extended');
        expect(button(container, 'Send for signature')).toBeUndefined();
    });

    it('can be cancelled, and sends nothing', async () => {
        const closed = vi.fn();
        const { container } = render(ExtendContract, { props: { id: 7 }, events: { close: closed } });
        await fireEvent.click(button(container, 'Cancel'));
        expect(closed).toHaveBeenCalledTimes(1);
        expect(submit.send).not.toHaveBeenCalled();
    });
});
