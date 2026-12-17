/**
 * **A tap dropped under another app's window is said once, then again only
 * after the notice has stood its time.** The Android shell drops a touch
 * that arrives while another app draws over the spot, and tells the page
 * (`edet-obscured`); without a word the member meets an app that does not
 * react.
 *
 * Mutations that bite: drop the listener (nothing is said), or the window
 * (every dropped tap is a notice).
 */
import { beforeAll, beforeEach, describe, expect, it } from 'vitest';
import { addMessages, init } from 'svelte-i18n';
import { get } from 'svelte/store';

import { errorStore } from '../../common/errorStore';
import { OBSCURED_EVENT, OBSCURED_NOTICE_MS, startObscuredNotice } from '../obscured';
import en from '../../locales/en.json';

const NOTICE = 'Another app is drawing over edet, so your taps are ignored while it does. Close its bubble or screen filter to use edet.';

beforeAll(() => {
    addMessages('en', en as any);
    init({ fallbackLocale: 'en', initialLocale: 'en' });
});

beforeEach(() => errorStore.clearErrors());

const said = () => get(errorStore).filter((e) => e.message === NOTICE);

describe('a tap dropped under another app’s window', () => {
    it('is said once a window, as a warning, and not after the listener stops', () => {
        let now = 1_000_000;
        const stop = startObscuredNotice(() => now);
        expect(said()).toHaveLength(0);
        window.dispatchEvent(new Event(OBSCURED_EVENT));
        expect(said()).toHaveLength(1);
        expect(said()[0].type).toBe('warning');
        now += 1_000;
        window.dispatchEvent(new Event(OBSCURED_EVENT));
        window.dispatchEvent(new Event(OBSCURED_EVENT));
        expect(said()).toHaveLength(1);
        now += OBSCURED_NOTICE_MS;
        window.dispatchEvent(new Event(OBSCURED_EVENT));
        expect(said()).toHaveLength(2);
        stop();
        now += OBSCURED_NOTICE_MS;
        window.dispatchEvent(new Event(OBSCURED_EVENT));
        expect(said()).toHaveLength(2);
    });
});
