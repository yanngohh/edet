/**
 * **A refusal at the node's door names the screen that refused it.**
 *
 * `/tx` answered a bare `queued: false` and the wallet read every refusal as
 * a bad signature: "Rejected by the ledger (ET-SIG-001)" on a handset whose
 * stale key had signed as another member, an authorisation refusal. The node
 * now names the screen (`refused`, `crates/node/src/serve/refusal.rs`, or the
 * ledger's own code where one means the same), and the member reads it in
 * words; a node that names none is said plainly, never as a signature; and an
 * envelope the node holds already is on its way, not refused.
 *
 * `refreshSoon` is stubbed and every watcher stopped, so nothing a test
 * starts polls a node after it.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { addMessages, init } from 'svelte-i18n';
import { get } from 'svelte/store';

import en from '../../locales/en.json';

const { checkTx, submitTx, pendingSign, txOutcome, SECRET } = vi.hoisted(() => ({
    checkTx: vi.fn(),
    submitTx: vi.fn(),
    pendingSign: vi.fn(),
    txOutcome: vi.fn(),
    SECRET: new Uint8Array(32).fill(7),
}));

vi.mock('../api', async () => {
    const actual = await vi.importActual<typeof import('../api')>('../api');
    return {
        ...actual,
        checkTx: (...a: unknown[]) => checkTx(...a),
        submitTx: (...a: unknown[]) => submitTx(...a),
        pendingSign: (...a: unknown[]) => pendingSign(...a),
        txOutcome: (...a: unknown[]) => txOutcome(...a),
    };
});

vi.mock('../node', async () => {
    const actual = await vi.importActual<typeof import('../node')>('../node');
    return { ...actual, refreshSoon: () => {} };
});

vi.mock('../actors', async () => {
    const { writable } = await import('svelte/store');
    const own = (p: any) => typeof p === 'object' && p && 'Member' in p && p.Member === 1;
    return {
        currentActorId: writable<number | null>(1),
        holdsSecret: (id: number) => id === 1,
        heldSecret: (id: number) => (id === 1 ? SECRET : null),
        heldSecretOfParty: (p: any) => (own(p) ? SECRET : null),
        holdsParty: (p: any) => own(p),
        secretOfParty: () => SECRET,
        setNickname: () => {},
    };
});

import { tx } from '../api';
import { derivePublicKey } from '../crypto';
import { membersList, networkId, networkView } from '../node';
import { completionOnItsWay, notQueuedMessage, send, stopWatchingOutcomes } from '../submit';
import { errorStore } from '../../common/errorStore';

addMessages('en', en as never);
init({ fallbackLocale: 'en', initialLocale: 'en' });

const KEY1 = Array.from(derivePublicKey(SECRET))
    .map((b) => b.toString(16).padStart(2, '0'))
    .join('');
const errors = (en as { errors: Record<string, string> }).errors;
const messages = () => get(errorStore).map((e) => e.message);

beforeEach(() => {
    checkTx.mockReset();
    submitTx.mockReset();
    pendingSign.mockReset();
    txOutcome.mockReset();
    errorStore.clearErrors();
    networkId.set('local');
    networkView.set({ chain_id: 'edet-dev', epoch: 20_470 } as never);
    membersList.set([{ id: 1, address: '0x' + '11'.repeat(20), keys: [KEY1], status: 'active', debt: 0, balance: 0 }]);
    // The dry run passes: what refuses is the node's door, after it.
    checkTx.mockResolvedValue({ ok: true });
});

afterEach(() => stopWatchingOutcomes());

describe('an envelope the node did not queue', () => {
    it('is said as the screen that refused it, never as a signature', async () => {
        submitTx.mockResolvedValue({ queued: false, refused: 'ET-MEM-003', hash: 'ab'.repeat(32) });
        expect(await send(tx.exit(1))).toBe(false);
        expect(messages()).toEqual([errors['ET-MEM-003']]);
        expect(messages().some((m) => m.includes('ET-SIG-001'))).toBe(false);
    });

    it('reads a bond refusal at the door in the gate\'s words', async () => {
        submitTx.mockResolvedValue({ queued: false, refused: 'ET-BND-001', hash: null });
        expect(await send(tx.exit(1))).toBe(false);
        expect(messages()).toEqual([errors['ET-BND-001']]);
    });

    it('gives each of the node\'s own screens its words', () => {
        for (const code of ['ET-SIG-001', 'ET-ING-001', 'ET-ING-002', 'ET-ING-004', 'ET-ING-005', 'ET-ING-006']) {
            const said = notQueuedMessage(code);
            expect(said, code).toBe(errors[code]);
            expect(said, code).not.toContain('Rejected by the ledger');
        }
    });

    it('is said plainly where the node names no screen', async () => {
        submitTx.mockResolvedValue({ queued: false, hash: null });
        expect(await send(tx.exit(1))).toBe(false);
        expect(messages()).toEqual([errors.notQueued]);
    });

    it('is said in its own words when the node sent it on and its proposer then left it out', async () => {
        submitTx.mockResolvedValue({ queued: true, hash: 'ef'.repeat(32) });
        txOutcome.mockResolvedValue({ status: 'rejected', code: 'ET-ING-006' });
        expect(await send(tx.exit(1))).toBe(true);
        await vi.waitFor(() => expect(messages()).toEqual([errors['ET-ING-006']]));
        expect(messages()[0]).not.toContain('Rejected by the ledger');
    });

    it('is refused in those words when it is sent again', async () => {
        submitTx.mockResolvedValue({ queued: false, refused: 'ET-ING-006', hash: 'ef'.repeat(32) });
        expect(await send(tx.exit(1))).toBe(false);
        expect(messages()).toEqual([errors['ET-ING-006']]);
    });

    it('is on its way when the node holds it already', async () => {
        submitTx.mockResolvedValue({ queued: false, refused: 'ET-ING-003', hash: 'cd'.repeat(32) });
        txOutcome.mockResolvedValue({ status: 'pending' });
        expect(await send(tx.exit(1))).toBe(true);
        expect(messages()).toEqual([]);
    });
});

describe('a signature that completes a request the node then refused', () => {
    it('is said as the screen that refused it, without asking anything else', async () => {
        const recheck = vi.fn();
        const r = { completed: true, queued: false, refused: 'ET-ING-002', hash: 'ab'.repeat(32) };
        expect(await completionOnItsWay('http://node.test', r, recheck)).toBe(false);
        expect(messages()).toEqual([errors['ET-ING-002']]);
        expect(recheck).not.toHaveBeenCalled();
        expect(txOutcome).not.toHaveBeenCalled();
    });

    it('is on its way when the refusal is a duplicate the node holds', async () => {
        txOutcome.mockResolvedValue({ status: 'pending' });
        const r = { completed: true, queued: false, refused: 'ET-ING-003', hash: 'ab'.repeat(32) };
        expect(await completionOnItsWay('http://node.test', r, null)).toBe(true);
        expect(messages()).toEqual([]);
    });
});
