/**
 * **Who a request puts its signer opposite.**
 *
 * A purchase names two parties by id, and the inbox shows the one that is not
 * the signer by what the reading node lists under that id: a nickname the
 * member gave it, else the address `/members` serves. A hostile node can list
 * the real seller's address on an accomplice's row, so that line is the node's
 * word until the validators have signed it (`confirm.ts::confirmIdentity`).
 * This module only says WHICH account to ask about, and whether the signer
 * pays it.
 */

import { samePartyAs, type Party } from './api';

export interface Opposite {
    /** The other party's account. */
    member: number;
    /** Whether that party is the SELLER: the signer is the one who pays. */
    seller: boolean;
}

/**
 * The member a `Sale` puts `signer` opposite, or `null` for anything else:
 * not a sale, one that does not name the signer on exactly one side, or a
 * counterparty named by KEY, which is its own name and needs no node's word.
 * Read defensively: the entry is what a node served.
 */
export function oppositeOf(tx: unknown, signer: Party | null): Opposite | null {
    const sale = tx && typeof tx === 'object' ? (tx as { Sale?: { seller?: Party; buyer?: Party } }).Sale : undefined;
    if (!sale || signer === null || !sale.seller || !sale.buyer) return null;
    const buys = samePartyAs(sale.buyer, signer);
    if (buys === samePartyAs(sale.seller, signer)) return null;
    const other: unknown = buys ? sale.seller : sale.buyer;
    const member = other && typeof other === 'object' ? (other as { Member?: unknown }).Member : undefined;
    return typeof member === 'number' && Number.isInteger(member) && member >= 0 ? { member, seller: buys } : null;
}
