/**
 * Who may assent — the paper's §Governance, from the client's side.
 *
 * The governance page offered an Assent button to every signed-in member while
 * only seed members a ceremony seated may use one; the ledger refused the rest
 * with `ET-GOV-007`, translated in six locales, so the refusal explained itself
 * after the fact. **A control that is always refused is a promise the chain
 * does not keep**, which is the same shape as a view describing a mechanism the
 * chain does not run — and the test for it was already on the wire the whole
 * time, in the member's own declared seed.
 *
 * These cases are the ledger's own rules, one per refusal it can return.
 */

import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

import { describe, expect, it } from 'vitest';

import {
    adoptionShare,
    assentVerdict,
    addsValidator,
    carries,
    DIAL_STEP_FACTOR,
    dialStep,
    electorateLapsed,
    FADE_TERMS_STEP,
    firstWaitEnds,
    liveSeedShortfall,
    proposeVerdict,
    restatesTo,
    silentWaits,
    STAKE_DECAY_STEP,
    stepAllows,
    tookEffectAfterWait,
    voteLapse,
    waitsUntil,
} from '../governance';
import type { GovernedParamView, MemberDetail, ProposalView } from '../api';

const DUST = 0.01;

function member(external: number | null): MemberDetail {
    return {
        id: 1,
        address: '0x' + '11'.repeat(20),
        keys: [],
        status: 'active',
        capacity: 300,
        debt: 0,
        balance: 0,
        joined_epoch: 0,
        is_validator: false,
        consensus_key: null,
        owes: [],
        owed: [],
        ...(external === null ? {} : { seed: { declared: external, committed: 0 } }),
    };
}

function proposal(over: Partial<ProposalView> = {}): ProposalView {
    return {
        id: 7,
        author: 2,
        assents: [],
        assented_seed: 0,
        enacted: false,
        kind: { type: 'param_change', key: 'RiskK', value: 0.6 },
        ...over,
    } as ProposalView;
}

describe('who may assent', () => {
    it('offers it to a seed member a ceremony seated', () => {
        expect(assentVerdict(1, member(2500), proposal(), DUST)).toBe('offer');
    });

    it('refuses a member whose backing came from inside the community', () => {
        // ET-GOV-007. Their declaration is a real accepted liability and a
        // promise on a promise at the same time; the vote is the half that is
        // neither, and they have none of it.
        expect(assentVerdict(1, member(0), proposal(), DUST)).toBe('no-mandate');
    });

    it('refuses a member who is not a seed member at all', () => {
        expect(assentVerdict(1, member(null), proposal(), DUST)).toBe('no-mandate');
    });

    it('treats a dust-sized endorsement as none', () => {
        // "Declared nothing" and "declared a rounding error" are one answer, or
        // the button appears for a member the ledger will refuse anyway.
        expect(assentVerdict(1, member(DUST), proposal(), DUST)).toBe('no-mandate');
        expect(assentVerdict(1, member(DUST * 2), proposal(), DUST)).toBe('offer');
    });

    it('refuses the author of a seed amendment their own assent', () => {
        // ET-SED-002: the kind names no beneficiary, so the author IS one, and
        // the vote would be cast with the weight the amendment enlarges.
        const own = proposal({ author: 1, kind: { type: 'seed_amendment', amount: 500 } as ProposalView['kind'] });
        expect(assentVerdict(1, member(2500), own, DUST)).toBe('own-amendment');
    });

    it('still offers a seated seed member somebody ELSE\'s amendment', () => {
        const theirs = proposal({ author: 2, kind: { type: 'seed_amendment', amount: 500 } as ProposalView['kind'] });
        expect(assentVerdict(1, member(2500), theirs, DUST)).toBe('offer');
    });

    it('says nothing about an enacted proposal, or to a caller who is not signed in', () => {
        expect(assentVerdict(1, member(2500), proposal({ enacted: true }), DUST)).toBe('none');
        expect(assentVerdict(null, member(2500), proposal(), DUST)).toBe('none');
    });

    it('reports an assent already given rather than offering it twice', () => {
        expect(assentVerdict(1, member(2500), proposal({ assents: [1] }), DUST)).toBe('assented');
    });

    it('holds rather than refusing while the member detail has not arrived', () => {
        // A poll that has not landed is "not known yet", never "no". A refusal
        // flickering on every slow poll would be worse than either answer, and
        // it is the same rule the acceptance engine applies to a missing field.
        expect(assentVerdict(1, null, proposal(), DUST)).toBe('unknown');
    });

    it('answers about the proposal before it looks at the member', () => {
        // Ordering matters for the loading case: an enacted proposal is decided
        // whether or not this device knows who it is yet.
        expect(assentVerdict(1, null, proposal({ enacted: true }), DUST)).toBe('none');
        expect(assentVerdict(1, null, proposal({ assents: [1] }), DUST)).toBe('assented');
    });
});

/**
 * **A seed member whose levy debt stands three terms past its date votes with
 * what is left** (`seed.live`, `State::live_seed_minor`): the page says so
 * with both figures, and offers no assent once nothing is left, which the
 * ledger refuses (`ET-GOV-007`).
 *
 * Mutation that bites: read `declared` alone in `assentVerdict`; the hollow
 * seed member is offered an assent the ledger refuses.
 */
describe('the seed a seed member votes with', () => {
    const withLive = (declared: number, live: number | undefined) => ({
        ...member(declared),
        seed: { declared, committed: 0, ...(live === undefined ? {} : { live }) },
    });

    it('is said beside the declaration where levy debt has taken some of it', () => {
        expect(liveSeedShortfall(withLive(10_000, 50), DUST)).toEqual({ live: 50, declared: 10_000 });
        expect(liveSeedShortfall(withLive(10_000, 10_000), DUST)).toBeNull();
        // A node that does not serve it says nothing, and neither does a member outside the roll.
        expect(liveSeedShortfall(withLive(10_000, undefined), DUST)).toBeNull();
        expect(liveSeedShortfall(member(null), DUST)).toBeNull();
    });

    it('offers no assent once nothing is left of it, and still does while something is', () => {
        expect(assentVerdict(1, withLive(10_000, 0), proposal(), DUST)).toBe('hollow');
        expect(assentVerdict(1, withLive(10_000, 50), proposal(), DUST)).toBe('offer');
        expect(assentVerdict(1, withLive(10_000, undefined), proposal(), DUST)).toBe('offer');
    });
});

/**
 * **A vote lapses after twelve terms without a signature**
 * (`seed.vote_lapses_at`, `State::vote_lapses_at`, the last epoch it votes
 * in): the page says the day within a term of it, and once lapsed says what
 * restores it. A lapsed vote reads `live` as nothing for silence, not for
 * levy debt: its assent is offered, since the ledger takes the assent as the
 * signature that restores it, and the shortfall says nothing.
 *
 * Mutation that bites: read a lapsed `live` of nothing as hollow in
 * `assentVerdict`; the lapsed founder is refused the one act that restores it.
 */
describe('a vote lapsed for silence', () => {
    const TERM = 30;
    const seated = (lapsesAt: number | undefined, live = 10_000) => ({
        ...member(10_000),
        seed: { declared: 10_000, committed: 0, live, ...(lapsesAt === undefined ? {} : { vote_lapses_at: lapsesAt }) },
    });

    it('is said within a term of the day, and the day is the first epoch it votes with nothing', () => {
        expect(voteLapse(seated(500), 400, TERM)).toBeNull();
        expect(voteLapse(seated(500), 469, TERM)).toBeNull();
        expect(voteLapse(seated(500), 470, TERM)).toEqual({ state: 'lapsing', epoch: 501 });
        expect(voteLapse(seated(500), 500, TERM)).toEqual({ state: 'lapsing', epoch: 501 });
        expect(voteLapse(seated(500, 0), 501, TERM)).toEqual({ state: 'lapsed', epoch: 501 });
    });

    it('says nothing where the node serves no date, nor to a member outside the roll', () => {
        expect(voteLapse(seated(undefined), 501, TERM)).toBeNull();
        expect(voteLapse(member(null), 501, TERM)).toBeNull();
        expect(voteLapse(seated(500), null, TERM)).toBeNull();
    });

    it('offers the assent that restores it, where levy debt hollowing it is refused', () => {
        expect(assentVerdict(1, seated(500, 0), proposal(), DUST, 501)).toBe('offer');
        expect(assentVerdict(1, seated(500, 0), proposal(), DUST, 500)).toBe('hollow');
        expect(assentVerdict(1, seated(500, 0), proposal(), DUST)).toBe('hollow');
    });

    it('is no shortfall of what is owed back', () => {
        expect(liveSeedShortfall(seated(500, 0), DUST, 501)).toBeNull();
        expect(liveSeedShortfall(seated(500, 50), DUST, 400)).toEqual({ live: 50, declared: 10_000 });
    });
});

/**
 * **An act the live roll carries only because votes lapsed waits three terms**
 * (`ProposalView.takes_effect_at`, `apply::takes_effect_at`): its card says the
 * day it takes effect if it still passes then, a lapsed seed member is told
 * the first such day, and is offered a signature that changes nothing else,
 * its declaration restated, while its vote has lapsed and only then. Nothing
 * is said while nothing waits.
 *
 * Mutations that bite: read `waits_from` for the day in `waitsUntil`; the
 * card says the day the wait started. Take the last day in `firstWaitEnds`;
 * the member is told the later of two. Offer the restatement whatever
 * `voteLapse` says in `restatesTo`; a member voting whole is offered it.
 */
describe('an act carried only by lapsed votes', () => {
    const TERM = 30;
    const seated = (lapsesAt: number) => ({
        ...member(10_000),
        seed: { declared: 10_000, committed: 0, live: 0, vote_lapses_at: lapsesAt },
    });

    it('says the day it takes effect, and nothing for a proposal that waits for nothing', () => {
        expect(waitsUntil(proposal({ waits_from: 400, takes_effect_at: 490 }))).toBe(490);
        expect(waitsUntil(proposal())).toBeNull();
        expect(waitsUntil(proposal({ enacted: true, waits_from: 400, takes_effect_at: 490 }))).toBeNull();
    });

    /** Mutation that bites: drop the roll from `waitsUntil`; a proposal its
     *  own figure reads short of the bar is still said to pass. */
    it('says nothing of a wait the live roll no longer carries, and tells a lapsed member nothing of it', () => {
        const roll = { seed: 2500, fallback: 0.5 };
        const short = proposal({ waits_from: 400, takes_effect_at: 490, assented_seed: 1250, threshold: 2 / 3 });
        const carried = proposal({ waits_from: 400, takes_effect_at: 490, assented_seed: 1250, threshold: 2 / 3 });
        expect(waitsUntil(short, roll)).toBeNull();
        expect(firstWaitEnds([short], roll)).toBeNull();
        expect(waitsUntil(carried, { seed: 1250, fallback: 0.5 })).toBe(490);
        expect(waitsUntil(proposal({ waits_from: 400, takes_effect_at: 490, assented_seed: 1251 }), roll)).toBe(490);
    });

    /**
     * **Every bar is strict** (`apply::standing`): carried only when the
     * assent measure is STRICTLY above the share of the live roll, so a tie
     * fails and two equal founders no longer enact alone.
     *
     * Mutations that bite: compare with `<` rather than `<=` in `waitsUntil`
     * (a tie reads as carried); compare in major units rather than minor in
     * `carries` (a rounding error decides a tie).
     */
    it('fails a tie at the half and at two thirds, and carries one minor unit above', () => {
        const half = { seed: 2500, fallback: 0.5 };
        const tied = proposal({ waits_from: 400, takes_effect_at: 490, assented_seed: 1250 });
        expect(carries(tied, half)).toBe(false);
        expect(waitsUntil(tied, half)).toBeNull();
        expect(firstWaitEnds([tied], half)).toBeNull();
        const above = proposal({ waits_from: 400, takes_effect_at: 490, assented_seed: 1250.01 });
        expect(carries(above, half)).toBe(true);
        expect(waitsUntil(above, half)).toBe(490);

        const third = { seed: 3000, fallback: 0.5 };
        const twoThirds = (assented: number) => proposal({ assented_seed: assented, threshold: 2 / 3 });
        expect(carries(twoThirds(2000), third)).toBe(false);
        expect(carries(twoThirds(2000.01), third)).toBe(true);
        expect(carries(twoThirds(1999.99), third)).toBe(false);
    });

    /**
     * **A seed member is told what waits on silence**, the proposals the live
     * roll still carries, and a member outside the roll is told nothing.
     */
    it('lists, for a seed member only, the waits the live roll still carries', () => {
        const roll = { seed: 2500, fallback: 0.5 };
        const waiting = proposal({ id: 3, waits_from: 400, takes_effect_at: 490, assented_seed: 1500 });
        const tied = proposal({ id: 4, waits_from: 400, takes_effect_at: 490, assented_seed: 1250 });
        const enacted = proposal({ id: 5, enacted: true, waits_from: 400, takes_effect_at: 490, assented_seed: 1500 });
        const plain = proposal({ id: 6, assented_seed: 1500 });
        const list = [waiting, tied, enacted, plain];
        expect(silentWaits(member(2500), list, roll)).toEqual([{ id: 3, at: 490 }]);
        expect(silentWaits(member(null), list, roll)).toEqual([]);
        expect(silentWaits(member(0), list, roll)).toEqual([]);
        expect(silentWaits(null, list, roll)).toEqual([]);
    });

    it('tells a lapsed member the first day any proposal takes effect', () => {
        const list = [
            proposal({ id: 1, waits_from: 450, takes_effect_at: 540 }),
            proposal({ id: 2 }),
            proposal({ id: 3, waits_from: 400, takes_effect_at: 490 }),
        ];
        expect(firstWaitEnds(list)).toBe(490);
        expect(firstWaitEnds([proposal()])).toBeNull();
        expect(firstWaitEnds([])).toBeNull();
    });

    /** Mutation that bites: read `waits_from` alone in `tookEffectAfterWait`;
     *  a proposal still waiting reads as taken effect. */
    it('says an enacted proposal took effect after a wait, and nothing of one that never waited', () => {
        expect(tookEffectAfterWait(proposal({ enacted: true, waits_from: 400 }))).toBe(true);
        expect(tookEffectAfterWait(proposal({ enacted: true }))).toBe(false);
        expect(tookEffectAfterWait(proposal({ waits_from: 400, takes_effect_at: 490 }))).toBe(false);
    });

    it('offers the restatement while the vote has lapsed, at the declaration as it stands', () => {
        expect(restatesTo(seated(500), 501)).toBe(10_000);
        expect(restatesTo(seated(500), 500)).toBeNull();
        expect(restatesTo(seated(500), 500 - TERM)).toBeNull();
        expect(restatesTo(member(null), 501)).toBeNull();
        expect(restatesTo(seated(500), null)).toBeNull();
    });
});

/**
 * **With every seed member's vote lapsed the page says nothing can be
 * enacted**, never "its share of the 0.00 external seed": the live roll
 * (`/proposals`' `external_seed`) is nothing while the declared seed
 * (`/network`'s) is not.
 *
 * Mutation that bites: read the declared seed alone; a chain whose seed is
 * all live reads as lapsed, or one whose roll is empty reads as live.
 */
describe('a roll with no live vote', () => {
    it('is the live seed at nothing beside a declared one', () => {
        expect(electorateLapsed(0, 5_000, DUST)).toBe(true);
        expect(electorateLapsed(DUST, 5_000, DUST)).toBe(true);
        expect(electorateLapsed(1_250, 5_000, DUST)).toBe(false);
        expect(electorateLapsed(5_000, 5_000, DUST)).toBe(false);
    });

    it('is said only on figures the node served', () => {
        expect(electorateLapsed(undefined, 5_000, DUST)).toBe(false);
        expect(electorateLapsed(0, undefined, DUST)).toBe(false);
        expect(electorateLapsed(0, null, DUST)).toBe(false);
        // A chain declaring no seed has nothing to lapse.
        expect(electorateLapsed(0, 0, DUST)).toBe(false);
    });
});

/**
 * **Propose is offered on the ledger's own answer** (`operation_bond.
 * may_propose`, `bond::has_something_to_lose`), never on `established`, which
 * also asks the status: a suspended seed member may propose its own
 * reinstatement. A seed amendment is exempt from the floor at the ledger.
 *
 * Mutation that bites: read `established`; the suspended seed member is
 * refused a proposal the ledger takes.
 */
describe('who may propose', () => {
    const bond = (may: boolean | undefined, established: boolean) => ({
        operation_bond: {
            encumbered: 0,
            headroom: 0,
            unit: 1,
            free_remaining: 0,
            saturated_epochs: 0,
            seat_reach: 0,
            established,
            seat_slot: false,
            seats_drawable: 0,
            seats_drawn_on_you: 0,
            ...(may === undefined ? {} : { may_propose: may }),
        },
    });

    it('offers it where the ledger says the member has something to lose, whatever its status', () => {
        expect(proposeVerdict(bond(true, false), 'unsuspend')).toBe('offer');
        expect(proposeVerdict(bond(true, true), 'param_change')).toBe('offer');
    });

    it('refuses it where the ledger says nothing is at stake, except an amendment bringing backing from outside', () => {
        expect(proposeVerdict(bond(false, false), 'param_change')).toBe('nothing-to-lose');
        expect(proposeVerdict(bond(false, false), 'seed_amendment')).toBe('offer');
    });

    it('holds rather than refusing while the answer is not known', () => {
        expect(proposeVerdict(null, 'param_change')).toBe('unknown');
        expect(proposeVerdict(bond(undefined, true), 'param_change')).toBe('unknown');
    });
});

/**
 * **Each proposal is measured against its OWN threshold**: more than a half
 * for most, more than two thirds for whatever changes who orders the ledger. One ½·seed line for
 * every proposal read a validator change as passing at a weight the ledger
 * refuses.
 */
describe('adoptionShare', () => {
    const p = (threshold?: number) =>
        ({ id: 1, author: 1, kind: { type: 'validator_power' }, assents: [], assented_seed: 0, enacted: false, threshold }) as unknown as ProposalView;

    it("reads the proposal's own threshold", () => {
        expect(adoptionShare(p(2 / 3), 0.5)).toBeCloseTo(2 / 3, 12);
        expect(adoptionShare(p(0.5), 0.5)).toBe(0.5);
    });

    it('falls back only where the node serves none', () => {
        expect(adoptionShare(p(undefined), 0.5)).toBe(0.5);
        expect(adoptionShare(p(NaN), 0.5)).toBe(0.5);
        expect(adoptionShare(p(0), 0.5)).toBe(0.5);
        expect(adoptionShare(p(1.5), 0.5)).toBe(0.5);
    });
});

/**
 * **Power for a member who is not a validator now seats a validator**, whose
 * node the ledger cannot see. The page warns before anybody proposes or
 * assents.
 */
describe('addsValidator', () => {
    const validators = [1, 2, 3, 4];
    it('is a positive power for a member outside the current set', () => {
        expect(addsValidator({ type: 'validator_power', member: 9, power: 1 }, validators)).toBe(true);
    });

    it('is not a change to a sitting validator, a removal, or another kind', () => {
        expect(addsValidator({ type: 'validator_power', member: 2, power: 5 }, validators)).toBe(false);
        expect(addsValidator({ type: 'validator_power', member: 9, power: 0 }, validators)).toBe(false);
        expect(addsValidator({ type: 'suspend', member: 9 }, validators)).toBe(false);
        expect(addsValidator({ type: 'validator_power', member: null, power: 1 }, validators)).toBe(false);
        expect(addsValidator(null, validators)).toBe(false);
    });
});

/**
 * **Every dial moves one step an enactment** (`apply::dial_step_holds`,
 * `decay_step_holds`): the form says how far, from the value in force,
 * before a member proposes a step the ledger refuses at the proposal and at
 * the enacting assent (`ET-GOV-010`, `-012`).
 */
describe('how far one enactment moves a dial', () => {
    const g = (key: string, value: number, min: number, max: number): GovernedParamView => ({
        key,
        value,
        min,
        max,
        last_amend_epoch: null,
    });

    it('moves the seat and bond fractions and the horizon within a factor of two', () => {
        expect(dialStep(g('SeatFraction', 0.01, 0.001, 0.1))).toEqual({ kind: 'step', low: 0.005, high: 0.02 });
        expect(stepAllows(g('SeatFraction', 0.01, 0.001, 0.1), 0.004)).toBe(false);
        expect(stepAllows(g('BondFraction', 0.01, 0.001, 0.1), 0.02)).toBe(true);
        // The horizon never goes inside the chain's term.
        expect(dialStep(g('CoverHorizon', 50, 7, 10_000), 30)).toEqual({ kind: 'step', low: 30, high: 100 });
        expect(stepAllows(g('CoverHorizon', 365, 7, 10_000), 90, 30)).toBe(false);
        expect(stepAllows(g('CoverHorizon', 365, 7, 10_000), 183, 30)).toBe(true);
    });

    /** The stake fraction (`ParamKey::StakeFraction`) is a ratio dial, one
     *  step a factor of two inside its range (1/16, 1). */
    it('moves the stake fraction within a factor of two, inside its range', () => {
        expect(dialStep(g('StakeFraction', 0.5, 0.0625, 1))).toEqual({ kind: 'step', low: 0.25, high: 1 });
        expect(dialStep(g('StakeFraction', 0.25, 0.0625, 1))).toEqual({ kind: 'step', low: 0.125, high: 0.5 });
        expect(dialStep(g('StakeFraction', 0.1, 0.0625, 1))).toEqual({ kind: 'step', low: 0.0625, high: 0.2 });
        expect(stepAllows(g('StakeFraction', 0.5, 0.0625, 1), 0.25)).toBe(true);
        expect(stepAllows(g('StakeFraction', 0.5, 0.0625, 1), 0.24)).toBe(false);
        expect(stepAllows(g('StakeFraction', 0.5, 0.0625, 1), 1.01)).toBe(false);
    });

    it('moves the cover window within a factor of two, inside its range', () => {
        expect(dialStep(g('CoverWindow', 7, 7, 30))).toEqual({ kind: 'step', low: 7, high: 14 });
        expect(dialStep(g('CoverWindow', 20, 7, 30))).toEqual({ kind: 'step', low: 10, high: 30 });
        expect(stepAllows(g('CoverWindow', 7, 7, 30), 14)).toBe(true);
        expect(stepAllows(g('CoverWindow', 7, 7, 30), 15)).toBe(false);
    });

    it('moves the decay ten per thousand and the window one term', () => {
        expect(dialStep(g('StakeDecay', 998, 900, 999))).toEqual({ kind: 'step', low: 988, high: 999 });
        expect(dialStep(g('FadeTerms', 3, 1, 4))).toEqual({ kind: 'step', low: 2, high: 4 });
        expect(stepAllows(g('FadeTerms', 3, 1, 4), 1)).toBe(false);
    });

    it('leaves the advisory midpoint, the amendment rate and the pass life free, and the visibility a switch', () => {
        expect(dialStep(g('RiskK', 0.75, 0.25, 5))).toEqual({ kind: 'free' });
        expect(dialStep(g('SeedRate', 0.02, 0.001, 0.05))).toEqual({ kind: 'free' });
        expect(dialStep(g('PassLife', 3, 1, 7))).toEqual({ kind: 'free' });
        expect(stepAllows(g('PassLife', 3, 1, 7), 7)).toBe(true);
        expect(stepAllows(g('PassLife', 3, 1, 7), 8)).toBe(false);
        expect(dialStep(g('SealAmounts', 1, 0, 1))).toEqual({ kind: 'switch' });
        expect(stepAllows(g('RiskK', 0.75, 0.25, 5), 5)).toBe(true);
        expect(stepAllows(g('RiskK', 0.75, 0.25, 5), 6)).toBe(false);
    });

    /** The steps are the ledger's, read off its constants rather than copied. */
    it('takes its steps from the kernel', () => {
        const HERE = dirname(fileURLToPath(import.meta.url));
        const src = readFileSync(join(HERE, '..', '..', '..', '..', '..', 'crates', 'kernel', 'src', 'constants.rs'), 'utf8');
        const constant = (name: string) => {
            const m = src.match(new RegExp(`pub const ${name}: \\w+ = ([0-9.]+);`));
            expect(m, name).not.toBeNull();
            return Number(m![1]);
        };
        expect(STAKE_DECAY_STEP).toBe(constant('STAKE_DECAY_STEP'));
        expect(DIAL_STEP_FACTOR).toBe(constant('DIAL_STEP_FACTOR'));
        expect(FADE_TERMS_STEP).toBe(constant('FADE_TERMS_STEP'));
    });
});

