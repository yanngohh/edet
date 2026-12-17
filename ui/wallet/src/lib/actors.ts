/**
 * The actor system: who am I in this community?
 *
 * The node is a shared ledger of numbered members; the app always acts *as*
 * one of them — the "current actor". Acting requires the member's Ed25519
 * secret, and this device holds exactly the secrets of identities created or
 * restored HERE (dev founders included: their recovery phrases are printed
 * by the launcher and restored through the same onboarding flow). There is
 * no fallback to derive anyone else's key: transactions needing other
 * parties' signatures go through the node's pending-signature pool, where
 * those parties sign from their own devices (see lib/submit.ts).
 *
 * A special 'pending' slot carries the secret of a freshly created identity
 * that has no member id yet. That is not a waiting room for an
 * admission — there is none — but for the identity's FIRST TRADE: an account
 * is seated by the first bonded trade that names its key, so a device sits in
 * this slot until a counterparty has traded with it and the ledger has a name
 * for it.
 *
 * Custody: secrets are persisted through the identity vault
 * (common/vault.ts) — XChaCha20-Poly1305 ciphertext in IndexedDB, wrapped
 * by a device key held in a separate store; never plaintext localStorage.
 * The recovery phrase itself is NEVER stored — it is shown once at
 * creation.
 *
 * The local names a member gives others live in `names.ts`, filed per chain.
 */

import { derived, writable, get } from 'svelte/store';

import { lsGet, lsSet, lsRemove } from '../common/safeStorage';
import { loadVault, persistVault, type SecretRing } from '../common/vault';
import { bytesToHex, derivePublicKey } from './crypto';
import { isMemberKey } from './memberKeys';
import { requireProof } from './reauth';
import type { Party } from './api';

/** Reserved secret-ring slot for a created-but-not-yet-admitted identity. */
const PENDING_SLOT = 'pending';

/** The prefix of a slot named by its secret's own public key (`withSecret`). */
const KEY_SLOT = 'key:';

const ACTOR_KEY = 'edet-actor';

// --------------------------------------------------------------- current ----

function loadActorId(): number | null {
    const raw = lsGet(ACTOR_KEY);
    if (raw === null || raw === '') return null;
    const n = Number(raw);
    return Number.isInteger(n) && n >= 0 ? n : null;
}

/** The member id the app is acting as, or null before onboarding picks one. */
export const currentActorId = writable<number | null>(loadActorId());

currentActorId.subscribe((id) => {
    if (id === null) lsRemove(ACTOR_KEY);
    else lsSet(ACTOR_KEY, String(id));
});

export function chooseActor(id: number): void {
    currentActorId.set(id);
}

export function clearActor(): void {
    currentActorId.set(null);
}

// -------------------------------------------------------------- secret ring ----

/**
 * Ed25519 secrets held on this device (member id -> 32 bytes). Starts empty;
 * `initActors()` fills it from the encrypted vault before the app renders,
 * and every later change is re-encrypted back into the vault.
 */
export const keyring = writable<SecretRing>({});

let vaultLoaded = false;

/**
 * Load the identity vault into the keyring. Must complete before anything
 * signs; App.svelte gates first render on it. Throws when the vault exists
 * but cannot be opened (corrupt store / foreign device key) so the failure
 * is loud instead of silently starting a fresh ring over it.
 */
export async function initActors(): Promise<void> {
    const ring = await loadVault();
    keyring.set(ring);
    vaultLoaded = true;
}

keyring.subscribe((k) => {
    // Persist only after the initial vault load: the empty first emission
    // must never overwrite an existing vault.
    if (vaultLoaded) void persistVault(k);
});

/**
 * The ring with `secret` in `slot`. **A different secret already there is
 * kept**, under a slot named by its own public key (`key:` and the hex): the
 * secret written over may be the only copy of an identity — a key of another
 * ledger, or of a chain founded again, whose number a new key now holds —
 * and dropping one is an act behind a proof (`forgetSecret`). No member id
 * reads a slot named by a key (`heldSecret`); `heldSecretOfParty`, which
 * derives every held secret's key, finds it, and the vault and the backup
 * carry it. The incoming secret's own key slot is not kept beside it.
 */
function withSecret(k: SecretRing, slot: string, secret: number[]): SecretRing {
    const next = { ...k };
    const held = next[slot];
    if (held && held.join(',') !== secret.join(',')) next[keySlot(held)] = held;
    delete next[keySlot(secret)];
    next[slot] = secret;
    return next;
}

function keySlot(secret: number[]): string {
    return KEY_SLOT + bytesToHex(derivePublicKey(Uint8Array.from(secret)));
}

export function rememberSecret(id: number, secret: Uint8Array | number[]): void {
    const arr = Array.from(secret);
    keyring.update((k) => withSecret(k, String(id), arr));
}

/**
 * Forget the ring in memory. The vault on disk is untouched, and the next
 * `initActors` opens it again; the subscription above persists nothing until
 * it has, so forgetting is never a write. What `lib/relock.ts` does to a vault
 * left open with the rule off.
 */
export function dropRing(): void {
    vaultLoaded = false;
    keyring.set({});
}

/**
 * Forget an identity this device holds: an act behind a fresh proof
 * (`reauth.ts`), since the secret it drops may be the only copy there is.
 * Throws `ProofRequired` without one.
 */
export function forgetSecret(id: number): void {
    requireProof('forget');
    keyring.update((k) => {
        const next = { ...k };
        delete next[id];
        return next;
    });
}

/** The secret this device holds for member `id`, or null. No fallbacks: a
 *  secret we don't hold means that party signs from their own device. */
/** Public keys of held secrets, by the secret's bytes: one derivation per
 *  secret, since this is asked on every signed read. */
const publicHexOf = new Map<string, string>();
function publicHex(secret: Uint8Array): string {
    const tag = secret.join(',');
    let hex = publicHexOf.get(tag);
    if (hex === undefined) {
        hex = bytesToHex(derivePublicKey(secret));
        publicHexOf.set(tag, hex);
    }
    return hex;
}

/**
 * The secret this device holds for member `id`, or null.
 *
 * **A slot is a claim the ledger can contradict.** The ring is filed by
 * member id, and an id names whoever the ledger this device reads seated
 * under it: on a chain founded again, or after the member's keys were
 * rotated away, the slot holds a secret that is not that member's key. Signing
 * with it put a stranger's signature on the envelope and counted it toward the
 * threshold, so a purchase from member 4 went out "signed by both parties" and
 * was refused at the node (walk 3 on the handset, 2026-10-06: the phone's
 * identity on the previous chain had been member 4). A slot the ledger says is
 * not the member's is not held; while the ledger has not said, it is.
 */
export function heldSecret(id: number): Uint8Array | null {
    const held = get(keyring)[id];
    if (!held) return null;
    const secret = Uint8Array.from(held);
    return isMemberKey(id, publicHex(secret)) === false ? null : secret;
}

export function holdsSecret(id: number): boolean {
    return heldSecret(id) !== null;
}

/** The signing secret for member `id`; throws when this device doesn't hold
 *  it (callers must route through the pending pool instead). */
export function secretOf(id: number): Uint8Array {
    const held = heldSecret(id);
    if (!held) throw new Error(`no secret held for member ${id}`);
    return held;
}

// ------------------------------------------------------ pending identity ----

/** Secret of a created identity awaiting sponsor admission (no id yet). */
export const pendingIdentity = derived(keyring, ($k) => {
    const secret = ($k as Record<string, number[]>)[PENDING_SLOT];
    return secret ? Uint8Array.from(secret) : null;
});

export function setPendingSecret(secret: Uint8Array | number[]): void {
    keyring.update((k) => ({ ...k, [PENDING_SLOT]: Array.from(secret) }) as SecretRing);
}

/**
 * Does this device hold the secret for `party`, and which one?
 *
 * A party named by KEY is the newcomer's own identity, which lives in the
 * pending slot until their first trade commits — so the match is made by
 * deriving each held secret's public key rather than by any id, because an id is
 * precisely what that party does not have yet. Held member secrets are checked
 * too, so a counterparty naming an established member by key still resolves
 * here rather than looking unsignable.
 */
export function heldSecretOfParty(party: Party): Uint8Array | null {
    if ('Member' in party) return heldSecret(party.Member);
    const want = party.Key.join(',');
    for (const raw of Object.values(get(keyring) as Record<string, number[]>)) {
        const secret = Uint8Array.from(raw);
        if (derivePublicKey(secret).join(',') === want) return secret;
    }
    return null;
}

export function holdsParty(party: Party): boolean {
    return heldSecretOfParty(party) !== null;
}

/** The signing secret for `party`; throws when this device does not hold it. */
export function secretOfParty(party: Party): Uint8Array {
    const held = heldSecretOfParty(party);
    if (!held) throw new Error(`no secret held for ${JSON.stringify(party)}`);
    return held;
}

/** Promote the pending identity to a real member id (post-admission); a
 *  different secret the slot held is kept (`withSecret`). */
export function adoptPendingSecret(id: number): void {
    keyring.update((k) => {
        const secret = k[PENDING_SLOT];
        if (!secret) return k;
        const next = withSecret(k, String(id), secret);
        delete next[PENDING_SLOT];
        return next;
    });
}

/** The secret this device acts with: the acting member's held secret, or,
 *  with no member to act as, the identity waiting for its first trade. */
export function actingSecret(): Uint8Array | null {
    const id = get(currentActorId);
    return id !== null ? heldSecret(id) : get(pendingIdentity);
}

/**
 * **The keys this device keeps besides the one it acts with**, by public key
 * (hex), each once: every slot the vault's count reads (the identity waiting
 * for its first trade is not one), a slot named by its key (`withSecret`)
 * among them, less `acting`'s key. What Settings lists under the count.
 */
export function keptKeys(ring: SecretRing, acting: Uint8Array | null): string[] {
    const own = acting === null ? null : publicHex(acting);
    const out: string[] = [];
    for (const [slot, raw] of Object.entries(ring as Record<string, number[]>)) {
        if (slot === PENDING_SLOT || !Array.isArray(raw)) continue;
        const hex = publicHex(Uint8Array.from(raw));
        if (hex !== own && !out.includes(hex)) out.push(hex);
    }
    return out;
}

/**
 * Forget a key this device keeps (`keptKeys`): every slot that holds it, and
 * never the one it acts with. Behind a fresh proof, as `forgetSecret` is,
 * since the secret may be the only copy there is.
 */
export function forgetKept(keyHex: string): void {
    requireProof('forget');
    const acting = actingSecret();
    if (acting !== null && publicHex(acting) === keyHex) return;
    keyring.update((k) => {
        const next = { ...(k as Record<string, number[]>) };
        for (const [slot, raw] of Object.entries(next)) {
            if (slot !== PENDING_SLOT && Array.isArray(raw) && publicHex(Uint8Array.from(raw)) === keyHex) delete next[slot];
        }
        return next as SecretRing;
    });
}

/** Forget the identity waiting for its first trade: behind a proof, as
 *  `forgetSecret` is. */
export function clearPendingSecret(): void {
    requireProof('forget');
    keyring.update((k) => {
        const next = { ...(k as Record<string, number[]>) };
        delete next[PENDING_SLOT];
        return next as SecretRing;
    });
}
