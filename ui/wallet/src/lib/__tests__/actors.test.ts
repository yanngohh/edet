import { beforeEach, describe, expect, it } from 'vitest';
import { get } from 'svelte/store';

import {
    adoptPendingSecret,
    chooseActor,
    clearActor,
    currentActorId,
    heldSecret,
    heldSecretOfParty,
    holdsSecret,
    keyring,
    pendingIdentity,
    rememberSecret,
    secretOf,
    setPendingSecret,
} from '../actors';
import { applyBackup } from '../guarded';
import { setMemberKeyCheck } from '../memberKeys';
import { bytesToHex, derivePublicKey } from '../crypto';

beforeEach(() => {
    setMemberKeyCheck(() => null);
    window.localStorage.clear();
    keyring.set({});
    clearActor();
});

describe('actor selection', () => {
    it('persists the chosen actor id', () => {
        chooseActor(3);
        expect(get(currentActorId)).toBe(3);
        expect(window.localStorage.getItem('edet-actor')).toBe('3');
        clearActor();
        expect(window.localStorage.getItem('edet-actor')).toBeNull();
    });
});

describe('held secrets', () => {
    it('has NO fallback: an unheld member cannot be signed for', () => {
        expect(heldSecret(2)).toBeNull();
        expect(holdsSecret(2)).toBe(false);
        expect(() => secretOf(2)).toThrow();
    });

    it('returns a locally held secret', () => {
        const custom = new Uint8Array(32).fill(9);
        rememberSecret(2, custom);
        expect(secretOf(2)).toEqual(custom);
        expect(holdsSecret(2)).toBe(true);
        expect(heldSecret(3)).toBeNull();
    });
});

describe('pending identity', () => {
    it('parks a created-but-unadmitted secret and adopts it under its id', () => {
        const secret = new Uint8Array(32).fill(7);
        setPendingSecret(secret);
        expect(Array.from(get(pendingIdentity)!)).toEqual(Array.from(secret));
        expect(holdsSecret(5)).toBe(false);
        adoptPendingSecret(5);
        expect(get(pendingIdentity)).toBeNull();
        expect(secretOf(5)).toEqual(secret);
    });
});


describe('a held slot answers to the ledger', () => {
    const secret = Uint8Array.from({ length: 32 }, (_, i) => i + 1);
    const pub = bytesToHex(derivePublicKey(secret));

    it('is held while the ledger has not said whose key it is', () => {
        keyring.set({ 4: Array.from(secret) });
        setMemberKeyCheck(() => null);
        expect(heldSecret(4)).toEqual(secret);
        expect(holdsSecret(4)).toBe(true);
    });

    it('is held when the ledger names it one of the member\'s keys', () => {
        keyring.set({ 4: Array.from(secret) });
        setMemberKeyCheck((id, key) => id === 4 && key === pub);
        expect(heldSecret(4)).toEqual(secret);
    });

    it('is NOT held when the ledger says the member\'s keys are others: a chain founded again, or keys rotated away', () => {
        keyring.set({ 4: Array.from(secret) });
        setMemberKeyCheck(() => false);
        expect(heldSecret(4)).toBeNull();
        expect(holdsSecret(4)).toBe(false);
        expect(() => secretOf(4)).toThrow();
        // The secret itself stays in the ring: nothing is deleted on the
        // ledger's word, it is only not signed with.
        expect(get(keyring)[4]).toEqual(Array.from(secret));
    });
});

/**
 * **A member slot is never written over a different secret without that
 * secret being kept.** A slot named by a member number holds whatever key
 * this device seated under it, and the number can come to name another key:
 * a chain founded again, another ledger where a new identity drew the same
 * number. The secret written over may be the only copy of an identity
 * (`forgetSecret` asks a proof to drop one), so it stays in the ring under a
 * slot named by its own public key, which no member number reads
 * (`heldSecret`) and every derivation of a held key finds
 * (`heldSecretOfParty`); a backup carries such a slot and restores it as it
 * is.
 *
 * Mutations that bite: write over without keeping in `actors.ts::withSecret`
 * (the first two cases lose the old secret); keep the incoming secret's own
 * key slot beside its member slot (the second holds it twice); restore a
 * backup's slots by member number in `guarded.ts::applyBackup` (the kept key
 * lands under no key).
 */
describe('a member slot written over another secret', () => {
    const OLD = Array.from({ length: 32 }, (_, i) => 100 + i);
    const NEW = Array.from({ length: 32 }, (_, i) => 200 + i);
    const keyOf = (s: number[]) => Array.from(derivePublicKey(Uint8Array.from(s)));
    const slotsHolding = (s: number[]) =>
        Object.entries(get(keyring)).filter(([, v]) => v.join(',') === s.join(',')).map(([slot]) => slot);

    it('keeps it when the identity waiting for its first trade is seated under that number', () => {
        keyring.set({ 5: OLD });
        setPendingSecret(NEW);
        adoptPendingSecret(5);
        expect(heldSecret(5)).toEqual(Uint8Array.from(NEW));
        expect(heldSecretOfParty({ Key: keyOf(OLD) })).toEqual(Uint8Array.from(OLD));
        expect(slotsHolding(OLD)).toEqual([`key:${bytesToHex(keyOf(OLD))}`]);
        expect(get(pendingIdentity)).toBeNull();
    });

    it('keeps it when a restored phrase is filed under that number', () => {
        keyring.set({ 5: OLD });
        rememberSecret(5, Uint8Array.from(NEW));
        expect(heldSecret(5)).toEqual(Uint8Array.from(NEW));
        expect(heldSecretOfParty({ Key: keyOf(OLD) })).toEqual(Uint8Array.from(OLD));
        expect(slotsHolding(OLD)).toEqual([`key:${bytesToHex(keyOf(OLD))}`]);
        // Back under its number, it is held there alone, and what it displaced
        // is kept in turn.
        rememberSecret(5, Uint8Array.from(OLD));
        expect(slotsHolding(OLD)).toEqual(['5']);
        expect(slotsHolding(NEW)).toEqual([`key:${bytesToHex(keyOf(NEW))}`]);
    });

    it('keeps nothing twice when the slot already holds the same secret', () => {
        keyring.set({ 5: OLD });
        rememberSecret(5, Uint8Array.from(OLD));
        expect(get(keyring)).toEqual({ 5: OLD });
    });

    it('is carried by a backup and restored under its own key', () => {
        const slot = `key:${bytesToHex(keyOf(OLD))}`;
        applyBackup({}, { schema_version: 2, seeds: { [slot]: OLD } as never, nicknames: {}, actor: null }, false);
        expect(get(keyring)).toEqual({ [slot]: OLD });
        expect(heldSecretOfParty({ Key: keyOf(OLD) })).toEqual(Uint8Array.from(OLD));
    });
});
