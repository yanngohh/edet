/**
 * **The inbox names a request's counterparty by what the validators signed, and
 * signs a purchase only for a seller they named.** A request that has this
 * member PAY a seller names that seller by id, and the line shows the id by the
 * address the reading node lists for it. A node that listed the real seller's
 * address on an accomplice's row would have the member co-sign a purchase from
 * the accomplice (`lib/confirm.ts::confirmIdentity`). So the counterparty
 * carries the existing unconfirmed mark with its named cause, and where this
 * member is the BUYER the Sign button is held and the signature refuses
 * (`lib/submit.ts::signPending`).
 *
 * Mutations that bite: drop `<ConfirmMark status={identityOf(e)} />` (the mark
 * cases); drop `|| sellerHeld(e)` from the Sign button (the forged case reads an
 * enabled button); pass `true` instead of `sellerNamed(e)` to `signPending`
 * (the honest case reads the flag it was given); make `sellerHeld` ignore which
 * side the member is (the seller case reads a held button).
 */
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { addMessages, init } from 'svelte-i18n';
import { fireEvent, render } from '@testing-library/svelte';
import { get, writable } from 'svelte/store';

import en from '../../locales/en.json';
import { identityFigures } from '../../lib/confirm';

const vouched = vi.hoisted(() => ({ value: null as string | null, paths: [] as string[] }));
vi.mock('../../lib/vouch', async (orig) => ({
    ...(await orig<typeof import('../../lib/vouch')>()),
    confirmedRead: vi.fn(async (_nodes: string[], path: string) => {
        vouched.paths.push(path);
        return vouched.value;
    }),
}));

vi.mock('../../lib/actors', async (orig) => {
    const { writable } = await import('svelte/store');
    return {
        ...(await orig<typeof import('../../lib/actors')>()),
        currentActorId: writable<number | null>(1),
        pendingIdentity: writable<Uint8Array | null>(null),
        heldSecret: () => new Uint8Array(32).fill(7),
        holdsSecret: () => true,
    };
});

const submit = vi.hoisted(() => ({
    signPending: vi.fn(async () => true),
    signPendingAsKey: vi.fn(async () => true),
    declinePending: vi.fn(async () => true),
    declinePendingAsKey: vi.fn(async () => true),
    checkPending: vi.fn(async () => ({ ok: true })),
    envelopeRefusal: vi.fn(() => null),
    pendingCoverage: vi.fn(() => 'covers'),
}));
vi.mock('../../lib/submit', async (orig) => ({ ...(await orig<typeof import('../../lib/submit')>()), ...submit }));

import Requests from '../requests/Requests.svelte';
import { asKey, asMember, type PendingEntryView } from '../../lib/api';
import { currentActorId, pendingIdentity } from '../../lib/actors';
import { customChainId, customValidatorSet, membersList, networkId, networkView, pendingView } from '../../lib/node';
import { viewerChain } from '../../lib/viewer';

const REAL = '0x' + 'aa'.repeat(20);
const ACCOMPLICE_OWN = '0x' + 'cc'.repeat(20);
const ME = 1;
/** A seller of its own per case: a confirmation is cached per account and shown address (`confirm.ts`). */
let SELLER = 1;

beforeAll(() => {
    addMessages('en', en as never);
    init({ fallbackLocale: 'en', initialLocale: 'en' });
});

beforeEach(() => {
    SELLER += 1;
    vouched.paths = [];
    for (const fn of Object.values(submit)) fn.mockClear();
    networkId.set('custom');
    customChainId.set('edet-test');
    customValidatorSet.set('a'.repeat(64));
    viewerChain.set('edet-test');
    networkView.set({ chain_id: 'edet-test', epoch: 10, dust: 0.01 } as never);
    (currentActorId as ReturnType<typeof writable<number | null>>).set(ME);
    (pendingIdentity as ReturnType<typeof writable<Uint8Array | null>>).set(null);
});

afterEach(() => {
    pendingView.set(null);
    membersList.set([]);
});

function entry(tx: Record<string, unknown>, over: Partial<PendingEntryView> = {}): PendingEntryView {
    return {
        digest: 'ab'.repeat(32),
        tx,
        nonce: [1],
        not_after_epoch: 40,
        required: [asMember(SELLER), asMember(ME)],
        min_sigs: 2,
        initiator: SELLER,
        created_secs: 1,
        signed_by: [asMember(SELLER)],
        ...over,
    } as PendingEntryView;
}
const sale = (seller: unknown, buyer: unknown) => ({ Sale: { seller, buyer, amount: 5, maturity_epochs: 30, arb: null } });

/**
 * Which address the node lists for the seller's id, and which the validators
 * signed for it: the honest node lists the signed one.
 */
function show(e: PendingEntryView, listed: string, signed: string, id = SELLER) {
    vouched.value = identityFigures({ id, address: signed });
    membersList.set([
        { id: ME, address: '0x' + '11'.repeat(20) } as never,
        { id, address: listed } as never,
    ]);
    pendingView.set({ awaiting_me: [e], mine: [] } as never);
    const r = render(Requests);
    const button = (label: string) => [...r.container.querySelectorAll('button')].find((b) => b.textContent?.trim() === label) as HTMLButtonElement;
    return { ...r, sign: () => button('Sign') };
}

describe('a request that has this member pay a seller', () => {
    it('shows no mark and signs, naming the seller, when the validators signed the address listed', async () => {
        const { sign, container } = show(entry(sale(asMember(SELLER), asMember(ME))), REAL, REAL);
        await vi.waitFor(() => expect(container.querySelector('.request-head .mark')).toBeNull());
        await vi.waitFor(() => expect(sign().disabled).toBe(false));
        await fireEvent.click(sign());
        await vi.waitFor(() => expect(submit.signPending).toHaveBeenCalled());
        expect((submit.signPending.mock.calls[0] as unknown[])[1]).toBe(true);
    });

    it('marks the counterparty and holds the signature when the node lists another address for the id', async () => {
        // The real seller's address listed on the accomplice's row: the validators signed the accomplice's own.
        const { sign, container } = show(entry(sale(asMember(SELLER), asMember(ME))), REAL, ACCOMPLICE_OWN);
        await vi.waitFor(() => expect(container.querySelector('.request-head .mark.unconfirmed')).not.toBeNull());
        // The existing mark, with the cause this device's own set gives it.
        expect(container.querySelector('.request-head .mark.unconfirmed')!.textContent).toContain('Not confirmed');
        expect(sign().disabled).toBe(true);
        expect(container.textContent).toContain('The validators have not named this seller');
        // A click that got past the held button still reaches the signature with the answer no.
        await fireEvent.click(sign());
        expect((submit.signPending.mock.calls[0] as unknown[])[1]).toBe(false);
    });

    it('holds it while the validators have not answered, which is no answer', async () => {
        vouched.value = null;
        membersList.set([{ id: SELLER, address: REAL } as never]);
        pendingView.set({ awaiting_me: [entry(sale(asMember(SELLER), asMember(ME)))], mine: [] } as never);
        const r = render(Requests);
        await vi.waitFor(() => expect(r.container.querySelector('.request-head .mark.unconfirmed')).not.toBeNull());
        const sign = [...r.container.querySelectorAll('button')].find((b) => b.textContent?.trim() === 'Sign') as HTMLButtonElement;
        expect(sign.disabled).toBe(true);
    });

    it('signs on the reading node\'s word where nothing on the network can ever confirm', async () => {
        customValidatorSet.set('');
        vouched.value = null;
        const { sign } = show(entry(sale(asMember(SELLER), asMember(ME))), REAL, REAL);
        await vi.waitFor(() => expect(sign().disabled).toBe(false));
        await fireEvent.click(sign());
        await vi.waitFor(() => expect(submit.signPending).toHaveBeenCalled());
        expect((submit.signPending.mock.calls[0] as unknown[])[1]).toBe(true);
    });

    it('from a device with no account is held and signs as the key the same way', async () => {
        const secret = Uint8Array.from({ length: 32 }, (_, i) => i + 1);
        (currentActorId as ReturnType<typeof writable<number | null>>).set(null);
        (pendingIdentity as ReturnType<typeof writable<Uint8Array | null>>).set(secret);
        const { derivePublicKey } = await import('../../lib/crypto');
        const mine = asKey(Array.from(derivePublicKey(secret)));
        const e = entry(sale(asMember(SELLER), mine), { required: [asMember(SELLER), mine] });
        // The node lists the accomplice's address on the seller's row, then the seller's own.
        const { sign, container } = show(e, ACCOMPLICE_OWN, REAL);
        await vi.waitFor(() => expect(container.querySelector('.request-head .mark.unconfirmed')).not.toBeNull());
        expect(sign().disabled).toBe(true);
        membersList.set([{ id: SELLER, address: REAL } as never]);
        await vi.waitFor(() => expect(sign().disabled).toBe(false));
        await fireEvent.click(sign());
        await vi.waitFor(() => expect(submit.signPendingAsKey).toHaveBeenCalled());
        expect((submit.signPendingAsKey.mock.calls[0] as unknown[])[2]).toBe(true);
        expect(get(pendingIdentity)).not.toBeNull();
    });
});

describe('a request that has this member SELL', () => {
    it('shows the same mark for the buyer and does not hold the signature', async () => {
        const e = entry(sale(asMember(ME), asMember(SELLER)), { initiator: SELLER, required: [asMember(ME), asMember(SELLER)] });
        const { sign, container } = show(e, REAL, ACCOMPLICE_OWN);
        await vi.waitFor(() => expect(container.querySelector('.request-head .mark.unconfirmed')).not.toBeNull());
        expect(sign().disabled).toBe(false);
        expect(container.textContent).not.toContain('The validators have not named this seller');
    });
});

describe('a request that is not a sale between members', () => {
    it('asks nobody about a seller named by key', async () => {
        const seller = asKey(Array(32).fill(9));
        const { sign, container } = show(entry(sale(seller, asMember(ME)), { required: [seller, asMember(ME)] }), REAL, ACCOMPLICE_OWN, 3);
        await vi.waitFor(() => expect(sign().disabled).toBe(false));
        expect(vouched.paths.filter((p) => p.startsWith('/member/'))).toEqual([]);
        expect(container.textContent).not.toContain('have not named this seller');
    });
});
