/**
 * **The accounts the validators named to this device**, and the lookup that
 * reads them when no node answers. An answer is kept per identity and chain;
 * an address names one account and an account one address; offline an
 * address or a key resolves to a kept account and to nobody else, and a key
 * that does not derive the address kept — a rotated account's new key —
 * resolves to nobody.
 *
 * The real ring and network declaration.
 *
 * Mutations that bite: file the record device-wide (another identity reads
 * it); keep a stale entry beside a new one for the same address; resolve a
 * key offline by anything but the address it derives; let an unknown address
 * through offline; drop an entry an earlier build stored with a capacity on
 * it, or read it back with the capacity.
 */
import { beforeEach, describe, expect, it } from 'vitest';

import { chooseActor, clearActor, keyring, rememberSecret, setPendingSecret } from '../actors';
import { bytesToHex, derivePublicKey } from '../crypto';
import { addressOfKey } from '../invite';
import { NAMED_REWRITE_MS, namedAccounts, namedByAddress, namedByKey, recordNamed } from '../named';
import { filedUnder, fileUnder, keyFilingNow } from '../filing';
import { DEFAULT_NETWORK, declaredChainId } from '../networks';
import { customChainId, networkId, networkView } from '../node';
import { offlineLookup } from '../resolve';

const CHAIN = declaredChainId(DEFAULT_NETWORK)!;
const ME = new Uint8Array(32).fill(1);
const OTHER = new Uint8Array(32).fill(2);
const keyOf = (fill: number) => bytesToHex(derivePublicKey(new Uint8Array(32).fill(fill)));
const SELLER_KEY = keyOf(5);
const SELLER_ADDRESS = addressOfKey(CHAIN, SELLER_KEY);
const ROTATED_KEY = keyOf(6);

beforeEach(() => {
    window.localStorage.clear();
    keyring.set({});
    clearActor();
    networkId.set(DEFAULT_NETWORK);
    customChainId.set('');
    networkView.set(null);
    rememberSecret(1, ME);
    chooseActor(1);
});

describe('the record of named accounts', () => {
    it('keeps an account at its address, with the epoch it was named in', () => {
        networkView.set({ chain_id: CHAIN, epoch: 20_000 } as never);
        recordNamed(7, SELLER_ADDRESS.toUpperCase().replace('0X', '0x'), 1_000);
        expect(namedAccounts()).toEqual([{ member: 7, address: SELLER_ADDRESS, epoch: 20_000, at: 1_000 }]);
        expect(namedByAddress(SELLER_ADDRESS)?.member).toBe(7);
    });

    it('keeps nothing that is not an address, or with no identity to file it under', () => {
        recordNamed(7, 'not-an-address', 1_000);
        recordNamed(7, null, 1_000);
        recordNamed(-1, SELLER_ADDRESS, 1_000);
        expect(namedAccounts()).toEqual([]);
        clearActor();
        keyring.set({});
        recordNamed(7, SELLER_ADDRESS, 1_000);
        rememberSecret(1, ME);
        chooseActor(1);
        expect(namedAccounts()).toEqual([]);
    });

    it('holds one entry per address and per account', () => {
        recordNamed(7, SELLER_ADDRESS, 1_000);
        const elsewhere = addressOfKey(CHAIN, ROTATED_KEY);
        // The same account at another address, then another account at the first.
        recordNamed(7, elsewhere, 2_000);
        expect(namedAccounts().map((e) => [e.member, e.address])).toEqual([[7, elsewhere]]);
        recordNamed(8, elsewhere, 3_000);
        expect(namedAccounts().map((e) => [e.member, e.address])).toEqual([[8, elsewhere]]);
    });

    it('is not written again for an answer it already holds, until an hour has passed', () => {
        recordNamed(7, SELLER_ADDRESS, 1_000);
        recordNamed(7, SELLER_ADDRESS, 2_000);
        expect(namedAccounts()[0].at).toBe(1_000);
        recordNamed(7, SELLER_ADDRESS, 1_000 + NAMED_REWRITE_MS);
        expect(namedAccounts()[0].at).toBe(1_000 + NAMED_REWRITE_MS);
    });

    it('is the identity’s own, and the chain’s', () => {
        recordNamed(7, SELLER_ADDRESS, 1_000);
        rememberSecret(2, OTHER);
        chooseActor(2);
        expect(namedAccounts()).toEqual([]);
        chooseActor(1);
        expect(namedAccounts()).toHaveLength(1);
        networkId.set('custom');
        customChainId.set('edet-other');
        expect(namedAccounts()).toEqual([]);
    });

    it('is kept by a key waiting for its first trade too', () => {
        clearActor();
        keyring.set({});
        setPendingSecret(OTHER);
        recordNamed(7, SELLER_ADDRESS, 1_000);
        expect(namedByAddress(SELLER_ADDRESS)?.member).toBe(7);
    });

    it('places a key by the address it derives on this chain, and a rotated key nowhere', () => {
        recordNamed(7, SELLER_ADDRESS, 1_000);
        expect(namedByKey(SELLER_KEY)?.member).toBe(7);
        expect(namedByKey(SELLER_KEY.toUpperCase())?.member).toBe(7);
        expect(namedByKey(ROTATED_KEY)).toBeNull();
        expect(namedByKey('zz')).toBeNull();
    });
});

describe('a lookup with no node to ask', () => {
    const offlineNobody = { kind: 'unreachable', why: 'offline', offline: true };

    it('finds an account the validators named, by address or by key', () => {
        recordNamed(7, SELLER_ADDRESS, 1_000);
        expect(offlineLookup('address', SELLER_ADDRESS, null)).toEqual({
            kind: 'member',
            member: 7,
            address: SELLER_ADDRESS,
            confirmed: true,
        });
        expect(offlineLookup('pubkey', SELLER_KEY, null)).toMatchObject({ kind: 'member', member: 7 });
    });

    it('finds nobody else', () => {
        recordNamed(7, SELLER_ADDRESS, 1_000);
        expect(offlineLookup('address', addressOfKey(CHAIN, ROTATED_KEY), null)).toEqual(offlineNobody);
        expect(offlineLookup('pubkey', ROTATED_KEY, null)).toEqual(offlineNobody);
    });

    it('refuses a code whose key does not derive the address kept', () => {
        recordNamed(7, SELLER_ADDRESS, 1_000);
        expect(offlineLookup('address', SELLER_ADDRESS, SELLER_KEY)).toMatchObject({ kind: 'member', member: 7 });
        expect(offlineLookup('address', SELLER_ADDRESS, ROTATED_KEY)).toEqual(offlineNobody);
    });
});

describe('a record an earlier build kept', () => {
    it('loads an entry stored with a capacity on it as the account it names', () => {
        recordNamed(7, SELLER_ADDRESS, 1_000);
        const filing = keyFilingNow()!;
        const stored = filedUnder('edet.named', filing) as object[];
        fileUnder('edet.named', filing, [{ ...stored[0], capacity: { served: 128, sealed: true, at: 2_000 } }]);
        expect(namedAccounts()).toEqual([{ member: 7, address: SELLER_ADDRESS, epoch: null, at: 1_000 }]);
        expect(namedByKey(SELLER_KEY)?.member).toBe(7);
        // Named again, it is written as the account alone.
        recordNamed(7, SELLER_ADDRESS, 1_000 + NAMED_REWRITE_MS);
        expect(filedUnder('edet.named', filing)).toEqual([
            { member: 7, address: SELLER_ADDRESS, epoch: null, at: 1_000 + NAMED_REWRITE_MS },
        ]);
    });
});
