/**
 * **The purchase form's resting state**, decided here and tested, because the
 * page cannot be.
 *
 * A purchase asks two things of the buyer — who, and how much — and shows the
 * one fact nothing else on screen does: how it will be paid, part by part
 * (`trade.ts::paymentLine`). Those stay on screen. The term and the optional
 * arbitration panel have defaults that serve an ordinary purchase, so they
 * fold behind one disclosure whose closed line says what the defaults ARE —
 * the date anything booked falls due, and whether a panel is agreed — rather
 * than that options exist.
 */

import { booksDebt, type PaymentLine } from './trade';

/**
 * A field that follows a computed default until the member types their own:
 * the maturity follows the network's minimum, the arbitration window the
 * maturity, the quorum the panel. `lastAuto` is the default this field last
 * held; a value still equal to it, or empty, was never the member's.
 */
export function followAuto(current: string, lastAuto: string, auto: string): string {
    return current === '' || current === lastAuto ? auto : current;
}

/** What the folded options' closed line says. */
export interface BuyOptionsLine {
    /** `date`: the day what it books falls due; `nothing`: it books nothing —
     *  netted, or paid from the buyer's balance — so no term is used;
     *  `invalid`: the term typed is below the network's minimum, or the clock
     *  is not known yet. */
    due: 'date' | 'nothing' | 'invalid';
    /** The panel's size when one is agreed, else null. */
    panel: number | null;
}

export function buyOptionsLine(o: {
    dueDate: string | null;
    line: PaymentLine | null;
    dust: number;
    withArb: boolean;
    arbiters: number;
}): BuyOptionsLine {
    const books = booksDebt(o.line, o.dust);
    return {
        due: !books ? 'nothing' : o.dueDate !== null ? 'date' : 'invalid',
        panel: o.withArb ? o.arbiters : null,
    };
}

/**
 * **The term a purchase is sent with.** Read on the buyer's own figures: a
 * purchase that books nothing — what the seller owes the buyer nets it, and
 * the buyer's balance pays the rest — goes out with NO term. On the ledger a
 * term-less purchase that would book anything is refused (`sale::sale`,
 * `ET-CTR-009`), so whatever the book and the balance are by the time it
 * commits, it can only pay and never becomes a debt the buyer did not date —
 * which is also what lets the seller's acceptance rule sign a creditor's
 * purchase that only nets (`autosign.ts::repaysMyDebt`). One that books
 * anything — a covered part or an IOU — keeps the term chosen, panel or not.
 *
 * **A purchase made with no node answering always names the term chosen**:
 * the ledger refuses one with none (`count::screen`, `ET-CNT-004`), whatever
 * it books, so even one that only pays down what the seller owes goes out
 * dated (`offline`).
 */
export function saleTerm(o: { line: PaymentLine | null; dust: number; chosen: number; offline?: boolean }): number {
    return o.offline === true || booksDebt(o.line, o.dust) ? o.chosen : 0;
}

/**
 * **Whether the bond notice prices this purchase on the book at its amount.**
 * The ledger says which sale is free (`sale::repays`, `sale::pays_down`): one
 * that only nets is a repayment, and one that books nothing — the buyer's
 * negative debt pays what does not net — is free when every unit it brings
 * pays down what the seller owes, which only the node can see. So such a
 * purchase, with no panel, is quoted at its own amount and again as that
 * moves; one that books is bonded whatever its amount, and quoted once.
 */
export function pricedOnBook(o: { repayment: boolean; withArb: boolean; line: PaymentLine | null; dust: number }): boolean {
    return o.repayment || (!o.withArb && o.line !== null && !booksDebt(o.line, o.dust));
}
