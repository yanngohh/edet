/**
 * **A code made with no node answering says, in view, how it is expected to
 * be paid.** The panel that shows the buyer's code carries one line, outside
 * its help, when the code was made offline: what the community is expected to
 * cover, the IOU, and the last day the cover holds, or, made with no pass,
 * that the community covers none of it. It keeps the line if a node answers
 * while it is open; a newcomer's code, made online, carries none.
 *
 * The form signs the stretch of the member's count it expects covered, under
 * the pass it holds and never past its ceiling, an empty one with no pass,
 * and names no panel.
 *
 * Mutations that bite: put the line back behind the help (it is folded away);
 * read it off `$offline` instead of the moment the code was made (a node
 * answering unsays it); show it for every code (the newcomer's reads it);
 * sign a stretch with no pass, or past the pass's ceiling; offer the panel
 * while no node answers.
 */
import { beforeAll, beforeEach, afterEach, describe, expect, it, vi } from 'vitest';
import { addMessages, init } from 'svelte-i18n';
import { fireEvent, render } from '@testing-library/svelte';
import { writable } from 'svelte/store';

import en from '../../locales/en.json';
import { stubAnswer } from './stubAnswer';

// jsdom draws no canvas; the code itself is not what is under test.
vi.mock('qrcode', async (orig) => {
    const real = ((await orig()) as { default: typeof import('qrcode') }).default;
    return { default: { ...real, toCanvas: vi.fn(async () => {}) } };
});

vi.mock('../../components/AddressInput.svelte', async () => ({
    default: (await import('./AddressInputStub.svelte')).default,
}));

const actor = vi.hoisted(() => ({ me: null as unknown, pending: null as unknown }));
vi.mock('../../lib/actors', async (orig) => {
    const { writable } = await import('svelte/store');
    actor.me = writable<number | null>(1);
    actor.pending = writable<Uint8Array | null>(null);
    return {
        ...(await orig<typeof import('../../lib/actors')>()),
        currentActorId: actor.me,
        pendingIdentity: actor.pending,
        heldSecret: () => new Uint8Array(32).fill(3),
    };
});

/** Today's ledger epoch, for a chain that never halted: the clock is what
 *  an offline device reads the day off. */
const TODAY = Math.floor((Date.now() / 1000 - 600) / 86_400);
const made = {
    open: {
        payload: 'edet://buy?x=1',
        seller: { Member: 7 },
        amount: 5,
        maturityEpochs: 30,
        notAfterEpoch: TODAY + 29,
        createdSecs: 0,
        expected: { covered: 5, iou: 0, passEpoch: TODAY - 1, coverUntil: TODAY + 6 },
    },
    offer: {},
};
const madeNoPass = { ...made, open: { ...made.open, expected: { covered: 0, iou: 5, passEpoch: null, coverUntil: null } } };
const submit = vi.hoisted(() => ({
    send: vi.fn(async () => true),
    precheck: vi.fn(async () => ({ ok: true })),
    composeOffer: vi.fn(async () => null as unknown),
    openInvited: vi.fn(async () => 'refused'),
}));
vi.mock('../../lib/submit', async (orig) => ({ ...(await orig<typeof import('../../lib/submit')>()), ...submit }));

import RecordTrade from '../transactions/RecordTrade.svelte';
import { asKey, asMember, type MemberDetail } from '../../lib/api';
import { myMember, networkView, nodeUp } from '../../lib/node';
import { keptPass, type Pass } from '../../lib/pass';

const MARK = 'Made with no node answering. Expected: 5.00 covered by the community and 0.00 as an IOU you owe the seller, if it reaches the ledger by';
const MARK_NO_PASS = 'Made with no node answering and with no pass: the community covers none of it, and 5.00 is expected as an IOU you owe the seller.';
const PASS: Pass = { chainId: 'edet-test', member: 1, keys: ['11'.repeat(32)], readEpoch: TODAY - 1, goodUntil: TODAY + 2, top: 0, ceiling: 300 };

beforeAll(() => {
    addMessages('en', en as never);
    init({ fallbackLocale: 'en', initialLocale: 'en' });
});

beforeEach(() => {
    window.localStorage.clear();
    submit.composeOffer.mockReset();
    submit.composeOffer.mockResolvedValue(made);
    networkView.set({ chain_id: 'edet-test', epoch: TODAY, dust: 0.01, epoch_secs: 86_400, epoch_offset_secs: 600, pauses: [], min_maturity_epochs: 1 } as never);
    myMember.set({ id: 1, status: 'active', debt: 0, balance: 0, capacity: 50, owes: [], owed: [] } as unknown as MemberDetail);
    (actor.me as ReturnType<typeof writable<number | null>>).set(1);
    (actor.pending as ReturnType<typeof writable<Uint8Array | null>>).set(null);
});

afterEach(() => {
    nodeUp.set(true);
    keptPass.set(null);
});

/** The pass this device holds, set once the form reads the store: its first
 *  reader loads what the device keeps. */
const holdPass = (pass: Pass | null) => keptPass.set(pass ? { shown: { bytes: 'aa', signers: [] }, pass, refusal: null, at: 1 } : null);

async function recorded(party = asMember(7), pass: Pass | null = null) {
    stubAnswer.set({ value: 7, party, confirmed: true });
    const r = render(RecordTrade);
    holdPass(pass);
    await fireEvent.input(r.container.querySelector('.cell-amount input') as HTMLInputElement, { target: { value: '5' } });
    const record = [...r.container.querySelectorAll('button')].find((b) => b.textContent?.includes('Record purchase')) as HTMLButtonElement;
    await fireEvent.click(record);
    await vi.waitFor(() => expect(r.container.querySelector('.offer-panel')).not.toBeNull());
    return r;
}

/** The line, where it is read without opening anything: not inside a help's
 *  folded body, which is rendered `hidden` (`components/Explain.svelte`). */
function markInView(container: HTMLElement, mark = MARK): HTMLElement | null {
    const panel = container.querySelector('.offer-panel') as HTMLElement;
    const line = [...panel.querySelectorAll('p')].find((p) => p.textContent?.includes(mark)) ?? null;
    return line && !line.closest('[hidden]') ? line : null;
}

/** The form with a seller chosen and an amount typed, not yet recorded. */
async function filled(pass: Pass | null = null) {
    stubAnswer.set({ value: 7, party: asMember(7), confirmed: true });
    const r = render(RecordTrade);
    holdPass(pass);
    await fireEvent.input(r.container.querySelector('.cell-amount input') as HTMLInputElement, { target: { value: '5' } });
    await Promise.resolve();
    return r;
}

/**
 * **The buyer's form says how the purchase is expected to be paid while no
 * node answers**, on the pass it holds: "How this is paid" folds the parts as
 * online, the last of them saying they are expected, not booked, and what
 * they rest on; the pass's own line says how far it reaches, or why there is
 * none. No panel is offered.
 *
 * Mutation that bites: hide the parts while no node answers; drop the line
 * that says they are expected; offer the panel; keep the summary that says
 * the seller is paid at once, on the capacity.
 */
describe("the buyer's form", () => {
    const HOW = 'How this is paid';

    it('shows how the purchase is paid while a node answers', async () => {
        const { container } = await filled();
        await vi.waitFor(() => expect(container.textContent).toContain(HOW));
        expect(container.textContent).toContain('Agree on an arbitration panel');
        expect(container.textContent).toContain('Buying pays the seller at once');
    });

    it('says how it is expected to be paid, and what the pass reaches, while no node answers', async () => {
        nodeUp.set(false);
        const { container } = await filled(PASS);
        await vi.waitFor(() => expect(container.textContent).toContain(HOW));
        expect(container.textContent).toContain("Expected, not yet booked. It holds if it reaches the ledger by");
        expect(container.textContent).toMatch(/Your pass, read on .+, is good until .+\. Up to 3\.00 more of what you buy with no node answering can be covered\./);
        expect(container.textContent).not.toContain('Agree on an arbitration panel');
        expect(container.textContent).toContain(
            "Buying with no node answering pays the seller only once the ledger orders it: from your negative debt, then the community's cover, expected only as far as your pass reaches, then an IOU the seller holds.",
        );
        expect(container.textContent).not.toContain('Buying pays the seller at once');
    });

    it('says, with no pass, that the community covers none of it and why there is none', async () => {
        nodeUp.set(false);
        const { container } = await filled(null);
        await vi.waitFor(() => expect(container.textContent).toContain('Expected, not yet booked: with no pass, the community covers none of it.'));
        expect(container.textContent).toContain('You hold no pass yet: this device reads one by itself while a node answers.');
    });
});

describe("the buyer's code panel", () => {
    it('made with no node answering says in view how it is expected to be paid, signing the stretch the pass covers', async () => {
        nodeUp.set(false);
        const { container } = await recorded(asMember(7), PASS);
        expect(submit.composeOffer).toHaveBeenCalled();
        const fields = (submit.composeOffer.mock.calls[0] as unknown[])[0] as { arb: unknown; offline: { terms: unknown; pass: unknown } };
        expect(fields.arb).toBeNull();
        expect(fields.offline.terms).toEqual({ passEpoch: TODAY - 1, lo: 0, hi: 300 });
        expect(fields.offline.pass).not.toBeNull();
        expect(markInView(container)).not.toBeNull();
        expect(container.textContent?.split(MARK).length).toBe(2);
    });

    it('made with no pass signs an empty stretch at the epoch last read, and says the community covers none of it', async () => {
        nodeUp.set(false);
        submit.composeOffer.mockResolvedValue(madeNoPass);
        const { container } = await recorded(asMember(7), null);
        const fields = (submit.composeOffer.mock.calls[0] as unknown[])[0] as { offline: { terms: unknown; pass: unknown } };
        expect(fields.offline.terms).toEqual({ passEpoch: TODAY, lo: 0, hi: 0 });
        expect(fields.offline.pass).toBeNull();
        expect(markInView(container, MARK_NO_PASS)).not.toBeNull();
    });

    it('keeps saying it when a node answers while it is open', async () => {
        nodeUp.set(false);
        const { container } = await recorded(asMember(7), PASS);
        nodeUp.set(true);
        await Promise.resolve();
        expect(markInView(container)).not.toBeNull();
    });

    it("made by a newcomer's key with a node answering says nothing of it", async () => {
        (actor.me as ReturnType<typeof writable<number | null>>).set(null);
        (actor.pending as ReturnType<typeof writable<Uint8Array | null>>).set(Uint8Array.from({ length: 32 }, (_, i) => i + 1));
        const { container } = await recorded(asKey(Array.from({ length: 32 }, () => 9)));
        expect(container.textContent).not.toContain('Made with no node answering');
    });
});
