/**
 * **A proposal that waits on silence says what stops the wait to a seed
 * member**, on its card: it takes effect on the day unless a seed member
 * signs, and any signature counts the signer's vote again. A member outside
 * the roll is told only why it passes. A tie is not carried, so a proposal at
 * the bar says nothing of waiting; the stake fraction is explained under the
 * dial it moves.
 *
 * Mutations that bite: read the wait without the strict bar (the tied card
 * says it waits); show the seed sentence to everybody (the non-member case);
 * drop the stake fraction's note.
 */
import { beforeAll, beforeEach, describe, expect, it } from 'vitest';
import { addMessages, init } from 'svelte-i18n';
import { fireEvent, render } from '@testing-library/svelte';

import Governance from '../governance/Governance.svelte';
import { currentActorId } from '../../lib/actors';
import { myMember, networkView, paramsView, proposalsView } from '../../lib/node';
import type { MemberDetail, ProposalView } from '../../lib/api';
import en from '../../locales/en.json';

const SEED_LINE = 'unless a seed member signs: any signature counts the signer';
const PLAIN_LINE = "It passes only because some seed members' votes have lapsed";

const proposal = (over: Partial<ProposalView> = {}): ProposalView =>
    ({
        id: 3,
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

const detail = (declared: number | null): MemberDetail =>
    ({
        id: 4,
        status: 'active',
        owes: [],
        owed: [],
        ...(declared === null ? {} : { seed: { declared, committed: 0, live: declared, vote_lapses_at: 900 } }),
    }) as unknown as MemberDetail;

const view = (proposals: ProposalView[]) => ({ proposals, external_seed: 2500, theta_adopt: 0.5 }) as any;

beforeAll(() => {
    addMessages('en', en as any);
    init({ fallbackLocale: 'en', initialLocale: 'en' });
});

beforeEach(() => {
    currentActorId.set(4);
    networkView.set({ epoch: 420, dust: 0.01, epoch_secs: 86400, min_maturity_epochs: 30 } as any);
    paramsView.set({
        governed: [
            { key: 'RiskK', value: 0.75, min: 0.25, max: 5, last_amend_epoch: null },
            { key: 'StakeFraction', value: 0.5, min: 0.0625, max: 1, last_amend_epoch: null },
        ],
    } as any);
    proposalsView.set(view([proposal()]));
    myMember.set(detail(2500));
});

describe('Governance, a proposal that waits on silence', () => {
    it('tells a seed member what stops the wait', () => {
        const text = render(Governance).container.textContent ?? '';
        expect(text).toContain(SEED_LINE);
        expect(text).not.toContain(PLAIN_LINE);
    });

    it('tells a member outside the roll why it passes', () => {
        myMember.set(detail(null));
        const text = render(Governance).container.textContent ?? '';
        expect(text).toContain(PLAIN_LINE);
        expect(text).not.toContain(SEED_LINE);
    });

    it('says nothing of waiting at a tie with the bar', () => {
        proposalsView.set(view([proposal({ assented_seed: 1250 })]));
        const text = render(Governance).container.textContent ?? '';
        expect(text).not.toContain(SEED_LINE);
        expect(text).not.toContain(PLAIN_LINE);
        // The card says what the bar is: more than.
        expect(text).toContain('1,250.00 of the seed, more than 1,250.00 needed');
    });
});

describe('Governance, the stake fraction', () => {
    const STAKE_NOTE = 'what a seed reaches through any one payee is at most this share of it';

    it('is explained under the dial, with its step, and only there', async () => {
        const { container, getByText } = render(Governance);
        await fireEvent.click(getByText('New proposal'));
        expect(container.textContent).not.toContain(STAKE_NOTE);
        await fireEvent.change(container.querySelectorAll('select')[1], { target: { value: 'StakeFraction' } });
        const text = container.textContent ?? '';
        expect(text).toContain(STAKE_NOTE);
        // One enactment moves it a factor of two inside (1/16, 1).
        expect(text).toContain('Current value: 0.500');
        expect(text).toContain('One enactment moves it to between 0.250 and 1.000.');
    });
});
