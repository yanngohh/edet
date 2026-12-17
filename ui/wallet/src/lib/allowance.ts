/**
 * What the wallet should say about a member's standing and their write
 * allowance — decided once, and tested, because the component around it cannot
 * be.
 *
 * Two facts the wallet kept getting wrong, both by asking the wrong quantity:
 *
 *   * **The allowance cliff.** The free allowance goes only to accounts the
 *     community has put something behind (`conferrable > dust`), because a
 *     per-key allowance is the free-signature bound's own defect one layer
 *     down. So standing can fall through no act of the member's own — a
 *     seed member reduces a seed, a stake decays — and take every free action
 *     with it. Nothing warned them, and worse, the `free_remaining` figure the
 *     node served did not know about the test either, so the wallet showed
 *     "32 of 32" in the good tone while every write came back `ET-BND-001`.
 *
 *   * **"You're new here."** The bootstrap banner keyed on `capacity`, and a
 *     founding seed member's capacity is ZERO — a cut into a seed member draws
 *     on the OTHER seed members, and at genesis nobody has backed anybody. So
 *     the one member carrying the community was told nobody had backed them.
 *
 * Both are the same question, and the ledger now answers it directly:
 * `operation_bond.established`, never computed here as
 * `conferrable > dust`, which is what the gate compared when this file was
 * written — and the gate's reading is GROSS of live credit,
 * because the residual one made the qualification a statement about how busy a
 * member's backers were rather than about whether they had any (measured: a
 * full allowance to zero at 20% community utilisation, for a member who had
 * borrowed nothing). A client that re-derives the ledger's test is right until
 * the ledger's test moves, and this is the second time this file has been the
 * place that found out.
 */

import type { MemberDetail, OperationBondView, TxBondView } from './api';
import { ownSeatNow } from './seats';

/** What the wallet should tell the member about writing. */
export type AllowanceState =
    /** Not known yet: no detail, or a read without full access. Say nothing. */
    | 'unknown'
    /** Nothing to lose — neither the seed's reach nor negative debt held at
     *  the establishment floor (`bond::established`) — so the allowance does
     *  not apply at all. */
    | 'no-standing'
    /** Backed, but carrying an open default — which is what a default costs,
     *  and it does not come back with the next epoch. Distinct from `spent`
     *  because "you have used every free action this epoch" would be a promise
     *  about tomorrow that the ledger will not keep: the allowance returns when
     *  the default is cured, not when the epoch turns. */
    | 'defaulted'
    /** Standing, but every free action for this epoch is spent. */
    | 'spent'
    /** Standing, and free actions remain. */
    | 'ok';

export function allowanceState(me: MemberDetail | null, dust: number): AllowanceState {
    // `operation_bond` is absent for a read without full access, and absent is
    // "unknown" rather than zero: displaying zero would warn about a state the
    // member is not in.
    if (!me || !me.operation_bond || me.operation_bond.established === undefined) return 'unknown';
    if (!me.operation_bond.established) return 'no-standing';
    if ((me.open_default ?? 0) > dust) return 'defaulted';
    return me.operation_bond.free_remaining === 0 ? 'spent' : 'ok';
}

/**
 * Is this account one the community has put nothing behind, holding no
 * negative debt of its own at the floor either?
 *
 * The ledger's own test (`operation_bond.established`) admits the seed's
 * reach or the negative debt held, each at `ESTABLISHED_FRACTION` of
 * `v_base`: a seller whose sales were paid has something to lose and writes
 * on it, though nobody backs it. True for a newcomer and for a member whose
 * backing has lapsed and who holds nothing — the wallet
 * says the same thing to both, because it cannot tell them apart from public
 * state and the operational advice is identical. False for a founding
 * seed member, whose capacity is zero and whose declared seed is not; false
 * for a member whose backers are merely fully drawn, who has standing behind
 * them and no free credit; and false for a defaulter, who is told about the
 * default instead.
 */
export function hasNoStanding(me: MemberDetail | null, dust: number): boolean {
    return allowanceState(me, dust) === 'no-standing' && me?.status === 'active';
}

/** What the bond notice should say about one draft. */
export type BondNoticeState =
    /** No quote yet. Say nothing. */
    | 'unknown'
    /** The class is free for ever: repaying in kind, paying debts down from a
     *  balance, leaving. */
    | 'always-free'
    /** The allowance covers it. */
    | 'covered'
    /** The allowance is in hand but cannot apply: this trade opens somebody's
     *  account, and a seat is never allowance-covered. */
    | 'seats'
    /** This trade opens somebody's account, the member's own standing cannot
     *  sponsor it today, and a member who owes them can: the seat is held on
     *  that member's reach and nothing of this member's is set aside. */
    | 'drawn'
    /** It must set aside capacity, and there is not enough free. */
    | 'short'
    /** It will set aside capacity, and there is room. */
    | 'reserves'
    /** It sets aside at most this much, and nothing where it only pays the
     *  seller's debts down: which of the two the ledger decides when it
     *  commits, reading books this member may not read before the other party
     *  has signed (`TxBondView.at_most`). Neither "free" nor "short" is true
     *  yet. */
    | 'at-most';

/**
 * **Which of those a draft is** — the third time this file has been the place
 * that found out the wallet was reading one quantity and the gate another.
 *
 * `free_remaining > 0` was taken as "this is free", and for a trade that opens
 * somebody's account it is not: the ledger consults the allowance only where
 * nothing is seated, so a member with all 32 free actions was told a seating
 * trade was free and then refused, and told to wait for a release of something
 * that was never set aside. `allowance_applies` is the ledger's own answer,
 * served to a party to the draft (`submit.ts::quoteBond` names this member's
 * key so that it is one). Absent — an older node, or a quote this member was
 * not recognised on — it is read off the draft: one naming no key seats
 * nothing, which is the whole of the gate's rule (`bond::allowance_applies`),
 * and one naming a key is read as the seating trade every page here treats
 * it as, never as covered. `namesKey` says which.
 *
 * **A seat need not be this member's.** Where their own standing cannot
 * sponsor it today — no seat on their reach, or no room for the work bond —
 * the gate holds the seat on a member who owes them and charges nothing
 * (`Due::Drawn`), so "sets aside" would be false and "short" a shortfall that
 * blocks nothing.
 */
export function bondNotice(
    quote: TxBondView | null,
    pos: OperationBondView | undefined,
    namesKey = false,
): BondNoticeState {
    if (!quote) return 'unknown';
    if (quote.amount === 0) return 'always-free';
    const applies = quote.allowance_applies ?? !namesKey;
    const free = pos?.free_remaining;
    const hasFree = free !== undefined && free > 0;
    if (applies && hasFree) return 'covered';
    // **A ceiling is not a price.** The node quotes a sale's waiver only as
    // far as the members whose sealed figures it reads have signed this very
    // envelope (`views::quoted_multiple`): a buyer pre-flighting a purchase
    // that may only pay the seller's debts down is quoted the class's price,
    // marked `at_most`, until the seller signs. Read as a price it said
    // "short" of a write the ledger then made free, and read as free it was a
    // promise nobody could check.
    if (quote.at_most) return 'at-most';
    if (!applies && pos !== undefined && !ownSeatNow(pos, quote.amount) && (pos.seats_drawable ?? 0) > 0) {
        return 'drawn';
    }
    // The binding constraint first: a member who cannot afford it needs the
    // number, not the reason it was not free.
    if (pos !== undefined && quote.amount > pos.headroom) return 'short';
    if (hasFree) return 'seats';
    return 'reserves';
}

/** The one line a bond notice renders, or none. */
export type BondLine =
    /** It blocks: the member cannot afford it, and is told what frees room. */
    | 'short'
    /** The member cannot afford it and another member signs it too: the
     *  ledger sets it aside on the first signer that can
     *  (`bond::bonded_party`), so it is refused only if neither can. */
    | 'short-shared'
    /** It holds part of the member's capacity until a date. */
    | 'reserves'
    /** It holds that, and one of the newcomers their standing carries. */
    | 'seats'
    /** It holds at most one bond unit of the member's capacity until a date,
     *  and nothing where it only pays the seller's debts, which the ledger
     *  decides when it commits. */
    | 'at-most'
    | null;

/**
 * **What the notice says, which is nothing unless the draft blocks or holds
 * something.** The bond schedule decides nothing a member consents to: free
 * for ever, covered by the allowance, or seated on a buyer's reach are all the
 * same to the signer — nothing of theirs is held — and a line under every
 * form saying so is a line the member learns to skip, the one that matters
 * with it.
 *
 * And a device with no account says nothing at all: a key's first trade is
 * billed to the member who signs it, never to the key, so "sets aside … of
 * your capacity" would describe somebody else's standing to the newcomer.
 *
 * `cosigned` says another MEMBER signs the draft too. This member's room is
 * then not the whole answer: the other's is sealed to this device, so the
 * notice says what the act depends on, never that it is refused.
 */
export function bondNoticeLine(state: BondNoticeState, hasAccount: boolean, cosigned = false): BondLine {
    if (!hasAccount) return null;
    switch (state) {
        case 'short':
            return cosigned ? 'short-shared' : 'short';
        case 'reserves':
        case 'seats':
        case 'at-most':
            return state;
        default:
            return null;
    }
}
