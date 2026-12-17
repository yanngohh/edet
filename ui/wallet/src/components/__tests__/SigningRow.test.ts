/**
 * While a signature is made and sent, the buttons are replaced by a throbber:
 * a disabled button that stays put reads as a tap that did nothing.
 */
import { beforeAll, describe, expect, it } from 'vitest';
import { addMessages, init } from 'svelte-i18n';
import { render } from '@testing-library/svelte';
import SigningRowHost from './SigningRowHost.svelte';

beforeAll(() => {
    addMessages('en', {});
    init({ fallbackLocale: 'en', initialLocale: 'en' });
});

describe('SigningRow', () => {
    it('shows its buttons when idle', () => {
        const { container } = render(SigningRowHost, { props: { working: false } });
        expect(container.querySelectorAll('button').length).toBe(2);
        expect(container.querySelector('[role="status"]')).toBeNull();
    });

    it('replaces them with a throbber and "Signing…" while working', () => {
        const { container } = render(SigningRowHost, { props: { working: true } });
        expect(container.querySelectorAll('button').length).toBe(0);
        expect(container.querySelector('[role="status"]')?.textContent).toContain('Signing');
    });
});
