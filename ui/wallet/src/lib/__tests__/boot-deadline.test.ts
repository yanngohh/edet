/**
 * **The first screen is not held by a node that takes the connection and
 * never answers.** A node paused mid-run accepts the connection and says
 * nothing; the identity check the boot waits on read it with no deadline, and
 * the app stayed on a bare spinner, with no shell and no ribbon, for as long
 * as the node was silent.
 *
 * The reads the check makes are bounded (`READ_TIMEOUT_MS`): `/network`
 * outside the poll (`primeViewerChain`) and `/whois` with a deadline. The
 * boot waits on the whole check at most `BOOT_CHECK_MS` (`App.svelte`, which
 * no test renders: that line is held here as it is written).
 *
 * Mutations that bite: drop the deadline from `readPublic` or from `whois`
 * (the read never settles); await the check in the boot with no deadline.
 */
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { get } from 'svelte/store';

import * as api from '../api';
import { activeBase, primeViewerChain } from '../node';
import { viewerChain } from '../viewer';
import { READ_TIMEOUT_MS } from '../vouch';

const SILENT = () => new Promise<Response>(() => {});

beforeEach(() => {
    vi.useFakeTimers();
    vi.stubGlobal('fetch', vi.fn(SILENT));
});

afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
});

/** Settles `p` within `ms` of fake time, or says it did not. */
async function within<T>(p: Promise<T>, ms: number): Promise<{ settled: boolean; error?: unknown }> {
    let out: { settled: boolean; error?: unknown } = { settled: false };
    p.then(
        () => (out = { settled: true }),
        (error) => (out = { settled: true, error }),
    );
    await vi.advanceTimersByTimeAsync(ms);
    return out;
}

describe('reads the boot check makes', () => {
    it('a public read with a deadline gives up at it', async () => {
        const r = await within(api.network('http://silent.invalid', 1_000), 1_001);
        expect(r.settled).toBe(true);
        expect(String(r.error)).toContain('/network: no answer in 1000 ms');
    });

    it('a public read with no deadline is as it was', async () => {
        const r = await within(api.network('http://silent.invalid'), 60_000);
        expect(r.settled).toBe(false);
    });

    it('a whois with a deadline gives up at it', async () => {
        const r = await within(api.whois('http://silent.invalid', 'ab'.repeat(32), undefined, 2_000), 2_001);
        expect(r.settled).toBe(true);
        expect(String(r.error)).toContain('no answer in 2000 ms');
    });

    it('priming the chain outside the poll returns within the read deadline, with the chain it had', async () => {
        expect(get(activeBase)).not.toBe('');
        viewerChain.set('edet-kept');
        const p = primeViewerChain();
        const r = await within(p, READ_TIMEOUT_MS + 1);
        expect(r.settled).toBe(true);
        await expect(p).resolves.toBe('edet-kept');
    });
});

describe('the boot', () => {
    it('waits on the identity check with a deadline, and every read in it carries one', () => {
        const app = readFileSync(join(dirname(fileURLToPath(import.meta.url)), '..', '..', 'App.svelte'), 'utf8');
        const boot = app.slice(app.indexOf('async function boot()'), app.indexOf('booted = true;', app.indexOf('async function boot()')));
        expect(boot).toMatch(/await withTimeout\(validateActor\(\), BOOT_CHECK_MS, [^)]*\)\.catch\(/);
        expect(boot).not.toMatch(/await validateActor\(\)/);
        expect(app).toMatch(/const BOOT_CHECK_MS = \d/);
        expect(app).toMatch(/api\.whois\(get\(activeBase\), keyHex, proof, READ_TIMEOUT_MS\)/);
    });
});
