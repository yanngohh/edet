/**
 * **A scanned code from a member in default says so** (`lib/inDefault.ts`):
 * the buyer named by its key is a member already, and its open default is
 * read off its row, in the request card's words. A code from a key with no
 * account, and one from a member with none, say nothing of it.
 *
 * Mutation that bites: drop the `DefaultNote` from `ScannedOfferCard` (the
 * member in default reads nothing).
 *
 * **Offline, the card says what signing does, or why it will not** — before
 * the member taps: a buyer whose pass validators holding more than a third
 * of the voting power signed, or whose key the validators named to this
 * device, is signed and kept; any other key is refused in one sentence, the
 * Sign button off; and no dry run is asked of a node that is not there.
 *
 * Mutations that bite: show the card offline as online (no word of what
 * happens); leave Sign on for a buyer the device cannot place; ask a dry run
 * offline.
 *
 * **A code names its buyer by key, and a member's key is the member**
 * (`state::sale`): online the card names them and reads the dry run's split
 * as a member's purchase; offline it names them too, as the account their
 * pass names or at the address the validators named. A code made under a
 * pass shows how it is expected to be paid: covered up to what the stretch
 * claims under the pass, paid when it reaches the ledger, and what that rests
 * on; or, on a pass this device cannot count on, why, and that none of it is
 * expected covered. A code made while a node answered carries no pass and
 * prints no split — it is covered as the ledger finds the buyer when it
 * orders it, and the card says that once. A key nobody named is not called a
 * new account offline.
 *
 * Mutations that bite: read the code as signed (`verified.tx`) for the
 * headline and terms (a member reads "a new account", and the dry run's split
 * as a guarantee on the seller's standing); print a split for a code with no
 * offline terms; print one with no word that it is expected, not booked;
 * expect cover on a pass too few validators signed.
 *
 * **A code this device signed already** (the same digest, whatever pass is
 * shown beside it) is said to be signed and waiting, with no split read now
 * and Sign off, so what it expected when it signed is never replaced.
 *
 * Mutations that bite: leave Sign on for it; print the split or the pass's
 * doubt read now beside it.
 */
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { addMessages, init } from 'svelte-i18n';
import { cleanup, render, within } from '@testing-library/svelte';
import { get } from 'svelte/store';

import en from '../../locales/en.json';

vi.mock('../../lib/confirm', async (orig) => ({
    ...(await orig<typeof import('../../lib/confirm')>()),
    confirmMember: vi.fn(async () => 'confirmed'),
}));
vi.mock('../../lib/submit', async (orig) => ({
    ...(await orig<typeof import('../../lib/submit')>()),
    checkOffer: vi.fn(async () => ({ ok: true })),
    acceptOffer: vi.fn(async () => true),
}));
vi.mock('../../lib/actors', async (orig) => {
    const { writable } = await import('svelte/store');
    return { ...(await orig<typeof import('../../lib/actors')>()), currentActorId: writable<number | null>(1) };
});

import ScannedOfferCard from '../ScannedOfferCard.svelte';
import { keyring, rememberSecret, setPendingSecret } from '../../lib/actors';
import { asKey, asMember, type ContractView, type MemberSummary } from '../../lib/api';
import { keepWaiting } from '../../lib/cosigned';
import { memberName, shortAddress } from '../../lib/display';
import { epochDate } from '../../lib/epoch';
import { addressOfKey } from '../../lib/invite';
import { recordNamed } from '../../lib/named';
import { declaredChainId } from '../../lib/networks';
import { contractsList, customChainId, membersList, myMember, networkId, networkView, nodeUp, paramsView } from '../../lib/node';
import type { OfflineTerms, VerifiedOffer } from '../../lib/offer';
import type { Pass } from '../../lib/pass';
import { checkOffer } from '../../lib/submit';
import { knownSet } from '../../lib/vouch';
import { keyOf, shownBy } from '../../lib/__tests__/passFixture';

const KEY = 'bb'.repeat(32);

const verified = (): VerifiedOffer => {
    const buyer = asKey(Array(32).fill(0xbb));
    const tx = { Sale: { seller: asMember(1), buyer, amount: 30, maturity_epochs: 30, arb: null } };
    return {
        offer: {
            chainId: 'edet-test',
            seller: asMember(1),
            buyerKeyHex: KEY,
            amount: 30,
            maturityEpochs: 30,
            arb: null,
            nonce: Array(16).fill(0),
            notAfterEpoch: 120,
            signature: Array(64).fill(0),
        },
        tx: tx as never,
        digestHex: 'cd'.repeat(32),
        buyer,
        me: asMember(1),
    };
};

const member = (id: number, over: Partial<MemberSummary> = {}): MemberSummary => ({
    id,
    address: `0x${String(id).repeat(40)}`,
    keys: [id === 2 ? KEY : 'aa'.repeat(32)],
    status: 'active',
    capacity: 4950,
    backing: 5000,
    debt: 50,
    balance: 0,
    open_default: 0,
    d_in: 80,
    d_out: 80,
    ...over,
});

const unpaid = (id: number, outstanding: number, maturity_epoch: number): ContractView => ({
    id,
    debtor: 2,
    creditor: 1,
    outstanding,
    original: outstanding,
    status: 'expired',
    maturity_epoch,
    created_epoch: 0,
    accepted_epoch: 0,
    owed: 'creditor',
    community_part: 0,
    creditor_part: outstanding,
    in_kind: outstanding,
    covered: false,
    uncovered: outstanding,
});

const shown = () => render(ScannedOfferCard, { props: { verified: verified() } }).container.textContent ?? '';

beforeAll(() => {
    addMessages('en', en as never);
    init({ fallbackLocale: 'en', initialLocale: 'en' });
});

beforeEach(() => {
    networkView.set({ chain_id: 'edet-test', epoch: 100, dust: 0.01, epoch_secs: 86_400, cover_horizon_epochs: 365 } as never);
    paramsView.set({ governed: [] } as never);
    myMember.set({ id: 1, owes: [], owed: [], debt: 0, balance: 0, is_validator: false } as never);
    contractsList.set([]);
});

afterEach(() => {
    membersList.set([]);
    contractsList.set([]);
    myMember.set(null);
});

describe('a scanned code', () => {
    it('from a member in default says the default, and the day where this device holds all of it', () => {
        membersList.set([member(1), member(2, { open_default: 40 })]);
        contractsList.set([unpaid(5, 40, 70)]);
        expect(shown()).toContain(`${get(memberName)(2)} is in default: 40.00 unpaid since ${get(epochDate)(70)}.`);
    });

    it('from a member with no default, or from a key with no account, says nothing of one', () => {
        membersList.set([member(1), member(2)]);
        expect(shown()).not.toContain('is in default');
        membersList.set([member(1)]);
        expect(shown()).not.toContain('is in default');
    });
});

describe('a scanned code while no node answers', () => {
    const TODAY = Math.floor((Date.now() / 1000 - 600) / 86_400);
    const card = () => {
        const v = verified();
        const { container } = render(ScannedOfferCard, {
            props: { verified: { ...v, offer: { ...v.offer, notAfterEpoch: TODAY + 30 } } },
        });
        return {
            container,
            text: container.textContent ?? '',
            sign: within(container).getByRole('button', { name: 'Sign it' }) as HTMLButtonElement,
        };
    };
    const V = [21, 22, 23, 24].map((n) => new Uint8Array(32).fill(n));
    /** A code made under a pass for member 9 and this buyer's key, claiming `[lo, hi)`. */
    const onPass = (signers: Uint8Array[], lo = 0, hi = 3_000) => {
        const chain = declaredChainId(get(networkId), get(customChainId))!;
        // The device signs for the chain it declares, and checks the pass against it.
        networkView.update((v) => ({ ...v!, chain_id: chain }));
        knownSet.set({ chain, fingerprint: 'f', set: V.map((v) => ({ key: keyOf(v), power: 1 })), confirmedAt: Date.now(), anchor: null });
        const pass: Pass = { chainId: chain, member: 9, keys: [KEY], readEpoch: TODAY - 1, goodUntil: TODAY + 2, top: 0, ceiling: 10_000 };
        const offline: OfflineTerms = { passEpoch: TODAY - 1, lo, hi };
        const v = verified();
        const { container } = render(ScannedOfferCard, {
            props: { verified: { ...v, offer: { ...v.offer, notAfterEpoch: TODAY + 29, offline, pass: shownBy(pass, signers) } } },
        });
        return {
            text: container.textContent ?? '',
            sign: within(container).getByRole('button', { name: 'Sign it' }) as HTMLButtonElement,
        };
    };

    beforeEach(() => {
        window.localStorage.clear();
        setPendingSecret(new Uint8Array(32).fill(4));
        networkView.set({ chain_id: 'edet-test', epoch: TODAY, dust: 0.01, epoch_secs: 86_400, v_base: 1000 } as never);
        vi.mocked(checkOffer).mockClear();
        nodeUp.set(false);
    });

    afterEach(() => {
        nodeUp.set(true);
        keyring.set({});
        knownSet.set(null);
    });

    it('from a buyer the validators named to this device says it is kept and sent later', () => {
        recordNamed(2, addressOfKey(declaredChainId(get(networkId), get(customChainId))!, KEY));
        const { text, sign } = card();
        expect(text).toContain('signing keeps it on this device, and it is sent when a node answers');
        expect(sign.disabled).toBe(false);
        expect(checkOffer).not.toHaveBeenCalled();
    });

    it('from any other key says why it cannot be signed, and leaves Sign off', () => {
        const { text, sign } = card();
        expect(text).toContain('this buyer shows no pass this device can count on and is not an account the validators named to it');
        expect(sign.disabled).toBe(true);
    });

    const NOT_SAID_OFFLINE = [
        'covered by the community',
        'paid to you now',
        'Nothing is left to you as an IOU',
        'left as an IOU you hold on',
        'You stand behind it',
        'This trade creates their account',
    ];
    const PAID_LATER =
        "This code was made while a node answered: the community covers it as far as the buyer's capacity reaches when the ledger orders it, and the rest is an IOU you hold alone.";
    const occurrences = (text: string, part: string) => text.split(part).length - 1;

    it('names a buyer the validators named by its address, with no list read, and prints no split', () => {
        const address = addressOfKey(declaredChainId(get(networkId), get(customChainId))!, KEY);
        recordNamed(2, address);
        const { text, container } = card();
        const name = shortAddress(address)!;
        expect(text).toContain(`${name} buys 30.00 from you`);
        // The chip a listed member gets online, at the address named.
        expect(container.querySelector('.from .member-chip')?.getAttribute('title')).toBe(address);
        expect(container.querySelector('.from .member-chip-name')?.textContent).toBe(name);
        expect(text).not.toContain('a new account');
        for (const part of NOT_SAID_OFFLINE) expect(text).not.toContain(part);
        expect(occurrences(text, PAID_LATER)).toBe(1);
    });

    it('names a buyer in the list it last read as that member, and prints no split', () => {
        recordNamed(2, addressOfKey(declaredChainId(get(networkId), get(customChainId))!, KEY));
        membersList.set([member(1), member(2)]);
        const { text } = card();
        expect(text).toContain(`${get(memberName)(2)} buys 30.00 from you`);
        expect(text).not.toContain('a new account');
        for (const part of NOT_SAID_OFFLINE) expect(text).not.toContain(part);
        expect(occurrences(text, PAID_LATER)).toBe(1);
    });

    it('signs a stranger on a pass more than a third of the voting power signed, as the account it names, with the split expected', () => {
        const { text, sign } = onPass(V.slice(0, 2));
        const name = get(memberName)(9);
        expect(text).toContain(`${name} buys 30.00 from you`);
        expect(text).toContain(
            `If it reaches the ledger in time, up to 30.00 is expected to be covered by the community and paid to you: ${name} then owes it to the community, not to you.`,
        );
        expect(text).toContain('If it reaches the ledger in time, nothing is expected to be left to you as an IOU.');
        expect(text).toContain(`Expected, not yet booked. It rests on ${name}'s pass, which validators holding more than a third of the voting power signed`);
        expect(text).not.toContain('paid to you now');
        expect(occurrences(text, PAID_LATER)).toBe(0);
        expect(sign.disabled).toBe(false);
        expect(checkOffer).not.toHaveBeenCalled();
    });

    it('expects the part of the stretch past the pass’s ceiling as an IOU', () => {
        const { text } = onPass(V, 8_000, 11_000);
        expect(text).toContain('If it reaches the ledger in time, up to 20.00 is expected to be covered by the community and paid to you');
        expect(text).toMatch(/10\.00 is left as an IOU you hold on/);
    });

    it('says why it does not count on a pass too few signed, and expects none of it covered from a buyer it can place', () => {
        recordNamed(2, addressOfKey(declaredChainId(get(networkId), get(customChainId))!, KEY));
        const { text, sign } = onPass(V.slice(0, 1));
        const name = shortAddress(addressOfKey(declaredChainId(get(networkId), get(customChainId))!, KEY))!;
        expect(text).toContain(`Validators holding more than a third of the voting power did not sign ${name}'s pass.`);
        expect(text).toContain('Expected, not yet booked: with no pass this device can count on, expect the community to cover none of it.');
        expect(text).not.toContain('is expected to be covered by the community and paid to you');
        expect(sign.disabled).toBe(false);
    });

    it('says a code it signed already is signed and waiting, reads no split, and does not sign it again, whatever pass comes with it', () => {
        rememberSecret(1, new Uint8Array(32).fill(1));
        keepWaiting({
            digestHex: verified().digestHex,
            role: 'seller',
            counterparty: asMember(9),
            amount: 30,
            maturityEpochs: 30,
            notAfterEpoch: TODAY + 29,
            createdSecs: 1,
            envelope: {} as never,
            code: 'edet://signed',
            offline: { passEpoch: TODAY - 1, lo: 0, hi: 3_000 },
            expected: { covered: 30, iou: 0, passEpoch: TODAY - 1, coverUntil: TODAY + 2 },
        });
        for (const signers of [V.slice(0, 2), V.slice(0, 1)]) {
            const { text, sign } = onPass(signers);
            expect(text).toContain('You signed this purchase already: it waits on this device, under Transactions');
            expect(text).not.toContain('is expected to be paid');
            expect(text).not.toContain('did not sign');
            expect(text).not.toContain('signing keeps it on this device');
            expect(sign.disabled).toBe(true);
            cleanup();
        }
    });

    it('refuses a stranger on a pass too few signed', () => {
        const { text, sign } = onPass(V.slice(0, 1));
        expect(text).toContain('this buyer shows no pass this device can count on');
        expect(text).not.toContain('is expected to be paid');
        expect(sign.disabled).toBe(true);
    });

    it('does not call a key nobody named a new account', () => {
        const { text } = card();
        expect(text).toContain('a key this device cannot match to an account (bbbbbbbb…) buys 30.00 from you');
        expect(text).not.toContain('a new account');
        for (const part of NOT_SAID_OFFLINE) expect(text).not.toContain(part);
    });

    it('says nothing of it once a node answers', () => {
        nodeUp.set(true);
        const { text, sign } = card();
        expect(text).not.toContain('No node is answering');
        expect(sign.disabled).toBe(false);
        expect(checkOffer).toHaveBeenCalled();
    });
});

describe("a member's code read online", () => {
    beforeEach(() => {
        vi.mocked(checkOffer).mockResolvedValue({ ok: true, booked: { covered: 20, uncovered: 10 } });
        membersList.set([member(1), member(2, { capacity: 20, balance: 0 })]);
    });

    afterEach(() => {
        vi.mocked(checkOffer).mockResolvedValue({ ok: true });
    });

    it("names the member and reads the dry run's split as a member's purchase", async () => {
        const { container, findByText } = render(ScannedOfferCard, { props: { verified: verified() } });
        const name = get(memberName)(2);
        await findByText(`20.00 covered by the community and paid to you now: ${name} owes it to the community, not to you.`);
        const text = container.textContent ?? '';
        expect(text).toContain(`${name} buys 30.00 from you`);
        expect(text).toContain(`10.00 is left as an IOU you hold on ${name}`);
        expect(text).toContain('They are a member already');
        expect(text).not.toContain('a new account');
        expect(text).not.toContain('on your standing');
        expect(text).not.toContain('This code was made while a node answered');
        expect(text).not.toContain('Expected, not yet booked');
    });
});
