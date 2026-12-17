/**
 * The wallet's half of what a validator signs about an answer, pinned against
 * the node's (`crates/node/src/attest.rs`) by generated vectors, and the rule
 * that turns signatures into a figure the wallet believes.
 */
import { describe, expect, it } from 'vitest';

import { attestDigest, parseAttestation, quorumValue, setFingerprint, verifyAttestation, HEIGHT_WINDOW } from '../attest';
import { bytesToHex, hexToBytes } from '../crypto';

// --------------------------------- fixtures from the Rust implementation ----

export const SIGNER_KEY = '197f6b23e16c8532c6abc838facd5ea789be0c76b2920334039bfa8b3d368d61';
export const ATTEST_VECTORS = [
    { chain: 'edet-fixture-chain', height: 7, method: 'GET', path: '/member/2', nonce: '11111111111111111111111111111111', body: '7b226964223a322c226261636b696e67223a353030302e307d', digest: '8c043d4f2b8ffdcfab3f44f00ced02105f65bf3705221129c6cf9e863b536fe3', sig: '35118e41124853d5bcd4bad20c240532e89babf330d8f788f09306c30b419dbe1c6c8566827fd1716108cf0789eb2432bb6f04db310c0797f84cd19534482307' },
    { chain: 'edet-fixture-chain', height: 8, method: 'GET', path: '/member/2', nonce: '11111111111111111111111111111111', body: '7b226964223a322c226261636b696e67223a353030302e307d', digest: '9925b0c8fca30d10aa82fa0f7fae49ad388f6a533ae8ebe3511430e0e5c8a7aa', sig: '258cdee0a93d48a688aa8e8f797538ed85346998519b8863c79460eaf228a963bb3e35b3146d0404242ed0d37c18995bb944b9cfbf7986fe63c1c33cebcca802' },
    { chain: 'edet-fixture-chain', height: 7, method: 'GET', path: '/members?after=500', nonce: '11111111111111111111111111111111', body: '5b5d', digest: 'ee22129651674a91930536d07968da7b0923c085bf5f47f5a7e9cb4ec506686c', sig: 'ff150148f5914f7e218c83f3fe45e319df9efd2a7da436b0e3e193bde03e8f66c674d4c19cccea524e8a6a9ce8125c54c3d6a52105cbae9b8b5c3942e454e509' },
    { chain: 'x', height: 7, method: 'GET', path: '/network', nonce: 'a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5', body: '7b7d', digest: 'b431f78b483122db34cc5087411ecb2124a5f4cbaa2af1c7af39ddc032be38ca', sig: 'ede1883dde58fbb5d31e5243807be86d04a8ca270aa87dc8ed07a5504a8fa04bb24d2f73e0e238f9f5e16202396b3060bbc6dd911dc62a8043b046c11e467801' },
    { chain: 'edet-fixture-chain', height: 1099511627776, method: 'GET', path: '/member/0', nonce: '00000000000000000000000000000000', body: '7b226e6f7465223a22636166c3a920f09f9880227d', digest: '78ba000f6311d5713feee879864ac857d9d42d2fead4d7fc0f9af93f58e54234', sig: '7338ab670162bd7aa686e89e8659d41e0480b6564eb847c49e11773078a06810aa9a3bfabde40b18981cd1ca9f36f1cd39945a610478634dd06a8eec56e3c40c' },
    { chain: 'edet-fixture-chain', height: 7, method: 'GET', path: '/member/2', nonce: '11111111111111111111111111111111', body: '7b227365616c6564223a227631222c22746f223a2265613461366336336532396335323061626566353530376231333265633566393935343737366165626562653762393234323165656136393134343664323263222c2265706b223a2237623465393039626265376666653434633436356132323030333764363038656533353839376433316566393732663037663734383932636230663733663133222c226e6f6e6365223a22323232323232323232323232323232323232323232323232323232323232323232323232323232323232323232323232222c22626f78223a2234373061326539643531303031633763643732663134363733393934306537623563613435633030396664306162316536373965333930663331633431313439353539613232666133626539227d', digest: 'aede58f5fc438bb46f4a34f812c39514b1db2815a0ad29445e2686347f0d162d', sig: '3c416777b2f439dea86b56f534bb716c7d5566503b4a6c7988b975c3eacf8804e535ea040f8d835fe76736ac0600bb5f169d207c99887682c7d47cbb6f9cc30c' },
];
export const VALSET_VECTORS = [
    { set: [{ key: '0101010101010101010101010101010101010101010101010101010101010101', power: 1 }, { key: '0202020202020202020202020202020202020202020202020202020202020202', power: 1 }, { key: '0303030303030303030303030303030303030303030303030303030303030303', power: 1 }, { key: '0404040404040404040404040404040404040404040404040404040404040404', power: 1 }], fingerprint: '8d818b985987f455035b3a5dbc7d3ec651d93962f91183f69c3cbce7db6c17d3' },
    { set: [{ key: '0404040404040404040404040404040404040404040404040404040404040404', power: 1 }, { key: '0303030303030303030303030303030303030303030303030303030303030303', power: 1 }, { key: '0202020202020202020202020202020202020202020202020202020202020202', power: 1 }, { key: '0101010101010101010101010101010101010101010101010101010101010101', power: 1 }], fingerprint: '8d818b985987f455035b3a5dbc7d3ec651d93962f91183f69c3cbce7db6c17d3' },
    { set: [{ key: '0909090909090909090909090909090909090909090909090909090909090909', power: 8589934592 }, { key: '0505050505050505050505050505050505050505050505050505050505050505', power: 7 }], fingerprint: '343bf869509fbe008eff91a152db607ce540fb16933b835aaadcbc44d093d179' },
];


// ---------------------------------------------------------------- the pin ----

describe('the digest a validator signs', () => {
    it.each(ATTEST_VECTORS)('matches the node for $path at $height', (v) => {
        const digest = attestDigest(v.chain, v.height, v.method, v.path, hexToBytes(v.nonce), hexToBytes(v.body));
        expect(bytesToHex(digest)).toBe(v.digest);
    });

    it.each(ATTEST_VECTORS)('verifies the node\'s signature for $path, and not a body one byte off', (v) => {
        const att = { height: v.height, key: SIGNER_KEY, sig: v.sig };
        const body = hexToBytes(v.body);
        expect(verifyAttestation(v.chain, v.method, v.path, hexToBytes(v.nonce), body, att)).toBe(true);
        const tampered = body.slice();
        tampered[0] ^= 1;
        expect(verifyAttestation(v.chain, v.method, v.path, hexToBytes(v.nonce), tampered, att)).toBe(false);
        // Another nonce is another request: an old honest answer does not pass.
        const other = hexToBytes(v.nonce);
        other[0] ^= 1;
        expect(verifyAttestation(v.chain, v.method, v.path, other, body, att)).toBe(false);
    });

    it.each(VALSET_VECTORS)('fingerprints a set like the node', (v) => {
        expect(setFingerprint(v.set)).toBe(v.fingerprint);
    });
});

describe('parseAttestation', () => {
    it('reads height, key and signature and refuses anything else', () => {
        const ok = `12.${'ab'.repeat(32)}.${'cd'.repeat(64)}`;
        expect(parseAttestation(ok)).toEqual({ height: 12, key: 'ab'.repeat(32), sig: 'cd'.repeat(64) });
        expect(parseAttestation(null)).toBeNull();
        expect(parseAttestation(`12.${'ab'.repeat(31)}.${'cd'.repeat(64)}`)).toBeNull();
        expect(parseAttestation(`x.${'ab'.repeat(32)}.${'cd'.repeat(64)}`)).toBeNull();
    });
});

describe('quorumValue: believed at more than a third of the power', () => {
    const set = ['a', 'b', 'c', 'd'].map((k) => ({ key: k.repeat(64), power: 1 }));
    const k = (c: string) => c.repeat(64);
    const eq = (x: number, y: number) => x === y;

    it('one validator of four is not enough, whatever it signs', () => {
        expect(quorumValue([{ key: k('a'), height: 10, value: 5000 }], set, eq)).toBeNull();
    });

    it('two of four vouching the same value confirm it', () => {
        const answers = [
            { key: k('a'), height: 10, value: 0 },
            { key: k('b'), height: 10, value: 0 },
            { key: k('c'), height: 10, value: 5000 },
        ];
        expect(quorumValue(answers, set, eq)).toBe(0);
    });

    it('a key outside the set counts nothing, and one key counts once', () => {
        const answers = [
            { key: k('a'), height: 10, value: 5000 },
            { key: k('a'), height: 10, value: 5000 },
            { key: k('e'), height: 10, value: 5000 },
        ];
        expect(quorumValue(answers, set, eq)).toBeNull();
    });

    it('a stuck honest node and a liar cannot pass off the past', () => {
        const answers = [
            { key: k('a'), height: 100, value: 0 },
            { key: k('b'), height: 100, value: 0 },
            { key: k('c'), height: 100 - HEIGHT_WINDOW - 1, value: 5000 },
            { key: k('d'), height: 100, value: 5000 },
        ];
        expect(quorumValue(answers, set, eq)).toBe(0);
    });

    it('one liar signing a height from the future does not make the honest answers stale', () => {
        const answers = [
            { key: k('a'), height: 1_000_000, value: 5000 },
            { key: k('b'), height: 100, value: 0 },
            { key: k('c'), height: 100, value: 0 },
        ];
        expect(quorumValue(answers, set, eq)).toBe(0);
    });

    it('two values each above a third confirm neither', () => {
        const answers = [
            { key: k('a'), height: 10, value: 1 },
            { key: k('b'), height: 10, value: 1 },
            { key: k('c'), height: 10, value: 2 },
            { key: k('d'), height: 10, value: 2 },
        ];
        expect(quorumValue(answers, set, eq)).toBeNull();
    });

    it('power, not heads, decides', () => {
        const weighted = [
            { key: k('a'), power: 10 },
            { key: k('b'), power: 1 },
            { key: k('c'), power: 1 },
        ];
        expect(quorumValue([{ key: k('a'), height: 1, value: 7 }], weighted, eq)).toBe(7);
        expect(
            quorumValue(
                [
                    { key: k('b'), height: 1, value: 3 },
                    { key: k('c'), height: 1, value: 3 },
                ],
                weighted,
                eq,
            ),
        ).toBeNull();
    });
});
