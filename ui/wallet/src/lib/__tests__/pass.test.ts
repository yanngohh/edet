/**
 * **The pass, read and judged on the device**, pinned against the node's own
 * encoding and verifier by generated vectors (`crates/node/examples/
 * attest_fixture.rs pass`, `just attest-fixture-check`): every field of a
 * pass the node writes parses back to the same figures, every byte string
 * `Pass::from_bytes` refuses the wallet refuses for the same reason, and a
 * signature `pass::verify` refuses the wallet refuses too. Then the parts the
 * node has no half of: more than a third of the power on the same bytes, the
 * passes gathered from several nodes, and the count a device keeps across a
 * restart.
 *
 * Mutations that bite: read an integer big-endian, or as a double; drop the
 * chain id's length prefix; let keys out of order through; accept a key of
 * small order; count a validator twice, or one outside the set; keep a pass
 * a third of the power signed; count a promise past its cover window; start
 * a stretch below the pass's top or past its ceiling.
 *
 * **The pass follows the member's own figures**: read again, while a node
 * answers, once a trade booked online moves the count's top or the ceiling
 * the poll reads for the member, once for each move, and no sooner than
 * `PASS_RETRY_MS` after a read that kept no pass.
 *
 * Mutations that bite: leave the figures out of `refreshPass`'s due (the pass
 * waits `PASS_REFRESH_MS`); ask again on every poll while the validators lag
 * the figures; read the figures of another identity; drop the backoff.
 */
import { beforeEach, describe, expect, it, vi } from 'vitest';

const { readElsewhere } = vi.hoisted(() => ({
    readElsewhere: vi.fn(async (..._a: unknown[]): Promise<unknown> => {
        throw new Error('no node');
    }),
}));

vi.mock('../api', async () => {
    const actual = await vi.importActual<typeof import('../api')>('../api');
    return { ...actual, readElsewhere: (...a: unknown[]) => readElsewhere(...a) };
});

import { chooseActor, clearActor, keyring, rememberSecret } from '../actors';
import type { MemberDetail } from '../api';
import type { SetMember } from '../attest';
import { bytesToHex, hexToBytes, signDigest } from '../crypto';
import { keyOf, passBytes, shownBy } from './passFixture';
import { filingOf } from '../filing';
import { customChainId, myMember, networkId, networkView, nodeUp } from '../node';
import {
    PASS_RETRY_MS,
    asPass,
    buyerPlan,
    claimable,
    countPosition,
    coverUntilOf,
    figuresPast,
    gatherPass,
    judgePass,
    keepPass,
    keepPromise,
    keptPassOf,
    parsePass,
    passDigest,
    promisesOf,
    refreshPass,
    standOnPass,
    stretchFor,
    verifyPass,
    type Pass,
} from '../pass';
import { viewerChain } from '../viewer';
import { knownSet } from '../vouch';

// --------------------------------- fixtures from the Rust implementation ----

export const PASS_SIGNER_KEY = 'fd1724385aa0c75b64fb78cd602fa1d991fdebf76b13c58ed702eac835e9f618';
export const PASS_VECTORS = [
    { bytes: '656465742d706173732d76311200000000000000656465742d666978747572652d636861696e070000000000000001000000000000001111111111111111111111111111111111111111111111111111111111111111fe500000000000000151000000000000e02e000000000000204e000000000000', digest: '8ba85caa329c1c985a8c829d0c59732663fe3298ea3aa13f2ba38a706df7b25b', sig: 'b5bac8069c5ec412b8251421e3f998af5058634e3a632d2b4dff3aba181564229bc6e5d3b63a7b0d5390cbb0c43e5a3b45dde145c505cc8d2eef9a1a9a72d00e', chain: 'edet-fixture-chain', member: '7', keys: ['1111111111111111111111111111111111111111111111111111111111111111'], readEpoch: '20734', goodUntil: '20737', top: '12000', ceiling: '20000' },
    { bytes: '656465742d706173732d7631010000000000000078070000000000000001000000000000001111111111111111111111111111111111111111111111111111111111111111fe500000000000000151000000000000e02e000000000000204e000000000000', digest: '2a76ff8d356db97c2209915310ca7e9455aaab3f898c8e5643dbb9d7a2819c57', sig: '6ec2b238eaeb2800e7fffc11fa0d25729f05c5c3bfde965f01b3aaf1fd4bbf05bd96276a0ebd698c89b2ab89b6ed427b1eb4990adba46f27e37b3795b45eb80c', chain: 'x', member: '7', keys: ['1111111111111111111111111111111111111111111111111111111111111111'], readEpoch: '20734', goodUntil: '20737', top: '12000', ceiling: '20000' },
    { bytes: '656465742d706173732d76311200000000000000656465742d666978747572652d636861696e000000000001000001000000000000001111111111111111111111111111111111111111111111111111111111111111fe500000000000000151000000000000e02e000000000000204e000000000000', digest: 'd4f59bc77ba1b4e0eb49828c2ee64148c674ccd4fedb7b6c3edffe1e94a5aa94', sig: '334d7935cc93375880b7a1a1a4846bd4ede1a2335eb4f53e2a9ef53ee417d3fc2fcac5e8a9bfb88cb8043a9b8eab3ff5f51d43b77ae45ea894385a23e5674703', chain: 'edet-fixture-chain', member: '1099511627776', keys: ['1111111111111111111111111111111111111111111111111111111111111111'], readEpoch: '20734', goodUntil: '20737', top: '12000', ceiling: '20000' },
    { bytes: '656465742d706173732d76311200000000000000656465742d666978747572652d636861696e0700000000000000030000000000000011111111111111111111111111111111111111111111111111111111111111112222222222222222222222222222222222222222222222222222222222222222fefefefefefefefefefefefefefefefefefefefefefefefefefefefefefefefefe500000000000000151000000000000e02e000000000000204e000000000000', digest: '98d284c9f0690587390b273b434cffd91ac77f66480bc369b0021855588cb4fe', sig: '5a396fafaa5e66c7e8b3984c5139563d294fbab4ff91d952ce213e0b4dad9adfd63c84386e8bd553ea8f83ff9f110552b07be1f0cb152f91c166854405ddf90b', chain: 'edet-fixture-chain', member: '7', keys: ['1111111111111111111111111111111111111111111111111111111111111111', '2222222222222222222222222222222222222222222222222222222222222222', 'fefefefefefefefefefefefefefefefefefefefefefefefefefefefefefefefe'], readEpoch: '20734', goodUntil: '20737', top: '12000', ceiling: '20000' },
    { bytes: '656465742d706173732d76311200000000000000656465742d666978747572652d636861696e0700000000000000010000000000000011111111111111111111111111111111111111111111111111111111111111110000000000000000070000000000000000000000000000000000000000000000', digest: '8ffe9ff6e951f4f877eaffe30f35ed1eedd703b8e738c79bc2c740906fa18d4e', sig: '1ecc374be45a48d96b64a6d903e0b4bc9c6b927300b7ee692aa583dd9ad0f6269a81f9ac85c66f617173b823416f4e892611c0f52743b537cab6d4d7dc8e7a0c', chain: 'edet-fixture-chain', member: '7', keys: ['1111111111111111111111111111111111111111111111111111111111111111'], readEpoch: '0', goodUntil: '7', top: '0', ceiling: '0' },
    { bytes: '656465742d706173732d76311200000000000000656465742d666978747572652d636861696e070000000000000001000000000000001111111111111111111111111111111111111111111111111111111111111111fe500000000000000151000000000000204e000000000000204e000000000000', digest: 'd727ab530df296b5335796c5f6fa1fdc35a6fc1bc4c17f34afe3d77243970aeb', sig: 'bfe020e6b3addabab187eb42587dd8ade8856e1e1e1a6e183931dff3d6e2d719ccec2e15ccf3672448f507e319b5bdd985f9ec059ca11b52e04d92b2d3de2300', chain: 'edet-fixture-chain', member: '7', keys: ['1111111111111111111111111111111111111111111111111111111111111111'], readEpoch: '20734', goodUntil: '20737', top: '20000', ceiling: '20000' },
    { bytes: '656465742d706173732d76310001000000000000636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363630700000000000000080000000000000001010101010101010101010101010101010101010101010101010101010101010202020202020202020202020202020202020202020202020202020202020202030303030303030303030303030303030303030303030303030303030303030304040404040404040404040404040404040404040404040404040404040404040505050505050505050505050505050505050505050505050505050505050505060606060606060606060606060606060606060606060606060606060606060607070707070707070707070707070707070707070707070707070707070707070808080808080808080808080808080808080808080808080808080808080808fe500000000000000151000000000000ffffffffffffff3f0000000000000040', digest: 'cf8d403f3de88a09c25e7842ca32bab0a001a08c9211182f3014a17c6e14b765', sig: 'a7569a1a013fa1bb55df21c95c6be0d42590f3498e39d9b6c448fd042427b617de89349f6f527487ef2299931a832f239d110c7a5758e81f67ec3cbff399a50b', chain: 'cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc', member: '7', keys: ['0101010101010101010101010101010101010101010101010101010101010101', '0202020202020202020202020202020202020202020202020202020202020202', '0303030303030303030303030303030303030303030303030303030303030303', '0404040404040404040404040404040404040404040404040404040404040404', '0505050505050505050505050505050505050505050505050505050505050505', '0606060606060606060606060606060606060606060606060606060606060606', '0707070707070707070707070707070707070707070707070707070707070707', '0808080808080808080808080808080808080808080808080808080808080808'], readEpoch: '20734', goodUntil: '20737', top: '4611686018427387903', ceiling: '4611686018427387904' },
];
export const PASS_REFUSALS = [
    { what: 'other domain', bytes: '646465742d706173732d76311200000000000000656465742d666978747572652d636861696e070000000000000001000000000000001111111111111111111111111111111111111111111111111111111111111111fe500000000000000151000000000000e02e000000000000204e000000000000', error: 'Malformed' },
    { what: 'a byte past the pass', bytes: '656465742d706173732d76311200000000000000656465742d666978747572652d636861696e070000000000000001000000000000001111111111111111111111111111111111111111111111111111111111111111fe500000000000000151000000000000e02e000000000000204e00000000000000', error: 'Malformed' },
    { what: 'cut short', bytes: '656465742d706173732d76311200000000000000656465742d666978747572652d636861696e070000000000000001000000000000001111111111111111111111111111111111111111111111111111111111111111fe500000000000000151000000000000e02e000000000000204e0000000000', error: 'Malformed' },
    { what: 'nothing', bytes: '', error: 'Malformed' },
    { what: 'an empty chain id', bytes: '656465742d706173732d76310000000000000000070000000000000001000000000000001111111111111111111111111111111111111111111111111111111111111111fe500000000000000151000000000000e02e000000000000204e000000000000', error: 'ChainId' },
    { what: 'a chain id too long', bytes: '656465742d706173732d763101010000000000006363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363070000000000000001000000000000001111111111111111111111111111111111111111111111111111111111111111fe500000000000000151000000000000e02e000000000000204e000000000000', error: 'ChainId' },
    { what: 'a chain id not UTF-8', bytes: '656465742d706173732d76311200000000000000ff6465742d666978747572652d636861696e070000000000000001000000000000001111111111111111111111111111111111111111111111111111111111111111fe500000000000000151000000000000e02e000000000000204e000000000000', error: 'ChainId' },
    { what: 'no key', bytes: '656465742d706173732d76311200000000000000656465742d666978747572652d636861696e07000000000000000000000000000000fe500000000000000151000000000000e02e000000000000204e000000000000', error: 'Keys' },
    { what: 'a key too many', bytes: '656465742d706173732d76311200000000000000656465742d666978747572652d636861696e07000000000000000900000000000000010101010101010101010101010101010101010101010101010101010101010102020202020202020202020202020202020202020202020202020202020202020303030303030303030303030303030303030303030303030303030303030303040404040404040404040404040404040404040404040404040404040404040405050505050505050505050505050505050505050505050505050505050505050606060606060606060606060606060606060606060606060606060606060606070707070707070707070707070707070707070707070707070707070707070708080808080808080808080808080808080808080808080808080808080808080909090909090909090909090909090909090909090909090909090909090909fe500000000000000151000000000000e02e000000000000204e000000000000', error: 'Keys' },
    { what: 'keys out of order', bytes: '656465742d706173732d76311200000000000000656465742d666978747572652d636861696e0700000000000000020000000000000022222222222222222222222222222222222222222222222222222222222222221111111111111111111111111111111111111111111111111111111111111111fe500000000000000151000000000000e02e000000000000204e000000000000', error: 'Keys' },
    { what: 'a key twice', bytes: '656465742d706173732d76311200000000000000656465742d666978747572652d636861696e0700000000000000020000000000000011111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111fe500000000000000151000000000000e02e000000000000204e000000000000', error: 'Keys' },
    { what: 'an end at the read', bytes: '656465742d706173732d76311200000000000000656465742d666978747572652d636861696e070000000000000001000000000000001111111111111111111111111111111111111111111111111111111111111111fe50000000000000fe50000000000000e02e000000000000204e000000000000', error: 'Life' },
    { what: 'an end before the read', bytes: '656465742d706173732d76311200000000000000656465742d666978747572652d636861696e070000000000000001000000000000001111111111111111111111111111111111111111111111111111111111111111fe50000000000000fd50000000000000e02e000000000000204e000000000000', error: 'Life' },
    { what: 'a life too long', bytes: '656465742d706173732d76311200000000000000656465742d666978747572652d636861696e070000000000000001000000000000001111111111111111111111111111111111111111111111111111111111111111fe500000000000000651000000000000e02e000000000000204e000000000000', error: 'Life' },
    { what: 'a top above the ceiling', bytes: '656465742d706173732d76311200000000000000656465742d666978747572652d636861696e070000000000000001000000000000001111111111111111111111111111111111111111111111111111111111111111fe500000000000000151000000000000214e000000000000204e000000000000', error: 'Count' },
    { what: 'a ceiling past the count', bytes: '656465742d706173732d76311200000000000000656465742d666978747572652d636861696e070000000000000001000000000000001111111111111111111111111111111111111111111111111111111111111111fe500000000000000151000000000000e02e0000000000000100000000000040', error: 'Count' },
];
export const PASS_BAD_SIGNATURES = [
    { what: 'a signature over other bytes', bytes: '656465742d706173732d76311200000000000000656465742d666978747572652d636861696e070000000000000001000000000000001111111111111111111111111111111111111111111111111111111111111111fe500000000000000151000000000000e02e000000000000204e000000000000', key: 'fd1724385aa0c75b64fb78cd602fa1d991fdebf76b13c58ed702eac835e9f618', sig: '6ec2b238eaeb2800e7fffc11fa0d25729f05c5c3bfde965f01b3aaf1fd4bbf05bd96276a0ebd698c89b2ab89b6ed427b1eb4990adba46f27e37b3795b45eb80c', error: 'Signature' },
    { what: 'another key', bytes: '656465742d706173732d76311200000000000000656465742d666978747572652d636861696e070000000000000001000000000000001111111111111111111111111111111111111111111111111111111111111111fe500000000000000151000000000000e02e000000000000204e000000000000', key: '43a72e714401762df66b68c26dfbdf2682aaec9f2474eca4613e424a0fbafd3c', sig: 'b5bac8069c5ec412b8251421e3f998af5058634e3a632d2b4dff3aba181564229bc6e5d3b63a7b0d5390cbb0c43e5a3b45dde145c505cc8d2eef9a1a9a72d00e', error: 'Signature' },
    { what: 'a key of small order', bytes: '656465742d706173732d76311200000000000000656465742d666978747572652d636861696e070000000000000001000000000000001111111111111111111111111111111111111111111111111111111111111111fe500000000000000151000000000000e02e000000000000204e000000000000', key: '0100000000000000000000000000000000000000000000000000000000000000', sig: '01000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000', error: 'Signature' },
];


// ---------------------------------------------------------------- the pin ----

const B = (s: string) => BigInt(s);

describe('the bytes, as the node writes and refuses them', () => {
    it('parses every pass the node writes back to its figures, whole', () => {
        for (const v of PASS_VECTORS) {
            const parsed = parsePass(hexToBytes(v.bytes));
            expect(parsed.ok, v.bytes.slice(0, 40)).toBe(true);
            if (!parsed.ok) continue;
            expect(parsed.fields).toEqual({
                chainId: v.chain,
                member: B(v.member),
                keys: v.keys,
                readEpoch: B(v.readEpoch),
                goodUntil: B(v.goodUntil),
                top: B(v.top),
                ceiling: B(v.ceiling),
            });
            expect(bytesToHex(passDigest(hexToBytes(v.bytes)))).toBe(v.digest);
            expect(verifyPass(hexToBytes(v.bytes), PASS_SIGNER_KEY, v.sig).ok).toBe(true);
        }
    });

    it('refuses every byte string the node refuses, for the same reason', () => {
        for (const r of PASS_REFUSALS) {
            const parsed = parsePass(hexToBytes(r.bytes));
            expect(parsed.ok ? 'ok' : parsed.error, r.what).toBe(r.error);
        }
    });

    it('refuses every signature the node refuses', () => {
        for (const r of PASS_BAD_SIGNATURES) {
            const v = verifyPass(hexToBytes(r.bytes), r.key, r.sig);
            expect(v.ok ? 'ok' : v.error, r.what).toBe(r.error);
        }
    });

    it('refuses a signature over a pass with any one byte flipped', () => {
        const v = PASS_VECTORS[0];
        const bytes = hexToBytes(v.bytes);
        for (let i = 0; i < bytes.length; i++) {
            const flipped = bytes.slice();
            flipped[i] ^= 1;
            expect(verifyPass(flipped, PASS_SIGNER_KEY, v.sig).ok, `byte ${i}`).toBe(false);
        }
    });

    it('keeps a figure past what a double holds out of what this device signs', () => {
        const big = PASS_VECTORS.find((v) => B(v.ceiling) > B(String(Number.MAX_SAFE_INTEGER)))!;
        const parsed = parsePass(hexToBytes(big.bytes));
        expect(parsed.ok && asPass(parsed.fields)).toBeNull();
    });
});

// ------------------------------------------------------ several signers ----

const seed = (n: number) => new Uint8Array(32).fill(n);
const V = [seed(21), seed(22), seed(23), seed(24)];
const SET: SetMember[] = V.map((s) => ({ key: keyOf(s), power: 1 }));
const CHAIN = 'edet-dev';
const BUYER = seed(5);
const BUYER_ID = 5;

const PASS: Pass = { chainId: CHAIN, member: BUYER_ID, keys: [keyOf(BUYER)], readEpoch: 100, goodUntil: 103, top: 5_000, ceiling: 20_000 };

describe('more than a third of the power, on the same bytes', () => {
    it('believes two of four equal validators, never one', () => {
        expect(judgePass(shownBy(PASS, [V[0], V[1]]), SET)).toMatchObject({ ok: true, pass: PASS });
        expect(judgePass(shownBy(PASS, [V[0]]), SET)).toEqual({ ok: false, problem: 'too-few' });
    });

    it('counts a validator once, and one outside the set not at all', () => {
        const twice = shownBy(PASS, [V[0], V[0]]);
        expect(judgePass(twice, SET)).toEqual({ ok: false, problem: 'too-few' });
        const stranger = shownBy(PASS, [V[0], seed(99)]);
        expect(judgePass(stranger, SET)).toEqual({ ok: false, problem: 'too-few' });
    });

    it('counts no signature made over other bytes', () => {
        const other = shownBy({ ...PASS, ceiling: 30_000 }, [V[1]]);
        const mixed: typeof other = { bytes: shownBy(PASS, []).bytes, signers: [shownBy(PASS, [V[0]]).signers[0], other.signers[0]] };
        expect(judgePass(mixed, SET)).toEqual({ ok: false, problem: 'too-few' });
    });

    it('believes nothing without a set', () => {
        expect(judgePass(shownBy(PASS, V), null)).toEqual({ ok: false, problem: 'no-set' });
    });
});

describe('the passes several nodes answer', () => {
    const answer = (p: Pass, s: Uint8Array) => {
        const bytes = passBytes(p);
        return { pass: bytesToHex(bytes), key: keyOf(s), signature: bytesToHex(Uint8Array.from(signDigest(passDigest(bytes), s))) };
    };
    const nodes = ['a', 'b', 'c', 'd'];

    it('keeps the bytes more than a third signed, with signers past half the power', async () => {
        const got = await gatherPass(BUYER_ID, CHAIN, nodes, SET, async (url) => answer(PASS, V[nodes.indexOf(url)]));
        expect(got.ok).toBe(true);
        if (!got.ok) return;
        expect(got.pass).toEqual(PASS);
        expect(got.shown.signers).toHaveLength(3);
        expect(judgePass(got.shown, SET).ok).toBe(true);
    });

    it('keeps none where the nodes disagree and no group passes a third', async () => {
        const got = await gatherPass(BUYER_ID, CHAIN, nodes, SET, async (url) => {
            const i = nodes.indexOf(url);
            return i < 1 ? answer(PASS, V[i]) : i < 2 ? answer({ ...PASS, ceiling: 21_000 }, V[i]) : Promise.reject(new Error('down'));
        });
        expect(got).toEqual({ ok: false, refusal: 'unanswered' });
    });

    it('reads each reason the validators give, in the node’s own words (`serve/views/pass.rs`)', async () => {
        const reasons: [string, string][] = [
            ['no pass: the member is not active', 'not-active'],
            ['no pass: the member asked to leave', 'leaving'],
            ['no pass: the row is empty and waits to be retired', 'empty'],
            ['no pass: a key rotation is pending', 'rotation'],
            ["no pass: the row's keys cannot be named", 'keys'],
        ];
        for (const [sentence, refusal] of reasons) {
            const got = await gatherPass(BUYER_ID, CHAIN, nodes, SET, async () => ({ error: sentence }));
            expect(got, sentence).toEqual({ ok: false, refusal });
        }
        // A node's own trouble says nothing of the member: no answer.
        for (const sentence of ['no pass: this node signs for no validator', 'forbidden: a pass is read by its own member', 'something else']) {
            expect(await gatherPass(BUYER_ID, CHAIN, nodes, SET, async () => ({ error: sentence }))).toEqual({ ok: false, refusal: 'unanswered' });
        }
    });

    it('takes no pass about another member or for another network', async () => {
        const got = await gatherPass(BUYER_ID, CHAIN, nodes, SET, async (url) =>
            answer({ ...PASS, member: 6, chainId: url === 'a' ? 'other' : CHAIN }, V[nodes.indexOf(url)]),
        );
        expect(got.ok).toBe(false);
    });
});

describe('a seller stands on a pass', () => {
    const ctx = { chainId: CHAIN, buyerKeyHex: keyOf(BUYER), passEpoch: 100, epochNow: 101, set: SET };

    it('for the key that signed, at the epoch named, before its end', () => {
        expect(standOnPass(shownBy(PASS, V), ctx)).toEqual({ ok: true, pass: PASS });
        expect(standOnPass(shownBy(PASS, V), { ...ctx, buyerKeyHex: keyOf(seed(6)) })).toMatchObject({ ok: false, doubt: 'other-key' });
        expect(standOnPass(shownBy(PASS, V), { ...ctx, passEpoch: 99 })).toMatchObject({ ok: false, doubt: 'other-epoch' });
        expect(standOnPass(shownBy(PASS, V), { ...ctx, epochNow: 104 })).toMatchObject({ ok: false, doubt: 'ended', pass: PASS });
        expect(standOnPass(shownBy(PASS, V), { ...ctx, chainId: 'other' })).toMatchObject({ ok: false, doubt: 'other-chain' });
        expect(standOnPass(null, ctx)).toMatchObject({ ok: false, doubt: 'none' });
    });

    it('expects covered only what lies past the top, past what it signed, and under the ceiling', () => {
        expect(claimable(PASS, { lo: 5_000, hi: 9_000 })).toBe(4_000);
        expect(claimable(PASS, { lo: 3_000, hi: 9_000 })).toBe(4_000);
        expect(claimable(PASS, { lo: 18_000, hi: 25_000 })).toBe(2_000);
        expect(claimable(PASS, { lo: 5_000, hi: 9_000 }, 8_000)).toBe(1_000);
        expect(claimable(PASS, { lo: 21_000, hi: 25_000 })).toBe(0);
    });
});

describe('the count this device keeps', () => {
    beforeEach(() => {
        window.localStorage.clear();
        keyring.set({});
        clearActor();
        networkId.set('local');
        customChainId.set('');
        rememberSecret(BUYER_ID, BUYER);
        chooseActor(BUYER_ID);
    });

    it('starts at the top, then past every promise still inside its cover window, across a restart', () => {
        const filing = filingOf(BUYER_ID)!;
        expect(countPosition(PASS.top, promisesOf(filing), 101, 7)).toBe(5_000);
        expect(keepPromise(filing, { digestHex: 'a', passEpoch: 100, lo: 5_000, hi: 8_000 }, 101, 7)).toBe(true);
        expect(keepPromise(filing, { digestHex: 'b', passEpoch: 90, lo: 1_000, hi: 30_000 }, 101, null)).toBe(true);
        // Read back as a restarted wallet reads it: from the device, sealed.
        const kept = promisesOf(filingOf(BUYER_ID));
        expect(kept.map((p) => p.digestHex).sort()).toEqual(['a', 'b']);
        expect(countPosition(PASS.top, kept, 101, 7)).toBe(8_000);
        // The window unknown, every promise counts.
        expect(countPosition(PASS.top, kept, 101, null)).toBe(30_000);
        // Past the window of the pass it was made under, a promise claims nothing.
        expect(countPosition(PASS.top, kept, 108, 7)).toBe(5_000);
        keepPromise(filing, { digestHex: 'c', passEpoch: 108, lo: 5_000, hi: 6_000 }, 108, 7);
        expect(promisesOf(filing).map((p) => p.digestHex)).toEqual(['c']);
    });

    it('keeps the pass sealed to the identity, and opens it for no other', () => {
        const filing = filingOf(BUYER_ID)!;
        keepPass(filing, { shown: shownBy(PASS, V), pass: PASS, refusal: null, at: 1 });
        expect(keptPassOf(filing)?.pass).toEqual(PASS);
        expect(keptPassOf({ ...filing, actor: 6 })).toBeNull();
        expect(window.localStorage.getItem('edet.pass') ?? '').not.toContain(String(PASS.ceiling));
    });

    it('plans a stretch from where the count stands to the ceiling, and an empty one with no pass', () => {
        const kept = { shown: shownBy(PASS, V), pass: PASS, refusal: null, at: 1 };
        const promises = [{ digestHex: 'a', passEpoch: 100, lo: 5_000, hi: 8_000 }];
        const plan = buyerPlan(kept, promises, 101, 101, 7);
        expect(plan).toMatchObject({ position: 8_000, room: 12_000, passEpoch: 100, coverUntil: 107, noPass: null });
        expect(stretchFor(plan.position, PASS.ceiling, 4_000)).toEqual({ lo: 8_000, hi: 12_000 });
        expect(stretchFor(plan.position, PASS.ceiling, 50_000)).toEqual({ lo: 8_000, hi: 20_000 });
        // Ended: nothing reaches, and the purchase names the epoch last read.
        const ended = buyerPlan(kept, promises, 105, 105, 7);
        expect(ended).toMatchObject({ pass: null, room: 0, passEpoch: 105, noPass: 'ended', endedOn: 103 });
        expect(stretchFor(ended.position, ended.position, 4_000)).toEqual({ lo: 8_000, hi: 8_000 });
        expect(buyerPlan({ shown: null, pass: null, refusal: 'rotation', at: 1 }, [], 101, 101, 7).noPass).toBe('rotation');
        expect(buyerPlan(null, [], 101, 101, 7).noPass).toBe('unread');
    });

    it('dates the cover by the window, and by the pass’s own end where the window is not known', () => {
        expect(coverUntilOf(PASS, 7)).toBe(107);
        expect(coverUntilOf(PASS, 14)).toBe(114);
        expect(coverUntilOf(PASS, null)).toBe(103);
    });
});

describe('the pass, read again while a node answers', () => {
    const mine = (top: number, ceiling: number | undefined, id = BUYER_ID) =>
        myMember.set({ id, count: { floor: 0, top, held: 0, ...(ceiling === undefined ? {} : { ceiling }) } } as unknown as MemberDetail);
    const P0: Pass = { ...PASS, readEpoch: 100, goodUntil: 103, top: 0, ceiling: 0 };
    /** What the one declared node answers for the pass, signed by the one validator. */
    let served: Pass | { error: string } = P0;
    const asked = () => readElsewhere.mock.calls.length;
    const keptNow = () => keptPassOf(filingOf(BUYER_ID));

    beforeEach(() => {
        window.localStorage.clear();
        keyring.set({});
        clearActor();
        networkId.set('local');
        customChainId.set('');
        rememberSecret(BUYER_ID, BUYER);
        chooseActor(BUYER_ID);
        viewerChain.set(CHAIN);
        networkView.set({ chain_id: CHAIN, epoch: 100, epoch_secs: 86_400 } as never);
        nodeUp.set(true);
        knownSet.set({ chain: CHAIN, fingerprint: 'f', set: [SET[0]], confirmedAt: Date.now(), anchor: null });
        served = P0;
        readElsewhere.mockReset();
        readElsewhere.mockImplementation(async () => {
            if ('error' in served) return served;
            const bytes = passBytes(served);
            return { pass: bytesToHex(bytes), key: keyOf(V[0]), signature: bytesToHex(Uint8Array.from(signDigest(passDigest(bytes), V[0]))) };
        });
    });

    it('sees the member’s own figures past a pass, for that member only', () => {
        expect(figuresPast(PASS, null)).toBeNull();
        expect(figuresPast(PASS, { id: BUYER_ID, count: { floor: 0, top: 5_000, held: 0, ceiling: 20_000 } } as unknown as MemberDetail)).toBeNull();
        expect(figuresPast(PASS, { id: BUYER_ID, count: { floor: 0, top: 5_000, held: 0 } } as unknown as MemberDetail)).toBeNull();
        expect(figuresPast(PASS, { id: BUYER_ID, count: null } as unknown as MemberDetail)).toBeNull();
        expect(figuresPast(PASS, { id: 6, count: { floor: 0, top: 0, held: 0, ceiling: 0 } } as unknown as MemberDetail)).toBeNull();
        expect(figuresPast(PASS, { id: BUYER_ID, count: { floor: 0, top: 5_000, held: 0, ceiling: 26_000 } } as unknown as MemberDetail)).toBe('5000/26000');
        expect(figuresPast(PASS, { id: BUYER_ID, count: { floor: 0, top: 7_000, held: 0 } } as unknown as MemberDetail)).toBe('7000/');
    });

    it('reads it again once a trade booked online moves the member’s figures, once for each move', async () => {
        const T = 1_000_000_000_000;
        mine(0, 0);
        expect((await refreshPass(T))?.pass?.ceiling).toBe(0);
        expect(asked()).toBe(1);
        await refreshPass(T + 60_000);
        expect(asked()).toBe(1);
        // A netting online gives the member capacity: the ceiling the poll reads moves.
        mine(0, 960);
        served = { ...P0, ceiling: 960 };
        await refreshPass(T + 120_000);
        expect(asked()).toBe(2);
        expect(keptNow()?.pass?.ceiling).toBe(960);
        await refreshPass(T + 125_000);
        expect(asked()).toBe(2);
        // A purchase online spends it, and the validators read a block behind:
        // asked once for that move, not at every poll after it.
        mine(0, 400);
        await refreshPass(T + 130_000);
        await refreshPass(T + 135_000);
        expect(asked()).toBe(3);
        // A purchase made with no node answering, booked, moves the top.
        mine(500, 900);
        served = { ...P0, top: 500, ceiling: 900 };
        await refreshPass(T + 140_000);
        expect(asked()).toBe(4);
        expect(keptNow()?.pass).toMatchObject({ top: 500, ceiling: 900 });
        // Another identity's figures say nothing of this member's pass.
        mine(0, 0, 6);
        await refreshPass(T + 145_000);
        expect(asked()).toBe(4);
    });

    it('asks no sooner than the retry after a read that kept no pass, whatever the figures do', async () => {
        const T = 2_000_000_000_000;
        served = { error: 'no pass: the member asked to leave' };
        mine(0, 0);
        expect((await refreshPass(T))?.refusal).toBe('leaving');
        expect(asked()).toBe(1);
        mine(0, 960);
        await refreshPass(T + 60_000);
        expect(asked()).toBe(1);
        served = { ...P0, ceiling: 960 };
        expect((await refreshPass(T + PASS_RETRY_MS))?.pass?.ceiling).toBe(960);
        expect(asked()).toBe(2);
    });

    it('asks no sooner than the retry after a read no node answered, with a pass still held', async () => {
        // Later than every read the tests above made: the retry wait counts from the last one.
        const T = 2_100_000_000_000;
        expect((await refreshPass(T))?.pass?.ceiling).toBe(0);
        expect(asked()).toBe(1);
        readElsewhere.mockImplementation(async () => {
            throw new Error('no answer');
        });
        // Due by the clock, and nobody answers: the pass held is kept.
        const due = T + 31 * 60_000;
        expect((await refreshPass(due))?.pass?.ceiling).toBe(0);
        const once = asked();
        expect(once).toBeGreaterThan(1);
        await refreshPass(due + 5_000);
        await refreshPass(due + 60_000);
        expect(asked()).toBe(once);
        await refreshPass(due + PASS_RETRY_MS);
        expect(asked()).toBeGreaterThan(once);
    });
});
