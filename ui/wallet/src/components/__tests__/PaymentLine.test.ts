/**
 * **The seller is paid the cover whole, and the payment line names no
 * cost**: the buyer owes the community the cover and nothing beside it, and
 * the seller is paid it as any receipt, so both sides read the price as it is
 * split — the figures themselves where a dry run of the envelope served what
 * it books.
 *
 * Mutation that bites: render a fee, a reserve or an estimate on either side
 * again, or drop "in full" from the seller's last line, and a case below
 * fails.
 */
import { beforeAll, describe, expect, it } from 'vitest';
import { addMessages, init } from 'svelte-i18n';
import { render } from '@testing-library/svelte';
import { get } from 'svelte/store';

import PaymentLine from '../PaymentLine.svelte';
import { communityLeftUnpaid, type LeftUnpaid, type ReceiptFirst } from '../../lib/due';
import type { ContractView } from '../../lib/api';
import { epochDate } from '../../lib/epoch';
import type { GuaranteeAgainstSales } from '../../lib/sales';
import { paymentLine } from '../../lib/trade';

const line = (
    o: {
        booked?: { covered: number; uncovered: number };
        amount?: number;
        capacity?: number;
        term?: number;
    } = {},
) =>
    paymentLine({
        amount: o.amount ?? 100,
        owedByIou: 0,
        balance: 0,
        capacity: 'capacity' in o ? o.capacity : 95.5,
        rounded: false,
        maturityEpochs: o.term ?? 30,
        coverHorizon: 365,
        dust: 0.01,
        booked: o.booked ?? null,
    });

const text = (l: ReturnType<typeof line>, direction: 'buy' | 'sell') => {
    const names = direction === 'buy' ? { sellerName: 'Ada', buyerName: 'you' } : { sellerName: 'you', buyerName: 'Bo' };
    const { container } = render(PaymentLine, { props: { line: l, direction, ...names } });
    return container.textContent ?? '';
};

/** Words that would name a charge on the cover, its estimate or its rate. */
const COST_WORDS = ['fee', 'estimate', 'reserve', 'costs', 'free', '%'];

beforeAll(() => {
    addMessages('en', {});
    init({ fallbackLocale: 'en', initialLocale: 'en' });
});

describe('PaymentLine, to the buyer', () => {
    it('names the cover and the IOU exactly, and no cost', () => {
        const t = text(line(), 'buy');
        expect(t).toContain('95.50 covered by the community');
        expect(t).toContain('4.50 as an IOU Ada holds on you');
        for (const w of COST_WORDS) expect(t).not.toContain(w);
    });

    it('names no cost where a dry run booked the purchase, nor while the cover is not known', () => {
        const booked = text(line({ booked: { covered: 95.5, uncovered: 4.5 } }), 'buy');
        expect(booked).toContain('95.50 covered by the community');
        for (const w of COST_WORDS) expect(booked).not.toContain(w);
        for (const w of COST_WORDS) expect(text(line({ capacity: undefined, term: 90 }), 'buy')).not.toContain(w);
    });
});

describe('PaymentLine, to the seller', () => {
    it('is paid the cover whole, as booked or as read, and told no cost', () => {
        for (const l of [line(), line({ booked: { covered: 95.5, uncovered: 4.5 } })]) {
            const t = text(l, 'sell');
            expect(t).toContain('95.50 covered by the community and paid to you now');
            expect(t).toContain('4.50 is left as an IOU you hold on Bo');
            for (const w of COST_WORDS) expect(t).not.toContain(w);
        }
        for (const w of COST_WORDS) expect(text(line({ capacity: undefined, term: 90 }), 'sell')).not.toContain(w);
    });

    it('is told it is paid in full where nothing is left as an IOU', () => {
        const t = text(line({ amount: 50, capacity: 100 }), 'sell');
        expect(t).toContain('50.00 covered by the community and paid to you now');
        expect(t).toContain('Nothing is left to you as an IOU: you are paid in full when it is signed.');
    });

    /**
     * **An inviter is told what it stands behind**: a newcomer's first
     * purchase is covered on the inviter's standing, and a default on it is a
     * leg the inviter owes a term later, paid by what it sells, so the request
     * says it stands behind it with a term of its sales.
     *
     * Mutation that bites: drop the sentence from `payment.coveredSellGuarantee`'s
     * inline default; the inviter reads the cover and not its own term.
     */
    it('tells an inviter it stands behind a newcomer’s first purchase with a term of its sales', () => {
        const invited = paymentLine({
            amount: 100,
            owedByIou: 0,
            balance: 0,
            capacity: 500,
            rounded: false,
            maturityEpochs: 30,
            coverHorizon: 365,
            dust: 0.01,
            guarantor: true,
        });
        const t = text(invited, 'sell');
        expect(t).toContain('100.00 covered by the community on your standing');
        expect(t).toContain(
            'You stand behind it with two terms of your sales: if they do not pay by its date, you owe the community what it covered two terms later',
        );
        for (const w of COST_WORDS) expect(t).not.toContain(w);
    });
});

/**
 * **A first purchase another member stands behind is said to be its
 * standing**: the newcomer is told whose standing covers it and up to what,
 * and a seller that is not that member is told the same, with no IOU
 * promised to either.
 *
 * Mutation that bites: drop the `stoodBy` branches; the newcomer is told the
 * cover is its own capacity, which it does not have.
 */
describe('PaymentLine, a first purchase stood behind', () => {
    const stood = paymentLine({
        amount: 100,
        owedByIou: 0,
        balance: 0,
        capacity: 0,
        rounded: false,
        maturityEpochs: 30,
        coverHorizon: 365,
        dust: 0.01,
        stood: { by: 7, upTo: 60 },
    });
    const said = (direction: 'buy' | 'sell') => {
        const names = direction === 'buy' ? { sellerName: 'Ada', buyerName: 'you' } : { sellerName: 'you', buyerName: 'Bo' };
        const { container } = render(PaymentLine, { props: { line: stood, direction, ...names, stoodName: 'Cy' } });
        return container.textContent ?? '';
    };
    it('names the member to the newcomer, up to the seating', () => {
        const t = said('buy');
        expect(t).toContain("as far as Cy's standing reaches, up to 60.00, since Cy stands behind your first purchase");
        expect(t).toContain('owed to Ada as an IOU beyond it');
        expect(t).not.toContain('as an IOU Ada holds on you');
    });
    it('names the member to a seller, and promises no IOU', () => {
        const t = said('sell');
        expect(t).toContain("since Cy stands behind Bo's first purchase");
        expect(t).not.toContain('is left as an IOU you hold');
    });
});

/**
 * **A seller that is not the member standing behind the purchase answers
 * for none of it**: where a dry run served the cover, the seller of a
 * newcomer's first purchase another member stands behind is told it is that
 * member's standing and that member owes it unpaid, never the invitation's
 * "on your standing ... you owe the community" (walked on the rig: the
 * seller was told it stood behind a purchase it never guaranteed).
 *
 * Mutation that bites: drop the `coveredSellStood` branch; the seller reads
 * "You stand behind it with two terms of your sales".
 */
describe('PaymentLine, a covered first purchase stood behind, read by its seller', () => {
    const covered = paymentLine({
        amount: 60,
        owedByIou: 0,
        balance: 0,
        capacity: 0,
        rounded: false,
        maturityEpochs: 30,
        coverHorizon: 365,
        dust: 0.01,
        stood: { by: 7, upTo: 40 },
        booked: { covered: 40, uncovered: 20 },
    });
    const said = (stoodIsYou: boolean) => {
        const { container } = render(PaymentLine, {
            props: { line: covered, direction: 'sell', sellerName: 'you', buyerName: 'Bo', stoodName: 'Cy', stoodIsYou },
        });
        return container.textContent ?? '';
    };
    it("names the member's standing to a seller that is not it", () => {
        const t = said(false);
        expect(t).toContain("40.00 covered by the community on Cy's standing and paid to you now");
        expect(t).toContain('Cy owes it, not you');
        expect(t).not.toContain('You stand behind it');
        expect(t).not.toContain('on your standing');
    });
    it('tells the member standing behind it, selling, that it stands behind it', () => {
        const t = said(true);
        expect(t).toContain('on your standing');
    });
});

/**
 * **An inviter sees its last term of sales beside what it stands behind**
 * (`sales.ts::guaranteeAgainstSales`): one sentence with what it sold in the
 * last term, and a warning where its open guarantees and this cover come to
 * more. Nothing at all where no last term has run whole, and nothing on a
 * purchase that is no invitation.
 *
 * Mutations that bite: render the line whatever `line.guaranteed` says; a
 * covered sale to a member reads two terms of sales it does not stand behind.
 * Drop the warning; the inviter over its sales is told only what it sold.
 */
describe('PaymentLine, an inviter against its sales', () => {
    const invited = (guarantor: boolean) =>
        paymentLine({
            amount: 100,
            owedByIou: 0,
            balance: 0,
            capacity: 500,
            rounded: false,
            maturityEpochs: 30,
            coverHorizon: 365,
            dust: 0.01,
            guarantor,
        });
    const said = (l: ReturnType<typeof invited>, sales: GuaranteeAgainstSales | null) => {
        const { container } = render(PaymentLine, {
            props: { line: l, direction: 'sell', sellerName: 'you', buyerName: 'a new account', sales },
        });
        return container.textContent ?? '';
    };

    it('says what it sold, and warns only past it', () => {
        const under = said(invited(true), { sold: 300, behind: 250, over: false });
        expect(under).toContain('You sold 300.00 in the last term.');
        expect(under).not.toContain('more than two terms of those sales');
        const over = said(invited(true), { sold: 200, behind: 250, over: true });
        expect(over).toContain('You sold 200.00 in the last term. With this you would stand behind 250.00, more than two terms of those sales.');
    });

    it('says a seller that sold nothing so', () => {
        expect(said(invited(true), { sold: 0, behind: 100, over: true })).toContain(
            'You sold nothing in the last term. With this you would stand behind 100.00, more than two terms of those sales.',
        );
    });

    it('says nothing without a last term, nor on a purchase that is no invitation', () => {
        expect(said(invited(true), null)).not.toContain('in the last term');
        expect(said(invited(false), { sold: 0, behind: 100, over: true })).not.toContain('in the last term');
    });
});

/**
 * **What the seller is paid pays its own debts first**, said once on its
 * side of the card (`due.ts::receiptPaysFirst`): a seed member read "10.00
 * from Bo's negative debt" with nothing saying the 10.00 went to what members
 * lent on its leg, and a defaulter "you are paid in full" over a receipt
 * that went to its default.
 *
 * Mutation that bites: render the line for the buyer, or drop it for the
 * seller; a case below fails.
 */
describe('PaymentLine, what the seller is paid pays first', () => {
    const FIRST = 'What you are paid first pays what you owe, earliest due first';
    const said = (l: ReturnType<typeof line>, direction: 'buy' | 'sell', paysFirst: ReceiptFirst | null) => {
        const names = direction === 'buy' ? { sellerName: 'Ada', buyerName: 'you' } : { sellerName: 'you', buyerName: 'Bo' };
        const { container } = render(PaymentLine, { props: { line: l, direction, ...names, paysFirst } });
        return container.textContent ?? '';
    };

    it("says a seed member's receipt goes back to the members who lent its leg, once", () => {
        const t = said(line({ amount: 10, capacity: 100 }), 'sell', { parts: [{ kind: 'lent', amount: 10 }], left: 0 });
        expect(t).toContain(
            `${FIRST}: 10.00 back to the members who lent your share of a default you stood behind; nothing is left to you.`,
        );
        expect(t.split(FIRST).length - 1).toBe(1);
    });

    it("says a defaulter's receipt goes to its default, and what is left", () => {
        const t = said(line({ amount: 20, capacity: 100 }), 'sell', { parts: [{ kind: 'default', amount: 14 }], left: 6 });
        expect(t).toContain(`${FIRST}: 14.00 to your default; 6.00 is left to you, as negative debt.`);
    });

    it('names debts as other only after another kind', () => {
        const t = said(line({ amount: 8, capacity: 100 }), 'sell', {
            parts: [
                { kind: 'leg', amount: 5 },
                { kind: 'debt', amount: 3 },
            ],
            left: 0,
        });
        expect(t).toContain('5.00 to your share of a default you stood behind, owed to the community, 3.00 to your other debts');
        expect(said(line({ amount: 8, capacity: 100 }), 'sell', { parts: [{ kind: 'debt', amount: 8 }], left: 0 })).toContain(
            '8.00 to your debts;',
        );
    });

    it('says it without a figure where the walk cannot be known', () => {
        const t = said(line(), 'sell', { parts: null, left: null });
        expect(t).toContain(`${FIRST}; only what is left is yours.`);
    });

    it('says nothing to a buyer, nor to a seller who owes nothing', () => {
        expect(said(line(), 'buy', { parts: [{ kind: 'debt', amount: 5 }], left: 0 })).not.toContain(FIRST);
        expect(said(line(), 'sell', null)).not.toContain(FIRST);
    });
});

/**
 * **A seller is told what the netting leaves owed to the community**, on the
 * line under the netting (`due.ts::communityLeftUnpaid`), in the shape of the
 * netting-order fixture: it owes the community 200 due on day 30 and its buyer
 * 400 by IOU due on day 40, and sells that buyer 250, all of which nets.
 *
 * Mutations that bite: render the line for the buyer too; drop it from the
 * seller's side; swap the one-debt and several-debt strings; say the exact
 * sentence where the receipt is not known.
 */
describe('PaymentLine, what the netting leaves owed to the community', () => {
    const row = (id: number, over: Partial<ContractView>): ContractView =>
        ({ id, debtor: 1, creditor: 2, status: 'active', created_epoch: 0, accepted_epoch: 0, covered: false, uncovered: 0, ...over }) as ContractView;
    const owes = [
        row(1, { owed: 'purchase', outstanding: 200, original: 200, community_part: 200, creditor_part: 0, in_kind: 0, covered: true, maturity_epoch: 30 }),
        row(2, { owed: 'creditor', outstanding: 400, original: 400, community_part: 0, creditor_part: 400, in_kind: 400, uncovered: 400, maturity_epoch: 40 }),
    ];
    const sold = paymentLine({
        amount: 250,
        owedByIou: 400,
        balance: null,
        capacity: undefined,
        rounded: true,
        maturityEpochs: 30,
        coverHorizon: 365,
        dust: 0.01,
    });
    const unpaid = communityLeftUnpaid({
        owes,
        me: 1,
        debt: 600,
        received: 0,
        netted: { creditor: 2, amount: sold.nets },
        listing: false,
    });
    const said = (direction: 'buy' | 'sell', u: LeftUnpaid | null) => {
        const names = direction === 'buy' ? { sellerName: 'Ada', buyerName: 'you' } : { sellerName: 'you', buyerName: 'Bo' };
        return render(PaymentLine, { props: { line: sold, direction, ...names, unpaid: u } }).container;
    };
    const day = (epoch: number) => get(epochDate)(epoch);

    it('tells the seller the 200 and its date, directly under what nets', () => {
        const items = [...said('sell', unpaid).querySelectorAll('li')].map((li) => li.textContent?.trim());
        expect(items[0]).toBe('250.00 pays down what you owe Bo, earliest due first.');
        expect(items[1]).toBe(`This sale leaves the 200.00 you owe the community, due ${day(30)}, unpaid.`);
    });

    it('tells the buyer nothing of it, and the seller nothing where nothing is left', () => {
        expect(said('buy', unpaid).textContent).not.toContain('you owe the community');
        expect(said('sell', null).textContent).not.toContain('you owe the community');
    });

    it('names the sum and the earliest date of several', () => {
        expect(said('sell', { amount: 270, due: 20, rows: 2, exact: true }).textContent).toContain(
            `This sale leaves 270.00 you owe the community unpaid, the first of it due ${day(20)}.`,
        );
    });

    it('says what the netting pays none of where the receipt is not known', () => {
        const one = said('sell', { amount: 200, due: 30, rows: 1, exact: false }).textContent ?? '';
        expect(one).toContain(`That pays nothing of the 200.00 you owe the community, due ${day(30)}.`);
        expect(one).not.toContain('This sale leaves');
        expect(said('sell', { amount: 270, due: 20, rows: 2, exact: false }).textContent).toContain(
            `That pays nothing of the 270.00 you owe the community, the first of it due ${day(20)}.`,
        );
    });
});

/**
 * **"The rest" only where something stands above it**: a seller who cannot
 * see the buyer's negative debt is told the amount comes from it first, as
 * "the rest" after what nets and as the amount itself where nothing nets.
 *
 * Mutation that bites: render `payment.balanceUnknown` whatever nets, and the
 * second case fails.
 */
describe('PaymentLine, to a seller who cannot see the negative debt', () => {
    const unseen = (owedByIou: number) =>
        paymentLine({
            amount: 4,
            owedByIou,
            balance: null,
            capacity: 4,
            rounded: true,
            maturityEpochs: 30,
            coverHorizon: 365,
            dust: 0.01,
        });
    const items = (l: ReturnType<typeof unseen>) =>
        [...render(PaymentLine, { props: { line: l, direction: 'sell', sellerName: 'you', buyerName: 'Bo' } }).container.querySelectorAll('li')].map(
            (li) => li.textContent?.trim(),
        );

    it('calls it the rest under what nets', () => {
        const said = items(unseen(1));
        expect(said[0]).toBe('1.00 pays down what you owe Bo, earliest due first.');
        expect(said[1]).toBe("The rest, 3.00, comes first from Bo's negative debt, as far as it reaches; this screen does not show their negative debt.");
    });

    it('names the amount where nothing nets', () => {
        const said = items(unseen(0));
        expect(said[0]).toBe("4.00 comes first from Bo's negative debt, as far as it reaches; this screen does not show their negative debt.");
        expect(said.join(' ')).not.toContain('The rest');
    });
});
