/**
 * **The keys a vault keeps besides the one the device acts with**
 * (`actors.ts::keptKeys`, `forgetKept`): a secret a member slot was written
 * over, kept under a slot named by its key (`withSecret`), and another
 * identity's, each listed once by its key; never the acting one, nor the
 * identity waiting for its first trade, which the vault's count leaves out.
 * Forgetting one asks a fresh proof, drops every slot holding it, and never
 * the acting identity's.
 *
 * Mutations that bite: list the acting key (it is offered for removal);
 * count a key held twice twice; drop `requireProof` from `forgetKept` (a key
 * goes with nobody asked); forget the acting key when asked to.
 */
import { beforeEach, describe, expect, it } from 'vitest';
import { get } from 'svelte/store';

import { actingSecret, chooseActor, clearActor, forgetKept, keptKeys, keyring, rememberSecret, setPendingSecret } from '../actors';
import { bytesToHex, derivePublicKey } from '../crypto';
import { setMemberKeyCheck } from '../memberKeys';
import { proveByConfirming, ProofRequired, resetProofForTests } from '../reauth';

const A = new Uint8Array(32).fill(1);
const B = new Uint8Array(32).fill(2);
const C = new Uint8Array(32).fill(3);
const P = new Uint8Array(32).fill(4);
const hex = (s: Uint8Array) => bytesToHex(derivePublicKey(s));

beforeEach(() => {
    setMemberKeyCheck(() => null);
    resetProofForTests();
    keyring.set({});
    clearActor();
});

describe('the keys a vault keeps', () => {
    it('are every key besides the acting one, each once, the waiting identity left out', () => {
        rememberSecret(1, A);
        // B written over A's slot keeps A under a slot named by its key.
        rememberSecret(1, B);
        rememberSecret(2, C);
        setPendingSecret(P);
        chooseActor(1);
        expect(Object.keys(get(keyring))).toContain(`key:${hex(A)}`);
        expect(keptKeys(get(keyring), actingSecret())).toEqual([hex(C), hex(A)]);
        // The same secret under two slots is one key.
        keyring.update((k) => ({ ...k, '9': Array.from(C) }));
        expect(keptKeys(get(keyring), actingSecret())).toEqual([hex(C), hex(A)]);
    });

    it('are every counted key while the waiting identity is the one the device acts with', () => {
        rememberSecret(2, C);
        setPendingSecret(P);
        expect(actingSecret()).toEqual(P);
        expect(keptKeys(get(keyring), actingSecret())).toEqual([hex(C)]);
    });
});

describe('forgetting a kept key', () => {
    it('asks a fresh proof', () => {
        rememberSecret(1, A);
        rememberSecret(1, B);
        chooseActor(1);
        expect(() => forgetKept(hex(A))).toThrow(ProofRequired);
        expect(keptKeys(get(keyring), actingSecret())).toEqual([hex(A)]);
    });

    it('drops every slot holding it, and never the acting identity’s', async () => {
        rememberSecret(1, A);
        rememberSecret(1, B);
        rememberSecret(2, A);
        chooseActor(1);
        await proveByConfirming('forget');
        forgetKept(hex(A));
        expect(keptKeys(get(keyring), actingSecret())).toEqual([]);
        expect(Object.keys(get(keyring))).toEqual(['1']);
        await proveByConfirming('forget');
        forgetKept(hex(B));
        expect(get(keyring)['1']).toEqual(Array.from(B));
    });
});
