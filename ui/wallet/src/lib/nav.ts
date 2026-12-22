/**
 * **Which sections the drawer lists**, decided here and tested, because the
 * app shell cannot be.
 *
 * A section is listed where the member acts in it, and two are listed for
 * every member to read: Network, the network's status (its nodes, whether
 * they agree, its validators), and Help (the words the wallet uses, the tour,
 * the version). Settings holds only choices, the network among them.
 * Governance is a place to act for a seed member, whose assent is a share of
 * the external seed, and for a validator, whose node orders the ledger it
 * changes; everybody else reads it inside Community — the proposals and the
 * governed constants, with no assent offered. A proposal stays open to them
 * there: a seed amendment is how an institution outside the seed asks to be
 * admitted. Node is the node this computer runs, listed after Network only
 * where one is set up here (`nodeHost.ts::nodeSectionShown`): what it shows
 * is that node, not the network.
 *
 * The ids key the locale strings and the tour (`app.sections.<id>`), so they
 * never renumber; the render order is this list's.
 */

import { writable } from 'svelte/store';

import type { MemberDetail } from './api';
import { isSeedMember } from './home';

export const SECTION = {
    wallet: 0,
    transactions: 1,
    contracts: 2,
    receivables: 3,
    community: 4,
    support: 5,
    governance: 8,
    settings: 10,
    requests: 11,
    network: 12,
    help: 13,
    node: 14,
} as const;

/**
 * **A section some page asks the shell to open** (`SECTION`'s id), cleared by
 * the shell once it has: a note on My Wallet that points at the support
 * circle opens it from there, Settings' connection points at Network, and a
 * "see" line in an opened explanation opens Help at a word.
 */
export const sectionRequest = writable<number | null>(null);

/**
 * **The glossary word Help should show** (`lib/glossary.ts`'s id), cleared by
 * the glossary once it has scrolled to it.
 */
export const glossaryRequest = writable<string | null>(null);

/** Open Help at one word of the glossary. */
export function openGlossary(id: string): void {
    glossaryRequest.set(id);
    sectionRequest.set(SECTION.help);
}

/** The two roles beyond trading. */
export interface Role {
    seedMember: boolean;
    validator: boolean;
}

export function roleOf(me: Pick<MemberDetail, 'seed' | 'is_validator'> | null | undefined, dust: number): Role {
    return { seedMember: isSeedMember(me, dust), validator: !!me?.is_validator };
}

/** Does this member act in governance, and so find it in the drawer? */
export function governsFromDrawer(role: Role): boolean {
    return role.seedMember || role.validator;
}

/** The drawer, in render order. `nodeHere`: a node is set up on this
 *  computer (`nodeHost.ts::nodeHere`). */
export function drawerSections(role: Role, nodeHere = false): number[] {
    const list: number[] = [
        SECTION.wallet,
        SECTION.requests,
        SECTION.transactions,
        SECTION.contracts,
        SECTION.receivables,
        SECTION.community,
        SECTION.support,
    ];
    if (governsFromDrawer(role)) list.push(SECTION.governance);
    list.push(SECTION.network);
    if (nodeHere) list.push(SECTION.node);
    list.push(SECTION.settings, SECTION.help);
    return list;
}
