/**
 * The digest this device signs, computed HERE.
 *
 * **A wallet that asks a node what to sign is not a wallet.** The app embeds
 * no node: it reads one the member CHOOSES, and `custom` in `networks.ts` is
 * any URL a member can be talked into typing. A client that fetched its signing
 * payload from that node would be handed whatever the node liked — the digest
 * of `Sale { seller: attacker, buyer: victim, amount: 10000 }` under a
 * nonce and window of the node's choosing — and would return a valid signature
 * over it. `/tx/check` is no defence, because the same node answers it. The
 * trust the client extends a node is that it can withhold and omit and never
 * forge, and asking it what to sign gives that away.
 *
 * So this file is the normative encoding, re-implemented. That is a real cost —
 * two encoders that must agree byte for byte — and it is paid the way this tree
 * pays such costs everywhere else: with a cross-pin whose vectors are generated
 * by the Rust side (`crates/node/examples/tx_digest_fixture.rs`), pinned here
 * (`__tests__/tx-digest.test.ts`), and gated in CI (`just tx-digest-check`).
 * Drift in either encoder goes red instead of quietly opening the hole.
 *
 * The encoding is `bincode` 1.3 with its default configuration. The normative
 * statement of it — and the ONE place the Rust side names that dependency — is
 * `crates/state/src/codec.rs`; this is its reimplementation:
 *
 *   - integers fixed-width, little-endian; `f64` as IEEE-754 LE;
 *   - an enum variant as its declaration index, `u32` LE, then its fields;
 *   - `Vec`, `String`, `BTreeSet`, `BTreeMap` prefixed by a `u64` LE count;
 *   - a fixed-size array (`[u8; 32]`) as its bytes, with NO prefix;
 *   - `Option` as one byte, 0 or 1, then the value; a `bool` as one byte, 0 or 1;
 *   - structs and tuples as their fields in declaration order.
 *
 * And the digest is `sha256(TX_DOMAIN || len(chain_id) u64 LE || chain_id ||
 * codec::encode((tx, nonce, not_after_epoch)))` — `block.rs::tx_digest`. The length
 * prefix on the chain id is not decoration: without it `"ab"` followed by one
 * payload collides with `"a"` followed by another that starts with `b`.
 */

import { sha256 } from '@noble/hashes/sha256';

import type { ArbTermsView, Evidence, Key, Party, Tx } from './api';

/** `crates/node/src/block.rs::TX_DOMAIN`. */
const TX_DOMAIN = 'edet-tx-v1';

/**
 * **The longest validity window an envelope may claim**, in epochs past the
 * ledger's epoch: `edet_kernel::constants::MAX_TX_LIFETIME_EPOCHS`, which
 * `apply` enforces (`ET-TX-003`) and the replay cache is sized by. It is also
 * the window this device gives every envelope it opens, so no honest entry
 * reaches further than this past the epoch the ledger had when it was opened
 * and the epoch only grows.
 */
export const NOT_AFTER_WINDOW_EPOCHS = 30;

/**
 * Whether an entry's window reaches further than the ledger admits, read off
 * the served epoch. A served entry that does is made up: no ledger takes it,
 * and a bookkeeping keyed on its `not_after_epoch` would never run out. An
 * epoch not yet known judges nothing, and a reading a day behind the opener's
 * refuses its entry until the next poll.
 */
export function windowTooLong(notAfterEpoch: number, epoch: number | undefined): boolean {
    return epoch !== undefined && notAfterEpoch - epoch > NOT_AFTER_WINDOW_EPOCHS;
}

/** A growable little-endian byte writer — the whole of the encoder's state. */
class Out {
    private parts: Uint8Array[] = [];
    private len = 0;

    bytes(b: Uint8Array | number[]): void {
        const a = b instanceof Uint8Array ? b : Uint8Array.from(b);
        this.parts.push(a);
        this.len += a.length;
    }

    u8(n: number): void {
        this.bytes(Uint8Array.of(n & 0xff));
    }

    /**
     * A `bool`, one byte, 0 or 1. Anything else is refused: a missing dial
     * read as off would sign a vote nobody chose.
     */
    bool(b: unknown): void {
        if (typeof b !== 'boolean') throw new TxEncodeError(`${String(b)} is not a bool`);
        this.u8(b ? 1 : 0);
    }

    u32(n: number): void {
        const b = new Uint8Array(4);
        new DataView(b.buffer).setUint32(0, n, true);
        this.bytes(b);
    }

    /**
     * A `u64`, written from a JS number. Exact for everything the alphabet
     * carries — contract and member ids, epochs, powers, counts — and it
     * REFUSES anything past `Number.MAX_SAFE_INTEGER` rather than writing a
     * rounded value: a silently rounded id would produce a digest that signs a
     * transaction nobody meant.
     */
    u64(n: number): void {
        if (!Number.isSafeInteger(n) || n < 0) {
            throw new TxEncodeError(`${n} is not a u64 this encoder can represent exactly`);
        }
        const b = new Uint8Array(8);
        new DataView(b.buffer).setBigUint64(0, BigInt(n), true);
        this.bytes(b);
    }

    f64(n: number): void {
        const b = new Uint8Array(8);
        new DataView(b.buffer).setFloat64(0, n, true);
        this.bytes(b);
    }

    /** A bincode enum variant tag: its declaration index as a `u32` LE. */
    variant(index: number): void {
        this.u32(index);
    }

    /** A length-prefixed sequence: `u64` count, then the elements. */
    seq<T>(items: readonly T[], write: (x: T) => void): void {
        this.u64(items.length);
        for (const x of items) write(x);
    }

    /** A fixed-size byte array: the bytes, no prefix. */
    fixed(bytes: Key, expected: number): void {
        if (bytes.length !== expected) {
            throw new TxEncodeError(`expected ${expected} bytes, got ${bytes.length}`);
        }
        this.bytes(bytes);
    }

    finish(): Uint8Array {
        const out = new Uint8Array(this.len);
        let at = 0;
        for (const p of this.parts) {
            out.set(p, at);
            at += p.length;
        }
        return out;
    }
}

/**
 * The encoder refused to encode. Thrown rather than returned, and never
 * caught into a fallback: a transaction whose digest cannot be computed is one
 * this device must not sign, and asking the node for it is the hole this file
 * exists to keep shut.
 */
export class TxEncodeError extends Error {
    constructor(message: string) {
        super(`transaction encoding: ${message}`);
        this.name = 'TxEncodeError';
    }
}

/** `Party`: `Member(MemberId)` is 0, `Key([u8; 32])` is 1. */
function party(o: Out, p: Party): void {
    if ('Member' in p) {
        o.variant(0);
        o.u64(p.Member);
    } else {
        o.variant(1);
        o.fixed(p.Key, 32);
    }
}

/**
 * `Evidence` (`crates/state/src/types.rs`, protocol 12): the path asked and the
 * body served (both length-prefixed), the 16 raw nonce bytes, then the
 * attestations as bincode writes a `Vec<(Key, u64, [u8; 64])>`: a `u64` count
 * and, per element, a 32-byte key, the partner height that validator's node
 * answered at (`u64` LE) and a 64-byte signature, none prefixed. The evidence
 * carries no height of its own: each attestation is verified at its own.
 */
function evidence(o: Out, e: Evidence): void {
    const path = new TextEncoder().encode(e.path);
    o.u64(path.length);
    o.bytes(path);
    o.u64(e.body.length);
    o.bytes(e.body);
    o.fixed(e.nonce, 16);
    o.seq(e.attestations, ([key, height, sig]) => {
        o.fixed(key, 32);
        o.u64(height);
        o.fixed(sig, 64);
    });
}

/** A `String` as the codec writes it: a `u64` byte count, then the UTF-8. */
function text(o: Out, s: string): void {
    const b = new TextEncoder().encode(s);
    o.u64(b.length);
    o.bytes(b);
}

/**
 * A `Vec<String>`, a corridor send's route: a `u64` count, then each chain id
 * as `text`, in the order given (the order IS the route). Anything but a list
 * of strings is refused.
 */
function texts(o: Out, list: unknown): void {
    if (!Array.isArray(list) || list.some((x) => typeof x !== 'string')) {
        throw new TxEncodeError('a route is a list of chain ids');
    }
    o.seq(list as string[], (s) => text(o, s));
}

/** A partner set, `Vec<(Key, u64)>`: the list as given, never sorted. */
function partnerSet(o: Out, set: unknown): void {
    o.seq(set as [Key, number][], ([key, power]) => {
        o.fixed(key, 32);
        o.u64(power);
    });
}

/**
 * `Option<ArbTerms>`. `arbiters` is a `BTreeSet<MemberId>`, so it encodes as a
 * length-prefixed sequence of DISTINCT ids in ASCENDING order — a set's
 * iteration order is part of its encoding, and a client that sent them in click
 * order, or with a repeat the set drops as it decodes, would compute a
 * different digest from the one the node checks.
 */
function arbTerms(o: Out, t: ArbTermsView | null): void {
    if (t === null || t === undefined) {
        o.u8(0);
        return;
    }
    o.u8(1);
    const arbiters = [...new Set(t.arbiters)].sort((a, b) => a - b);
    o.seq(arbiters, (a) => o.u64(a));
    o.u32(t.quorum);
    o.u64(t.window_epochs);
    o.f64(t.award_cap);
}

/**
 * `Option<OfflineTerms>` (protocol 25): absent or `null` is `None`, as the
 * node reads a missing field; else the pass's epoch, a `u64`, then the
 * stretch of the buyer's count, `lo` then `hi`, each a `u64`.
 */
function offlineOpt(o: Out, t: unknown): void {
    if (t === null || t === undefined) {
        o.u8(0);
        return;
    }
    const terms = t as { pass_epoch: number; stretch: { lo: number; hi: number } };
    o.u8(1);
    o.u64(terms.pass_epoch);
    o.u64(terms.stretch.lo);
    o.u64(terms.stretch.hi);
}

/**
 * `ParamKey`, in declaration order (`crates/state/src/types.rs`): the index is
 * the bincode variant a `ParamChange` signs, so a key appended to the enum is
 * appended here, never inserted. The generated vectors name only some keys, so
 * `tx-digest.test.ts` reads this list against the Rust enum itself.
 */
export const PARAM_KEYS = [
    'RiskK',
    'SealAmounts',
    'BondFraction',
    'StakeDecay',
    'SeedRate',
    'CoverHorizon',
    'FadeTerms',
    'SeatFraction',
    'StakeFraction',
    'PassLife',
    'CoverWindow',
] as const;

/** `ProposalKind`, in declaration order. */
function proposalKind(o: Out, kind: Record<string, unknown>): void {
    const [name, body] = Object.entries(kind)[0] ?? [];
    const fields = (body ?? {}) as Record<string, unknown>;
    switch (name) {
        case 'ParamChange': {
            o.variant(0);
            const key = PARAM_KEYS.indexOf(fields.key as (typeof PARAM_KEYS)[number]);
            if (key < 0) throw new TxEncodeError(`unknown ParamKey ${String(fields.key)}`);
            o.variant(key);
            o.f64(fields.value as number);
            return;
        }
        case 'Redenominate':
            o.variant(1);
            o.u64(fields.num as number);
            o.u64(fields.den as number);
            return;
        case 'Suspend':
            o.variant(2);
            o.u64(fields.member as number);
            return;
        case 'Unsuspend':
            o.variant(3);
            o.u64(fields.member as number);
            return;
        case 'ValidatorPower':
            o.variant(4);
            o.u64(fields.member as number);
            o.u64(fields.power as number);
            return;
        case 'SeedAmendment':
            o.variant(5);
            o.f64(fields.amount as number);
            return;
        case 'OpenCorridor':
            o.variant(6);
            text(o, fields.partner_chain_id as string);
            partnerSet(o, fields.partner_set);
            o.u64(fields.partner_height as number);
            o.u64(fields.partner_unit as number);
            // Whether this community forwards onward to the partner from the
            // opening (protocol 13).
            o.bool(fields.forwarding);
            return;
        case 'CloseCorridor':
            o.variant(7);
            text(o, fields.partner_chain_id as string);
            return;
        case 'RepointCorridor':
            o.variant(8);
            text(o, fields.partner_chain_id as string);
            text(o, fields.new_chain_id as string);
            partnerSet(o, fields.partner_set);
            o.u64(fields.partner_height as number);
            o.u64(fields.partner_unit as number);
            o.bool(fields.forwarding);
            return;
        case 'CorridorRate':
            o.variant(9);
            text(o, fields.partner_chain_id as string);
            o.u64(fields.rate_ppb as number);
            return;
        case 'CorridorForwards':
            o.variant(10);
            text(o, fields.partner_chain_id as string);
            o.bool(fields.forwarding);
            return;
        default:
            throw new TxEncodeError(`unknown ProposalKind ${String(name)}`);
    }
}

/**
 * `Tx`, in declaration order (`crates/state/src/tx.rs`). The order IS the
 * encoding, so this switch is written in that order and not alphabetically:
 * reordering it silently changes what every signature covers.
 */
export function encodeTx(tx: Tx): Uint8Array {
    const o = new Out();
    writeTx(o, tx);
    return o.finish();
}

function writeTx(o: Out, tx: Tx): void {
    const anyTx = tx as Record<string, Record<string, unknown>>;
    const name = Object.keys(anyTx)[0];
    const f = anyTx[name] ?? {};
    switch (name) {
        case 'RegisterGuardians':
            o.variant(0);
            o.u64(f.member as number);
            // `guardians: Vec<MemberId>` on the wire — a Vec, not a set, so it
            // is encoded exactly as given rather than sorted.
            o.seq(f.guardians as number[], (g) => o.u64(g));
            o.u32(f.threshold as number);
            o.u64(f.veto_window_epochs as number);
            return;
        case 'RotateRequest':
            o.variant(1);
            o.u64(f.member as number);
            o.seq(f.new_keys as Key[], (k) => o.fixed(k, 32));
            return;
        case 'RotateVeto':
            o.variant(2);
            o.u64(f.member as number);
            return;
        case 'RotateFinalize':
            o.variant(3);
            o.u64(f.member as number);
            return;
        case 'SetConsensusKey': {
            o.variant(4);
            o.u64(f.member as number);
            const key = f.key as Key | null;
            if (key === null || key === undefined) {
                o.u8(0);
            } else {
                o.u8(1);
                o.fixed(key, 32);
            }
            // The key's proof of possession: 64 bytes, no prefix, the last
            // field of the variant (zeros beside a retirement).
            o.fixed(f.proof as Key, 64);
            return;
        }
        case 'Exit':
            o.variant(5);
            o.u64(f.member as number);
            return;
        case 'ListBeneficiaries':
            o.variant(6);
            o.u64(f.supporter as number);
            o.seq(f.entries as [number, number][], ([id, w]) => {
                o.u64(id);
                o.f64(w);
            });
            return;
        case 'Sale':
            o.variant(7);
            party(o, f.seller as Party);
            party(o, f.buyer as Party);
            o.f64(f.amount as number);
            o.u64(f.maturity_epochs as number);
            arbTerms(o, (f.arb ?? null) as ArbTermsView | null);
            // What a purchase made with no node answering adds (protocol 25).
            offlineOpt(o, f.offline);
            return;
        case 'DeclareSeed':
            o.variant(8);
            o.u64(f.member as number);
            o.f64(f.seed as number);
            return;
        case 'Extend':
            o.variant(9);
            o.u64(f.contract as number);
            o.u64(f.new_maturity_epoch as number);
            return;
        case 'MarkExpired':
            o.variant(10);
            o.u64(f.contract as number);
            return;
        case 'ArbAttest':
            o.variant(11);
            o.u64(f.contract as number);
            o.u64(f.arbiter as number);
            o.f64(f.amount as number);
            return;
        case 'Propose':
            o.variant(12);
            o.u64(f.author as number);
            proposalKind(o, f.kind as Record<string, unknown>);
            return;
        case 'Assent':
            o.variant(13);
            o.u64(f.member as number);
            o.u64(f.proposal as number);
            return;
        case 'ForfeitBonds':
            o.variant(14);
            o.u64(f.member as number);
            return;
        case 'Withdraw':
            o.variant(15);
            o.u64(f.author as number);
            o.u64(f.proposal as number);
            return;
        case 'CorridorSend':
            o.variant(16);
            o.u64(f.sender as number);
            text(o, f.partner as string);
            o.fixed(f.beneficiary as Key, 32);
            o.f64(f.amount as number);
            o.u64(f.maturity_epochs as number);
            // The chains past the partner the payment goes on to (protocol
            // 13), empty for a payment to the partner's own member.
            texts(o, f.route);
            return;
        case 'CorridorMirror':
            o.variant(17);
            text(o, f.partner as string);
            o.u64(f.n as number);
            evidence(o, f.evidence as Evidence);
            party(o, f.seller as Party);
            o.u64(f.maturity_epochs as number);
            // The rate the seller signs, which the ledger holds the mirror to
            // (`ET-COR-014`): a rate moved since the signature refuses it.
            o.u64(f.rate_ppb as number);
            return;
        // A refusal and a settlement name no number (protocol 13): each acts on
        // every number its page names.
        case 'CorridorRefuse':
            o.variant(18);
            text(o, f.partner as string);
            evidence(o, f.evidence as Evidence);
            return;
        case 'CorridorSettle':
            o.variant(19);
            text(o, f.partner as string);
            evidence(o, f.evidence as Evidence);
            return;
        case 'CorridorSetUpdate':
            o.variant(20);
            text(o, f.partner as string);
            evidence(o, f.evidence as Evidence);
            return;
        case 'CorridorPartnerUnit':
            o.variant(21);
            text(o, f.partner as string);
            evidence(o, f.evidence as Evidence);
            return;
        // A hub's crank nobody signs; the wallet never builds one, and knows
        // its bytes so a digest over it is computed here like any other.
        case 'CorridorForward':
            o.variant(22);
            text(o, f.partner as string);
            o.u64(f.n as number);
            evidence(o, f.evidence as Evidence);
            return;
        // A pending exit called off (protocol 25).
        case 'Stay':
            o.variant(23);
            o.u64(f.member as number);
            return;
        default:
            throw new TxEncodeError(`unknown transaction ${String(name)}`);
    }
}

/**
 * The bytes this device signs: `sha256(TX_DOMAIN || len(chain_id) || chain_id
 * || bincode((tx, nonce, not_after_epoch)))`.
 *
 * `nonce` is a fixed `[u8; 16]`, so it carries no length prefix.
 */
export function txDigestLocal(chainId: string, tx: Tx, nonce: number[], notAfterEpoch: number): Uint8Array {
    if (nonce.length !== 16) throw new TxEncodeError(`a nonce is 16 bytes, got ${nonce.length}`);
    const o = new Out();
    o.bytes(new TextEncoder().encode(TX_DOMAIN));
    const chain = new TextEncoder().encode(chainId);
    o.u64(chain.length);
    o.bytes(chain);
    writeTx(o, tx);
    o.fixed(nonce, 16);
    o.u64(notAfterEpoch);
    return sha256(o.finish());
}

/** Lowercase hex, the shape `/pending` serves a digest in. */
export function toHex(bytes: Uint8Array): string {
    return Array.from(bytes)
        .map((b) => b.toString(16).padStart(2, '0'))
        .join('');
}
