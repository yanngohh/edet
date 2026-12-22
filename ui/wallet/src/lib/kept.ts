/**
 * **The acting identity's own figures, kept for when no node answers.**
 *
 * What the node serves a member about themselves — their own detail
 * (`/member/<id>`) and the contracts they are a party to — is kept on this
 * device as the poll reads it, filed per identity and chain
 * (`filing.ts::filingOf`): nothing about anybody else, and nothing one
 * identity can read of another's. While no node answers (`offline.ts`), an
 * identity the app has not read since it opened is shown what was kept for
 * it, and the offline ribbon dates what is on screen from the older of this
 * and the network's own last read (`readAsOf`). Where nothing was kept, the
 * screens say the account has not been read yet, never that it is empty.
 *
 * The poll's next answer for the identity replaces it, and is kept in turn.
 * Rewritten when a figure moved, and otherwise at most every
 * `LAST_READ_REWRITE_MS`, so the time kept is never older than that.
 *
 * **Sealed to the identity's own secret.** A node serves these figures sealed
 * to the member's key, so nobody reads them on the way without the secret;
 * kept here they are no easier to read. They are encrypted with
 * XChaCha20-Poly1305 under a key derived (HKDF-SHA256, under `KEPT_LABEL`)
 * from the secret this device holds for the identity, a fresh nonce on every
 * write, and the filing — chain, public key, member number — bound as
 * associated data, so a record opens only under the identity it was kept
 * for. Nothing is kept, and nothing read, while this device holds no secret
 * for the acting identity: with the vault locked (a passphrase set and not
 * entered) the ring is empty and there is no filing at all. A record that does
 * not open is nothing kept — the screens say the account has not been read
 * yet — and a record an earlier build left unsealed is removed where it is
 * found, not sealed in its place: the next answer is kept sealed.
 *
 * What this protects is what the vault protects (`common/vault.ts`), since
 * the secret lives there. In the desktop and Android apps the vault's key is
 * in the system's keychain or keystore, so a copy of this app's storage alone
 * opens neither the vault nor these figures. In browser dev mode, or where
 * the keychain or keystore is not available, the vault's key sits in browser
 * storage beside the data: whoever can read all of it opens the vault, and
 * these figures with it, unless a passphrase is set. What it does not hide:
 * which identities have figures kept (the filing is stored in the clear, as
 * every record filed per identity is), how large the record is (roughly how
 * many contracts), and anything on screen while the app is open and the vault
 * unlocked.
 */
import { xchacha20poly1305 } from '@noble/ciphers/chacha';
import { hkdf } from '@noble/hashes/hkdf';
import { sha256 } from '@noble/hashes/sha2';
import { randomBytes } from '@noble/hashes/utils';
import { derived, get, writable, type Readable } from 'svelte/store';

import type { ContractView, MemberDetail } from './api';
import { currentActorId, heldSecret } from './actors';
import { bytesToHex, derivePublicKey, hexToBytes } from './crypto';
import { actingFiling, filedUnder, fileUnder, pruneFiled, type Filing } from './filing';
import { contractsList, myMember } from './node';
import { LAST_READ_REWRITE_MS, lastRead, offline } from './offline';

/** One identity's own figures as last read, and when. */
export interface KeptOwn {
    member: MemberDetail;
    /** The contracts the member is debtor or creditor of, as served to it. */
    contracts: ContractView[];
    /** When they were read, in milliseconds. */
    at: number;
}

const KEPT_KEY = 'edet.keptOwn';

/** The label the kept figures' key is derived under, from the identity's
 *  secret and for nothing else. */
const KEPT_LABEL = 'edet-kept-own-v1';
const NONCE_LEN = 24;

/** A kept record as stored: the figures encrypted, hex. */
interface SealedKept {
    v: 1;
    nonce: string;
    box: string;
}

function isSealed(v: unknown): v is SealedKept {
    const o = v as Partial<SealedKept> | null;
    return !!o && o.v === 1 && typeof o.nonce === 'string' && typeof o.box === 'string';
}

const utf8 = (text: string) => new TextEncoder().encode(text);

/** The key `filing`'s records are sealed under, derived under `label`, or
 *  null where this device does not hold the secret the filing names. */
function keptKey(filing: Filing, label = KEPT_LABEL): Uint8Array | null {
    const secret = heldSecret(filing.actor);
    if (secret === null || bytesToHex(derivePublicKey(secret)) !== filing.key) return null;
    return hkdf(sha256, secret, undefined, utf8(label), 32);
}

/** What a sealed record is bound to: the identity it was kept for, and the label it was sealed under. */
function boundTo(filing: Filing, label = KEPT_LABEL): Uint8Array {
    return utf8(JSON.stringify([label, filing.chain, filing.key, filing.actor]));
}

/**
 * **Keep `value` under `storeKey` for `filing`, sealed as the own figures
 * are**: under a key derived from the identity's secret with `label`, which
 * no other record shares, a fresh nonce, and the filing bound as associated
 * data. False, and nothing kept, where this device does not hold the secret.
 * What the pass and the count a member promised offline are kept with
 * (`pass.ts`).
 */
export function keepSealed(storeKey: string, label: string, filing: Filing, value: unknown): boolean {
    const key = keptKey(filing, label);
    if (key === null) return false;
    const nonce = randomBytes(NONCE_LEN);
    const box = xchacha20poly1305(key, nonce, boundTo(filing, label)).encrypt(utf8(JSON.stringify(value)));
    fileUnder(storeKey, filing, { v: 1, nonce: bytesToHex(nonce), box: bytesToHex(box) } satisfies SealedKept);
    return true;
}

/** **What `keepSealed` kept under `storeKey` for `filing`**, parsed, or null:
 *  nothing kept, no secret held for it, or a record that does not open. */
export function openSealed(storeKey: string, label: string, filing: Filing | null): unknown {
    if (filing === null) return null;
    const key = keptKey(filing, label);
    const v = filedUnder(storeKey, filing);
    if (key === null || !isSealed(v)) return null;
    try {
        const plain = xchacha20poly1305(key, hexToBytes(v.nonce), boundTo(filing, label)).decrypt(hexToBytes(v.box));
        return JSON.parse(new TextDecoder().decode(plain));
    } catch {
        return null;
    }
}

/** Drop every record an earlier build kept unsealed, whoever it was filed under. */
function dropUnsealed(): void {
    pruneFiled(KEPT_KEY, isSealed);
}

function openKept(filing: Filing, key: Uint8Array): KeptOwn | null {
    const v = filedUnder(KEPT_KEY, filing);
    if (!isSealed(v)) return null;
    try {
        const plain = xchacha20poly1305(key, hexToBytes(v.nonce), boundTo(filing)).decrypt(hexToBytes(v.box));
        const o: unknown = JSON.parse(new TextDecoder().decode(plain));
        return isKept(o, filing.actor) ? o : null;
    } catch {
        return null;
    }
}

/** The contracts of `list` that `member` is a party to. */
export function ownContracts(list: ContractView[], member: number): ContractView[] {
    return list.filter((c) => c.debtor === member || c.creditor === member);
}

function isKept(v: unknown, actor: number): v is KeptOwn {
    const o = v as Partial<KeptOwn> | null;
    return (
        !!o &&
        !!o.member &&
        o.member.id === actor &&
        Array.isArray(o.contracts) &&
        typeof o.at === 'number' &&
        Number.isFinite(o.at)
    );
}

/** What was kept for `filing`, or null: where nothing was, where this device
 *  does not hold its secret, and where the record does not open. */
export function keptOwnOf(filing: Filing | null): KeptOwn | null {
    if (filing === null) return null;
    dropUnsealed();
    const key = keptKey(filing);
    return key === null ? null : openKept(filing, key);
}

/**
 * **Keep `member` and its contracts under `filing`**, sealed, read at `now`,
 * when a figure moved or `LAST_READ_REWRITE_MS` passed since the last write.
 * A detail of another member is not this identity's and keeps nothing, nor
 * does an identity whose secret this device does not hold. Returns whether
 * it wrote.
 */
export function keepOwn(filing: Filing, member: MemberDetail, contracts: ContractView[], now = Date.now()): boolean {
    if (member.id !== filing.actor) return false;
    const key = keptKey(filing);
    if (key === null) return false;
    dropUnsealed();
    const own = ownContracts(contracts, filing.actor);
    const prior = openKept(filing, key);
    if (prior && now - prior.at < LAST_READ_REWRITE_MS && JSON.stringify([prior.member, prior.contracts]) === JSON.stringify([member, own])) {
        return false;
    }
    const nonce = randomBytes(NONCE_LEN);
    const box = xchacha20poly1305(key, nonce, boundTo(filing)).encrypt(utf8(JSON.stringify({ member, contracts: own, at: now } satisfies KeptOwn)));
    fileUnder(KEPT_KEY, filing, { v: 1, nonce: bytesToHex(nonce), box: bytesToHex(box) } satisfies SealedKept);
    return true;
}

/**
 * **Whose own figures are on screen, and from where**: the identity they are
 * of, when they were read, and whether they came off this device (`kept`)
 * rather than from a node since the app opened. Null where the acting
 * identity's own have not been read at all.
 */
export const ownRead = writable<{ actor: number; at: number; kept: boolean } | null>(null);

/**
 * **When what is on screen was read, as the offline ribbon says it**: the
 * network's last read, or the kept figures shown beside it where those are
 * older. Null where neither was kept.
 */
export const readAsOf: Readable<number | null> = derived([lastRead, ownRead], ([$last, $own]) => {
    const times = [$last?.at, $own?.kept ? $own.at : undefined].filter((t): t is number => typeof t === 'number');
    return times.length === 0 ? null : Math.min(...times);
});

let started: (() => void) | null = null;

/**
 * **Keep the acting identity's own figures, and show them while offline.**
 * Every answer the poll gives for the identity is kept (`keepOwn`); while no
 * node answers, an identity whose own figures were not read since the app
 * opened — the app opened offline, or the identity changed since — is shown
 * what was kept for it, or nothing where nothing was. Idempotent; returns
 * the stop.
 */
export function startKeptOwn(): () => void {
    if (started) return started;
    dropUnsealed();
    const filing = actingFiling();
    /** What was put in place from the device, so it is never kept as a fresh read. */
    let restored: { member: MemberDetail; contracts: ContractView[] } | null = null;
    /** The list on screen when the identity changed (or the app opened): not
     *  a read for the identity now acting until the poll replaces it. */
    let stale: ContractView[] = get(contractsList);
    let lastWhose: string | undefined = undefined;

    // Whether the identity's own figures were read this session is asked of
    // the acting member, filed or not: a device that declares no chain keeps
    // nothing, and still reads.
    const stopWhose = derived([currentActorId, filing], (v) => v).subscribe(([actor, f]) => {
        const whose = JSON.stringify([actor, f?.key ?? null, f?.chain ?? null]);
        if (whose === lastWhose) return;
        lastWhose = whose;
        stale = get(contractsList);
        ownRead.set(null);
    });

    const stopKeep = derived([myMember, contractsList, currentActorId, filing], (v) => v).subscribe(([member, contracts, actor, f]) => {
        if (member === null || actor === null || member.id !== actor) return;
        if (restored !== null && (member === restored.member || contracts === restored.contracts)) return;
        if (contracts === stale) return;
        const now = Date.now();
        if (f !== null && f.actor === actor) keepOwn(f, member, contracts, now);
        const shown = get(ownRead);
        if (shown === null || shown.actor !== actor || shown.kept) ownRead.set({ actor, at: now, kept: false });
    });

    const stopShow = derived([offline, filing, myMember], (v) => v).subscribe(([off, f, member]) => {
        if (!off || f === null) return;
        const shown = get(ownRead);
        if (member !== null && member.id === f.actor && shown !== null && shown.actor === f.actor) return;
        const kept = keptOwnOf(f);
        if (kept) {
            restored = { member: kept.member, contracts: kept.contracts };
            ownRead.set({ actor: f.actor, at: kept.at, kept: true });
            contractsList.set(kept.contracts);
            myMember.set(kept.member);
        } else if (member !== null && member.id !== f.actor) {
            // Another identity's detail is not this one's. The list stays:
            // the screens read their own rows out of it, as they do online
            // until the poll answers for the identity now acting.
            restored = null;
            myMember.set(null);
        }
    });

    started = () => {
        stopWhose();
        stopKeep();
        stopShow();
        started = null;
    };
    return started;
}
