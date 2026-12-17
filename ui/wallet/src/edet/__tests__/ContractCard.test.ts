/**
 * **A leg the levy is lending reads as one**, on the row where it is listed:
 * past its date it is lent a slice each day over the term after it, so part
 * of it is owed back to the members who lent it and the rest is still owed
 * to the community. Read by its parts it was "partly covered", with an IOU to
 * its own debtor beside it.
 *
 * Mutation that bites: drop the `lending` branch from `ContractCard.svelte`
 * (or from `due.ts::owedToWhom`); the row reads "partly covered" and "IOU to".
 */
import { beforeAll, describe, expect, it, vi } from 'vitest';
import { addMessages, init } from 'svelte-i18n';
import { render } from '@testing-library/svelte';

vi.mock('../../lib/actors', async (orig) => {
    const { writable } = await import('svelte/store');
    return {
        ...(await orig<typeof import('../../lib/actors')>()),
        currentActorId: writable<number | null>(1),
    };
});

import ContractCard from '../contracts/ContractCard.svelte';
import ExtendTerms from '../../components/ExtendTerms.svelte';
import type { ContractView } from '../../lib/api';

beforeAll(() => {
    addMessages('en', {});
    init({ fallbackLocale: 'en', initialLocale: 'en' });
});

const leg = (over: Partial<ContractView> = {}): ContractView => ({
    id: 7,
    debtor: 1,
    creditor: 1,
    outstanding: 40,
    original: 40,
    status: 'expired',
    maturity_epoch: 20,
    created_epoch: 0,
    accepted_epoch: 0,
    owed: 'community',
    community_part: 25,
    creditor_part: 15,
    lent: 15,
    in_kind: 0,
    covered: false,
    uncovered: 40,
    ...over,
});

describe('a leg on its row', () => {
    it('reads what is owed back to members beside what is still owed to the community, once partly lent', () => {
        const { container } = render(ContractCard, { props: { contract: leg() } });
        const text = container.textContent ?? '';
        expect(text).toContain('partly owed back to members');
        expect(text).toContain('15.00 owed back to members, 25.00 still owed to the community');
        expect(text).not.toContain('partly covered');
        expect(text).not.toContain('IOU to');
    });

    it('reads as owed back to members once lent whole, and as owed to the community before any of it is lent', () => {
        const whole = render(ContractCard, { props: { contract: leg({ owed: 'levy', community_part: 0, creditor_part: 40, lent: 40 }) } });
        expect(whole.container.textContent).toContain('owed back to members');
        expect(whole.container.textContent).not.toContain('partly owed back');
        const term = render(ContractCard, {
            props: { contract: leg({ status: 'active', community_part: 40, creditor_part: 0, lent: 0, maturity_epoch: 400 }) },
        });
        expect(term.container.textContent).toContain('to the community');
        expect(term.container.textContent).not.toContain('owed back');
    });
});

/**
 * **A covered row carries no charge**: the debtor owes the community the
 * cover and the creditor was paid it whole, so the card names the cover and
 * nothing paid for it, from either side.
 *
 * Mutation that bites: render a line about a charge on the cover or the
 * reserve on a covered purchase's row, and a case below fails.
 */
describe('a covered row, on its card', () => {
    const covered = (over: Partial<ContractView> = {}): ContractView => ({
        id: 9,
        debtor: 2,
        creditor: 1,
        outstanding: 100,
        original: 100,
        status: 'active',
        maturity_epoch: 400,
        created_epoch: 0,
        accepted_epoch: 0,
        owed: 'purchase',
        community_part: 100,
        creditor_part: 0,
        in_kind: 0,
        covered: true,
        uncovered: 0,
        ...over,
    });

    it('names no charge on the cover to its creditor or its debtor', () => {
        for (const contract of [covered(), covered({ debtor: 1, creditor: 2 })]) {
            const text = render(ContractCard, { props: { contract } }).container.textContent ?? '';
            for (const w of ['fee', 'reserve', 'paid 0.50']) expect(text).not.toContain(w);
        }
    });
});

/**
 * **A row carried over reads as one**, to its holder and to its debtor: a
 * piece of a covered purchase that fell due unpaid, owed to the member whose
 * negative debt paid the community for it (`sale::carry`). Read by its parts it
 * was an "IOU", which says nobody else stands behind it, where the seed still
 * does and the holder never sold anything to the debtor.
 *
 * Mutation that bites: drop the `carried` branch from `ContractCard.svelte`
 * (or from `due.ts::owedToWhom`); the row reads "IOU".
 */
describe('a row carried over, on its card', () => {
    const carried = (over: Partial<ContractView> = {}): ContractView => ({
        id: 11,
        debtor: 2,
        creditor: 1,
        outstanding: 100,
        original: 100,
        status: 'active',
        maturity_epoch: 400,
        created_epoch: 0,
        accepted_epoch: 0,
        owed: 'creditor',
        community_part: 0,
        creditor_part: 100,
        in_kind: 100,
        covered: true,
        uncovered: 0,
        ...over,
    });

    it('says it is carried over, to the member holding it and to its debtor, and never an IOU', () => {
        for (const contract of [carried(), carried({ debtor: 1, creditor: 2 })]) {
            const text = render(ContractCard, { props: { contract } }).container.textContent ?? '';
            expect(text).toContain('carried over');
            expect(text).not.toContain('IOU');
        }
    });

    /**
     * Its explanation is told to its holder as its own: "the member holding it
     * now" read as somebody else to the member that is. Mutation that bites:
     * drop the holder's branch; the holder reads the third person.
     */
    it('explains it to its holder in the second person, and to its debtor in the third', () => {
        const titleOf = (contract: ContractView) =>
            render(ContractCard, { props: { contract } }).container.querySelector('button.pill')?.getAttribute('title') ?? '';
        const holder = titleOf(carried());
        expect(holder).toContain('from your negative debt past its date');
        expect(holder).toContain('the community pays you back');
        expect(holder).not.toContain('the member holding it now');
        const debtor = titleOf(carried({ debtor: 1, creditor: 2 }));
        expect(debtor).toContain('the member holding it now');
        expect(debtor).not.toContain('your negative debt');
    });
});

/**
 * **A share of a default names the community as the party owed**: its row
 * names its seed member on both sides, and its header read "you → you". In
 * its term and partly lent it is owed to the community; lent whole (`levy`)
 * it is owed back to the members who lent it, and keeps its two names. The
 * extension card draws the parties the same way.
 *
 * Mutation that bites: drop the `legOwedToCommunity` branch from
 * `ContractCard.svelte` (the leg reads "you → you") or from
 * `ExtendTerms.svelte` (the extension does).
 */
describe('the parties of a share of a default', () => {
    const squash = (el: Element | null | undefined) => el?.textContent?.replace(/\s+/g, ' ').trim();
    const head = (contract: ContractView) => squash(render(ContractCard, { props: { contract } }).container.querySelector('.contract-parties'));
    const inTerm = () => leg({ status: 'active', community_part: 40, creditor_part: 0, lent: 0, maturity_epoch: 400 });

    it('read the member and the community, in its term and partly lent', () => {
        expect(head(inTerm())).toBe('you arrow_forward groups the community');
        expect(head(leg())).toBe('you arrow_forward groups the community');
    });

    it('keep their two names on a row owed back to members, and on any other row', () => {
        expect(head(leg({ owed: 'levy', community_part: 0, creditor_part: 40, lent: 40 }))).toBe('you arrow_forward you');
        const iou = leg({ creditor: 2, owed: 'creditor', status: 'active', community_part: 0, creditor_part: 40, lent: 0 });
        expect(head(iou)).not.toContain('the community');
    });

    it('read the same where an extension draws them', () => {
        expect(squash(render(ExtendTerms, { props: { contract: inTerm() } }).container.querySelector('.parties'))).toBe(
            'you arrow_forward groups the community',
        );
    });
});
