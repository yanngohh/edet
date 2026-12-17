import { writable } from 'svelte/store';
import type { Party } from '../../lib/api';

/** What the stubbed address input has resolved to. */
export const stubAnswer = writable<{ value: number | null; party: Party | null; confirmed: boolean }>({
    value: null,
    party: null,
    confirmed: false,
});
