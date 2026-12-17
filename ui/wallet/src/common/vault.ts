/**
 * The identity vault: secret material encrypted at rest.
 *
 * The secret ring (member id → Ed25519 secret) is the only secret the app
 * persists. It is stored as an XChaCha20-Poly1305 ciphertext in IndexedDB,
 * encrypted with a random 32-byte device key kept in a *separate* IndexedDB
 * store — the same wrapping layer the backup key uses.
 *
 * Where the device key lives (threat model, stated honestly)
 * -----------------------------------------------------------
 *   - Tauri app: in the OS keychain (macOS Keychain / Windows Credential
 *     Manager / freedesktop Secret Service) via the `keychain_*` IPC
 *     commands. The ciphertext in IndexedDB is then genuine at-rest
 *     protection: browser-storage dumps alone cannot open the vault.
 *   - Android Tauri: in the Android Keystore, via the `keystore_*` IPC
 *     commands (the `edet-keystore` mobile plugin wraps a random 32-byte
 *     device key with a non-exportable Keystore-resident AES key; see
 *     README.md, "Known and bounded"). Falls back to the
 *     IndexedDB store below on any plugin error (old API level, corrupted
 *     Keystore) so the app stays usable.
 *   - Browser dev mode, or keychain/keystore unavailable: in a separate
 *     IndexedDB store. That wrapping is NOT at-rest encryption against full
 *     device access — the key sits beside the data. On Android the WebView
 *     storage is at least app-sandboxed by the OS (other apps cannot read
 *     it). `deviceKeyBackend` reports which mode is live.
 *
 * A pre-keychain/pre-keystore IndexedDB device key is migrated into the OS
 * backend on first launch so existing vaults stay decryptable — the
 * *existing* key is wrapped, never regenerated, and the IndexedDB copy is
 * deleted only once the OS backend confirms the key is stored.
 *
 * The recovery phrase is NEVER stored, in the vault or anywhere else.
 *
 * The passphrase
 * --------------
 * A member may set one. When they have, the vault key is the device key mixed
 * with a key derived from the passphrase, so the secrets cannot be read — by
 * anybody, including this app — until it is entered. That is what makes an
 * unlocked device a smaller loss than an unlocked vault, and it is the only
 * thing standing between somebody holding the device and somebody signing with
 * it: the device key alone is available to whoever has the phone unlocked.
 *
 * The passphrase is never stored. What is stored is its scrypt SALT and a
 * verifier — a hash of the derived key WITH the device key — so a wrong entry
 * can be told apart from a corrupt vault, and a copy of this app's storage
 * alone tests no guess against it: guessing needs the device key, as opening
 * the vault does. `scrypt` at N=2^15 costs about a tenth of a second per
 * attempt on a handset, which is what makes a short passphrase worth having at
 * all.
 *
 * **Forgetting it is not recoverable, and must not be.** A vault that could be
 * opened without it would not be protecting anything. The recovery phrase is
 * the way back, which is why it is shown once at creation and why the backup
 * export exists.
 */

import localforage from 'localforage';
import { invoke } from '@tauri-apps/api/core';
import { xchacha20poly1305 } from '@noble/ciphers/chacha';
import { scrypt } from '@noble/hashes/scrypt';
import { sha256 } from '@noble/hashes/sha256';
import { randomBytes } from '@noble/hashes/utils';
import { writable, type Readable } from 'svelte/store';

import { lsGet, lsRemove } from './safeStorage';
import { isTauri } from '../lib/api';
import { bytesToHex, hexToBytes } from '../lib/crypto';

const DEVICE_KEY_KEY = 'edet.deviceKey';
/**
 * Set when the member started the vault over (`resetUnreadableVault`) and the
 * OS backend would not take the fresh key: the key then lives in browser
 * storage, and the blob the OS still cannot open is the one the member chose
 * to abandon — so it is read as the downgrade it is rather than routed to the
 * same choice again.
 */
const RESET_FALLBACK_KEY = 'edet.deviceKey.resetFallback';
const VAULT_KEY = 'edet.vault';
const META_KEY = 'edet.vaultMeta';
const LEGACY_SECRETS_KEY = 'edet-seeds';

const NONCE_LEN = 24;
const VAULT_AAD = new TextEncoder().encode('edet-vault-v1');

// Distinct store names so clearing the vault does not drop the device key
// (and vice versa) — the `secret` store split.
const secretStore = localforage.createInstance({
    name: 'edet',
    storeName: 'secret',
    description: 'edet device-local key material',
});
const vaultStore = localforage.createInstance({
    name: 'edet',
    storeName: 'vault',
    description: 'edet encrypted identity vault',
});

/** Secret ring shape as persisted: member id (or the reserved 'pending'
 *  slot for a not-yet-admitted identity, or `key:` and the public key of a
 *  secret kept from a member slot written over, `actors.ts::withSecret`) →
 *  32 bytes. */
export type SecretRing = Record<string, number[]>;

export interface VaultMeta {
    updated_at_ms: number;
    identities: number;
}

const metaStore = writable<VaultMeta | null>(null);
/** Last vault write (time + identity count), for the Settings status line. */
export const vaultMeta: Readable<VaultMeta | null> = { subscribe: metaStore.subscribe };

/** Which custody backend holds the device key (null until first resolved). */
export const deviceKeyBackend = writable<'keychain' | 'keystore' | 'local' | null>(null);

/**
 * **A custody downgrade the member has not been told about is the one this
 * app must not sign through.**
 *
 * `ensureDeviceKey` falls back to browser storage on any keychain or keystore
 * error — an old API level, a corrupt Keystore, a Secret Service that is not
 * running — because refusing to start would strand a member from their own
 * identity. What it must not do is fall back QUIETLY: on that path the device
 * key sits beside the ciphertext, so the vault is no longer protected against
 * anybody who can read the app's storage, and a member who believes their
 * secrets are in the OS keychain is acting on a promise the app is not keeping.
 *
 * So the fallback sets this, and the app blocks signing until the member has
 * seen it and said so. `null` means nothing to acknowledge.
 */
export const custodyDowngrade = writable<'keychain' | 'keystore' | null>(null);

/** Whether the member has seen the downgrade above and accepted it. */
export const custodyDowngradeAcknowledged = writable<boolean>(false);

/**
 * **This device holds a key it cannot open**, which is a different fact from
 * every other custody failure and needs a different answer.
 *
 * Usually it means the phone was restored from a backup or reset: the wrapped
 * device key came across, the Keystore key that wraps it did not, and nothing
 * on this device will ever open the vault beside it. But the Android plugin
 * reports EVERY failure to unwrap this way (`DeviceKeyStore.get`), a provider
 * fault that clears on the next start included — so the blob is never
 * overwritten here. Doing that automatically destroyed the one thing that
 * could still have opened the secrets had the fault been transient.
 *
 * Reading it as a downgrade would send the member to browser storage and tell
 * them their key store is broken. What it routes to instead is a choice the
 * MEMBER makes (`App.svelte`): try again, or start this device over from the
 * recovery phrase — and only that second, explicit act writes a fresh device
 * key over the blob (`resetUnreadableVault`).
 */
export const custodyUnreadable = writable<boolean>(false);

/**
 * **The OS key store did not answer over a vault sealed under its key**
 * (`ensureDeviceKey` threw `custody-unavailable`): an error or a call past
 * `CUSTODY_TIMEOUT_MS`, which no key in browser storage could stand in for.
 * Nothing was written, and it is usually a fault that clears on its own, so
 * the boot screen says so and offers trying again first (`App.svelte`), never
 * the generic "could not be opened" that points at starting over.
 */
export const custodyUnavailable = writable<boolean>(false);

/** The passphrase state of this device's vault. */
export type LockState =
    /** No passphrase set: the vault opens with the device key alone. */
    | 'none'
    /** A passphrase is set and has not been entered this session. */
    | 'locked'
    /** Entered, and the derived key is held in memory for this session only. */
    | 'unlocked';

export const lockState = writable<LockState>('none');

/**
 * scrypt parameters. `N` is what a handset can afford per attempt.
 *
 * **Fixed, because every stored lock record was derived with them**: a record
 * names its version (`v`), salt and verifier and no parameters, so a
 * different `N` here opens no existing vault — every member with a passphrase
 * would be locked out, short of a record version that names them and a
 * re-keying at the next unlock.
 * What bounds a guesser is the passphrase's floor (`lib/passphrase.ts`) and,
 * at the screen, the backoff (`lib/unlockBackoff.ts`).
 */
const SCRYPT = { N: 1 << 15, r: 8, p: 1, dkLen: 32 } as const;

/**
 * What is stored ABOUT a passphrase — never the passphrase.
 *
 * **Version 1 is an OFFLINE oracle**: its verifier is `sha256(derived key)`,
 * so anybody with a copy of this store tests passphrase guesses against it at
 * `SCRYPT` each, without the device key and without this app. It is read, and
 * replaced by version 2 at the first unlock that can reach the device key
 * (`unlock`), never written again.
 *
 * **Version 2 binds the verifier to the device key**
 * (`sha256(VERIFIER_DOMAIN ‖ device ‖ derived)`), so a guess costs what
 * opening the vault costs: the device key, which a copy of this store does not
 * hold where the OS keeps it. `device` is a check of the device key alone
 * (`sha256(DEVICE_DOMAIN ‖ device)`, nothing about the passphrase), so a
 * device key that is missing or not the one this record was written with
 * reads as "cannot check here", never as a wrong passphrase that costs the
 * member a backoff.
 */
type LockRecord =
    | { v: 1; salt: number[]; verifier: number[] }
    | { v: 2; salt: number[]; verifier: number[]; device: number[] };

const LOCK_KEY = 'edet.vault.lock';
const VERIFIER_DOMAIN = new TextEncoder().encode('edet-vault-verifier-v2');
const DEVICE_DOMAIN = new TextEncoder().encode('edet-vault-device-v2');

/** The passphrase-derived half of the vault key, for this session only. */
let unlocked: Uint8Array | null = null;
/**
 * **The device key the vault was last opened with, this session**
 * (`loadVault`), or first sealed with where there was none to open: every
 * write seals under it and never asks the OS again (`persistVault`,
 * `setPassphrase`). A write that re-asked the OS on every change met a
 * transient Keystore or keychain fault as "no OS key", fell back to a key
 * minted fresh in browser storage and sealed the vault under it, while the
 * next boot read the old key back from the OS and could not open what was
 * written. Cleared on lock and on a reset, so the next open reads the OS
 * again.
 */
let sessionDevice: Uint8Array | null = null;
/**
 * The half above was taken without a check: the device key the record names
 * was not there to check it with (`unlock`). A retry of the boot asks for the
 * passphrase again (`passphraseUnverified`), once the device key may be back.
 */
let unverified = false;

function deriveLockKey(passphrase: string, salt: Uint8Array): Uint8Array {
    return scrypt(new TextEncoder().encode(passphrase.normalize('NFKC')), salt, SCRYPT);
}

function concat(...parts: Uint8Array[]): Uint8Array {
    const out = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
    let at = 0;
    for (const p of parts) {
        out.set(p, at);
        at += p.length;
    }
    return out;
}

function verifierV2(device: Uint8Array, derived: Uint8Array): Uint8Array {
    return sha256(concat(VERIFIER_DOMAIN, device, derived));
}

function deviceCheck(device: Uint8Array): Uint8Array {
    return sha256(concat(DEVICE_DOMAIN, device));
}

function lockRecordV2(salt: Uint8Array, derived: Uint8Array, device: Uint8Array): LockRecord {
    return { v: 2, salt: Array.from(salt), verifier: Array.from(verifierV2(device, derived)), device: Array.from(deviceCheck(device)) };
}

/** The device key, or null where it cannot be had: a check that needs it is
 *  then a check that cannot be made, which is not a wrong answer. */
async function deviceKeyOrNull(): Promise<Uint8Array | null> {
    try {
        return await ensureDeviceKey();
    } catch {
        return null;
    }
}

/** Is `derived` the passphrase this record was written for? */
async function checkDerived(record: LockRecord, derived: Uint8Array): Promise<'right' | 'wrong' | 'unverifiable'> {
    if (record.v !== 2) {
        return bytesToHex(sha256(derived)) === bytesToHex(Uint8Array.from(record.verifier)) ? 'right' : 'wrong';
    }
    const device = await deviceKeyOrNull();
    if (!device || bytesToHex(deviceCheck(device)) !== bytesToHex(Uint8Array.from(record.device))) return 'unverifiable';
    return bytesToHex(verifierV2(device, derived)) === bytesToHex(Uint8Array.from(record.verifier)) ? 'right' : 'wrong';
}

/** Whether the passphrase in memory was taken without a check (`unverified`). */
export function passphraseUnverified(): boolean {
    return unverified;
}

/** Is a passphrase set on this device? */
export async function isLocked(): Promise<boolean> {
    return (await secretStore.getItem<LockRecord>(LOCK_KEY)) !== null;
}

/**
 * Enter the passphrase. `true` when it opens the vault; `false` leaves the
 * vault shut and nothing is written, so a wrong entry costs an attacker one
 * scrypt and tells them nothing else.
 *
 * **A version-1 record is replaced at the first right entry** by a version-2
 * one bound to the device key (`LockRecord`), and the oracle with it; where the
 * device key cannot be had, it stays until an unlock that can. A version-2
 * record whose device key is not here cannot be checked: the entry is taken
 * unchecked (`passphraseUnverified`) and the boot meets the custody failure it
 * would have met anyway, rather than a wrong-passphrase wait for a right one.
 */
export async function unlock(passphrase: string): Promise<boolean> {
    const record = await secretStore.getItem<LockRecord>(LOCK_KEY);
    if (!record) {
        lockState.set('none');
        return true;
    }
    const salt = Uint8Array.from(record.salt);
    const derived = deriveLockKey(passphrase, salt);
    const verdict = await checkDerived(record, derived);
    if (verdict === 'wrong') return false;
    unlocked = derived;
    unverified = verdict === 'unverifiable';
    lockState.set('unlocked');
    if (record.v !== 2) {
        const device = await deviceKeyOrNull();
        if (device) await secretStore.setItem(LOCK_KEY, lockRecordV2(salt, derived, device));
    }
    return true;
}

/**
 * **Is this the vault's passphrase?** The check `unlock` makes, and nothing
 * else: no key is kept and the lock state does not move. What a fresh proof
 * before an act that outlives the session asks (`lib/reauth.ts`), under the
 * same backoff as the unlock screen. `false` when no passphrase is set: there
 * is nothing to prove with.
 */
export async function verifyPassphrase(passphrase: string): Promise<boolean> {
    const record = await secretStore.getItem<LockRecord>(LOCK_KEY);
    if (!record) return false;
    return (await checkDerived(record, deriveLockKey(passphrase, Uint8Array.from(record.salt)))) === 'right';
}

/** Forget the passphrase-derived key, so the next read needs it again, and
 *  the session's device key with it. */
export function lock(): void {
    unlocked = null;
    unverified = false;
    sessionDevice = null;
    lockState.set('locked');
}

/**
 * Set, change or remove the passphrase.
 *
 * The vault is re-sealed under the new key in the same call, because the two
 * are one act: a lock record written without re-sealing would lock the member
 * out of secrets the old key still encrypts.
 */
export async function setPassphrase(ring: SecretRing, passphrase: string | null): Promise<void> {
    if (passphrase === null || passphrase === '') {
        await secretStore.removeItem(LOCK_KEY);
        unlocked = null;
        unverified = false;
        lockState.set('none');
    } else {
        const salt = randomBytes(16);
        const derived = deriveLockKey(passphrase, salt);
        // The device key first: a record it cannot bind is one never written.
        // The one the vault is sealed under this session, never a key the OS
        // is asked for again (`sessionDevice`).
        const device = await sessionDeviceKey();
        await secretStore.setItem(LOCK_KEY, lockRecordV2(salt, derived, device));
        unlocked = derived;
        unverified = false;
        lockState.set('unlocked');
    }
    await persistVault(ring);
}

/**
 * The key the vault is sealed with: the device key, mixed with the
 * passphrase-derived key when one is set.
 *
 * Mixed by hashing both rather than by using the passphrase key alone, so a
 * passphrase never replaces the OS-held secret: OPENING the vault takes the
 * device key and the passphrase both, and so does testing a guess against the
 * stored verifier (`LockRecord` version 2). Where the device key sits in this
 * app's own storage (the custody fallback) a copy of that storage holds both,
 * so the passphrase's strength is its length, and the copy beside the field
 * says so.
 */
async function vaultKey(device: Uint8Array): Promise<Uint8Array> {
    const record = await secretStore.getItem<LockRecord>(LOCK_KEY);
    if (!record) {
        lockState.set('none');
        return device;
    }
    if (!unlocked) {
        lockState.set('locked');
        throw new Error('vault-locked');
    }
    const mixed = new Uint8Array(device.length + unlocked.length);
    mixed.set(device);
    mixed.set(unlocked, device.length);
    return sha256(mixed);
}

/**
 * **The device key a write seals under**: the session's (`sessionDevice`),
 * or, where nothing was opened this session, the one `ensureDeviceKey`
 * reads, which then becomes the session's. An OS fault on that read, where a
 * vault sealed under the OS key exists, throws and writes nothing.
 */
async function sessionDeviceKey(): Promise<Uint8Array> {
    if (!sessionDevice) sessionDevice = await ensureDeviceKey();
    return sessionDevice;
}

async function localDeviceKey(): Promise<Uint8Array | null> {
    const existing = await secretStore.getItem<ArrayBuffer | Uint8Array>(DEVICE_KEY_KEY);
    if (!existing) return null;
    return existing instanceof Uint8Array ? existing : new Uint8Array(existing);
}

/**
 * True only for a Tauri build actually running on Android (desktop and iOS
 * Tauri builds keep using the `keychain_*` commands). Read by
 * `lib/background.ts` too, for the one control that has no meaning off
 * Android — the deep link into battery-optimisation settings.
 * No `@tauri-apps/plugin-os`
 * dependency exists in this project yet, so this reads `navigator.userAgent`
 * the same way any WebView-hosted app detects its host OS — a build-time
 * flag was the other option, but that would need wiring through the Vite
 * config for no behavioural difference, so the runtime check is the smaller
 * change.
 */
export function isTauriAndroid(): boolean {
    return isTauri() && typeof navigator !== 'undefined' && /android/i.test(navigator.userAgent ?? '');
}

/**
 * How long a platform-custody IPC call may take before the vault stops
 * waiting and falls back to browser storage.
 *
 * **A hang is not an error, and the `catch` below only ever caught errors.**
 * This is the whole boot of the app hanging on one unanswered call: the
 * Android client shipped a window, while the engine started, in which the
 * first `invoke` was never answered — its resolve/reject pair sat in
 * `window.__TAURI_INTERNALS__.callbacks` for the life of the page. The vault
 * never opened, so `booted` in App.svelte never became true and the client
 * showed its spinner forever, on a node that was committing blocks normally.
 * That window is closed on the Rust side now (`src-tauri/src/lib.rs`'s
 * `Ledger`); this bound is what stops any future one from being unbounded,
 * because the fallback documented above is only real if it can be REACHED.
 *
 * Generous on purpose: the same call, measured on a handset once the
 * backend was up, answers in about 150 ms. Anything near this bound is a
 * wedge, not a slow device.
 */
const CUSTODY_TIMEOUT_MS = 5_000;

/**
 * Reject if `p` has not settled within `ms`, naming what stopped answering.
 *
 * Exported because every IPC call in the client wants it, not only custody's:
 * a hang is not an error and no `catch` can see one, so a fallback is only
 * real if it can be reached (`lib/background.ts` is the other caller).
 */
export function withTimeout<T>(p: Promise<T>, ms: number, what: string): Promise<T> {
    return new Promise<T>((resolve, reject) => {
        const timer = setTimeout(
            () => reject(new Error(`${what} did not answer within ${ms} ms`)),
            ms,
        );
        p.then(
            (v) => { clearTimeout(timer); resolve(v); },
            (e) => { clearTimeout(timer); reject(e); },
        );
    });
}

/**
 * Return the persisted device key, creating one if none exists.
 *
 * Tauri desktop/iOS: OS keychain first. Tauri Android: the hardware-backed
 * Keystore instead (same call shape, different IPC command names — see the
 * doc comment at the top of this file). Either way, any pre-existing
 * IndexedDB key is migrated into the OS backend — wrapping the *existing*
 * key, never regenerating it, so already-sealed vaults stay decryptable —
 * and the IndexedDB copy is deleted only after the OS backend confirms the
 * key is stored. Any OS-backend failure (no Secret Service on a headless
 * Linux, locked keychain, unavailable/corrupted Keystore) falls back to the
 * IndexedDB path so the app stays usable, except where a vault sealed under
 * the OS key exists, which no fallback key could open: that throws
 * `custody-unavailable` and writes nothing. The active backend is reported
 * through `deviceKeyBackend`.
 *
 * "Any failure" includes a call that never comes back, which is why the two
 * IPC calls below are bounded — see `CUSTODY_TIMEOUT_MS`.
 */
export async function ensureDeviceKey(): Promise<Uint8Array> {
    if (isTauri()) {
        const android = isTauriAndroid();
        const getCmd = android ? 'keystore_get_device_key' : 'keychain_get_device_key';
        const setCmd = android ? 'keystore_set_device_key' : 'keychain_set_device_key';
        const backend: 'keychain' | 'keystore' = android ? 'keystore' : 'keychain';
        try {
            const stored = await withTimeout(invoke<string | null>(getCmd), CUSTODY_TIMEOUT_MS, getCmd);
            custodyUnavailable.set(false);
            if (stored) {
                const key = hexToBytes(stored);
                if (key.length === 32) {
                    deviceKeyBackend.set(backend);
                    return key;
                }
                // A key that opened to the wrong shape is a key this device
                // cannot use, which is the `unwrap-failed:` case below and
                // not "no key": read as absent, it would be overwritten by a
                // fresh one and the recovery phrase never shown. The Android
                // plugin says so itself; the desktop keyring has no wrapping
                // layer to, so it is said here.
                throw new Error(`unwrap-failed: the stored device key is ${key.length} bytes, not 32`);
            }
            const legacy = await localDeviceKey();
            const key = legacy ?? randomBytes(32);
            await withTimeout(invoke(setCmd, { value: bytesToHex(key) }), CUSTODY_TIMEOUT_MS, setCmd);
            if (legacy) await secretStore.removeItem(DEVICE_KEY_KEY);
            deviceKeyBackend.set(backend);
            return key;
        } catch (e) {
            // **A blob this device cannot open is not a downgrade, and it is
            // not ours to overwrite.** The Android plugin prefixes that case
            // `unwrap-failed:` (`DeviceKeyStore.UnwrapFailed`). Usually the
            // wrapped key survived a restore or a reset and the Keystore key
            // that wraps it did not — but every decrypt failure is reported
            // this way, a transient one included, so a fresh key written here
            // would destroy the only thing that could still open the secrets.
            // Falling back to browser storage would be no better: its key
            // cannot open this vault either. So nothing is written, the
            // member is routed (`custodyUnreadable`), and the one act that
            // replaces the blob is theirs (`resetUnreadableVault`).
            const unwrapFailed = String((e as Error)?.message ?? e).includes('unwrap-failed:');
            const abandoned = unwrapFailed && (await secretStore.getItem<boolean>(RESET_FALLBACK_KEY)) === true;
            if (unwrapFailed && !abandoned) {
                console.warn('[vault] this device holds a key it cannot open — the member decides: retry, or restore from the recovery phrase', e);
                custodyUnreadable.set(true);
                throw new Error('custody-unreadable');
            }
            // **No fallback over a vault the OS key sealed.** A vault with no
            // key in browser storage beside it was sealed under the OS key, and
            // a key minted here could neither open it nor be told apart from it
            // afterwards: the next write would seal under it and the next boot,
            // reading the OS key back, could open nothing. So the fault is
            // the call's, and nothing is written; a retry finds the OS again.
            if ((await vaultStore.getItem(VAULT_KEY)) && !(await localDeviceKey())) {
                console.warn(`[vault] OS ${backend} unavailable, and the vault is sealed under its key`, e);
                custodyUnavailable.set(true);
                throw new Error('custody-unavailable');
            }
            console.warn(`[vault] OS ${backend} unavailable; falling back to browser storage`, e);
            // Loud, not silent: on this path the device key sits beside the
            // ciphertext, so the vault is no longer protected against anybody
            // who can read the app's storage. Signing is blocked until the
            // member has seen this and said so.
            custodyDowngrade.set(backend);
        }
    }
    const existing = await localDeviceKey();
    if (existing) {
        deviceKeyBackend.set('local');
        return existing;
    }
    const key = randomBytes(32);
    await secretStore.setItem(DEVICE_KEY_KEY, key);
    deviceKeyBackend.set('local');
    return key;
}

interface StoredVault {
    v: 1;
    nonce: number[];
    ciphertext: number[];
}

function seal(ring: SecretRing, key: Uint8Array): StoredVault {
    const plaintext = new TextEncoder().encode(JSON.stringify(ring));
    const nonce = randomBytes(NONCE_LEN);
    const ciphertext = xchacha20poly1305(key, nonce, VAULT_AAD).encrypt(plaintext);
    return { v: 1, nonce: Array.from(nonce), ciphertext: Array.from(ciphertext) };
}

function open(stored: StoredVault, key: Uint8Array): SecretRing {
    const cipher = xchacha20poly1305(key, Uint8Array.from(stored.nonce), VAULT_AAD);
    const plaintext = cipher.decrypt(Uint8Array.from(stored.ciphertext));
    return JSON.parse(new TextDecoder().decode(plaintext));
}

/**
 * Load the secret ring, migrating any legacy plaintext localStorage ring into
 * the vault (and deleting the plaintext copy) on first run.
 */
export async function loadVault(): Promise<SecretRing> {
    // Opening reads the device key afresh; what opened the vault is what
    // every write of this session seals under (`sessionDevice`).
    const device = await ensureDeviceKey();
    const key = await vaultKey(device);

    let ring: SecretRing = {};
    const stored = await vaultStore.getItem<StoredVault>(VAULT_KEY);
    if (stored) {
        try {
            ring = open(stored, key);
        } catch (e) {
            // Wrong device key or corrupt ciphertext: surface loudly rather
            // than silently starting empty and overwriting the vault later.
            console.error('[vault] failed to open the identity vault', e);
            throw new Error('vault-unreadable');
        }
    }
    sessionDevice = device;

    // Legacy migration: plaintext secrets from the pre-vault build.
    const legacy = lsGet(LEGACY_SECRETS_KEY);
    if (legacy) {
        try {
            const parsed: SecretRing = JSON.parse(legacy);
            ring = { ...parsed, ...ring };
            await persistVault(ring);
        } catch {
            // Unparseable legacy blob: drop it below either way.
        }
        lsRemove(LEGACY_SECRETS_KEY);
    }

    const meta = await vaultStore.getItem<VaultMeta>(META_KEY);
    metaStore.set(meta ?? (stored || legacy ? { updated_at_ms: 0, identities: Object.keys(ring).length } : null));
    return ring;
}

/** Encrypt and persist the secret ring; updates the vault metadata. */
export async function persistVault(ring: SecretRing): Promise<void> {
    const key = await vaultKey(await sessionDeviceKey());
    await vaultStore.setItem(VAULT_KEY, seal(ring, key));
    const meta: VaultMeta = { updated_at_ms: Date.now(), identities: Object.keys(ring).length };
    await vaultStore.setItem(META_KEY, meta);
    metaStore.set(meta);
}

/**
 * **Start this device's vault over, as an explicit act of the member.**
 *
 * The one path that writes a fresh device key over a blob this device cannot
 * open (`custodyUnreadable`), and it discards the vault that blob protected:
 * that ciphertext is unreadable under any key this device will hold again, so
 * keeping it would leave every later open failing. The passphrase record goes
 * with it — it described the vault being discarded. Called only from a button
 * the member pressed after being told what it destroys; the recovery phrase is
 * what brings their identity back afterwards.
 *
 * The fresh key goes to the OS backend where it answers, and to browser
 * storage with a visible downgrade where it does not — the same fallback a
 * first start takes.
 */
export async function resetUnreadableVault(): Promise<void> {
    await vaultStore.removeItem(VAULT_KEY);
    await vaultStore.removeItem(META_KEY);
    await secretStore.removeItem(LOCK_KEY);
    unlocked = null;
    unverified = false;
    sessionDevice = null;
    lockState.set('none');
    metaStore.set(null);
    if (isTauri()) {
        const android = isTauriAndroid();
        const setCmd = android ? 'keystore_set_device_key' : 'keychain_set_device_key';
        const backend: 'keychain' | 'keystore' = android ? 'keystore' : 'keychain';
        try {
            await withTimeout(invoke(setCmd, { value: bytesToHex(randomBytes(32)) }), CUSTODY_TIMEOUT_MS, setCmd);
            await secretStore.removeItem(DEVICE_KEY_KEY);
            await secretStore.removeItem(RESET_FALLBACK_KEY);
            deviceKeyBackend.set(backend);
            custodyUnreadable.set(false);
            return;
        } catch (write) {
            console.warn('[vault] could not write a fresh device key; falling back to browser storage', write);
            custodyDowngrade.set(backend);
            await secretStore.setItem(RESET_FALLBACK_KEY, true);
        }
    }
    await secretStore.setItem(DEVICE_KEY_KEY, randomBytes(32));
    deviceKeyBackend.set('local');
    custodyUnreadable.set(false);
    custodyUnavailable.set(false);
}

/** Test hook: wipe both stores. */
export async function clearVaultForTests(): Promise<void> {
    await secretStore.clear();
    await vaultStore.clear();
    metaStore.set(null);
    unlocked = null;
    unverified = false;
    sessionDevice = null;
    lockState.set('none');
    custodyDowngrade.set(null);
    custodyDowngradeAcknowledged.set(false);
    custodyUnreadable.set(false);
    custodyUnavailable.set(false);
}
