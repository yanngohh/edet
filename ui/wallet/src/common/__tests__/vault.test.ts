import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import localforage from 'localforage';

const invokeMock = vi.fn();
vi.mock('@tauri-apps/api/core', () => ({
    invoke: (...args: unknown[]) => invokeMock(...args),
}));

import { scrypt } from '@noble/hashes/scrypt';
import { sha256 } from '@noble/hashes/sha256';

import {
    clearVaultForTests,
    custodyDowngrade,
    custodyUnreadable,
    deviceKeyBackend,
    ensureDeviceKey,
    loadVault,
    lock,
    lockState,
    passphraseUnverified,
    persistVault,
    resetUnreadableVault,
    setPassphrase,
    unlock,
    verifyPassphrase,
} from '../vault';
import { bytesToHex } from '../../lib/crypto';

// In jsdom localforage falls back to its localStorage driver, so the
// "IndexedDB" stores are inspectable through window.localStorage — which
// lets these tests assert that what hits disk is ciphertext.

const RING = { 3: Array(32).fill(7), 9: Array(32).fill(200) };

// These tests derive real keys (scrypt at the vault's own cost, several times a
// test), so how long one takes is the machine's and its load's. The bound is on
// a hang, and no test here passes or fails by how fast the derivation ran.
vi.setConfig({ testTimeout: 120_000 });

// Mirrors of vault.ts's own localforage instances (same name/storeName),
// used only to plant a known pre-migration device key directly — vault.ts
// does not export `secretStore`.
const secretMirror = localforage.createInstance({ name: 'edet', storeName: 'secret', description: 'test mirror' });

function currentBackend(): string | null {
    let value: string | null = null;
    deviceKeyBackend.subscribe((v) => (value = v))();
    return value;
}

function currentLock(): string {
    let value = '';
    lockState.subscribe((v) => (value = v))();
    return value;
}

function currentUnreadable(): boolean {
    let value = false;
    custodyUnreadable.subscribe((v) => (value = v))();
    return value;
}

function currentDowngrade(): string | null {
    let value: string | null = null;
    custodyDowngrade.subscribe((v) => (value = v))();
    return value;
}

function setTauriAndroid() {
    (window as any).__TAURI_INTERNALS__ = {};
    Object.defineProperty(window.navigator, 'userAgent', {
        value: 'Mozilla/5.0 (Linux; Android 13; Pixel 7) AppleWebKit/537.36 (KHTML, like Gecko) Version/4.0 Chrome/116.0 Mobile Safari/537.36; wv',
        configurable: true,
    });
}

function clearTauriFlags() {
    delete (window as any).__TAURI_INTERNALS__;
    delete (window as any).__TAURI__;
}

function allStoredValues(): string {
    let out = '';
    for (let i = 0; i < window.localStorage.length; i++) {
        const k = window.localStorage.key(i)!;
        out += k + '=' + (window.localStorage.getItem(k) ?? '') + '\n';
    }
    return out;
}

beforeEach(async () => {
    window.localStorage.clear();
    await clearVaultForTests();
    invokeMock.mockReset();
});

afterEach(() => {
    clearTauriFlags();
});

describe('identity vault', () => {
    it('round-trips the secret ring through encryption', async () => {
        await persistVault(RING);
        const back = await loadVault();
        expect(back).toEqual(RING);
    });

    it('persists only ciphertext — no plaintext secret runs on disk', async () => {
        await persistVault(RING);
        const disk = allStoredValues();
        // A 32-byte constant secret serializes as a long "7,7,7,…" run; it must
        // not appear outside the AEAD.
        expect(disk).not.toContain(JSON.stringify(RING[3]));
        expect(disk).not.toContain('200,200,200');
        // The device key store and vault store are distinct entries.
        expect(disk).toContain('edet.deviceKey');
        expect(disk).toContain('edet.vault');
    });

    it('migrates a legacy plaintext ring and deletes it', async () => {
        window.localStorage.setItem('edet-seeds', JSON.stringify(RING));
        const ring = await loadVault();
        expect(ring).toEqual(RING);
        expect(window.localStorage.getItem('edet-seeds')).toBeNull();
        // And the migrated ring is now retrievable from the vault alone.
        const again = await loadVault();
        expect(again).toEqual(RING);
    });

    it('starts empty on a fresh device', async () => {
        expect(await loadVault()).toEqual({});
    });
});

// Android Keystore custody — see the paper
// Part 1, "Acceptance criteria". #1, #5, #6, #7 need a real device/emulator
// (Keystore hardware, an app restart, an APK build) and are not exercised
// here; #2, #3, #4 are the parts of the migration logic that live entirely
// in vault.ts and are covered below.
describe('Android Keystore custody', () => {
    it('acceptance #2: migrates an existing IndexedDB device key into the Keystore losslessly', async () => {
        // Plant a pre-upgrade install: a known (not random) device key already
        // in IndexedDB, and a vault already sealed under it — exactly the
        // state a real Android user upgrading into this plugin would have.
        const knownKey = new Uint8Array(32).fill(42);
        await secretMirror.setItem('edet.deviceKey', knownKey);
        await persistVault(RING); // ensureDeviceKey() picks up knownKey (no Tauri flags yet -> 'local' backend)
        expect(currentBackend()).toBe('local');

        // Now the app upgrades: Keystore plugin is present but has no key yet.
        setTauriAndroid();
        invokeMock.mockImplementation(async (cmd: string, args?: { value?: string }) => {
            if (cmd === 'keystore_get_device_key') return null;
            if (cmd === 'keystore_set_device_key') {
                expect(args?.value).toBe(bytesToHex(knownKey)); // wraps the EXISTING key, not a fresh one
                return undefined;
            }
            throw new Error(`unexpected invoke: ${cmd}`);
        });

        const ring = await loadVault();
        expect(ring).toEqual(RING); // same ring, decrypted with the same migrated key
        expect(currentBackend()).toBe('keystore');
        expect(invokeMock).toHaveBeenCalledWith('keystore_get_device_key');
        expect(invokeMock).toHaveBeenCalledWith('keystore_set_device_key', { value: bytesToHex(knownKey) });

        // Lossless migration deletes the IndexedDB copy only after the
        // Keystore set succeeded.
        expect(await secretMirror.getItem('edet.deviceKey')).toBeNull();

        // And the vault keeps opening the same way on a second load, reading
        // the now-migrated key back from the (mocked) Keystore.
        invokeMock.mockImplementation(async (cmd: string) => {
            if (cmd === 'keystore_get_device_key') return bytesToHex(knownKey);
            throw new Error(`unexpected invoke: ${cmd}`);
        });
        expect(await loadVault()).toEqual(RING);
    });

    it('acceptance #3: falls back to the local backend if the plugin throws, without surfacing an error', async () => {
        setTauriAndroid();
        invokeMock.mockImplementation(async () => {
            throw new Error('Android Keystore is only available on Android');
        });

        await expect(loadVault()).resolves.toEqual({});
        expect(currentBackend()).toBe('local');

        // The app stays usable: a fresh key was generated and the vault can
        // still be written and read back through the fallback path.
        await persistVault(RING);
        expect(await loadVault()).toEqual(RING);
        expect(currentBackend()).toBe('local');
    });

    it('falls back to the local backend when the custody call never answers at all', async () => {
        // The failure this pins is NOT a rejection — acceptance #3 above
        // already covers that, and a `catch` handles it. This is a call that
        // never settles, which a `catch` cannot see. It is what the Android
        // client actually did: the first `invoke` of the boot went unanswered
        // for the life of the page (its resolve/reject pair still sitting in
        // `window.__TAURI_INTERNALS__.callbacks` after 594 s on a handset),
        // so `loadVault` never returned and App.svelte's `booted` never became
        // true — the spinner ran forever while the node committed blocks fine.
        //
        // Delete the `withTimeout` wrapper in vault.ts and this test hangs
        // until vitest kills it, which is precisely the bug.
        vi.useFakeTimers();
        try {
            setTauriAndroid();
            invokeMock.mockImplementation(() => new Promise(() => {})); // never settles

            const opened = loadVault();
            await vi.advanceTimersByTimeAsync(6_000);
            await expect(opened).resolves.toEqual({});
            expect(currentBackend()).toBe('local');
        } finally {
            vi.useRealTimers();
        }
    });

    it('acceptance #4: never accepts or forwards a malformed (non-64-hex) value from/to the Keystore', async () => {
        setTauriAndroid();
        // A corrupted/short value coming back from `keystore_get_device_key`
        // must not be handed to the caller as-is (mirrors the length guard
        // the desktop `keychain_get_device_key` path already relies on) —
        // and it is a key this device cannot open, so it routes to the
        // member (`custodyUnreadable`) rather than being read as "no key",
        // and nothing is written over it.
        invokeMock.mockImplementation(async (cmd: string) => {
            if (cmd === 'keystore_get_device_key') return 'ab'.repeat(16); // valid hex, wrong length (16 bytes)
            throw new Error(`unexpected invoke: ${cmd}`);
        });

        await expect(ensureDeviceKey()).rejects.toThrow('custody-unreadable');
        expect(currentUnreadable()).toBe(true);
        expect(invokeMock).not.toHaveBeenCalledWith('keystore_set_device_key', expect.anything());
    });
});

/**
 * **A vault write never seals under a key the next boot cannot find**
 * (AND-2). Every write asked the OS for the device key again; a Keystore that
 * answered a plain error (not `unwrap-failed:`) or nothing within the bound
 * sent the write to a key minted fresh in browser storage, the vault was
 * sealed under it, and the next boot, reading the old key back from the
 * Keystore, could not open it ("start this device over"). A write now seals
 * under the key the vault was opened with this session, and where nothing was
 * opened an OS fault over a vault the OS key sealed throws and writes nothing.
 *
 * Mutations that bite: seal `persistVault` under a key `ensureDeviceKey` reads
 * again, or let it fall back over a sealed vault; the second boot is
 * `vault-unreadable`, or the ring written in the fault is not the one read.
 */
describe('a vault write while the OS key store fails', () => {
    const K = bytesToHex(new Uint8Array(32).fill(5));
    const RING2 = { ...RING, 4: Array(32).fill(9) };
    let fault: 'none' | 'error' | 'hang' = 'none';
    beforeEach(() => {
        fault = 'none';
        setTauriAndroid();
        invokeMock.mockImplementation((cmd: string) => {
            if (cmd !== 'keystore_get_device_key') return Promise.reject(new Error(`unexpected invoke: ${cmd}`));
            if (fault === 'error') return Promise.reject(new Error('Keystore operation failed'));
            if (fault === 'hang') return new Promise(() => {});
            return Promise.resolve(K);
        });
    });

    for (const kind of ['error', 'hang'] as const) {
        it(`seals under the key the vault was opened with (${kind})`, async () => {
            await persistVault(RING);
            expect(await loadVault()).toEqual(RING);
            fault = kind;
            await persistVault(RING2);
            expect(await secretMirror.getItem('edet.deviceKey'), 'no key minted beside it').toBeNull();
            expect(currentDowngrade()).toBeNull();
            fault = 'none';
            lock(); // the next boot: nothing of this session is kept
            expect(await loadVault()).toEqual(RING2);
        });
    }

    it('throws and writes nothing where nothing was opened this session', async () => {
        await persistVault(RING);
        lock();
        const before = allStoredValues();
        fault = 'error';
        await expect(persistVault(RING2)).rejects.toThrow('custody-unavailable');
        expect(allStoredValues()).toBe(before);
        await expect(loadVault()).rejects.toThrow('custody-unavailable');
        fault = 'none';
        expect(await loadVault()).toEqual(RING);
    });
});

// -------------------------------------------------- the passphrase gate --

/**
 * **A passphrase is the second factor beside the device.**
 *
 * The device key alone is available to whoever holds the phone unlocked — that
 * is what an OS keychain gives a running app. So a member may add a passphrase,
 * and then the secrets cannot be read by anybody, this app included, until it is
 * entered.
 */
describe('the vault passphrase', () => {
    it('seals the vault so it will not open without it', async () => {
        await persistVault(RING);
        await setPassphrase(RING, 'correct horse');
        expect(currentLock()).toBe('unlocked');

        // A new session: the derived key is in memory only, so it is gone.
        lock();
        expect(currentLock()).toBe('locked');
        await expect(loadVault()).rejects.toThrow('vault-locked');

        expect(await unlock('wrong horse')).toBe(false);
        await expect(loadVault()).rejects.toThrow('vault-locked');

        expect(await unlock('correct horse')).toBe(true);
        expect(await loadVault()).toEqual(RING);
    });

    /** Removing it puts the vault back where it was, still readable. */
    it('can be removed, and the secrets survive it', async () => {
        await persistVault(RING);
        await setPassphrase(RING, 'a passphrase');
        await setPassphrase(RING, null);
        expect(currentLock()).toBe('none');
        lock();
        expect(await loadVault()).toEqual(RING);
    });

    /**
     * It is a SECOND factor, never a replacement: the sealed vault is bound to
     * the device key as well, so a passphrase alone opens nothing.
     */
    it('does not replace the device key', async () => {
        await persistVault(RING);
        await setPassphrase(RING, 'a passphrase');
        const sealed = window.localStorage.getItem('edet/vault/edet.vault');
        expect(sealed).toBeTruthy();

        // A different device, same passphrase: the device key is regenerated,
        // so the ciphertext does not open.
        await secretMirror.removeItem('edet.deviceKey');
        expect(await unlock('a passphrase')).toBe(true);
        await expect(loadVault()).rejects.toThrow('vault-unreadable');
    });
});

/**
 * **The passphrase verifier is no offline oracle.** A version-1 lock record
 * stored `sha256(scrypt(passphrase))` beside the ciphertext, so a copy of this
 * app's storage tested guesses at scrypt's pace without the device key. A
 * version-2 record binds the verifier to the device key, as opening the vault
 * is bound; a version-1 record is replaced at the first right unlock.
 *
 * Mutations that bite: write `{ v: 1, verifier: sha256(derived) }` again in
 * `setPassphrase` (the stored verifier is the oracle value); skip the
 * rewrite in `unlock` (the version-1 record survives a right entry); read a
 * missing device key as a wrong passphrase in `checkDerived` (a right entry
 * on a device whose key store hiccupped costs the member a wait).
 */
describe('the passphrase verifier', () => {
    const PASS = 'correct horse battery';
    const oracle = (pass: string, salt: number[]) =>
        bytesToHex(sha256(scrypt(new TextEncoder().encode(pass.normalize('NFKC')), Uint8Array.from(salt), { N: 1 << 15, r: 8, p: 1, dkLen: 32 })));

    it('is bound to the device key, so the stored record is no oracle for a copy of the storage', async () => {
        await persistVault(RING);
        await setPassphrase(RING, PASS);
        const record = (await secretMirror.getItem('edet.vault.lock')) as { v: number; salt: number[]; verifier: number[] };
        expect(record.v).toBe(2);
        // What a copy of this store can compute from a guess, without the
        // device key, is not what the record holds — for the right one either.
        expect(bytesToHex(Uint8Array.from(record.verifier))).not.toBe(oracle(PASS, record.salt));
        lock();
        expect(await unlock('wrong horse')).toBe(false);
        expect(await unlock(PASS)).toBe(true);
        expect(await loadVault()).toEqual(RING);
    });

    it('replaces a version-1 record at the first right unlock, and still opens the vault', async () => {
        await persistVault(RING);
        await setPassphrase(RING, PASS);
        const v2 = (await secretMirror.getItem('edet.vault.lock')) as { salt: number[] };
        // The record an earlier build wrote: the same salt, the oracle verifier.
        const v1 = { v: 1, salt: v2.salt, verifier: Array.from(sha256(scrypt(new TextEncoder().encode(PASS), Uint8Array.from(v2.salt), { N: 1 << 15, r: 8, p: 1, dkLen: 32 }))) };
        await secretMirror.setItem('edet.vault.lock', v1);
        lock();
        expect(await unlock('wrong horse')).toBe(false);
        expect(((await secretMirror.getItem('edet.vault.lock')) as { v: number }).v).toBe(1);
        expect(await unlock(PASS)).toBe(true);
        const after = (await secretMirror.getItem('edet.vault.lock')) as { v: number; salt: number[]; verifier: number[] };
        expect(after.v).toBe(2);
        expect(bytesToHex(Uint8Array.from(after.verifier))).not.toBe(oracle(PASS, after.salt));
        expect(await loadVault()).toEqual(RING);
        // And the migrated record checks a passphrase both ways.
        lock();
        expect(await verifyPassphrase('wrong horse')).toBe(false);
        expect(await verifyPassphrase(PASS)).toBe(true);
        expect(await unlock(PASS)).toBe(true);
        expect(await loadVault()).toEqual(RING);
    });

    it('cannot be checked without the device key it was written with, which is not a wrong passphrase', async () => {
        await persistVault(RING);
        await setPassphrase(RING, PASS);
        lock();
        // Another device key (the one the record names is gone): nothing here
        // can tell a right passphrase from a wrong one.
        await secretMirror.removeItem('edet.deviceKey');
        expect(await verifyPassphrase(PASS)).toBe(false);
        expect(await unlock('wrong horse')).toBe(true);
        expect(passphraseUnverified()).toBe(true);
        await expect(loadVault()).rejects.toThrow('vault-unreadable');
        lock();
        expect(passphraseUnverified()).toBe(false);
    });
});

/**
 * **A custody downgrade the member has not been told about is the one this app
 * must not sign through.** The fallback to browser storage is right — refusing
 * to start would strand a member from their own identity — and it leaves the
 * device key beside the ciphertext, so it must be visible rather than quiet.
 */
describe('a custody downgrade', () => {
    it('is reported when the OS key store cannot be reached', async () => {
        setTauriAndroid();
        invokeMock.mockRejectedValue(new Error('Android Keystore is only available on Android'));
        await ensureDeviceKey();
        expect(currentBackend()).toBe('local');
        expect(currentDowngrade()).toBe('keystore');
    });

    it('is absent on a healthy device', async () => {
        await ensureDeviceKey();
        expect(currentDowngrade()).toBeNull();
    });

    /**
     * **A device that holds a key it cannot open is NOT a downgrade — and the
     * blob is not the app's to overwrite.**
     *
     * Usually the phone was restored or reset: the wrapped device key came
     * across and the Keystore key that wraps it did not. But the plugin
     * reports every failure to unwrap the same way, a transient one included,
     * so a fresh key written here would destroy the one thing that could still
     * open the secrets. Falling back to browser storage would be no answer
     * either. Nothing is written, `custodyUnreadable` routes the member, and
     * the call fails so the vault is not opened under some other key.
     */
    it('is not what an unopenable blob reports, and nothing is written over it', async () => {
        setTauriAndroid();
        invokeMock.mockImplementation(async (cmd: string) => {
            if (cmd === 'keystore_get_device_key') {
                throw new Error('unwrap-failed: the wrapped device key could not be opened');
            }
            if (cmd === 'keystore_set_device_key') return undefined;
            throw new Error(`unexpected invoke: ${cmd}`);
        });

        await expect(ensureDeviceKey()).rejects.toThrow('custody-unreadable');
        expect(currentUnreadable()).toBe(true);
        expect(currentDowngrade()).toBeNull();
        expect(invokeMock).not.toHaveBeenCalledWith('keystore_set_device_key', expect.anything());
        // And no browser-storage key was minted beside the vault either.
        expect(await secretMirror.getItem('edet.deviceKey')).toBeNull();
    });

    /** A sealed vault behind an unopenable blob stays exactly as it was. */
    it('leaves the sealed vault untouched and refuses to open it', async () => {
        await persistVault(RING);
        const before = allStoredValues();
        setTauriAndroid();
        invokeMock.mockRejectedValue(new Error('unwrap-failed: nothing here opens'));
        await expect(loadVault()).rejects.toThrow('custody-unreadable');
        expect(allStoredValues()).toBe(before);
    });

    /**
     * **Starting over is the member's act**, and it is the only path that
     * replaces the blob: a fresh device key, the unreadable vault and its
     * passphrase record discarded, and a vault that opens (empty) afterwards.
     */
    it('is replaced only by an explicit reset', async () => {
        await persistVault(RING);
        setTauriAndroid();
        let stored: string | null = null;
        invokeMock.mockImplementation(async (cmd: string, args?: { value?: string }) => {
            if (cmd === 'keystore_get_device_key') {
                if (stored === null) throw new Error('unwrap-failed: the wrapped device key could not be opened');
                return stored;
            }
            if (cmd === 'keystore_set_device_key') {
                expect(args?.value).toMatch(/^[0-9a-f]{64}$/);
                stored = args!.value!;
                return undefined;
            }
            throw new Error(`unexpected invoke: ${cmd}`);
        });
        await expect(loadVault()).rejects.toThrow('custody-unreadable');
        expect(stored).toBeNull();

        await resetUnreadableVault();
        expect(stored).toMatch(/^[0-9a-f]{64}$/);
        expect(currentUnreadable()).toBe(false);
        expect(currentBackend()).toBe('keystore');
        await expect(loadVault()).resolves.toEqual({});
    });

    /** And if the fresh key cannot be written either, THAT is a downgrade —
     *  the member still needs a working vault to restore into, and the blob
     *  they chose to abandon is not routed to the same choice again. */
    it('is a downgrade after a reset whose fresh key could not be written', async () => {
        setTauriAndroid();
        invokeMock.mockRejectedValue(new Error('unwrap-failed: nothing here opens'));
        await expect(ensureDeviceKey()).rejects.toThrow('custody-unreadable');
        await resetUnreadableVault();
        expect(currentDowngrade()).toBe('keystore');
        expect(currentBackend()).toBe('local');
        const key = await ensureDeviceKey();
        expect(key.length).toBe(32);
        expect(currentBackend()).toBe('local');
        await expect(loadVault()).resolves.toEqual({});
    });
});
