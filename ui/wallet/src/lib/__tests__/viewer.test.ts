/**
 * The viewer credential (the paper's §Implementation): every authenticated
 * read signs its own, per request, with the secret this device holds for the
 * acting member. These tests exercise the client-side logic against a mocked
 * transport and a mocked secret ring (no live node in this environment).
 */
import { beforeEach, describe, expect, it, vi } from 'vitest';

const secrets = new Map<number, Uint8Array>();
vi.mock('../actors', () => ({
    heldSecret: (id: number) => secrets.get(id) ?? null,
}));

import { configureNodeKeys, keyProof, memberCredential, viewerAuthMessage, viewerChain, viewerNonce } from '../viewer';
import { seal, SealedAnswerError, type Opener } from '../sealed';
import * as api from '../api';
import { bytesToHex as bytesToHexLocal, derivePublicKey, hexToBytes, verifyDigest } from '../crypto';

/** An answer in the clear, as a node sends an anonymous read. */
function jsonResponse(body: unknown, ok = true, status = 200): Response {
    const bytes = new TextEncoder().encode(JSON.stringify(body));
    return {
        ok,
        status,
        headers: new Headers(),
        json: async () => body,
        arrayBuffer: async () => bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength),
    } as unknown as Response;
}

/** What an honest node answers a read signed by `opener`'s key: the body,
 *  sealed to that key. */
function sealedResponse(body: unknown, opener: Opener): Response {
    const bytes = seal(opener.chain, opener.key, new TextEncoder().encode(JSON.stringify(body)));
    return {
        ok: true,
        status: 200,
        headers: new Headers({ 'x-edet-sealed': 'v1' }),
        arrayBuffer: async () => bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength),
    } as unknown as Response;
}

beforeEach(() => {
    vi.restoreAllMocks();
    secrets.clear();
    viewerChain.set('edet-somewhere');
});

/** The body of a read: none. */
const NOTHING = new Uint8Array();

/** Does `headers` carry a signature by `secret` over `method target` and
 *  `body` (none, for a read)? */
function signedBy(
    headers: Record<string, string>,
    secret: Uint8Array,
    method: string,
    target: string,
    body: Uint8Array = NOTHING,
): boolean {
    const msg = viewerAuthMessage(
        method,
        target,
        body,
        Number(headers['x-edet-viewer-ts']),
        headers['x-edet-viewer-nonce'],
        headers['x-edet-viewer-node'] ?? '',
    );
    return verifyDigest(hexToBytes(headers['x-edet-viewer-sig']), msg, derivePublicKey(secret));
}

describe('viewerAuthMessage', () => {
    const NONCE = '0123456789abcdef0123456789abcdef';

    it('matches the node\'s exact byte shape', () => {
        const msg = new TextDecoder().decode(viewerAuthMessage('GET', '/members', NOTHING, 1000, NONCE));
        expect(msg).toBe(
            `edet-view-v5\nedet-somewhere\n\nGET /members\ne3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855\n1000\n${NONCE}`,
        );
    });

    /** A credential is bound to ONE ledger: the same read, signed on another
     *  chain, is different bytes and does not verify there. */
    it('binds the credential to its chain', () => {
        viewerChain.set('edet-a');
        const a = new TextDecoder().decode(viewerAuthMessage('GET', '/members', NOTHING, 1000, NONCE));
        viewerChain.set('edet-b');
        const b = new TextDecoder().decode(viewerAuthMessage('GET', '/members', NOTHING, 1000, NONCE));
        expect(a).not.toBe(b);
    });

    /** **The body is in the signed bytes**: the same request with another
     *  body, or with none, is another message. */
    it('binds the credential to its body, byte for byte', () => {
        const draft = new TextEncoder().encode('{"tx":{"Exit":{"member":3}}}');
        const other = new TextEncoder().encode('{"tx":{"Exit":{"member":4}}}');
        const signed = (body: Uint8Array) => new TextDecoder().decode(viewerAuthMessage('POST', '/tx/check', body, 1000, NONCE));
        expect(signed(draft)).not.toBe(signed(other));
        expect(signed(draft)).not.toBe(signed(NOTHING));
        expect(signed(draft)).toBe(signed(Uint8Array.from(draft)));
    });

    /** **The node admits each verified signature once inside its window**, and
     *  Ed25519 is deterministic — so without a fresh nonce two honest reads of
     *  one path in one second would be one credential and the node would
     *  refuse the second. */
    it('is a different message for every nonce, and the nonce is 16 random bytes', () => {
        const a = new TextDecoder().decode(viewerAuthMessage('GET', '/members', NOTHING, 1000, viewerNonce()));
        const b = new TextDecoder().decode(viewerAuthMessage('GET', '/members', NOTHING, 1000, viewerNonce()));
        expect(a).not.toBe(b);
        expect(viewerNonce()).toMatch(/^[0-9a-f]{32}$/);
        expect(viewerNonce()).not.toBe(viewerNonce());
    });
});

describe('memberCredential', () => {
    it('signs one read with the held secret, over the message the node recomputes', () => {
        const secret = new Uint8Array(32).fill(7);
        secrets.set(3, secret);
        const { headers, opener } = memberCredential(3, 'GET', '/member/3')!;
        expect(headers['x-edet-viewer']).toBe('3');
        // What opens the answer: the key that signed, its seed, the chain.
        expect(bytesToHexLocal(opener.key)).toBe(bytesToHexLocal(Uint8Array.from(derivePublicKey(secret))));
        expect(opener.chain).toBe('edet-somewhere');
        expect(Number(headers['x-edet-viewer-ts'])).toBeGreaterThan(0);
        expect(headers['x-edet-viewer-nonce']).toMatch(/^[0-9a-f]{32}$/);
        expect(signedBy(headers, secret, 'GET', '/member/3')).toBe(true);
        expect(headers).not.toHaveProperty('Authorization');
    });

    /** **A page of a listing is signed as that page.** The node verifies
     *  over the request target, its query included, so a reader of the wire
     *  cannot re-point a signed page (`?after=` rewritten under a credential
     *  that still verifies) and have this device's own read refused as a
     *  replay.
     *
     *  Mutation that bites: sign the path alone; the signature verifies over
     *  `/members` and over every other page, and the node answers 401 to every
     *  page past the first. */
    it('signs a page of a listing over its path and query', () => {
        const secret = new Uint8Array(32).fill(7);
        secrets.set(3, secret);
        const { headers } = memberCredential(3, 'GET', '/members?after=500')!;
        expect(signedBy(headers, secret, 'GET', '/members?after=500')).toBe(true);
        expect(signedBy(headers, secret, 'GET', '/members')).toBe(false);
        expect(signedBy(headers, secret, 'GET', '/members?after=1000')).toBe(false);
    });

    it('is two different credentials for two identical reads', () => {
        secrets.set(3, new Uint8Array(32).fill(7));
        const a = memberCredential(3, 'GET', '/params')!.headers;
        const b = memberCredential(3, 'GET', '/params')!.headers;
        expect(a['x-edet-viewer-sig']).not.toBe(b['x-edet-viewer-sig']);
    });

    /** A request with a body is signed over that body, and over no other. */
    it('signs a body when it is handed one, and a read over none', () => {
        const secret = new Uint8Array(32).fill(7);
        secrets.set(3, secret);
        const draft = new TextEncoder().encode('{"tx":{"Exit":{"member":3}}}');
        const { headers } = memberCredential(3, 'POST', '/tx/check', draft)!;
        expect(signedBy(headers, secret, 'POST', '/tx/check', draft)).toBe(true);
        expect(signedBy(headers, secret, 'POST', '/tx/check')).toBe(false);
        const read = memberCredential(3, 'GET', '/params')!.headers;
        expect(signedBy(read, secret, 'GET', '/params')).toBe(true);
    });

    it('signs nothing without the secret, or before a chain is confirmed', () => {
        expect(memberCredential(42, 'GET', '/params')).toBeUndefined();
        secrets.set(3, new Uint8Array(32).fill(7));
        viewerChain.set('');
        expect(memberCredential(3, 'GET', '/params')).toBeUndefined();
    });
});

describe('lib/api read-path integration', () => {
    /** **Every read signs its own credential.** No token rides on it, so
     *  there is nothing a reader of the wire can carry to another read.
     *
     *  Mutation that bites: sign once and reuse the headers; the two reads
     *  below carry one signature and the node refuses the second. */
    it('signs each read with the acting member, freshly every time', async () => {
        const secret = new Uint8Array(32).fill(7);
        secrets.set(3, secret);
        const opener = memberCredential(3, 'GET', '/params')!.opener;
        const fetchMock = vi.fn(async () => sealedResponse({ dust: 0.01 }, opener));
        vi.stubGlobal('fetch', fetchMock);
        api.configureViewer((method, path) => memberCredential(3, method, path));

        expect(await api.params('http://node.test')).toEqual({ dust: 0.01 });
        await api.params('http://node.test');

        const calls = fetchMock.mock.calls as unknown as [string, RequestInit][];
        const first = calls[0][1].headers as Record<string, string>;
        const second = calls[1][1].headers as Record<string, string>;
        expect(signedBy(first, secret, 'GET', '/params')).toBe(true);
        expect(signedBy(second, secret, 'GET', '/params')).toBe(true);
        expect(first['x-edet-viewer-sig']).not.toBe(second['x-edet-viewer-sig']);
        expect(first.Authorization).toBeUndefined();
    });

    it('reads anonymously before unlock rather than failing', async () => {
        const fetchMock = vi.fn().mockResolvedValue(jsonResponse({ dust: 0.01 }));
        vi.stubGlobal('fetch', fetchMock);
        api.configureViewer(() => undefined);

        await api.params('http://node.test');
        const headers = fetchMock.mock.calls[0][1].headers as Record<string, string>;
        expect(headers['x-edet-viewer']).toBeUndefined();
        expect(headers['x-edet-attest-nonce']).toMatch(/^[0-9a-f]{32}$/);
    });

    /** A refused credential is a failed read: there is no token to re-mint and
     *  so nothing to retry with. */
    it('throws on a refused credential, once', async () => {
        secrets.set(3, new Uint8Array(32).fill(7));
        const fetchMock = vi.fn().mockResolvedValue(jsonResponse(null, false, 401));
        vi.stubGlobal('fetch', fetchMock);
        api.configureViewer((method, path) => memberCredential(3, method, path));
        await expect(api.params('http://node.test')).rejects.toThrow();
        expect(fetchMock).toHaveBeenCalledTimes(1);
    });

    /** **A signed read answered in the clear is no answer**: the node has put
     *  the member's figures on the wire, and an answer this device cannot
     *  open is not one to show. Both throw, and the node takes a strike.
     *
     *  Mutation that bites: in `answerJson`, read the clear body whenever the
     *  header is missing; the first read below resolves to the figures. */
    it('refuses a signed read answered in the clear, and one sealed to somebody else, and strikes the node', async () => {
        secrets.set(3, new Uint8Array(32).fill(7));
        secrets.set(4, new Uint8Array(32).fill(8));
        const faults: string[] = [];
        api.onSealedFault((base, path, fault) => faults.push(`${base}${path} ${fault}`));
        api.configureViewer((method, path) => memberCredential(3, method, path));

        vi.stubGlobal('fetch', vi.fn().mockResolvedValue(jsonResponse({ dust: 0.01 })));
        await expect(api.params('http://node.test')).rejects.toBeInstanceOf(SealedAnswerError);

        const someoneElse = memberCredential(4, 'GET', '/params')!.opener;
        vi.stubGlobal('fetch', vi.fn(async () => sealedResponse({ dust: 0.01 }, someoneElse)));
        await expect(api.params('http://node.test')).rejects.toBeInstanceOf(SealedAnswerError);

        expect(faults).toEqual(['http://node.test/params unsealed', 'http://node.test/params not-mine']);
        api.onSealedFault(() => {});
    });
});

describe('a credential names the node it is for', () => {
    const A = 'http://node-a.test';
    const B = 'http://node-b.test';
    const KEY_A = bytesToHexLocal(Uint8Array.from(derivePublicKey(new Uint8Array(32).fill(5))));
    const secret = new Uint8Array(32).fill(7);

    beforeEach(() => {
        secrets.set(3, secret);
        configureNodeKeys((base, chain) => api.attestedNodeKey(base, chain));
        api.noteAttestation(A, KEY_A, 'edet-somewhere');
    });

    /** **A credential captured on the way to node A is not good at node B.**
     *  Each node keeps its own replay cache, so one that named no node would be
     *  fresh at every other validator for its window. The node line is inside
     *  the signature: it cannot be taken off or renamed on the wire.
     *
     *  Mutation that bites: sign `memberCredential` with an empty node line, or
     *  leave `base` out of `api.read`'s `signAs`; the credential below carries
     *  no node and verifies at B. */
    it('signs a read for the node that attested from that URL, and for no other', async () => {
        const opener = memberCredential(3, 'GET', '/params')!.opener;
        const fetchMock = vi.fn(async () => sealedResponse({ dust: 0.01 }, opener));
        vi.stubGlobal('fetch', fetchMock);
        api.configureViewer((method, path, body, base) => memberCredential(3, method, path, body, base));

        await api.params(A);
        await api.params(B);

        const calls = fetchMock.mock.calls as unknown as [string, RequestInit][];
        const toA = calls[0][1].headers as Record<string, string>;
        const toB = calls[1][1].headers as Record<string, string>;
        expect(toA['x-edet-viewer-node']).toBe(KEY_A);
        expect(signedBy(toA, secret, 'GET', '/params')).toBe(true);
        expect(signedBy({ ...toA, 'x-edet-viewer-node': '' }, secret, 'GET', '/params')).toBe(false);
        expect(signedBy({ ...toA, 'x-edet-viewer-node': 'b2'.repeat(32) }, secret, 'GET', '/params')).toBe(false);
        // A URL no key of the set has attested from is signed with the line empty.
        expect(toB['x-edet-viewer-node']).toBeUndefined();
        expect(signedBy(toB, secret, 'GET', '/params')).toBe(true);
    });

    it('binds a key proof the same way, and a key attested on another chain binds nothing', () => {
        const key = Uint8Array.from(derivePublicKey(secret));
        const bound = keyProof(key, secret, 'GET', '/whois/abc', 1700000000, A)!;
        expect(bound.node).toBe(KEY_A);
        expect(verifyDigest(hexToBytes(bound.sig), viewerAuthMessage('GET', '/whois/abc', NOTHING, 1700000000, bound.nonce, KEY_A), key)).toBe(true);
        expect(verifyDigest(hexToBytes(bound.sig), viewerAuthMessage('GET', '/whois/abc', NOTHING, 1700000000, bound.nonce), key)).toBe(false);
        expect(keyProof(key, secret, 'GET', '/whois/abc', 1700000000, B)!.node).toBe('');
        expect(keyProof(key, secret, 'GET', '/whois/abc', 1700000000)!.node).toBe('');
        // The key that attested on another chain is not this chain's node.
        viewerChain.set('edet-elsewhere');
        expect(keyProof(key, secret, 'GET', '/whois/abc', 1700000000, A)!.node).toBe('');
    });

    it('signs a dry run for the node it goes to, the fallback included', async () => {
        const opener = memberCredential(3, 'GET', '/params')!.opener;
        const fetchMock = vi.fn(async () => sealedResponse({ ok: true }, opener));
        vi.stubGlobal('fetch', fetchMock);
        api.configureViewer((method, path, body, base) => memberCredential(3, method, path, body, base));
        await api.checkTx(A, { tx: { Exit: { member: 3 } }, nonce: Array(16).fill(1), not_after_epoch: 30, signers: [], signatures: [] } as never);
        const [, init] = fetchMock.mock.calls[0] as unknown as [string, RequestInit];
        expect((init.headers as Record<string, string>)['x-edet-viewer-node']).toBe(KEY_A);
    });
});

describe('a dry run signs the body it sends', () => {
    const DRAFT = { tx: { Exit: { member: 3 } }, nonce: Array(16).fill(1), not_after_epoch: 30, signers: [], signatures: [] };

    /** Sign as member 3, answer every post sealed back to it, and hand back
     *  what went out. */
    function setUp(): { secret: Uint8Array; sent: () => { headers: Record<string, string>; body: Uint8Array } } {
        const secret = new Uint8Array(32).fill(7);
        secrets.set(3, secret);
        const opener = memberCredential(3, 'GET', '/params')!.opener;
        const fetchMock = vi.fn(async () => sealedResponse({ ok: true }, opener));
        vi.stubGlobal('fetch', fetchMock);
        api.configureViewer((method, path, body) => memberCredential(3, method, path, body));
        return {
            secret,
            sent: () => {
                const [, init] = fetchMock.mock.calls[0] as unknown as [string, RequestInit];
                const body = typeof init.body === 'string' ? new TextEncoder().encode(init.body) : (init.body as Uint8Array);
                return { headers: init.headers as Record<string, string>, body };
            },
        };
    }

    /** **The credential covers the bytes on the wire.** The node digests the
     *  body as it arrives, so a credential over the method and path alone let
     *  a hop put another draft under it and spend this device's dry run.
     *
     *  Mutation that bites: sign `checkTx` over no body (`signAs("POST",
     *  "/tx/check")`); the posted draft no longer verifies. */
    it('signs a draft posted in the clear over the JSON it posts, and no other', async () => {
        const { secret, sent } = setUp();
        expect(await api.checkTx('http://clear-check.test', DRAFT as never)).toEqual({ ok: true });
        const { headers, body } = sent();
        expect(headers['x-edet-sealed']).toBeUndefined();
        expect(signedBy(headers, secret, 'POST', '/tx/check', body)).toBe(true);
        expect(signedBy(headers, secret, 'POST', '/tx/check')).toBe(false);
        const other = new TextEncoder().encode(JSON.stringify({ ...DRAFT, tx: { Exit: { member: 4 } } }));
        expect(signedBy(headers, secret, 'POST', '/tx/check', other)).toBe(false);
    });

    /** **Sealed, it signs the envelope, not the draft inside**: the envelope is
     *  what crosses the wire and what the node digests before it opens it.
     *
     *  Mutation that bites: sign the JSON before `sealedBody` seals it; the
     *  credential verifies over the draft and the node refuses it. */
    it('signs a sealed draft over the envelope it posts', async () => {
        const consensus = new Uint8Array(32).fill(5);
        const consensusKey = Uint8Array.from(derivePublicKey(consensus));
        api.noteAttestation('http://sealed-check.test', bytesToHexLocal(consensusKey), 'edet-somewhere');
        const { secret, sent } = setUp();
        await api.checkTx('http://sealed-check.test', DRAFT as never);
        const { headers, body } = sent();
        expect(headers['x-edet-sealed']).toBe('v1');
        expect(signedBy(headers, secret, 'POST', '/tx/check', body)).toBe(true);
        expect(signedBy(headers, secret, 'POST', '/tx/check', new TextEncoder().encode(JSON.stringify(DRAFT)))).toBe(false);
    });
});
