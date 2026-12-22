/**
 * **The accounts the validators named to this device**, kept for when no
 * node answers.
 *
 * Online, a counterparty is an account only on the validators' word: an
 * address resolves to a member on what validators holding more than a third
 * of the power signed (`resolve.ts`), and a request names its counterparty by
 * an id the screen shows at the address the validators signed for it
 * (`confirm.ts::confirmIdentity`). Offline nobody can be asked, so each of
 * those answers is kept here as it lands — the account, its address, the
 * epoch and the time it was named — and offline the device trades with these
 * accounts and nobody else (`offlineLookup`, `namedByKey`). Where no member
 * list was read since the app opened, the screens name an account at the
 * address kept here for it (`namedAddress`, `display.ts::addressOf`).
 *
 * **Kept per identity and chain** (`filing.ts::keyFilingNow`), like the codes
 * this device signs: what one identity was told about its counterparties is
 * read by that identity. The record is the validators' word at the time it
 * was given and nothing newer: a member suspended or rotated since is not
 * known to it, which is why a key that no longer derives the address kept
 * maps to nobody, and why the ledger still decides every purchase it allows.
 */
import { derived, get, readable, writable, type Readable } from 'svelte/store';

import { actingKeyFiling, filedUnder, fileUnder, keyFilingNow, type KeyFiling } from './filing';
import { addressOfKey } from './invite';
import { declaredChainId } from './networks';
import { customChainId, networkId, networkView } from './node';

/** One account the validators named: its id, its address, and when. */
export interface NamedAccount {
    member: number;
    /** `0x` and forty hex digits, lower case. */
    address: string;
    /** The ledger's epoch when it was named, as last read; null before any read. */
    epoch: number | null;
    /** When it was named, in milliseconds. */
    at: number;
}

const NAMED_KEY = 'edet.named';

/** The most accounts kept per identity; the oldest named go first. */
export const NAMED_CAP = 2_000;

/** How long an answer already kept is not written again for being repeated. */
export const NAMED_REWRITE_MS = 3_600_000;

const ADDRESS = /^0x[0-9a-f]{40}$/;

function load(filing: KeyFiling | null): NamedAccount[] {
    const list = filedUnder(NAMED_KEY, filing);
    if (!Array.isArray(list)) return [];
    return list
        .filter(
            (e): e is NamedAccount =>
                !!e &&
                typeof e.member === 'number' &&
                Number.isInteger(e.member) &&
                e.member >= 0 &&
                typeof e.address === 'string' &&
                ADDRESS.test(e.address) &&
                typeof e.at === 'number',
        )
        // Read as these four and nothing else: an entry an earlier build
        // stored with more on it (a capacity) loads as the account it names.
        .map((e) => ({ member: e.member, address: e.address, epoch: e.epoch, at: e.at }));
}

/** The acting identity's record. */
export function namedAccounts(filing: KeyFiling | null = keyFilingNow()): NamedAccount[] {
    return load(filing);
}

/** Moves at every write of the record, so `namedAddress` reads it again. */
const written = writable(0);

/**
 * **Keep that the validators named `member` at `address`.** An address names
 * one account and an account has one address, so an entry for either is
 * replaced; one kept within `NAMED_REWRITE_MS` with the same pair is left as
 * it is. Nothing is kept with no identity to file it under or an address
 * that is not one.
 */
export function recordNamed(member: number, address: string | null | undefined, now = Date.now()): void {
    if (!Number.isInteger(member) || member < 0 || typeof address !== 'string') return;
    const addr = address.toLowerCase();
    if (!ADDRESS.test(addr)) return;
    const filing = keyFilingNow();
    if (filing === null) return;
    const list = load(filing);
    const same = list.find((e) => e.member === member && e.address === addr);
    if (same && now - same.at < NAMED_REWRITE_MS) return;
    const epoch = get(networkView)?.epoch;
    const entry: NamedAccount = { member, address: addr, epoch: typeof epoch === 'number' ? epoch : null, at: now };
    const rest = list.filter((e) => e.member !== member && e.address !== addr);
    fileUnder(NAMED_KEY, filing, [entry, ...rest].slice(0, NAMED_CAP));
    written.update((n) => n + 1);
}

/**
 * **The address the validators named for an account, as a store**: a lookup
 * over the acting identity's record that follows the identity and every
 * write to it, null for an account this device was never told about. It is
 * what a screen shows an account at where no member list was read since the
 * app opened (`display.ts::addressOf`): only what the validators signed,
 * never an address one node served. Built at its first subscriber, so
 * importing this module reads nothing.
 */
export const namedAddress: Readable<(member: number) => string | null> = readable<(member: number) => string | null>(
    () => null,
    (set) =>
        derived([actingKeyFiling(), written], ([filing]) => filing).subscribe((filing) => {
            const byMember = new Map(load(filing).map((e) => [e.member, e.address]));
            set((member) => byMember.get(member) ?? null);
        }),
);

/** The account the validators named at `address`, or null. */
export function namedByAddress(address: string, filing: KeyFiling | null = keyFilingNow()): NamedAccount | null {
    const addr = address.toLowerCase();
    return load(filing).find((e) => e.address === addr) ?? null;
}

/**
 * **The account a key names, as far as the record can say**: the one at the
 * address the key derives on the declared chain (`invite.ts::addressOfKey`),
 * which is the address an account seated with that key keeps. A key an
 * account rotated to derives another address, so it maps to nobody here:
 * offline that is a key this device cannot place, and it is refused.
 */
export function namedByKey(keyHex: string, filing: KeyFiling | null = keyFilingNow()): NamedAccount | null {
    const chain = declaredChainId(get(networkId), get(customChainId));
    if (chain === null || !/^[0-9a-f]{64}$/i.test(keyHex)) return null;
    return namedByAddress(addressOfKey(chain, keyHex.toLowerCase()), filing);
}
