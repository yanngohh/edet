/**
 * **What the wallet's home shows, decided once and tested here**, because the
 * page around it cannot be.
 *
 * The home answers three questions a member asks every day — where they
 * stand, how much the community stands behind them for, and how many
 * newcomers their standing carries — and nothing else as a figure. Where they
 * stand is ONE signed figure, the debt (`display.ts::debtFigure`): above zero
 * what they owe, below zero a negative debt the community owes them, since a
 * member never holds a balance beside a debt — whatever they are paid pays
 * down what they owe first. What a member does not decide stays silent until
 * it blocks: an open default and a spent or forfeitable allowance are alerts
 * on the page, never a card that reads "0.00" in the good tone every other
 * day; who backs them is a clause in the capacity card's help; what a seed
 * member may confer sits on the seed card, beside the seed it is bounded by.
 */

import type { ContractView, MemberDetail, ProposalView } from './api';
import { toMinor } from './repay';

/** A stat card on the home screen. */
export type HomeCard = 'debt' | 'capacity' | 'newcomers';

/**
 * The cards, in order. The debt first: what a member owes, or below zero what
 * they spend, a negative debt that keeps its value (`lib/lapse.ts`).
 * No card for the balance: it is the debt below zero. Newcomers only where
 * the node served the member's bond position: without it the count is not
 * known, and a zero would say the member's standing carries nobody.
 */
export function homeCards(me: Pick<MemberDetail, 'operation_bond'> | null | undefined): HomeCard[] {
    const cards: HomeCard[] = ['debt', 'capacity'];
    if (me?.operation_bond) cards.push('newcomers');
    return cards;
}

/**
 * **Where the member stands, as the sentence the home and the buy form lead
 * with**: the signed debt (`display.ts::debtFigure`) and the debt that falls
 * due first (`due.ts::nextDue`), the same two figures the Debt card shows,
 * said once in words. Below zero the community owes the member; above zero
 * they owe, and the first date is named — for the whole of it, or for the
 * part of it the rows falling due that day hold (`dueTotal`).
 *
 * `left` is the epochs until that row's maturity, null where the clock is
 * not known yet, so the caller names its date instead.
 */
export type Standing =
    | { kind: 'clear' }
    | { kind: 'owed'; amount: number }
    | { kind: 'owes'; amount: number }
    | { kind: 'due'; amount: number; due: number; whole: boolean; maturity: number; left: number | null }
    | { kind: 'past'; amount: number; due: number; whole: boolean };

export function standing(
    debt: number,
    first: {
        contract: Pick<ContractView, 'outstanding' | 'maturity_epoch'>;
        past: boolean;
        pastTotal?: number;
        dueTotal?: number;
    } | null,
    epoch: number | null | undefined,
): Standing {
    if (debt < 0) return { kind: 'owed', amount: -debt };
    if (!(debt > 0)) return { kind: 'clear' };
    if (first === null) return { kind: 'owes', amount: debt };
    if (first.past) {
        // Past due is every row past its date, not the first one's part.
        const past = first.pastTotal ?? first.contract.outstanding;
        return { kind: 'past', amount: debt, due: past, whole: toMinor(past) >= toMinor(debt) };
    }
    // Due that day is every row falling due on it, not the first one's part.
    const due = first.dueTotal ?? first.contract.outstanding;
    const whole = toMinor(due) >= toMinor(debt);
    const left = typeof epoch === 'number' && Number.isFinite(epoch) ? Math.max(0, first.contract.maturity_epoch - epoch) : null;
    return { kind: 'due', amount: debt, due, whole, maturity: first.contract.maturity_epoch, left };
}

/** Is this member a seed member — a declared seed above dust? */
export function isSeedMember(me: Pick<MemberDetail, 'seed'> | null | undefined, dust: number): boolean {
    return !!me?.seed && me.seed.declared > dust;
}

/** Would an open proposal give `member` voting power? */
export function proposedAsValidator(proposals: ProposalView[] | null | undefined, member: number | null | undefined): boolean {
    if (member === null || member === undefined) return false;
    return (proposals ?? []).some(
        (p) => !p.enacted && p.kind.type === 'validator_power' && p.kind.member === member && (p.kind.power ?? 0) > 0,
    );
}

/** Where the consensus-key card renders, if anywhere. */
export type ValidatorKeyPlace =
    /** On the home: the member validates, would validate, or holds a key. */
    | 'wallet'
    /** In Settings, as the one line that registers a key: a member whose
     *  standing can pay for the write may be asked to run a validator, and
     *  the key has to be registered before a proposal can name them. */
    | 'settings'
    /** Nowhere: nobody backs them, so the write would be refused. */
    | null;

export function validatorKeyPlace(o: {
    isValidator: boolean;
    proposed: boolean;
    registeredKey: string | null | undefined;
    /** False for a member nobody is backing (`hasNoStanding`). */
    hasStanding: boolean;
}): ValidatorKeyPlace {
    if (o.isValidator || o.proposed || !!o.registeredKey) return 'wallet';
    return o.hasStanding ? 'settings' : null;
}
