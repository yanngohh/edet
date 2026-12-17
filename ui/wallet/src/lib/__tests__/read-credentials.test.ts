/**
 * The credential a read carries, and which key it speaks for.
 *
 * The app is a client of a node it does not run, so every read is HTTP and
 * carries a credential signed for it alone (`lib/viewer.ts`). The property
 * these tests exist for was never about the transport:
 *
 *   **the needle of a lookup and the key of the caller are different things.**
 *
 * The defect: `whois` once verified `sig`/`ts` against the key being LOOKED
 * UP, so the only proof a caller could construct was over the very key it was
 * asking about. A member could resolve nobody but themself, and resolving a
 * counterparty — the first step of every purchase, vouch and admission —
 * was impossible. The shape that prevents it is the one asserted here: the
 * needle travels in the PATH, the caller in the HEADERS, and `pendingListByKey`
 * is the deliberate opposite case where they are the same key on purpose.
 *
 * A Rust test cannot see any of this; it is the client's half of the contract
 * with `crates/node/src/serve/auth.rs`.
 */
import { beforeEach, describe, expect, it, vi } from 'vitest';

import * as api from '../api';
import { derivePublicKey } from '../crypto';
import { seal, type Opener } from '../sealed';
import type { KeyProof } from '../viewer';

const CALLER = 'ca11e4'.padEnd(64, '0');
const NEEDLE = 'be11e5'.padEnd(64, '0');

/** What opens every answer here: each request is signed, so each comes back
 *  sealed (`lib/sealed.ts`), and the mock below seals to this key. */
const SECRET = new Uint8Array(32).fill(3);
const OPENER: Opener = { key: Uint8Array.from(derivePublicKey(SECRET)), secret: SECRET, chain: 'edet-test' };

const proofFor = (path: string): KeyProof => ({
    key: CALLER,
    sig: `sig-over-${path}`,
    ts: 1700000000,
    nonce: '0123456789abcdef0123456789abcdef',
    opener: OPENER,
});

/** The last fetch the read layer made. */
let calls: { url: string; headers: Record<string, string> }[] = [];

beforeEach(() => {
    calls = [];
    vi.stubGlobal(
        'fetch',
        vi.fn(async (url: string, init?: RequestInit) => {
            const headers = (init?.headers as Record<string, string>) ?? {};
            calls.push({ url, headers });
            const signed = headers['x-edet-viewer'] !== undefined || headers['x-edet-viewer-key'] !== undefined;
            const bytes = signed ? seal(OPENER.chain, OPENER.key, new TextEncoder().encode('{}')) : new TextEncoder().encode('{}');
            return {
                ok: true,
                status: 200,
                headers: new Headers(signed ? { 'x-edet-sealed': 'v1' } : {}),
                json: async () => ({}),
                arrayBuffer: async () => bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength),
            } as unknown as Response;
        }),
    );
    api.configureViewer((method, path) => ({
        headers: {
            'x-edet-viewer': '3',
            'x-edet-viewer-sig': `sig-of-member-3-over-${method}-${path}`,
            'x-edet-viewer-ts': '1700000000',
            'x-edet-viewer-nonce': '0123456789abcdef0123456789abcdef',
        },
        opener: OPENER,
    }));
});

describe('reads carry the viewer credential', () => {
    it('signs an ordinary read as the acting member, over its own path', async () => {
        await api.memberDetail('http://node', 3);
        expect(calls).toHaveLength(1);
        expect(calls[0].url).toBe('http://node/member/3');
        expect(calls[0].headers['x-edet-viewer']).toBe('3');
        expect(calls[0].headers['x-edet-viewer-sig']).toBe('sig-of-member-3-over-GET-/member/3');
        expect(calls[0].headers['Authorization']).toBeUndefined();
    });

    it('reads anonymously before unlock rather than failing', async () => {
        // Nothing to sign with yet — the pre-unlock UI reads, and must not
        // error. The node answers the anonymous view, which is a degraded
        // read, not a failure.
        api.configureViewer(() => undefined);
        await api.members('http://node');
        expect(calls[0].headers['x-edet-viewer']).toBeUndefined();
        expect(calls[0].headers['x-edet-viewer-sig']).toBeUndefined();
    });
});

describe('a lookup keeps its needle and its caller apart', () => {
    it('puts the whois needle in the path and the caller in the headers', async () => {
        const mine = proofFor(`/whois/${NEEDLE}`);

        await api.whois('http://node', NEEDLE, mine);

        expect(calls[0].url).toBe(`http://node/whois/${NEEDLE}`);
        expect(calls[0].headers['x-edet-viewer-key']).toBe(CALLER);
        // One credential per request: the explicit proof, never the acting
        // member's id beside it.
        expect(calls[0].headers['x-edet-viewer']).toBeUndefined();
        expect(calls[0].headers['x-edet-viewer-sig']).toBe(mine.sig);
        expect(calls[0].headers['x-edet-viewer-ts']).toBe('1700000000');
        // The whole point: what is asked about is not who is asking.
        expect(calls[0].headers['x-edet-viewer-key']).not.toBe(NEEDLE);
    });

    it('sends no viewer proof for a whois the caller could not sign', async () => {
        // Onboarding builds its own proof and passes it explicitly; with no
        // secret yet the lookup goes out anonymous and the node answers
        // `{"member": null}` — the truthful "not admitted yet", not an error.
        api.configureViewer(() => undefined);
        await api.whois('http://node', NEEDLE);
        expect(calls[0].headers['x-edet-viewer-key']).toBeUndefined();
        expect(calls[0].headers['x-edet-viewer']).toBeUndefined();
    });

    it('proves the SAME key it queries for the pending-by-key read', async () => {
        // The deliberate opposite of whois: this read has no member id to
        // compare against, so possession of the key IS the authorisation
        // (`serve::auth::ViewerParty`). Needle and caller coincide by design.
        const own = { key: NEEDLE, sig: 'sig-over-own-key', ts: 1700000000, nonce: '0123456789abcdef0123456789abcdef', opener: OPENER };

        await api.pendingListByKey('http://node', NEEDLE, own);

        expect(calls[0].url).toBe(`http://node/pending/key/${NEEDLE}`);
        expect(calls[0].headers['x-edet-viewer-key']).toBe(NEEDLE);
    });
});

describe('the transaction pre-flight is a read, and authenticates like one', () => {
    it('signs POST /tx/check over POST', async () => {
        // Answered anonymously the node returns the public bond quote with no
        // `ok`, and the UI reports ET-UNKNOWN for every action; signed over
        // GET the node refuses the credential.
        const tx = { tx: {}, nonce: [], not_after_epoch: 1, signers: [], signatures: [] };
        await api.checkTx('http://node', tx as never);
        expect(calls[0].url).toBe('http://node/tx/check');
        expect(calls[0].headers['x-edet-viewer-sig']).toBe('sig-of-member-3-over-POST-/tx/check');
    });
});

describe('a page of a listing is signed as that page', () => {
    /** The node verifies a credential over the request target, its query
     *  included, so each page of a walk carries a credential for that page and
     *  no other: a reader of the wire cannot re-point it.
     *
     *  Mutation that bites: sign `read`'s path without its query; the second
     *  page is signed as `/members`. */
    it('signs the second page over its own query', async () => {
        const pages = [
            { members: [{ id: 0 }], truncated: true, total: 2, next: 0 },
            { members: [{ id: 1 }], truncated: false, total: 2 },
        ];
        let served = 0;
        vi.stubGlobal(
            'fetch',
            vi.fn(async (url: string, init?: RequestInit) => {
                calls.push({ url, headers: (init?.headers as Record<string, string>) ?? {} });
                const bytes = seal(OPENER.chain, OPENER.key, new TextEncoder().encode(JSON.stringify(pages[served++])));
                return {
                    ok: true,
                    status: 200,
                    headers: new Headers({ 'x-edet-sealed': 'v1' }),
                    json: async () => ({}),
                    arrayBuffer: async () => bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength),
                } as unknown as Response;
            }),
        );
        const rows = await api.members('http://node');
        expect(rows.map((r) => r.id)).toEqual([0, 1]);
        expect(calls.map((c) => c.url)).toEqual(['http://node/members', 'http://node/members?after=0']);
        expect(calls[0].headers['x-edet-viewer-sig']).toBe('sig-of-member-3-over-GET-/members');
        expect(calls[1].headers['x-edet-viewer-sig']).toBe('sig-of-member-3-over-GET-/members?after=0');
    });
});

/**
 * **A member's own sends across a corridor are a signed, sealed read**
 * (protocol 12): the node serves `/corridor/<P>/sends/<member>` to that
 * member's credential alone and seals the answer to its key; anonymous is a
 * 404. A wallet that read it in the clear would follow no payment.
 *
 * Mutation that bites: read the sends with `readPublic` again; no credential
 * goes out and a sealed answer is not opened.
 */
describe('a member’s sends across a corridor', () => {
    it('are read as the acting member, over their own path, and opened from the sealed answer', async () => {
        const sends = [{ n: 0, status: 'lost', amount_minor: 10_000, day: 4, beneficiary: 'b9'.repeat(32) }];
        vi.stubGlobal(
            'fetch',
            vi.fn(async (url: string, init?: RequestInit) => {
                const headers = (init?.headers as Record<string, string>) ?? {};
                calls.push({ url, headers });
                if (headers['x-edet-viewer'] === undefined) {
                    return { ok: false, status: 404, headers: new Headers() } as unknown as Response;
                }
                const bytes = seal(OPENER.chain, OPENER.key, new TextEncoder().encode(JSON.stringify(sends)));
                return {
                    ok: true,
                    status: 200,
                    headers: new Headers({ 'x-edet-sealed': 'v1' }),
                    json: async () => ({}),
                    arrayBuffer: async () => bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength),
                } as unknown as Response;
            }),
        );
        const got = await api.corridorSends('http://node', 'edet-partner', 3);
        expect(got).toEqual(sends);
        expect(calls[0].url).toBe('http://node/corridor/edet-partner/sends/3');
        expect(calls[0].headers['x-edet-viewer']).toBe('3');
        expect(calls[0].headers['x-edet-viewer-sig']).toBe('sig-of-member-3-over-GET-/corridor/edet-partner/sends/3');

        // Before unlock nothing signs it, and the node's 404 is a failed read.
        api.configureViewer(() => undefined);
        await expect(api.corridorSends('http://node', 'edet-partner', 3)).rejects.toThrow('404');
    });
});
