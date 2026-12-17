/**
 * **What a counterparty's risk score says where it says nothing**: a label in
 * place of the figure, presentation only.
 *
 * The score (`risk.ts`, the kernel's term for term) reads 1.00 in two cases
 * that mean opposite things. A key nobody has backed has zero confidence: the
 * community has said nothing about it, which is not something known against
 * it. A member drawn to their ceiling has zero headroom: the community backs
 * them and every unit of it is spoken for. Shown as "risk 100%", the first
 * reads as a verdict and the two cannot be told apart, so each is named
 * instead: "no history yet" and "at their limit". Every other score is shown
 * as its figure.
 *
 * **A member in default is named so, whatever it scores.** The score has no
 * term for an open default (`crates/kernel/src/risk.rs`): a defaulter with
 * standing elsewhere keeps its headroom and can score low, and a low figure
 * beside a debt left unpaid reads as a buyer to sign for. So an open default
 * above dust is "in default", in place of any figure and any other label.
 *
 * Nothing here moves a score or a band: the acceptance rule reads `risk.ts`
 * and `policy.ts`, and this only says how a figure is shown.
 */

import { headroom, type RiskInputs } from './risk';

export type RiskLabel = 'no-history' | 'at-limit' | 'seed-member' | 'in-default';

/**
 * The label that replaces a score, or null to show the figure.
 *
 * `inputs` are the ones the score was computed from: for a row rounded for
 * this viewer, `risk.ts::conservativeInputs` of it, so the label names the
 * same reading the figure would have shown. `score` is the figure it would
 * replace: a member's own price that moved it off the ceiling is their figure,
 * and stays one. An open default above `dust` is a record, and is named
 * whatever the inputs and the score read.
 *
 * A SEED MEMBER's backing excludes their own declaration — the cut never
 * reads a target's own seed — so a founder reads 1.00 with nothing behind
 * them, and "no history yet" named a charter validator standing behind a
 * seed as a stranger. Named instead for what binds them (`seed`): the
 * declaration they lose first.
 */
export function riskLabel(
    inputs: Pick<RiskInputs, 'backing' | 'debt'> | null | undefined,
    score: number | null | undefined,
    openDefault?: number | null,
    dust = 0,
    seed?: number | null,
): RiskLabel | null {
    if ((openDefault ?? 0) > dust) return 'in-default';
    if (!inputs || typeof score !== 'number' || !(score >= 1)) return null;
    if (!(inputs.backing > 0)) return (seed ?? 0) > dust ? 'seed-member' : 'no-history';
    return headroom(inputs.backing, inputs.debt) === 0 ? 'at-limit' : null;
}

type Translate = (key: string, opts?: { values?: Record<string, any>; default?: string }) => string;

/** The label, in the member's language. */
export function riskLabelText(label: RiskLabel, t: Translate): string {
    switch (label) {
        case 'no-history':
            return t('risk.noHistory', { default: 'no history yet' });
        case 'seed-member':
            return t('risk.seedMember', { default: 'bound by their own seed' });
        case 'in-default':
            return t('risk.inDefault', { default: 'in default' });
        case 'at-limit':
            return t('risk.atLimit', { default: 'at their limit' });
    }
}
