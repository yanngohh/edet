/**
 * The wallet's half of what a seed member signs to recover a frozen ledger,
 * pinned against the node's by generated vectors, the two codes read whole or
 * not at all, and the verdict the card renders from.
 */
import { beforeEach, describe, expect, it } from 'vitest';
import { get } from 'svelte/store';

import {
    buildAssentCode,
    buildRecoveryRequest,
    calendarDay,
    decodeRecoverySet,
    earlierAssent,
    encodeRecoverySet,
    headClass,
    headFigures,
    headOf,
    nodeHeadClass,
    parseAssentCode,
    parseRecoveryRequest,
    RECOVERY_QR_VALIDATORS,
    recoveryDigest,
    recoveryVerdict,
    rememberAssent,
    requestDigest,
    signable,
    signAssent,
    signedRecoveries,
    type RecoveryContext,
    type RecoveryRequest,
} from '../recovery';
import { bytesToHex, derivePublicKey, hexToBytes, verifyDigest } from '../crypto';
import { quorumValue, referenceHeight, setFingerprint } from '../attest';

// --------------------------------- fixtures from the Rust implementation ----

export const RECOVERY_SIGNER_SEED = '0707070707070707070707070707070707070707070707070707070707070707';
export const RECOVERY_SIGNER_KEY = 'ea4a6c63e29c520abef5507b132ec5f9954776aebebe7b92421eea691446d22c';
export const RECOVERY_VECTORS = [
    { from: 'edet-fixture-chain', height: 7, appHash: '1111111111111111111111111111111111111111111111111111111111111111', to: 'edet-fixture-chain-2', fingerprint: '2222222222222222222222222222222222222222222222222222222222222222', day: 20734, member: 3, digest: 'd1e52cce5ad266c076e8246d3226b3bcac874073d4941530ff6d90b81524e9df', sig: '013392a650effb7a5a904f589ce45e934b3d948a45eae5138d6bb038ae1ecadffb8d06bb73bdfd9db6fad51cdf4afb7753afadc72f54c658d3383c823fac4c03' },
    { from: 'edet-fixture-chain', height: 8, appHash: '1111111111111111111111111111111111111111111111111111111111111111', to: 'edet-fixture-chain-2', fingerprint: '2222222222222222222222222222222222222222222222222222222222222222', day: 20734, member: 3, digest: '2657095fedd81638efb881d6f5b02f81a9ecd1caea406bf7fa38ed0b60c6fcca', sig: 'ad7efe3111e34c654f17731c9194f9c2724aa55ce4230f8d82853106058cbca04ca6c6908d239d3ef5200a3ce15653ef84bdf6d2c24dfa40d30580093c159f0e' },
    { from: 'edet-fixture-chain', height: 7, appHash: '1111111111111111111111111111111111111111111111111111111111111111', to: 'edet-fixture-chain-2', fingerprint: '2222222222222222222222222222222222222222222222222222222222222222', day: 20734, member: 4, digest: '0f4c43001b789337e3dd37272a59405817c58114b2e0a883640877ca78b0c8ce', sig: '9e376b6f5cb28dfd03cc9c7686749fc523fab14bbb4f40c2406f8c668278fa419886d4315f374fba301d1d3a6155cb7d40534a6bf500f55cff985bc2c15ed501' },
    { from: 'x', height: 1099511627776, appHash: 'a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5', to: 'y', fingerprint: '5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a', day: 0, member: 0, digest: '068dd020781c452a60e2f10816cb2aa37de3b703f4745f1db51a81cbf574333e', sig: '389b6d6787328a51d96c146aa63b0f9285aba61aa01c2a4ba029facef16b05d52d6eeb30f467ffd250dce2abfa49ecfffc3b662d59fe385845b1f4da4dade603' },
];
export const RECOVERY_QR_VALIDATORS_NODE = 51;
export const RECOVERY_REQUEST_CODES = [
    { code: 'edet://recovery?f=edet-fixture-chain&h=7&a=1111111111111111111111111111111111111111111111111111111111111111&t=edet-fixture-chain-2&v=8299190e0c20495d6778464ec17c56330af8c3ef0f811bf36ef43435f61fc3d6&d=20734&s=WlpaWlpaWlpaWlpaWlpaWlpaWlpaWlpaWlpaWlpaWloB', fingerprint: '8299190e0c20495d6778464ec17c56330af8c3ef0f811bf36ef43435f61fc3d6', set: [{ key: '5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a', power: 1 }] },
    { code: 'edet://recovery?f=edet-fixture-chain&h=8&a=1111111111111111111111111111111111111111111111111111111111111111&t=edet-fixture-chain-2&v=9cf1bf81c2bb8375fcbce96354ece590e7aa17e91c15d704da03f1fee79accbe&d=20734&s=ERERERERERERERERERERERERERERERERERERERERERF_IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiKAATMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzgIABRERERERERERERERERERERERERERERERERERERERERETAhD0', fingerprint: '9cf1bf81c2bb8375fcbce96354ece590e7aa17e91c15d704da03f1fee79accbe', set: [{ key: '1111111111111111111111111111111111111111111111111111111111111111', power: 127 }, { key: '2222222222222222222222222222222222222222222222222222222222222222', power: 128 }, { key: '3333333333333333333333333333333333333333333333333333333333333333', power: 16384 }, { key: '4444444444444444444444444444444444444444444444444444444444444444', power: 1000000 }] },
    { code: 'edet://recovery?f=edet-fixture-chain&h=9&a=1111111111111111111111111111111111111111111111111111111111111111&t=edet-fixture-chain-2&v=2d0388ee955e25760bed6ca6f1dcd5d6e513a20b0e2426d810e74c86cdf7b760&d=20734&s=AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQH_________D_7-_v7-_v7-_v7-_v7-_v7-_v7-_v7-_v7-_v7-_v7-__9_', fingerprint: '2d0388ee955e25760bed6ca6f1dcd5d6e513a20b0e2426d810e74c86cdf7b760', set: [{ key: '0101010101010101010101010101010101010101010101010101010101010101', power: 9007199254740991 }, { key: 'fefefefefefefefefefefefefefefefefefefefefefefefefefefefefefefefe', power: 2097151 }] },
    { code: 'edet://recovery?f=edet-fixture-chain&h=10&a=1111111111111111111111111111111111111111111111111111111111111111&t=edet-fixture-chain-2&v=b0b47e7e82aa0a01a8f723b1c7673aa8a61d52eef78b77760e5a3f843bb60f68&d=20734&s=DAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwCYGBgYGBgYGBgYGBgYGBgYGBgYGBgYGBgYGBgYGBgYGABwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMAD', fingerprint: 'b0b47e7e82aa0a01a8f723b1c7673aa8a61d52eef78b77760e5a3f843bb60f68', set: [{ key: 'c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0', power: 3 }, { key: '0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c', power: 2 }, { key: '6060606060606060606060606060606060606060606060606060606060606060', power: 1 }] },
];


// ---------------------------------------------------------------- the pin ----

describe('the digest a seed member signs', () => {
    it.each(RECOVERY_VECTORS)('matches the node for member $member at block $height', (v) => {
        const digest = recoveryDigest(v.from, v.height, hexToBytes(v.appHash), v.to, hexToBytes(v.fingerprint), v.day, v.member);
        expect(bytesToHex(digest)).toBe(v.digest);
    });

    it.each(RECOVERY_VECTORS)('verifies the node\'s signature for member $member, and not a digest one byte off', (v) => {
        const digest = hexToBytes(v.digest);
        expect(verifyDigest(hexToBytes(v.sig), digest, hexToBytes(RECOVERY_SIGNER_KEY))).toBe(true);
        const off = digest.slice();
        off[0] ^= 1;
        expect(verifyDigest(hexToBytes(v.sig), off, hexToBytes(RECOVERY_SIGNER_KEY))).toBe(false);
    });

    it('signs as the node signs: the same key and the same signature from the same seed', () => {
        const secret = hexToBytes(RECOVERY_SIGNER_SEED);
        expect(bytesToHex(derivePublicKey(secret))).toBe(RECOVERY_SIGNER_KEY);
        const v = RECOVERY_VECTORS[0];
        const req = { from: v.from, height: v.height, appHash: v.appHash, to: v.to, fingerprint: v.fingerprint, set: [], day: v.day };
        const assent = parseAssentCode(signAssent(req, v.member, secret));
        expect(assent?.sigHex).toBe(v.sig);
    });
});

/**
 * **The set a request carries, as the node writes it** (`RECOVERY_REQUEST_CODES`,
 * generated by `crates/node/src/attest.rs::recovery_request_code`): read back
 * here to the same validators and fingerprint, and written again to the same
 * code byte for byte, so the two encoders cannot drift apart unseen.
 */
describe('the new set a request code carries', () => {
    const sorted = (set: { key: string; power: number }[]) =>
        [...set].sort((a, b) => (a.key < b.key ? -1 : a.key > b.key ? 1 : 0));

    it.each(RECOVERY_REQUEST_CODES)('reads the node’s code back and writes it again, byte for byte ($fingerprint)', (v) => {
        const req = parseRecoveryRequest(v.code);
        expect(req).not.toBeNull();
        expect(req!.set).toEqual(sorted(v.set));
        expect(req!.fingerprint).toBe(v.fingerprint);
        expect(setFingerprint(req!.set)).toBe(v.fingerprint);
        expect(buildRecoveryRequest(req!)).toBe(v.code);
    });

    it('says the same QR bound as the node', () => {
        expect(RECOVERY_QR_VALIDATORS).toBe(RECOVERY_QR_VALIDATORS_NODE);
    });

    it('refuses a code whose set does not hash to its fingerprint', () => {
        const [a, b] = [RECOVERY_REQUEST_CODES[0], RECOVERY_REQUEST_CODES[1]];
        const sOf = (code: string) => new URLSearchParams(code.slice('edet://recovery?'.length)).get('s')!;
        expect(parseRecoveryRequest(a.code.replace(`s=${sOf(a.code)}`, `s=${sOf(b.code)}`))).toBeNull();
        // One power moved by one: the same validators, another fingerprint.
        const moved = b.set.map((m, i) => (i === 0 ? { ...m, power: m.power + 1 } : m));
        expect(parseRecoveryRequest(b.code.replace(`s=${sOf(b.code)}`, `s=${encodeRecoverySet(moved)}`))).toBeNull();
    });

    it('reads one spelling of a set, and nothing else', () => {
        const btoaUrl = (bytes: number[]) =>
            btoa(String.fromCharCode(...bytes)).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
        const raw = (entries: [string, number[]][]) =>
            btoaUrl(entries.flatMap(([key, power]) => [...hexToBytes(key), ...power]));
        const [a, b] = ['11'.repeat(32), '22'.repeat(32)];
        expect(decodeRecoverySet(raw([[a, [1]], [b, [0xac, 0x02]]]))).toEqual([
            { key: a, power: 1 },
            { key: b, power: 300 },
        ]);
        for (const [why, text] of [
            ['a power in a longer form than its shortest', raw([[a, [0x81, 0x00]]])],
            ['a power of nothing', raw([[a, [0]]])],
            ['keys out of order', raw([[b, [1]], [a, [1]]])],
            ['a key twice', raw([[a, [1]], [a, [2]]])],
            ['an entry cut short', raw([[a, [0x81]]])],
            ['no entry', ''],
            ['a power past what a double holds', raw([[a, [0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x10]]])],
            ['padding', `${raw([[a, [1]]])}=`],
            ['a character outside the alphabet', raw([[a, [1]]]).replace('E', '+')],
        ] as const) {
            expect(decodeRecoverySet(text), why).toBeNull();
        }
        expect(decodeRecoverySet(raw([[a, [0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x0f]]]))).toEqual([
            { key: a, power: Number.MAX_SAFE_INTEGER },
        ]);
    });

});

/** A request's new set: two validators, the first holding twice the second's power. */
const SET = [
    { key: 'a1'.repeat(32), power: 2 },
    { key: 'b2'.repeat(32), power: 1 },
];
const REQ: RecoveryRequest = {
    from: 'edet-lan',
    height: 4242,
    appHash: 'ab'.repeat(32),
    to: 'edet-lan-2',
    fingerprint: setFingerprint(SET),
    set: SET,
    day: 20734,
};
const CODE = buildRecoveryRequest(REQ);

describe('the request code', () => {
    it('round-trips every field', () => {
        expect(CODE.startsWith('edet://recovery?')).toBe(true);
        expect(parseRecoveryRequest(CODE)).toEqual(REQ);
    });

    it('reads what the scanner hands over with stray whitespace, and hex in either case', () => {
        expect(parseRecoveryRequest(`  ${CODE}\n`)).toEqual(REQ);
        expect(parseRecoveryRequest(CODE.replace('ab'.repeat(32), 'AB'.repeat(32)))?.appHash).toBe(REQ.appHash);
    });

    it('carries a chain id the URL encoding must escape', () => {
        const req = { ...REQ, from: 'edet&lan=1', to: 'edet+lan/2' };
        expect(parseRecoveryRequest(buildRecoveryRequest(req))).toEqual(req);
    });

    const without = (k: string) => CODE.replace(new RegExp(`[?&]${k}=[^&]*`), (m) => (m.startsWith('?') ? '?' : '')).replace('?&', '?');
    const withField = (k: string, value: string) => CODE.replace(new RegExp(`([?&]${k}=)[^&]*`), `$1${value}`);

    it.each([
        ['another scheme', CODE.replace('edet://recovery?', 'edet://network?')],
        ['an assent code', buildAssentCode(3, 'ab'.repeat(32), 'cd'.repeat(64), 'edet-lan-2')],
        ['a buyer’s code', 'edet://buy?v=2&c=edet-lan'],
        ['no from', without('f')],
        ['no height', without('h')],
        ['no app hash', without('a')],
        ['no to', without('t')],
        ['no fingerprint', without('v')],
        ['no day', without('d')],
        ['no set', without('s')],
        ['a set its fingerprint does not name', withField('s', encodeRecoverySet([{ key: 'a1'.repeat(32), power: 3 }, SET[1]]))],
        ['a field named twice', `${CODE}&h=4242`],
        ['a field it does not name', `${CODE}&x=1`],
        ['an app hash a byte short', withField('a', 'ab'.repeat(31))],
        ['a fingerprint a byte long', withField('v', 'cd'.repeat(33))],
        ['a fingerprint that is not hex', withField('v', 'zz'.repeat(32))],
        ['another fingerprint over the same set', withField('v', 'cd'.repeat(32))],
        ['a ledger founded as itself', withField('t', 'edet-lan')],
        ['a chain id with a space', withField('f', 'edet%20lan')],
        ['a chain id with a control character', withField('t', 'edet%0Alan')],
        ['an empty chain id', withField('f', '')],
        ['a chain id longer than 64', withField('t', 'c'.repeat(65))],
        ['a negative height', withField('h', '-1')],
        ['a height that is not an integer', withField('h', '4242.5')],
        ['a height in another spelling', withField('h', '4.2e3')],
        ['a height a double cannot hold', withField('h', '9007199254740993')],
        ['a negative day', withField('d', '-3')],
        ['a day that is not an integer', withField('d', '20734.0')],
    ])('refuses %s', (_name, text) => {
        expect(parseRecoveryRequest(text)).toBeNull();
    });
});

describe('the assent code', () => {
    const KEY = 'ef'.repeat(32);
    const SIG = '01'.repeat(64);

    it('round-trips member, key, signature and the new chain', () => {
        const code = buildAssentCode(7, KEY, SIG, 'edet-lan-2');
        expect(code.startsWith('edet://recovery-assent?')).toBe(true);
        expect(parseAssentCode(code)).toEqual({ member: 7, keyHex: KEY, sigHex: SIG, to: 'edet-lan-2' });
    });

    it.each([
        ['a request code', CODE],
        ['no member', `edet://recovery-assent?k=${KEY}&s=${SIG}&t=c`],
        ['no signature', `edet://recovery-assent?m=7&k=${KEY}&t=c`],
        ['no chain', `edet://recovery-assent?m=7&k=${KEY}&s=${SIG}`],
        ['a key a byte short', `edet://recovery-assent?m=7&k=${'ef'.repeat(31)}&s=${SIG}&t=c`],
        ['a signature a byte short', `edet://recovery-assent?m=7&k=${KEY}&s=${'01'.repeat(63)}&t=c`],
        ['a negative member', `edet://recovery-assent?m=-7&k=${KEY}&s=${SIG}&t=c`],
        ['a member that is not an integer', `edet://recovery-assent?m=7.5&k=${KEY}&s=${SIG}&t=c`],
        ['a chain id with a space', `edet://recovery-assent?m=7&k=${KEY}&s=${SIG}&t=c%20d`],
        ['a field named twice', `edet://recovery-assent?m=7&m=8&k=${KEY}&s=${SIG}&t=c`],
    ])('refuses %s', (_name, text) => {
        expect(parseAssentCode(text)).toBeNull();
    });

    it('signs the request it was shown, for the member that signed, and nothing else', () => {
        const secret = hexToBytes('42'.repeat(32));
        const assent = parseAssentCode(signAssent(REQ, 9, secret))!;
        expect(assent.member).toBe(9);
        expect(assent.to).toBe(REQ.to);
        expect(assent.keyHex).toBe(bytesToHex(derivePublicKey(secret)));
        const sig = hexToBytes(assent.sigHex);
        const key = hexToBytes(assent.keyHex);
        expect(verifyDigest(sig, requestDigest(REQ, 9), key)).toBe(true);
        // Another member, another block or another new set is another digest.
        expect(verifyDigest(sig, requestDigest(REQ, 10), key)).toBe(false);
        expect(verifyDigest(sig, requestDigest({ ...REQ, height: REQ.height + 1 }, 9), key)).toBe(false);
        expect(verifyDigest(sig, requestDigest({ ...REQ, fingerprint: 'ce'.repeat(32) }, 9), key)).toBe(false);
    });
});

describe('the head the validators serve', () => {
    it('reads block and commitment from /head, and nothing from a body missing either', () => {
        const figures = headFigures({ height: 4242, app_hash: 'AB'.repeat(32), epoch: 3 });
        expect(headOf(figures)).toEqual({ height: 4242, appHash: 'ab'.repeat(32) });
        expect(headFigures({ height: 4242 })).toBeNull();
        expect(headFigures({ app_hash: 'ab'.repeat(32) })).toBeNull();
        expect(headFigures({ height: -1, app_hash: 'ab'.repeat(32) })).toBeNull();
        expect(headFigures({ height: 1, app_hash: 'ab'.repeat(31) })).toBeNull();
        expect(headFigures({ error: 'halted' })).toBeNull();
        expect(headFigures(null)).toBeNull();
        expect(headOf(null)).toBeNull();
    });

    it('classes the head against the request', () => {
        const at = { height: REQ.height, appHash: REQ.appHash };
        expect(headClass(REQ, null, null)).toBe('unconfirmed');
        expect(headClass(REQ, at, REQ.height)).toBe('confirmed');
        // The ledger moved on: it is still running.
        expect(headClass(REQ, { height: REQ.height + 3, appHash: 'ee'.repeat(32) }, REQ.height + 3)).toBe('contradicted');
        // The same height under another commitment: the request names another state.
        expect(headClass(REQ, { height: REQ.height, appHash: 'ee'.repeat(32) }, REQ.height)).toBe('contradicted');
        // Signed past the block by more than a third, whatever one class says.
        expect(headClass(REQ, at, REQ.height + 1)).toBe('contradicted');
        expect(headClass(REQ, null, REQ.height + 1)).toBe('contradicted');
        // Read at or below the block, with nothing confirmed: nothing is known.
        expect(headClass(REQ, null, REQ.height)).toBe('unconfirmed');
        expect(headClass(REQ, null, REQ.height - 5)).toBe('unconfirmed');
    });

    // The two shapes `headClass`'s comment names, run through the rule that
    // turns the validators' answers into a value and a height.
    describe('read through the validators’ quorum', () => {
        const key = (n: number) => n.toString(16).padStart(2, '0').repeat(32);
        const at = (h: number) => `${h}:${h === REQ.height ? REQ.appHash : 'ee'.repeat(32)}`;
        const read = (heights: number[]) => {
            const set = heights.map((_h, i) => ({ key: key(i + 1), power: 1 }));
            const answers = heights.map((h, i) => ({ key: key(i + 1), height: h, value: at(h) }));
            return { head: headOf(quorumValue(answers, set, (a, b) => a === b)), reference: referenceHeight(answers, set) };
        };

        it('three of six at the block and one each past it: one class names the block, the ledger moved on', () => {
            const h = REQ.height;
            // The control: two of seven past the block hold no more than a
            // third, so nothing says an honest validator got there.
            const { head, reference } = read([h, h, h, h, h, h + 1, h + 2]);
            expect(head).toEqual({ height: h, appHash: REQ.appHash });
            expect(reference).toBe(h);
            expect(headClass(REQ, head, reference)).toBe('confirmed');
            const moved = read([h, h, h, h + 1, h + 2, h + 3]);
            expect(moved.head).toEqual({ height: h, appHash: REQ.appHash });
            expect(moved.reference).toBe(h + 1);
            expect(headClass(REQ, moved.head, moved.reference)).toBe('contradicted');
        });

        it('validators split between two later blocks on a running ledger: no single value, and still contradicted', () => {
            const h = REQ.height;
            const { head, reference } = read([h + 5, h + 5, h + 6, h + 6]);
            expect(head).toBeNull();
            expect(headClass(REQ, head, reference)).toBe('contradicted');
        });

        /**
         * **A surviving, unwilling third names itself.** Four validators of
         * power 1: one is gone, one honest survivor serves the request's
         * block, and two that will not let the ledger be re-founded sign a
         * head ten blocks past it with a commitment of their own. They hold
         * half the power, so the reference is theirs and the card reads
         * contradicted, as it must for a ledger that may still run. The card
         * lists each node: the two that contradict are named, and a member
         * told by whoever runs the recovery that the ledger stopped at the
         * block reads again without their addresses, where nothing confirms
         * it and the request is signable after the warning.
         *
         * Mutation that bites: class a node by its block alone (the liars'
         * commitment at the request's height would pass), or count a key
         * outside the set.
         */
        it('names the nodes that contradict a request, and a read without them is no longer contradicted', () => {
            const h = REQ.height;
            const set = [1, 2, 3, 4].map((i) => ({ key: key(i), power: 1 }));
            const liar = (i: number) => ({ key: key(i), height: h + 10, value: `${h + 10}:${'99'.repeat(32)}` });
            const honest = { key: key(1), height: h, value: `${h}:${REQ.appHash}` };
            const all = [honest, liar(2), liar(3)];
            const reference = referenceHeight(all, set);
            expect(reference).toBe(h + 10);
            const head = headOf(quorumValue(all, set, (a, b) => a === b));
            expect(headClass(REQ, head, reference)).toBe('contradicted');

            const node = (url: string, a: { key: string; height: number; value: string } | null, inSet = true) => ({
                url,
                head: a ? headOf(a.value) : null,
                at: a ? a.height : null,
                inSet,
            });
            const listed = [
                node('http://a', honest),
                node('http://b', liar(2)),
                node('http://c', liar(3)),
                node('http://d', null),
            ];
            expect(listed.map((n) => nodeHeadClass(REQ, n))).toEqual(['agrees', 'contradicts', 'contradicts', 'uncounted']);
            // The request's block under another commitment contradicts it too.
            expect(nodeHeadClass(REQ, node('http://e', { key: key(2), height: h, value: `${h}:${'99'.repeat(32)}` }))).toBe(
                'contradicts',
            );
            // A key the set does not hold counts nothing, whatever it signed.
            expect(nodeHeadClass(REQ, node('http://f', liar(9), false))).toBe('uncounted');

            const without = [honest];
            const again = referenceHeight(without, set);
            expect(headClass(REQ, headOf(quorumValue(without, set, (a, b) => a === b)), again)).toBe('unconfirmed');
        });
    });
});

describe('recoveryVerdict', () => {
    const ok: RecoveryContext = {
        chainId: REQ.from,
        today: REQ.day,
        me: 3,
        mySeed: 500,
        head: { height: REQ.height, appHash: REQ.appHash },
        reference: REQ.height,
        lastSeen: null,
    };

    it.each<[string, Partial<RecoveryContext>, ReturnType<typeof recoveryVerdict>]>([
        ['the validators serve the block it names', {}, 'confirmed'],
        ['dated a day already past', { today: REQ.day + 40 }, 'confirmed'],
        ['nothing confirms the block', { head: null }, 'unconfirmed'],
        ['the validators serve a later block', { head: { height: REQ.height + 1, appHash: REQ.appHash } }, 'contradicted'],
        ['the validators serve another commitment', { head: { height: REQ.height, appHash: 'ee'.repeat(32) } }, 'contradicted'],
        ['more than a third signed past the block', { reference: REQ.height + 1 }, 'contradicted'],
        ['nothing confirms the block and too few answered', { head: null, reference: null }, 'unconfirmed'],
        ['this wallet reads another ledger', { chainId: 'edet-other' }, 'another-ledger'],
        ['this wallet declares no ledger', { chainId: null }, 'another-ledger'],
        ['dated a day not come yet', { today: REQ.day - 1 }, 'future'],
        ['no member to sign as', { me: null }, 'not-seed'],
        ['the member holds no seed', { mySeed: 0 }, 'not-seed'],
        ['the member’s seed is not known', { mySeed: null }, 'not-seed'],
        ['the device last saw the ledger confirmed at the block', { lastSeen: REQ.height }, 'confirmed'],
        ['the device last saw the ledger confirmed past the block', { lastSeen: REQ.height + 1 }, 'moved-on'],
        ['past it, and nothing confirms the block now (a set aged out)', { lastSeen: REQ.height + 1, head: null, reference: null }, 'moved-on'],
        ['past it, though the nodes serve the block now', { lastSeen: REQ.height + 1 }, 'moved-on'],
    ])('%s', (_name, change, verdict) => {
        expect(recoveryVerdict(REQ, { ...ok, ...change })).toBe(verdict);
    });

    it('says the first reason in order: the ledger, the day, the seed, then the head', () => {
        const worst = { chainId: 'edet-other', today: REQ.day - 1, mySeed: 0, head: { height: 1, appHash: 'ee'.repeat(32) } };
        expect(recoveryVerdict(REQ, { ...ok, ...worst })).toBe('another-ledger');
        expect(recoveryVerdict(REQ, { ...ok, ...worst, chainId: REQ.from })).toBe('future');
        expect(recoveryVerdict(REQ, { ...ok, ...worst, chainId: REQ.from, today: REQ.day })).toBe('not-seed');
        expect(recoveryVerdict(REQ, { ...ok, ...worst, chainId: REQ.from, today: REQ.day, mySeed: 1 })).toBe('contradicted');
        expect(recoveryVerdict(REQ, { ...ok, ...worst, chainId: REQ.from, today: REQ.day, mySeed: 1, lastSeen: REQ.height + 1 })).toBe('moved-on');
    });

    it('signs on a confirmed or an unconfirmed head and on nothing else', () => {
        expect(signable('confirmed')).toBe(true);
        expect(signable('unconfirmed')).toBe(true);
        for (const v of ['contradicted', 'another-ledger', 'future', 'not-seed', 'moved-on'] as const) expect(signable(v)).toBe(false);
    });
});

describe('calendarDay', () => {
    it('counts the kernel’s days: day N begins ten minutes past midnight UTC', () => {
        const start = (20734 * 86_400 + 600) * 1000;
        expect(calendarDay(start, 86_400, 600)).toBe(20734);
        expect(calendarDay(start - 1, 86_400, 600)).toBe(20733);
        expect(calendarDay(start + 86_400_000 - 1, 86_400, 600)).toBe(20734);
    });
});


/**
 * **A seed member's wallet remembers what re-founding it assented to**: two
 * re-foundings of one state split the community, so a request for a state the
 * member already signed as another chain, or under another validator set, is
 * told of it. The same request again, another block, and another member are
 * not. The record is kept in storage.
 *
 * Mutations that bite: leave the chain out of the match (another ledger's block
 * of the same height is told), leave the member out (a second identity on the
 * device is told of the first's), or compare only `to` (a new set under the
 * same chain id is told nothing).
 */
describe('the requests this device signed', () => {
    const REQ: RecoveryRequest = {
        from: 'edet-a',
        height: 7,
        appHash: 'ab'.repeat(32),
        to: 'edet-b',
        fingerprint: 'cd'.repeat(32),
        set: [],
        day: 20000,
    };

    beforeEach(() => signedRecoveries.set([]));

    it('is told nothing before anything is signed, and nothing of the same request again', () => {
        expect(earlierAssent(REQ, 3)).toBeNull();
        rememberAssent(REQ, 3);
        rememberAssent(REQ, 3);
        expect(get(signedRecoveries)).toHaveLength(1);
        expect(earlierAssent(REQ, 3)).toBeNull();
        expect(earlierAssent({ ...REQ, appHash: REQ.appHash.toUpperCase(), fingerprint: REQ.fingerprint.toUpperCase() }, 3)).toBeNull();
    });

    it('names an earlier assent to the same state as another chain, or under another set', () => {
        rememberAssent(REQ, 3);
        expect(earlierAssent({ ...REQ, to: 'edet-c' }, 3)?.to).toBe('edet-b');
        expect(earlierAssent({ ...REQ, fingerprint: 'ee'.repeat(32) }, 3)?.fingerprint).toBe('cd'.repeat(32));
    });

    it('is not told of another state, another ledger or another member', () => {
        rememberAssent(REQ, 3);
        const other = { ...REQ, to: 'edet-c' };
        expect(earlierAssent({ ...other, height: 8 }, 3)).toBeNull();
        expect(earlierAssent({ ...other, appHash: 'ef'.repeat(32) }, 3)).toBeNull();
        expect(earlierAssent({ ...other, from: 'edet-z' }, 3)).toBeNull();
        expect(earlierAssent(other, 4)).toBeNull();
        expect(earlierAssent(other, null)).toBeNull();
    });

    it('is kept for good, and bounded', () => {
        rememberAssent(REQ, 3);
        expect(JSON.parse(localStorage.getItem('edet-recoveries-signed') ?? 'null')).toEqual(get(signedRecoveries));
        for (let h = 100; h < 200; h++) rememberAssent({ ...REQ, height: h }, 3);
        expect(get(signedRecoveries).length).toBe(64);
        expect(get(signedRecoveries).at(-1)?.height).toBe(199);
    });
});
