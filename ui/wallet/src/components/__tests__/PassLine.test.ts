/**
 * **The buy form's one line on the pass** (`components/PassLine.svelte`):
 * how far a held pass reaches, or, with none still good, the reason in the
 * member's words — each refusal the validators give, a pass that has ended,
 * none read yet — and, where the member can do something, what.
 *
 * Mutations that bite: show one sentence for every reason; drop the date a
 * pass that ended was good until; say the reach in minor units.
 */
import { beforeAll, describe, expect, it } from 'vitest';
import { addMessages, init } from 'svelte-i18n';
import { render } from '@testing-library/svelte';
import { get } from 'svelte/store';

import en from '../../locales/en.json';

import PassLine from '../PassLine.svelte';
import { epochDate } from '../../lib/epoch';
import { networkView } from '../../lib/node';
import type { BuyerPlan, NoPass, Pass } from '../../lib/pass';

beforeAll(() => {
    addMessages('en', en as never);
    init({ fallbackLocale: 'en', initialLocale: 'en' });
    networkView.set({ chain_id: 'edet-test', epoch: 100, epoch_secs: 86_400 } as never);
});

const PASS: Pass = { chainId: 'edet-test', member: 1, keys: ['11'.repeat(32)], readEpoch: 99, goodUntil: 102, top: 0, ceiling: 5_000 };
const plan = (over: Partial<BuyerPlan>): BuyerPlan => ({
    pass: null,
    shown: null,
    position: 0,
    room: 0,
    passEpoch: 100,
    coverUntil: null,
    noPass: 'unread',
    endedOn: null,
    ...over,
});
const shown = (p: BuyerPlan) => render(PassLine, { props: { plan: p } }).container.textContent?.trim() ?? '';

describe('the pass line', () => {
    it('says when a held pass was read, until when it is good, and how far it still reaches', () => {
        const date = get(epochDate);
        expect(shown(plan({ pass: PASS, room: 3_250, noPass: null, coverUntil: 106 }))).toContain(
            `Your pass, read on ${date(99)}, is good until ${date(102)}. Up to 32.50 more of what you buy with no node answering can be covered.`,
        );
    });

    it('says each reason there is no pass in its own words', () => {
        const said = (noPass: NoPass) => shown(plan({ noPass }));
        const reasons: [NoPass, string][] = [
            ['unread', 'You hold no pass yet: this device reads one by itself while a node answers.'],
            ['not-active', 'The validators give no pass while your account is not active.'],
            ['leaving', 'The validators give no pass while you are leaving the community; Stay, in Settings, calls leaving off.'],
            ['empty', 'The validators give no pass while your account holds nothing and waits to be retired'],
            ['rotation', 'The validators give no pass while a key rotation is pending for your account.'],
            ['keys', 'The validators cannot name in a pass the keys your account signs with.'],
            ['unanswered', 'Too few validators answered with the same pass the last time this device asked'],
        ];
        for (const [noPass, text] of reasons) expect(said(noPass), noPass).toContain(text);
    });

    it('dates a pass that ended by the last day it was good', () => {
        expect(shown(plan({ noPass: 'ended', endedOn: PASS.goodUntil }))).toContain(
            `Your pass was good until ${get(epochDate)(102)}, and no node has answered since to read another.`,
        );
    });
});
