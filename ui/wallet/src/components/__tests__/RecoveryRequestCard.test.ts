/**
 * **A recovery request is signed only by a seed member of the ledger it
 * recovers, and never where the validators contradict it**; what is signed
 * is the digest this device computes, handed back as one code and kept
 * nowhere. And the intake shows nothing of it until a request arrives.
 *
 * Mutations that bite: make `recovery.ts::headClass` answer `confirmed` for
 * any head and the contradicted request signs; drop `reading` from the Sign
 * button's guard and a request signs before the validators have answered;
 * read the seed off a detail without asking whose it is and an identity with
 * no seed signs on another's row.
 */
import { beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { addMessages, init } from 'svelte-i18n';
import { cleanup, fireEvent, render, waitFor } from '@testing-library/svelte';
import { get } from 'svelte/store';

vi.mock('../../lib/vouch', async (orig) => ({
    ...(await orig<typeof import('../../lib/vouch')>()),
    confirmedRead: vi.fn(),
}));

// jsdom draws no canvas; what the QR is asked to carry is the point.
vi.mock('qrcode', async (orig) => {
    const real = ((await orig()) as { default: typeof import('qrcode') }).default;
    return { default: { ...real, toCanvas: vi.fn(async () => {}) } };
});

import QRCode from 'qrcode';
import RecoveryRequestCard from '../RecoveryRequestCard.svelte';
import OfferIntake from '../OfferIntake.svelte';
import * as vouch from '../../lib/vouch';
import { currentActorId, keyring } from '../../lib/actors';
import { customChainId, myMember, networkId, networkView } from '../../lib/node';
import { confirmedHeights } from '../../lib/vouch';
import {
    buildRecoveryRequest,
    calendarDay,
    encodeRecoverySet,
    parseAssentCode,
    recoveryRequest,
    requestDigest,
    signedRecoveries,
    type RecoveryRequest,
} from '../../lib/recovery';
import { setFingerprint } from '../../lib/attest';
import { forgetValidatorNames } from '../../lib/validators';
import { scannedOffers } from '../../lib/offer';
import { derivePublicKey, hexToBytes, verifyDigest } from '../../lib/crypto';
import { errorStore } from '../../common/errorStore';
import { resetProofForTests } from '../../lib/reauth';

const CHAIN = 'edet-test';
const SECRET = hexToBytes('42'.repeat(32));
/** The new set: member 5 keeps its key at power 3, a key the ledger does not register at power 1. */
const KEPT = 'c5'.repeat(32);
const NEW_KEY = 'e9'.repeat(32);
const SET = [
    { key: KEPT, power: 3 },
    { key: NEW_KEY, power: 1 },
];
const REQ: RecoveryRequest = {
    from: CHAIN,
    height: 77,
    appHash: 'ab'.repeat(32),
    to: 'edet-test-2',
    fingerprint: setFingerprint(SET),
    set: SET,
    day: 20000,
};
const SAME = `77:${'ab'.repeat(32)}`;

const read = vi.mocked(vouch.confirmedRead);

beforeAll(() => {
    addMessages('en', {});
    init({ fallbackLocale: 'en', initialLocale: 'en' });
});

beforeEach(() => {
    networkId.set('custom');
    customChainId.set(CHAIN);
    networkView.set({ chain_id: CHAIN, epoch: 5 } as any);
    currentActorId.set(3);
    myMember.set({ id: 3, seed: { declared: 500, committed: 0 } } as any);
    keyring.set({ 3: Array.from(SECRET) } as any);
    confirmedHeights.set({});
    signedRecoveries.set([]);
    recoveryRequest.set(null);
    scannedOffers.set([]);
    errorStore.clearErrors();
    read.mockReset();
    resetProofForTests();
    forgetValidatorNames();
});

const button = (container: HTMLElement, text: string) =>
    [...container.querySelectorAll('button')].find((b) => b.textContent?.trim() === text) as HTMLButtonElement;

async function shown(req: RecoveryRequest, answer: Promise<string | null>, wait: string): Promise<HTMLElement> {
    read.mockReturnValue(answer as any);
    recoveryRequest.set(req);
    const { container } = render(RecoveryRequestCard, { props: { request: req } });
    await waitFor(() => expect(container.textContent).toContain(wait));
    return container;
}

describe('a recovery request', () => {
    /**
     * **The card shows who the new set gives the power to**, beside the
     * fingerprint: each key named by the member whose own row the validators
     * confirm holds it, else as a key, with its power and share.
     * Mutations that bite: drop the list from the card, or name a key from a
     * row nobody confirmed (`validators.ts::membersOfKeys`).
     */
    it('lists every validator of the new set with its power and share, named where the validators confirm it', async () => {
        networkView.set({ chain_id: CHAIN, epoch: 5, validators: [5, 6] } as any);
        read.mockImplementation(((_nodes: string[], path: string, _chain: string, pick: (b: any) => unknown) => {
            if (path === '/head') return Promise.resolve(SAME);
            // Member 5's row, confirmed, holds the kept key; member 6's is
            // confirmed by nobody.
            if (path === '/member/5') return Promise.resolve(pick({ id: 5, consensus_key: KEPT }));
            return Promise.resolve(null);
        }) as any);
        recoveryRequest.set(REQ);
        const { container } = render(RecoveryRequestCard, { props: { request: REQ } });
        await waitFor(() => expect(container.textContent).toContain('The validators confirm it'));
        await waitFor(() => expect(container.querySelector('.set li')?.textContent).not.toContain('Key'));
        const rows = [...container.querySelectorAll('.set li')].map((li) => li.textContent?.trim());
        expect(rows).toHaveLength(2);
        expect(rows[0]).toMatch(/: power 3, 75(\.0)?% of the power$/);
        expect(rows[0]).not.toContain('Key');
        expect(rows[1]).toBe(`Key ${NEW_KEY.slice(0, 12)}…: power 1, 25.0% of the power; no member's account this device could confirm names it`);
        expect(read.mock.calls.map((c) => c[1]).sort()).toEqual(['/head', '/member/5', '/member/6']);
        expect(container.textContent).toContain('your signature accepts this set and no other');
    });

    it('confirmed by the validators, signs the digest this device computes and hands it back as one code', async () => {
        const container = await shown(REQ, Promise.resolve(SAME), 'The validators confirm it');
        expect(container.textContent).toContain(`re-found the ledger ${CHAIN} from block 77`);
        expect(container.textContent).toContain(`(${REQ.fingerprint.slice(0, 16)}…)`);
        // Asked of the declared nodes, anonymously, at /head on the frozen chain.
        expect(read.mock.calls[0][1]).toBe('/head');
        expect(read.mock.calls[0][2]).toBe(CHAIN);
        expect(read.mock.calls[0][5]?.('http://x')).toBeNull();
        const sign = button(container, 'Sign');
        expect(sign.disabled).toBe(false);
        await fireEvent.click(sign);
        // A fresh proof first, naming what the assent does (`reauth.ts`).
        await waitFor(() => expect(container.textContent).toContain('This puts your seed behind re-founding the ledger'));
        expect(container.querySelector('code.assent')).toBeNull();
        await fireEvent.click(button(container, 'Confirm'));
        await waitFor(() => expect(container.querySelector('code.assent')).not.toBeNull());
        const code = container.querySelector('code.assent')?.textContent ?? '';
        const assent = parseAssentCode(code)!;
        expect(assent.member).toBe(3);
        expect(assent.to).toBe(REQ.to);
        expect(verifyDigest(hexToBytes(assent.sigHex), requestDigest(REQ, 3), derivePublicKey(SECRET))).toBe(true);
        // The QR carries the same code as the text.
        await waitFor(() => expect(vi.mocked(QRCode.toCanvas).mock.calls.at(-1)?.[1]).toBe(code));
        expect(container.textContent).toContain('Send this code to whoever runs the recovery');
        await fireEvent.click(button(container, 'Done'));
        expect(get(recoveryRequest)).toBeNull();
    });

    /** Mutation that bites: drop `reauth.ask` from `sign`; nobody is asked
     *  (the proof `guarded.ts::signRecoveryAssent` spends is `reauth.test.ts`'s). */
    it('hands out no code when the proof is cancelled', async () => {
        const container = await shown(REQ, Promise.resolve(SAME), 'The validators confirm it');
        await fireEvent.click(button(container, 'Sign'));
        await waitFor(() => expect(container.textContent).toContain('This puts your seed behind re-founding the ledger'));
        await fireEvent.click(button(container, 'Cancel'));
        await waitFor(() => expect(container.textContent).not.toContain('This puts your seed behind re-founding the ledger'));
        expect(container.querySelector('code.assent')).toBeNull();
    });

    /**
     * **A second request for a state this member already assented to
     * re-founding says so before it is signed**, and signs all the same: two
     * re-foundings of one state split the community, but a first that never
     * started is a reason to sign a second, so it is a notice and never a
     * refusal. It names what was assented to (another chain, or the same chain
     * under another validator set), and says nothing of the same request again,
     * of another block of the ledger, or to another member.
     *
     * Mutations that bite: drop `rememberAssent` from `signRecoveryAssent`
     * (the second request is told nothing); refuse to sign beside the notice
     * (the last step); match on the chain alone, and the same state under
     * another block is told it too.
     */
    it('for a state already assented to as another ledger, says so before it signs, and signs', async () => {
        const first = await shown(REQ, Promise.resolve(SAME), 'The validators confirm it');
        expect(first.textContent).not.toContain('You already signed');
        await fireEvent.click(button(first, 'Sign'));
        await waitFor(() => expect(first.textContent).toContain('This puts your seed behind re-founding the ledger'));
        await fireEvent.click(button(first, 'Confirm'));
        await waitFor(() => expect(first.querySelector('code.assent')).not.toBeNull());
        expect(get(signedRecoveries)).toEqual([
            { member: 3, from: CHAIN, height: 77, appHash: 'ab'.repeat(32), to: 'edet-test-2', fingerprint: REQ.fingerprint },
        ]);
        cleanup();

        // The same request again, scanned a second time: nothing to say.
        const again = await shown(REQ, Promise.resolve(SAME), 'The validators confirm it');
        expect(again.textContent).not.toContain('You already signed');
        cleanup();

        // The same state as another ledger.
        const other = { ...REQ, to: 'edet-test-3' };
        const container = await shown(other, Promise.resolve(SAME), 'The validators confirm it');
        expect(container.textContent).toContain(
            'You already signed a request to re-found block 77 of the ledger edet-test as the ledger edet-test-2.',
        );
        expect(container.textContent).toContain('Two re-foundings of one state split the community');
        const sign = button(container, 'Sign');
        expect(sign.disabled).toBe(false);
        await fireEvent.click(sign);
        await waitFor(() => expect(container.textContent).toContain('This puts your seed behind re-founding the ledger'));
        await fireEvent.click(button(container, 'Confirm'));
        await waitFor(() => expect(container.querySelector('code.assent')).not.toBeNull());
        cleanup();

        // The same ledger under another validator set.
        const set = [{ key: KEPT, power: 5 }];
        const reset = { ...REQ, set, fingerprint: setFingerprint(set) };
        const third = await shown(reset, Promise.resolve(SAME), 'The validators confirm it');
        expect(third.textContent).toContain('as the ledger edet-test-2, under another validator set');
        expect(third.textContent).toContain(`(${REQ.fingerprint.slice(0, 16)}…)`);
        cleanup();

        // Another block of the same ledger is another state; another member
        // of this device has assented to nothing.
        const later = { ...REQ, height: 78, to: 'edet-test-4' };
        const block = await shown(later, Promise.resolve(`78:${'ab'.repeat(32)}`), 'The validators confirm it');
        expect(block.textContent).not.toContain('You already signed');
        cleanup();
        currentActorId.set(4);
        myMember.set({ id: 4, seed: { declared: 500, committed: 0 } } as any);
        const member = await shown(other, Promise.resolve(SAME), 'The validators confirm it');
        expect(member.textContent).not.toContain('You already signed');
    });

    it('waits for the validators before it may sign', async () => {
        const container = await shown(REQ, new Promise(() => {}), 'Asking the validators’ nodes');
        expect(button(container, 'Sign').disabled).toBe(true);
    });

    it('unconfirmed, says so and may be signed', async () => {
        const container = await shown(REQ, Promise.resolve(null), 'Nothing confirms it yet');
        expect(button(container, 'Sign').disabled).toBe(false);
    });

    /**
     * **A contradicted card names the nodes that contradict it** (the per-node
     * answers `confirmedRead` reports), and says what a member told the chain
     * stopped at the request's block does: remove those nodes, read again.
     * Mutation that bites: drop the list from the card.
     */
    it('contradicted, lists what each node answered and marks the ones that contradict', async () => {
        read.mockImplementation(((...args: any[]) => {
            const each = args[8] as (reads: vouch.NodeRead<string>[]) => void;
            each([
                { url: 'http://honest', value: SAME, vouch: { key: 'aa'.repeat(32), height: 77 }, inSet: true, fault: null },
                {
                    url: 'http://unwilling',
                    value: `87:${'ee'.repeat(32)}`,
                    vouch: { key: 'bb'.repeat(32), height: 87 },
                    inSet: true,
                    fault: null,
                },
                { url: 'http://gone', value: null, vouch: null, inSet: false, fault: 'unreachable' },
            ]);
            args[7]?.(87);
            return Promise.resolve(`87:${'ee'.repeat(32)}`);
        }) as any);
        recoveryRequest.set(REQ);
        const { container } = render(RecoveryRequestCard, { props: { request: REQ } });
        await waitFor(() => expect(container.textContent).toContain('The validators contradict it'));
        const items = [...container.querySelectorAll('.answers li')].map((li) => li.textContent?.trim());
        expect(items).toEqual([
            'http://honest: block 77, the one this request names',
            `http://unwilling: block 87 (${'ee'.repeat(6)}…), which contradicts this request`,
            'http://gone: no answer signed by a validator this device knows',
        ]);
        expect(container.textContent).toContain('remove their addresses in Settings');
        expect(button(container, 'Sign').disabled).toBe(true);
    });

    it('contradicted by the validators, names the block they serve and cannot be signed', async () => {
        const container = await shown(REQ, Promise.resolve(`80:${'ee'.repeat(32)}`), 'The validators contradict it');
        expect(container.textContent).toContain('serve block 80 as the last');
        const sign = button(container, 'Sign');
        expect(sign.disabled).toBe(true);
        await fireEvent.click(sign);
        expect(container.querySelector('code.assent')).toBeNull();
    });

    it('read past its block by more than a third, is contradicted though no single value came back', async () => {
        read.mockImplementation(async (...args: any[]) => {
            args[7]?.(80);
            return null;
        });
        recoveryRequest.set(REQ);
        const { container } = render(RecoveryRequestCard, { props: { request: REQ } });
        await waitFor(() => expect(container.textContent).toContain('The validators contradict it'));
        expect(container.textContent).toContain('serve block 80 as the last');
        expect(button(container, 'Sign').disabled).toBe(true);
    });

    /** Mutation that bites: drop `lastSeen` from the verdict's context and a
     *  request for block 77 signs on a device that last saw 1000 confirmed. */
    it('for a block below the highest this device saw confirmed, shows both heights and cannot be signed, though nothing confirms it now', async () => {
        confirmedHeights.set({ [CHAIN]: 1000 });
        const container = await shown(REQ, Promise.resolve(null), 'last saw the validators confirm block 1000');
        expect(container.textContent).toContain('past block 77');
        expect(container.textContent).not.toContain('Nothing confirms it yet');
        expect(button(container, 'Sign').disabled).toBe(true);
        await fireEvent.click(button(container, 'Sign'));
        expect(container.querySelector('code.assent')).toBeNull();
    });

    it('for another ledger, is not checked against this one and cannot be signed', async () => {
        const other = { ...REQ, from: 'edet-other', to: 'edet-other-2' };
        recoveryRequest.set(other);
        const { container } = render(RecoveryRequestCard, { props: { request: other } });
        expect(container.textContent).toContain('This request is for the ledger edet-other');
        expect(read).not.toHaveBeenCalled();
        expect(button(container, 'Sign').disabled).toBe(true);
    });

    it('dated a day not come yet, cannot be signed', async () => {
        const tomorrow = { ...REQ, day: calendarDay(Date.now(), 86_400, 600) + 1 };
        const container = await shown(tomorrow, Promise.resolve(`77:${'ab'.repeat(32)}`), 'has not come yet');
        expect(button(container, 'Sign').disabled).toBe(true);
    });

    it('to an identity with no seed, says only a seed member’s signature counts', async () => {
        myMember.set({ id: 3 } as any);
        const container = await shown(REQ, Promise.resolve(SAME), 'this identity holds no seed');
        expect(button(container, 'Sign').disabled).toBe(true);
        expect(container.textContent).not.toContain('Signing puts your seed behind');
    });

    it('to an identity with no seed, says nothing of putting a seed behind it whichever check refuses first', async () => {
        myMember.set({ id: 3 } as any);
        const tomorrow = { ...REQ, day: calendarDay(Date.now(), 86_400, 600) + 1 };
        const container = await shown(tomorrow, Promise.resolve(SAME), 'has not come yet');
        expect(container.textContent).not.toContain('Signing puts your seed behind');
    });

    it('does not read the seed off another identity’s detail', async () => {
        myMember.set({ id: 4, seed: { declared: 500, committed: 0 } } as any);
        const container = await shown(REQ, Promise.resolve(SAME), 'this identity holds no seed');
        expect(button(container, 'Sign').disabled).toBe(true);
    });

    it('dismissed, keeps nothing', async () => {
        const container = await shown(REQ, Promise.resolve(SAME), 'The validators confirm it');
        await fireEvent.click(button(container, 'Dismiss'));
        expect(get(recoveryRequest)).toBeNull();
    });
});

describe('the buyer’s-code intake', () => {
    async function paste(container: HTMLElement, text: string) {
        const input = container.querySelector('input') as HTMLInputElement;
        await fireEvent.input(input, { target: { value: text } });
        await fireEvent.click(button(container, 'Add'));
    }

    it('says nothing of a recovery until a request arrives, then shows it and no buyer’s code', async () => {
        read.mockReturnValue(Promise.resolve(SAME) as any);
        const { container } = render(OfferIntake);
        expect(container.textContent?.toLowerCase()).not.toContain('recover');
        await paste(container, buildRecoveryRequest(REQ));
        expect(get(recoveryRequest)).toEqual(REQ);
        expect(get(scannedOffers)).toEqual([]);
        await waitFor(() => expect(container.textContent).toContain('The validators confirm it'));
        expect((container.querySelector('input') as HTMLInputElement).value).toBe('');
    });

    /** Mutation that bites: drop the fingerprint check from
     *  `recovery.ts::parseRecoveryRequest`; the card opens on a set the
     *  assent does not sign. */
    it('refuses a request whose set does not hash to the fingerprint it signs', async () => {
        const { container } = render(OfferIntake);
        const swapped = buildRecoveryRequest(REQ).replace(
            /&s=[^&]*/,
            `&s=${encodeRecoverySet([{ key: KEPT, power: 1 }, { key: NEW_KEY, power: 3 }])}`,
        );
        await paste(container, swapped);
        expect(get(recoveryRequest)).toBeNull();
        expect(get(errorStore).map((e: any) => e.message)).toContain(
            'That recovery request cannot be read whole. Ask whoever sent it for the code again.',
        );
    });

    it('says a broken request cannot be read, not that it is no buyer’s code', async () => {
        const { container } = render(OfferIntake);
        await paste(container, buildRecoveryRequest(REQ).replace(/&v=[^&]*/, ''));
        expect(get(recoveryRequest)).toBeNull();
        expect(get(errorStore).map((e: any) => e.message)).toContain(
            'That recovery request cannot be read whole. Ask whoever sent it for the code again.',
        );
    });
});
