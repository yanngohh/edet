/**
 * **A request nothing later can mend is not signed into the pool.** The pool
 * takes the signature, completes the envelope and queues it, and the node
 * drops it at proposal when its window has closed: no refusal comes back, the
 * outcome stays `unknown`, and the member who signed is told nothing.
 */
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { get } from 'svelte/store';
import { addMessages, init } from 'svelte-i18n';

vi.mock('../actors', () => ({
    currentActorId: { subscribe: (f: (v: number) => void) => (f(1), () => {}) },
    heldSecret: () => new Uint8Array(32).fill(1),
    heldSecretOfParty: () => null,
    holdsParty: () => false,
    holdsSecret: () => true,
    secretOfParty: () => new Uint8Array(32),
}));
vi.mock('../node', async () => {
    const { writable } = await import('svelte/store');
    return {
        activeBase: writable('http://node.test'),
        customChainId: writable(''),
        memberKeyOf: writable(() => null),
        networkId: writable('local'),
        networkView: writable({ chain_id: 'edet-dev', epoch: 100 }),
        nodeUp: writable(true),
        paramsView: writable(null),
        pendingHome: () => 'http://node.test',
        refreshSoon: () => {},
    };
});

import * as api from '../api';
import { toHex, txDigestLocal } from '../txdigest';
import { envelopeRefusal, signPending } from '../submit';
import { errorStore } from '../../common/errorStore';

import en from '../../locales/en.json';

addMessages('en', en as never);
init({ fallbackLocale: 'en', initialLocale: 'en' });

const entry = (not_after_epoch: number): api.PendingEntryView => {
    const tx = { Sale: { seller: { Member: 1 }, buyer: { Key: Array(32).fill(7) }, amount: 150, maturity_epochs: 30, arb: null } };
    const nonce = Array(16).fill(0);
    return {
        digest: toHex(txDigestLocal('edet-dev', tx as never, nonce, not_after_epoch)),
        tx,
        nonce,
        not_after_epoch,
        required: [{ Key: Array(32).fill(7) }, { Member: 1 }],
        min_sigs: 2,
        signed_by: [{ Key: Array(32).fill(7) }],
        initiator: 1,
        created_secs: 0,
    } as unknown as api.PendingEntryView;
};

beforeEach(() => {
    vi.restoreAllMocks();
    errorStore.clearErrors();
});

describe('envelopeRefusal', () => {
    it('refuses a window that has closed, read off the served epoch', () => {
        expect(envelopeRefusal({ not_after_epoch: 5 }, 100)).toBe('ET-TX-002');
        expect(envelopeRefusal({ not_after_epoch: 100 }, 100)).toBeNull();
        expect(envelopeRefusal({ not_after_epoch: 105 }, 100)).toBeNull();
    });

    it('refuses a window longer than the ledger admits, at the bound and not before', () => {
        expect(envelopeRefusal({ not_after_epoch: 130 }, 100)).toBeNull();
        expect(envelopeRefusal({ not_after_epoch: 131 }, 100)).toBe('ET-TX-003');
        expect(envelopeRefusal({ not_after_epoch: 200 }, undefined)).toBeNull();
    });

    it('refuses what the ledger says about the envelope, and nothing it says about state', () => {
        for (const code of ['ET-TX-001', 'ET-TX-002', 'ET-TX-003', 'ET-TX-004']) {
            expect(envelopeRefusal({ not_after_epoch: 105 }, 100, code)).toBe(code);
        }
        expect(envelopeRefusal({ not_after_epoch: 105 }, 100, 'ET-BND-001')).toBeNull();
        expect(envelopeRefusal({ not_after_epoch: 200 }, undefined, undefined)).toBeNull();
    });
});

describe('signPending', () => {
    /**
     * Mutation that bites: drop the refusal in `signPending`; the signature
     * is sent to the pool.
     */
    it('does not send a signature for a request whose window has closed', async () => {
        const sign = vi.spyOn(api, 'pendingSign').mockResolvedValue({ ok: true, completed: true, queued: true, hash: 'h' });

        expect(await signPending(entry(5))).toBe(false);

        expect(sign).not.toHaveBeenCalled();
        expect(get(errorStore).map((e) => e.message).join(' ')).toContain('window');
    });

    it('signs a request whose window is open', async () => {
        const sign = vi.spyOn(api, 'pendingSign').mockResolvedValue({ ok: true, completed: false });
        vi.spyOn(api, 'checkTx').mockResolvedValue({ ok: true } as any);

        await signPending(entry(130));

        expect(sign).toHaveBeenCalledOnce();
    });
});
