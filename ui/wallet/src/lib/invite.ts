/**
 * The admission QR: how a newcomer's public key travels to their sponsor
 * without anyone retyping 64 hex characters.
 *
 * The onboarding share screen renders this payload as a QR the sponsor
 * scans from the admit page; the copyable text next to it stays the BARE
 * key, because "invite link" reads backwards — it is the JOINER who sends
 * it — and a URI pasted into a chat explains nothing. The QR payload is a
 * custom-scheme URI rather than the bare key so it can carry the chain id
 * alongside: an admission signs the newcomer onto ONE ledger, and the
 * sponsor's app should refuse a code minted on a different community's
 * ledger rather than admit a key whose holder expects to be somewhere else.
 *
 * Deliberately NOT registered as an OS deep link: nothing here needs the
 * URI to open the app — both ends of the exchange are already inside it —
 * and scheme registration would be attack surface (any page could poke
 * admission UI open) for a convenience nobody exercises.
 */

/** `edet://join?c=<chain id>&k=<64-hex public key>` */
export function buildAdmitQrPayload(chainId: string, keyHex: string): string {
    return `edet://join?c=${encodeURIComponent(chainId)}&k=${keyHex.toLowerCase()}`;
}

export interface AdmitInput {
    keyHex: string;
    /** Chain id the link was minted for; null when a bare key was given. */
    chainId: string | null;
}

/**
 * Parse whatever the sponsor pasted or scanned into the admit page: the QR
 * payload or a bare 64-hex public key. Null when it is neither — the
 * caller owns the error copy.
 */
export function parseAdmitInput(raw: string): AdmitInput | null {
    const trimmed = raw.trim();
    const asKey = trimmed.toLowerCase();
    if (/^[0-9a-f]{64}$/.test(asKey)) return { keyHex: asKey, chainId: null };
    // URL's parser mangles opaque custom schemes inconsistently across
    // engines, so the link is taken apart by hand: scheme + path, then
    // ordinary query parsing.
    const m = trimmed.match(/^edet:\/\/join\?(.*)$/i);
    if (!m) return null;
    const params = new URLSearchParams(m[1]);
    const key = (params.get('k') ?? '').toLowerCase();
    if (!/^[0-9a-f]{64}$/.test(key)) return null;
    const chain = params.get('c');
    return { keyHex: key, chainId: chain === null || chain === '' ? null : chain };
}

// ---------------------------------------------- the seller's invitation ----

import { sha256 } from '@noble/hashes/sha2';

import { derivePublicKey, hexToBytes, randomNonce, signDigest } from './crypto';
import type { CorridorView, InviteWire } from './api';

/**
 * A member's signed invitation to be bought from, minted beside the "pay
 * me" QR (`MyWallet`) and carried back by a buyer who has no account yet.
 *
 * A key cannot be charged for a pending-pool entry, so an entry it opens is
 * charged to the member it names — and only with that member's signature
 * over this, or anyone who knew a member id could keep their inbox full of
 * junk from fresh keys. The node bounds what one buys: it expires, what it
 * opens spends the inviter's own rate bucket, and an inviter holds a few
 * such entries at once (`serve/pending.rs::Invite`).
 */
export interface Invite {
    keyHex: string;
    notAfterSecs: number;
    nonceHex: string;
    signatureHex: string;
}

/**
 * The bytes an invitation signs — mirrored byte-for-byte by
 * `serve/pending.rs::invite_message`, and pinned on both sides against one
 * fixed vector.
 */
export function inviteMessage(chainId: string, keyHex: string, notAfterSecs: number, nonceHex: string): Uint8Array {
    return new TextEncoder().encode(`edet-invite-v1\n${chainId}\n${keyHex.toLowerCase()}\n${notAfterSecs}\n${nonceHex.toLowerCase()}`);
}

/** Sign a fresh invitation with this device's key, void after `notAfterSecs`. */
export function mintInvite(secret: Uint8Array, chainId: string, notAfterSecs: number): Invite {
    const keyHex = hex(derivePublicKey(secret));
    const nonceHex = hex(randomNonce());
    return {
        keyHex,
        notAfterSecs,
        nonceHex,
        signatureHex: hex(signDigest(inviteMessage(chainId, keyHex, notAfterSecs, nonceHex), secret)),
    };
}

/** The invitation as `/pending/sign` carries it. */
export function inviteWire(inv: Invite): InviteWire {
    return {
        key: Array.from(hexToBytes(inv.keyHex)),
        not_after_secs: inv.notAfterSecs,
        nonce: Array.from(hexToBytes(inv.nonceHex)),
        signature: Array.from(hexToBytes(inv.signatureHex)),
    };
}

/** The most hubs a pay code names (`h=`). */
export const MAX_PAY_HUBS = 8;

/** A chain id a corridor may name (`corridor::path_safe`, at most 256 bytes): what a hub on a pay code must be. */
const HUB_ID = /^[A-Za-z0-9._~-]{1,256}$/;

/**
 * **The communities that forward to mine**, as the pay code names them
 * (`h=`): the partners whose own dial on their corridor to this ledger is on,
 * as this node last saw it (`partner_forwarding`), on a corridor open here, in
 * id order, at most `MAX_PAY_HUBS`. A payer whose ledger has no corridor to
 * this one reaches it through one of these (`corridor.ts::planRoute`).
 */
export function payHubs(corridors: readonly CorridorView[] | null | undefined): string[] {
    return [...(corridors ?? [])]
        .filter((c) => c.status === 'open' && c.partner_forwarding === true && HUB_ID.test(c.partner))
        .map((c) => c.partner)
        .sort((a, b) => (a < b ? -1 : a > b ? 1 : 0))
        .slice(0, MAX_PAY_HUBS);
}

/**
 * The "pay me" QR: `edet://pay?c=<chain>&a=<address>&k=<key>&e=<expiry>&n=<nonce>&s=<sig>&v=<set>&h=<hubs>&o=<origin>`.
 *
 * `v` is the fingerprint of the validator set the seller's wallet has
 * confirmed (`lib/vouch.ts`): where the chain id travels, the set a wallet
 * checks signed answers against travels too, so a newcomer anchors on the
 * seller they are buying from. It only ever counts when one of the buyer's own
 * declared nodes serves a set with that fingerprint.
 *
 * `h` names the communities that forward to this one (`payHubs`), comma
 * joined, absent where none does: a payer on a ledger with no corridor here
 * routes through one of them.
 *
 * `o` is the key the account was seated with (`payOrigin`), present only
 * where the address is not the one `k` derives (a guardian rotation keeps
 * the address and moves the key): it derives the address, so it is what a
 * payer names the seller by, and it still reaches the account, which a
 * rotation never frees.
 *
 * Without an invitation (the vault is locked, or no chain is declared) it is
 * the bare address, which every scanner already reads: a buyer with an
 * account never needs the invitation, and one without falls back to a code
 * shown by hand.
 */
export function buildPayQrPayload(
    chainId: string,
    address: string,
    invite: Invite | null,
    validatorSet: string | null = null,
    hubs: readonly string[] = [],
    origin: string | null = null,
): string {
    if (!invite) return address;
    const q = new URLSearchParams();
    q.set('c', chainId);
    q.set('a', address);
    q.set('k', invite.keyHex);
    q.set('e', String(invite.notAfterSecs));
    q.set('n', invite.nonceHex);
    q.set('s', invite.signatureHex);
    if (validatorSet) q.set('v', validatorSet);
    const named = hubs.filter((h) => HUB_ID.test(h)).slice(0, MAX_PAY_HUBS);
    if (named.length > 0) q.set('h', named.join(','));
    if (origin && /^[0-9a-f]{64}$/i.test(origin)) q.set('o', origin.toLowerCase());
    return `edet://pay?${q.toString()}`;
}

/**
 * **The key an account was seated with**, which its address derives from
 * (`Member.address`): the first key a rotation retired, else its first key.
 * `null` where neither is served to this reader.
 */
export function originKey(member: { keys?: readonly string[] | null; retired_keys?: readonly string[] | null } | null | undefined): string | null {
    const k = member?.retired_keys?.[0] ?? member?.keys?.[0] ?? null;
    return typeof k === 'string' && /^[0-9a-f]{64}$/i.test(k) ? k.toLowerCase() : null;
}

/**
 * **The `o=` a pay code carries**: the origin key (`originKey`) where the
 * account's address is not the one `keyHex`, the key the invitation is signed
 * by, derives on `chainId` (after a rotation); `null` where it is, or where
 * the origin is not served to this reader (the code then names the address
 * and the current key, which a payer finds disagree, and says so).
 */
export function payOrigin(
    chainId: string,
    address: string | null | undefined,
    keyHex: string,
    member: { keys?: readonly string[] | null; retired_keys?: readonly string[] | null } | null | undefined,
): string | null {
    if (!chainId || !address || addressOfKey(chainId, keyHex) === address.toLowerCase()) return null;
    const origin = originKey(member);
    return origin !== null && addressOfKey(chainId, origin) === address.toLowerCase() ? origin : null;
}

/**
 * The address a KEY has on chain `chainId`, derived exactly as the ledger
 * derives it (`State::address_of`): the first 20 bytes of
 * `sha256("edet-addr-v4" ‖ u64be(len chain) ‖ chain ‖ u64be(len key) ‖ key)`,
 * `0x`-prefixed hex. An account's address is this of the key it was seated
 * with, fixed then: a guardian rotation keeps it, and the same key seated on
 * another ledger is another account with another address.
 *
 * What a "pay me" QR's two halves are checked with: it names an address and
 * carries the seller's key, and a buyer who cannot look the address up names
 * the seller by a key. A code whose key is not the address's would book the
 * debt to somebody other than the member the buyer believes they are paying.
 */
export function addressOfKey(chainId: string, keyHex: string): string {
    const chain = new TextEncoder().encode(chainId);
    const key = hexToBytes(keyHex);
    const tag = new TextEncoder().encode('edet-addr-v4');
    const pre = new Uint8Array(tag.length + 8 + chain.length + 8 + key.length);
    const view = new DataView(pre.buffer);
    let at = 0;
    pre.set(tag, at);
    at += tag.length;
    view.setBigUint64(at, BigInt(chain.length), false);
    at += 8;
    pre.set(chain, at);
    at += chain.length;
    view.setBigUint64(at, BigInt(key.length), false);
    at += 8;
    pre.set(key, at);
    return `0x${hex(sha256(pre).slice(0, 20))}`;
}

/**
 * **The key a payer names the seller by**: the origin key the code carries
 * (`o=`, after a rotation), else the key its invitation is signed by. Either
 * resolves to the account on its ledger; the origin is the one the address
 * derives from. `null` for a code with no key.
 */
export function payeeKeyHex(pay: PayInput): string | null {
    return pay.origin ?? pay.invite?.keyHex ?? null;
}

/**
 * Do a pay payload's two halves name one person? True when it carries no key
 * (a bare address has nothing to disagree with) or when the key a payer names
 * the seller by (`payeeKeyHex`: the origin where the code carries one, else
 * the invitation's) derives the address it names on the code's chain. A buyer
 * who cannot look the address up names the seller by that key, so a payload
 * that fails this books the debt to somebody other than the address the buyer
 * was shown. A code naming no chain is checked against no chain.
 */
export function payKeyMatchesAddress(pay: PayInput): boolean {
    if (!pay.invite) return true;
    return addressOfKey(pay.chainId ?? '', pay.origin ?? pay.invite.keyHex) === pay.address;
}

export interface PayInput {
    address: string;
    chainId: string | null;
    invite: Invite | null;
    /** The validator-set fingerprint the seller's wallet confirmed, if any. */
    validatorSet: string | null;
    /** The communities that forward to the seller's (`h=`), as the code names them; empty where it names none. */
    hubs: string[];
    /** **The key the account was seated with** (`o=`, hex), where the
     *  address is not the one the invitation's key derives (after a
     *  rotation); `null` where the code carries none. */
    origin: string | null;
}

/**
 * A scanned or pasted "pay me" payload: the address it names and the
 * invitation it carries, or `null` when it is not one. A bare address is
 * not a pay payload; `classifyAddressInput` reads those.
 */
export function parsePayInput(raw: string): PayInput | null {
    const m = raw.trim().match(/^edet:\/\/pay\?(.*)$/i);
    if (!m) return null;
    const q = new URLSearchParams(m[1]);
    const address = (q.get('a') ?? '').toLowerCase();
    if (!/^0x[0-9a-f]{40}$/.test(address)) return null;
    const chainId = q.get('c');
    const k = (q.get('k') ?? '').toLowerCase();
    const e = q.get('e') ?? '';
    const n = (q.get('n') ?? '').toLowerCase();
    const s = (q.get('s') ?? '').toLowerCase();
    const whole = /^[0-9a-f]{64}$/.test(k) && /^\d{1,12}$/.test(e) && /^[0-9a-f]{32}$/.test(n) && /^[0-9a-f]{128}$/.test(s);
    const v = (q.get('v') ?? '').toLowerCase();
    // A hub that is no chain id a corridor may name is dropped, never the code.
    const hubs = [...new Set((q.get('h') ?? '').split(',').filter((h) => HUB_ID.test(h)))].slice(0, MAX_PAY_HUBS);
    // An origin that is no key is dropped with the invitation it would name.
    const o = (q.get('o') ?? '').toLowerCase();
    return {
        address,
        chainId: chainId === null || chainId === '' ? null : chainId,
        invite: whole ? { keyHex: k, notAfterSecs: Number(e), nonceHex: n, signatureHex: s } : null,
        validatorSet: /^[0-9a-f]{64}$/.test(v) ? v : null,
        hubs,
        origin: whole && /^[0-9a-f]{64}$/.test(o) ? o : null,
    };
}

function hex(bytes: ArrayLike<number>): string {
    return Array.from(bytes)
        .map((b) => b.toString(16).padStart(2, '0'))
        .join('');
}
