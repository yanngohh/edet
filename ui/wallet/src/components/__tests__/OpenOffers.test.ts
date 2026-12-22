/**
 * **A code signed with no node answering says how it is expected to be paid,
 * under its line**: the cover rests on the buyer's pass and ends with its
 * cover window, days before the code stops being valid, so "valid until"
 * alone read as "covered until". A code made while a node answered says
 * nothing of it: the ledger covers it as it finds the buyer.
 *
 * Mutations that bite: drop the expected line from `OpenOffers.svelte`; date
 * it by the code's window instead of the pass's cover.
 */
import { afterEach, beforeAll, beforeEach, describe, expect, it } from 'vitest';
import { addMessages, init } from 'svelte-i18n';
import { cleanup, render } from '@testing-library/svelte';
import { get } from 'svelte/store';

import en from '../../locales/en.json';

import OpenOffers from '../OpenOffers.svelte';
import { chooseActor, clearActor, keyring, rememberSecret } from '../../lib/actors';
import { asMember } from '../../lib/api';
import { bytesToHex, derivePublicKey, signDigest } from '../../lib/crypto';
import { epochDate } from '../../lib/epoch';
import { DEFAULT_NETWORK, declaredChainId } from '../../lib/networks';
import { customChainId, networkId, networkView } from '../../lib/node';
import { encodeOffer, offerTx, rememberOffer, type ExpectedSplit, type Offer } from '../../lib/offer';
import { txDigestLocal } from '../../lib/txdigest';

const CHAIN = declaredChainId(DEFAULT_NETWORK)!;

function code(nonce: number, expected?: ExpectedSplit): void {
    const secret = new Uint8Array(32).fill(1);
    const unsigned: Offer = {
        chainId: CHAIN,
        seller: asMember(3),
        buyerKeyHex: bytesToHex(Uint8Array.from(derivePublicKey(secret))),
        amount: 3,
        maturityEpochs: 30,
        arb: null,
        nonce: Array.from({ length: 16 }, () => nonce),
        notAfterEpoch: 130,
        signature: [],
    };
    const digest = txDigestLocal(unsigned.chainId, offerTx(unsigned), unsigned.nonce, unsigned.notAfterEpoch);
    const offer: Offer = { ...unsigned, signature: signDigest(digest, secret) };
    rememberOffer({
        payload: encodeOffer(offer),
        seller: offer.seller,
        amount: offer.amount,
        maturityEpochs: offer.maturityEpochs,
        notAfterEpoch: offer.notAfterEpoch,
        createdSecs: 1,
        ...(expected ? { expected } : {}),
    });
}

const shown = () => render(OpenOffers).container.textContent ?? '';
const day = (epoch: number) => get(epochDate)(epoch);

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
    rememberSecret(1, new Uint8Array(32).fill(1));
    chooseActor(1);
});

afterEach(() => cleanup());

describe('codes you have shown', () => {
    it('gives the expected split and the last day of its cover beside the code’s validity', () => {
        code(1, { covered: 3, iou: 0, passEpoch: 98, coverUntil: 105 });
        const t = shown();
        expect(t).toContain(`valid until ${day(130)}`);
        expect(t).toContain(`Expected: 3.00 covered by the community and 0.00 as an IOU, if it reaches the ledger by ${day(105)}.`);
    });

    it('says none of it is covered where it rests on no pass', () => {
        code(2, { covered: 0, iou: 3, passEpoch: null, coverUntil: null });
        expect(shown()).toContain('Expected: none of it covered by the community, since it was signed with no pass to count on.');
    });

    it('says nothing expected of a code made while a node answered', () => {
        code(3);
        const t = shown();
        expect(t).toContain(`valid until ${day(130)}`);
        expect(t).not.toContain('Expected:');
    });
});
