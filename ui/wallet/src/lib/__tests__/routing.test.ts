import { describe, expect, it } from 'vitest';

import { decideRoute, declineMessage } from '../submit';
import { txSummary } from '../txSummary';
import { bytesToHex } from '../crypto';

describe('decideRoute', () => {
    it('goes direct when this device holds enough required secrets', () => {
        // Unilateral action, my own secret held.
        expect(decideRoute(1, 1, 1)).toBe('direct');
        // Permissionless crank (MarkExpired): nothing required.
        expect(decideRoute(0, 0, 0)).toBe('direct');
    });

    it('parks in the pending pool when counterparties must sign', () => {
        // Bilateral contract: I hold only my side.
        expect(decideRoute(2, 2, 1)).toBe('pending');
        // Guardian rotation, threshold 2 of 3, I am one guardian.
        expect(decideRoute(3, 2, 1)).toBe('pending');
    });

    it('refuses when no required signature can be produced here', () => {
        expect(decideRoute(2, 2, 0)).toBe('unsignable');
    });
});

describe('declineMessage', () => {
    it('is domain-separated from the transaction digest', () => {
        const digest = 'ab'.repeat(32);
        const msg = declineMessage(digest);
        expect(msg).toHaveLength(32);
        expect(bytesToHex(msg)).not.toBe(digest);
        // Deterministic.
        expect(bytesToHex(declineMessage(digest))).toBe(bytesToHex(msg));
    });
});

describe('txSummary', () => {
    const deps = {
        t: (_k: string, o?: { default?: string }) => o?.default ?? _k,
        nameOf: (id: number | null | undefined) => `M${id}`,
        fmt: (n: number) => n.toFixed(2),
        // An epoch is an absolute day, so the summary asks for the date rather
        // than printing a number nobody can place (`lib/epoch.ts`). Named here
        // so the assertion below reads what it is.
        dateOf: (epoch: number) => `D${epoch}`,
    };

    it('renders a purchase in plain language', () => {
        const s = txSummary({ Sale: { seller: 1, buyer: 0, amount: 30, maturity_epochs: 30, arb: null } }, deps);
        expect(s).toContain('M0 buys 30.00 from M1');
    });

    /**
     * **A purchase's line says when what it books falls due.** The seller
     * signed a purchase from a summary that named the amount and the parties
     * and never the date; the term is from signing, so with today's epoch it
     * is a day, and without it the term itself.
     */
    it('names the due date of a purchase', () => {
        const sale = { Sale: { seller: { Member: 1 }, buyer: { Member: 2 }, amount: 30, maturity_epochs: 30, arb: null } };
        expect(txSummary(sale, { ...deps, epoch: 100 })).toContain('due D130');
        expect(txSummary(sale, deps)).toContain('due 30 days after signing');
    });

    /**
     * **A purchase pays the seller, and says what is left owing.** Nothing of
     * a debt moves onto the buyer from anybody else: what the seller owes the
     * buyer and the buyer's negative debt do not pay is what the buyer owes.
     */
    it('says what the seller owes the buyer and the negative debt leave is owed', () => {
        const sale = { Sale: { seller: { Member: 1 }, buyer: { Member: 2 }, amount: 30, maturity_epochs: 30, arb: null } };
        const s = txSummary(sale, { ...deps, epoch: 100 });
        expect(s).toContain("what M1 owes the buyer and the buyer's negative debt do not pay is owed");
        expect(s).not.toContain('creditors');
    });

    /**
     * **A purchase sent with no term books nothing**, so it has no date to
     * state: the ledger refuses it unless what the seller owes the buyer and
     * the buyer's negative debt pay it whole.
     */
    it('says a term-less purchase is paid in full or refused', () => {
        const paid = { Sale: { seller: { Member: 1 }, buyer: { Member: 2 }, amount: 30, maturity_epochs: 0, arb: null } };
        const s = txSummary(paid, { ...deps, epoch: 100 });
        expect(s).toContain('paid in full');
        expect(s).toContain('refused if those do not reach');
        expect(s).not.toContain('due D');
    });

    /**
     * **A sale that only pays down what the seller owes says so.** It is an
     * ordinary `Sale` on the wire, and a purchase's own line — a payment, a
     * date — would tell the creditor being paid back in kind that they are
     * paying. The caller holds the book and answers whether it only nets.
     */
    it('describes a sale that only pays down what the seller owes, with no date and nothing booked', () => {
        const repay = { Sale: { seller: { Member: 1 }, buyer: { Member: 2 }, amount: 40, maturity_epochs: 0, arb: null } };
        expect(txSummary(repay, { ...deps, epoch: 100 })).toContain('M2 buys 40.00');
        const s = txSummary(repay, { ...deps, epoch: 100, coverHorizon: 365, netsEntirely: () => true });
        expect(s).toContain('M1 pays down 40.00 owed to M2 by selling to them');
        expect(s).toContain('no negative debt moves');
        expect(s).toContain('nothing is booked');
        expect(s).not.toContain('due D');
        expect(s).not.toContain('days after signing');
    });

    it('says so when a sale that only pays down carries a panel', () => {
        const arb = { arbiters: [3, 4], quorum: 2, window_epochs: 60, award_cap: 40 };
        const sale = { Sale: { seller: { Member: 1 }, buyer: { Member: 2 }, amount: 40, maturity_epochs: 0, arb } };
        const s = txSummary(sale, { ...deps, epoch: 100, netsEntirely: () => true });
        expect(s).toContain('M1 pays down 40.00 owed to M2');
        expect(s).toContain('with an arbitration panel: 2 of 2 must attest within 60 days of signing, award ceiling 40.00');
    });

    it('flags a term past the cover horizon, and only then', () => {
        const long = { Sale: { seller: { Member: 1 }, buyer: { Member: 2 }, amount: 30, maturity_epochs: 400, arb: null } };
        const short = { Sale: { seller: { Member: 1 }, buyer: { Member: 2 }, amount: 30, maturity_epochs: 30, arb: null } };
        expect(txSummary(long, { ...deps, epoch: 100, coverHorizon: 365 })).toContain('the community covers none of it');
        expect(txSummary(short, { ...deps, epoch: 100, coverHorizon: 365 })).not.toContain('covers none');
        expect(txSummary(long, deps)).not.toContain('covers none');
    });

    it('says a purchase carries a panel, and what it is', () => {
        const arb = { arbiters: [7, 8, 9], quorum: 2, window_epochs: 60, award_cap: 30 };
        const s = txSummary({ Sale: { seller: { Member: 1 }, buyer: { Member: 2 }, amount: 30, maturity_epochs: 30, arb } }, deps);
        expect(s).toContain('arbitration panel');
        expect(s).toContain('2 of 3');
        expect(s).toContain('60 days');
        const plain = txSummary({ Sale: { seller: { Member: 1 }, buyer: { Member: 2 }, amount: 30, maturity_epochs: 30, arb: null } }, deps);
        expect(plain).not.toContain('arbitration');
    });

    /**
     * **A sale is said to the member who is a party to it**, in a sentence of
     * its own: "you" dropped into the third-person line read "what you owes
     * them" in English and "da tu" in Italian, and a member it did not cover
     * read their own address. Mutation that bites: `isMe` always false (each
     * line names M1); the buyer and seller branches swapped ("You buy" from
     * the seller's side).
     */
    describe('said to the member who is a party', () => {
        const sale = { Sale: { seller: { Member: 1 }, buyer: { Member: 2 }, amount: 30, maturity_epochs: 30, arb: null } };
        const paid = { Sale: { seller: { Member: 1 }, buyer: { Member: 2 }, amount: 30, maturity_epochs: 0, arb: null } };
        const nets = { ...deps, epoch: 100, netsEntirely: () => true };

        it('a purchase, from the seller and from the buyer', () => {
            expect(txSummary(sale, { ...deps, epoch: 100, me: 1 })).toBe(
                "M2 buys 30.00 from you; what you owe the buyer and the buyer's negative debt do not pay is owed, due D130",
            );
            expect(txSummary(sale, { ...deps, epoch: 100, me: 2 })).toBe(
                'You buy 30.00 from M1; what M1 owes you and your negative debt do not pay, you owe, due D130',
            );
        });

        it('a purchase paid in full, with no "you owes"', () => {
            const s = txSummary(paid, { ...deps, me: 1 });
            expect(s).toContain('M2 buys 30.00 from you, paid in full from what you owe them');
            expect(s).not.toContain('you owes');
            expect(txSummary(paid, { ...deps, me: 2 })).toContain('You buy 30.00 from M1, paid in full from what M1 owes you and your negative debt');
        });

        it('a sale that pays down, to the creditor and by the debtor', () => {
            expect(txSummary(sale, { ...nets, me: 2 })).toContain('M1 pays down 30.00 owed to you by selling to you');
            expect(txSummary(sale, { ...nets, me: 1 })).toContain('You pay down 30.00 owed to M2 by selling to them');
        });

        it('keeps the third person for anybody else, and a key is never the member', () => {
            expect(txSummary(sale, { ...deps, me: 3 })).toContain('M2 buys 30.00 from M1');
            expect(txSummary(sale, deps)).toContain('M2 buys 30.00 from M1');
            const key = Array(32).fill(1);
            const newcomer = { Sale: { seller: { Member: 1 }, buyer: { Key: key }, amount: 30, maturity_epochs: 30, arb: null } };
            expect(txSummary(newcomer, { ...deps, me: 1 })).toContain('a new account (01010101…) buys 30.00 from you');
        });

        it('says "you" to a key with no account yet, which a member buys from', () => {
            const key = Array(32).fill(1);
            const fromKey = { Sale: { seller: { Key: key }, buyer: { Member: 5 }, amount: 98.5, maturity_epochs: 0, arb: null } };
            // Read on the key's own device: it is the seller, said as "you".
            const mine = txSummary(fromKey, { ...deps, me: null, myKey: Uint8Array.from(key) });
            expect(mine).toContain('M5 buys 98.50 from you, paid in full from what you owe them');
            expect(mine).not.toContain('a new account');
            // Another key, or no key at all: still the third person.
            expect(txSummary(fromKey, { ...deps, me: null, myKey: Array(32).fill(2) })).toContain('M5 buys 98.50 from a new account (01010101…)');
            expect(txSummary(fromKey, { ...deps, me: 5 })).toContain('You buy 98.50 from a new account (01010101…)');
        });

        it('carries the panel and the horizon flag on the line said to the member', () => {
            const arb = { arbiters: [7, 8], quorum: 2, window_epochs: 60, award_cap: 30 };
            const long = { Sale: { seller: { Member: 1 }, buyer: { Member: 2 }, amount: 30, maturity_epochs: 400, arb } };
            const s = txSummary(long, { ...deps, epoch: 100, coverHorizon: 365, me: 1 });
            expect(s).toContain('from you');
            expect(s).toContain('arbitration panel');
            expect(s).toContain('the community covers none of it');
        });
    });

    it('names a support listing by the shares it gives, the count where no noun agrees with it', () => {
        expect(txSummary({ ListBeneficiaries: { supporter: 1, entries: [[2, 0.5]] } }, deps)).toBe(
            'M1 lists who takes a share of its sales; beneficiaries: 1',
        );
        expect(txSummary({ ListBeneficiaries: { supporter: 1, entries: [] } }, deps)).toBe(
            'M1 lists who takes a share of its sales; beneficiaries: 0',
        );
    });

    it('names a lowering of a seed as a lowering', () => {
        expect(txSummary({ DeclareSeed: { member: 1, seed: 40 } }, deps)).toBe('Lower seed to 40.00');
        expect(txSummary({ DeclareSeed: { member: 1, seed: 0 } }, deps)).toBe('Withdraw seed');
    });

    it("names a validator key's registration and its retirement", () => {
        expect(txSummary({ SetConsensusKey: { member: 3, key: Array(32).fill(1), proof: Array(64).fill(2) } }, deps)).toContain('Register M3');
        expect(txSummary({ SetConsensusKey: { member: 3, key: null, proof: Array(64).fill(0) } }, deps)).toContain('Retire M3');
    });

    it('renders a guardian rotation', () => {
        const s = txSummary({ RotateRequest: { member: 4, new_keys: [[1]] } }, deps);
        expect(s).toContain('M4');
        expect(s.toLowerCase()).toContain('key');
    });

    it('falls back to the kind name for unknown transactions', () => {
        expect(txSummary({ SomethingNew: {} }, deps)).toBe('SomethingNew');
    });
});
