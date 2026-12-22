/**
 * **The list of purchases waiting for the ledger names each other party.**
 * A seller's device keeps the buyer as the account the validators named for
 * the buyer's key; opened with no node answering, it has read no member list,
 * so the list names that account from the record of named accounts — the
 * member's own nickname for it where there is one, else the address the
 * validators named — and not as a bare number. With the list read, the
 * list's address is the one shown; where the list read does not hold the
 * account (seated after it was read), the address the validators named.
 *
 * Mutations that bite: read `display.ts::addressOf` off the members list
 * alone, and drop the list's own fallback (a cold start offline reads "#5");
 * drop the list's own fallback alone (the account the list read does not
 * hold reads "#5").
 *
 * **Each says how it was expected to be paid, and how the ledger read it
 * when sent**: the split this device expected when it signed and the last
 * day the cover holds in, or that none of it was expected covered with no
 * pass; once sent, the split the ledger's dry run read; and, turned away for
 * a while, that it is sent again by itself. A seller that expected none of it
 * covered under the pass is told so in words, never "up to 0.00".
 *
 * Mutations that bite: drop any of the three lines; date the cover by the
 * window of the code instead of the pass's cover; print the seller's "up to"
 * line with nothing covered.
 *
 * **What the ledger paid at once is said beside its split**, to each side
 * in its own words, and nothing where the cover and the IOU carry all of it;
 * **one the ledger refused, or whose window closed, no longer says what it
 * was expected to book** "if it reaches the ledger by" a day.
 *
 * Mutations that bite: drop the paid sentence from the sent line; show it at
 * 0.00; keep the expected line on a closed item.
 */
import { afterEach, beforeAll, beforeEach, describe, expect, it } from 'vitest';
import { addMessages, init } from 'svelte-i18n';
import { cleanup, render } from '@testing-library/svelte';

import en from '../../locales/en.json';

import WaitingForLedger from '../WaitingForLedger.svelte';
import { chooseActor, clearActor, keyring, rememberSecret } from '../../lib/actors';
import { asMember, type MemberSummary } from '../../lib/api';
import { keepWaiting, markWaiting } from '../../lib/cosigned';
import { epochDate } from '../../lib/epoch';
import { get } from 'svelte/store';
import { bytesToHex, derivePublicKey } from '../../lib/crypto';
import { shortAddress } from '../../lib/display';
import { addressOfKey } from '../../lib/invite';
import { recordNamed } from '../../lib/named';
import { nicknamesByChain, setNickname } from '../../lib/names';
import { DEFAULT_NETWORK, declaredChainId } from '../../lib/networks';
import { customChainId, membersList, networkId, networkView, nodeUp } from '../../lib/node';

const CHAIN = declaredChainId(DEFAULT_NETWORK)!;
const BUYER_ID = 5;
const BUYER_ADDRESS = addressOfKey(CHAIN, bytesToHex(derivePublicKey(new Uint8Array(32).fill(5))));

const shown = () => render(WaitingForLedger).container.textContent ?? '';

beforeAll(() => {
    addMessages('en', en as never);
    init({ fallbackLocale: 'en', initialLocale: 'en' });
});

beforeEach(() => {
    window.localStorage.clear();
    keyring.set({});
    clearActor();
    networkId.set(DEFAULT_NETWORK);
    customChainId.set('');
    networkView.set({ chain_id: CHAIN, epoch: 100, epoch_secs: 86_400 } as never);
    nicknamesByChain.set({});
    // Opened with no node answering: no member list was read.
    nodeUp.set(false);
    membersList.set([]);
    rememberSecret(1, new Uint8Array(32).fill(1));
    chooseActor(1);
    keepWaiting({
        digestHex: 'ab'.repeat(32),
        role: 'seller',
        counterparty: asMember(BUYER_ID),
        amount: 40,
        maturityEpochs: 30,
        notAfterEpoch: 120,
        createdSecs: 1,
        envelope: {} as never,
        code: 'edet://signed',
    });
});

afterEach(() => {
    membersList.set([]);
    nicknamesByChain.set({});
});

describe('a purchase waiting for the ledger', () => {
    it('names the buyer at the address the validators named, with no member list read', () => {
        recordNamed(BUYER_ID, BUYER_ADDRESS);
        const text = shown();
        expect(text).toContain(`Selling 40.00 to ${shortAddress(BUYER_ADDRESS)}`);
        expect(text).not.toContain('#5');
    });

    it('names them by the member’s own nickname for them where there is one', () => {
        recordNamed(BUYER_ID, BUYER_ADDRESS);
        setNickname(BUYER_ID, 'Corner bakery');
        expect(shown()).toContain('Selling 40.00 to Corner bakery');
    });

    it('names an account the list read does not hold at the address the validators named', () => {
        recordNamed(BUYER_ID, BUYER_ADDRESS);
        membersList.set([{ id: 1, address: `0x${'1'.repeat(40)}`, keys: [], status: 'active' } as unknown as MemberSummary]);
        const text = shown();
        expect(text).toContain(`Selling 40.00 to ${shortAddress(BUYER_ADDRESS)}`);
        expect(text).not.toContain('#5');
    });

    it('names them as the member list does once it is read', () => {
        recordNamed(BUYER_ID, BUYER_ADDRESS);
        const listed = `0x${'5'.repeat(40)}`;
        membersList.set([{ id: BUYER_ID, address: listed, keys: [], status: 'active' } as unknown as MemberSummary]);
        expect(shown()).toContain(`Selling 40.00 to ${shortAddress(listed)}`);
    });
});

describe('how a purchase waiting for the ledger is paid', () => {
    const DIGEST = 'cd'.repeat(32);
    const keep = (expected: { covered: number; iou: number; passEpoch: number | null; coverUntil: number | null }) =>
        keepWaiting({
            digestHex: DIGEST,
            role: 'buyer',
            counterparty: asMember(BUYER_ID),
            amount: 25,
            maturityEpochs: 30,
            notAfterEpoch: 125,
            createdSecs: 2,
            envelope: {} as never,
            code: 'edet://signed2',
            offline: { passEpoch: expected.passEpoch ?? 100, lo: 0, hi: expected.covered * 100 },
            expected,
        });

    it('says how it was expected to be paid, and by when', () => {
        recordNamed(BUYER_ID, BUYER_ADDRESS);
        keep({ covered: 15, iou: 10, passEpoch: 99, coverUntil: 106 });
        expect(shown()).toContain(`Expected: 15.00 covered by the community and 10.00 as an IOU, if it reaches the ledger by ${get(epochDate)(106)}.`);
    });

    it('says none of it was expected covered with no pass', () => {
        keep({ covered: 0, iou: 25, passEpoch: null, coverUntil: null });
        expect(shown()).toContain('Expected: none of it covered by the community, since it was signed with no pass to count on.');
    });

    it('tells a seller that expected none of it covered so, and not "up to 0.00"', () => {
        recordNamed(BUYER_ID, BUYER_ADDRESS);
        const name = shortAddress(BUYER_ADDRESS);
        const sold = (covered: number) =>
            keepWaiting({
                digestHex: 'ef'.repeat(32),
                role: 'seller',
                counterparty: asMember(BUYER_ID),
                amount: 25,
                maturityEpochs: 30,
                notAfterEpoch: 125,
                createdSecs: 3,
                envelope: {} as never,
                code: 'edet://signed3',
                offline: { passEpoch: 99, lo: 0, hi: covered * 100 },
                expected: { covered, iou: 25 - covered, passEpoch: 99, coverUntil: 106 },
            });
        sold(0);
        let text = shown();
        expect(text).toContain(`Expected: none of it covered by the community; all of it from ${name}'s negative debt or as an IOU you hold.`);
        expect(text).not.toContain('up to 0.00');
        cleanup();
        sold(5);
        text = shown();
        expect(text).toContain(
            `Expected: up to 5.00 covered by the community, the rest from ${name}'s negative debt or as an IOU you hold, if it reaches the ledger by ${get(epochDate)(106)}.`,
        );
        expect(text).not.toContain('none of it covered');
    });

    it('tells a buyer whose pass left no room for it so, and not "0.00 covered"', () => {
        keepWaiting({
            digestHex: 'aa'.repeat(32),
            role: 'buyer',
            counterparty: asMember(BUYER_ID),
            amount: 25,
            maturityEpochs: 30,
            notAfterEpoch: 125,
            createdSecs: 3,
            envelope: {} as never,
            code: 'edet://signed4',
            offline: { passEpoch: 99, lo: 0, hi: 0 },
            expected: { covered: 0, iou: 25, passEpoch: 99, coverUntil: 106 },
        });
        const text = shown();
        expect(text).toContain('Expected: none of it covered by the community, since your pass leaves no room for it; 25.00 as an IOU.');
        expect(text).not.toContain('0.00 covered');
    });

    it('says how the ledger read it when sent, and that one turned away for a while is sent again', () => {
        keep({ covered: 15, iou: 10, passEpoch: 99, coverUntil: 106 });
        markWaiting(DIGEST, { sentSplit: { covered: 5, iou: 20 }, later: 'ET-BND-005' });
        const text = shown();
        expect(text).toContain('As the ledger read it when it was sent: 5.00 covered by the community, 20.00 as an IOU.');
        expect(text).toMatch(/Not taken yet: .+ This device sends it again by itself\./);
    });

    it('says what the ledger paid at once beside the split, to each side in its own words', () => {
        recordNamed(BUYER_ID, BUYER_ADDRESS);
        const name = shortAddress(BUYER_ADDRESS);
        keep({ covered: 15, iou: 10, passEpoch: 99, coverUntil: 106 });
        markWaiting(DIGEST, { sentSplit: { covered: 0, iou: 7.4 } });
        let text = shown();
        expect(text).toContain('As the ledger read it when it was sent: 0.00 covered by the community, 7.40 as an IOU.');
        expect(text).toContain(`The other 17.60 is paid at once, by what ${name} owes you first and then by your negative debt.`);
        cleanup();
        // The seller's own: what it owes the buyer, then the buyer's negative debt.
        markWaiting('ab'.repeat(32), { sentSplit: { covered: 10, iou: 0 } });
        text = shown();
        expect(text).toContain(`The other 30.00 is paid at once, by what you owe ${name} first and then by ${name}'s negative debt.`);
    });

    it('says nothing paid at once where the cover and the IOU carry all of it', () => {
        keep({ covered: 15, iou: 10, passEpoch: 99, coverUntil: 106 });
        markWaiting(DIGEST, { sentSplit: { covered: 5, iou: 20 } });
        const text = shown();
        expect(text).toContain('As the ledger read it when it was sent: 5.00 covered by the community, 20.00 as an IOU.');
        expect(text).not.toContain('paid at once');
    });

    it('drops what it was expected to book once its window closed or the ledger refused it', () => {
        keep({ covered: 15, iou: 10, passEpoch: 99, coverUntil: 106 });
        markWaiting(DIGEST, { expired: true });
        let text = shown();
        expect(text).toContain(`Not sent by ${get(epochDate)(125)}`);
        expect(text).not.toContain('Expected:');
        cleanup();
        markWaiting(DIGEST, { expired: false, refused: 'ET-CAP-001' });
        text = shown();
        expect(text).toContain('The ledger refused it:');
        expect(text).not.toContain('Expected:');
    });
});
