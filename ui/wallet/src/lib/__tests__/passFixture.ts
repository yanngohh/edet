/**
 * **A pass as a validator writes and signs it**, for the tests that need one
 * signed by keys they hold: the bytes laid out as `Pass::to_bytes` lays them
 * out (pinned against the node by `pass.test.ts`'s generated vectors), and
 * each signer's signature over their digest.
 */
import { bytesToHex, derivePublicKey, hexToBytes, signDigest } from '../crypto';
import { passDigest, type Pass, type ShownPass } from '../pass';

/** A key's hex, from its seed. */
export const keyOf = (seed: Uint8Array): string => bytesToHex(Uint8Array.from(derivePublicKey(seed)));

/** A pass's bytes, written as `Pass::to_bytes` writes them. */
export function passBytes(p: Pass): Uint8Array {
    const enc = new TextEncoder();
    const u64 = (n: number) => {
        const out = new Uint8Array(8);
        new DataView(out.buffer).setBigUint64(0, BigInt(n), true);
        return out;
    };
    const chain = enc.encode(p.chainId);
    const parts = [
        enc.encode('edet-pass-v1'),
        u64(chain.length),
        chain,
        u64(p.member),
        u64(p.keys.length),
        ...p.keys.map(hexToBytes),
        u64(p.readEpoch),
        u64(p.goodUntil),
        u64(p.top),
        u64(p.ceiling),
    ];
    const out = new Uint8Array(parts.reduce((n, x) => n + x.length, 0));
    let at = 0;
    for (const x of parts) {
        out.set(x, at);
        at += x.length;
    }
    return out;
}

/** The pass as a buyer shows it, signed by each of `signers`. */
export function shownBy(p: Pass, signers: Uint8Array[]): ShownPass {
    const bytes = passBytes(p);
    return {
        bytes: bytesToHex(bytes),
        signers: signers.map((s) => ({ key: keyOf(s), sig: bytesToHex(Uint8Array.from(signDigest(passDigest(bytes), s))) })),
    };
}
