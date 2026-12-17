/**
 * Local display names, PER CHAIN. There are no usernames on the ledger and no
 * attestations either: an account is a set of keys, and what makes it
 * accountable is the standing others have staked on it. A name given here is
 * a label this device keeps for itself and never sends anywhere.
 *
 * **A member id names a row of ONE ledger.** Member 3 of one chain and member
 * 3 of another are two people, and a chain founded again seats strangers under
 * the ids its last roll held. So a name is filed under the chain it was given
 * on, and `nicknames` is the bucket of the chain this device reads now: the
 * declared chain id where one is declared, else the one the node reports
 * (`node.ts` keeps `nameChain` set), else `''` while no chain is known.
 *
 * Names kept before they were filed per chain are adopted by the first chain
 * this device reads afterwards — the chain they were given on, unless the
 * device changed chains meanwhile, which is the mislabelling the filing ends.
 */

import { derived, get, writable } from 'svelte/store';

import { lsGet, lsRemove, lsSet } from '../common/safeStorage';

const NAMES_BY_CHAIN_KEY = 'edet-names-by-chain';
/** Where names were kept before they were filed per chain. */
const LEGACY_NAMES_KEY = 'edet-names';

export type Names = Record<number, string>;
export type NamesByChain = Record<string, Names>;

function loadByChain(): NamesByChain {
    const raw = lsGet(NAMES_BY_CHAIN_KEY);
    if (!raw) return {};
    try {
        const parsed = JSON.parse(raw);
        return parsed && typeof parsed === 'object' ? (parsed as NamesByChain) : {};
    } catch {
        return {};
    }
}

function loadLegacy(): Names | null {
    const raw = lsGet(LEGACY_NAMES_KEY);
    if (!raw) return null;
    try {
        const parsed = JSON.parse(raw);
        if (!parsed || typeof parsed !== 'object') return null;
        const names: Names = {};
        for (const [id, name] of Object.entries(parsed)) if (typeof name === 'string' && name.trim()) names[Number(id)] = name;
        return Object.keys(names).length ? names : null;
    } catch {
        return null;
    }
}

/** Every name this device keeps, by chain id. Never leaves this device. */
export const nicknamesByChain = writable<NamesByChain>(loadByChain());
nicknamesByChain.subscribe((n) => lsSet(NAMES_BY_CHAIN_KEY, JSON.stringify(n)));

/** The chain whose names are in view (`node.ts` sets it); `''` while none is known. */
export const nameChain = writable<string>('');

// The names kept before the filing, adopted once by the first chain read.
nameChain.subscribe((chain) => {
    if (!chain) return;
    const legacy = loadLegacy();
    if (legacy === null) {
        lsRemove(LEGACY_NAMES_KEY);
        return;
    }
    nicknamesByChain.update((all) => ({ ...all, [chain]: { ...legacy, ...(all[chain] ?? {}) } }));
    lsRemove(LEGACY_NAMES_KEY);
});

/** The names of the chain in view, by member id: `$nicknames[id]`. */
export const nicknames = derived([nicknamesByChain, nameChain], ([$all, $chain]) => $all[$chain] ?? {});

/** Name `id` on the chain in view; an empty name forgets the one held. */
export function setNickname(id: number, name: string): void {
    const chain = get(nameChain);
    nicknamesByChain.update((all) => {
        const bucket = { ...(all[chain] ?? {}) };
        if (name.trim() === '') delete bucket[id];
        else bucket[id] = name.trim();
        const next = { ...all, [chain]: bucket };
        if (Object.keys(bucket).length === 0) delete next[chain];
        return next;
    });
}
