/**
 * **A submission is not posted in the clear to a declared node of a network
 * that has a validator set.**
 *
 * The hole: `api/transport.ts::sealTargets` was filled only by a read whose attestation
 * a key of the USABLE set signed, so a man in the middle who stripped
 * `x-edet-attest` off a node's reads — no strike, since public reads come back
 * in the clear by design — left every `/tx`, `/pending/sign`,
 * `/pending/decline` and `/tx/check` body of the session in the clear, a
 * purchase's amount included; and a fresh wallet posted in the clear for the
 * round and a half before its first `/network` round adopted the set, since
 * that round's own answers were read before the set was known and counted
 * nothing.
 *
 * Mutations that bite: let `node.ts`'s `ClearPolicy.refuses` answer false
 * (the stripped node is posted the body in the clear); drop the seeding in
 * `pollPeers` (the fresh wallet's first submission is refused, its round
 * having counted nothing); drop the attest round in `api/transport.ts::postSealed` (the
 * same, refused without being asked); drop `ClearPolicy.fallback` (a follower
 * reading node refuses every submission while a validator's node stands
 * beside it); let `submittableElsewhere` take a node no key attested from or
 * one this device stopped reading from.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import * as api from '../api';
import { attestDigest, setFingerprint } from '../attest';
import { bytesToHex, derivePublicKey, hexToBytes, signDigest } from '../crypto';
import { customChainId, customNodeUrl, customValidatorSet, distrustedNodes, networkId, submittableElsewhere } from '../node';
import { openSealed } from '../sealed';
import { knownSet } from '../vouch';
import { viewerChain } from '../viewer';

const CHAIN = 'edet-test';
const CONSENSUS = new Uint8Array(32).fill(5);
const CONSENSUS_KEY = Uint8Array.from(derivePublicKey(CONSENSUS));
const SET = [{ key: bytesToHex(CONSENSUS_KEY), power: 1 }];
const FINGERPRINT = setFingerprint(SET);
const ENVELOPE = { tx: { Exit: { member: 1 } }, nonce: Array(16).fill(1), not_after_epoch: 30, signers: [], signatures: [] };

let posted: { url: string; headers: Record<string, string>; body: unknown }[] = [];
let NODE = '';
let run = 0;

/** `/network` as the node serves it, attested when `signer` is given. */
function network(nonce: Uint8Array, signer: Uint8Array | null): Response {
    const bytes = new TextEncoder().encode(JSON.stringify({ chain_id: CHAIN, height: 9, state_hash: 'aa', epoch: 1, validator_set: SET }));
    const headers = new Headers();
    if (signer) {
        const key = bytesToHex(Uint8Array.from(derivePublicKey(signer)));
        const sig = bytesToHex(Uint8Array.from(signDigest(attestDigest(CHAIN, 9, 'GET', '/network', nonce, bytes), signer)));
        headers.set('x-edet-attest', `9.${key}.${sig}`);
    }
    return {
        ok: true,
        status: 200,
        headers,
        arrayBuffer: async () => bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength),
    } as unknown as Response;
}

function stub(signer: Uint8Array | null): void {
    vi.stubGlobal(
        'fetch',
        vi.fn(async (url: string, init?: RequestInit) => {
            const headers = (init?.headers ?? {}) as Record<string, string>;
            if (url.endsWith('/network')) return network(hexToBytes(headers['x-edet-attest-nonce']), signer);
            posted.push({ url, headers, body: init?.body });
            return { ok: true, status: 200, headers: new Headers(), json: async () => ({ queued: true }) } as unknown as Response;
        }),
    );
}

beforeEach(() => {
    posted = [];
    NODE = `http://declared-${++run}.test`;
    networkId.set('custom');
    customNodeUrl.set(NODE);
    customChainId.set(CHAIN);
    customValidatorSet.set(FINGERPRINT);
    viewerChain.set(CHAIN);
});

afterEach(() => vi.unstubAllGlobals());

describe('a submission to a declared node', () => {
    it('is held, not posted in the clear, while a usable set stands and the node has not attested', async () => {
        knownSet.set({ chain: CHAIN, fingerprint: FINGERPRINT, set: SET, confirmedAt: Date.now(), anchor: FINGERPRINT });
        // Somebody on the path strips every attestation off this node.
        stub(null);
        await expect(api.submitTx(NODE, ENVELOPE as never)).rejects.toBeInstanceOf(api.NotAttestedError);
        await expect(
            api.pendingDecline(NODE, { digest: 'ab'.repeat(32), signer: Array(32).fill(1), signature: Array(64).fill(2) }),
        ).rejects.toBeInstanceOf(api.NotAttestedError);
        expect(posted).toEqual([]);
    });

    it('is sealed in a fresh wallet\'s first seconds, by the same round that adopts the set', async () => {
        // Nothing known yet: the declaration names a fingerprint, and the
        // first `/network` round has not come back.
        knownSet.set(null);
        stub(CONSENSUS);
        await api.submitTx(NODE, ENVELOPE as never);
        expect(posted).toHaveLength(1);
        expect(posted[0].headers['x-edet-sealed']).toBe('v1');
        const opened = openSealed(posted[0].body as Uint8Array, { key: CONSENSUS_KEY, secret: CONSENSUS, chain: CHAIN });
        expect(JSON.parse(new TextDecoder().decode(opened))).toEqual(ENVELOPE);
    });

    it('still goes in the clear to a URL that is not one of the network\'s, and on a network with no set', async () => {
        knownSet.set({ chain: CHAIN, fingerprint: FINGERPRINT, set: SET, confirmedAt: Date.now(), anchor: FINGERPRINT });
        stub(null);
        await api.submitTx('http://follower.test', ENVELOPE as never);
        // A custom network typed with no fingerprint has nothing to seal to, ever.
        customValidatorSet.set('');
        knownSet.set(null);
        await api.submitTx(NODE, ENVELOPE as never);
        expect(posted).toHaveLength(2);
        for (const sent of posted) expect(typeof sent.body).toBe('string');
    });
});

/**
 * **A reading node that never attests is not the end of a submission.** A
 * follower holds no validator's key, so nothing it serves is attested and
 * every submission to it was refused while a usable set stood, though a
 * validator's node stood declared beside it. The body now goes sealed to a
 * declared node a key of the set HAS attested from, the member told which,
 * and is refused only where none has.
 */
describe('a submission whose reading node never attests', () => {
    let VALIDATOR = '';
    let told: string[][] = [];

    /** The follower's reads come back unsigned; the validator's node signs its own. */
    function stubTwo(validatorSigns: boolean): void {
        vi.stubGlobal(
            'fetch',
            vi.fn(async (url: string, init?: RequestInit) => {
                const headers = (init?.headers ?? {}) as Record<string, string>;
                if (url.endsWith('/network')) {
                    const signer = url.startsWith(VALIDATOR) && validatorSigns ? CONSENSUS : null;
                    return network(hexToBytes(headers['x-edet-attest-nonce']), signer);
                }
                posted.push({ url, headers, body: init?.body });
                return { ok: true, status: 200, headers: new Headers(), json: async () => ({ queued: true }) } as unknown as Response;
            }),
        );
    }

    beforeEach(() => {
        VALIDATOR = `http://validator-${run}.test`;
        customNodeUrl.set(`${NODE} ${VALIDATOR}`);
        knownSet.set({ chain: CHAIN, fingerprint: FINGERPRINT, set: SET, confirmedAt: Date.now(), anchor: FINGERPRINT });
        distrustedNodes.set([]);
        told = [];
        api.onSubmittedElsewhere((asked, used, path) => told.push([asked, used, path]));
    });

    it('goes sealed to a declared node a key of the set attested from, and says which', async () => {
        stubTwo(true);
        await api.submitTx(NODE, ENVELOPE as never);
        expect(posted).toHaveLength(1);
        expect(posted[0].url).toBe(`${VALIDATOR}/tx`);
        expect(posted[0].headers['x-edet-sealed']).toBe('v1');
        const opened = openSealed(posted[0].body as Uint8Array, { key: CONSENSUS_KEY, secret: CONSENSUS, chain: CHAIN });
        expect(JSON.parse(new TextDecoder().decode(opened))).toEqual(ENVELOPE);
        expect(told).toEqual([[NODE, VALIDATOR, '/tx']]);
    });

    it('is refused only where no declared node has attested', async () => {
        stubTwo(false);
        await expect(api.submitTx(NODE, ENVELOPE as never)).rejects.toBeInstanceOf(api.NotAttestedError);
        expect(posted).toEqual([]);
        expect(told).toEqual([]);
    });

    it('never goes to a node this device has stopped reading from', async () => {
        stubTwo(true);
        distrustedNodes.set([{ url: VALIDATOR, at: Date.now(), path: '/network' }]);
        await expect(api.submitTx(NODE, ENVELOPE as never)).rejects.toBeInstanceOf(api.NotAttestedError);
        expect(posted).toEqual([]);
        expect(submittableElsewhere(NODE)).toBeNull();
    });
});
