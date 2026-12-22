/**
 * **An offline cold start names a counterparty as an online read does.** The
 * app opened with no node answering reads no member list, so a screen of the
 * member's own figures kept on the device (`lib/kept.ts`) would name every
 * counterparty "#id". Where the validators named the account to this device
 * (`lib/named.ts`), it is named at that address, or by the member's own name
 * for it; "#id" is left for an account this device was never told about.
 * Each kind of place a name appears offline is read here: the history rows
 * (Transactions) and the member's own contracts (My Contracts). The waiting
 * list and the seller's card have their own tests
 * (`components/__tests__/WaitingForLedger.test.ts`, `ScannedOfferCard.test.ts`).
 *
 * The real ring, network declaration and record.
 *
 * Mutation that bites: read `display.ts::addressOf` off the members list
 * alone (every row reads "#2").
 */
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { addMessages, init } from 'svelte-i18n';
import { render } from '@testing-library/svelte';

import en from '../../locales/en.json';

vi.mock('../../lib/confirm', async (orig) => ({
    ...(await orig<typeof import('../../lib/confirm')>()),
    confirmMember: vi.fn(async () => 'confirmed'),
}));

import MyContracts from '../contracts/MyContracts.svelte';
import Transactions from '../transactions/Transactions.svelte';
import { chooseActor, clearActor, keyring, rememberSecret } from '../../lib/actors';
import type { ContractView, MemberSummary } from '../../lib/api';
import { bytesToHex, derivePublicKey } from '../../lib/crypto';
import { shortAddress } from '../../lib/display';
import { dueNow } from '../../lib/due';
import { addressOfKey } from '../../lib/invite';
import { ownRead } from '../../lib/kept';
import { recordNamed } from '../../lib/named';
import { nicknamesByChain, setNickname } from '../../lib/names';
import { DEFAULT_NETWORK, declaredChainId } from '../../lib/networks';
import { contractsList, customChainId, membersList, myMember, networkId, networkView, nodeUp } from '../../lib/node';

const CHAIN = declaredChainId(DEFAULT_NETWORK)!;
const ME = 4;
const SELLER = 2;
const STRANGER = 7;
const SELLER_ADDRESS = addressOfKey(CHAIN, bytesToHex(derivePublicKey(new Uint8Array(32).fill(2))));

/** A purchase of the member's, still owed, from `creditor`. */
const bought = (id: number, creditor: number): ContractView =>
    ({
        id,
        debtor: ME,
        creditor,
        outstanding: 10,
        original: 10,
        status: 'active',
        maturity_epoch: 130,
        created_epoch: 100,
        accepted_epoch: 100,
        owed: 'creditor',
        community_part: 0,
        creditor_part: 10,
        in_kind: 10,
        covered: false,
        uncovered: 10,
    }) as ContractView;

const screens = [
    ['the history', Transactions],
    ['the own contracts', MyContracts],
] as const;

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
    nicknamesByChain.set({});
    rememberSecret(ME, new Uint8Array(32).fill(1));
    chooseActor(ME);
    // Opened with no node answering: no member list read, the member's own
    // figures off the device.
    nodeUp.set(false);
    membersList.set([]);
    networkView.set({ chain_id: CHAIN, epoch: 110, dust: 0.01, epoch_secs: 86_400 } as never);
    myMember.set({ id: ME, owes: [], owed: [], debt: 10, balance: 0 } as never);
    ownRead.set({ actor: ME, at: 1_000, kept: true });
    dueNow.set([]);
    contractsList.set([bought(9, SELLER), bought(10, STRANGER)]);
});

afterEach(() => {
    nodeUp.set(true);
    ownRead.set(null);
    membersList.set([]);
    contractsList.set([]);
    myMember.set(null);
    nicknamesByChain.set({});
});

describe.each(screens)('%s, opened with no node answering', (_name, screen) => {
    it('names a counterparty the validators named at its address, and only one never named "#id"', () => {
        recordNamed(SELLER, SELLER_ADDRESS);
        const text = render(screen).container.textContent ?? '';
        expect(text).toContain(shortAddress(SELLER_ADDRESS)!);
        expect(text).not.toContain(`#${SELLER}`);
        expect(text).toContain(`#${STRANGER}`);
    });

    it('names them by the member’s own name for them where there is one', () => {
        recordNamed(SELLER, SELLER_ADDRESS);
        setNickname(SELLER, 'Corner bakery');
        const text = render(screen).container.textContent ?? '';
        expect(text).toContain('Corner bakery');
        expect(text).not.toContain(`#${SELLER}`);
    });

    it('names them as the list does once one is read', () => {
        recordNamed(SELLER, SELLER_ADDRESS);
        const listed = `0x${'2'.repeat(40)}`;
        membersList.set([{ id: SELLER, address: listed, keys: [], status: 'active' } as unknown as MemberSummary]);
        const text = render(screen).container.textContent ?? '';
        expect(text).toContain(shortAddress(listed)!);
        expect(text).not.toContain(shortAddress(SELLER_ADDRESS)!);
    });
});
