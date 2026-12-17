/**
 * **The member's own price on a counterparty**, beside the ledger's.
 *
 * `risk.ts` computes the protocol's advisory score, term for term with
 * `crates/kernel/src/risk.rs`. That score is the community's reading, and a
 * client that quietly scored differently would be automating a decision the
 * protocol never described. This module is the other half: a member may say
 * what they think, and the app then shows BOTH — "the ledger scores this X;
 * your rule says Y" — rather than replacing one with the other.
 *
 * Two dials, and no more:
 *
 *   * a **personal K**, in place of the governed one. K is the scale
 *     confidence is measured on, so raising it says "I want more backing
 *     behind somebody before I call them safe" and lowering it says the
 *     opposite. It is the one term of the score whose meaning is a judgement
 *     rather than a fact.
 *   * a **per-counterparty offset** in [−0.5, +0.5] on the resulting score:
 *     what this member knows about that member and the ledger does not.
 *
 * No per-seed-member weighting, deliberately. A wallet cannot see the shares
 * behind a capacity figure — `capacity` is a max-flow and what it discloses is
 * its value, not its routes — so a dial for "I trust this seed member less"
 * would be a control over a quantity the client does not hold.
 *
 * **It can widen what is automated, so writing it asks a fresh proof**
 * (`guarded.ts::savePolicy`, `savePricing`): a lower K or a negative offset
 * lowers a score and moves a request from held into signed. `autosign`
 * classifies the subjective score, and every guard it already applies stays:
 * the debtor side is never signed, `maxAmount` still holds, a cold start is
 * still held for a human, and the dry run still has to pass.
 *
 * Kept on this device, like the acceptance policy and for the same reason: it
 * is policy rather than ledger state, nobody else can read or enforce it, and
 * it is not part of the encrypted identity backup, which carries only what
 * cannot be recreated. **And the acting identity's, as the rule is**: it moves
 * the score the rule classifies, so it is part of the same consent, filed
 * under the member number, the public key this device acts with for it and
 * the chain it declares (`filing.ts`), one price per identity. One with
 * nothing filed under it, and an actor this device cannot attribute, reads
 * `DEFAULT_PRICING`, the ledger's own score; nothing is written for the
 * latter.
 */

import { get, writable } from 'svelte/store';

import type { ParamsView } from './api';
import { actingFiling, filedUnder, filingNow, fileUnder, type Filing } from './filing';
import { memberRisk, riskK, vBase, type RiskInputs } from './risk';

const KEY = 'edet-subjective-pricing';

/** The widest an offset may move a score, either way. */
export const MAX_ADJUSTMENT = 0.5;

export interface SubjectivePricing {
    /**
     * The member's own K, or `null` to use the governed one. Never zero or
     * negative: K is a scale, and a scale of nothing makes every account with
     * any backing at all read as fully confident.
     */
    personalK: number | null;
    /** Per-counterparty offset on the score, by member id, in [−0.5, +0.5]. */
    adjustments: Record<number, number>;
}

export const DEFAULT_PRICING: SubjectivePricing = { personalK: null, adjustments: {} };

/** Clamp a stored rule to one that means something. */
export function normalizePricing(p: Partial<SubjectivePricing> | null | undefined): SubjectivePricing {
    const k = p?.personalK;
    const personalK = typeof k === 'number' && Number.isFinite(k) && k > 0 ? k : null;
    const adjustments: Record<number, number> = {};
    for (const [id, value] of Object.entries(p?.adjustments ?? {})) {
        const member = Number(id);
        if (!Number.isInteger(member) || member < 0) continue;
        if (typeof value !== 'number' || !Number.isFinite(value)) continue;
        // A zero offset is the absence of one: keeping it would grow the
        // stored rule with every counterparty the member ever looked at.
        const clamped = Math.min(MAX_ADJUSTMENT, Math.max(-MAX_ADJUSTMENT, value));
        if (clamped !== 0) adjustments[member] = clamped;
    }
    return { personalK, adjustments };
}

function load(filing: Filing | null): SubjectivePricing {
    const filed = filedUnder(KEY, filing);
    return filed === undefined ? { ...DEFAULT_PRICING, adjustments: {} } : normalizePricing(filed as Partial<SubjectivePricing>);
}

/** The acting identity's price: it follows the actor, the secrets this
 *  device holds and the chain it declares (`filing.ts::actingFiling`). */
export const subjectivePricing = writable<SubjectivePricing>({ ...DEFAULT_PRICING, adjustments: {} }, (set) =>
    actingFiling().subscribe((filing) => set(load(filing))),
);

/** Persist a new rule (normalized) for the acting identity. With no identity
 *  to file it under, nothing is written and the price stays the ledger's. */
export function setPricing(p: Partial<SubjectivePricing>): SubjectivePricing {
    const filing = filingNow();
    if (filing === null) return get(subjectivePricing);
    const next = normalizePricing(p);
    fileUnder(KEY, filing, next);
    subjectivePricing.set(next);
    return next;
}

/** Back to the ledger's own reading, everywhere. */
export function resetPricing(): SubjectivePricing {
    return setPricing(DEFAULT_PRICING);
}

/** `current` with one counterparty's offset set (or cleared, with 0). */
export function withOffset(current: SubjectivePricing, member: number, offset: number): SubjectivePricing {
    return normalizePricing({ ...current, adjustments: { ...current.adjustments, [member]: offset } });
}

/** Set (or clear, with 0) one counterparty's offset. */
export function priceCounterparty(
    current: SubjectivePricing,
    member: number,
    offset: number,
): SubjectivePricing {
    return setPricing(withOffset(current, member, offset));
}

/** Has the member said anything at all? What the UI shows both scores for. */
export function hasRule(p: SubjectivePricing, member?: number): boolean {
    if (p.personalK !== null) return true;
    return member === undefined ? Object.keys(p.adjustments).length > 0 : (p.adjustments[member] ?? 0) !== 0;
}

/**
 * The member's own score for one counterparty.
 *
 * **With no rule, this is the kernel's score exactly** — not an
 * approximation of it, and not a second implementation: it calls the same
 * `memberRisk` with the same governed K, so a wallet that has said nothing
 * decides on what the ledger says and nothing else. It reads the row's
 * BACKING like the kernel's score does (`RiskInputs`), and a caller holding a
 * row that is rounded for this viewer passes it through
 * `risk.ts::conservativeInputs` first.
 */
export function subjectiveRisk(
    member: number,
    row: RiskInputs,
    governedK: number,
    v: number,
    pricing: SubjectivePricing,
): number {
    const base = memberRisk(row, pricing.personalK ?? governedK, v);
    const offset = pricing.adjustments[member] ?? 0;
    return Math.min(1, Math.max(0, base + offset));
}

/** The same, from the served parameters — what a view has in hand. */
export function subjectiveRiskOf(
    member: number,
    row: RiskInputs,
    params: ParamsView | null,
    pricing: SubjectivePricing,
): number {
    return subjectiveRisk(member, row, riskK(params), vBase(params), pricing);
}
