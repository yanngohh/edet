/**
 * The corridor reads: this chain's partners, the route to another ledger, a member's sends across
 * a corridor and a partner's own answer.
 */

import { ATTEST_HEADER } from "../attest";
import { nonceHeader } from "./party";
import { read, readPublic } from "./transport";
import type { CorridorSendView, CorridorView, RouteView } from "./views";

// ------------------------------------------------------------ corridors ----

export const corridors = (base: string) => readPublic<CorridorView[]>(base, "/corridors");
/** How this ledger reaches `to` (`RouteView`): one anonymous read of the member's own node, two partners deep. */
export const corridorRoute = (base: string, to: string) =>
    readPublic<RouteView>(base, `/corridor/route?to=${encodeURIComponent(to)}&hops=2`);
/**
 * **A member's own sends across a corridor**, read with the acting member's
 * credential and answered SEALED to its key like any signed read: the node
 * serves them to that member alone (anonymous is a 404), since a crossing is
 * a purchase and as private as one.
 */
export const corridorSends = (base: string, partner: string, member: number) =>
    read<CorridorSendView[]>(base, `/corridor/${encodeURIComponent(partner)}/sends/${member}`);

/**
 * **One anonymous read of another chain's node, as it arrived**: the body's
 * bytes and its `x-edet-attest` header beside the nonce it was asked with
 * (`corridor.ts::PartnerAnswer`). Nothing is believed here: this wallet does
 * not hold that community's set, so an opening or a repointing reads every
 * node it is given and believes what the set those answers name vouches for
 * (`corridor.ts::vouchedPartner`). Bounded: a node that never answers is
 * given up after `timeoutMs`.
 */
export interface PartnerAnswer {
    url: string;
    nonce: Uint8Array;
    body: Uint8Array;
    header: string | null;
}

export async function partnerAnswer(base: string, path: string, timeoutMs = 5000): Promise<PartnerAnswer> {
    const asked = nonceHeader();
    const ctl = new AbortController();
    const timer = setTimeout(() => ctl.abort(), timeoutMs);
    try {
        const res = await fetch(`${base}${path}`, { headers: asked.headers, signal: ctl.signal });
        if (!res.ok) throw new Error(`${path}: ${res.status}`);
        const body = new Uint8Array(await res.arrayBuffer());
        return { url: base, nonce: asked.nonce, body, header: res.headers?.get(ATTEST_HEADER) ?? null };
    } finally {
        clearTimeout(timer);
    }
}
