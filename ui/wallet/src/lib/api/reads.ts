/**
 * The list and detail reads of the ledger: network, members, contracts, parameters, proposals and
 * whois, with the page walk and the truncation record behind the lists.
 */

// Type-only: erased at compile time, so this does not create a runtime
// import cycle with viewer.ts.
import type { KeyProof } from "../viewer";
import { proofCredential, read, readPublic } from "./transport";
import type { ContractView, MemberDetail, MemberSummary, NetworkView, ParamsView, ProposalsView, ValidatorsView, WhoisResult } from "./views";

/** `timeoutMs`: a deadline, for a caller outside the poll that must not be
 *  held by a node that never answers (`node.ts::primeViewerChain`). */
export const network = (base: string, timeoutMs?: number) => readPublic<NetworkView>(base, "/network", timeoutMs);

/** What a node last said it left out of a list, or `null` if it left nothing out. */
export interface Truncation {
    /** Rows this answer actually carried. */
    shown: number;
    /** Rows the node holds. */
    total: number;
    /**
     * The cursor the next page would start after, or `null` when the walk
     * reached the end. Present here means the wallet STOPPED early — it hit
     * its own page cap — so the copy that says what was left out is telling
     * the truth about a bounded walk rather than about one page.
     */
    next: number | null;
}

const truncations: Record<string, Truncation | null> = {};

/**
 * **The node answers a list in two shapes, and both are the same list.**
 *
 * A bare JSON array while the community is small, and
 * `{ <key>, truncated, total }` past the node's `MAX_VIEW_ITEMS` — its way of
 * saying it omitted rows rather than inventing a page nobody asked for. A
 * client typed only for the array does not degrade at that boundary, it
 * STOPS: the store holds an object, and every `.find`, `.filter` and `.map`
 * over it in the app is a `TypeError`, in every wallet reading that node at
 * once.
 *
 * `just view-shape-check` is blind to it — it compares the client's types
 * against the ROW the node serves, and the second shape is a different
 * envelope around the same rows.
 *
 * What the node said it omitted is RECORDED rather than dropped: a list that
 * quietly shows five hundred of nine hundred is a wrong promise, and
 * `lastTruncation` is where a view can find out. Anything neither shape
 * describes — a lying node, a proxy that rewrote the body — reads as an empty
 * list, because a degraded read is a thing the UI already handles and a
 * `TypeError` is not.
 */
function listOf<T>(body: unknown, key: string): { rows: T[]; total: number; next: number | null } {
    if (Array.isArray(body)) {
        return { rows: body as T[], total: body.length, next: null };
    }
    const rows = (body as Record<string, unknown> | null)?.[key];
    if (!Array.isArray(rows)) {
        return { rows: [], total: 0, next: null };
    }
    const total = (body as Record<string, unknown>).total;
    const next = (body as Record<string, unknown>).next;
    return {
        rows: rows as T[],
        total: typeof total === "number" ? total : rows.length,
        next: typeof next === "number" ? next : null,
    };
}

/** What the last read of `path` left out — `null` when it left nothing out. */
export const lastTruncation = (path: string): Truncation | null => truncations[path] ?? null;

/**
 * How many pages a wallet will walk before it stops and says so.
 *
 * Bounded, and the bound is the point: `next` comes from the node, so an
 * unbounded walk is a loop a lying node can start and never end. Eight pages
 * of five hundred is four thousand rows, well past any community this design
 * is for, and past it the member is told what was left out rather than shown a
 * silent prefix.
 */
export const MAX_LIST_PAGES = 8;

/**
 * Walk `path`'s pages until the node says there are no more or the wallet's own
 * page cap stops it, and record what was left out either way.
 *
 * One page is one read at the node's price, so this costs what it asks for.
 */
async function walk<T>(base: string, path: string, key: string, maxPages = MAX_LIST_PAGES): Promise<T[]> {
    const out: T[] = [];
    let after: number | null = null;
    let total = 0;
    let next: number | null = null;
    for (let page = 0; page < maxPages; page++) {
        const q: string = after === null ? "" : `?after=${after}`;
        const body: unknown = await read<unknown>(base, `${path}${q}`);
        const { rows, total: t, next: n }: { rows: T[]; total: number; next: number | null } = listOf<T>(body, key);
        out.push(...rows);
        total = t;
        next = n;
        if (n === null) break;
        after = n;
    }
    truncations[path] = next === null ? null : { shown: out.length, total, next };
    return out;
}

export const members = (base: string): Promise<MemberSummary[]> =>
    walk<MemberSummary>(base, "/members", "members");
export const memberDetail = (base: string, id: number) =>
    read<MemberDetail>(base, `/member/${id}`);
export const contracts = (base: string): Promise<ContractView[]> =>
    walk<ContractView>(base, "/contracts", "contracts");
export const params = (base: string) => read<ParamsView>(base, "/params");

export const networkValidators = (base: string) => readPublic<ValidatorsView>(base, "/network/validators");

export const proposals = (base: string) => read<ProposalsView>(base, "/proposals");

export function whois(base: string, keyHex: string, proof?: KeyProof, timeoutMs?: number): Promise<WhoisResult> {
    // `keyHex` in the PATH is the NEEDLE; the credential carries the CALLER.
    // A member resolving a counterparty proves their own key, not the one
    // they are asking about — and passing `proof` explicitly is what lets
    // onboarding present a proof over a key whose member id it does not yet
    // know. `timeoutMs` bounds it, for the check the first screen waits on.
    return read<WhoisResult>(base, `/whois/${keyHex}`, proof ? proofCredential(proof) : undefined, timeoutMs);
}
