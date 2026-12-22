/**
 * **Moving an IOU's due date later, as a member starts it.**
 *
 * The rule is the ledger's (`apply::extend`): a live row that owes the
 * community nothing, to a date strictly later than its own and no further than
 * `MAX_HORIZON_EPOCHS` from today, signed by its debtor and its creditor. The
 * wallet offers it only where the ledger would accept some date, so a refusal
 * the node would give is never the first the member hears of it.
 *
 * Mutations that bite: drop the `covered` branch of `extendBlocker` (the
 * covered cases read null); drop its carried-over branch (the carried row
 * reads null); drop the `left` branch (the departed party's row reads null); compare `<` for `<=` in `extendProblem` (the
 * same-date case passes); drop the horizon bound (the far case passes); build
 * the plan with one signer (the signers case); change the constant (the pin
 * to the kernel); have `extensionWaiting` answer false (the waiting case).
 */
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

import { describe, expect, it } from 'vitest';

import { asMember, tx, type ContractView } from '../api';
import {
    MAX_HORIZON_EPOCHS,
    canExtend,
    counterpartyOf,
    extendBlocker,
    extendProblem,
    extendedContract,
    extensionWaiting,
    latestDueDate,
} from '../extend';

/** An IOU between members 2 (the debtor) and 5 (the creditor), due on day 100. */
const iou = (over: Partial<ContractView> = {}): ContractView => ({
    id: 7,
    debtor: 2,
    creditor: 5,
    outstanding: 30,
    original: 30,
    status: 'active',
    maturity_epoch: 100,
    created_epoch: 10,
    accepted_epoch: 10,
    owed: 'creditor',
    community_part: 0,
    creditor_part: 30,
    in_kind: 30,
    covered: false,
    uncovered: 30,
    ...over,
});

const TODAY = 60;

describe('which rows can be extended', () => {
    it('offers an IOU to either of its two parties, and to nobody else', () => {
        expect(extendBlocker(iou(), 2)).toBeNull();
        expect(extendBlocker(iou(), 5)).toBeNull();
        expect(extendBlocker(iou(), 9)).toBe('not-a-party');
        expect(extendBlocker(iou(), null)).toBe('not-a-party');
    });

    it('offers a purchase whose cover the buyer never drew, which is an IOU all the way', () => {
        expect(extendBlocker(iou({ owed: 'purchase', community_part: 0, creditor_part: 30 }), 2)).toBeNull();
    });

    it('refuses a covered row: its covered part has nobody to consent for it', () => {
        expect(extendBlocker(iou({ owed: 'purchase', community_part: 30, creditor_part: 0 }), 2)).toBe('covered');
        // Partly covered is still covered: the ledger moves a row only if it owes the community NOTHING.
        expect(extendBlocker(iou({ owed: 'purchase', community_part: 10, creditor_part: 20 }), 5)).toBe('covered');
        expect(extendBlocker(iou({ owed: 'community', community_part: 30, creditor_part: 0 }), 2)).toBe('covered');
        expect(extendBlocker(iou({ owed: 'levy' }), 2)).toBe('covered');
    });

    it('refuses a row carried over: the seed stands behind its date, and neither signer loses by it', () => {
        // Owed to the member that carried it, so it owes the community
        // nothing, and still covered (`Contract::carried`).
        const carried = iou({ covered: true, uncovered: 0 });
        expect(extendBlocker(carried, 2)).toBe('covered');
        expect(extendBlocker(carried, 5)).toBe('covered');
        expect(canExtend(carried, 2, TODAY)).toBe(false);
    });

    it('does not read a figure the node did not serve as owing the community nothing', () => {
        const hidden = { ...iou() } as Partial<ContractView>;
        delete hidden.community_part;
        expect(extendBlocker(hidden as ContractView, 2)).toBe('covered');
    });

    it('refuses a row that is not live', () => {
        for (const status of ['expired', 'settled', 'cured'] as const) {
            expect(extendBlocker(iou({ status }), 2), status).toBe('closed');
        }
    });

    it('refuses a row whose other party has left: what it is paid goes to the reserve, and it signs for nobody who loses', () => {
        expect(extendBlocker(iou(), 2, 'exited')).toBe('left');
        expect(canExtend(iou(), 2, TODAY, 'exited')).toBe(false);
        expect(extendProblem(iou(), 2, TODAY, 101, 'exited')).toBe('left');
        // A suspended party still loses on its own IOU, and an unread status is no departure.
        expect(extendBlocker(iou(), 2, 'suspended')).toBeNull();
        expect(extendBlocker(iou(), 2, 'active')).toBeNull();
        expect(extendBlocker(iou(), 2, undefined)).toBeNull();
        // The row's own refusals come first, as the ledger asks them.
        expect(extendBlocker(iou({ status: 'expired' }), 2, 'exited')).toBe('closed');
        expect(extendBlocker(iou({ owed: 'community', community_part: 30 }), 2, 'exited')).toBe('covered');
    });

    it('refuses a row whose parties the node did not name, and one that names the same member twice', () => {
        const hidden = { ...iou() } as Partial<ContractView>;
        delete hidden.debtor;
        expect(extendBlocker(hidden as ContractView, 5)).toBe('not-a-party');
        expect(extendBlocker(iou({ debtor: 2, creditor: 2 }), 2)).toBe('not-a-party');
    });
});

describe('which dates the ledger takes', () => {
    it('takes any day after the current one, up to the horizon from today', () => {
        expect(extendProblem(iou(), 2, TODAY, 101)).toBeNull();
        expect(extendProblem(iou(), 5, TODAY, TODAY + MAX_HORIZON_EPOCHS)).toBeNull();
    });

    it('refuses the same date and an earlier one', () => {
        expect(extendProblem(iou(), 2, TODAY, 100)).toBe('not-later');
        expect(extendProblem(iou(), 2, TODAY, 99)).toBe('not-later');
        expect(extendProblem(iou(), 2, TODAY, 0)).toBe('not-later');
    });

    it('refuses a date that is not a whole day', () => {
        expect(extendProblem(iou(), 2, TODAY, 100.5)).toBe('not-later');
        expect(extendProblem(iou(), 2, TODAY, Number.NaN)).toBe('not-later');
    });

    it('refuses a date past the horizon', () => {
        expect(extendProblem(iou(), 2, TODAY, TODAY + MAX_HORIZON_EPOCHS + 1)).toBe('too-long');
        expect(latestDueDate(TODAY)).toBe(TODAY + MAX_HORIZON_EPOCHS);
    });

    it('asks the row before the date, as the ledger does', () => {
        expect(extendProblem(iou({ owed: 'community', community_part: 30 }), 2, TODAY, 50)).toBe('covered');
        expect(extendProblem(iou({ status: 'expired' }), 2, TODAY, TODAY + MAX_HORIZON_EPOCHS + 1)).toBe('closed');
    });

    it('is the kernel’s horizon', () => {
        const HERE = dirname(fileURLToPath(import.meta.url));
        const src = readFileSync(join(HERE, '..', '..', '..', '..', '..', 'crates', 'kernel', 'src', 'constants.rs'), 'utf8');
        const m = src.match(/pub const MAX_HORIZON_EPOCHS: u64 = ([0-9_]+);/);
        expect(m, 'MAX_HORIZON_EPOCHS').not.toBeNull();
        expect(MAX_HORIZON_EPOCHS).toBe(Number(m![1].replace(/_/g, '')));
    });
});

describe('when the wallet offers it', () => {
    it('offers an extension where some later date is acceptable', () => {
        expect(canExtend(iou(), 2, TODAY)).toBe(true);
        expect(canExtend(iou(), 5, TODAY)).toBe(true);
    });

    it('offers none on a covered, closed or foreign row', () => {
        expect(canExtend(iou({ owed: 'purchase', community_part: 30, creditor_part: 0 }), 2, TODAY)).toBe(false);
        expect(canExtend(iou({ status: 'expired' }), 2, TODAY)).toBe(false);
        expect(canExtend(iou(), 9, TODAY)).toBe(false);
    });

    it('offers none on a row already due at the end of the horizon, where no later date is allowed', () => {
        const far = iou({ maturity_epoch: TODAY + MAX_HORIZON_EPOCHS });
        expect(canExtend(far, 2, TODAY)).toBe(false);
        expect(canExtend(iou({ maturity_epoch: TODAY + MAX_HORIZON_EPOCHS - 1 }), 2, TODAY)).toBe(true);
    });
});

describe('the other party and the row a request names', () => {
    it('names the party that is not the member', () => {
        expect(counterpartyOf(iou(), 2)).toBe(5);
        expect(counterpartyOf(iou(), 5)).toBe(2);
        expect(counterpartyOf(iou(), 9)).toBeNull();
        expect(counterpartyOf(iou(), null)).toBeNull();
    });

    it('finds the row an Extend names, and nothing for any other transaction or a row not held', () => {
        const rows = [iou({ id: 3 }), iou({ id: 7 })];
        expect(extendedContract({ Extend: { contract: 7, new_maturity_epoch: 120 } }, rows)?.id).toBe(7);
        expect(extendedContract({ Extend: { contract: 8, new_maturity_epoch: 120 } }, rows)).toBeNull();
        expect(extendedContract({ MarkExpired: { contract: 7 } }, rows)).toBeNull();
        expect(extendedContract({ Extend: { contract: 'x' } }, rows)).toBeNull();
        expect(extendedContract(null, rows)).toBeNull();
    });
});

describe('a row whose extension already waits', () => {
    it('is told apart by the contract the request names', () => {
        const waiting = [{ tx: { Extend: { contract: 7, new_maturity_epoch: 130 } } }];
        expect(extensionWaiting(iou(), waiting)).toBe(true);
        expect(extensionWaiting(iou({ id: 8 }), waiting)).toBe(false);
        expect(extensionWaiting(iou(), [{ tx: { MarkExpired: { contract: 7 } } }])).toBe(false);
        expect(extensionWaiting(iou(), [])).toBe(false);
    });
});

describe('the plan a member signs', () => {
    it('is the ledger’s Extend, signed by the debtor and the creditor', () => {
        const plan = tx.extend(iou(), 120);
        expect(plan.tx).toEqual({ Extend: { contract: 7, new_maturity_epoch: 120 } });
        // The ledger's order (`apply::signer`): the debtor, then the creditor.
        expect(plan.signers).toEqual([asMember(2), asMember(5)]);
        expect(plan.minSigs).toBeUndefined();
    });

    it('names the same two whichever of them starts it', () => {
        expect(tx.extend(iou(), 120).signers).toEqual(tx.extend(iou(), 130).signers);
    });

    it('cannot be built for a row whose parties the node did not name', () => {
        const hidden = { ...iou() } as Partial<ContractView>;
        delete hidden.creditor;
        expect(() => tx.extend(hidden as ContractView, 120)).toThrow();
    });
});
