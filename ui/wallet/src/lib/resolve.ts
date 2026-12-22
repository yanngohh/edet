/**
 * Counterparty resolution: from whatever the user typed or scanned to a
 * ledger member. Accepts a wallet address (0x + 40 hex) or a raw Ed25519
 * public key (64 hex). Resolution asks THIS device's node (`/whois`) — no
 * member enumeration involved, so it scales past a dropdown-sized
 * community.
 */

import { get } from 'svelte/store';

import * as api from './api';
import { activeBase, confirmable, confirmedWhoisAddress, customChainId, listTruncation, membersList, networkId } from './node';
import { declaredChainId } from './networks';
import { currentActorId, heldSecret } from './actors';
import { keyProof } from './viewer';
import { derivePublicKey } from './crypto';
import { addressOfKey, parsePayInput } from './invite';
import { namedByAddress, recordNamed } from './named';
import { offline } from './offline';

export type AddressKind = 'address' | 'pubkey' | 'invalid';

/** Classify pasted/scanned input (pure — unit-tested). */
export function classifyAddressInput(raw: string): { kind: AddressKind; clean: string } {
    const trimmed = raw.trim();
    const clean = (trimmed.startsWith('0x') || trimmed.startsWith('0X') ? trimmed.slice(2) : trimmed).toLowerCase();
    if (/^[0-9a-f]{40}$/.test(clean)) return { kind: 'address', clean: `0x${clean}` };
    if (/^[0-9a-f]{64}$/.test(clean)) return { kind: 'pubkey', clean };
    return { kind: 'invalid', clean: trimmed };
}

/**
 * What a scan adds to a panel's list of arbiters: the address a member's
 * "pay me" code carries, or a bare address or public key as it stands; null
 * for anything else. The list is then resolved like typed lines are, so a scan
 * adds no trust a typed address would not.
 */
export function arbiterFromScan(raw: string): string | null {
    const pay = parsePayInput(raw);
    const { kind, clean } = classifyAddressInput(pay ? pay.address : raw);
    return kind === 'invalid' ? null : clean;
}

/** The list with one more line, unless it is already there. */
export function withArbiterLine(list: string, line: string): string {
    const lines = list.split('\n').map((l) => l.trim());
    if (lines.some((l) => l !== '' && classifyAddressInput(l).clean === line)) return list;
    const kept = list.replace(/\s+$/, '');
    return kept === '' ? line : `${kept}\n${line}`;
}

export interface Resolved {
    member: number;
    address: string | null;
}

/**
 * What a lookup answered. **"Nobody" and "nobody could be asked" are two
 * answers**: the ledger saying no row holds this address is a fact a form may
 * repeat, while a read the node refused (its budget spent, 429), timed out or
 * answered with an error says nothing about the address — and a form that
 * said "no member with this address" over it sent a buyer away from a seller
 * who exists. `pastList`: the anonymous lookup runs over the page of members
 * this device could read, and the address is not on it, with rows left
 * unread.
 *
 * **A member is a vouched figure** (`confirmed`): a lookup believes the
 * validators, never the node it reads from, since a node that named an
 * accomplice for a scanned address would have the buyer pay them. An answer
 * no validator set vouched for is `unreachable` (`unconfirmed`), never
 * `unknown` and never a member, and no answer from any node is `unreachable`
 * without that mark, since nothing was there to vouch for; only the page of members an account-less
 * device reads is a member the validators did not name (`confirmed: false`).
 * `mismatch`: the code carries a key the confirmed row does not hold.
 *
 * **Offline** (`offline.ts`) nobody is asked: a member is one the validators
 * named to this device before (`named.ts`), and anything else is
 * `unreachable` with the `offline` mark — never `unknown`, never a newcomer,
 * since the ledger was not asked whether anybody holds it.
 */
export type Lookup =
    | { kind: 'member'; member: number; address: string | null; confirmed: boolean }
    | { kind: 'unknown' }
    | { kind: 'unreachable'; why: string; unconfirmed?: boolean; offline?: boolean }
    | { kind: 'pastList' }
    | { kind: 'mismatch' };

/**
 * Resolve input to a member via the validators: a member, `unknown` when the
 * ledger holds nobody under it (or the input is not an address or key), and
 * `unreachable` or `pastList` when nobody could say. `keyHex` is the key the
 * scanned code carries for the seller, when it does: the confirmed row must
 * hold it, else `mismatch`.
 *
 * Carries this device's own key proof. The node resolves an address only for
 * an authenticated caller, and the proof is the acting member's key, signed
 * for this lookup alone: the secret is already held to sign the write that
 * follows, so proving it costs nothing here.
 */
export async function resolveCounterparty(raw: string, keyHex: string | null = null): Promise<Lookup> {
    const { kind, clean } = classifyAddressInput(raw);
    if (kind === 'invalid') return { kind: 'unknown' };
    if (get(offline)) return offlineLookup(kind, clean, keyHex);
    const said = await lookUp(kind, clean, keyHex);
    // **What the validators named is kept** for when no node answers
    // (`named.ts`): a member this lookup believes, at its address.
    if (said.kind === 'member' && said.confirmed) recordNamed(said.member, said.address);
    return said;
}

/**
 * **A lookup with no node to ask**: the account the validators named to this
 * device at that address — or, for a key, at the address the key derives —
 * and nobody else. A code's key must derive the address kept, since whether a
 * rotated account holds it now is the validators' to say, and they cannot be
 * asked.
 */
export function offlineLookup(kind: 'address' | 'pubkey', clean: string, keyHex: string | null): Lookup {
    const chain = declaredChainId(get(networkId), get(customChainId));
    const nobody: Lookup = { kind: 'unreachable', why: 'offline', offline: true };
    if (chain === null) return nobody;
    const named = namedByAddress(kind === 'address' ? clean : addressOfKey(chain, clean));
    if (!named) return nobody;
    if (keyHex !== null && addressOfKey(chain, keyHex.toLowerCase()) !== named.address) return nobody;
    return { kind: 'member', member: named.member, address: named.address, confirmed: true };
}

async function lookUp(kind: 'address' | 'pubkey', clean: string, keyHex: string | null): Promise<Lookup> {
    const needle = kind === 'address' ? clean.slice(2) : clean;
    const me = get(currentActorId);
    const secret = me === null ? null : heldSecret(me);
    // A device with no seated identity — a newcomer composing their first
    // purchase — is nobody the node resolves an address for. The members
    // listing it serves anonymously carries each row's address, so the lookup
    // runs here against that page instead; a counterparty past its last page
    // is out of reach until the account exists, and a raw key is a party in
    // its own right (`AddressInput`'s `byKey`), needing no lookup at all.
    if (!secret) {
        if (kind !== 'address') return { kind: 'unknown' };
        const row = get(membersList).find((m) => m.address?.toLowerCase() === clean);
        if (row) return { kind: 'member', member: row.id, address: row.address, confirmed: !confirmable() };
        return get(listTruncation)['/members'] ? { kind: 'pastList' } : { kind: 'unknown' };
    }
    // Where a validator set is expected, the node's word is not the answer:
    // the validators' is.
    if (confirmable()) {
        const said = await confirmedWhoisAddress(needle, secret);
        if (said === 'unanswered') return { kind: 'unreachable', why: 'no node answered' };
        if (said === 'unconfirmed') {
            return { kind: 'unreachable', why: 'no validator vouched for the answer', unconfirmed: true };
        }
        if (said.member === null) return { kind: 'unknown' };
        if (keyHex !== null) {
            const holds = await rowHoldsKey(said.member, said.address, keyHex, secret);
            if (holds === 'unanswered') return { kind: 'unreachable', why: 'no node answered' };
            if (holds === 'unconfirmed') {
                return { kind: 'unreachable', why: 'no validator vouched for the code\'s key', unconfirmed: true };
            }
            if (holds === 'not') return { kind: 'mismatch' };
        }
        return { kind: 'member', member: said.member, address: said.address, confirmed: true };
    }
    const proof = keyProof(derivePublicKey(secret), secret, 'GET', `/whois/${needle}`, undefined, get(activeBase));
    // No chain to sign the lookup for: the node answers an unsigned lookup of
    // a KEY as for a key nobody holds, whatever the ledger holds, so that
    // answer is no answer.
    if (!proof && kind !== 'address') return { kind: 'unreachable', why: 'no chain to sign the lookup for' };
    let who: api.WhoisResult;
    try {
        who = await api.whois(get(activeBase), needle, proof);
    } catch (e) {
        const why = String((e as Error)?.message ?? e);
        console.warn(`[resolve] ${needle.slice(0, 8)}… not looked up: ${why}`);
        return { kind: 'unreachable', why };
    }
    // A node error is a 200 body of shape `{error}` (a credential it did not
    // take), not an answer.
    if (who.error !== undefined) return { kind: 'unreachable', why: who.error };
    if (who.member === null || who.member === undefined) return { kind: 'unknown' };
    return { kind: 'member', member: who.member, address: who.address ?? null, confirmed: true };
}

/**
 * Does the confirmed row `member` (served at `address`) hold `keyHex`, the key
 * a scanned code carries? Where the address derives from the key on this
 * ledger, it does. Otherwise (a rotation keeps the address and moves the key)
 * the validators must say that the key's account is this row.
 */
async function rowHoldsKey(
    member: number,
    address: string | null,
    keyHex: string,
    secret: Uint8Array,
): Promise<'holds' | 'not' | 'unconfirmed' | 'unanswered'> {
    const chain = declaredChainId(get(networkId), get(customChainId));
    if (chain !== null && address !== null && addressOfKey(chain, keyHex) === address) return 'holds';
    const held = await confirmedWhoisAddress(keyHex, secret);
    if (held === 'unconfirmed' || held === 'unanswered') return held;
    return held.member === member ? 'holds' : 'not';
}
