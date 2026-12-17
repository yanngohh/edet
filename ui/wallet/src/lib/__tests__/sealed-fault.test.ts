/**
 * **An answer that will not open counts against its node only where a
 * validator signed it.**
 *
 * The hole: a sealing fault on a plain read — a signed read answered in the
 * clear, an envelope to another key — struck the node, and three strikes ten
 * seconds apart persisted it as contradicted. Sealing is confidentiality,
 * never integrity, and the attestation signs the body and not the
 * `x-edet-sealed` header, so anybody on a plain-HTTP path could forge every
 * one of those faults (drop the header, re-address the envelope) and strike an
 * honest node off the device for good.
 *
 * Mutations that bite: count an unattested fault as a strike in
 * `node.ts::answerFault` (the honest node ends up distrusted); route an
 * attested answer by the header in `api/transport.ts::answerBody` (a stripped header on
 * an honest envelope strikes its node); drop the judge in
 * `node.ts::configureAttestation` (an attested clear answer to a signed read is
 * never the node's).
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { get } from 'svelte/store';

import * as api from '../api';
import { attestDigest, setFingerprint } from '../attest';
import { bytesToHex, derivePublicKey, signDigest } from '../crypto';
import {
    SIDELINE_FIRST_MS,
    STRIKE_GAP_MS,
    STRIKES,
    activeBase,
    answerFault,
    customNodeUrl,
    distrustedNodes,
    networkId,
    pruneSidelined,
    resetSidelineForTests,
} from '../node';
import { sealWith } from '../sealed';
import { knownSet } from '../vouch';
import { keyProof, viewerChain } from '../viewer';

const CHAIN = 'edet-test';
const A = 'http://a.test';
const B = 'http://b.test';
const CONSENSUS = new Uint8Array(32).fill(5);
const CONSENSUS_HEX = bytesToHex(Uint8Array.from(derivePublicKey(CONSENSUS)));
const SET = [{ key: CONSENSUS_HEX, power: 1 }];
/** The newcomer whose key proof signs the read. */
const MINE = new Uint8Array(32).fill(9);
const MINE_KEY = derivePublicKey(MINE);
const MINE_HEX = bytesToHex(Uint8Array.from(MINE_KEY));
const PATH = `/whois/${MINE_HEX}`;

/** An answer to the whois read: `body` as bytes, attested by `signer` unless null. */
function answer(body: Uint8Array, nonceHex: string, opts: { signer?: Uint8Array | null; sealedHeader?: boolean }): Response {
    const headers = new Headers();
    if (opts.sealedHeader) headers.set('x-edet-sealed', 'v1');
    if (opts.signer) {
        const nonce = Uint8Array.from(nonceHex.match(/../g)!.map((h) => parseInt(h, 16)));
        const key = bytesToHex(Uint8Array.from(derivePublicKey(opts.signer)));
        const sig = bytesToHex(Uint8Array.from(signDigest(attestDigest(CHAIN, 9, 'GET', PATH, nonce, body), opts.signer)));
        headers.set('x-edet-attest', `9.${key}.${sig}`);
    }
    return {
        ok: true,
        status: 200,
        headers,
        json: async () => JSON.parse(new TextDecoder().decode(body)),
        arrayBuffer: async () => body.buffer.slice(body.byteOffset, body.byteOffset + body.byteLength),
    } as unknown as Response;
}

const faults: { url: string; fault: string; attested: boolean }[] = [];

beforeEach(() => {
    faults.length = 0;
    networkId.set('custom');
    customNodeUrl.set(`${A}\n${B}`);
    distrustedNodes.set([]);
    resetSidelineForTests();
    viewerChain.set(CHAIN);
    knownSet.set({ chain: CHAIN, fingerprint: setFingerprint(SET), set: SET, confirmedAt: Date.now(), anchor: null });
    api.onSealedFault((url, _path, fault, attested) => faults.push({ url, fault, attested }));
});

afterEach(() => vi.unstubAllGlobals());

function serve(make: (nonceHex: string) => Response): void {
    vi.stubGlobal(
        'fetch',
        vi.fn(async (_url: string, init?: RequestInit) => make(((init?.headers ?? {}) as Record<string, string>)['x-edet-attest-nonce'])),
    );
}

async function whois(): Promise<unknown> {
    return api.whois(A, MINE_HEX, keyProof(MINE_KEY, MINE, 'GET', PATH));
}

describe('an answer that will not open', () => {
    const clear = new TextEncoder().encode(JSON.stringify({ member: 4 }));

    it('is a transport fault when nobody the wallet counts signed it', async () => {
        serve((nonce) => answer(clear, nonce, { signer: null }));
        await expect(whois()).rejects.toThrow();
        expect(faults).toEqual([{ url: A, fault: 'unsealed', attested: false }]);
    });

    it('is a transport fault when a key outside the known set signed it', async () => {
        serve((nonce) => answer(clear, nonce, { signer: new Uint8Array(32).fill(6) }));
        await expect(whois()).rejects.toThrow();
        expect(faults).toEqual([{ url: A, fault: 'unsealed', attested: false }]);
    });

    it('is the node\'s own when a key of the known set signed the clear answer to a signed read', async () => {
        serve((nonce) => answer(clear, nonce, { signer: CONSENSUS }));
        await expect(whois()).rejects.toThrow();
        expect(faults).toEqual([{ url: A, fault: 'unsealed', attested: true }]);
    });

    /** The header is not what the validator signed: an honest envelope whose
     *  header the path dropped opens, and blames nobody. */
    it('opens when a validator signed an envelope whose header was stripped on the way', async () => {
        const envelope = sealWith(
            CHAIN,
            Uint8Array.from(MINE_KEY),
            new TextEncoder().encode(JSON.stringify({ member: 4 })),
            new Uint8Array(32).fill(3),
            new Uint8Array(24).fill(4),
        );
        serve((nonce) => answer(envelope, nonce, { signer: CONSENSUS, sealedHeader: false }));
        expect(await whois()).toEqual({ member: 4 });
        expect(faults).toEqual([]);
    });
});

describe('what a fault costs the node', () => {
    beforeEach(() => {
        networkId.set('custom');
        customNodeUrl.set(`${A}\n${B}`);
    });

    it('never distrusts it on faults nobody signed, however many and however spread', () => {
        const t0 = Date.now();
        for (let i = 0; i < STRIKES * 3; i++) expect(answerFault(A, PATH, false, t0 + i * STRIKE_GAP_MS)).toBe('sidelined');
        expect(get(distrustedNodes)).toEqual([]);
    });

    it('sidelines it for the session, and the sidelining runs out', () => {
        const t0 = Date.now();
        expect(get(activeBase)).toBe(A);
        answerFault(A, PATH, false, t0);
        expect(get(activeBase)).toBe(B);
        pruneSidelined(t0 + SIDELINE_FIRST_MS + 1);
        expect(get(activeBase)).toBe(A);
        expect(window.localStorage.getItem('edet-distrusted-nodes')).toBe('[]');
    });

    it('distrusts it at the third signed strike spread over time, as before', () => {
        const t0 = Date.now();
        expect(answerFault(B, PATH, true, t0)).toBe('struck');
        expect(answerFault(B, PATH, true, t0 + STRIKE_GAP_MS)).toBe('struck');
        expect(answerFault(B, PATH, true, t0 + 2 * STRIKE_GAP_MS)).toBe('distrusted');
        expect(get(distrustedNodes).map((d) => d.url)).toEqual([B]);
    });
});
