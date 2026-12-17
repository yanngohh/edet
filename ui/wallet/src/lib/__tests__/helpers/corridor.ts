/**
 * A corridor's mirror request as the node serves it, built from the pieces the
 * tests vary: a row of the partner's line, the page that carries it, the
 * evidence that carries the page, the transaction and the entry. Shared by the
 * corridor tests so each case names only what it changes.
 */
import type { CorridorView, Evidence, PendingEntryView } from '../../api';
import { toHex, txDigestLocal } from '../../txdigest';
import { attestDigest as attestDigestOf } from '../../attest';
import { bytesToHex as bytesToHexOf, derivePublicKey as derivePublicKeyOf, signDigest as signDigestOf } from '../../crypto';

/** The chain this device signs for under the `local` network. */
export const OURS = 'edet-dev';
/** The partner chain the payment comes from. */
export const PARTNER = 'edet-partner';
/** The key the partner's send names, and the member's own key. */
export const KEY = Array(32).fill(0xb9);
export const KEY_HEX = 'b9'.repeat(32);

/** One number of the partner's line, as a page carries it: by default the send the mirror is about. */
export function sendRow(over: Record<string, unknown> = {}): Record<string, unknown> {
    return {
        n: 3,
        sender: 12,
        beneficiary: KEY_HEX,
        amount_minor: 4250,
        day: 100,
        status: 'sent',
        ...over,
    };
}

/** A page of the partner's line toward this chain, its rows from `from` on, as `GET /corridor/<ours>/sends` serves it. */
export function pageOf(from: number, rows: Record<string, unknown>[], over: Record<string, unknown> = {}): Record<string, unknown> {
    return {
        partner: OURS,
        chain_id: PARTNER,
        from,
        next_send: from + rows.length,
        sends: rows,
        ...over,
    };
}

/** The path a page is asked at: from its first number, as many numbers as it holds (one at least). */
export function pagePath(from: number, limit: number, reader: string = OURS): string {
    return `/corridor/${reader}/sends?from=${from}&limit=${limit}`;
}

/**
 * The evidence carrying `page`, at the path the page was asked at (read off
 * the page; bytes that are not a page are carried at the page of number 3).
 */
export function evidenceOf(page: Record<string, unknown> | string, over: Partial<Evidence> = {}): Evidence {
    const text = typeof page === 'string' ? page : JSON.stringify(page);
    const path =
        typeof page === 'object' && typeof page.from === 'number' && Array.isArray(page.sends)
            ? pagePath(page.from, Math.max(1, page.sends.length))
            : pagePath(3, 1);
    return {
        path,
        body: Array.from(new TextEncoder().encode(text)),
        nonce: Array(16).fill(5),
        // Each attestation at its own node's height (protocol 12).
        attestations: [
            [Array(32).fill(0xe1), 42, Array(64).fill(0x5a)],
            [Array(32).fill(0xe2), 43, Array(64).fill(0xa5)],
        ],
        ...over,
    };
}

export function mirrorTx(over: Record<string, unknown> = {}): Record<string, any> {
    return {
        CorridorMirror: {
            partner: PARTNER,
            n: 3,
            evidence: evidenceOf(pageOf(3, [sendRow()])),
            seller: { Member: 1 },
            maturity_epochs: 30,
            // The rate the seller signs, the corridor's in force (protocol 12).
            rate_ppb: RATE,
            ...over,
        },
    };
}

export const NONCE = Array.from({ length: 16 }, (_, i) => i + 1);
export const NOT_AFTER = 130;

/** The rate this ledger's corridor to the partner pays at, in the tests: 0.98 of a unit here for one of theirs. */
export const RATE = 980_000_000;
/** What the partner's 42.50 pays here at `RATE`: floor(4250 × 0.98) = 4165. */
export const PAID_MINOR = 4165;

/** The corridor this ledger lists to the partner, as `/corridors` serves it. */
export function corridorRow(over: Partial<CorridorView> = {}): CorridorView {
    return {
        partner: PARTNER,
        row: 5,
        status: 'open',
        fingerprint: 'f'.repeat(64),
        partner_height: 1,
        recorded_epoch: 0,
        next_send: 0,
        next_mirror: 3,
        handled_ahead: 0,
        forwards_pending: 0,
        sends_in_flight: 0,
        forwarding: false,
        rate_ppb: RATE,
        partner_unit: 100_000,
        unit_height: 1,
        partner_rate_ppb: null,
        partner_forwarding: null,
        ...over,
    };
}

/** The entry the node opens for the beneficiary: the corridor row (member 5) opened it. */
export function mirrorEntry(tx: Record<string, any> = mirrorTx(), over: Partial<PendingEntryView> = {}): PendingEntryView {
    return {
        digest: toHex(txDigestLocal(OURS, tx as never, NONCE, NOT_AFTER)),
        tx,
        nonce: NONCE,
        not_after_epoch: NOT_AFTER,
        required: tx.CorridorMirror ? [tx.CorridorMirror.seller] : [],
        min_sigs: 1,
        initiator: 5,
        opener: { Member: 5 },
        created_secs: 0,
        signed_by: [],
        corridor: { partner: PARTNER, n: 3, rate_ppb: RATE, amount_paid_minor: PAID_MINOR },
        ...over,
    } as PendingEntryView;
}

/**
 * **One answer of a partner's node, signed as its validator signs**: the body
 * as bytes, the nonce it was asked with, and an `x-edet-attest` header by
 * `secret` at `height` over exactly those bytes, under `chain`.
 */
export function partnerAnswerOf(
    url: string,
    path: string,
    body: unknown,
    secret: Uint8Array,
    height: number,
    chain = PARTNER,
): import('../../api').PartnerAnswer {
    const bytes = new TextEncoder().encode(JSON.stringify(body));
    const nonce = new Uint8Array(16).fill(url.length % 251);
    const digest = attestDigestOf(chain, height, 'GET', path, nonce, bytes);
    const sig = signDigestOf(digest, secret);
    return { url, nonce, body: bytes, header: `${height}.${bytesToHexOf(derivePublicKeyOf(secret))}.${bytesToHexOf(sig)}` };
}
