/**
 * **A word is pointed at from inside an opened explanation, and nowhere
 * else.** `StatCard` and `Explain` take a glossary `term`; their resting state
 * is what it was without one, and opening them adds ONE line that opens Help
 * at that word (`nav.ts::openGlossary`).
 *
 * Mutation that bites: render the line outside `showHelp` in `StatCard`, or
 * outside the open fold in `Explain`, and the resting-state case finds it;
 * drop `glossaryRequest.set` from `openGlossary` and the click case finds no
 * word asked for.
 */
import { afterEach, beforeAll, describe, expect, it } from 'vitest';
import { addMessages, init } from 'svelte-i18n';
import { fireEvent, render } from '@testing-library/svelte';
import { get } from 'svelte/store';

import StatCard from '../StatCard.svelte';
import ExplainHost from './ExplainHost.svelte';
import { glossaryRequest, SECTION, sectionRequest } from '../../lib/nav';
import en from '../../locales/en.json';

const LINE = 'See “Capacity” in the Glossary';

beforeAll(() => {
    addMessages('en', en);
    init({ fallbackLocale: 'en', initialLocale: 'en' });
});

afterEach(() => {
    glossaryRequest.set(null);
    sectionRequest.set(null);
});

describe('a glossary line', () => {
    it('is not in a card at rest, and is one line once its help is open', async () => {
        const { container } = render(StatCard, { props: { label: 'Capacity', value: '10.00', help: 'How much more.', term: 'capacity' } });
        expect(container.textContent).not.toContain(LINE);
        await fireEvent.click(container.querySelector('button.help-btn')!);
        expect(container.textContent?.split(LINE).length).toBe(2);
    });

    it('is not in a folded explanation, and is one line once it opens', async () => {
        const { container } = render(ExplainHost, { props: { term: 'capacity' } });
        expect(container.textContent).not.toContain(LINE);
        await fireEvent.click(container.querySelector('button.row')!);
        expect(container.textContent?.split(LINE).length).toBe(2);
    });

    it('opens Help at its word', async () => {
        const { container, getByText } = render(StatCard, {
            props: { label: 'Capacity', value: '10.00', help: 'How much more.', term: 'capacity' },
        });
        await fireEvent.click(container.querySelector('button.help-btn')!);
        await fireEvent.click(getByText(LINE));
        expect(get(glossaryRequest)).toBe('capacity');
        expect(get(sectionRequest)).toBe(SECTION.help);
    });

    it('is absent where no word is named', async () => {
        const { container } = render(StatCard, { props: { label: 'Capacity', value: '10.00', help: 'How much more.' } });
        await fireEvent.click(container.querySelector('button.help-btn')!);
        expect(container.textContent).not.toContain('in the Glossary');
    });
});
