/**
 * **A proposal that waits on others' silence, said to a seed member.**
 *
 * An act the live roll carries only because some seed members' votes have
 * lapsed for silence waits three terms before it takes effect
 * (`Proposal.waits_from`, `takes_effect_at`). Whoever is silent has not
 * agreed to it, and the wait ends the moment a seed member signs anything:
 * the signature counts the signer's vote again, and the act may then no
 * longer be carried. A seed member who never opens the Governance page would
 * learn of it from the boundary, so the wallet tells every seed member, once
 * per proposal: it takes effect on the day it names unless a seed member
 * signs.
 *
 * Said through the one visibility rule (`background.ts::notifyIfAway`): with
 * edet in front the proposal's card on Governance says the same thing, and a
 * notice for something visible is noise. Only a SEED MEMBER is told (the
 * member's own detail declares a seed); a member outside the roll cannot
 * count a vote and has nothing to do about it. A proposal no longer carried
 * is not told, and a wait that clears and starts again is a new wait.
 *
 * Announced keys are persisted and bounded, so a restart re-announces
 * nothing, and filed under the identity told (`filing.ts`): a proposal id is
 * a row of one ledger, so another identity's proposal of the same id is not
 * silenced by this one's.
 */

import { get } from 'svelte/store';
import { _ as _t } from 'svelte-i18n';

import { currentActorId } from './actors';
import { CHANNEL_WAITING, notifyIfAway } from './background';
import { actingFiling, filedUnder, fileUnder, type Filing } from './filing';
import { epochDate } from './epoch';
import { silentWaits, type SilentWait } from './governance';
import { myMember, proposalsView } from './node';

/** What one notice is announced under: once per proposal. */
export function silenceKey(w: SilentWait): string {
    return String(w.id);
}

/** The waits that have not been announced yet, given what has. Pure. */
export function unannouncedWaits(waits: SilentWait[], announced: Set<string>): SilentWait[] {
    return waits.filter((w) => !announced.has(silenceKey(w)));
}

const KEY = 'edet-silence-announced';
const MAX_ANNOUNCED = 200;

function load(filing: Filing | null): Set<string> {
    const keys = filedUnder(KEY, filing);
    return Array.isArray(keys) ? new Set(keys.filter((k): k is string => typeof k === 'string').slice(0, MAX_ANNOUNCED)) : new Set();
}

function save(filing: Filing | null, keys: Set<string>): void {
    if (filing === null) return;
    fileUnder(KEY, filing, [...keys].slice(-MAX_ANNOUNCED));
}

let announced = new Set<string>();
/** The identity `announced` is filed under. */
let told: Filing | null = null;
let unsubscribers: Array<() => void> = [];

function look(): void {
    const me = get(currentActorId);
    const props = get(proposalsView);
    const detail = get(myMember);
    // Nothing is judged, or forgotten, while the member's own detail or the
    // proposals have not arrived: a poll that failed is not a wait that ended.
    if (me === null || !props || !detail) return;
    const roll = { seed: props.external_seed ?? 0, fallback: props.theta_adopt ?? 0.5 };
    const waits = silentWaits(detail, props.proposals ?? [], roll);
    const t = get(_t);
    for (const w of unannouncedWaits(waits, announced)) {
        announced.add(silenceKey(w));
        const date = get(epochDate)(w.at);
        void notifyIfAway(
            t('waiting.silenceTitle', { default: "A proposal waits on seed members' silence" }),
            t('waiting.silenceBody', {
                values: { id: w.id, date },
                default: `Proposal #${w.id} takes effect on ${date} unless a seed member signs. Any signature counts the signer's vote again.`,
            }),
            CHANNEL_WAITING,
        );
    }
    // Forget what no longer waits, so a wait that clears and starts again is
    // told again with its own day.
    const live = new Set(waits.map(silenceKey));
    announced = new Set([...announced].filter((k) => live.has(k)));
    save(told, announced);
}

/** Start announcing what waits on silence. Idempotent. */
export function startSilenceNotices(): void {
    if (unsubscribers.length > 0) return;
    const onActor = actingFiling().subscribe((filing) => {
        told = filing;
        announced = load(filing);
        look();
    });
    const onProposals = proposalsView.subscribe(() => look());
    const onMember = myMember.subscribe(() => look());
    unsubscribers = [onActor, onProposals, onMember];
}

export function stopSilenceNotices(): void {
    for (const u of unsubscribers) u();
    unsubscribers = [];
}

/** Test-only. */
export function resetSilenceForTests(): void {
    announced = new Set();
    told = null;
}
