/**
 * **The sealed envelope: the one place its format is named in the wallet.**
 *
 * A read that carries this device's signed credential comes back SEALED to
 * the key that signed it, whatever the body is, and an anonymous read comes
 * back in the clear (`crates/node/src/serve/sealed.rs`, the normative side,
 * pinned against this file by generated vectors in `just attest-fixture-check`).
 * A submission travels the other way, sealed to the consensus key of the
 * validator whose node it posts to.
 *
 * - **Key agreement is X25519 on the recipient's Ed25519 key**: its X25519
 *   public key is the Montgomery form of its Ed25519 key, its X25519 secret
 *   the clamped first half of SHA-512 of its seed (`ed25519.utils.toMontgomery`
 *   and `toMontgomerySecret`),
 *   so a member is sealed to with the key it signs with and holds no second
 *   one. The sender draws a fresh ephemeral X25519 key pair per envelope.
 * - **The key** is HKDF-SHA256 over the shared secret, salt
 *   `epk ‖ recipient X25519 key`, info `edet-sealed-v1 ‖ chain id`, 32 bytes.
 * - **The cipher** is XChaCha20-Poly1305 with a random 24-byte nonce and the
 *   associated data `edet-sealed-v1 ‖ recipient Ed25519 key ‖ chain id`.
 * - **The envelope** is `{"sealed":"v1","to":…,"epk":…,"nonce":…,"box":…}`,
 *   lowercase hex throughout, served with `x-edet-sealed: v1`.
 *
 * Sealing is confidentiality, never integrity: anybody can seal to a public
 * key, so what makes an answer a figure to believe is still the validators'
 * attestations, which sign the envelope as it was served (`lib/attest.ts`).
 *
 * **A JSON body is padded before it is sealed** (`padJson`): the envelope is
 * hex of the box, so its length is the body's to the byte, and the wire told a
 * queue empty from a queue holding a draft, a member from nobody, a draft that
 * passed from one refused. The body gains trailing spaces up to the next power
 * of two over a floor, which every JSON reader skips; nothing signs the padded
 * bytes (a credential signs the envelope), so it is no part of the format, and
 * the node pads its answers the same way (`sealed.rs::pad_json`).
 *
 * Pure functions over bytes, like `attest.ts`: no stores, no network.
 */
import { xchacha20poly1305 } from '@noble/ciphers/chacha';
import { ed25519, x25519 } from '@noble/curves/ed25519';
import { hkdf } from '@noble/hashes/hkdf';
import { sha256 } from '@noble/hashes/sha2';

import { bytesToHex, hexToBytes } from './crypto';

/** The header that says a body is a sealed envelope, and its one value. */
export const SEALED_HEADER = 'x-edet-sealed';
export const SEALED_VERSION = 'v1';
const DOMAIN = new TextEncoder().encode('edet-sealed-v1');

/** The least a padded body weighs, in bytes (`sealed.rs::PAD_FLOOR`): the
 *  smallest power of two that brings an empty queue and a queue of one draft,
 *  a lookup and a dry run to one size; what a poll weighs. */
export const PAD_FLOOR = 512;

/** The most a wallet's own request is padded to. The node refuses a body past
 *  64 KiB and the envelope is hex of it, so a request padded past this could
 *  be refused for the padding; no request a wallet writes comes near it. */
export const PAD_CEILING = 16384;

/** The length a body of `length` bytes is padded to: the next power of two,
 *  never under `PAD_FLOOR`. */
export function paddedLength(length: number): number {
    let padded = PAD_FLOOR;
    while (padded < length) padded *= 2;
    return padded;
}

/** `body`, a JSON document, followed by the spaces that bring it to
 *  `paddedLength`, or as it is where that would pass `PAD_CEILING`. */
export function padJson(body: Uint8Array): Uint8Array {
    const length = paddedLength(body.length);
    if (length > PAD_CEILING) return body;
    const out = new Uint8Array(length).fill(0x20);
    out.set(body);
    return out;
}

/** What opens an envelope addressed to this device: the Ed25519 key it is
 *  addressed to, the seed behind it, and the chain the credential that asked
 *  for it was signed on. */
export interface Opener {
    key: Uint8Array;
    secret: Uint8Array;
    chain: string;
}

/** Why an answer is not one an honest node sends this device. */
export type SealedFault = 'unsealed' | 'unexpected' | 'malformed' | 'not-mine' | 'unopenable';

export class SealedAnswerError extends Error {
    constructor(public readonly fault: SealedFault) {
        super(`sealed answer refused: ${fault}`);
        this.name = 'SealedAnswerError';
    }
}

function concat(...parts: Uint8Array[]): Uint8Array {
    const out = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
    let at = 0;
    for (const p of parts) {
        out.set(p, at);
        at += p.length;
    }
    return out;
}

function cipherKey(shared: Uint8Array, epk: Uint8Array, toX: Uint8Array, chain: string): Uint8Array {
    return hkdf(sha256, shared, concat(epk, toX), concat(DOMAIN, new TextEncoder().encode(chain)), 32);
}

function associated(to: Uint8Array, chain: string): Uint8Array {
    return concat(DOMAIN, to, new TextEncoder().encode(chain));
}

/** `seal` with the ephemeral secret and the nonce given: the vectors' path. */
export function sealWith(chain: string, to: Uint8Array, plaintext: Uint8Array, eph: Uint8Array, nonce: Uint8Array): Uint8Array {
    const toX = ed25519.utils.toMontgomery(to);
    const epk = x25519.getPublicKey(eph);
    const shared = x25519.getSharedSecret(eph, toX);
    const box = xchacha20poly1305(cipherKey(shared, epk, toX, chain), nonce, associated(to, chain)).encrypt(plaintext);
    // Key order is the serialisation order, pinned against the node's byte for byte.
    const envelope = { sealed: SEALED_VERSION, to: bytesToHex(to), epk: bytesToHex(epk), nonce: bytesToHex(nonce), box: bytesToHex(box) };
    return new TextEncoder().encode(JSON.stringify(envelope));
}

/** Seal `plaintext` to the Ed25519 key `to` on `chain`, with a fresh
 *  ephemeral key and nonce from the platform CSPRNG. */
export function seal(chain: string, to: Uint8Array, plaintext: Uint8Array): Uint8Array {
    const eph = new Uint8Array(32);
    const nonce = new Uint8Array(24);
    crypto.getRandomValues(eph);
    crypto.getRandomValues(nonce);
    return sealWith(chain, to, plaintext, eph, nonce);
}

function field(env: Record<string, unknown>, name: string, len?: number): Uint8Array {
    const v = env[name];
    if (typeof v !== 'string' || !/^[0-9a-f]*$/.test(v)) throw new SealedAnswerError('malformed');
    const bytes = hexToBytes(v);
    if (len !== undefined && bytes.length !== len) throw new SealedAnswerError('malformed');
    return bytes;
}

/** Open an envelope addressed to `opener.key`, or throw why not. */
export function openSealed(bytes: Uint8Array, opener: Opener): Uint8Array {
    let env: Record<string, unknown>;
    try {
        env = JSON.parse(new TextDecoder().decode(bytes));
    } catch {
        throw new SealedAnswerError('malformed');
    }
    if (!env || typeof env !== 'object' || env.sealed !== SEALED_VERSION) throw new SealedAnswerError('malformed');
    const to = field(env, 'to', 32);
    const epk = field(env, 'epk', 32);
    const nonce = field(env, 'nonce', 24);
    const box = field(env, 'box');
    if (bytesToHex(to) !== bytesToHex(opener.key)) throw new SealedAnswerError('not-mine');
    try {
        const toX = ed25519.utils.toMontgomery(to);
        const shared = x25519.getSharedSecret(ed25519.utils.toMontgomerySecret(opener.secret), epk);
        return xchacha20poly1305(cipherKey(shared, epk, toX, opener.chain), nonce, associated(to, opener.chain)).decrypt(box);
    } catch {
        throw new SealedAnswerError('unopenable');
    }
}

/**
 * Is `bytes` an envelope, read off the BODY alone? What an answer a key of
 * the known set attested is routed by (`api/transport.ts::answerBody`): the attestation
 * signs the body as served and never the `x-edet-sealed` header, so the header
 * is whatever the path left of it.
 */
export function bodyIsSealed(bytes: Uint8Array): boolean {
    try {
        const env = JSON.parse(new TextDecoder().decode(bytes));
        return !!env && typeof env === 'object' && env.sealed === SEALED_VERSION;
    } catch {
        return false;
    }
}

/**
 * **The body of an answer, as the node meant this device to read it.** A read
 * this device signed (`opener` given) must come back sealed to the key that
 * signed it; one it did not sign must come back in the clear. Anything else
 * is an answer no honest node sends — a signed read answered in the clear has
 * already put the member's figures on the wire — and it throws, never reads
 * as nothing.
 *
 * `sealedHeader` routes and the body decides: an envelope is opened only when
 * the header says it is one AND it parses as one.
 */
export function openAnswer(sealedHeader: string | null, bytes: Uint8Array, opener?: Opener): Uint8Array {
    const sealed = sealedHeader === SEALED_VERSION;
    if (opener === undefined) {
        if (sealed) throw new SealedAnswerError('unexpected');
        return bytes;
    }
    if (!sealed) throw new SealedAnswerError('unsealed');
    return openSealed(bytes, opener);
}
