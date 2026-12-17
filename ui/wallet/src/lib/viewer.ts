/**
 * **Who is reading**: the viewer credential every authenticated read carries
 * (the paper's §Implementation), signed on this device per request.
 *
 * One signature per read, over the method, the path and its query, the body
 * as it goes on the wire, a timestamp and a fresh nonce, under the chain the
 * member declared. The node admits each verified signature once inside its
 * 60-second window (`crates/node/src/serve/replay.rs`), so a credential read
 * off the wire is already spent, and one moved onto another body does not
 * verify. There is no bearer token: one minted from a signature is a
 * credential anybody on the path can replay for its whole lifetime.
 *
 * Two shapes, one signed message. `memberCredential` names the acting
 * member's id and is what `lib/api/transport.ts` puts on every read the screen makes;
 * `keyProof` names a KEY, for the two reads whose caller has no member id yet
 * (`whois` and `pendingListByKey` during onboarding). Either carries what
 * opens the answer, which comes back sealed to the key that signed the read
 * (`lib/sealed.ts`).
 *
 * **A credential names the node it is for.** Each node keeps its own replay
 * cache, so a credential read off the wire and presented at every other
 * validator would be fresh at each. The signed message carries the consensus
 * key that attested this device's last read from the URL the request goes to
 * (`configureNodeKeys`, `api/transport.ts::attestedNodeKey`), and a node that does not
 * hold that key refuses the credential before it checks the signature. A URL
 * no key of the validator set has attested from yet, a follower and a network
 * with no set are signed with the line empty: such a credential is good at any
 * node once.
 */

import { get, writable } from 'svelte/store';
import { sha256 } from '@noble/hashes/sha2';

import { derivePublicKey, signDigest } from './crypto';
import { heldSecret } from './actors';
import type { Opener } from './sealed';

const VIEWER_HEADER = 'x-edet-viewer';
const VIEWER_SIG_HEADER = 'x-edet-viewer-sig';
const VIEWER_TS_HEADER = 'x-edet-viewer-ts';
const VIEWER_NONCE_HEADER = 'x-edet-viewer-nonce';
const VIEWER_NODE_HEADER = 'x-edet-viewer-node';

/** The body of a request that carries none: every read. */
const NO_BODY = new Uint8Array(0);

export function nowUnixSecs(): number {
    return Math.floor(Date.now() / 1000);
}

/**
 * The chain a viewer credential authenticates against: the DECLARED one.
 *
 * A credential binds to the chain the member chose — the network entry's
 * declared id, or the one typed beside a `custom` URL — exactly as a
 * transaction does (`submit.ts::signingChainId`), and never to the id the node
 * reports: a node that names the chain would choose which ledger this member's
 * signature authenticates on. Set by the poll (`lib/node.ts`) once the node
 * has confirmed it serves that chain (`viewerChainFor`), and EMPTY while it
 * has not, or when no chain is declared — in which case nothing is signed and
 * reads stay anonymous. Kept here because `node.ts` imports this module and
 * not the other way round.
 */
export const viewerChain = writable<string>('');

/**
 * The chain a viewer credential may be signed for, given what the member
 * declared and what the node reported: the declared id when the two agree,
 * and `''` — sign nothing — when either is missing or they differ. A node
 * reporting another chain is not one this device authenticates to, and a
 * credential signed for the declared chain and handed to it could be relayed
 * to a node that does serve it.
 */
export function viewerChainFor(declared: string | null, reported: string | null | undefined): string {
    if (!declared || !reported) return '';
    return declared === reported ? declared : '';
}

/**
 * **The consensus key of the node at `base`** (hex), as the validators' set
 * vouched for it: the key that attested this device's last attested read from
 * that URL, on `chain`; `null` where none has. Wired by `lib/node.ts` over
 * `api/transport.ts::attestedNodeKey` (this module is imported by that one's wiring, not
 * the other way round).
 */
type NodeKeys = (base: string, chain: string) => string | null;
let nodeKeyOf: NodeKeys = () => null;

/** Wire what a credential is bound to. Call once. */
export function configureNodeKeys(keys: NodeKeys): void {
    nodeKeyOf = keys;
}

/** The node line a credential for `base` signs: its consensus key, or `''`. */
function nodeFor(base: string | undefined, chain: string): string {
    return (base !== undefined && nodeKeyOf(base, chain)) || '';
}

/** The exact bytes a signed read request covers — byte-for-byte the same
 *  message `crates/node/src/serve/auth.rs::viewer_auth_message` recomputes and
 *  verifies against.
 *
 *  The domain tag and the chain id are bindings rather than decoration: the tag
 *  says what kind of thing was signed, and the chain says which ledger it
 *  authenticates against, so a credential captured in transit does not read as
 *  this member on every other chain where the same key is a member.
 *
 *  **The nonce is what makes the credential single-use.** The node admits each
 *  verified signature once inside its window, so a credential read off the wire
 *  is already spent — and Ed25519 is deterministic, so without a fresh nonce
 *  two honest reads of one path in one second would carry the identical
 *  signature and the node would refuse the second.
 *
 *  **`target` is the path AND its query**, exactly as the request carries it:
 *  the node verifies over the request target, so a page of
 *  `/members?after=500` is signed as that page. Over the path alone, a reader
 *  of the wire could re-point a signed page (`?after=` rewritten under a
 *  credential that still verified) and this device's own read was then refused
 *  as a replay.
 *
 *  **`body` is the bytes the request carries ON THE WIRE**, signed as their
 *  SHA-256, hex: nothing for a read, and for a dry run the body as posted, the
 *  sealed envelope where it goes sealed (`api/transport.ts::postSealed` seals first and
 *  signs what it sends). The node digests what arrived before it opens
 *  anything, so over the method and target alone a reader of the wire could put
 *  another draft under this device's credential and spend its dry run, and the
 *  honest one was then refused as a replay.
 *
 *  **`node` is the consensus key (hex) of the node the request is for**, or
 *  nothing: the node refuses a credential that names a key it does not hold,
 *  so a credential captured on the way to one node is not good at the others.
 *
 *  Pinned against the node by generated vectors (`key-proof.test.ts`,
 *  `just attest-fixture-check`). */
export function viewerAuthMessage(
    method: string,
    target: string,
    body: Uint8Array,
    ts: number,
    nonce: string,
    node: string = '',
): Uint8Array {
    return new TextEncoder().encode(
        `edet-view-v5\n${get(viewerChain)}\n${node}\n${method} ${target}\n${toHex(sha256(body))}\n${ts}\n${nonce}`,
    );
}

/** 16 bytes from the platform CSPRNG, hex — a fresh one per credential.
 *
 *  From `crypto.getRandomValues` rather than a counter or a clock: what it has
 *  to be is unpredictable to whoever is reading the wire, and a counter this
 *  device restarts is neither. */
export function viewerNonce(): string {
    const bytes = new Uint8Array(16);
    crypto.getRandomValues(bytes);
    return toHex(bytes);
}

/** A credential for one request, and what opens the answer to it: the key
 *  that signed, its seed, and the chain it was signed on. */
export interface SignedRead {
    headers: Record<string, string>;
    opener: Opener;
}

/**
 * The credential for one request by `memberId`, or `undefined` when there is
 * nothing to sign with: no secret held for `memberId`, or no declared chain
 * confirmed (`viewerChain`). Undefined reads as anonymous, which is what the
 * screen gets before the vault opens.
 *
 * Built per request because it is bound to that request's method, path,
 * query and `body` (the bytes as sent; a read carries none), and for the node
 * at `base` where this device knows its key, and spent at its first
 * presentation; the same function signs the screen's own reads and the
 * ones put to the other declared nodes, so no node can tell a read that is
 * checked from one that fills a screen.
 */
export function memberCredential(
    memberId: number,
    method: string,
    path: string,
    body: Uint8Array = NO_BODY,
    base?: string,
): SignedRead | undefined {
    const secret = heldSecret(memberId);
    const chain = get(viewerChain);
    if (!secret || !chain) return undefined;
    const ts = nowUnixSecs();
    const nonce = viewerNonce();
    const node = nodeFor(base, chain);
    return {
        headers: {
            [VIEWER_HEADER]: String(memberId),
            [VIEWER_SIG_HEADER]: toHex(signDigest(viewerAuthMessage(method, path, body, ts, nonce, node), secret)),
            [VIEWER_TS_HEADER]: String(ts),
            [VIEWER_NONCE_HEADER]: nonce,
            ...(node ? { [VIEWER_NODE_HEADER]: node } : {}),
        },
        opener: { key: Uint8Array.from(derivePublicKey(secret)), secret, chain },
    };
}

/** Hex, lowercase, no `0x` — the encoding both viewer headers use. */
function toHex(bytes: ArrayLike<number>): string {
    return Array.from(bytes, (b) => b.toString(16).padStart(2, '0')).join('');
}

/**
 * A viewer credential that names the KEY this device holds instead of a
 * member id — for the two moments where no member id exists to name.
 *
 * Onboarding is the whole reason this form exists. A device restoring from a
 * recovery phrase has re-derived its key and is asking the ledger which
 * membership holds it; a freshly created identity is polling for its own
 * admission. Neither knows an id, so the id-addressed header is out of reach
 * and this is the only credential either flow can present.
 *
 * Same signed message, same window, same single use, same binding to one
 * path and query as `memberCredential`: the node verifies both through one
 * path (`crates/node/src/serve/auth.rs::Credential`), and a proof over a key
 * no member holds resolves to anonymous rather than an error, so the
 * admission poll can keep asking until a sponsor acts. A key proof signs a
 * read, so the body it binds is none.
 *
 * Returned as loose parts rather than HTTP headers so `lib/api/transport.ts` maps them
 * onto the request, which is what keeps this module out of an import cycle
 * with it.
 */
export interface KeyProof {
    /** The public key being proven, hex. */
    key: string;
    sig: string;
    ts: number;
    /** The 16 random bytes this credential is bound to, hex. */
    nonce: string;
    /** The consensus key of the node it is for, hex, or `''` for none. */
    node?: string;
    /** What opens the answer, sealed to this key. Never sent. */
    opener: Opener;
}

/**
 * A key proof, or `undefined` while there is no chain to bind it to
 * (`viewerChain`): the read then goes anonymous, which is what an undeclared
 * or mismatched network gets, rather than a signature over the empty chain.
 */
export function keyProof(
    pubkey: ArrayLike<number>,
    secret: Uint8Array,
    method: string,
    path: string,
    ts: number = nowUnixSecs(),
    base?: string,
): KeyProof | undefined {
    const chain = get(viewerChain);
    if (!chain) return undefined;
    const nonce = viewerNonce();
    const node = nodeFor(base, chain);
    return {
        key: toHex(pubkey),
        sig: toHex(signDigest(viewerAuthMessage(method, path, NO_BODY, ts, nonce, node), secret)),
        ts,
        nonce,
        node,
        opener: { key: Uint8Array.from(pubkey), secret, chain },
    };
}
