/**
 * **A tap the app drops under another app's window is said, not silent.**
 *
 * On Android the page's view refuses a touch that arrives while another app
 * draws over the spot touched (`filterTouchesWhenObscured`), so an app the
 * member let draw over others cannot lay a translucent window over a Sign
 * button and have the member's tap land on it. The cost is that under any
 * overlay at all (a chat bubble, a screen filter) the app does not react,
 * which a member meets as a broken app. So the native side tells the page
 * when it drops a tap (an `edet-obscured` event on the window, from
 * `MainActivity.dispatchTouchEvent`), and the page says why, once in
 * `OBSCURED_NOTICE_MS` while it goes on.
 */
import { get } from 'svelte/store';
import { _ } from 'svelte-i18n';

import { errorStore } from '../common/errorStore';

/** The event the native side dispatches on the window for a dropped tap. */
export const OBSCURED_EVENT = 'edet-obscured';

/** How long one notice stands for the taps dropped after it. */
export const OBSCURED_NOTICE_MS = 30_000;

/** Listen for dropped taps and say why, at most once in `OBSCURED_NOTICE_MS`; returns the stop. */
export function startObscuredNotice(now: () => number = Date.now): () => void {
    if (typeof window === 'undefined') return () => {};
    let saidAt = -Infinity;
    const said = () => {
        const at = now();
        if (at - saidAt < OBSCURED_NOTICE_MS) return;
        saidAt = at;
        errorStore.pushError(
            get(_)('app.obscured', {
                default:
                    'Another app is drawing over edet, so your taps are ignored while it does. Close its bubble or screen filter to use edet.',
            }),
            'warning',
        );
    };
    window.addEventListener(OBSCURED_EVENT, said);
    return () => window.removeEventListener(OBSCURED_EVENT, said);
}
