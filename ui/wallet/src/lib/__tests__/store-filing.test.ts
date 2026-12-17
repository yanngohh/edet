/**
 * **Three device-wide stores are one identity's.** The codes a key signed
 * (`offer.ts`, `edet.offers`) are shown to the identity holding that key on
 * the chain this device declares, and to no other, and stay its own once the
 * ledger seats the key under a number. The due notices (`due.ts`) and the
 * silence notices (`silence.ts`) already given are filed under the identity
 * told: another key under the same member number is told of its own contract
 * or proposal of the same id, and the identity that was told, back, is not
 * told again. Values stored in the earlier shape are read by nobody.
 *
 * The real ring and network declaration; the platform's notice observed.
 *
 * Mutations that bite: file the codes device-wide (another identity is shown
 * them); file them under the member number too (the key seated under a number
 * loses its own); file either notice store under the member number alone
 * (another key of that number is never told).
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { get } from 'svelte/store';
import { addMessages, init } from 'svelte-i18n';

vi.mock('../background', () => ({
    notifyIfAway: vi.fn(async () => {}),
    CHANNEL_WAITING: 'edet-waiting',
    CHANNEL_PAYMENTS: 'edet-payments',
}));

import en from '../../locales/en.json';
import { notifyIfAway } from '../background';
import { adoptPendingSecret, chooseActor, clearActor, keyring, rememberSecret, setPendingSecret } from '../actors';
import { asMember, type ContractView, type MemberDetail, type ProposalView } from '../api';
import { bytesToHex, derivePublicKey } from '../crypto';
import { resetDueForTests, startDueNotices, stopDueNotices } from '../due';
import { setMemberKeyCheck } from '../memberKeys';
import { DEFAULT_NETWORK } from '../networks';
import { contractsList, customChainId, myMember, networkId, networkView, proposalsView } from '../node';
import { encodeOffer, forgetOffer, myOffers, rememberOffer, type OpenOffer } from '../offer';
import { resetSilenceForTests, startSilenceNotices, stopSilenceNotices } from '../silence';

addMessages('en', en as never);
init({ fallbackLocale: 'en', initialLocale: 'en' });

const A = new Uint8Array(32).fill(1);
const B = new Uint8Array(32).fill(2);
const P = new Uint8Array(32).fill(3);

/** A code the key `secret` signed, as `RecordTrade` keeps it. */
const code = (secret: Uint8Array, amount = 30): OpenOffer => {
    const offer = {
        chainId: 'edet-test',
        seller: asMember(2),
        buyerKeyHex: bytesToHex(derivePublicKey(secret)),
        amount,
        maturityEpochs: 30,
        arb: null,
        nonce: Array(16).fill(1),
        notAfterEpoch: 120,
        signature: Array(64).fill(2),
    };
    return { payload: encodeOffer(offer), seller: offer.seller, amount, maturityEpochs: 30, notAfterEpoch: 120, createdSecs: 1 };
};
const shown = () => get(myOffers).map((o) => o.amount);

beforeEach(() => {
    vi.mocked(notifyIfAway).mockClear();
    setMemberKeyCheck(() => null);
    window.localStorage.clear();
    keyring.set({});
    clearActor();
    networkId.set(DEFAULT_NETWORK);
    customChainId.set('');
    contractsList.set([]);
    networkView.set(null);
    myMember.set(null);
    proposalsView.set(null);
});

afterEach(() => {
    stopDueNotices();
    resetDueForTests();
    stopSilenceNotices();
    resetSilenceForTests();
});

describe('the codes a key signed', () => {
    it('are shown to the identity that signed them and to no other', () => {
        setPendingSecret(P);
        rememberOffer(code(P, 30));
        expect(shown()).toEqual([30]);
        // A member identity on the same device.
        rememberSecret(1, A);
        chooseActor(1);
        expect(shown()).toEqual([]);
        rememberOffer(code(A, 40));
        expect(shown()).toEqual([40]);
        // Another key under the same number.
        rememberSecret(1, B);
        expect(shown()).toEqual([]);
        // The waiting identity again, and its code alone.
        clearActor();
        expect(shown()).toEqual([30]);
    });

    it('stay the key’s once the ledger seats it under a number', () => {
        setPendingSecret(P);
        rememberOffer(code(P, 30));
        adoptPendingSecret(5);
        chooseActor(5);
        expect(shown()).toEqual([30]);
        forgetOffer(code(P, 30).payload);
        expect(shown()).toEqual([]);
    });

    it('are not shown on another chain', () => {
        setPendingSecret(P);
        rememberOffer(code(P, 30));
        networkId.set('custom');
        customChainId.set('edet-other');
        expect(shown()).toEqual([]);
    });

    it('stored in the earlier shape are shown to nobody', () => {
        window.localStorage.setItem('edet.offers', JSON.stringify([code(P, 30)]));
        setPendingSecret(P);
        expect(shown()).toEqual([]);
    });
});

describe('a notice already given', () => {
    const due: ContractView = {
        id: 1,
        debtor: 1,
        creditor: 2,
        outstanding: 40,
        original: 40,
        status: 'active',
        maturity_epoch: 31,
        created_epoch: 0,
        accepted_epoch: 0,
        owed: 'creditor',
        community_part: 0,
        creditor_part: 40,
        in_kind: 40,
        covered: false,
        uncovered: 40,
    };
    const seed = { id: 1, status: 'active', owes: [], owed: [], seed: { declared: 2500, committed: 0, live: 2500, vote_lapses_at: 900 } };
    const waiting: ProposalView = {
        id: 3,
        author: 2,
        assents: [2],
        assented_seed: 1500,
        threshold: 0.5,
        enacted: false,
        kind: { type: 'param_change', key: 'RiskK', value: 0.6 },
        waits_from: 400,
        takes_effect_at: 490,
    };

    it('of a debt falling due is the identity’s told, not every identity’s of that number', () => {
        rememberSecret(1, A);
        chooseActor(1);
        startDueNotices();
        networkView.set({ epoch: 30 } as never);
        contractsList.set([due]);
        expect(notifyIfAway).toHaveBeenCalledTimes(1);
        // Another key under the same number, its own contract #1.
        rememberSecret(1, B);
        expect(notifyIfAway).toHaveBeenCalledTimes(2);
        // The identity told, back: not told again, here or after a restart.
        rememberSecret(1, A);
        expect(notifyIfAway).toHaveBeenCalledTimes(2);
        stopDueNotices();
        resetDueForTests();
        startDueNotices();
        expect(notifyIfAway).toHaveBeenCalledTimes(2);
    });

    it('of a debt falling due, stored in the earlier shape, is read by nobody', () => {
        window.localStorage.setItem('edet-due-announced', JSON.stringify({ actor: 1, keys: ['1:soon'] }));
        rememberSecret(1, A);
        chooseActor(1);
        startDueNotices();
        networkView.set({ epoch: 30 } as never);
        contractsList.set([due]);
        expect(notifyIfAway).toHaveBeenCalledTimes(1);
    });

    it('of a wait on silence is the identity’s told, not every identity’s of that number', () => {
        rememberSecret(1, A);
        chooseActor(1);
        networkView.set({ epoch: 420 } as never);
        startSilenceNotices();
        myMember.set(seed as unknown as MemberDetail);
        proposalsView.set({ proposals: [waiting], external_seed: 2500, theta_adopt: 0.5 } as never);
        expect(notifyIfAway).toHaveBeenCalledTimes(1);
        rememberSecret(1, B);
        expect(notifyIfAway).toHaveBeenCalledTimes(2);
        rememberSecret(1, A);
        expect(notifyIfAway).toHaveBeenCalledTimes(2);
    });

    it('of a wait on silence, stored in the earlier shape, is read by nobody', () => {
        window.localStorage.setItem('edet-silence-announced', JSON.stringify({ actor: 1, keys: ['3'] }));
        rememberSecret(1, A);
        chooseActor(1);
        networkView.set({ epoch: 420 } as never);
        startSilenceNotices();
        myMember.set(seed as unknown as MemberDetail);
        proposalsView.set({ proposals: [waiting], external_seed: 2500, theta_adopt: 0.5 } as never);
        expect(notifyIfAway).toHaveBeenCalledTimes(1);
    });
});
