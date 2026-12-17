/**
 * **How another member has dealt with me on the ledger**, read off my own
 * contracts and nothing else.
 *
 * The community page scores a member from what the community has put behind
 * them; it says nothing about what they have done with ME, which is the one
 * fact a person actually weighs before trusting somebody again. Everything
 * here comes from contracts this member is a party to — what the node already
 * serves them — so no debt between two other people is ever read.
 */

import type { ContractView } from './api';

/**
 * **Counted on the rows between the pair, and owed only by IOU.** A purchase
 * row names its seller as creditor, but its covered part is owed to the
 * COMMUNITY — the seller was paid for it at once — so an open row counts as
 * owed between the two only while it carries a creditor's part
 * (`ContractView.creditor_part`). A row closes as settled when it is paid, or
 * cured when it is paid after defaulting, whoever's receipt paid it: that is
 * what "paid" counts, from either side.
 */
export interface Dealings {
    /** Every row between the two of us, open or closed, either way round:
     *  a purchase whose covered part is owed to the community is still a
     *  contract between the two who traded. */
    contracts: number;
    /** Rows of theirs toward me that are paid: settled or cured. */
    paidMe: number;
    /** IOUs of theirs to me past due right now. */
    pastDueToMe: number;
    /** IOUs of theirs to me still open and not yet due. */
    owedToMeOpen: number;
    /** Rows of mine toward them that are paid: settled or cured. */
    iPaid: number;
    /** IOUs of mine to them still open, due or not. */
    iOweOpen: number;
}

export function dealingsWith(contracts: ContractView[], me: number, them: number): Dealings {
    const d: Dealings = { contracts: 0, paidMe: 0, pastDueToMe: 0, owedToMeOpen: 0, iPaid: 0, iOweOpen: 0 };
    for (const c of contracts) {
        const theyOweMe = c.debtor === them && c.creditor === me;
        const iOweThem = c.debtor === me && c.creditor === them;
        if (!theyOweMe && !iOweThem) continue;
        d.contracts += 1;
        const paid = c.status === 'settled' || c.status === 'cured';
        const iou = (c.creditor_part ?? 0) > 0;
        if (theyOweMe) {
            if (paid) d.paidMe += 1;
            else if (c.status === 'expired' && iou) d.pastDueToMe += 1;
            else if (c.status === 'active' && iou) d.owedToMeOpen += 1;
        } else {
            if (paid) d.iPaid += 1;
            else if ((c.status === 'active' || c.status === 'expired') && iou) d.iOweOpen += 1;
        }
    }
    return d;
}

/** Whether there is anything to say at all. */
export function hasDealings(d: Dealings): boolean {
    return d.contracts > 0;
}
