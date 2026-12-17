/**
 * The wallet's half of the sealed envelope, pinned against the node's
 * (`crates/node/src/serve/sealed.rs`) by generated vectors: a signed read's
 * answer and a submission travel sealed to a key, and the two sides must agree
 * on every byte of the envelope or nothing a member signs for can be read.
 */
import { describe, expect, it } from 'vitest';
import { ed25519, x25519 } from '@noble/curves/ed25519';

import { PAD_CEILING, PAD_FLOOR, SealedAnswerError, openAnswer, openSealed, padJson, paddedLength, seal, sealWith, type Opener } from '../sealed';
import { bytesToHex, derivePublicKey, hexToBytes } from '../crypto';

// --------------------------------- fixtures from the Rust implementation ----

export const SEALED_VECTORS = [
    { chain: 'edet-fixture-chain', seed: '0707070707070707070707070707070707070707070707070707070707070707', to: 'ea4a6c63e29c520abef5507b132ec5f9954776aebebe7b92421eea691446d22c', toX25519: '761d88ec830413919dfe9d4d1d56f17e653c8c994082df5b137b90a0ae6edf74', eph: '1111111111111111111111111111111111111111111111111111111111111111', nonce: '222222222222222222222222222222222222222222222222', plaintext: '7b226964223a322c2264656274223a353030302e307d', envelope: '7b227365616c6564223a227631222c22746f223a2265613461366336336532396335323061626566353530376231333265633566393935343737366165626562653762393234323165656136393134343664323263222c2265706b223a2237623465393039626265376666653434633436356132323030333764363038656533353839376433316566393732663037663734383932636230663733663133222c226e6f6e6365223a22323232323232323232323232323232323232323232323232323232323232323232323232323232323232323232323232222c22626f78223a2234373061326539643531303031633763643732663134363733393934306537623563613435633030396664306162316536373965333930663331633431313439353539613232666133626539227d' },
    { chain: 'x', seed: '0707070707070707070707070707070707070707070707070707070707070707', to: 'ea4a6c63e29c520abef5507b132ec5f9954776aebebe7b92421eea691446d22c', toX25519: '761d88ec830413919dfe9d4d1d56f17e653c8c994082df5b137b90a0ae6edf74', eph: '1111111111111111111111111111111111111111111111111111111111111111', nonce: '222222222222222222222222222222222222222222222222', plaintext: '7b226964223a322c2264656274223a353030302e307d', envelope: '7b227365616c6564223a227631222c22746f223a2265613461366336336532396335323061626566353530376231333265633566393935343737366165626562653762393234323165656136393134343664323263222c2265706b223a2237623465393039626265376666653434633436356132323030333764363038656533353839376433316566393732663037663734383932636230663733663133222c226e6f6e6365223a22323232323232323232323232323232323232323232323232323232323232323232323232323232323232323232323232222c22626f78223a2232333035383166616630646631373433636636306666643937633166333836306661633862366566666666663231623731646339626230626235653034613934376239356135333934386561227d' },
    { chain: 'edet-fixture-chain', seed: '0909090909090909090909090909090909090909090909090909090909090909', to: 'fd1724385aa0c75b64fb78cd602fa1d991fdebf76b13c58ed702eac835e9f618', toX25519: 'ede2393fe2defd0ff703799841c699b03fd634a9b9c411ed760df7bce5d5c267', eph: '3333333333333333333333333333333333333333333333333333333333333333', nonce: '444444444444444444444444444444444444444444444444', plaintext: '5b5d', envelope: '7b227365616c6564223a227631222c22746f223a2266643137323433383561613063373562363466623738636436303266613164393931666465626637366231336335386564373032656163383335653966363138222c2265706b223a2237623064343764393334323766383331313136303738316337633733336664383966383839373061656634393064386161306565313961346362386131623134222c226e6f6e6365223a22343434343434343434343434343434343434343434343434343434343434343434343434343434343434343434343434222c22626f78223a22653339393462333362376562663366613439336364643766323964333531306465313438227d' },
    { chain: 'edet-fixture-chain', seed: '0707070707070707070707070707070707070707070707070707070707070707', to: 'ea4a6c63e29c520abef5507b132ec5f9954776aebebe7b92421eea691446d22c', toX25519: '761d88ec830413919dfe9d4d1d56f17e653c8c994082df5b137b90a0ae6edf74', eph: '5555555555555555555555555555555555555555555555555555555555555555', nonce: '666666666666666666666666666666666666666666666666', plaintext: '7b226e6f7465223a22636166c3a920f09f9880227d', envelope: '7b227365616c6564223a227631222c22746f223a2265613461366336336532396335323061626566353530376231333265633566393935343737366165626562653762393234323165656136393134343664323263222c2265706b223a2233386162363634626438366637376437653636626464396165303739323931336139346664386233336131323630303237653462343663316634383834633637222c226e6f6e6365223a22363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636363636222c22626f78223a226333623537643731623864306131643534646236666638363632383533383637303838313962353034366631313466303633343436396231643131376666656664376262363436646365227d' },
];


// ---------------------------------------------------------------- the pin ----

const opener = (seed: string, chain: string): Opener => {
    const secret = hexToBytes(seed);
    return { key: Uint8Array.from(derivePublicKey(secret)), secret, chain };
};
const text = (b: Uint8Array) => new TextDecoder().decode(b);
const fault = (f: () => unknown): string | null => {
    try {
        f();
        return null;
    } catch (e) {
        return e instanceof SealedAnswerError ? e.fault : `threw ${String(e)}`;
    }
};

describe('the key a member is sealed to', () => {
    /** Mutation that bites: take the X25519 secret straight from the seed
     *  rather than from its SHA-512; the public halves stop matching. */
    it.each(SEALED_VECTORS)('is the Montgomery form of its Ed25519 key, on both halves ($chain)', (v) => {
        const to = hexToBytes(v.to);
        expect(bytesToHex(ed25519.utils.toMontgomery(to))).toBe(v.toX25519);
        expect(bytesToHex(x25519.getPublicKey(ed25519.utils.toMontgomerySecret(hexToBytes(v.seed))))).toBe(v.toX25519);
    });
});

describe('the envelope', () => {
    it.each(SEALED_VECTORS)('is byte for byte the node\'s for the same inputs ($chain)', (v) => {
        const env = sealWith(v.chain, hexToBytes(v.to), hexToBytes(v.plaintext), hexToBytes(v.eph), hexToBytes(v.nonce));
        expect(bytesToHex(env)).toBe(v.envelope);
    });

    it.each(SEALED_VECTORS)('opens what the node sealed, for the key it names ($chain)', (v) => {
        expect(bytesToHex(openSealed(hexToBytes(v.envelope), opener(v.seed, v.chain)))).toBe(v.plaintext);
    });

    /** The associated data and the key derivation both bind the chain: an
     *  envelope read on another ledger does not open. */
    it('does not open on another chain, or with a byte of the box changed', () => {
        const v = SEALED_VECTORS[0];
        expect(fault(() => openSealed(hexToBytes(v.envelope), opener(v.seed, `${v.chain}-other`)))).toBe('unopenable');
        const env = JSON.parse(text(hexToBytes(v.envelope)));
        env.box = env.box.slice(0, -2) + (env.box.endsWith('00') ? '01' : '00');
        expect(fault(() => openSealed(new TextEncoder().encode(JSON.stringify(env)), opener(v.seed, v.chain)))).toBe('unopenable');
    });

    it('is refused when it names a key this device does not hold', () => {
        const v = SEALED_VECTORS[0];
        expect(fault(() => openSealed(hexToBytes(v.envelope), opener('09'.repeat(32), v.chain)))).toBe('not-mine');
    });

    it('round-trips a fresh seal, and two seals of one body differ', () => {
        const me = opener('07'.repeat(32), 'edet-x');
        const body = new TextEncoder().encode('{"debt":12.5}');
        const a = seal('edet-x', me.key, body);
        const b = seal('edet-x', me.key, body);
        expect(bytesToHex(a)).not.toBe(bytesToHex(b));
        expect(text(openSealed(a, me))).toBe('{"debt":12.5}');
    });
});

describe('the padding of a JSON body', () => {
    /** The node's rule (`sealed.rs::padded_len`), case by case: the same
     *  table is asserted there. Mutation that bites: take the floor out of
     *  `paddedLength`; the first rows pad to 1, 32 and 29. */
    it.each([
        [0, 512],
        [1, 512],
        [28, 512],
        [512, 512],
        [513, 1024],
        [2049, 4096],
        [5000, 8192],
        [16384, 16384],
    ])('is the next power of two over the floor: %i bytes weigh %i', (length, padded) => {
        expect(paddedLength(length)).toBe(padded);
        expect(PAD_FLOOR).toBe(512);
    });

    it('is spaces after the document, which JSON.parse skips, and the document is the same', () => {
        const body = new TextEncoder().encode('{"awaiting_me":[],"mine":[]}');
        const padded = padJson(body);
        expect(padded.length).toBe(PAD_FLOOR);
        expect(JSON.parse(text(padded))).toEqual(JSON.parse(text(body)));
        expect(Array.from(padded.slice(body.length)).every((b) => b === 0x20)).toBe(true);
    });

    /** A request the node would refuse for its padding is not padded: the
     *  envelope is hex of the body, and the node's limit is 64 KiB. */
    it('leaves a body as it is where padding it would pass the ceiling', () => {
        const big = new TextEncoder().encode(`[${'1,'.repeat(PAD_CEILING / 2)}1]`);
        expect(big.length).toBeGreaterThan(PAD_CEILING);
        expect(padJson(big)).toBe(big);
    });

    it('seals to the size class, not the size: two bodies of one class weigh the same on the wire', () => {
        const me = opener('07'.repeat(32), 'edet-x');
        const short = seal('edet-x', me.key, padJson(new TextEncoder().encode('{}')));
        const longer = seal('edet-x', me.key, padJson(new TextEncoder().encode(`{"a":"${'x'.repeat(400)}"}`)));
        expect(short.length).toBe(longer.length);
        expect(JSON.parse(text(openSealed(longer, me))).a.length).toBe(400);
    });
});

describe('openAnswer: what an honest node sends this device', () => {
    const v = SEALED_VECTORS[0];
    const me = opener(v.seed, v.chain);

    it('opens a signed read\'s envelope and passes an anonymous read through', () => {
        expect(bytesToHex(openAnswer('v1', hexToBytes(v.envelope), me))).toBe(v.plaintext);
        expect(text(openAnswer(null, new TextEncoder().encode('{}')))).toBe('{}');
    });

    /** **Never silently a null.** A signed read answered in the clear has put
     *  the member's figures on the wire; an envelope nobody asked for is not
     *  an answer to read. Both throw, and the transport strikes the node.
     *
     *  Mutation that bites: return the bytes as they came when the header is
     *  missing; the first case below passes the clear answer through. */
    it('refuses a signed read answered in the clear, and an envelope to an anonymous read', () => {
        expect(fault(() => openAnswer(null, new TextEncoder().encode('{}'), me))).toBe('unsealed');
        expect(fault(() => openAnswer('v1', hexToBytes(v.envelope)))).toBe('unexpected');
        expect(fault(() => openAnswer('v1', new TextEncoder().encode('{"debt":1}'), me))).toBe('malformed');
    });
});
