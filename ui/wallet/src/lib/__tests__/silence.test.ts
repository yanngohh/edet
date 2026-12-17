/**
 * **A proposal that waits on others' silence is said to a seed member**, once
 * per proposal, through the one visibility rule (`notifyIfAway`): it takes
 * effect on the day `takes_effect_at` names unless a seed member signs, and
 * any signature counts the signer's vote again.
 *
 * Mutations that bite: tell a member whose detail declares no seed (the
 * non-member case fails); key the announcement by anything but the proposal
 * (the once-per-proposal case fails); skip `waitsUntil` in `silentWaits` (a
 * proposal the roll no longer carries, or one tied at the bar, is announced);
 * forget the announced keys while the member's detail is absent (the restart
 * case fails).
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('../actors', async () => {
    const { writable } = await import('svelte/store');
    return {
        currentActorId: writable<number | null>(1),
        keyring: writable({}),
        holdsSecret: (id: number) => id === 1,
        heldSecret: () => new Uint8Array(32),
        setNickname: () => {},
    };
});
vi.mock('../background', () => ({
    notifyIfAway: vi.fn(async () => {}),
    CHANNEL_WAITING: 'edet-waiting',
    CHANNEL_PAYMENTS: 'edet-payments',
}));

import { addMessages, init } from 'svelte-i18n';
import { CHANNEL_WAITING, notifyIfAway } from '../background';
import { myMember, networkView, proposalsView } from '../node';
import { resetSilenceForTests, silenceKey, startSilenceNotices, stopSilenceNotices, unannouncedWaits } from '../silence';
import type { MemberDetail, ProposalsView, ProposalView } from '../api';
import en from '../../locales/en.json';

addMessages('en', en as any);
init({ fallbackLocale: 'en', initialLocale: 'en' });

const detail = (declared: number | null): MemberDetail =>
    ({
        id: 1,
        status: 'active',
        owes: [],
        owed: [],
        ...(declared === null ? {} : { seed: { declared, committed: 0, live: declared, vote_lapses_at: 900 } }),
    }) as unknown as MemberDetail;

const proposal = (id: number, over: Partial<ProposalView> = {}): ProposalView =>
    ({
        id,
        author: 2,
        assents: [2],
        assented_seed: 1500,
        threshold: 0.5,
        enacted: false,
        kind: { type: 'param_change', key: 'RiskK', value: 0.6 },
        waits_from: 400,
        takes_effect_at: 490,
        ...over,
    }) as ProposalView;

const view = (proposals: ProposalView[]): ProposalsView =>
    ({ proposals, external_seed: 2500, theta_adopt: 0.5 }) as unknown as ProposalsView;

beforeEach(() => {
    vi.clearAllMocks();
    window.localStorage.clear();
    myMember.set(null);
    proposalsView.set(null);
    networkView.set({ epoch: 420 } as any);
    resetSilenceForTests();
});
afterEach(() => {
    stopSilenceNotices();
    resetSilenceForTests();
});

describe('the notice a seed member gets for a wait on silence', () => {
    it('keys a wait by its proposal and drops what is announced', () => {
        const waits = [
            { id: 3, at: 490 },
            { id: 4, at: 500 },
        ];
        expect(silenceKey(waits[0])).toBe('3');
        expect(unannouncedWaits(waits, new Set(['3']))).toEqual([waits[1]]);
    });

    it('says the day it takes effect and that any signature counts the signer again, once per proposal', () => {
        startSilenceNotices();
        myMember.set(detail(2500));
        proposalsView.set(view([proposal(3)]));
        expect(notifyIfAway).toHaveBeenCalledOnce();
        const [title, body, channel] = vi.mocked(notifyIfAway).mock.calls[0];
        expect(title).toBe("A proposal waits on seed members' silence");
        expect(body).toContain('Proposal #3 takes effect on');
        expect(body).toContain('unless a seed member signs');
        expect(body).toContain("Any signature counts the signer's vote again.");
        expect(channel).toBe(CHANNEL_WAITING);

        // Another poll of the same state, and the member's own detail again: nothing more.
        proposalsView.set(view([proposal(3)]));
        myMember.set(detail(2500));
        expect(notifyIfAway).toHaveBeenCalledOnce();

        // A second proposal is a second notice, the first is not repeated.
        proposalsView.set(view([proposal(3), proposal(4, { takes_effect_at: 500 })]));
        expect(notifyIfAway).toHaveBeenCalledTimes(2);
        expect(vi.mocked(notifyIfAway).mock.calls[1][1]).toContain('Proposal #4');
    });

    it('tells a member outside the roll nothing', () => {
        startSilenceNotices();
        myMember.set(detail(null));
        proposalsView.set(view([proposal(3)]));
        expect(notifyIfAway).not.toHaveBeenCalled();
        myMember.set(detail(0));
        expect(notifyIfAway).not.toHaveBeenCalled();
    });

    it('tells nothing of a proposal the live roll no longer carries, or carries only at a tie', () => {
        startSilenceNotices();
        myMember.set(detail(2500));
        // Short of the bar (1000 of a live 2500), tied at it (1250), and enacted.
        proposalsView.set(
            view([
                proposal(3, { assented_seed: 1000 }),
                proposal(4, { assented_seed: 1250 }),
                proposal(5, { enacted: true }),
                proposal(6, { waits_from: undefined, takes_effect_at: undefined }),
            ]),
        );
        expect(notifyIfAway).not.toHaveBeenCalled();
        // Carried again: told.
        proposalsView.set(view([proposal(4, { assented_seed: 1251 })]));
        expect(notifyIfAway).toHaveBeenCalledOnce();
    });

    it('forgets a wait once it clears, so a wait that starts again is told with its own day', () => {
        startSilenceNotices();
        myMember.set(detail(2500));
        proposalsView.set(view([proposal(3)]));
        expect(notifyIfAway).toHaveBeenCalledOnce();
        // A seed member signed: the roll no longer carries it.
        proposalsView.set(view([proposal(3, { assented_seed: 900, waits_from: undefined, takes_effect_at: undefined })]));
        expect(notifyIfAway).toHaveBeenCalledOnce();
        // Carried by silence again, a day later.
        proposalsView.set(view([proposal(3, { waits_from: 430, takes_effect_at: 520 })]));
        expect(notifyIfAway).toHaveBeenCalledTimes(2);
    });

    it('does not re-announce after a restart, or while the member detail has not arrived', () => {
        startSilenceNotices();
        myMember.set(detail(2500));
        proposalsView.set(view([proposal(3)]));
        expect(notifyIfAway).toHaveBeenCalledOnce();
        stopSilenceNotices();
        resetSilenceForTests();
        startSilenceNotices();
        // The detail is not here yet after the restart: nothing is judged, nothing forgotten.
        myMember.set(null);
        proposalsView.set(view([proposal(3)]));
        myMember.set(detail(2500));
        expect(notifyIfAway).toHaveBeenCalledOnce();
    });
});
