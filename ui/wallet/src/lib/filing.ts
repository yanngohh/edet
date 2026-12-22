/**
 * **Whose a record on this device is**: the member number, the public key
 * this device acts with for that member, and the chain it declares.
 *
 * A member number names a row of one ledger, not an identity — a chain
 * founded again under the same id seats another key under it, and one key is
 * a row of each ledger it is seated on — so what one identity wrote here is
 * filed under all three and read by the identity whose three they are: the
 * decisions its rule made (`autosign.ts`), its acceptance rule (`policy.ts`),
 * its own price on counterparties (`pricing.ts`) and the notices it has been
 * given (`due.ts`, `silence.ts`). Where this device holds no secret for the
 * actor, or declares no chain, nothing can be attributed: there is no filing,
 * and nothing is read or written under one.
 *
 * **What a key signed is the key's** (`KeyFiling`): a code the identity
 * waiting for its first trade signed (`offer.ts`) is still that key's once the
 * ledger seats it under a number, so it is filed under the key and the chain
 * alone.
 */
import { derived, get, type Readable } from 'svelte/store';

import { lsGet, lsSet } from '../common/safeStorage';
import { actingSecret, currentActorId, heldSecret, keyring } from './actors';
import { bytesToHex, derivePublicKey } from './crypto';
import { declaredChainId } from './networks';
import { customChainId, networkId } from './node';

export interface Filing {
    actor: number;
    /** The public key, hex, of the secret this device holds for `actor`. */
    key: string;
    chain: string;
}

/** `actor`'s filing on this device, or null where it holds no secret for it
 *  (`actors.ts::heldSecret`) or declares no chain. */
export function filingOf(actor: number | null): Filing | null {
    if (actor === null) return null;
    const secret = heldSecret(actor);
    const chain = declaredChainId(get(networkId), get(customChainId));
    if (secret === null || chain === null) return null;
    return { actor, key: bytesToHex(derivePublicKey(secret)), chain };
}

/** The acting identity's filing, as it stands now. */
export function filingNow(): Filing | null {
    return filingOf(get(currentActorId));
}

/** The key this device acts with and the chain it declares, without a
 *  member number. */
export type KeyFiling = Omit<Filing, 'actor'>;

/**
 * **The key the device acts with, as it stands now**: the acting member's
 * held secret, or, with no member to act as, the identity waiting for its
 * first trade; null where it holds neither or declares no chain.
 */
export function keyFilingNow(): KeyFiling | null {
    const secret = actingSecret();
    const chain = declaredChainId(get(networkId), get(customChainId));
    if (secret === null || chain === null) return null;
    return { key: bytesToHex(derivePublicKey(secret)), chain };
}

/** Whether `b` is filed under `a`: the same number (none, for a key's), key
 *  and chain. */
export function sameFiling(a: Filing | KeyFiling | null, b: unknown): boolean {
    if (a === null || !b || typeof b !== 'object') return false;
    const o = b as Partial<Filing>;
    return o.actor === (a as Partial<Filing>).actor && o.key === a.key && o.chain === a.chain;
}

let acting: Readable<Filing | null> | null = null;

/**
 * **The acting identity's filing, as a store**: it moves with the actor, the
 * secrets this device holds and the chain it declares, so whatever follows
 * it follows the identity. Built at its first use.
 */
export function actingFiling(): Readable<Filing | null> {
    acting ??= derived([currentActorId, keyring, networkId, customChainId], ([id]) => filingOf(id));
    return acting;
}

let actingKey: Readable<KeyFiling | null> | null = null;

/** `keyFilingNow`, as a store that moves with the actor, the secrets this
 *  device holds and the chain it declares. Built at its first use. */
export function actingKeyFiling(): Readable<KeyFiling | null> {
    actingKey ??= derived([currentActorId, keyring, networkId, customChainId], () => keyFilingNow());
    return actingKey;
}

/** What is filed under `filing` at `storeKey` (`fileUnder`), or undefined. */
export function filedUnder(storeKey: string, filing: Filing | KeyFiling | null): unknown {
    if (filing === null) return undefined;
    return filedList(storeKey).find((e) => sameFiling(filing, e))?.value;
}

/**
 * File `value` under `filing` at `storeKey`, beside what every other identity
 * filed there: one identity's write never takes another's away.
 */
export function fileUnder(storeKey: string, filing: Filing | KeyFiling, value: unknown): void {
    const others = filedList(storeKey).filter((e) => !sameFiling(filing, e));
    lsSet(storeKey, JSON.stringify({ filed: [...others, { ...filing, value }] }));
}

/**
 * **Drop every entry at `storeKey`, whoever it is filed under, whose value
 * `keep` refuses**; returns how many went. For a record whose stored shape
 * changed, so what an earlier build wrote is not left behind under an
 * identity that is not acting now.
 */
export function pruneFiled(storeKey: string, keep: (value: unknown) => boolean): number {
    const all = filedList(storeKey);
    const kept = all.filter((e) => keep(e.value));
    if (kept.length !== all.length) lsSet(storeKey, JSON.stringify({ filed: kept }));
    return all.length - kept.length;
}

/** The entries stored at `storeKey`; a value of any other shape files nothing. */
function filedList(storeKey: string): Array<Filing & { value: unknown }> {
    try {
        const parsed = JSON.parse(lsGet(storeKey) ?? 'null');
        return parsed && Array.isArray(parsed.filed) ? parsed.filed : [];
    } catch {
        return [];
    }
}
