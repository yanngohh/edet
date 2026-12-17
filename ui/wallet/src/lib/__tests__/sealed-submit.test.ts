/**
 * **A submission travels sealed to the validator whose node it is posted to.**
 *
 * A purchase carries its amount, and the wallet posts it to a node it does not
 * run. So it seals the body to the consensus key that attested its last read
 * from that URL, a key of the validator set it knows (`api/transport.ts::sealedBody`,
 * fed by `vouch.ts::vouchedGet`), and the node's key ring opens it
 * (`crates/node/src/serve/http.rs::SealedJson`). A URL that never attested —
 * a node with no consensus power — is posted to in the clear: transit sealing
 * of a submission holds against validators' nodes.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import * as api from '../api';
import { attestDigest, setFingerprint } from '../attest';
import { bytesToHex, derivePublicKey, hexToBytes, signDigest } from '../crypto';
import { openSealed } from '../sealed';
import { knownSet, vouchedGet } from '../vouch';

const CHAIN = 'edet-test';
const CONSENSUS = new Uint8Array(32).fill(5);
const CONSENSUS_KEY = Uint8Array.from(derivePublicKey(CONSENSUS));
const SET = [{ key: bytesToHex(CONSENSUS_KEY), power: 1 }];
const ENVELOPE = { tx: { Exit: { member: 1 } }, nonce: Array(16).fill(1), not_after_epoch: 30, signers: [], signatures: [] };

/** Every request the wallet made, as it went out. */
let posted: { url: string; headers: Record<string, string>; body: unknown }[] = [];

/** A `/network` answer from `NODE`, attested by `signer`. */
function attested(signer: Uint8Array, nonce: Uint8Array): Response {
    const bytes = new TextEncoder().encode(JSON.stringify({ chain_id: CHAIN }));
    const key = bytesToHex(Uint8Array.from(derivePublicKey(signer)));
    const sig = bytesToHex(Uint8Array.from(signDigest(attestDigest(CHAIN, 9, 'GET', '/network', nonce, bytes), signer)));
    return {
        ok: true,
        status: 200,
        headers: new Headers({ 'x-edet-attest': `9.${key}.${sig}` }),
        arrayBuffer: async () => bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength),
    } as unknown as Response;
}

/** A fresh URL per test: what a URL attested is kept for the life of the page. */
let NODE = '';
let run = 0;

beforeEach(() => {
    posted = [];
    NODE = `http://validator-${++run}.test`;
    knownSet.set({ chain: CHAIN, fingerprint: setFingerprint(SET), set: SET, confirmedAt: Date.now(), anchor: null });
});

afterEach(() => vi.unstubAllGlobals());

function stub(signer: Uint8Array) {
    vi.stubGlobal(
        'fetch',
        vi.fn(async (url: string, init?: RequestInit) => {
            const headers = (init?.headers ?? {}) as Record<string, string>;
            if (url.endsWith('/network')) return attested(signer, hexToBytes(headers['x-edet-attest-nonce']));
            posted.push({ url, headers, body: init?.body });
            return { ok: true, status: 200, headers: new Headers(), json: async () => ({ queued: true }) } as unknown as Response;
        }),
    );
}

describe('a submission', () => {
    /** Mutation that bites: send the JSON whatever `sealTargets` holds; the
     *  body below goes out in the clear. */
    it('is sealed to the key that attested the last read from that node, and opens there to the envelope', async () => {
        stub(CONSENSUS);
        await vouchedGet(NODE, '/network', CHAIN);
        await api.submitTx(NODE, ENVELOPE as never);
        const sent = posted[0];
        expect(sent.headers['x-edet-sealed']).toBe('v1');
        const opened = openSealed(sent.body as Uint8Array, { key: CONSENSUS_KEY, secret: CONSENSUS, chain: CHAIN });
        expect(JSON.parse(new TextDecoder().decode(opened))).toEqual(ENVELOPE);
        expect(new TextDecoder().decode(sent.body as Uint8Array)).not.toContain('Exit');
    });

    /** **A submission's length says its size class**: a small envelope and a
     *  larger one weigh the same on the wire, and the node reads either as the
     *  document it is (trailing spaces are no part of JSON).
     *
     *  Mutation that bites: seal the bare JSON in `sealedBody`; the two
     *  envelopes differ in length. */
    it('is padded: a small envelope and a larger one are as long as each other on the wire', async () => {
        stub(CONSENSUS);
        await vouchedGet(NODE, '/network', CHAIN);
        const larger = { ...ENVELOPE, tx: { Sale: { seller: { Member: 1 }, buyer: { Member: 0 }, amount: 30, maturity_epochs: 30, arb: null } }, signers: [Array(32).fill(1)], signatures: [Array(64).fill(3)] };
        await api.submitTx(NODE, ENVELOPE as never);
        await api.submitTx(NODE, larger as never);
        const [small, big] = posted.map((p) => p.body as Uint8Array);
        expect(small.length).toBe(big.length);
        const opened = openSealed(small, { key: CONSENSUS_KEY, secret: CONSENSUS, chain: CHAIN });
        expect(opened.length).toBe(512);
        expect(JSON.parse(new TextDecoder().decode(opened))).toEqual(ENVELOPE);
    });

    it('goes in the clear to a node that never attested, or whose signer is outside the known set', async () => {
        stub(new Uint8Array(32).fill(6));
        await vouchedGet(NODE, '/network', CHAIN);
        await api.pendingDecline(NODE, { digest: 'ab'.repeat(32), signer: Array(32).fill(1), signature: Array(64).fill(2) });
        await api.submitTx('http://follower.test', ENVELOPE as never);
        for (const sent of posted) {
            expect(sent.headers['x-edet-sealed']).toBeUndefined();
            expect(typeof sent.body).toBe('string');
        }
    });

    /** **An unsigned answer moves nothing**: whoever strips the attestation
     *  off a read, or signs it with a key the wallet does not count, does not
     *  turn the next submission back into the clear. Another key of the set
     *  attesting from the same URL is what replaces the one held.
     *
     *  Mutation that bites: forget the key on an unvouched read; the
     *  submission after the stripped read goes out in the clear. */
    it('keeps sealing to the key that attested when a later answer comes back unsigned', async () => {
        stub(CONSENSUS);
        await vouchedGet(NODE, '/network', CHAIN);
        stub(new Uint8Array(32).fill(6));
        await vouchedGet(NODE, '/network', CHAIN);
        await api.submitTx(NODE, ENVELOPE as never);
        expect(posted[0].headers['x-edet-sealed']).toBe('v1');
        expect(() => openSealed(posted[0].body as Uint8Array, { key: CONSENSUS_KEY, secret: CONSENSUS, chain: CHAIN })).not.toThrow();

        // A rotation: the set now names a new key, which attests from the URL.
        const rotated = new Uint8Array(32).fill(7);
        const rotatedKey = Uint8Array.from(derivePublicKey(rotated));
        const set = [{ key: bytesToHex(rotatedKey), power: 1 }];
        knownSet.set({ chain: CHAIN, fingerprint: setFingerprint(set), set, confirmedAt: Date.now(), anchor: null });
        stub(rotated);
        await vouchedGet(NODE, '/network', CHAIN);
        await api.submitTx(NODE, ENVELOPE as never);
        expect(() => openSealed(posted[1].body as Uint8Array, { key: rotatedKey, secret: rotated, chain: CHAIN })).not.toThrow();
    });
});
