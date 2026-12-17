/**
 * What a trade is worth telling a member before they sign it, from whichever
 * side they stand on: the buyer recording a purchase, or the seller reviewing
 * one — a pool request, or a keyed buyer's code.
 *
 * **A purchase pays the seller at once**, in the ledger's order
 * (`crates/state/src/sale/`): what the seller owes the buyer by IOU nets
 * first, then the buyer's balance pays, then cover, as far as the community
 * covers them — the buyer's debt to the COMMUNITY grows, due at the term the
 * buyer signed — and past that the seller holds an IOU on the buyer, due on
 * the same date. The seller was paid for everything but the IOU, so **the IOU
 * is the only part of a purchase the seller carries alone**, and it is the
 * part this module names for them.
 *
 * **The seller is paid the cover whole**, as any receipt: on the covered
 * part `c` the buyer owes the community exactly `c` and the seller is paid
 * `c`, its own debts first. The ledger charges nothing for cover, so the
 * buyer owes the price as it is split, and the line names no cost.
 *
 * Two readings, and both are about WHICH party is read. **Cover is decided by
 * the BUYER's capacity**, and only for a term inside the cover horizon: past
 * it, or with no term, the community covers nothing and whatever the balance
 * does not pay is an IOU. **The balance is the BUYER's too**, served exactly to
 * the buyer and not on the rows a seller reads, so a seller is told the most it
 * could carry rather than a figure it cannot know.
 */

import type { ArbTermsView, BookedView, ContractView, MemberStatus, ParamsView, Party, StoodView } from './api';
import { netsEntirely, toMinor, MINOR } from './repay';

/** Which side of the purchase the member is on. */
export type Direction =
    /** The member buys: they pay, and owe what their balance does not cover. */
    | 'buy'
    /** The member sells: they are paid, and hold whatever IOU is left. */
    | 'sell';

/**
 * **How one purchase is paid**, part by part, in major units.
 *
 * Exact where the reader's figures are: the buyer reading their own balance
 * and capacity. A seller reads the buyer's row, whose balance and capacity
 * are rounded UP where amounts are sealed, so for a seller `covered` is the
 * most the community could cover and `iou` the most the seller could be left
 * holding — the buyer's balance and capacity each at the least the rounded
 * figure allows, half the served bucket. A balance nobody served
 * (`fromBalance: null`) pays nothing in that reading. The ledger also releases the seller's own draw on the
 * community before it covers the buyer, which can only cover more, so every
 * `iou` here is at most what the ledger books.
 */
export interface PaymentLine {
    amount: number;
    /** What nets against the seller's IOUs to the buyer, earliest due first:
     *  exact for both sides, since both hold those rows. */
    nets: number;
    /** What the netting leaves, paid in the order below. */
    rest: number;
    /** What the buyer's balance pays; null where the reader cannot see it. */
    fromBalance: number | null;
    /** What the community covers of what the balance leaves — the buyer's
     *  new debt to the community, exactly this and nothing beside it, and
     *  what the seller is paid for it, whole. Null while the capacity is
     *  unknown. */
    covered: number | null;
    /** What is left as an IOU the seller holds on the buyer, alone. Null
     *  while the capacity is unknown. */
    iou: number | null;
    /** Whether the term lets the community cover anything. A term past the
     *  cover horizon covers nothing, so what the balance leaves is an IOU; a
     *  purchase sent with NO term books nothing at all — the ledger refuses
     *  one the netting and the balance do not pay in full — so it leaves the
     *  seller no IOU either. */
    term: 'covered' | 'none' | 'beyond-horizon';
    /** True when `covered` and `iou` are bounds (a seller's reading) rather
     *  than the figures themselves (the buyer's own). */
    bounds: boolean;
    /** True when the cover is the SELLER's standing: a first purchase on a
     *  member's invitation (`sale::guarantee`), where `covered` is bounded by
     *  what the seller may confer and the words say whose standing it is;
     *  and on a first purchase another member stands behind (`stoodBy`). */
    guaranteed: boolean;
    /** **The member whose standing covers a first purchase it stands
     *  behind**: the buyer was seated by selling to it (`StoodView`), and
     *  `stoodUpTo` is the most it covers. Null on every other purchase. */
    stoodBy: number | null;
    stoodUpTo: number | null;
    /** True when `covered` and `iou` are what a dry run of this very
     *  envelope said the ledger books (`CheckResult.booked`): exact for any
     *  reader, as of that reading. */
    booked: boolean;
}

export function paymentLine(p: {
    amount: number;
    /** Σ `creditor_part` of the seller's rows owed to the buyer
     *  (`repay.ts::owedTo` + `totalOwed`). */
    owedByIou: number;
    /** The buyer's balance, or null where the reader cannot see it. */
    balance: number | null;
    /** The buyer's capacity, or undefined while it is unknown. */
    capacity: number | undefined;
    /** Whether the amounts above are rounded up for this reader. */
    rounded: boolean;
    maturityEpochs: number;
    coverHorizon: number | undefined | null;
    /** The ledger's dust: a remainder at or below it books nothing — no
     *  cover, no IOU — and is the seller's to forgo. */
    dust?: number;
    /** A first purchase on a member's invitation: the buyer holds no row, and
     *  the ledger covers it on the SELLER's standing, bounded by what the
     *  seller may confer (`sale::guarantee`). `capacity` is then that bound
     *  where the reader holds it — the seller's own `conferrable` — and
     *  undefined where it does not: the buyer cannot read it, and the line
     *  says so in words. Read on the buyer's own capacity, which is zero,
     *  the line promised an IOU the ledger never books. */
    guarantor?: boolean;
    /** What a dry run of this very envelope said the ledger books, where the
     *  node served it to this reader (`CheckResult.booked`): the cover and
     *  the IOU, exact, in place of every bound above. */
    booked?: BookedView | null;
    /** **A first purchase another member stands behind** (`StoodView`): the
     *  buyer was seated by selling to `by`, which stands behind its first
     *  purchase up to `upTo` while the buyer has no cover of its own, and
     *  the ledger covers it on `by`'s standing (`sale::stood_behind`).
     *  `conferrable` is what `by` may confer where the reader is `by`, and
     *  undefined otherwise: nobody else can read it, and the line says whose
     *  standing it is instead. Read on the buyer's own capacity, which is
     *  zero, the line promised an IOU the ledger never books. */
    stood?: { by: number; upTo: number; conferrable?: number } | null;
}): PaymentLine {
    const stood =
        p.stood && p.guarantor !== true && !(typeof p.capacity === 'number' && p.capacity > 0) ? p.stood : null;
    const guaranteed = p.guarantor === true || stood !== null;
    const total = toMinor(p.amount);
    const nets = Math.min(total, toMinor(p.owedByIou));
    const rest = total - nets;
    const term: PaymentLine['term'] =
        !(p.maturityEpochs > 0) ? 'none' : beyondCoverHorizon(p.maturityEpochs, p.coverHorizon) ? 'beyond-horizon' : 'covered';
    // What the balance pays for certain: all of it where it is the reader's
    // own figure, half the served bucket where it is rounded up, nothing where
    // it is not served.
    const balanceKnown = p.balance === null ? 0 : p.rounded ? toMinor(p.balance) / 2 : toMinor(p.balance);
    const fromBalance = p.balance === null ? null : Math.min(rest, toMinor(p.balance));
    const left = rest - Math.min(rest, Math.floor(balanceKnown));
    const bounds = p.balance === null || p.rounded;
    const base = {
        amount: p.amount,
        nets: nets / MINOR,
        rest: rest / MINOR,
        fromBalance: fromBalance === null ? null : fromBalance / MINOR,
        term,
        bounds,
        guaranteed,
        stoodBy: stood?.by ?? null,
        stoodUpTo: stood ? stood.upTo : null,
        booked: false,
    };
    // **The dry run's own figures, where this reader was served them**: what
    // the ledger books for this envelope, release-first search included, so
    // nothing below is a bound. The balance's part follows exactly:
    // `netted + paid + covered + uncovered == amount`.
    const b = p.booked;
    if (term !== 'none' && b && [b.covered, b.uncovered].every((x) => typeof x === 'number' && Number.isFinite(x) && x >= 0)) {
        const covered = Math.min(rest, toMinor(b.covered));
        const iou = Math.min(rest - covered, toMinor(b.uncovered));
        return {
            ...base,
            fromBalance: (rest - covered - iou) / MINOR,
            covered: covered / MINOR,
            iou: iou / MINOR,
            bounds: false,
            booked: true,
        };
    }
    if (term === 'none' || left <= toMinor(p.dust ?? 0)) {
        return { ...base, covered: 0, iou: 0 };
    }
    // **Stood behind**: covered on the standing of the member that bought
    // from the buyer, up to what it paid for the seating, as far as that
    // member may confer; past the cover horizon nothing, as any purchase.
    if (stood !== null) {
        if (term !== 'covered') return { ...base, covered: 0, iou: left / MINOR };
        if (stood.conferrable === undefined || !Number.isFinite(stood.conferrable)) {
            return { ...base, covered: null, iou: null };
        }
        const reach = Math.min(toMinor(Math.max(0, stood.upTo)), toMinor(Math.max(0, stood.conferrable)));
        const covered = Math.min(reach, left);
        return { ...base, covered: covered / MINOR, iou: (left - covered) / MINOR };
    }
    if (p.capacity === undefined || !Number.isFinite(p.capacity)) {
        return {
            ...base,
            covered: term === 'covered' ? null : 0,
            iou: term === 'covered' ? null : left / MINOR,
        };
    }
    // The cover is what is left as far as the room reaches, on the figure as
    // served (`covered`, the most it could be) and on the least the served
    // figure allows (`iou`, the most the seller could be left holding).
    const capacity = term === 'covered' ? toMinor(Math.max(0, p.capacity)) : 0;
    const capacityKnown = p.rounded ? Math.floor(capacity / 2) : capacity;
    const covered = Math.min(capacity, left);
    const coveredKnown = Math.min(capacityKnown, left);
    return {
        ...base,
        covered: covered / MINOR,
        iou: Math.max(0, left - coveredKnown) / MINOR,
    };
}

/**
 * **How far a guarantee reaches, read by the member that gives it**: the
 * ledger stakes the purchase as far as φ of that member's conferrable
 * (`Params::stake_cap`, `StakeFraction` clamped to its range), never the
 * conferrable whole. Read whole, an inviter at φ ½ was promised twice the
 * cover the ledger books. Undefined while either figure is unknown, so the
 * line says the reach is not known rather than promising more.
 */
export function guaranteeReach(
    conferrable: number | undefined,
    params: ParamsView | null | undefined,
): number | undefined {
    if (conferrable === undefined || !Number.isFinite(conferrable)) return undefined;
    const g = params?.governed.find((x) => x.key === 'StakeFraction');
    if (!g || !Number.isFinite(g.value)) return undefined;
    const phi = Math.min(Math.max(g.value, g.min), g.max);
    if (phi >= 1) return conferrable;
    return Math.floor(toMinor(Math.max(0, conferrable)) * phi) / MINOR;
}

/**
 * **Who stands behind a buyer's first purchase, as this reader can tell**
 * (`StoodView`): the window the buyer's seating opened, while it stands and
 * its member is active (a member that left or was suspended stands behind
 * nobody, `sale::stood_behind`), with what that member may confer where the
 * reader is that member, the one reader who holds the figure. Null where no
 * window stands, so the line reads an ordinary purchase. A member this reader
 * has no row for is read as active: the line then names its standing without
 * a figure, which promises no IOU and no cover.
 */
export function stoodBehind(
    stood: StoodView | null | undefined,
    epoch: number | undefined,
    statusOf: (id: number) => MemberStatus | undefined,
    reader: { id: number; conferrable?: number } | null,
): { by: number; upTo: number; conferrable?: number } | null {
    if (!stood) return null;
    if (typeof epoch === 'number' && epoch > stood.until) return null;
    const status = statusOf(stood.by);
    if (status !== undefined && status !== 'active') return null;
    const conferrable = reader !== null && reader.id === stood.by ? reader.conferrable : undefined;
    return { by: stood.by, upTo: stood.up_to, conferrable };
}

/**
 * **Does this purchase book anything?** A covered part or an IOU above dust:
 * the one case its term dates anything, and so the case a term must be sent
 * (`buyform.ts::saleTerm`). Read on the buyer's own figures; unknown is
 * "it may", since a term sent with a sale that books nothing reaches nobody.
 */
export function booksDebt(line: PaymentLine | null, dust = 0): boolean {
    if (line === null || line.covered === null || line.iou === null) return true;
    return toMinor(line.covered) + toMinor(line.iou) > toMinor(dust);
}

/**
 * Has the community put nothing behind this counterparty?
 *
 * Relevant in both directions and for one reason only: an arbitration panel is
 * the only thing that binds somebody with no standing to an outcome. It is NOT
 * the cover question — that one is the buyer's capacity above — and it is
 * not a mark against anybody. A zero is the absence of information, and every
 * account starts at one.
 *
 * Read on BACKING (`MemberSummary.backing`), not capacity: a member whose
 * covered purchases have drawn their capacity to zero is backed, and telling a
 * seller "nobody has backed them yet" about them would be false. **A seed
 * member's backing excludes their own declaration** (the cut never reads a
 * target's own seed), so a founder read on it alone was "nobody has backed
 * them yet, so nothing binds them": what binds a seed member is the seed
 * they declared, the one thing on the ledger they lose first. **Nor a member
 * with an open default** above dust: its zero is a record, not an absence,
 * as the inbox reads it (`riskLabel`), and "no standing yet, not a mark
 * against them" would be false of it.
 */
export function counterpartyIsUnbacked(
    backing: number | undefined,
    dust: number,
    seed?: number,
    openDefault?: number,
): boolean {
    if (seed !== undefined && seed > dust) return false;
    if (openDefault !== undefined && openDefault > dust) return false;
    return backing !== undefined && backing <= dust;
}

/**
 * The two roles a recorded purchase names, from one direction.
 *
 * Extracted and tested because a swapped party is the defect this client keeps
 * producing — the cover warning read the seller's capacity, the assent
 * control read the wrong member, and both looked right. There is exactly one
 * fact here: **the buyer pays the seller**, and whatever is not paid at once
 * the buyer owes.
 */
export function tradeParties(direction: Direction, me: Party, other: Party) {
    const buyer = direction === 'buy' ? me : other;
    const seller = direction === 'buy' ? other : me;
    return { buyer, seller };
}

/**
 * **What a purchase request binds its signers to**, read off the raw
 * transaction — the terms a summary line cannot carry: when anything it books
 * falls due, and the panel it pins, if any. `null` for anything that is not a
 * purchase, and for one that only nets what its seller owes its buyer — a
 * repayment in kind, which pays nobody and books nothing. Nothing on the wire
 * marks one: it is read off the rows the caller holds between the pair
 * (`book`), the way the ledger reads it (`lib/repay.ts`).
 */
export interface TradeTerms {
    buyer: Party;
    seller: Party;
    amount: number;
    /** Epochs from signing to the date anything booked falls due; zero for a
     *  purchase sent to book nothing. */
    maturityEpochs: number;
    arb: ArbTermsView | null;
}

const asParty = (p: unknown): Party | null => {
    if (typeof p === 'number') return { Member: p };
    if (p && typeof p === 'object' && ('Member' in p || 'Key' in p)) return p as Party;
    return null;
};

export function tradeTermsOf(tx: Record<string, any>, book: ContractView[] = [], dust = 0): TradeTerms | null {
    const b = tx?.Sale;
    if (!b || typeof b !== 'object') return null;
    // A sale that only nets books nothing. Read as a purchase, its buyer — the
    // creditor being paid back in kind — would be shown a payment they make.
    if (netsEntirely(tx, book, dust)) return null;
    const buyer = asParty(b.buyer);
    const seller = asParty(b.seller);
    const amount = b.amount;
    const maturityEpochs = b.maturity_epochs;
    if (!buyer || !seller) return null;
    if (typeof amount !== 'number' || !Number.isFinite(amount)) return null;
    if (typeof maturityEpochs !== 'number' || !Number.isInteger(maturityEpochs) || maturityEpochs < 0) return null;
    const arb = b.arb ? (b.arb as ArbTermsView) : null;
    return { buyer, seller, amount, maturityEpochs, arb };
}

/**
 * Is this term past the cover horizon? Then the community covers none of the
 * purchase, however much capacity the buyer has — the buyer's standing is not
 * the question, the date is. `false` while the horizon is not known: say
 * nothing rather than guess.
 */
export function beyondCoverHorizon(maturityEpochs: number, coverHorizon: number | undefined | null): boolean {
    return typeof coverHorizon === 'number' && Number.isFinite(coverHorizon) && maturityEpochs > coverHorizon;
}

/** Which side of a purchase `me` is on, or null when they are neither party. */
export function directionOf(terms: TradeTerms, me: Party | null): Direction | null {
    if (!me) return null;
    const same = (a: Party, b: Party) => JSON.stringify(a) === JSON.stringify(b);
    if (same(terms.buyer, me)) return 'buy';
    if (same(terms.seller, me)) return 'sell';
    return null;
}
