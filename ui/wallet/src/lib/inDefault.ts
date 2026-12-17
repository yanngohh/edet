/**
 * **What this device knows of another member's default**, said on a request
 * that would leave that member owing: how much is unpaid and, where this
 * device can tell, since when.
 *
 * A member's open default is the sum of its rows that fell due unpaid (the
 * audit holds the row's figure to them, `invariants`), served on its row
 * (`MemberSummary.open_default`) exact to the member and a validator and
 * rounded UP to a power of two for anybody else while `SealAmounts` is on
 * (`display.ts::othersRounded`): shown "≈" then, as every figure about another
 * member is. Nothing on the row dates it. A row of it names its debtor only to
 * its parties and a validator (`disclose::contract_view`), so this device sees
 * the rows of another member's default it is a party to, and the earliest of
 * their due dates is the day the default has been unpaid since only where they
 * are the whole of it: their outstanding adds up, to the minor unit, to an open
 * default served exact. Anywhere else no day is said, never a guess.
 */

import type { ContractView } from './api';
import { formatAmount } from './display';
import { toMinor } from './repay';

export interface InDefault {
    /** The open default as served to this device, in major units. */
    amount: number;
    /** Whether `amount` is rounded up for this viewer. */
    rounded: boolean;
    /** The epoch the earliest row of it fell due, where this device sees
     *  every row of it; null where it does not. */
    since: number | null;
}

/**
 * `member`'s default as this device reads it, or null where its row serves no
 * open default above `dust`. `rows` are every contract row this device holds
 * (the `/contracts` list and its own book), `rounded` whether `row`'s amounts
 * are rounded for this viewer.
 */
export function inDefaultOf(
    member: number,
    row: { open_default?: number } | null | undefined,
    rounded: boolean,
    dust: number,
    rows: readonly ContractView[],
): InDefault | null {
    const amount = row?.open_default;
    if (typeof amount !== 'number' || !Number.isFinite(amount) || !(amount > dust)) return null;
    return { amount, rounded, since: rounded ? null : sinceOf(member, amount, rows) };
}

/** The earliest due date of `member`'s rows in default, where those this
 *  device holds add up to `amount` exactly; else null. */
function sinceOf(member: number, amount: number, rows: readonly ContractView[]): number | null {
    const seen = new Set<number>();
    let total = 0;
    let since: number | null = null;
    for (const c of rows) {
        if (c.debtor !== member || c.status !== 'expired' || seen.has(c.id) || !(c.outstanding > 0)) continue;
        seen.add(c.id);
        total += toMinor(c.outstanding);
        if (since === null || c.maturity_epoch < since) since = c.maturity_epoch;
    }
    return since !== null && total === toMinor(amount) ? since : null;
}

/** A stored `InDefault`, or null where it is absent or not the shape this
 *  device writes. */
export function storedInDefault(v: unknown): InDefault | null {
    if (!v || typeof v !== 'object') return null;
    const d = v as Partial<InDefault>;
    const amount = typeof d.amount === 'number' && Number.isFinite(d.amount) && d.amount > 0;
    const since = d.since === null || (Number.isInteger(d.since) && (d.since as number) >= 0);
    return amount && typeof d.rounded === 'boolean' && since ? (d as InDefault) : null;
}

type Translate = (key: string, opts?: { values?: Record<string, any>; default?: string }) => string;

/** The line, in the member's language: the day where it is known. */
export function inDefaultPhrase(
    name: string,
    d: InDefault,
    t: Translate,
    fmt: (n: number) => string,
    dateOf: (epoch: number) => string,
): string {
    const amount = formatAmount(fmt, d.amount, d.rounded);
    if (d.since === null) {
        return t('requests.inDefaultUndated', {
            values: { name, amount },
            default: `${name} is in default: ${amount} unpaid.`,
        });
    }
    const date = dateOf(d.since);
    return t('requests.inDefault', {
        values: { name, amount, date },
        default: `${name} is in default: ${amount} unpaid since ${date}.`,
    });
}
