/**
 * **Paying another community, and being paid by one.**
 *
 * A corridor to a partner chain is one ordinary member row on this ledger
 * (`Member.corridor`), served exact to everybody: a community's position toward
 * another community is public. A payment across it is a purchase from or by
 * that row, and the wallet reads it as the purchase it is:
 *
 *   - **the buyer's side** (`CorridorSend`): a pay QR minted on another chain is
 *     paid along a ROUTE (`planRoute`): through the corridor to that chain when
 *     the home node lists it open, else through a partner that forwards to it
 *     (`GET /corridor/route?to=`), else through a hub the code names (`h=`,
 *     the communities that forward to the beneficiary's) that is open here,
 *     else through a partner that reaches the chain through one chain of its
 *     own, else through a partner that forwards to such a hub, else through one
 *     that reaches such a hub through a chain of its own: up to the `MAX_ROUTE_HOPS` chains the ledger admits,
 *     the fewest first. The send names the chains past the partner
 *     (`route`). It is FUNDED ONLY (balance, netting and cover; the
 *     rest is refused `ET-COR-002`, never an IOU the row holds), so a form that
 *     can see the remainder says so and does not sign (`foreignPay`,
 *     `unfunded`);
 *   - **the seller's side** (`CorridorMirror`): the node opens one entry per
 *     corridor for the beneficiary of the partner's send, carrying as evidence
 *     a PAGE of the partner's line toward this chain, attested by its
 *     validators (`/corridor/<ours>/sends?from=<F>&limit=<L>`, a page covering
 *     the mirror's number, `pageCovers`). It is read here as the sale it is,
 *     the corridor row as the BUYER (`mirrorSale`), so the summary, the payment
 *     line and the acceptance rule are the ones every sale gets. What the state
 *     checks of the evidence (the attestations) is not rechecked here; what the
 *     seller's signature consents to is the body those attestations cover, and
 *     the row of the mirror's number on that page is read and held to the
 *     transaction's own fields (`evidenceSend`, `readMirror`).
 *     **What it pays HERE is the partner's amount at this ledger's rate**
 *     (`/corridors`' `rate_ppb`), floored to a minor unit, and the mirror
 *     SIGNS that rate (`tx.rate_ppb`; the ledger refuses a mirror at another,
 *     `ET-COR-014`): the entry says the figure (`amount_paid_minor`), and the
 *     wallet recomputes it from that row's amount and the signed rate, holds
 *     that rate to `/corridors`' and the entry to the figure (`mirrorPaid`); a
 *     mismatch is a contradiction, neither signed nor declined.
 *
 * Pure: no stores, no network, so each decision is a function that is tested.
 */

import { payeeKeyHex, payKeyMatchesAddress, type PayInput } from './invite';
import { parseAttestation, setFingerprint, verifyAttestation } from './attest';
import { MINOR } from './repay';
import type {
    CorridorSendView,
    CorridorView,
    Evidence,
    ForwardedFromView,
    Key,
    Party,
    PartnerAnswer,
    PendingEntryView,
    RouteView,
    SendState,
} from './api';

// -------------------------------------------------------------- the rate ---

/** `corridor::RATE_ONE_PPB`: a rate of one to one, in billionths. */
export const RATE_ONE_PPB = 1_000_000_000;
/** `corridor::MAX_RATE_PPB`: the highest rate a vote may set, 2^40 billionths. */
export const MAX_RATE_PPB = 2 ** 40;
/** `kernel::constants::DIAL_STEP_FACTOR`: a rate moves within this factor of the one in force, a vote at a time. */
export const RATE_STEP_FACTOR = 2;
/** `kernel::constants::CORRIDOR_WINDOW`: the most numbers a page of the partner's line asks for. */
export const CORRIDOR_WINDOW = 1_024;
/** `kernel::constants::MAX_ROUTE_HOPS`: the most chains a send's route names past the partner. */
export const MAX_ROUTE_HOPS = 3;
/** `corridor::MAX_CHAIN_ID_LEN`: the longest chain id a corridor names. */
export const MAX_CHAIN_ID_LEN = 256;

/** **A chain id a corridor may name** (`corridor::path_safe`, `MAX_CHAIN_ID_LEN`): alphanumerics and `- _ . ~`, not empty. */
export function chainIdStands(id: unknown): id is string {
    return typeof id === 'string' && id.length > 0 && id.length <= MAX_CHAIN_ID_LEN && /^[A-Za-z0-9._~-]+$/.test(id);
}

const whole = (x: unknown): x is number => typeof x === 'number' && Number.isSafeInteger(x) && x >= 0;
/**
 * **A rate as the ledger may hold one**: any whole number of billionths from
 * one up. Read so wherever a rate is read (`/corridors`, a mirror's signed
 * rate, a rate vote on the list): `MAX_RATE_PPB` bounds what a VOTE proposes,
 * and the ledger carries a rate past it as either side's unit moves
 * (`corridor::rerated`, a repointing, `State::rescale`), so a reading held to
 * it would never sign a mirror there again.
 */
const isRate = (x: unknown): x is number => whole(x) && x >= 1;
/** A rate a vote may propose: `[1, MAX_RATE_PPB]` (`ET-GOV-003` at the proposal otherwise). */
const isProposableRate = (x: unknown): x is number => isRate(x) && x <= MAX_RATE_PPB;

/**
 * **What `amountMinor` pays at `ratePpb`**: `floor(amount × rate / 10^9)` in
 * minor units, exactly as the ledger forms it (`corridor::priced`, in `u128`):
 * in BigInt here, since the product passes what a double holds exactly.
 */
export function priced(ratePpb: number, amountMinor: number): number {
    return Number((BigInt(amountMinor) * BigInt(ratePpb)) / BigInt(RATE_ONE_PPB));
}

/** The rate this ledger's `/corridors` lists for the corridor to `partner`, or null. */
export function rateOf(corridors: readonly CorridorView[] | null | undefined, partner: string): number | null {
    const rate = corridors?.find((c) => c.partner === partner)?.rate_ppb;
    return isRate(rate) ? rate : null;
}

/** A rate as "units here per one of the partner's": `rate / 10^9`. */
export function rateUnits(ratePpb: number): number {
    return ratePpb / RATE_ONE_PPB;
}

/** The decimals a rate needs to be read whole: two at least, nine at most. */
export function rateDecimals(ratePpb: number): number {
    let frac = ratePpb % RATE_ONE_PPB;
    if (frac === 0) return 2;
    let digits = 9;
    while (digits > 2 && frac % 10 === 0) {
        frac /= 10;
        digits -= 1;
    }
    return digits;
}

/** "1 <partner> unit = x units here" read back as the rate a vote carries, or null. */
export function rateFromUnits(units: number): number | null {
    if (!Number.isFinite(units) || units <= 0) return null;
    const rate = Math.round(units * RATE_ONE_PPB);
    return isProposableRate(rate) ? rate : null;
}

/**
 * **May a vote move the rate from `inForce` to `value`?** The ledger's
 * step (`corridor::rate_step_holds`, `ET-GOV-012`): within a factor of two
 * either way, and in `[1, 2^40]`; asked at the proposal and again at the
 * enacting assent against the rate in force then.
 */
export function rateStepHolds(inForce: number, value: number): boolean {
    return isProposableRate(value) && value <= inForce * RATE_STEP_FACTOR && value * RATE_STEP_FACTOR >= inForce;
}

/** How far one vote may move a rate: the lowest and highest it reaches, in units here per one of theirs. */
export function rateStepRange(inForce: number): { low: number; high: number } {
    return {
        low: rateUnits(Math.max(1, Math.ceil(inForce / RATE_STEP_FACTOR))),
        high: rateUnits(Math.min(MAX_RATE_PPB, inForce * RATE_STEP_FACTOR)),
    };
}

/**
 * **About what a payment of `amount` here pays there**, at the PARTNER's rate
 * for its corridor to us as this node last saw it (`partner_rate_ppb`): the
 * node's own word, never the ledger's, so a form shows it as an estimate and
 * the seller consents to the exact figure. `null` where the node has seen no
 * rate or there is no amount.
 */
export function payThere(amount: number, partnerRatePpb: number | null | undefined): number | null {
    if (!isRate(partnerRatePpb) || !Number.isFinite(amount) || amount <= 0) return null;
    const minor = Math.round(amount * MINOR);
    if (!Number.isSafeInteger(minor)) return null;
    return priced(partnerRatePpb, minor) / MINOR;
}

// ------------------------------------------------------------ the mirror ---

/** A page path read back: the reader chain, the first number asked for and how many. */
export interface SendsPagePath {
    /** The chain the sends are TO, whose ledger reads the page. */
    reader: string;
    from: number;
    limit: number;
}

const PAGE_PATH = /^\/corridor\/([A-Za-z0-9._~-]+)\/sends\?from=(0|[1-9][0-9]*)&limit=(0|[1-9][0-9]*)$/;

/**
 * **A page path read back** (`corridor::parse_sends_page_path`):
 * `/corridor/<reader>/sends?from=<F>&limit=<L>` exactly as
 * `corridor::sends_page_path` writes one (a path-safe reader, decimal numbers
 * with no sign and no leading zero, `from` before `limit`, nothing else), or
 * `null`. A number a double does not hold whole is `null` too.
 */
export function parseSendsPagePath(path: unknown): SendsPagePath | null {
    if (typeof path !== 'string') return null;
    const m = PAGE_PATH.exec(path);
    if (!m) return null;
    const from = Number(m[2]);
    const limit = Number(m[3]);
    if (!Number.isSafeInteger(from) || !Number.isSafeInteger(limit)) return null;
    return { reader: m[1], from, limit };
}

/**
 * **Is `path` a page of the partner's line toward `ourChain` that covers
 * `n`?** (`corridor::covering_page_path`): a page path naming `ourChain` as
 * the reader, asking from one to `CORRIDOR_WINDOW` numbers, from one at or
 * below `n` to past it. With `ourChain` unknown, the form and the cover alone.
 */
export function pageCovers(path: unknown, ourChain: string | null | undefined, n: number): boolean {
    const page = parseSendsPagePath(path);
    if (page === null || !whole(n)) return false;
    if (ourChain && page.reader !== ourChain) return false;
    return page.limit >= 1 && page.limit <= CORRIDOR_WINDOW && page.from <= n && n - page.from < page.limit;
}

/** One number of the partner's line, as a page carries it (`corridor::SendRow`). */
export interface PartnerRow {
    n: number;
    /** The sender's member id on the PARTNER ledger. */
    sender: number;
    /** The beneficiary key, hex. */
    beneficiary: string;
    amount_minor: number;
    day: number;
    status: string;
    /** The chains past the reading ledger the payment goes on to; empty (or absent) for one of its members. */
    route?: string[];
    /** Where the send is the partner's forward of a payment from another of its corridors. */
    forwarded_from?: ForwardedFromView | null;
}

/**
 * A page of the partner's line toward this chain, as its validators attested
 * it (`GET /corridor/<ours>/sends?from=<F>&limit=<L>`, `corridor::SendsPage`).
 */
export interface PartnerPage {
    /** Our chain id: the reader, the corridor the partner sent through. */
    partner: string;
    /** The partner's own chain id: the server. */
    chain_id: string;
    /** The first number asked for. */
    from: number;
    /** The partner's next number: the page ends there or at its bound. */
    next_send: number;
    sends: PartnerRow[];
}

/** The partner's send numbered `n` as its validators attested it: the row of that number on the page, with the page's chains. */
export interface PartnerSend extends PartnerRow {
    /** Our chain id, the corridor the partner sent through. */
    partner: string;
    /** The partner's own chain id. */
    chain_id: string;
}

/**
 * **The evidence's body, read as a page**; `null` for anything that is not
 * one. Every row is held to the shape the ledger decodes (whole numbers, a
 * beneficiary and a status as text) and no more: a number whose record the
 * partner pruned is served `lost` with an empty beneficiary and a zero
 * amount, and a page carrying one beside the row a mirror is about is still
 * that mirror's evidence. The row a transaction names is read in full by
 * `evidenceSend`.
 */
export function evidencePage(evidence: Evidence | undefined | null): PartnerPage | null {
    if (!evidence || !Array.isArray(evidence.body)) return null;
    let parsed: unknown;
    try {
        parsed = JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(Uint8Array.from(evidence.body)));
    } catch {
        return null;
    }
    const p = parsed as Partial<PartnerPage> | null;
    if (
        !p ||
        typeof p !== 'object' ||
        typeof p.partner !== 'string' ||
        typeof p.chain_id !== 'string' ||
        !whole(p.from) ||
        !whole(p.next_send) ||
        !Array.isArray(p.sends)
    ) {
        return null;
    }
    for (const r of p.sends as unknown[]) {
        const row = r as Partial<PartnerRow> | null;
        if (
            !row ||
            typeof row !== 'object' ||
            !whole(row.n) ||
            !whole(row.sender) ||
            typeof row.beneficiary !== 'string' ||
            !whole(row.amount_minor) ||
            !whole(row.day) ||
            typeof row.status !== 'string' ||
            !routeReads(row.route) ||
            !forwardedReads(row.forwarded_from)
        ) {
            return null;
        }
    }
    return p as PartnerPage;
}

/** A row's route as the ledger decodes it: absent, or a list of strings. */
function routeReads(route: unknown): boolean {
    return route === undefined || (Array.isArray(route) && route.every((c) => typeof c === 'string'));
}

/** A row's `forwarded_from` as the ledger decodes it: absent, null, or a partner and a whole number. */
function forwardedReads(from: unknown): boolean {
    if (from === undefined || from === null) return true;
    const f = from as Partial<ForwardedFromView>;
    return typeof f === 'object' && typeof f.partner === 'string' && whole(f.n);
}

/**
 * **The partner's send numbered `n`, read off the evidence page**: the first
 * row of that number, as the ledger picks it (`corridor::partner_send`), with
 * the page's `partner` and `chain_id`, its beneficiary 64 hex characters and
 * its amount above zero; `null` for a body that is not a page, or that holds
 * no such row.
 */
export function evidenceSend(evidence: Evidence | undefined | null, n: number): PartnerSend | null {
    const page = evidencePage(evidence);
    if (page === null || !whole(n)) return null;
    const row = page.sends.find((r) => r.n === n);
    if (!row || !/^[0-9a-f]{64}$/.test(row.beneficiary) || row.amount_minor === 0) return null;
    return {
        partner: page.partner,
        chain_id: page.chain_id,
        n: row.n,
        sender: row.sender,
        beneficiary: row.beneficiary,
        amount_minor: row.amount_minor,
        day: row.day,
        status: row.status,
        route: row.route ?? [],
        forwarded_from: row.forwarded_from ?? null,
    };
}

/** Whose signature the mirror asks for, as this device holds it. */
export interface Mine {
    /** This device's member id, or null for a key with no account yet. */
    member: number | null;
    /** Every key that names the member, hex: the ones it signs with and the
     *  ones a rotation retired, which a payer may name it by (a newcomer: the
     *  one key). */
    keys: string[];
}

/** What a mirror entry asks, once it has been read against its own evidence. */
export interface MirrorRequest {
    /** The partner chain, whose sender pays. */
    partner: string;
    n: number;
    /** The sender's member id on the partner ledger. */
    sender: number;
    /** The partner's amount, in ITS minor units, as its validators attested it. */
    partnerMinor: number;
    seller: Party;
    maturityEpochs: number;
    /** The corridor row on THIS ledger, as the entry names its opener: the
     *  buyer, whose standing the sale is read on. The node's word, held to the
     *  ledger's by `Reading.row.corridor` before anything is signed. */
    row: number;
    /** Where the partner forwarded this payment from (`forwarded_from` on its
     *  row): the community it came in from, which the request names. */
    forwardedFrom: ForwardedFromView | null;
}

/** Why a mirror entry is not signed: it says other than it shows. */
export type MirrorProblem =
    | 'shape' // not a mirror, or its evidence is not a page holding a row of its number
    | 'entry' // the entry names another corridor or number than the transaction
    | 'path' // the evidence is not a page of this chain's line covering its number
    | 'partner' // the page is another partner's or another corridor's
    | 'status' // the partner's send is not in flight
    | 'route' // the partner's send goes on past this ledger: a hub forwards it, nobody here mirrors it (`ET-COR-005`)
    | 'beneficiary' // the beneficiary is not the signer
    | 'seller'; // the transaction names somebody else as the seller

const hex = (bytes: ArrayLike<number>): string => Array.from(bytes, (b) => Number(b).toString(16).padStart(2, '0')).join('');

/** Is this entry the node's mirror request? A shape test, nothing more. */
export function isMirror(tx: Record<string, any> | null | undefined): boolean {
    return !!tx && typeof tx === 'object' && 'CorridorMirror' in tx;
}

/**
 * **Does this mirror say what its evidence says, and is it for me?** The
 * transaction's own fields held to the row of its number on the partner's
 * page (`evidenceSend`): the corridor, a page that covers the number
 * (`pageCovers`), the partner it was served by, the state the send is in, that
 * it ends here (no route past this ledger), and the beneficiary, who must be
 * this device (by its key, or by the member whose key it is). A row the
 * partner forwarded from another community says so (`forwardedFrom`). A
 * mirror that fails is neither signed by the rule nor offered for a signature
 * by hand: the ledger would take it or refuse it on the evidence, but the
 * person signing consents to what the entry shows.
 *
 * `ourChain` is the chain this device signs for: the page path names it as
 * the reader. Unknown, the path is held to the form and the cover alone.
 */
export function readMirror(
    entry: Pick<PendingEntryView, 'tx' | 'initiator' | 'corridor'>,
    mine: Mine,
    ourChain?: string | null,
): { ok: true; mirror: MirrorRequest } | { ok: false; problem: MirrorProblem } {
    const m = entry.tx?.CorridorMirror;
    if (!m || typeof m !== 'object') return { ok: false, problem: 'shape' };
    const partner = m.partner;
    const n = m.n;
    const maturity = m.maturity_epochs;
    if (
        typeof partner !== 'string' ||
        !Number.isSafeInteger(n) ||
        n < 0 ||
        !Number.isSafeInteger(maturity) ||
        maturity < 0 ||
        !m.seller ||
        typeof m.seller !== 'object'
    ) {
        return { ok: false, problem: 'shape' };
    }
    const body = evidenceSend(m.evidence, n);
    if (body === null) return { ok: false, problem: 'shape' };
    if (entry.corridor && (entry.corridor.partner !== partner || entry.corridor.n !== n)) {
        return { ok: false, problem: 'entry' };
    }
    if (!pageCovers(m.evidence?.path, ourChain, n)) return { ok: false, problem: 'path' };
    if (body.chain_id !== partner || (ourChain && body.partner !== ourChain)) return { ok: false, problem: 'partner' };
    if (body.status !== 'sent') return { ok: false, problem: 'status' };
    // A send with a route past this ledger is this ledger's to FORWARD, by an
    // unsigned crank; a mirror of it is refused (`ET-COR-005`), so none is
    // offered for a signature, by hand or by the rule.
    if ((body.route ?? []).length > 0) return { ok: false, problem: 'route' };
    const seller = m.seller as Party;
    const mineKeys = mine.keys.map((k) => k.toLowerCase());
    if (!mineKeys.includes(body.beneficiary)) return { ok: false, problem: 'beneficiary' };
    if ('Member' in seller) {
        if (mine.member === null || seller.Member !== mine.member) return { ok: false, problem: 'seller' };
    } else if ('Key' in seller && Array.isArray(seller.Key)) {
        if (hex(seller.Key) !== body.beneficiary) return { ok: false, problem: 'seller' };
    } else {
        return { ok: false, problem: 'seller' };
    }
    return {
        ok: true,
        mirror: {
            partner,
            n,
            sender: body.sender,
            partnerMinor: body.amount_minor,
            seller,
            maturityEpochs: maturity,
            row: entry.initiator,
            forwardedFrom: body.forwarded_from ?? null,
        },
    };
}

/**
 * **The sale a mirror is**: the corridor row buys from the beneficiary what the
 * mirror pays HERE (`paidMinor`, the partner's amount at this ledger's rate,
 * `mirrorPaid`), and the beneficiary consents by signing. Every judgement a
 * wallet makes of a sale (the payment line, the acceptance rule, the term,
 * the ceiling) is made of this one, with the row as the buyer.
 */
export function mirrorSale(m: MirrorRequest, paidMinor: number): Record<string, any> {
    return {
        Sale: { seller: m.seller, buyer: { Member: m.row }, amount: paidMinor / MINOR, maturity_epochs: m.maturityEpochs, arb: null },
    };
}

/** What a mirror entry pays here, held to the evidence and the rate. */
export type MirrorPaid =
    /** The entry's figure is the partner's amount at the rate it signs, which is this ledger's. */
    | { state: 'checked'; paidMinor: number; partnerMinor: number; ratePpb: number }
    /**
     * It is not, and is neither signed nor declined: the rate the mirror signs
     * is not the one `/corridors` lists (`rate`: the ledger refuses it,
     * `ET-COR-014`; `servedMinor` is what it would pay at its own rate), or the
     * figure served beside it is not what that rate gives (`amount`).
     */
    | { state: 'contradicted'; why: 'rate' | 'amount'; servedMinor: number; expectedMinor: number }
    /** Not a mirror, a page that does not read or holds no row of its number, no rate listed, or no figure served. */
    | { state: 'unknown' };

/**
 * **Does a mirror entry say what this ledger's rate pays?** The partner's
 * amount read off the row of the mirror's number on the evidence page the
 * signature covers (`evidenceSend`), at the rate the
 * mirror itself SIGNS (`tx.rate_ppb`, which the ledger holds to its rate in
 * force, `ET-COR-014`), floored to a minor unit as the ledger does
 * (`corridor::priced`), against the `amount_paid_minor` the node served
 * beside the entry; and that rate held to the one `/corridors` lists for the
 * corridor (`rate_ppb`, which a screen confirms like any figure), and to the
 * `rate_ppb` served beside the entry where there is one. A mismatch is a
 * CONTRADICTION in `pendingCoverage`'s class: the entry shows a payment other
 * than the one the ledger would book, so neither a signature nor a decline
 * acts on it, by hand or by the rule.
 */
export function mirrorPaid(
    entry: Pick<PendingEntryView, 'tx' | 'corridor'>,
    corridors: readonly CorridorView[] | null | undefined,
): MirrorPaid {
    const m = entry.tx?.CorridorMirror;
    if (!m || typeof m !== 'object' || typeof m.partner !== 'string') return { state: 'unknown' };
    const body = evidenceSend(m.evidence, m.n);
    const rate = rateOf(corridors, m.partner);
    const served = entry.corridor?.amount_paid_minor;
    if (body === null || rate === null || !whole(served)) return { state: 'unknown' };
    const expected = priced(rate, body.amount_minor);
    const signed: unknown = m.rate_ppb;
    const servedRate: unknown = entry.corridor?.rate_ppb;
    if (!isRate(signed)) return { state: 'contradicted', why: 'rate', servedMinor: served, expectedMinor: expected };
    if (signed !== rate || (servedRate !== undefined && servedRate !== signed)) {
        return { state: 'contradicted', why: 'rate', servedMinor: priced(signed, body.amount_minor), expectedMinor: expected };
    }
    if (served !== expected) return { state: 'contradicted', why: 'amount', servedMinor: served, expectedMinor: expected };
    return { state: 'checked', paidMinor: expected, partnerMinor: body.amount_minor, ratePpb: signed };
}

/**
 * The transaction an entry is judged and shown as: a sale as it is, a mirror as
 * the sale it is (`mirrorSale`) at what it pays here, anything else as it is.
 * `null` for a mirror that does not hold (`readMirror`) or whose payment here
 * is not checked against the rate (`mirrorPaid`), which is shown as it is and
 * judged by nobody.
 */
export function entryTrade(
    entry: Pick<PendingEntryView, 'tx' | 'initiator' | 'corridor'>,
    mine: Mine,
    ourChain: string | null | undefined,
    corridors: readonly CorridorView[] | null | undefined,
): { tx: Record<string, any>; via: string | null } | null {
    if (!isMirror(entry.tx)) return { tx: entry.tx, via: null };
    const read = readMirror(entry, mine, ourChain);
    if (!read.ok) return null;
    const paid = mirrorPaid(entry, corridors);
    return paid.state === 'checked' ? { tx: mirrorSale(read.mirror, paid.paidMinor), via: read.mirror.partner } : null;
}

// ------------------------------------------------------- paying through ---

/**
 * **The way a payment takes to another chain**: sent through the corridor to
 * `partner`, then on through each chain of `route`, the beneficiary paid on
 * the last (on the partner where `route` is empty).
 */
export interface PayRoute {
    /** The partner the send goes through: a corridor this ledger lists open. */
    partner: string;
    /** That corridor's row here, the send's seller. */
    row: number;
    /** The chains past the partner, in order: what the send carries as `route`. */
    route: string[];
    /** The chain the beneficiary is paid on: the route's last, or the partner. */
    to: string;
    /**
     * **The rate each step pays at, as this node last saw it**, one more than
     * the route's length: the partner's rate for its corridor to us, then each
     * next chain's rate toward the one before it; `null` where nobody this node
     * reads has said. Words of the node, and of the partner's node, never the
     * ledger's: an estimate (`payThrough`).
     */
    rates: (number | null)[];
}

/**
 * **What the route search found**, given the route views read so far: a route,
 * none, or the chain whose `/corridor/route` it needs next (`ask`).
 */
export type RoutePlan = { kind: 'route'; route: PayRoute } | { kind: 'ask'; to: string } | { kind: 'none' };

/**
 * **May a send carry this route?** (`ET-COR-016` otherwise): at most
 * `MAX_ROUTE_HOPS` chains, each a chain id a corridor may name, all distinct,
 * none this chain or the partner.
 */
export function routeStands(route: readonly string[], partner: string, ours: string): boolean {
    return (
        route.length <= MAX_ROUTE_HOPS &&
        route.every(chainIdStands) &&
        new Set(route).size === route.length &&
        !route.includes(ours) &&
        !route.includes(partner)
    );
}

/** What a route view names: a partner open here, its rate, and (two deep) the chain it goes on through. */
interface ViaFound {
    partner: string;
    row: CorridorView;
    /** The chain past the partner the view names, where the entry is two deep. */
    next: string | null;
    partnerRate: number | null;
    nextRate: number | null;
    onwardRate: number | null;
}

/**
 * **How this ledger reaches `to`, by the route view read for it**: the first
 * partner the node names that `/corridors` lists open here, whose route past
 * it stands, among the entries of one depth: `deep` false the partners that
 * forward to `to` themselves (no `next`), `deep` true the partners that reach
 * it through a chain of their own (`next`, put before `to` and `rest`). A view
 * answering for another chain is no answer.
 */
function viaOf(
    view: RouteView | null | undefined,
    to: string,
    rest: readonly string[],
    ours: string,
    openRow: (chain: string) => CorridorView | undefined,
    deep: boolean,
): ViaFound | null {
    if (!view || view.to !== to || !Array.isArray(view.via)) return null;
    for (const v of view.via) {
        if (!v || typeof v.partner !== 'string') continue;
        // An entry without `next` is one deep; a `next` that is no string is no entry.
        if (v.next !== undefined && typeof v.next !== 'string') continue;
        const next = v.next ?? null;
        if (deep !== (next !== null)) continue;
        const row = openRow(v.partner);
        if (!row || !routeStands([...(next === null ? [] : [next]), to, ...rest], v.partner, ours)) continue;
        const partnerRate = isRate(v.partner_rate_ppb) ? v.partner_rate_ppb : isRate(row.partner_rate_ppb) ? row.partner_rate_ppb : null;
        return {
            partner: v.partner,
            row,
            next,
            partnerRate,
            nextRate: isRate(v.next_rate_ppb) ? v.next_rate_ppb : null,
            onwardRate: isRate(v.onward_rate_ppb) ? v.onward_rate_ppb : null,
        };
    }
    return null;
}

/**
 * **Where a payment to `chain` goes from this ledger** (`ours`), on what
 * `/corridors` lists and the route views read so far (`routes`, keyed by the
 * chain asked; an answer that failed is `null`, a chain not asked yet absent).
 * The node's view of a chain (`/corridor/route?to=<chain>&hops=2`) names the
 * partners that forward to it and, where none does, the partners that reach
 * it through one chain of their own. In this order, fewer hops first:
 *
 *   1. a corridor open to `chain`: through it, no route;
 *   2. else a partner forwarding to `chain`: through it, route `[chain]`;
 *   3. else a hub the pay code names (`hubs`, the communities that forward to
 *      the beneficiary's) this ledger has a corridor open to: through it,
 *      route `[chain]`, the hubs read in the code's order;
 *   4. else a partner reaching `chain` through a chain `next`: route
 *      `[next, chain]`;
 *   5. else a partner forwarding to such a hub (`/corridor/route?to=<hub>`):
 *      through it, route `[hub, chain]`, the hubs read in the code's order;
 *   6. else a partner reaching such a hub through a chain `next`: route
 *      `[next, hub, chain]`;
 *   7. else none.
 *
 * A hub reached directly is preferred to one reached through another partner,
 * before any view of a hub is asked for. Every route passes `routeStands`, so
 * a `next` that is this chain, the partner, the hub or the chain is skipped.
 * Never reads this ledger's own `partner_forwarding`, which says who forwards
 * TO it.
 */
export function planRoute(
    chain: string,
    hubs: readonly string[],
    ours: string,
    corridors: readonly CorridorView[],
    routes: ReadonlyMap<string, RouteView | null>,
): RoutePlan {
    const openRow = (c: string) => corridors.find((x) => x.partner === c && x.status === 'open');
    const rowRate = (r: CorridorView): number | null => (isRate(r.partner_rate_ppb) ? r.partner_rate_ppb : null);
    const found = (partner: string, row: CorridorView, route: string[], rates: (number | null)[]): RoutePlan => ({
        kind: 'route',
        route: { partner, row: row.row, route, to: route.length > 0 ? route[route.length - 1] : partner, rates },
    });
    const direct = openRow(chain);
    if (direct) return found(chain, direct, [], [rowRate(direct)]);
    if (!routes.has(chain)) return { kind: 'ask', to: chain };
    const view = routes.get(chain);
    const via = viaOf(view, chain, [], ours, openRow, false);
    if (via) return found(via.partner, via.row, [chain], [via.partnerRate, via.onwardRate]);
    const usable = [...new Set(hubs)].filter((h) => chainIdStands(h) && h !== chain && h !== ours);
    for (const h of usable) {
        const row = openRow(h);
        // What the hub's own mirror on `chain` pays per one of its units is
        // nothing this node reads: the estimate says it is not known.
        if (row && routeStands([chain], h, ours)) return found(h, row, [chain], [rowRate(row), null]);
    }
    const deep = viaOf(view, chain, [], ours, openRow, true);
    if (deep && deep.next !== null) {
        return found(deep.partner, deep.row, [deep.next, chain], [deep.partnerRate, deep.nextRate, deep.onwardRate]);
    }
    for (const h of usable) {
        if (!routes.has(h)) return { kind: 'ask', to: h };
        const hop = viaOf(routes.get(h), h, [chain], ours, openRow, false);
        if (hop) return found(hop.partner, hop.row, [h, chain], [hop.partnerRate, hop.onwardRate, null]);
    }
    for (const h of usable) {
        const hop = viaOf(routes.get(h), h, [chain], ours, openRow, true);
        if (hop && hop.next !== null) {
            return found(hop.partner, hop.row, [hop.next, h, chain], [hop.partnerRate, hop.nextRate, hop.onwardRate, null]);
        }
    }
    return { kind: 'none' };
}

/** What a scanned pay code asks of this wallet when it names another chain. */
export type ForeignPay =
    /** No chain, or this one: an ordinary purchase. */
    | { kind: 'home' }
    /** Another chain and a route to it: the payment goes through the row of its first corridor. */
    | ({ kind: 'corridor'; keyHex: string } & PayRoute)
    /** Another chain, and the route search needs `/corridor/route?to=<ask>` read first. */
    | { kind: 'searching'; chain: string; ask: string }
    /** Another chain and no route to it from here. */
    | { kind: 'no-route'; chain: string }
    /** Another chain, and the code carries no key to pay (or names two people). */
    | { kind: 'no-key'; chain: string }
    /** This device has no account here to send from. */
    | { kind: 'no-account'; chain: string }
    /** The corridors have not been read yet: say nothing. */
    | { kind: 'unknown' };

/**
 * **Where a scanned pay code is paid**, decided on what the code carries and
 * what the home node lists. `declared` is the chain this device signs for
 * (never the code's word), `corridors` what `/corridors` listed (null until it
 * has), `hasAccount` whether this device holds a member to send from, and
 * `routes` the route views the form has read (`planRoute`).
 *
 * A code is paid across only when its key derives the address it shows on
 * the code's chain (the origin key where it carries one, `o=`): a key that
 * does not is somebody other than the person the payer was shown. The
 * beneficiary is that key, and a send names nothing else.
 */
export function foreignPay(
    pay: PayInput,
    declared: string | null,
    corridors: readonly CorridorView[] | null,
    hasAccount: boolean,
    routes: ReadonlyMap<string, RouteView | null> = new Map(),
): ForeignPay {
    const chain = pay.chainId;
    if (chain === null || declared === null || chain === declared) return { kind: 'home' };
    if (!pay.invite || !payKeyMatchesAddress(pay)) {
        return { kind: 'no-key', chain };
    }
    if (corridors === null) return { kind: 'unknown' };
    if (!hasAccount) return { kind: 'no-account', chain };
    const plan = planRoute(chain, pay.hubs ?? [], declared, corridors, routes);
    if (plan.kind === 'ask') return { kind: 'searching', chain, ask: plan.to };
    if (plan.kind === 'none') return { kind: 'no-route', chain };
    // The beneficiary is named by the key the account was seated with where
    // the code carries it (`o=`, after a rotation), which still reaches it.
    return { kind: 'corridor', keyHex: (payeeKeyHex(pay) ?? pay.invite.keyHex).toLowerCase(), ...plan.route };
}

/**
 * **About what a payment of `amount` here pays at the end of the route**: the
 * chain of floors `floor(floor(amount × r1) × r2)…` at each rate as this node
 * last saw it (`PayRoute.rates`), as each ledger on the way forms its own
 * (`corridor::priced`). `null` where any rate is unseen or there is no amount.
 */
export function payThrough(amount: number, rates: readonly (number | null)[]): number | null {
    if (rates.length === 0 || !Number.isFinite(amount) || amount <= 0) return null;
    let minor = Math.round(amount * MINOR);
    if (!Number.isSafeInteger(minor)) return null;
    for (const rate of rates) {
        if (!isRate(rate)) return null;
        minor = priced(rate, minor);
    }
    return minor / MINOR;
}

/**
 * **The route on the form**: "Through <partner>, to <chain>", "Through
 * <partner>, then <hub>, to <chain>"; `null` for a payment to the partner's
 * own member, which the summary names already.
 */
export function routeText(partner: string, route: readonly string[], t: Translate): string | null {
    if (route.length === 0) return null;
    const chain = route[route.length - 1];
    if (route.length === 1) {
        return t('corridor.routeVia', { values: { partner, chain }, default: `Through ${partner}, to ${chain}` });
    }
    const hubs = route.slice(0, -1).join(', ');
    return t('corridor.routeViaHubs', { values: { partner, hubs, chain }, default: `Through ${partner}, then ${hubs}, to ${chain}` });
}

/**
 * **Is the payment funded?** A send is paid from what the row owes the sender
 * by IOU, the sender's balance and the cover its standing carries, and the
 * remainder is refused whole (`ET-COR-002`): so ANY IOU the payment line
 * shows above zero is a send that will not go, dust included, since the ledger
 * refuses a remainder of a cent as it refuses one of a thousand (an ordinary
 * sale forgoes a dust IOU; a send never does). Unknown (`iou` null) is not a
 * promise either way, and the dry run decides.
 */
export function unfunded(line: { iou: number | null } | null): boolean {
    return line !== null && line.iou !== null && line.iou > 0;
}

/**
 * **The pay form's line about what arrives there**: "100.00 here pays about
 * 98.00 there, as this node last saw it", at the partner's rate for its
 * corridor to us as the home node last saw it (`payThere`), or that the node
 * has not seen it yet; `null` with no amount to say it of. The figure is the
 * node's own word, so the form marks it unconfirmed, and the person paid
 * consents to the exact one when they sign. Across a route, the chain of
 * floors at every rate on the way (`payThrough`), or that not every one is
 * seen.
 */
export function payThereText(
    amount: number,
    rates: number | null | undefined | readonly (number | null)[],
    t: Translate,
    fmt: (n: number, d?: number) => string,
): string | null {
    if (!Number.isFinite(amount) || amount <= 0) return null;
    const steps = Array.isArray(rates) ? (rates as (number | null)[]) : [rates as number | null | undefined];
    const routed = steps.length > 1;
    const there = payThrough(amount, steps.map((r) => r ?? null));
    if (there === null) {
        return routed
            ? t('corridor.payThereRoutedUnseen', {
                  default: 'This node has not seen every rate on the way, so what arrives there is not known here.',
              })
            : t('corridor.payThereUnseen', {
                  default: 'This node has not yet seen the rate that community pays at, so what arrives there is not known here.',
              });
    }
    const here = fmt(amount, 2);
    const away = fmt(there, 2);
    return routed
        ? t('corridor.payThereRouted', {
              values: { here, there: away },
              default: `${here} here pays about ${away} there, at the rates this node last saw on the way`,
          })
        : t('corridor.payThere', {
              values: { here, there: away },
              default: `${here} here pays about ${away} there, as this node last saw it`,
          });
}

/** The ledger's refusal of an unfunded send. */
export const UNFUNDED_CODE = 'ET-COR-002';

/** A key given as hex, as the bytes a send names. */
export function keyBytes(keyHex: string): Key {
    const out: number[] = [];
    for (let i = 0; i < keyHex.length; i += 2) out.push(parseInt(keyHex.slice(i, i + 2), 16));
    return out;
}

// ------------------------------------------------------------- the sends ---

/** What a member is told of a send they made: five statuses, four states. */
export type SendLabel = 'waiting' | 'paid' | 'refunded' | 'lost';

/**
 * A send's status as the member reads it. `refused` is never served as a
 * status of its own (the ledger moves a refused send to `refunded` in the one
 * transition that settles it), and is read as still waiting if a node ever
 * did: the money has not come back.
 */
export function sendLabel(status: SendState): SendLabel {
    return status === 'mirrored' ? 'paid' : status === 'refunded' ? 'refunded' : status === 'lost' ? 'lost' : 'waiting';
}

type Translate = (key: string, opts?: { values?: Record<string, any>; default?: string }) => string;

/** Whether `/corridors` lists the corridor to `partner` open or closed; null where it lists none (or has not been read). */
export function corridorStatusOf(
    corridors: readonly CorridorView[] | null | undefined,
    partner: string,
): CorridorView['status'] | null {
    return corridors?.find((c) => c.partner === partner)?.status ?? null;
}

/**
 * The send's status in words: "Waiting on <chain>", "Paid", "Refunded", and a
 * lost send as the way it was lost, read off the corridor's status
 * (`corridorStatusOf`): "Lost — <chain> never settled it" while the corridor
 * is open (a retention of calendar days passed with no word from the
 * partner, `corridor::sweep_lost`), "Lost when the corridor closed" once it
 * is closed (`enact_close`), and "Lost" where this device cannot tell.
 */
export function sendStatusText(
    status: SendState,
    partner: string,
    t: Translate,
    corridorStatus: CorridorView['status'] | null = null,
): string {
    switch (sendLabel(status)) {
        case 'paid':
            return t('corridor.statusPaid', { default: 'Paid' });
        case 'refunded':
            return t('corridor.statusRefunded', { default: 'Refunded' });
        case 'lost':
            if (corridorStatus === 'open') {
                return t('corridor.statusLostUnsettled', { values: { chain: partner }, default: `Lost — ${partner} never settled it` });
            }
            if (corridorStatus === 'closed') return t('corridor.statusLost', { default: 'Lost when the corridor closed' });
            return t('corridor.statusLostPlain', { default: 'Lost' });
        default:
            return t('corridor.statusWaiting', { values: { chain: partner }, default: `Waiting on ${partner}` });
    }
}

/** The chain a send pays on: its route's last, or the partner. */
export function sendDestination(send: { partner: string; route?: readonly string[] | null }): string {
    const route = send.route ?? [];
    return route.length > 0 ? route[route.length - 1] : send.partner;
}

/**
 * The send's line: "Sent to <chain>", "Sent to <chain> through <partner>"
 * for one routed on past the partner (the hubs after it named in order), and
 * for a hub's forward, which is never a member's own, "Forwarded to <chain>
 * from <origin>".
 */
export function sendHeadText(
    send: { partner: string; route?: readonly string[] | null; forwarded_from?: ForwardedFromView | null },
    t: Translate,
): string {
    const chain = sendDestination(send);
    const origin = send.forwarded_from?.partner;
    if (typeof origin === 'string') {
        return t('corridor.forwardedTo', { values: { chain, origin }, default: `Forwarded to ${chain} from ${origin}` });
    }
    const route = send.route ?? [];
    if (route.length === 0) return t('corridor.sentTo', { values: { chain }, default: `Sent to ${chain}` });
    const via = [send.partner, ...route.slice(0, -1)].join(', ');
    return t('corridor.sentToVia', { values: { chain, via }, default: `Sent to ${chain} through ${via}` });
}

/** One send of the member's, with the corridor it went through. */
export interface MySend extends CorridorSendView {
    partner: string;
}

/** A member's sends across every corridor, newest first. */
export function sendsNewestFirst(sends: readonly MySend[]): MySend[] {
    return [...sends].sort((a, b) => b.day - a.day || b.n - a.n);
}

// ------------------------------------------------------------- the rows ----

/**
 * What a vote to close a corridor would lose: the payments still waiting on the
 * partner, which the enactment marks lost and refunds to nobody
 * (`/proposals` serves the count on the kind). `null` where none are waiting,
 * or the node served no count.
 */
export function closeLosesText(kind: Record<string, unknown>, t: Translate): string | null {
    const n = kind.sends_in_flight;
    const chain = kind.partner_chain_id;
    if (typeof n !== 'number' || !Number.isSafeInteger(n) || n <= 0 || typeof chain !== 'string') return null;
    return t('corridor.proposalLost', {
        values: { n, chain },
        default: `${n} payments still waiting on ${chain} would be lost.`,
    });
}

/** A corridor row's name: the community it is the corridor to, never a person. */
export function corridorName(partner: string, t: Translate): string {
    return t('corridor.rowName', { values: { chain: partner }, default: `Corridor to ${partner}` });
}

// --------------------------------------------------------- opening one -----

/** A partner's validator set as the opening vote carries it. */
export interface PartnerRead {
    chainId: string;
    /** `[consensus key, power]` pairs, sorted by key. */
    set: [Key, number][];
    /** The set's fingerprint, recomputed here, never read off the node. */
    fingerprint: string;
    /** The partner height the node attested the set at. */
    height: number;
}

/**
 * **Reads a partner's set out of what its node served**, `/network/validators`
 * and the height its attestation of that very answer carries (`x-edet-attest`). The fingerprint is computed here from the
 * set, so what the voters check against what that community publishes is the
 * set that goes into the vote and not a figure a node stated. `null` for a
 * body that is not a set: no validators, a key that is not 32 bytes, a power
 * that is not a positive whole number, a key twice.
 */
export function readPartner(validators: unknown, height: unknown): PartnerRead | null {
    const v = validators as { chain_id?: unknown; validators?: unknown } | null;
    if (!v || typeof v.chain_id !== 'string' || v.chain_id === '' || !Array.isArray(v.validators)) return null;
    if (typeof height !== 'number' || !Number.isSafeInteger(height) || height < 0) return null;
    const rows: { key: string; power: number }[] = [];
    for (const row of v.validators as { consensus_key?: unknown; power?: unknown }[]) {
        if (!row || typeof row.consensus_key !== 'string' || !/^[0-9a-f]{64}$/.test(row.consensus_key)) return null;
        if (typeof row.power !== 'number' || !Number.isSafeInteger(row.power) || row.power <= 0) return null;
        rows.push({ key: row.consensus_key, power: row.power });
    }
    if (rows.length === 0 || new Set(rows.map((r) => r.key)).size !== rows.length) return null;
    rows.sort((a, b) => (a.key < b.key ? -1 : a.key > b.key ? 1 : 0));
    return {
        chainId: v.chain_id,
        set: rows.map((r) => [keyBytes(r.key), r.power] as [Key, number]),
        fingerprint: setFingerprint(rows),
        height,
    };
}

/** Where a partner's set or unit was read from and what was believed of it. */
export type PartnerReading =
    | { ok: true; read: PartnerRead; unit: number | null; validators: number }
    | { ok: false; why: 'unanswered' | 'unvouched' | 'split' };

/** An answer's JSON body, or null. */
function bodyJson(body: Uint8Array): unknown {
    try {
        return JSON.parse(new TextDecoder().decode(body));
    } catch {
        return null;
    }
}

/** The power `keyHex` holds in `set`, 0 outside it. */
function powerIn(set: [Key, number][], keyHex: string): number {
    const row = set.find(([k]) => k.map((b) => b.toString(16).padStart(2, '0')).join('') === keyHex);
    return row ? row[1] : 0;
}

/**
 * **What an opening or a repointing records of a partner, from every node of
 * it that was read** (`/network/validators` and `/corridor/unit` at each):
 * an answer counts only where its attestation verifies over the bytes served,
 * under that body's own chain id, by a key of the set that body names; the
 * set believed is the one whose counted answers hold more than a third of its
 * own power (two such sets, from nodes that disagree, believe neither); its
 * height is the SMALLEST height those answers were attested at, so a node
 * that signs an absurd height cannot push the record past what an honest
 * validator of the set attested, after which no set or unit update could
 * land; the unit is the one the set's validators holding more than a third
 * of its power signed, read at a height that lowers the record's in turn.
 *
 * A node that serves a set of its own keys vouches for it; the fingerprint,
 * compared out of band with what that community publishes, is what tells
 * that set from the real one.
 */
export function vouchedPartner(
    setAnswers: PartnerAnswer[],
    unitAnswers: PartnerAnswer[],
    setPath = '/network/validators',
    unitPath = '/corridor/unit',
): PartnerReading {
    type Counted = { read: PartnerRead; key: string; height: number };
    const counted: Counted[] = [];
    for (const a of setAnswers) {
        const att = parseAttestation(a.header);
        const read = att ? readPartner(bodyJson(a.body), att.height) : null;
        if (!att || !read) continue;
        if (!verifyAttestation(read.chainId, 'GET', setPath, a.nonce, a.body, att)) continue;
        if (powerIn(read.set, att.key) === 0) continue;
        counted.push({ read, key: att.key, height: att.height });
    }
    if (counted.length === 0) return { ok: false, why: 'unanswered' };
    const groups = new Map<string, Counted[]>();
    for (const c of counted) {
        const id = `${c.read.chainId}\u0000${c.read.fingerprint}`;
        groups.set(id, [...(groups.get(id) ?? []), c]);
    }
    const clears = (set: [Key, number][], keys: string[]): boolean => {
        const total = set.reduce((n, [, p]) => n + p, 0);
        const power = [...new Set(keys)].reduce((n, k) => n + powerIn(set, k), 0);
        return power * 3 > total;
    };
    const vouched = [...groups.values()].filter((g) => clears(g[0].read.set, g.map((c) => c.key)));
    if (vouched.length === 0) return { ok: false, why: 'unvouched' };
    if (vouched.length > 1) return { ok: false, why: 'split' };
    const group = vouched[0];
    const { chainId, set, fingerprint } = group[0].read;
    let height = Math.min(...group.map((c) => c.height));

    // The unit, by the set just believed.
    const units = new Map<number, { keys: string[]; heights: number[] }>();
    for (const a of unitAnswers) {
        const att = parseAttestation(a.header);
        const unit = att ? readUnit(bodyJson(a.body), chainId) : null;
        if (!att || unit === null) continue;
        if (!verifyAttestation(chainId, 'GET', unitPath, a.nonce, a.body, att)) continue;
        if (powerIn(set, att.key) === 0) continue;
        const u = units.get(unit) ?? { keys: [], heights: [] };
        u.keys.push(att.key);
        u.heights.push(att.height);
        units.set(unit, u);
    }
    const unitsVouched = [...units.entries()].filter(([, u]) => clears(set, u.keys));
    let unit: number | null = null;
    if (unitsVouched.length === 1) {
        unit = unitsVouched[0][0];
        height = Math.min(height, ...unitsVouched[0][1].heights);
    }
    const validators = new Set(group.map((c) => c.key)).size;
    return { ok: true, read: { chainId, set, fingerprint, height }, unit, validators };
}

/**
 * **Reads a partner's unit out of what its node served**, `/corridor/unit`:
 * its `v_base` in its own minor units, which an opening or a repointing
 * records as `partner_unit`. `null` for a body that is not one, or that
 * another chain than `chainId` served.
 */
export function readUnit(unit: unknown, chainId: string): number | null {
    const u = unit as { chain_id?: unknown; v_base_minor?: unknown } | null;
    if (!u || u.chain_id !== chainId || !whole(u.v_base_minor) || u.v_base_minor === 0) return null;
    return u.v_base_minor;
}

/** A partner's unit (its `v_base` in minor units) in its major units, as a person compares it. */
export function unitMajor(vBaseMinor: number): number {
    return vBaseMinor / MINOR;
}

/**
 * **The unit a corridor proposal records**, from the `partner_unit` the node
 * discloses on an opening or a repointing: "Records its unit as <v_base>", so
 * a voter compares it with what that community serves, beside the set.
 * `null` for a kind that carries none.
 */
export function proposalUnitText(kind: Record<string, any> | null | undefined, t: Translate, fmt: (n: number, d?: number) => string): string | null {
    const unit = kind?.partner_unit;
    if (!whole(unit) || unit === 0) return null;
    return t('corridor.proposalUnit', {
        values: { unit: fmt(unitMajor(unit), 2) },
        default: `Records its unit as ${fmt(unitMajor(unit), 2)} (its v_base).`,
    });
}

/** A rate vote, as the proposals list names it: "Set the rate of the corridor to <chain>: 1 <chain> unit = x units here". */
export function rateKindText(kind: Record<string, any>, t: Translate, fmt: (n: number, d?: number) => string): string {
    const chain = String(kind.partner_chain_id ?? '');
    const rate = kind.rate_ppb;
    const units = isRate(rate) ? fmt(rateUnits(rate), rateDecimals(rate)) : '?';
    return t('governance.kind.corridorRate', {
        values: { chain, units },
        default: `Set the rate of the corridor to ${chain}: 1 ${chain} unit = ${units} units here`,
    });
}

/**
 * A forwarding switch, as the proposals list names it
 * (`api/views.ts::CorridorForwardsKindView`): "Forward payments onward to <chain>",
 * or "Stop forwarding payments onward to <chain>".
 */
export function forwardsKindText(kind: Record<string, any>, t: Translate): string {
    const chain = String(kind.partner_chain_id ?? '');
    return kind.forwarding === true
        ? t('governance.kind.corridorForwardsOn', { values: { chain }, default: `Forward payments onward to ${chain}` })
        : t('governance.kind.corridorForwardsOff', { values: { chain }, default: `Stop forwarding payments onward to ${chain}` });
}

/**
 * **The dial an opening or a repointing leaves**, from the `forwarding` the
 * node discloses on the kind (`api/views.ts::OpenCorridorKindView`,
 * `RepointCorridorKindView`): "It forwards payments onward to <chain>." or
 * "It does not forward …", the chain the corridor leads to once enacted (the
 * new one on a repointing). `null` for a kind that carries no dial.
 */
export function proposalForwardingText(kind: Record<string, any> | null | undefined, t: Translate): string | null {
    if (!kind || typeof kind.forwarding !== 'boolean') return null;
    if (kind.type !== 'open_corridor' && kind.type !== 'repoint_corridor') return null;
    const chain = String((kind.type === 'repoint_corridor' ? kind.new_chain_id : kind.partner_chain_id) ?? '');
    return kind.forwarding
        ? t('corridor.proposalForwards', { values: { chain }, default: `It forwards payments onward to ${chain}.` })
        : t('corridor.proposalForwardsOff', { values: { chain }, default: `It does not forward payments onward to ${chain}.` });
}

/** A fingerprint in groups of eight, as a person reads one aloud. */
export function groupedFingerprint(fingerprint: string): string {
    return fingerprint.match(/.{1,8}/g)?.join(' ') ?? fingerprint;
}

/**
 * **The set a corridor proposal records, as a fingerprint**, from the
 * `partner_set` the node discloses for it (`{consensus_key, power}` rows), so a
 * voter compares what is on the proposal with what the other community
 * publishes. Computed here, never read off the node. `null` for a kind that
 * carries no set, or one that carries a malformed one.
 */
export function proposalSetFingerprint(kind: Record<string, any> | null | undefined): string | null {
    const rows = kind?.partner_set;
    if (!Array.isArray(rows) || rows.length === 0) return null;
    const set: { key: string; power: number }[] = [];
    for (const r of rows as { consensus_key?: unknown; power?: unknown }[]) {
        if (!r || typeof r.consensus_key !== 'string' || !/^[0-9a-f]{64}$/.test(r.consensus_key)) return null;
        if (typeof r.power !== 'number' || !Number.isSafeInteger(r.power) || r.power <= 0) return null;
        set.push({ key: r.consensus_key, power: r.power });
    }
    return setFingerprint(set);
}
