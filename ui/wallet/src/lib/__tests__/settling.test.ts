import { afterEach, describe, expect, it, vi } from 'vitest';
import { get } from 'svelte/store';
import { createSettling } from '../settling';

afterEach(() => vi.useRealTimers());

describe('settling', () => {
    it('holds a request until the list stops naming it', () => {
        const s = createSettling();
        s.add('a');
        s.prune(['a', 'b']);
        expect(get(s).has('a')).toBe(true);
        s.prune(['b']);
        expect(get(s).has('a')).toBe(false);
    });

    it('lets go after the timeout even if the list never changes', () => {
        vi.useFakeTimers();
        const s = createSettling(1000);
        s.add('a');
        s.prune(['a']);
        vi.advanceTimersByTime(999);
        expect(get(s).has('a')).toBe(true);
        vi.advanceTimersByTime(2);
        expect(get(s).has('a')).toBe(false);
    });

    it('tracks several requests independently', () => {
        const s = createSettling();
        s.add('a');
        s.add('b');
        s.prune(['b']);
        expect([...get(s)]).toEqual(['b']);
    });
});
