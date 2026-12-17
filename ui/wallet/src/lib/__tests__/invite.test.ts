import { describe, expect, it } from 'vitest';

import { addressOfKey, buildAdmitQrPayload, originKey, parseAdmitInput, payeeKeyHex, payKeyMatchesAddress, payOrigin } from '../invite';

const KEY = 'ab'.repeat(32);

describe('admission QR payloads', () => {
    it('round-trips key and chain id through the payload', () => {
        const link = buildAdmitQrPayload('edet-dev-1', KEY);
        expect(parseAdmitInput(link)).toEqual({ keyHex: KEY, chainId: 'edet-dev-1' });
    });

    it('percent-encodes chain ids the URI would otherwise break on', () => {
        const chain = 'coöp ledger/2026&co';
        expect(parseAdmitInput(buildAdmitQrPayload(chain, KEY))).toEqual({ keyHex: KEY, chainId: chain });
    });

    it('lowercases the key on both ends', () => {
        expect(buildAdmitQrPayload('c', KEY.toUpperCase())).toContain(KEY);
        const link = `edet://join?c=c&k=${KEY.toUpperCase()}`;
        expect(parseAdmitInput(link)?.keyHex).toBe(KEY);
    });

    it('accepts a bare 64-hex key, with whitespace and any case', () => {
        expect(parseAdmitInput(`  ${KEY.toUpperCase()}  `)).toEqual({ keyHex: KEY, chainId: null });
    });

    it('accepts a link with no chain id as chain-unknown', () => {
        expect(parseAdmitInput(`edet://join?k=${KEY}`)).toEqual({ keyHex: KEY, chainId: null });
    });

    it('rejects everything else', () => {
        expect(parseAdmitInput('')).toBeNull();
        expect(parseAdmitInput('ab'.repeat(31))).toBeNull(); // short key
        expect(parseAdmitInput(`0x${'ab'.repeat(20)}`)).toBeNull(); // wallet address, not a key
        expect(parseAdmitInput(`edet://join?c=only-chain`)).toBeNull(); // link without key
        expect(parseAdmitInput(`edet://join?k=${'zz'.repeat(32)}`)).toBeNull(); // non-hex key
        expect(parseAdmitInput(`https://example.com/?k=${KEY}`)).toBeNull(); // foreign scheme
    });
});

import { buildPayQrPayload, inviteMessage, inviteWire, mintInvite, parsePayInput } from '../invite';
import { bytesToHex, derivePublicKey, verifyDigest } from '../crypto';

describe('the seller invitation', () => {
    it('signs the cross-pinned message bytes', () => {
        // The same fixed inputs as `serve/pending.rs`'s
        // `invite_message_matches_the_cross_pinned_vector`.
        const msg = inviteMessage('edet-dev-1', '01'.repeat(32), 1_700_000_000, '0a'.repeat(16));
        expect(bytesToHex(msg)).toBe(
            '656465742d696e766974652d76310a656465742d6465762d310a303130313031303130313031303130313031303130313031303130313031303130313031303130313031303130313031303130313031303130313031303130310a313730303030303030300a3061306130613061306130613061306130613061306130613061306130613061',
        );
    });

    it('mints an invitation the inviting key verifies', () => {
        const secret = new Uint8Array(32).fill(5);
        const inv = mintInvite(secret, 'edet-dev-1', 1_800_000_000);
        expect(inv.keyHex).toBe(bytesToHex(Uint8Array.from(derivePublicKey(secret))));
        const msg = inviteMessage('edet-dev-1', inv.keyHex, inv.notAfterSecs, inv.nonceHex);
        expect(verifyDigest(inviteWire(inv).signature, msg, inviteWire(inv).key)).toBe(true);
        // Not for another chain, and not with the expiry moved.
        expect(verifyDigest(inviteWire(inv).signature, inviteMessage('other', inv.keyHex, inv.notAfterSecs, inv.nonceHex), inviteWire(inv).key)).toBe(false);
        expect(verifyDigest(inviteWire(inv).signature, inviteMessage('edet-dev-1', inv.keyHex, inv.notAfterSecs + 1, inv.nonceHex), inviteWire(inv).key)).toBe(false);
    });

    it('rides the pay QR and comes back whole', () => {
        const inv = mintInvite(new Uint8Array(32).fill(6), 'coöp ledger/2026&co', 1_800_000_000);
        const address = `0x${'ab'.repeat(20)}`;
        const payload = buildPayQrPayload('coöp ledger/2026&co', address, inv);
        expect(parsePayInput(payload)).toEqual({ address, chainId: 'coöp ledger/2026&co', invite: inv, validatorSet: null, hubs: [], origin: null });
    });

    it('is a bare address without an invitation, which is not a pay payload', () => {
        const address = `0x${'ab'.repeat(20)}`;
        expect(buildPayQrPayload('c', address, null)).toBe(address);
        expect(parsePayInput(address)).toBeNull();
    });

    it('drops a damaged invitation but keeps the address', () => {
        const inv = mintInvite(new Uint8Array(32).fill(7), 'c', 1_800_000_000);
        const address = `0x${'cd'.repeat(20)}`;
        const payload = buildPayQrPayload('c', address, inv).replace(/s=[0-9a-f]+/, 's=abc');
        expect(parsePayInput(payload)).toEqual({ address, chainId: 'c', invite: null, validatorSet: null, hubs: [], origin: null });
        expect(parsePayInput(`edet://pay?c=c&a=notanaddress`)).toBeNull();
        expect(parsePayInput(`edet://join?c=c&k=${'ab'.repeat(32)}`)).toBeNull();
    });
});

/**
 * A key's address on a chain, derived as `State::address_of` derives it. The
 * vectors are that definition computed independently (Python's `hashlib`):
 * `sha256(b"edet-addr-v4" + len(chain).to_bytes(8, "big") + chain +
 * len(key).to_bytes(8, "big") + key)[:20]`; the first is the one the ledger
 * pins (chain `edet-dev`, key `[7; 32]`).
 */
describe('addressOfKey', () => {
    it('derives the ledger\'s address for a key on a chain', () => {
        expect(addressOfKey('edet-dev', '07'.repeat(32))).toBe('0x143bfff97438ec89bfd6961207ead7571823648f');
        const counting = Array.from({ length: 32 }, (_, i) => i.toString(16).padStart(2, '0')).join('');
        expect(addressOfKey('edet-dev', counting)).toBe('0x311505e88d066658aefd773357caf7a8f5d61beb');
    });

    it('binds the address to the chain: one key on two ledgers is two accounts', () => {
        expect(addressOfKey('edet-other', '07'.repeat(32))).toBe('0x5d7e8652a6cb5737aa61b80fb5934469e726db3c');
        expect(addressOfKey('edet-other', '07'.repeat(32))).not.toBe(addressOfKey('edet-dev', '07'.repeat(32)));
    });

    it('is what a pay QR\'s two halves are checked with', () => {
        expect(addressOfKey('c', '07'.repeat(32))).not.toBe(addressOfKey('c', '08'.repeat(32)));
    });
});

/**
 * A pay QR names an address AND carries the seller's key; a buyer with no
 * account names the seller by the key. The two must be one person, or the
 * debt is booked to somebody other than the address the buyer was shown.
 */
describe('a pay QR whose key is not its address', () => {
    it('is refused, and one whose halves agree is used', () => {
        const inv = mintInvite(new Uint8Array(32).fill(7), 'c', 1_800_000_000);
        const own = addressOfKey('c', inv.keyHex);
        const somebodyElse = '0x' + '12'.repeat(20);
        expect(payKeyMatchesAddress(parsePayInput(buildPayQrPayload('c', own, inv))!)).toBe(true);
        expect(payKeyMatchesAddress(parsePayInput(buildPayQrPayload('c', somebodyElse, inv))!)).toBe(false);
    });

    it('is checked on the chain the code names: the same key\'s address on another ledger is not this one', () => {
        const inv = mintInvite(new Uint8Array(32).fill(7), 'c', 1_800_000_000);
        const elsewhere = addressOfKey('d', inv.keyHex);
        expect(payKeyMatchesAddress(parsePayInput(buildPayQrPayload('c', elsewhere, inv))!)).toBe(false);
    });

    it('has nothing to disagree with when it carries no key', () => {
        expect(
            payKeyMatchesAddress({ address: '0x' + '12'.repeat(20), chainId: 'c', invite: null, validatorSet: null, hubs: [], origin: null }),
        ).toBe(true);
    });
});

/**
 * **After a guardian rotation the account keeps its address** and signs with
 * another key, so the code carries the key it was seated with (`o=`): the
 * address derives from that, a payer names the seller by it (it still reaches
 * the account), and the invitation stays signed by the current key.
 */
describe('a pay code after a rotation', () => {
    const seatedWith = 'aa'.repeat(32);
    const inv = mintInvite(new Uint8Array(32).fill(7), 'c', 1_800_000_000);
    const address = addressOfKey('c', seatedWith);
    const member = { keys: [inv.keyHex], retired_keys: [seatedWith] };

    it('carries the origin key where the address is not the current key\'s, and only there', () => {
        expect(payOrigin('c', address, inv.keyHex, member)).toBe(seatedWith);
        // Not rotated: the current key derives the address, and no o= rides.
        expect(payOrigin('c', addressOfKey('c', inv.keyHex), inv.keyHex, { keys: [inv.keyHex] })).toBeNull();
        // The origin is the first key retired, else the first key.
        expect(originKey(member)).toBe(seatedWith);
        expect(originKey({ keys: [inv.keyHex] })).toBe(inv.keyHex);
        expect(originKey({})).toBeNull();
        // A served origin that does not derive the address is no origin.
        expect(payOrigin('c', address, inv.keyHex, { keys: [inv.keyHex], retired_keys: ['bb'.repeat(32)] })).toBeNull();
    });

    it('reads o= back, checks the address against it, and names the seller by it', () => {
        const parsed = parsePayInput(buildPayQrPayload('c', address, inv, null, [], payOrigin('c', address, inv.keyHex, member)))!;
        expect(parsed.origin).toBe(seatedWith);
        expect(parsed.invite?.keyHex).toBe(inv.keyHex);
        expect(payKeyMatchesAddress(parsed)).toBe(true);
        expect(payeeKeyHex(parsed)).toBe(seatedWith);
        // Without o=, the current key does not derive the address: refused.
        expect(payKeyMatchesAddress({ ...parsed, origin: null })).toBe(false);
        // An o= that does not derive the address is refused as well.
        expect(payKeyMatchesAddress({ ...parsed, origin: 'bb'.repeat(32) })).toBe(false);
        // An o= that is no key is dropped with nothing else.
        const garbled = buildPayQrPayload('c', address, inv).concat('&o=zz');
        expect(parsePayInput(garbled)!.origin).toBeNull();
        // And without one, the seller is named by the invitation's key.
        expect(payeeKeyHex({ ...parsed, origin: null })).toBe(inv.keyHex);
    });
});

/**
 * The seller's confirmed validator set rides in the pay QR beside the chain
 * id, so a newcomer anchors on the seller they are buying from.
 */
describe('a pay QR carrying the validator set', () => {
    it('round-trips the fingerprint, and drops one that is not 32 bytes of hex', () => {
        const inv = mintInvite(new Uint8Array(32).fill(7), 'c', 1_800_000_000);
        const own = addressOfKey('c', inv.keyHex);
        const v = 'ef'.repeat(32);
        expect(parsePayInput(buildPayQrPayload('c', own, inv, v))!.validatorSet).toBe(v);
        expect(parsePayInput(buildPayQrPayload('c', own, inv, 'ef'.repeat(31)))!.validatorSet).toBeNull();
        expect(parsePayInput(buildPayQrPayload('c', own, inv))!.validatorSet).toBeNull();
    });
});
