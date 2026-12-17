/**
 * **The acts that outlive the session, each behind its proof** (`reauth.ts`).
 *
 * Each function here spends the fresh proof its act needs before it does
 * anything, and throws `ProofRequired` without one, so a screen that forgot
 * to ask cannot run the act: the gate is the act's own first line, not a
 * convention at the call site.
 */
import { get } from 'svelte/store';

import { encodeBackup, type BackupPayload } from '../common/backup';
import { setPassphrase, type SecretRing } from '../common/vault';
import { keyring, setPendingSecret } from './actors';
import { tx, type TxPlan } from './api';
import { acceptancePolicy, normalizePolicy, setPolicy, type AcceptancePolicy } from './policy';
import { normalizePricing, setPricing, subjectivePricing, type SubjectivePricing } from './pricing';
import { requireProof } from './reauth';
import { rememberAssent, signAssent, type RecoveryRequest } from './recovery';

/** A backup file's text: every secret on this device, under `passphrase`. */
export function exportBackupText(payload: BackupPayload, passphrase: string): string {
    requireProof('export');
    return encodeBackup(payload, passphrase);
}

/** Set, change or remove (`null`) the vault passphrase, re-sealing `ring`. */
export async function changeVaultPassphrase(ring: SecretRing, passphrase: string | null): Promise<void> {
    requireProof('passphrase');
    await setPassphrase(ring, passphrase);
}

/**
 * **Leaving the community** (`Tx::Exit`), as the plan the screen submits.
 * Terminal: a key that has exited cannot rejoin as itself, what its
 * debtors still pay on the IOUs it holds goes to the community's reserve
 * (`sale::receive`), and so does the negative debt a suspended member holds
 * (`apply::exit`), so the screen says so first (`repay.ts::iousHeldBy`,
 * `AccountActions.svelte`).
 */
export function exitPlan(member: number): TxPlan {
    requireProof('exit');
    return tx.exit(member);
}

/**
 * **Signing a recovery request** (`recovery.ts::signAssent`): the assent code
 * leaves the device and cannot be taken back, and it accepts the new
 * validator set, so it spends a fresh proof like every act that outlives the
 * session.
 */
export function signRecoveryAssent(req: RecoveryRequest, member: number, secret: Uint8Array): string {
    requireProof('recovery');
    const code = signAssent(req, member, secret);
    // Out of the device from here, and not to be taken back: remembered, so a
    // second request for this state says what was assented to first.
    rememberAssent(req, member);
    return code;
}

/**
 * **Writing the acceptance rule** (`policy.ts::setPolicy`) **and the member's
 * own price beside it** (`pricing.ts::setPricing`). With the rule on, this
 * device signs credit in the member's name for as long as the vault is open,
 * and an armed rule keeps it open (`relock.ts`): switching it on, lifting its
 * cap or its term, or naming a customer trusted up to an amount puts a signer
 * in the hands of whoever holds the phone, and it outlives the session. The
 * price moves the same signer: a lower K, or a negative offset on a
 * counterparty, lowers a score and moves a request from held into signed, so
 * it is written on the same proof. A rule and a price that differ from the
 * stored ones are written only on a fresh proof, the way down as well as the
 * way up; ones that stay what they were ask nothing and spend nothing.
 * `pricing` left out leaves the price as it is.
 */
export function savePolicy(next: Partial<AcceptancePolicy>, pricing?: Partial<SubjectivePricing>): AcceptancePolicy {
    const rule = policyEdited(next);
    const price = pricing !== undefined && pricingEdited(pricing);
    if (rule || price) requireProof('policy');
    if (price) setPricing(pricing);
    return rule ? setPolicy(next) : get(acceptancePolicy);
}

/**
 * **Writing the member's own price alone** (a counterparty's offset, set from
 * the community page): the same proof as the rule, for the same reason.
 */
export function savePricing(next: Partial<SubjectivePricing>): SubjectivePricing {
    if (!pricingEdited(next)) return get(subjectivePricing);
    requireProof('policy');
    return setPricing(next);
}

/** Whether `next` is a rule other than the stored one: what `savePolicy` asks a proof for. */
export function policyEdited(next: Partial<AcceptancePolicy>): boolean {
    return JSON.stringify(normalizePolicy(next)) !== JSON.stringify(get(acceptancePolicy));
}

/** Whether `next` is a price other than the stored one. */
export function pricingEdited(next: Partial<SubjectivePricing>): boolean {
    return JSON.stringify(normalizePricing(next)) !== JSON.stringify(get(subjectivePricing));
}

/** What a backup would do to the ring this device holds, slot by slot. */
export interface ImportPlan {
    /** Slots this device holds nothing in. */
    add: string[];
    /** Slots where this device holds a DIFFERENT secret: importing replaces it. */
    replace: string[];
    /** Slots holding the very same secret already. */
    same: string[];
}

function sameSecret(a: number[] | undefined, b: number[]): boolean {
    return a !== undefined && a.length === b.length && a.every((x, i) => x === b[i]);
}

export function importPlan(held: SecretRing, incoming: SecretRing): ImportPlan {
    const plan: ImportPlan = { add: [], replace: [], same: [] };
    for (const [slot, secret] of Object.entries(incoming)) {
        const mine = held[slot];
        if (mine === undefined) plan.add.push(slot);
        else if (sameSecret(mine, secret)) plan.same.push(slot);
        else plan.replace.push(slot);
    }
    return plan;
}

/**
 * **Restore a backup into the ring.** Slots this device holds nothing in are
 * filled; a slot holding a different secret is replaced only when the member
 * said so (`replaceHeld`), and that is an act behind a proof: the secret it
 * overwrites may be the only copy of an identity. Returns how many slots were
 * written.
 */
export function applyBackup(held: SecretRing, payload: BackupPayload, replaceHeld: boolean): number {
    // The file names member ids as JSON keys, so they arrive as strings, as
    // the ring keeps them.
    const seeds = payload.seeds as unknown as SecretRing;
    const plan = importPlan(held, seeds);
    if (replaceHeld && plan.replace.length > 0) requireProof('import');
    const write = [...plan.add, ...(replaceHeld ? plan.replace : [])];
    // Each slot as the backup files it — a member id, or a key kept from a
    // slot written over (`actors.ts::withSecret`) — over what is there: a slot
    // this device holds nothing in, or one the member chose to replace behind
    // the proof above, whose secret goes.
    for (const slot of write) {
        const secret = seeds[slot];
        if (slot === 'pending') setPendingSecret(secret);
        else keyring.update((k) => ({ ...k, [slot]: secret }));
    }
    return write.length;
}
