/**
 * **An act that outlives the session asks for a fresh proof, and spends it.**
 *
 * The hole: with the vault open, two minutes with the unlocked phone exported
 * every secret on it under a passphrase of the holder's choosing, or removed
 * the vault passphrase so the vault opened on the device key alone from then
 * on — neither asked for anything. An armed acceptance rule keeps the vault
 * open indefinitely (`relock.ts`), so "open" is the stallholder's normal state.
 *
 * Mutations that bite: drop `requireProof` from `guarded.ts::exportBackupText`
 * (an export without proof returns ciphertext), from `changeVaultPassphrase`
 * (the passphrase is removed without one), from `actors.ts::forgetSecret`, or
 * from `applyBackup`'s replace branch; make `consumeProof` keep the proof
 * (the second export succeeds); let `proveByConfirming` mint where a
 * passphrase is set (a tap stands in for the passphrase).
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { get } from 'svelte/store';

const invokeMock = vi.fn();
vi.mock('@tauri-apps/api/core', () => ({
    invoke: (...args: unknown[]) => invokeMock(...args),
}));

import { clearVaultForTests, isLocked, persistVault, setPassphrase } from '../../common/vault';
import { decodeBackup, type BackupPayload } from '../../common/backup';
import { applyBackup, changeVaultPassphrase, exitPlan, exportBackupText, importPlan, savePolicy, savePricing, signRecoveryAssent } from '../guarded';
import { acceptancePolicy, DEFAULT_POLICY, setPolicy } from '../policy';
import { resetPricing, subjectivePricing } from '../pricing';
import { parseAssentCode, type RecoveryRequest } from '../recovery';
import {
    PROOF_WINDOW_MS,
    ProofRequired,
    consumeProof,
    proofKind,
    proveByConfirming,
    proveWithDevice,
    proveWithPassphrase,
    resetProofForTests,
} from '../reauth';
import { chooseActor, forgetSecret, keyring, rememberSecret } from '../actors';
import { readFailures } from '../unlockBackoff';

const RING = { '3': Array(32).fill(7), '9': Array(32).fill(200) };
const PAYLOAD: BackupPayload = { schema_version: 2, seeds: RING as never, nicknames: {}, actor: 3 };
const LABELS = { title: 'Confirm it is you', subtitle: 'This writes every secret key on this device into a backup file.' };

function setTauriAndroid(): void {
    (window as any).__TAURI_INTERNALS__ = {};
    Object.defineProperty(window.navigator, 'userAgent', {
        value: 'Mozilla/5.0 (Linux; Android 14; Pixel 7) AppleWebKit/537.36 (KHTML, like Gecko) Version/4.0 Chrome/120.0 Mobile Safari/537.36; wv',
        configurable: true,
    });
}

beforeEach(async () => {
    window.localStorage.clear();
    await clearVaultForTests();
    resetProofForTests();
    invokeMock.mockReset();
});

afterEach(() => {
    delete (window as any).__TAURI_INTERNALS__;
    vi.useRealTimers();
});

describe('exporting every secret on the device', () => {
    it('is refused without a fresh proof', () => {
        expect(() => exportBackupText(PAYLOAD, 'a backup passphrase')).toThrow(ProofRequired);
    });

    it('runs once on a proof, and the proof is spent by it', async () => {
        expect(await proveByConfirming('export')).toBe(true);
        const text = exportBackupText(PAYLOAD, 'a backup passphrase');
        expect(decodeBackup(text, 'a backup passphrase').seeds).toEqual(RING);
        // The same proof does not export twice.
        expect(() => exportBackupText(PAYLOAD, 'a backup passphrase')).toThrow(ProofRequired);
    });

    it('is not served by a proof minted for another act, which it spends all the same', async () => {
        expect(await proveByConfirming('network')).toBe(true);
        expect(() => exportBackupText(PAYLOAD, 'a backup passphrase')).toThrow(ProofRequired);
        expect(consumeProof('network')).toBe(false);
    });

    it('is not served by a proof older than its window', async () => {
        const at = Date.now();
        expect(await proveByConfirming('export', () => at)).toBe(true);
        expect(consumeProof('export', at + PROOF_WINDOW_MS + 1)).toBe(false);
    });
});

describe('the vault passphrase', () => {
    it('is not removed without a fresh proof', async () => {
        await persistVault(RING);
        await setPassphrase(RING, 'correct horse battery');
        await expect(changeVaultPassphrase(RING, null)).rejects.toBeInstanceOf(ProofRequired);
        expect(await isLocked()).toBe(true);
    });

    it('is removed on the passphrase itself, re-entered', async () => {
        await persistVault(RING);
        await setPassphrase(RING, 'correct horse battery');
        expect(await proofKind()).toBe('passphrase');
        expect((await proveWithPassphrase('passphrase', 'correct horse battery')).ok).toBe(true);
        await changeVaultPassphrase(RING, null);
        expect(await isLocked()).toBe(false);
    });

    it('is not stood in for by a confirmation, and a wrong one counts toward the unlock backoff', async () => {
        await persistVault(RING);
        await setPassphrase(RING, 'correct horse battery');
        expect(await proveByConfirming('passphrase')).toBe(false);
        const wrong = await proveWithPassphrase('passphrase', 'wrong horse');
        expect(wrong.ok).toBe(false);
        expect(readFailures().count).toBe(1);
        // Inside the wait nothing is checked, the right passphrase included.
        const inside = await proveWithPassphrase('passphrase', 'correct horse battery');
        expect(inside).toEqual(expect.objectContaining({ ok: false, tried: false }));
        await expect(changeVaultPassphrase(RING, null)).rejects.toBeInstanceOf(ProofRequired);
    });
});

/**
 * **Leaving the community is terminal**: a key that has exited cannot rejoin
 * as itself, and what its debtors pay on its IOUs goes to the reserve. So the
 * plan the screen submits is built only on a fresh proof, and spends it.
 *
 * Mutation that bites: drop `requireProof` from `guarded.ts::exitPlan`; the
 * plan is built without one.
 */
describe('leaving the community', () => {
    it('is refused without a fresh proof', () => {
        expect(() => exitPlan(3)).toThrow(ProofRequired);
    });

    it('is built once on a proof for it, and the proof is spent', async () => {
        expect(await proveByConfirming('exit')).toBe(true);
        expect(exitPlan(3).tx).toEqual({ Exit: { member: 3 } });
        expect(() => exitPlan(3)).toThrow(ProofRequired);
    });

    it('is not served by a proof minted for another act', async () => {
        expect(await proveByConfirming('export')).toBe(true);
        expect(() => exitPlan(3)).toThrow(ProofRequired);
    });
});

/**
 * Mutation that bites: drop `requireProof` from
 * `guarded.ts::signRecoveryAssent`; an assent code is handed out with nobody
 * asked.
 */
describe('signing a recovery request', () => {
    const REQ: RecoveryRequest = { from: 'edet-a', height: 7, appHash: 'ab'.repeat(32), to: 'edet-b', fingerprint: 'cd'.repeat(32), set: [], day: 100 };
    const SECRET = new Uint8Array(32).fill(5);

    it('is refused without a fresh proof', () => {
        expect(() => signRecoveryAssent(REQ, 3, SECRET)).toThrow(ProofRequired);
    });

    it('signs once on a proof for it, and the proof is spent', async () => {
        await proveByConfirming('recovery');
        expect(parseAssentCode(signRecoveryAssent(REQ, 3, SECRET))?.member).toBe(3);
        expect(() => signRecoveryAssent(REQ, 3, SECRET)).toThrow(ProofRequired);
    });

    it('is not served by a proof minted for another act', async () => {
        await proveByConfirming('exit');
        expect(() => signRecoveryAssent(REQ, 3, SECRET)).toThrow(ProofRequired);
    });
});

/**
 * **The acceptance rule signs for the member while the vault is open**, so
 * writing it is an act a held phone could use: switching the rule on, lifting
 * its cap or naming a customer trusted up to any amount makes the device sign
 * credit nobody asked the member about. The edit is built only on a fresh
 * proof for it, and spends it.
 *
 * Mutations that bite: drop `requireProof` from `guarded.ts::savePolicy` (a
 * rule is written with nobody asked); let an unchanged rule through the
 * compare only when it differs (the `same` early return taken for a changed
 * rule); keep the proof in `consumeProof`.
 */
describe('editing the acceptance rule', () => {
    const WIDER = { ...DEFAULT_POLICY, auto: true, maxAmount: 5_000, trusted: [{ member: 4, maxAmount: 900 }] };

    beforeEach(() => {
        // The rule is the acting identity's.
        rememberSecret(1, new Uint8Array(32).fill(1));
        chooseActor(1);
        setPolicy(DEFAULT_POLICY);
    });

    it('is refused without a fresh proof, and the stored rule stays as it was', () => {
        expect(() => savePolicy(WIDER)).toThrow(ProofRequired);
        expect(get(acceptancePolicy)).toEqual(DEFAULT_POLICY);
    });

    it('is written once on a proof for it, and the proof is spent', async () => {
        expect(await proveByConfirming('policy')).toBe(true);
        expect(savePolicy(WIDER).maxAmount).toBe(5_000);
        expect(get(acceptancePolicy).auto).toBe(true);
        expect(() => savePolicy({ ...WIDER, maxAmount: 9_000 })).toThrow(ProofRequired);
        expect(get(acceptancePolicy).maxAmount).toBe(5_000);
    });

    it('is not served by a proof minted for another act', async () => {
        expect(await proveByConfirming('export')).toBe(true);
        expect(() => savePolicy(WIDER)).toThrow(ProofRequired);
        expect(get(acceptancePolicy)).toEqual(DEFAULT_POLICY);
    });

    it('asks nothing for a rule that stays what it was, and keeps a proof it was not spent on', async () => {
        expect(await proveByConfirming('policy')).toBe(true);
        expect(savePolicy({ ...DEFAULT_POLICY })).toEqual(DEFAULT_POLICY);
        expect(consumeProof('policy')).toBe(true);
    });

    it('asks for the way down as well as the way up', async () => {
        setPolicy(WIDER);
        expect(() => savePolicy(DEFAULT_POLICY)).toThrow(ProofRequired);
        expect(get(acceptancePolicy).auto).toBe(true);
    });
});

/**
 * **The member's own price moves the same signer**: a lower K or a negative
 * offset on a counterparty lowers a score, so it is written on the rule's
 * proof (`savePolicy`'s second argument, or `savePricing` alone).
 *
 * Mutations that bite: drop the `price` term from `savePolicy`'s gate (a K-only
 * Save is written with nobody asked); drop `requireProof` from `savePricing`.
 */
describe('editing the member\'s own price', () => {
    const LOWER_K = { personalK: 0.5, adjustments: {} };
    const SAFER = { personalK: null, adjustments: { 4: -0.3 } };

    beforeEach(() => {
        // The rule and the price are the acting identity's.
        rememberSecret(1, new Uint8Array(32).fill(1));
        chooseActor(1);
        setPolicy(DEFAULT_POLICY);
        resetPricing();
    });

    it('a K moved with the rule unchanged is refused without a proof, and not stored', () => {
        expect(() => savePolicy(DEFAULT_POLICY, LOWER_K)).toThrow(ProofRequired);
        expect(get(subjectivePricing).personalK).toBeNull();
    });

    it('is written on one proof together with the rule, and the proof is spent once', async () => {
        expect(await proveByConfirming('policy')).toBe(true);
        savePolicy({ ...DEFAULT_POLICY, auto: true }, LOWER_K);
        expect(get(subjectivePricing).personalK).toBe(0.5);
        expect(get(acceptancePolicy).auto).toBe(true);
        expect(consumeProof('policy')).toBe(false);
    });

    it('a negative offset is refused without a proof, and written on one', async () => {
        expect(() => savePricing(SAFER)).toThrow(ProofRequired);
        expect(get(subjectivePricing).adjustments).toEqual({});
        expect(await proveByConfirming('policy')).toBe(true);
        expect(savePricing(SAFER).adjustments).toEqual({ 4: -0.3 });
        expect(() => savePricing({ ...SAFER, adjustments: { 4: -0.5 } })).toThrow(ProofRequired);
    });

    it('a price that stays what it was asks nothing and keeps an unspent proof', async () => {
        expect(await proveByConfirming('policy')).toBe(true);
        savePolicy(DEFAULT_POLICY, { personalK: null, adjustments: {} });
        expect(savePricing({ personalK: null, adjustments: {} }).personalK).toBeNull();
        expect(consumeProof('policy')).toBe(true);
    });
});

describe('forgetting an identity', () => {
    it('is refused without a fresh proof', () => {
        keyring.set({ ...RING });
        expect(() => forgetSecret(3)).toThrow(ProofRequired);
        expect(get(keyring)['3']).toEqual(RING['3']);
    });
});

describe('restoring a backup over a key this device holds', () => {
    const OTHER = { '3': Array(32).fill(1), '5': Array(32).fill(5) };
    const BACKUP: BackupPayload = { schema_version: 2, seeds: OTHER as never, nicknames: {}, actor: null };

    it('sees which slots it would add and which it would replace', () => {
        expect(importPlan(RING, OTHER)).toEqual({ add: ['5'], replace: ['3'], same: [] });
        expect(importPlan(RING, RING)).toEqual({ add: [], replace: [], same: ['3', '9'] });
    });

    it('adds what this device lacks and keeps what it holds, asking nothing', () => {
        keyring.set({ ...RING });
        expect(applyBackup(RING, BACKUP, false)).toBe(1);
        expect(get(keyring)['3']).toEqual(RING['3']);
        expect(get(keyring)['5']).toEqual(OTHER['5']);
    });

    it('replaces a held key only on a fresh proof', async () => {
        keyring.set({ ...RING });
        expect(() => applyBackup(RING, BACKUP, true)).toThrow(ProofRequired);
        expect(get(keyring)['3']).toEqual(RING['3']);
        expect(await proveByConfirming('import')).toBe(true);
        expect(applyBackup(RING, BACKUP, true)).toBe(2);
        expect(get(keyring)['3']).toEqual(OTHER['3']);
    });
});

describe('on Android, the screen lock', () => {
    it('is what a vault with no passphrase asks, and a confirmation is no way around it', async () => {
        setTauriAndroid();
        expect(await proofKind()).toBe('device');
        expect(await proveByConfirming('export')).toBe(false);
        invokeMock.mockResolvedValueOnce(true);
        expect(await proveWithDevice('export', LABELS)).toBe('ok');
        expect(invokeMock).toHaveBeenCalledWith('device_confirm', LABELS);
        expect(consumeProof('export')).toBe(true);
    });

    it('mints nothing when the member cancels', async () => {
        setTauriAndroid();
        invokeMock.mockRejectedValueOnce('not-confirmed: Cancelled');
        expect(await proveWithDevice('export', LABELS)).toBe('cancelled');
        expect(consumeProof('export')).toBe(false);
        // Still the screen lock next time: a cancel is not a device that cannot ask.
        expect(await proofKind()).toBe('device');
    });

    it('falls back to a confirmation where the device cannot ask', async () => {
        setTauriAndroid();
        invokeMock.mockRejectedValueOnce('unavailable: this device has no screen lock');
        expect(await proveWithDevice('export', LABELS)).toBe('unavailable');
        expect(await proofKind()).toBe('confirm');
        expect(await proveByConfirming('export')).toBe(true);
    });
});
