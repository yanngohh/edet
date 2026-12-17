/**
 * **A key's seat is adopted, and an actor dropped, only on what the validators
 * signed.**
 *
 * The hole: `node.ts::pollKeyed` adopted the reading node's `/whois` answer as
 * it came (`adoptPendingSecret(who.member); chooseActor(who.member)`), and
 * `App.svelte::validateActor` cleared the actor on any `{member: X ≠ id}`. That
 * read is unvouched and anybody on a plain-HTTP path can seal an answer to the
 * key that asked, so a forged `{member: 999}` filed a newcomer's secret under
 * an id the ledger refuses — and the next boot, finding the key held by
 * nobody, asked for a NEW key — or sent a member back to onboarding for a key
 * they hold.
 *
 * Mutations that bite: adopt `who.member` again in `pollKeyed` without
 * `seatOf` (the forged seat is taken); answer `'not'` from `actorHolds` on the
 * reading node's word (the member is dropped on a forgery).
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { get } from 'svelte/store';
import { addMessages, init } from 'svelte-i18n';

import en from '../../locales/en.json';
import { attestDigest, setFingerprint } from '../attest';
import { bytesToHex, derivePublicKey, hexToBytes, signDigest } from '../crypto';
import { currentActorId, keyring } from '../actors';
import { errorStore } from '../../common/errorStore';
import { addressOfKey } from '../invite';
import { resolveCounterparty } from '../resolve';
import { send } from '../submit';
import * as api from '../api';
import {
    actorHolds,
    customChainId,
    customNodeUrl,
    customValidatorSet,
    declaredPower,
    membersList,
    networkId,
    networkView,
    refresh,
    resetSeatAskForTests,
    resetSidelineForTests,
    seatOf,
} from '../node';
import { seal } from '../sealed';
import { knownSet } from '../vouch';
import { viewerChain } from '../viewer';

addMessages('en', en as never);
init({ fallbackLocale: 'en', initialLocale: 'en' });

const CHAIN = 'edet-test';
const A = 'http://a.test';
const B = 'http://b.test';
const V1 = new Uint8Array(32).fill(5);
const V2 = new Uint8Array(32).fill(6);
const SET = [V1, V2].map((v) => ({ key: bytesToHex(Uint8Array.from(derivePublicKey(v))), power: 1 }));
const FINGERPRINT = setFingerprint(SET);
/** The newcomer's key, waiting for its first trade. */
const MINE = new Uint8Array(32).fill(9);
const MINE_KEY = derivePublicKey(MINE);
const MINE_HEX = bytesToHex(Uint8Array.from(MINE_KEY));
/** The member acting on this device, holding member 1. */
const ME = new Uint8Array(32).fill(11);
const ME_KEY = derivePublicKey(ME);

/**
 * How each node answers `/whois/<mine>`: a member id, and the validator key
 * that attests it (null: unattested, as anybody on the path can send it).
 */
let whoisBy: Record<string, { member: number | null; signer: Uint8Array | null }> = {};

/**
 * How each node answers a `/whois/<needle>` asked by the acting member (the
 * answer sealed to that member's key), by node and path.
 */
let whoisPaths: Record<string, Record<string, { body: unknown; signer: Uint8Array | null }>> = {};
/** Every path posted to any node. */
let posted: string[] = [];

function bytesResponse(bytes: Uint8Array, headers: Headers): Response {
    return {
        ok: true,
        status: 200,
        headers,
        json: async () => JSON.parse(new TextDecoder().decode(bytes)),
        arrayBuffer: async () => bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength),
    } as unknown as Response;
}

function json(value: unknown): Response {
    return bytesResponse(new TextEncoder().encode(JSON.stringify(value)), new Headers());
}

function stubNodes(): void {
    vi.stubGlobal(
        'fetch',
        vi.fn(async (url: string, init?: RequestInit) => {
            const u = new URL(url);
            const base = `${u.protocol}//${u.host}`;
            const path = u.pathname;
            const headers = (init?.headers ?? {}) as Record<string, string>;
            if (path === '/network') return json({ chain_id: CHAIN, epoch: 1, height: 9, state_hash: 'aa', validator_set: SET });
            if (path === '/members' || path === '/contracts') return json([]);
            if (path === '/proposals') return json({ proposals: [], external_seed: 0, theta_adopt: 0.5 });
            if (path === '/params') return json({ governed: [] });
            if (path === `/pending/key/${MINE_HEX}`) {
                const envelope = seal(CHAIN, Uint8Array.from(MINE_KEY), new TextEncoder().encode(JSON.stringify({ awaiting_me: [], mine: [] })));
                return bytesResponse(envelope, new Headers({ 'x-edet-sealed': 'v1' }));
            }
            if (init?.method === 'POST') posted.push(path);
            const asked = whoisPaths[base]?.[path];
            if (asked) {
                const envelope = seal(CHAIN, Uint8Array.from(ME_KEY), new TextEncoder().encode(JSON.stringify(asked.body)));
                const out = new Headers({ 'x-edet-sealed': 'v1' });
                if (asked.signer) {
                    const nonce = hexToBytes(headers['x-edet-attest-nonce']);
                    const key = bytesToHex(Uint8Array.from(derivePublicKey(asked.signer)));
                    const sig = bytesToHex(Uint8Array.from(signDigest(attestDigest(CHAIN, 9, 'GET', path, nonce, envelope), asked.signer)));
                    out.set('x-edet-attest', `9.${key}.${sig}`);
                }
                return bytesResponse(envelope, out);
            }
            if (path === `/whois/${MINE_HEX}`) {
                const said = whoisBy[base] ?? { member: null, signer: null };
                const envelope = seal(CHAIN, Uint8Array.from(MINE_KEY), new TextEncoder().encode(JSON.stringify({ member: said.member })));
                const out = new Headers({ 'x-edet-sealed': 'v1' });
                if (said.signer) {
                    const nonce = hexToBytes(headers['x-edet-attest-nonce']);
                    const key = bytesToHex(Uint8Array.from(derivePublicKey(said.signer)));
                    const sig = bytesToHex(Uint8Array.from(signDigest(attestDigest(CHAIN, 9, 'GET', path, nonce, envelope), said.signer)));
                    out.set('x-edet-attest', `9.${key}.${sig}`);
                }
                return bytesResponse(envelope, out);
            }
            return { ok: false, status: 404, headers: new Headers() } as unknown as Response;
        }),
    );
}

beforeEach(() => {
    window.localStorage.clear();
    networkId.set('custom');
    customNodeUrl.set(`${A}\n${B}`);
    customChainId.set(CHAIN);
    customValidatorSet.set(FINGERPRINT);
    viewerChain.set(CHAIN);
    knownSet.set({ chain: CHAIN, fingerprint: FINGERPRINT, set: SET, confirmedAt: Date.now(), anchor: FINGERPRINT });
    currentActorId.set(null);
    keyring.set({ pending: Array.from(MINE) });
    resetSeatAskForTests();
    resetSidelineForTests();
    whoisBy = {};
    whoisPaths = {};
    posted = [];
    errorStore.clearErrors();
    stubNodes();
});

afterEach(() => vi.unstubAllGlobals());

describe('a key waiting for its first trade', () => {
    it('is not seated on a forged answer from the reading node', async () => {
        whoisBy = { [A]: { member: 999, signer: null }, [B]: { member: 999, signer: null } };
        await refresh();
        expect(get(currentActorId)).toBeNull();
        expect(get(keyring)).toEqual({ pending: Array.from(MINE) });
    });

    it('is seated as the member the validators signed for', async () => {
        whoisBy = { [A]: { member: 7, signer: V1 }, [B]: { member: 7, signer: V2 } };
        await refresh();
        expect(get(currentActorId)).toBe(7);
        expect(get(keyring)).toEqual({ '7': Array.from(MINE) });
    });

    it('takes the confirmed member, not the one the reading node claimed', async () => {
        whoisBy = { [A]: { member: 7, signer: V1 }, [B]: { member: 7, signer: V2 } };
        expect(await seatOf(MINE_KEY, MINE, 999)).toBe(7);
    });

    /** The share of the power the declared nodes answer for is measured
     *  from attestations anybody on the path can strip: it does not turn
     *  confirmation off. */
    it('is not seated on a forgery after every attestation was stripped off the nodes', async () => {
        declaredPower.set({ covered: 0, total: 2 });
        whoisBy = { [A]: { member: 999, signer: null }, [B]: { member: 999, signer: null } };
        expect(await seatOf(MINE_KEY, MINE, 999)).toBeNull();
    });

    it('is seated on the reading node\'s word where nothing on the network can ever confirm', async () => {
        // A custom network typed with no fingerprint: every figure on it is the
        // reading node's word, and so is this one.
        customValidatorSet.set('');
        knownSet.set(null);
        expect(await seatOf(MINE_KEY, MINE, 4)).toBe(4);
    });
});

describe('the boot-time check of the acting member', () => {
    it('keeps the member when only a forgery says another member holds the key', async () => {
        whoisBy = { [A]: { member: 999, signer: null }, [B]: { member: 999, signer: null } };
        expect(await actorHolds(MINE_KEY, MINE, 3, 999)).toBe('unknown');
    });

    it('drops the member when the validators signed that another holds the key', async () => {
        whoisBy = { [A]: { member: 8, signer: V1 }, [B]: { member: 8, signer: V2 } };
        expect(await actorHolds(MINE_KEY, MINE, 3, 8)).toBe('not');
    });

    it('keeps it when the validators signed that it does', async () => {
        whoisBy = { [A]: { member: 3, signer: V1 }, [B]: { member: 3, signer: V2 } };
        expect(await actorHolds(MINE_KEY, MINE, 3, 999)).toBe('holds');
    });
});

/**
 * **The payee of a scanned pay code is a vouched figure.** A hostile node, or
 * anybody on a plain-HTTP path, answers `/whois/<address>` with an
 * accomplice's member id; the chip shows that id, the buyer signs, and the
 * accomplice co-signs. So the answer counts only where validators holding more
 * than a third of the known set's power attested the same one, and a Sale
 * whose seller was not so named is not signed.
 *
 * Mutations that bite: read the node's own `/whois` again in
 * `resolveCounterparty` (the forged case resolves); count one attestation of
 * four as enough (`quorumValue`'s third); drop the key check in
 * `resolveCounterparty` (the mismatch case resolves); drop the first line of
 * `submit.ts::send` (the refused Sale goes on to be signed).
 */
describe('the seller a scanned pay code names', () => {
    const V3 = new Uint8Array(32).fill(7);
    const V4 = new Uint8Array(32).fill(8);
    const SET4 = [V1, V2, V3, V4].map((v) => ({ key: bytesToHex(Uint8Array.from(derivePublicKey(v))), power: 1 }));
    /** The seller the code shows: Y, member 5, whose key derives the address. */
    const Y_KEY = bytesToHex(Uint8Array.from(derivePublicKey(new Uint8Array(32).fill(21))));
    const Y_ADDR = addressOfKey(CHAIN, Y_KEY);
    const Y_NEEDLE = Y_ADDR.slice(2);
    /** The accomplice the forged answer names. */
    const X = 66;
    const Z_KEY = bytesToHex(Uint8Array.from(derivePublicKey(new Uint8Array(32).fill(22))));

    const said = (member: number | null, address: string | null = Y_ADDR) => ({ member, address });
    const answers = (a: Record<string, unknown>, signers: [Uint8Array | null, Uint8Array | null], path = `/whois/${Y_NEEDLE}`) => {
        whoisPaths = {
            [A]: { ...whoisPaths[A], [path]: { body: a, signer: signers[0] } },
            [B]: { ...whoisPaths[B], [path]: { body: a, signer: signers[1] } },
        };
    };

    beforeEach(() => {
        keyring.set({ '1': Array.from(ME) });
        currentActorId.set(1);
        networkView.set({ chain_id: CHAIN, epoch: 1 } as never);
    });

    it('is not the accomplice a forged, unattested answer names', async () => {
        answers(said(X), [null, null]);
        const r = await resolveCounterparty(Y_ADDR);
        expect(r).not.toMatchObject({ kind: 'member', member: X });
        expect(r.kind).toBe('unreachable');
    });

    it('is the member more than a third of the power attested', async () => {
        answers(said(5), [V1, V2]);
        expect(await resolveCounterparty(Y_ADDR)).toEqual({ kind: 'member', member: 5, address: Y_ADDR, confirmed: true });
    });

    it('is not decided by one node\'s answer on a set of four', async () => {
        const fingerprint = setFingerprint(SET4);
        customValidatorSet.set(fingerprint);
        knownSet.set({ chain: CHAIN, fingerprint, set: SET4, confirmedAt: Date.now(), anchor: fingerprint });
        answers(said(X), [V1, null]);
        expect((await resolveCounterparty(Y_ADDR)).kind).toBe('unreachable');
        answers(said(5), [V1, V2]);
        expect(await resolveCounterparty(Y_ADDR)).toMatchObject({ kind: 'member', member: 5, confirmed: true });
    });

    it('is not decided by validators who attested different members', async () => {
        whoisPaths = {
            [A]: { [`/whois/${Y_NEEDLE}`]: { body: said(X), signer: V1 } },
            [B]: { [`/whois/${Y_NEEDLE}`]: { body: said(5), signer: V2 } },
        };
        expect((await resolveCounterparty(Y_ADDR)).kind).toBe('unreachable');
        // The same member under two addresses is two answers too.
        whoisPaths = {
            [A]: { [`/whois/${Y_NEEDLE}`]: { body: said(5), signer: V1 } },
            [B]: { [`/whois/${Y_NEEDLE}`]: { body: said(5, `0x${'ee'.repeat(20)}`), signer: V2 } },
        };
        expect((await resolveCounterparty(Y_ADDR)).kind).toBe('unreachable');
    });

    it('blames nobody where no node answered at all, and marks an answer nobody vouched for', async () => {
        // Offline: no node answers; there was nothing for the validators to vouch for.
        vi.stubGlobal('fetch', vi.fn(async () => { throw new TypeError('Failed to fetch'); }));
        const offline = await resolveCounterparty(Y_ADDR);
        expect(offline).toEqual({ kind: 'unreachable', why: 'no node answered' });
        // Answers that came back unsigned are the validators' silence.
        stubNodes();
        answers(said(5), [null, null]);
        expect(await resolveCounterparty(Y_ADDR)).toMatchObject({ kind: 'unreachable', unconfirmed: true });
    });

    it('is nobody only on a confirmed "nobody"', async () => {
        answers({ member: null }, [null, null]);
        expect((await resolveCounterparty(Y_ADDR)).kind).toBe('unreachable');
        answers({ member: null }, [V1, V2]);
        expect(await resolveCounterparty(Y_ADDR)).toEqual({ kind: 'unknown' });
    });

    it('is used with the key the code carries only where the confirmed row holds that key', async () => {
        answers(said(5), [V1, V2]);
        // The address derives from this key: nothing more to ask.
        expect(await resolveCounterparty(Y_ADDR, Y_KEY)).toMatchObject({ kind: 'member', member: 5 });
        // Another key, which the validators say a DIFFERENT member holds.
        answers(said(6, null), [V1, V2], `/whois/${Z_KEY}`);
        expect(await resolveCounterparty(Y_ADDR, Z_KEY)).toEqual({ kind: 'mismatch' });
        // A rotated key the validators say this very member holds is the row's.
        answers(said(5, Y_ADDR), [V1, V2], `/whois/${Z_KEY}`);
        expect(await resolveCounterparty(Y_ADDR, Z_KEY)).toMatchObject({ kind: 'member', member: 5 });
    });

    it('is not signed for where its seller was not named by the validators', async () => {
        const plan = api.tx.sale({ seller: api.asMember(2), buyer: api.asMember(1), amount: 5, maturityEpochs: 3, sellerConfirmed: false });
        expect(await send(plan)).toBe(false);
        expect(posted).toEqual([]);
        expect(get(errorStore).map((e) => e.message).join('\n')).toContain('have not named this seller');
    });
});

/**
 * **A device with no account is not told its seller by the node's page of
 * members.** It reads that page (the node resolves an address only for an
 * authenticated caller), so the member it finds there is the reading node's
 * word, never the validators': on a network with a validator set the answer
 * is a member marked `confirmed: false`, which the purchase form will not
 * sign for.
 *
 * Mutation that bites: `resolve.ts` marks the members-page branch
 * `confirmed: true` (the case reads true).
 */
describe('the seller an account-less device finds on the page of members', () => {
    const ADDR = `0x${'ab'.repeat(20)}`;

    beforeEach(() => {
        membersList.set([{ id: 2, address: ADDR } as never]);
    });
    afterEach(() => membersList.set([]));

    it('is a member the validators did not name where a validator set is declared', async () => {
        expect(get(currentActorId)).toBeNull();
        expect(await resolveCounterparty(ADDR)).toEqual({ kind: 'member', member: 2, address: ADDR, confirmed: false });
    });

    it('is the node\'s word, and enough, where no validator set can ever confirm', async () => {
        customValidatorSet.set('');
        expect(await resolveCounterparty(ADDR)).toEqual({ kind: 'member', member: 2, address: ADDR, confirmed: true });
    });
});
