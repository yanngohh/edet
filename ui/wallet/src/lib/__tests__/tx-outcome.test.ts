/**
 * `/tx/outcome/:hash` surfaces a commit-time apply failure (H4) that a
 * queued response alone can't show. These tests exercise the typed client
 * and the toast-on-rejection helper against a mocked transport (no live
 * node in this environment).
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { get } from 'svelte/store';
import { init, register } from 'svelte-i18n';

vi.mock('../node', async () => {
    const { writable } = await import('svelte/store');
    return { activeBase: writable('http://node.test'), networkView: writable(null), myMember: writable(null), nodeUp: writable(true) };
});

import * as api from '../api';
import { outcomeOf, stopWatchingOutcomes, watchOutcome } from '../submit';
import { errorStore } from '../../common/errorStore';

const jsonResponse = (body: unknown) => ({ ok: true, json: async () => body }) as Response;

register('en', () => Promise.resolve({}));
init({ fallbackLocale: 'en', initialLocale: 'en' });

beforeEach(() => {
    vi.restoreAllMocks();
    errorStore.clearErrors();
});

describe('api.txOutcome', () => {
    it('parses each status the node can report', async () => {
        const fetchMock = vi.fn().mockResolvedValue(jsonResponse({ status: 'ok' }));
        vi.stubGlobal('fetch', fetchMock);

        const out = await api.txOutcome('http://node.test', 'ab'.repeat(32));
        expect(out).toEqual({ status: 'ok' });
        // Goes through the shared `read()` path now (so it carries a viewer
        // credential like every other read, and asks to be signed like every
        // other read — `api/party.ts::nonceHeader`), hence the options argument.
        expect(fetchMock).toHaveBeenCalledWith('http://node.test/tx/outcome/' + 'ab'.repeat(32), {
            headers: { 'x-edet-attest-nonce': expect.stringMatching(/^[0-9a-f]{32}$/) },
            signal: expect.any(AbortSignal),
        });
    });

    it('carries the ET code through on rejection', async () => {
        vi.stubGlobal('fetch', vi.fn().mockResolvedValue(jsonResponse({ status: 'rejected', code: 'ET-CTR-007' })));
        const out = await api.txOutcome('http://node.test', 'cd'.repeat(32));
        expect(out).toEqual({ status: 'rejected', code: 'ET-CTR-007' });
    });

    it('throws on a non-OK response', async () => {
        vi.stubGlobal('fetch', vi.fn().mockResolvedValue({ ok: false, status: 500 }));
        await expect(api.txOutcome('http://node.test', 'ab'.repeat(32))).rejects.toThrow();
    });
});

describe('a node that takes the connection and never answers', () => {
    // A transport that never settles and heeds no abort, the worst case.
    beforeEach(() => {
        vi.useFakeTimers();
        vi.stubGlobal('fetch', vi.fn(() => new Promise<Response>(() => {})));
    });
    afterEach(() => vi.useRealTimers());

    it('rejects the read of an outcome at its deadline', async () => {
        const read = api.txOutcome('http://node.test', 'ab'.repeat(32));
        const seen = read.then(
            () => 'answered',
            () => 'rejected',
        );
        await vi.advanceTimersByTimeAsync(api.OUTCOME_TIMEOUT_MS);
        expect(await seen).toBe('rejected');
    });

    // The acceptance rule awaits these inside its one sweep: unbounded, a
    // node that takes the connection held the rule for the life of the page.
    it('rejects a decline on the pending pool at its deadline', async () => {
        const sent = api.pendingDecline('http://node.test', { digest: 'ab'.repeat(32), signer: 'cd'.repeat(32) as any, signature: [] });
        const seen = sent.then(
            () => 'answered',
            () => 'rejected',
        );
        await vi.advanceTimersByTimeAsync(api.POOL_POST_TIMEOUT_MS);
        expect(await seen).toBe('rejected');
    });

    it('is silence to outcomeOf: no word, not a hang', async () => {
        const asked = outcomeOf('ab'.repeat(32));
        await vi.advanceTimersByTimeAsync(api.OUTCOME_TIMEOUT_MS);
        expect(await asked).toBeNull();
    });
});

describe('submit.watchOutcome', () => {
    it('toasts the rejection message once the node reports commit-time failure', async () => {
        vi.stubGlobal(
            'fetch',
            vi.fn().mockResolvedValue(jsonResponse({ status: 'rejected', code: 'ET-CTR-007' })),
        );
        await watchOutcome('ab'.repeat(32), 1, 0);
        const errors = get(errorStore);
        expect(errors).toHaveLength(1);
        expect(errors[0].message).toContain('ET-CTR-007');
    });

    it('stays silent when the outcome is ok', async () => {
        vi.stubGlobal('fetch', vi.fn().mockResolvedValue(jsonResponse({ status: 'ok' })));
        await watchOutcome('ab'.repeat(32), 1, 0);
        expect(get(errorStore)).toHaveLength(0);
    });

    it('stays silent (does not false-alarm) on transport failure', async () => {
        vi.stubGlobal('fetch', vi.fn().mockRejectedValue(new Error('network down')));
        await watchOutcome('ab'.repeat(32), 1, 0);
        expect(get(errorStore)).toHaveLength(0);
    });

    // Every caller starts the watcher without waiting on it, so a throw is an
    // unhandled rejection. Mutation that bites: drop the `!out` guard and the
    // outer `catch`; the answer below rejects the watcher.
    it('never rejects, whatever the node answers', async () => {
        vi.stubGlobal('fetch', vi.fn().mockResolvedValue(jsonResponse(undefined)));
        await expect(watchOutcome('ab'.repeat(32), 3, 0)).resolves.toBeUndefined();
        expect(get(errorStore)).toHaveLength(0);
    });
});

/**
 * **A watcher outlives the call that started it, so it can be stopped.** A
 * completed request and a submission start one without waiting on it; it
 * polls on a timer, and a test that has returned left it reading the next
 * test's mocks — a reset mock answers `undefined`, and the read threw where
 * nobody waited.
 */
describe('a stopped watcher', () => {
    afterEach(() => {
        stopWatchingOutcomes();
        vi.useRealTimers();
    });

    // Mutation that bites: make `pause` ignore the signal and drop the abort
    // check from the loop; the watcher asks again after its pause.
    it('asks nothing more once stopped', async () => {
        vi.useFakeTimers();
        const fetchMock = vi.fn().mockResolvedValue(jsonResponse({ status: 'pending' }));
        vi.stubGlobal('fetch', fetchMock);
        const watching = watchOutcome('ab'.repeat(32), 10, 500);
        await vi.advanceTimersByTimeAsync(0);
        expect(fetchMock).toHaveBeenCalledTimes(1);
        stopWatchingOutcomes();
        await vi.advanceTimersByTimeAsync(10 * 500);
        await expect(watching).resolves.toBeUndefined();
        expect(fetchMock).toHaveBeenCalledTimes(1);
    });

    // Mutation that bites: drop `own.signal.aborted` from the check after the
    // read; the refusal that lands after the stop is toasted.
    it('reads nothing that lands after it was stopped, a refusal or a failure', async () => {
        const answers: Array<(r: Response) => void> = [];
        const failures: Array<(e: Error) => void> = [];
        vi.stubGlobal(
            'fetch',
            vi.fn(
                () =>
                    new Promise<Response>((resolve, reject) => {
                        answers.push(resolve);
                        failures.push(reject);
                    }),
            ),
        );
        const byStop = watchOutcome('ab'.repeat(32), 10, 0);
        const controller = new AbortController();
        const bySignal = watchOutcome('cd'.repeat(32), 10, 0, controller.signal);
        stopWatchingOutcomes();
        controller.abort();
        answers[0](jsonResponse({ status: 'rejected', code: 'ET-CTR-007' }));
        failures[1](new Error('network down'));
        await expect(byStop).resolves.toBeUndefined();
        await expect(bySignal).resolves.toBeUndefined();
        expect(get(errorStore)).toHaveLength(0);
    });

    it('asks nothing at all under a signal already aborted', async () => {
        const fetchMock = vi.fn().mockResolvedValue(jsonResponse({ status: 'pending' }));
        vi.stubGlobal('fetch', fetchMock);
        const controller = new AbortController();
        controller.abort();
        await watchOutcome('ab'.repeat(32), 10, 0, controller.signal);
        expect(fetchMock).not.toHaveBeenCalled();
    });
});
