/**
 * **"Nobody" and "nobody could be asked" are two answers.** On the rig the
 * purchase form said "No member with this address on your ledger" for a
 * seller it could not READ: the node's budget was spent and `/whois` answered
 * 429, which the lookup folded into null with the ledger's own "nobody".
 * Mutations that bite: catch the throw into `{ kind: 'unknown' }` again and
 * the second case reads unknown; read `{error}` as an answer and the third.
 *
 * These run on a network where nothing can ever confirm (a `custom` one typed
 * with no validator-set fingerprint), where the reading node's word is every
 * figure there is; where a set is expected the validators' answer is what
 * resolves (`whois-confirm.test.ts`).
 */
import { beforeEach, describe, expect, it, vi } from 'vitest';

const whois = vi.fn<() => Promise<{ member: number | null; address?: string | null; error?: string }>>();
vi.mock('../api', async (orig) => ({ ...(await orig<typeof import('../api')>()), whois: (...args: unknown[]) => whois(...(args as [])) }));
let secret: Uint8Array | null = new Uint8Array(32).fill(3);
vi.mock('../actors', async () => {
    const { writable } = await import('svelte/store');
    return { currentActorId: writable<number | null>(1), heldSecret: () => secret, holdsSecret: () => secret !== null, actingSecret: () => secret };
});

import { resolveCounterparty } from '../resolve';
import { customValidatorSet, listTruncation, membersList, networkId } from '../node';

const ADDR = `0x${'ab'.repeat(20)}`;

beforeEach(() => {
    networkId.set('custom');
    customValidatorSet.set('');
    whois.mockReset();
    secret = new Uint8Array(32).fill(3);
    membersList.set([]);
    listTruncation.set({});
});

describe('the counterparty lookup', () => {
    it('is a member when the node names one', async () => {
        whois.mockResolvedValue({ member: 7, address: ADDR });
        expect(await resolveCounterparty(ADDR)).toEqual({ kind: 'member', member: 7, address: ADDR, confirmed: true });
    });

    it('is unknown only on the ledger\'s own word', async () => {
        whois.mockResolvedValue({ member: null });
        expect(await resolveCounterparty(ADDR)).toEqual({ kind: 'unknown' });
        expect(await resolveCounterparty('not an address')).toEqual({ kind: 'unknown' });
    });

    it('is unreachable when the node did not answer, with the reason', async () => {
        whois.mockRejectedValue(new Error('/whois/abab: 429'));
        expect(await resolveCounterparty(ADDR)).toEqual({ kind: 'unreachable', why: '/whois/abab: 429' });
    });

    it('is unreachable on a refusal the node answers as an error body', async () => {
        whois.mockResolvedValue({ member: null, error: 'forbidden: sign in as a member to resolve an address' });
        expect(await resolveCounterparty(ADDR)).toMatchObject({ kind: 'unreachable' });
    });

    it('without an account, reads the members page, and says so when the page was cut', async () => {
        secret = null;
        membersList.set([{ id: 2, address: ADDR } as never]);
        expect(await resolveCounterparty(ADDR)).toEqual({ kind: 'member', member: 2, address: ADDR, confirmed: true });
        const other = `0x${'cd'.repeat(20)}`;
        expect(await resolveCounterparty(other)).toEqual({ kind: 'unknown' });
        listTruncation.set({ '/members': { shown: 1, total: 500, next: 'x' } as never });
        expect(await resolveCounterparty(other)).toEqual({ kind: 'pastList' });
        expect(whois).not.toHaveBeenCalled();
    });
});

describe('an unsigned key lookup', () => {
    /**
     * The node answers an anonymous `/whois` of a KEY as for a key nobody
     * holds, whatever the ledger holds, so a lookup this device could not sign
     * (no chain confirmed yet) is no answer, never "nobody".
     * Mutation that bites: drop the guard in `resolve.ts`; the key reads
     * `unknown`.
     */
    it('is unreachable, never unknown, while no chain is confirmed to sign it for', async () => {
        whois.mockResolvedValue({ member: null, address: ADDR });
        expect(await resolveCounterparty('ab'.repeat(32))).toMatchObject({ kind: 'unreachable' });
        expect(whois).not.toHaveBeenCalled();
    });
});
