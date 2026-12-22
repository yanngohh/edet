/**
 * Who may do what on the governance page, decided once and in one place.
 *
 * **Members propose; the ceremony enacts** (the paper's §Governance). Assent weight
 * is a share of the community's EXTERNAL seed — genesis, plus every commitment
 * a later ceremony endorsed — so a member holding none of it carries none of
 * the vote, and the ledger REFUSES such an assent (`ET-GOV-007`) rather than
 * recording it at zero.
 *
 * A page that offered the button to every member and let that refusal
 * explain itself. That is the wrong way round: a control that is always refused
 * is a promise the chain does not keep, and it is the same shape as a view
 * describing a mechanism the chain does not run. What replaces it is not a
 * hidden button but a sentence saying who the electorate is and why.
 *
 * Pure, because the component around it cannot be tested and this can.
 */

import type { GovernedParamView, MemberDetail, ProposalView } from './api';
import { toMinor } from './repay';

/** Why the Assent control is or is not offered on one proposal. */
export type AssentVerdict =
    /** Decided, or nobody is signed in: there is nothing to offer. */
    | 'none'
    /** Already assented — say so rather than offering it twice. */
    | 'assented'
    /** Not known yet: the member detail has not arrived. */
    | 'unknown'
    /** Outside the electorate: their backing came from inside the community. */
    | 'no-mandate'
    /** A seed member whose levy debt has taken its whole vote: the seed it
     *  votes with (`seed.live`) is nothing, and the ledger refuses the assent
     *  (`ET-GOV-007`) until it pays back what the levy lent it. A vote lapsed
     *  for silence is not hollow: the assent is the signature that restores
     *  it. */
    | 'hollow'
    /** Their own seed amendment — a vote cast with the backing it grants. */
    | 'own-amendment'
    /** Offer it. */
    | 'offer';

/**
 * @param me the signed-in member's id, or null
 * @param detail the signed-in member's own detail view, or null while it loads
 * @param p the proposal
 * @param dust the ledger's dust threshold, so "declared nothing" and "declared
 *        a rounding error" are the same answer
 * @param epochNow the ledger's epoch (`/network`), to tell a vote lapsed for
 *        silence, which its assent restores, from one levy debt hollowed
 */
export function assentVerdict(
    me: number | null,
    detail: MemberDetail | null,
    p: ProposalView,
    dust: number,
    epochNow?: number | null,
): AssentVerdict {
    if (me === null || p.enacted) return 'none';
    if (p.assents.includes(me)) return 'assented';
    // `undefined` reads as "not known yet", never as "no". The detail view is
    // polled, and a refusal that flickered on every slow poll would be worse
    // than either answer — the same rule the acceptance engine applies to a
    // missing risk field.
    if (!detail) return 'unknown';
    if ((detail.seed?.declared ?? 0) <= dust) return 'no-mandate';
    if (typeof detail.seed?.live === 'number' && detail.seed.live <= dust && voteLapse(detail, epochNow, 0)?.state !== 'lapsed') {
        return 'hollow';
    }
    // `ET-SED-002`: the author of a seed amendment IS its beneficiary, because
    // the kind names nobody. Their assent would be a vote on their own seed,
    // cast with the weight that seed is about to enlarge.
    if (p.kind.type === 'seed_amendment' && p.author === me) return 'own-amendment';
    return 'offer';
}

/**
 * **The seed a seed member votes with, where it is less than its
 * declaration** (`seed.live`, `State::live_seed_minor`): the declaration less
 * what the levy lent of its own legs and it has left unpaid three terms past
 * their dates. Null where the two are one, or where the node does not serve
 * the live figure. Its own detail serves both exactly.
 */
export function liveSeedShortfall(
    detail: Pick<MemberDetail, 'seed'> | null | undefined,
    dust: number,
    epochNow?: number | null,
): { live: number; declared: number } | null {
    const seed = detail?.seed;
    if (!seed || !(seed.declared > dust) || typeof seed.live !== 'number' || !Number.isFinite(seed.live)) return null;
    // A lapsed vote reads nothing live for silence, not for what is owed back:
    // the lapse says so on its own (`voteLapse`).
    if (voteLapse(detail, epochNow, 0)?.state === 'lapsed') return null;
    return toMinor(seed.live) < toMinor(seed.declared) ? { live: Math.max(0, seed.live), declared: seed.declared } : null;
}

/**
 * **Whether the roll the vote is counted in is empty**: the live seed
 * (`/proposals`' `external_seed`, `State::live_external_minor`) is nothing
 * while the declared one (`/network`'s `external_seed`) is not, so every seed
 * member's vote has lapsed and nothing can be enacted until one of them signs
 * something. Read as a share of a live roll of 0.00 it was "A change enacts
 * when seed members holding its share of the 0.00 external seed concur".
 * False while either figure is not served: said only on what the node said.
 */
export function electorateLapsed(
    liveSeed: number | null | undefined,
    declaredSeed: number | null | undefined,
    dust: number,
): boolean {
    if (typeof liveSeed !== 'number' || !Number.isFinite(liveSeed)) return false;
    if (typeof declaredSeed !== 'number' || !Number.isFinite(declaredSeed)) return false;
    return liveSeed <= dust && declaredSeed > dust;
}

/**
 * **Where a seed member's vote stands against silence** (`seed.vote_lapses_at`,
 * `State::vote_lapses_at`): `lapsed` once the ledger's epoch is past the last
 * epoch it votes in, `lapsing` within `term` epochs of it, null otherwise, for
 * a member outside the roll, or where the node does not serve the epoch (the
 * member's own detail does). `epoch` is the first epoch it votes with
 * nothing, the day the page names.
 */
export function voteLapse(
    detail: Pick<MemberDetail, 'seed'> | null | undefined,
    epochNow: number | null | undefined,
    term: number | null | undefined,
): { state: 'lapsing' | 'lapsed'; epoch: number } | null {
    const at = detail?.seed?.vote_lapses_at;
    if (!((detail?.seed?.declared ?? 0) > 0)) return null;
    if (typeof at !== 'number' || !Number.isFinite(at) || typeof epochNow !== 'number' || !Number.isFinite(epochNow)) return null;
    if (epochNow > at) return { state: 'lapsed', epoch: at + 1 };
    const within = typeof term === 'number' && Number.isFinite(term) && term > 0 ? term : 0;
    return epochNow >= at - within ? { state: 'lapsing', epoch: at + 1 } : null;
}

/**
 * **Whether the live roll carries a proposal** (`apply::standing`): the
 * assent measure is STRICTLY above its bar, the proposal's own share of the
 * live external seed. A tie fails: two equal founders no longer enact alone.
 * Compared in minor units, as the ledger weighs it.
 */
export function carries(
    p: Pick<ProposalView, 'assented_seed' | 'threshold'>,
    roll: { seed: number; fallback: number },
): boolean {
    return toMinor(p.assented_seed) > toMinor(adoptionShare(p as ProposalView, roll.fallback) * roll.seed);
}

/**
 * **The epoch a waiting proposal takes effect** (`ProposalView.takes_effect_at`):
 * the live roll carries it only because some seed members' votes have lapsed
 * for silence, so it takes effect three of the chain's terms after it first
 * did, if it still carries then. Null for a proposal that waits for nothing,
 * an enacted one, or a node that does not serve the field.
 *
 * **And null once the live roll no longer carries it** (`roll`: the external
 * seed `/proposals` serves, which is the live one, and the share the card's
 * own figure reads; `carries`, so a tie is not carried): the boundary clears
 * such a wait (`apply::wait_on_silence`), and until it does, a lapsed member
 * who has counted its vote again would read "it passes" beside a figure at or
 * short of the bar.
 */
export function waitsUntil(
    p: Pick<ProposalView, 'enacted' | 'takes_effect_at' | 'assented_seed' | 'threshold'>,
    roll?: { seed: number; fallback: number },
): number | null {
    const at = p.takes_effect_at;
    if (p.enacted || typeof at !== 'number' || !Number.isFinite(at)) return null;
    if (roll && !carries(p, roll)) return null;
    return at;
}

/** A proposal that waits on others' silence, and the epoch it takes effect. */
export interface SilentWait {
    id: number;
    at: number;
}

/**
 * **The proposals that wait on silence, as a SEED MEMBER is told them**: each
 * one the live roll still carries (`waitsUntil`) and the day it takes effect.
 * A seed member is one whose own detail declares a seed; a signature of any
 * seed member before that day counts its vote again, and the act may then no
 * longer be carried. Empty for a member outside the roll, and while the
 * member's own detail has not arrived.
 */
export function silentWaits(
    detail: Pick<MemberDetail, 'seed'> | null | undefined,
    proposals: Array<Pick<ProposalView, 'id' | 'enacted' | 'takes_effect_at' | 'assented_seed' | 'threshold'>>,
    roll?: { seed: number; fallback: number },
): SilentWait[] {
    if (!((detail?.seed?.declared ?? 0) > 0)) return [];
    const out: SilentWait[] = [];
    for (const p of proposals) {
        const at = waitsUntil(p, roll);
        if (at !== null) out.push({ id: p.id, at });
    }
    return out;
}

/**
 * **Whether an enacted proposal took effect after a wait on lapsed votes**
 * (`waits_from` kept on an enacted proposal): the record of an act no
 * transaction carried when the boundary enacted it, which its card says once.
 */
export function tookEffectAfterWait(p: Pick<ProposalView, 'enacted' | 'waits_from'>): boolean {
    return p.enacted && typeof p.waits_from === 'number' && Number.isFinite(p.waits_from);
}

/**
 * **The first day a waiting proposal takes effect**, among those served:
 * what a seed member whose vote has lapsed is told, since signing anything
 * before then counts its vote again. Null while nothing waits.
 */
export function firstWaitEnds(
    proposals: Array<Pick<ProposalView, 'enacted' | 'takes_effect_at' | 'assented_seed' | 'threshold'>>,
    roll?: { seed: number; fallback: number },
): number | null {
    let first: number | null = null;
    for (const p of proposals) {
        const at = waitsUntil(p, roll);
        if (at !== null && (first === null || at < first)) first = at;
    }
    return first;
}

/**
 * **The declaration a lapsed seed member restates to count its vote again**:
 * a signature that changes nothing else (`DeclareSeed` at the amount it
 * stands at), offered only while its vote has lapsed (`voteLapse`), since the
 * page offers no other signature that leaves everything as it is. Null
 * otherwise.
 */
export function restatesTo(
    detail: Pick<MemberDetail, 'seed'> | null | undefined,
    epochNow: number | null | undefined,
): number | null {
    const declared = detail?.seed?.declared;
    if (typeof declared !== 'number' || !(declared > 0)) return null;
    return voteLapse(detail, epochNow, 0)?.state === 'lapsed' ? declared : null;
}

/** Whether a proposal of this kind is the member's to put on the record. */
export type ProposeVerdict =
    /** Offer it: the ledger's own floor says yes, or the kind is exempt. */
    | 'offer'
    /** Not known yet (the detail has not arrived, or the node does not serve
     *  `may_propose`): offered, and the ledger decides. */
    | 'unknown'
    /** The floor says no (`ET-GOV-001`): nothing to lose yet. */
    | 'nothing-to-lose';

/**
 * **May this member propose a change of `kind`?** On the ledger's own answer
 * (`operation_bond.may_propose`, `bond::has_something_to_lose`), never on
 * `established`, which also asks the status: a suspended seed member may put
 * its own reinstatement on the record. A seed amendment is exempt from the
 * floor (`apply::propose`): it is how backing from outside asks to be seated.
 */
export function proposeVerdict(detail: Pick<MemberDetail, 'operation_bond'> | null | undefined, kind: string): ProposeVerdict {
    if (kind === 'seed_amendment') return 'offer';
    const may = detail?.operation_bond?.may_propose;
    if (typeof may !== 'boolean') return 'unknown';
    return may ? 'offer' : 'nothing-to-lose';
}

/**
 * The share of the external seed `p` needs to enact, as a fraction — the
 * proposal's OWN threshold as the node computed it off state
 * (`apply::adoption_threshold`): a half for most kinds, two thirds for
 * whatever changes who orders the ledger, and the assent must EXCEED it
 * (`carries`). `fallback` (the view's `theta_adopt`) only covers a node that
 * does not serve it yet.
 *
 * One ½·seed line for every proposal read a validator change as enacted at a
 * weight the ledger refuses.
 */
export function adoptionShare(p: ProposalView, fallback: number): number {
    const t = (p as { threshold?: unknown }).threshold;
    return typeof t === 'number' && Number.isFinite(t) && t > 0 && t <= 1 ? t : fallback;
}

/**
 * **Would this proposal give voting power to a member who is not a validator
 * now?** Then it seats a validator, and whether that validator's node is
 * running is the one thing the ledger cannot see: the node votes from the
 * height the proposal passes, with the consensus key the member registered,
 * and power granted to a node that is not up is a vote nobody casts — it
 * lowers the set's liveness margin, five validators with one not running
 * halting on any single outage among the other four. The page says so before
 * anybody proposes or assents.
 *
 * `validators` is the set the node reports (`NetworkView.validators`).
 */
export function addsValidator(
    kind: { type?: string; member?: unknown; power?: unknown } | null | undefined,
    validators: number[],
): boolean {
    if (!kind || kind.type !== 'validator_power') return false;
    const power = typeof kind.power === 'number' ? kind.power : Number(kind.power);
    if (!(power > 0)) return false;
    return typeof kind.member === 'number' && !validators.includes(kind.member);
}

/**
 * **How far one enactment may move each dial** (`apply::dial_step_holds`,
 * `decay_step_holds`), from the value in force: a step too
 * far is refused at the proposal and at the enacting assent, so it never
 * stands through the cooldown that keeps the vote moving it back closed.
 * Pinned to `crates/kernel/src/constants.rs` by `governance.test.ts`.
 */
export const STAKE_DECAY_STEP = 10;
export const DIAL_STEP_FACTOR = 2;
export const FADE_TERMS_STEP = 1;
/** The ledger's margin on a step, so a walk of decimal steps lands. */
const STEP_MARGIN = 1 + 1e-9;

/** What one enactment may do to a governed constant. */
export type DialStep =
    /** Move it to a value in `[low, high]`: the step around the value in
     *  force, inside the constant's safe range. */
    | { kind: 'step'; low: number; high: number }
    /** Move it anywhere in its range: the advisory risk midpoint, read by no
     *  consensus rule, and the amendment rate, itself the bound on how fast
     *  the seed compounds. */
    | { kind: 'free' }
    /** A switch, carried at more than two thirds of the seed: the visibility policy,
     *  since an amount once unsealed has been seen. */
    | { kind: 'switch' };

/**
 * **The step one enactment may take on `g`**, from its value in force, inside
 * its range. `chainTerm` bounds the cover horizon from below (a horizon
 * inside the chain's term covers nothing). Null for a key this wallet does
 * not know — the ledger still decides.
 */
export function dialStep(g: GovernedParamView, chainTerm?: number | null): DialStep | null {
    const v = g.value;
    const within = (low: number, high: number, lo = g.min, hi = g.max): DialStep => ({
        kind: 'step',
        low: Math.max(lo, low),
        high: Math.min(hi, high),
    });
    switch (g.key) {
        case 'RiskK':
        case 'SeedRate':
        case 'PassLife':
            return { kind: 'free' };
        case 'SealAmounts':
            return { kind: 'switch' };
        case 'StakeDecay':
            return within(v - STAKE_DECAY_STEP, v + STAKE_DECAY_STEP);
        case 'FadeTerms':
            return within(v - FADE_TERMS_STEP, v + FADE_TERMS_STEP);
        case 'BondFraction':
        case 'SeatFraction':
        case 'StakeFraction':
        case 'CoverWindow':
            return within(v / DIAL_STEP_FACTOR, v * DIAL_STEP_FACTOR);
        case 'CoverHorizon': {
            const lo = typeof chainTerm === 'number' && chainTerm > 0 ? Math.max(g.min, chainTerm) : g.min;
            return within(v / DIAL_STEP_FACTOR, v * DIAL_STEP_FACTOR, lo, g.max);
        }
        default:
            return null;
    }
}

/**
 * **Would the ledger take `value` for this dial in one enactment?** Inside the
 * safe range, and inside the step where the dial steps, with the ledger's
 * one-in-a-billion margin. Advisory: the ledger asks again, against the value
 * in force when the proposal and the enacting assent land.
 */
export function stepAllows(g: GovernedParamView, value: number, chainTerm?: number | null): boolean {
    if (!Number.isFinite(value) || value < g.min || value > g.max) return false;
    const step = dialStep(g, chainTerm);
    if (step === null || step.kind !== 'step') return true;
    const slack = (x: number) => Math.abs(x) * (STEP_MARGIN - 1) + 1e-12;
    return value >= step.low - slack(step.low) && value <= step.high + slack(step.high);
}
