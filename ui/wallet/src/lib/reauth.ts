/**
 * **A fresh proof before an act that outlives the session.**
 *
 * An open vault is open to whoever holds the device: the passphrase is asked
 * once, at boot, and an armed acceptance rule keeps the vault open for as long
 * as the app runs (`lib/relock.ts`), which is the rule's whole point. That is
 * a signer in somebody's hands for as long as they have the phone, and it
 * must stay no more than that. So the acts whose effect OUTLIVES the session
 * ask again, immediately before they run:
 *
 * - exporting a backup (`export`): every secret key on the device, under a
 *   passphrase the person exporting chooses;
 * - setting, changing or removing the vault passphrase (`passphrase`): removed,
 *   the vault opens on the device key alone from then on;
 * - forgetting an identity (`forget`);
 * - importing a backup over a key this device holds (`import`);
 * - changing the network or the chain id signatures bind to (`network`);
 * - leaving the community (`exit`): terminal, a key that has exited cannot
 *   rejoin as itself, and what is still owed to it in IOUs, and the negative
 *   debt a suspended member holds, go to the community's reserve;
 * - signing a recovery request (`recovery`): the assent code leaves the device,
 *   cannot be taken back, puts the member's seed behind re-founding the ledger
 *   and accepts the new validator set;
 * - editing the acceptance rule or the member's own price (`policy`): with the
 *   rule on, this device signs credit in the member's name for as long as the
 *   vault is open, and a lower K or a negative offset on a counterparty makes
 *   it sign more, so a rule or a price that differs from the stored one is
 *   written only on a fresh proof, the way down as well as the way up.
 *
 * The proof is the vault passphrase where one is set, under the unlock
 * screen's backoff (`unlockBackoff.ts`: a guess here counts as one there);
 * otherwise the device's own screen lock, on Android, through the keystore
 * plugin's system prompt (`device_confirm`); otherwise — a desktop, a browser,
 * a phone with no screen lock — a confirmation, which proves only that
 * somebody pressed it, and the dialog says so and points at the passphrase.
 *
 * **A proof is spent by the next act that asks, and lasts `PROOF_WINDOW_MS`**:
 * one proof, one act, whichever act it was minted for — so a proof minted
 * and left unused cannot be carried to something else later.
 */
import { invoke } from '@tauri-apps/api/core';

import { isLocked, isTauriAndroid, verifyPassphrase, withTimeout } from '../common/vault';
import { attemptUnlock, type UnlockAttempt } from './unlockBackoff';

export type GuardedAct = 'export' | 'passphrase' | 'forget' | 'import' | 'network' | 'exit' | 'recovery' | 'policy';

/** How long a proof may wait for the act it was given for. */
export const PROOF_WINDOW_MS = 60_000;

/** How long the system prompt may stay up before it counts as not confirmed:
 *  a call that never returns is not an error a `catch` can see. */
export const DEVICE_PROMPT_TIMEOUT_MS = 3 * 60_000;

/** An act was asked for without a fresh proof. */
export class ProofRequired extends Error {
    constructor(public readonly act: GuardedAct) {
        super(`proof-required: ${act}`);
        this.name = 'ProofRequired';
    }
}

let proof: { act: GuardedAct; at: number } | null = null;
/** The system prompt said this device cannot ask (no screen lock, or an
 *  Android below 10): this session confirms instead. */
let deviceUnavailable = false;

/** What this device proves the member is present with, most demanding first. */
export type ProofKind = 'passphrase' | 'device' | 'confirm';

export async function proofKind(): Promise<ProofKind> {
    if (await isLocked()) return 'passphrase';
    if (isTauriAndroid() && !deviceUnavailable) return 'device';
    return 'confirm';
}

function mint(act: GuardedAct, now: number): void {
    proof = { act, at: now };
}

/** Prove with the vault passphrase, under the unlock backoff. */
export async function proveWithPassphrase(
    act: GuardedAct,
    passphrase: string,
    now: () => number = Date.now,
): Promise<UnlockAttempt> {
    const r = await attemptUnlock(passphrase, verifyPassphrase, now);
    if (r.ok) mint(act, now());
    return r;
}

/** The two lines the system prompt shows, in the member's language. */
export interface PromptLabels {
    title: string;
    subtitle: string;
}

/**
 * Prove with the device's screen lock (Android). `unavailable` when this
 * device cannot ask — the dialog then confirms instead — and `cancelled` for
 * anything else, a cancel, a lockout and a prompt that never answered.
 */
export async function proveWithDevice(
    act: GuardedAct,
    labels: PromptLabels,
    now: () => number = Date.now,
): Promise<'ok' | 'cancelled' | 'unavailable'> {
    if ((await proofKind()) !== 'device') return 'unavailable';
    try {
        const confirmed = await withTimeout(
            invoke<boolean>('device_confirm', { title: labels.title, subtitle: labels.subtitle }),
            DEVICE_PROMPT_TIMEOUT_MS,
            'device_confirm',
        );
        if (confirmed !== true) return 'cancelled';
        mint(act, now());
        return 'ok';
    } catch (e) {
        if (String((e as Error)?.message ?? e).includes('unavailable:')) {
            deviceUnavailable = true;
            return 'unavailable';
        }
        return 'cancelled';
    }
}

/**
 * Prove by confirming: only where nothing stronger exists here. Refused where
 * a passphrase is set or the screen lock can be asked, so a confirmation is
 * never a way around either.
 */
export async function proveByConfirming(act: GuardedAct, now: () => number = Date.now): Promise<boolean> {
    if ((await proofKind()) !== 'confirm') return false;
    mint(act, now());
    return true;
}

/**
 * **Spend the proof**: true once, for the act it was minted for, inside its
 * window. Any call spends whatever proof is held, so a proof cannot wait for
 * a second act.
 */
export function consumeProof(act: GuardedAct, now = Date.now()): boolean {
    const held = proof;
    proof = null;
    return held !== null && held.act === act && now >= held.at && now - held.at <= PROOF_WINDOW_MS;
}

/** Spend the proof for `act`, or throw `ProofRequired`. */
export function requireProof(act: GuardedAct, now = Date.now()): void {
    if (!consumeProof(act, now)) throw new ProofRequired(act);
}

/** Test hook: no proof held, and the device prompt not yet asked. */
export function resetProofForTests(): void {
    proof = null;
    deviceUnavailable = false;
}
