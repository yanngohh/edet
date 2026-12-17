/**
 * **Help lists every word once, and lands on the one it was asked for.** A
 * "see" line elsewhere sets `glossaryRequest` and opens Help
 * (`nav.ts::openGlossary`); the glossary marks that word and clears the
 * request, so the next visit to Help opens at its top.
 *
 * The words are listed alphabetically and a search narrows them; a request
 * for a word the search hides clears the search, so the word is there to land
 * on.
 *
 * Mutation that bites: leave the request set after showing it and the
 * second case finds it still set; key the entries by anything but
 * `glossaryAnchor` and the marked word is not found; keep the query on a
 * request and the hidden word is never shown.
 */
import { afterEach, beforeAll, describe, expect, it } from 'vitest';
import { addMessages, init } from 'svelte-i18n';
import { fireEvent, render, waitFor } from '@testing-library/svelte';
import { get } from 'svelte/store';

import Help from '../help/Help.svelte';
import { GLOSSARY, alphabetical, glossaryAnchor } from '../../lib/glossary';
import { glossaryRequest } from '../../lib/nav';
import en from '../../locales/en.json';

beforeAll(() => {
    addMessages('en', en);
    init({ fallbackLocale: 'en', initialLocale: 'en' });
});

afterEach(() => glossaryRequest.set(null));

describe('Help', () => {
    it('lists each word of the glossary once, with its definition, then the tour and the version', () => {
        const { container } = render(Help);
        const terms = [...container.querySelectorAll('dt')].map((d) => d.textContent?.trim());
        const term = (id: string) => (en as any).glossary[id].term as string;
        expect(terms).toEqual(alphabetical(GLOSSARY, term, 'en').map((e) => term(e.id)));
        expect(terms[0]).toBe('Acceptance rule');
        expect(container.querySelectorAll('dd').length).toBe(GLOSSARY.length);
        expect(container.textContent).toContain('Replay tour');
        // `__APP_VERSION__`, as `vitest.config.ts` defines it.
        expect(container.textContent).toContain('edet test');
    });

    it('marks the word it was opened at, and clears the request', async () => {
        glossaryRequest.set('stake');
        const { container } = render(Help);
        await waitFor(() => expect(container.querySelector(`#${glossaryAnchor('stake')}`)?.classList.contains('shown')).toBe(true));
        expect(get(glossaryRequest)).toBeNull();
        expect(container.querySelectorAll('.entry.shown').length).toBe(1);
    });

    it('narrows the words to a search, and says when none matches', async () => {
        const { container } = render(Help);
        const field = container.querySelector('input[type=search]') as HTMLInputElement;
        await fireEvent.input(field, { target: { value: 'seed' } });
        const terms = [...container.querySelectorAll('dt')].map((d) => d.textContent?.trim());
        expect(terms.slice(0, 2)).toEqual(['Seed', 'Seed member']);
        expect(terms.length).toBeLessThan(GLOSSARY.length);
        await fireEvent.input(field, { target: { value: 'zzz' } });
        expect(container.querySelectorAll('dt').length).toBe(0);
        expect(container.textContent).toContain('No word matches “zzz”.');
    });

    it('clears a search that hides the word it is asked for', async () => {
        const { container } = render(Help);
        const field = container.querySelector('input[type=search]') as HTMLInputElement;
        await fireEvent.input(field, { target: { value: 'corridor' } });
        expect(container.querySelector(`#${glossaryAnchor('stake')}`)).toBeNull();
        glossaryRequest.set('stake');
        await waitFor(() => expect(container.querySelector(`#${glossaryAnchor('stake')}`)?.classList.contains('shown')).toBe(true));
        expect(field.value).toBe('');
        expect(container.querySelectorAll('dt').length).toBe(GLOSSARY.length);
    });
});
