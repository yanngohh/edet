/**
 * **The node on this computer**: where its section is listed, and what the
 * screen says it is doing.
 *
 * The section is listed in one place only: the desktop app that can watch a
 * service (Linux), once a node is set up there. A browser has no service to
 * read, a phone runs no validator, and a desktop that names no node has
 * nothing to show; and a node that is stopped is still listed, so its
 * operator sees it stopped.
 *
 * Each status is read from one source, and each probe below changes that
 * source alone: systemd's word for stopped, restarting, stopping and starting;
 * the node's `/health` (or its metrics page) for halted; the time since its
 * last block for stalled, worded as that time and nothing more.
 *
 * Mutations that bite: list the section with no node set up (`config !==
 * null` dropped); call a SIGTERM an error (`endedOf`'s 15); read a halt off
 * a 200; date the last block by the reading instead of `status.json`
 * (`lastBlockSecs`: no stall is ever seen); compare heights across chains
 * (`behindBy`'s chain test).
 */
import { afterEach, describe, expect, it, vi } from 'vitest';
import { get } from 'svelte/store';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));

import { invoke } from '@tauri-apps/api/core';
import {
    BEHIND_BLOCKS,
    PACE_MIN_SECS,
    STALL_SECS,
    addSample,
    behindBy,
    canHostNode,
    lastBlockSecs,
    loadNodeHost,
    memoryOf,
    nextSeen,
    nodeHere,
    nodeHost,
    nodeHostSupported,
    nodeSectionShown,
    nodeState,
    paceOf,
    refusalOf,
    type NodeReading,
    type UnitState,
} from '../nodeHost';

const NOW = 1_800_000_000;

function unit(over: Partial<UnitState> = {}): UnitState {
    return {
        load: 'loaded',
        active: 'active',
        sub: 'running',
        main_pid: 4242,
        started_secs: NOW - 600,
        exited_secs: null,
        exit_code: '',
        exit_status: 0,
        result: 'success',
        ...over,
    };
}

function reading(over: Partial<NodeReading> = {}): NodeReading {
    return {
        now_secs: NOW,
        unit: unit(),
        unit_error: null,
        command: { home: '/var/lib/edet', client_port: 7001, metrics_port: 35200, halt_at: null },
        command_problem: null,
        health: { status: 200, halted_at_height: null, error: null, reason: null },
        metrics: { height: 120, tip_age_secs: 1, halted: false, peers: 3, round: 0, resident_bytes: 64 * 2 ** 20 },
        status: { height: 120, modified_secs: NOW - 1, chain_id: 'edet-dev' },
        protocol: 25,
        ...over,
    };
}

const stopped = (over: Partial<UnitState>) =>
    reading({ unit: unit({ active: 'inactive', sub: 'dead', main_pid: 0, exited_secs: NOW - 30, ...over }), health: null, metrics: null });

describe('the Node section', () => {
    const desktop = { tauri: true, android: false, supported: true };
    const config = { unit: 'edet-node.service', scope: 'system' as const };

    it('is listed on the desktop app that can watch a service, once a node is set up there', () => {
        expect(nodeSectionShown(desktop, config)).toBe(true);
        expect(canHostNode(desktop)).toBe(true);
    });

    it('is not listed on a desktop that names no node', () => {
        expect(nodeSectionShown(desktop, null)).toBe(false);
        // ...where Settings still offers to set one up.
        expect(canHostNode(desktop)).toBe(true);
    });

    it('is never listed, nor offered, in a browser, on Android, or where no service can be watched', () => {
        for (const env of [
            { tauri: false, android: false, supported: false },
            { tauri: true, android: true, supported: true },
            { tauri: true, android: false, supported: false },
        ]) {
            expect(nodeSectionShown(env, config)).toBe(false);
            expect(canHostNode(env)).toBe(false);
        }
    });

    describe('as this app loads it', () => {
        afterEach(() => {
            delete (window as any).__TAURI_INTERNALS__;
            nodeHostSupported.set(false);
            nodeHost.set(null);
            vi.mocked(invoke).mockReset();
        });

        it('asks nothing in a browser', async () => {
            await loadNodeHost();
            expect(invoke).not.toHaveBeenCalled();
            expect(get(nodeHere)).toBe(false);
        });

        it('lists the section once the desktop app names a node, and not before', async () => {
            (window as any).__TAURI_INTERNALS__ = {};
            vi.mocked(invoke).mockImplementation(async (cmd: string) => (cmd === 'node_supported' ? true : null));
            await loadNodeHost();
            expect(get(nodeHostSupported)).toBe(true);
            expect(get(nodeHere)).toBe(false);

            vi.mocked(invoke).mockImplementation(async (cmd: string) => (cmd === 'node_supported' ? true : config));
            await loadNodeHost();
            expect(get(nodeHere)).toBe(true);
        });

        it('offers nothing where the Rust side cannot watch a service', async () => {
            (window as any).__TAURI_INTERNALS__ = {};
            vi.mocked(invoke).mockImplementation(async (cmd: string) => (cmd === 'node_supported' ? false : config));
            await loadNodeHost();
            expect(get(nodeHostSupported)).toBe(false);
            expect(get(nodeHere)).toBe(false);
            expect(invoke).not.toHaveBeenCalledWith('node_config');
        });
    });
});

describe('what the node is doing', () => {
    it('is committing while its last block is recent', () => {
        expect(nodeState(reading(), null)).toEqual({ kind: 'committing', height: 120 });
    });

    it('is stalled once no block came for more than STALL_SECS, by status.json, and says for how long', () => {
        const quiet = STALL_SECS + 7;
        const r = reading({ status: { height: 120, modified_secs: NOW - quiet, chain_id: 'edet-dev' } });
        expect(nodeState(r, null)).toEqual({ kind: 'stalled', height: 120, quietSecs: quiet });
        // Exactly STALL_SECS is not yet a stall.
        const edge = reading({ status: { height: 120, modified_secs: NOW - STALL_SECS, chain_id: 'edet-dev' } });
        expect(nodeState(edge, null).kind).toBe('committing');
    });

    it('dates the last block by when this app saw the height move, where there is no status.json', () => {
        const r = reading({ status: null });
        const first = nextSeen(null, { ...r, now_secs: NOW - 40, metrics: { ...r.metrics!, height: 119 } });
        expect(first).toEqual({ height: 119, sinceSecs: NOW - 40, moved: false });
        const seen = nextSeen(first, { ...r, now_secs: NOW - 30 });
        expect(seen).toEqual({ height: 120, sinceSecs: NOW - 30, moved: true });
        // The same height again keeps the sighting...
        expect(nextSeen(seen, r)).toBe(seen);
        expect(lastBlockSecs(r, seen)).toBe(NOW - 30);
        expect(nodeState(r, seen)).toEqual({ kind: 'stalled', height: 120, quietSecs: 30 });
        expect(nodeState({ ...r, now_secs: NOW - 25 }, seen)).toEqual({ kind: 'committing', height: 120 });
    });

    it('claims no block at a first sighting with no status.json: committing is not known until the height moves', () => {
        const r = reading({ status: null });
        const first = nextSeen(null, r);
        expect(lastBlockSecs(r, first)).toBeNull();
        expect(nodeState(r, first)).toEqual({ kind: 'answering' });
        // Watched at that height for longer than STALL_SECS: no block for at
        // least that long.
        const later = { ...r, now_secs: NOW + STALL_SECS + 1 };
        expect(nodeState(later, nextSeen(first, later))).toEqual({ kind: 'stalled', height: 120, quietSecs: STALL_SECS + 1 });
    });

    it("is halted when /health answers 503, with the height and the node's own words", () => {
        const r = reading({
            health: { status: 503, halted_at_height: 118, error: 'this node stopped', reason: 'the block log could not be written' },
        });
        expect(nodeState(r, null)).toEqual({
            kind: 'halted',
            height: 118,
            error: 'this node stopped',
            reason: 'the block log could not be written',
        });
    });

    it('is halted when the metrics page says so, even with /health silent', () => {
        const r = reading({ health: null, metrics: { ...reading().metrics!, halted: true } });
        expect(nodeState(r, null)).toEqual({ kind: 'halted', height: null, error: null, reason: null });
    });

    it('is starting while its process runs and its client port does not answer', () => {
        const r = reading({ health: null, metrics: null });
        expect(nodeState(r, null)).toEqual({ kind: 'starting', sinceSecs: NOW - 600 });
        const job = reading({ unit: unit({ active: 'activating', sub: 'start' }), health: null });
        expect(nodeState(job, null).kind).toBe('starting');
    });

    it('is stopped, and says how it ended: a stop, by itself, an error, a signal, or that systemd kept no record', () => {
        expect(nodeState(stopped({ exit_code: 'killed', exit_status: 15 }), null)).toEqual({
            kind: 'stopped',
            ended: { how: 'stopped' },
            failed: false,
            upgradeAt: null,
        });
        expect(nodeState(stopped({ exit_code: 'exited', exit_status: 0 }), null)).toMatchObject({ ended: { how: 'itself' } });
        expect(nodeState(stopped({ active: 'failed', exit_code: 'exited', exit_status: 1 }), null)).toMatchObject({
            ended: { how: 'status', status: 1 },
            failed: true,
        });
        expect(nodeState(stopped({ exit_code: 'killed', exit_status: 9 }), null)).toMatchObject({ ended: { how: 'signal', signal: 9 } });
        // A unit systemd unloaded once inactive reads as one that never ran:
        // no start, no exit, no code. Neither is claimed.
        expect(nodeState(stopped({ exit_code: '', started_secs: null, exited_secs: null }), null)).toMatchObject({
            ended: { how: 'unrecorded' },
        });
    });

    it('names the upgrade halt only where it stopped by itself at the height its command asked', () => {
        const atHalt = (status: number, height: number) => ({
            ...stopped({ exit_code: 'exited', exit_status: status }),
            command: { home: '/h', client_port: 7001, metrics_port: null, halt_at: 900 },
            status: { height, modified_secs: NOW - 60, chain_id: 'edet-dev' },
        });
        expect(nodeState(atHalt(0, 900), null)).toMatchObject({ kind: 'stopped', upgradeAt: 900 });
        // Refused at start for being past it: an error, not the halt.
        expect(nodeState(atHalt(1, 900), null)).toMatchObject({ upgradeAt: null });
        // Short of it: something else stopped it.
        expect(nodeState(atHalt(0, 899), null)).toMatchObject({ upgradeAt: null });
        // No record of how it ended (systemd unloaded the unit): its last block
        // is still the one asked for.
        const unrecorded = { ...atHalt(0, 900), unit: { ...atHalt(0, 900).unit!, exit_code: '' as const, exited_secs: null } };
        expect(nodeState(unrecorded, null)).toMatchObject({ ended: { how: 'unrecorded' }, upgradeAt: 900 });
    });

    it('is restarting while systemd waits to start it again, and stopping while it stops', () => {
        const restarting = stopped({ active: 'activating', sub: 'auto-restart', exit_code: 'exited', exit_status: 1 });
        expect(nodeState(restarting, null)).toEqual({ kind: 'restarting', ended: { how: 'status', status: 1 } });
        expect(nodeState(reading({ unit: unit({ active: 'deactivating', sub: 'stop-sigterm' }) }), null)).toEqual({ kind: 'stopping' });
    });

    it('says what systemd says of a service it does not know, or nothing it said', () => {
        expect(nodeState(reading({ unit: unit({ load: 'not-found', active: 'inactive' }) }), null)).toEqual({ kind: 'missing' });
        expect(nodeState(reading({ unit: null, unit_error: 'no answer within 5 s' }), null)).toEqual({
            kind: 'unknown',
            why: 'no answer within 5 s',
        });
    });

    it('answers without a height, or with a status that is neither, or with a command it cannot read', () => {
        expect(nodeState(reading({ status: null, metrics: null }), null)).toEqual({ kind: 'answering' });
        expect(nodeState(reading({ health: { status: 500, halted_at_height: null, error: null, reason: null } }), null)).toEqual({
            kind: 'odd',
            status: 500,
        });
        expect(nodeState(reading({ command: null, command_problem: 'not-node' }), null)).toEqual({ kind: 'unreadable', problem: 'not-node' });
    });
});

describe('the pace', () => {
    it('is blocks a second over the readings of the last minute, and nothing over fewer than PACE_MIN_SECS', () => {
        let s = addSample([], reading({ now_secs: NOW, status: { height: 100, modified_secs: NOW, chain_id: null } }));
        s = addSample(s, reading({ now_secs: NOW + PACE_MIN_SECS - 1, status: { height: 105, modified_secs: NOW, chain_id: null } }));
        expect(paceOf(s)).toBeNull();
        s = addSample(s, reading({ now_secs: NOW + 20, status: { height: 120, modified_secs: NOW, chain_id: null } }));
        expect(paceOf(s)).toBe(1);
        // Past the window, the first reading is dropped.
        s = addSample(s, reading({ now_secs: NOW + 70, status: { height: 160, modified_secs: NOW, chain_id: null } }));
        expect(s[0].at).toBe(NOW + 20);
    });

    it('starts again from a height that went down: another store', () => {
        let s = addSample([], reading({ now_secs: NOW, status: { height: 500, modified_secs: NOW, chain_id: null } }));
        s = addSample(s, reading({ now_secs: NOW + 15, status: { height: 10, modified_secs: NOW, chain_id: null } }));
        expect(s).toEqual([{ at: NOW + 15, height: 10 }]);
        expect(paceOf(s)).toBeNull();
    });
});

describe('behind the network', () => {
    it('is counted against the highest node the wallet reads, on the same chain only', () => {
        const local = { height: 100, chain: 'edet-dev' };
        expect(behindBy(local, { chain: 'edet-dev', heights: [100 + BEHIND_BLOCKS, 105, null], floors: [] })).toEqual({
            blocks: BEHIND_BLOCKS,
            top: 110,
            stranded: false,
            next: 101,
        });
        expect(behindBy(local, { chain: 'edet-dev', heights: [100 + BEHIND_BLOCKS - 1], floors: [] })).toBeNull();
        expect(behindBy(local, { chain: 'edet-other', heights: [5000], floors: [] })).toBeNull();
        expect(behindBy({ height: 100, chain: null }, { chain: 'edet-dev', heights: [5000], floors: [] })).toBeNull();
        expect(behindBy(local, { chain: 'edet-dev', heights: [], floors: [] })).toBeNull();
    });

    /**
     * Stranded only where no node the wallet reads still holds the block after
     * this node's height: one node at or below it can still serve it, and one
     * that names no floor may.
     */
    it('is stranded only where every node that answered is past the next block', () => {
        const local = { height: 100, chain: 'edet-dev' };
        const at = (floors: (number | null | undefined)[]) =>
            behindBy(local, { chain: 'edet-dev', heights: [90_000, 90_001], floors })?.stranded;
        expect(at([5_000, 6_000])).toBe(true);
        expect(at([5_000, 101])).toBe(false);
        expect(at([102, 102])).toBe(true);
        expect(at([5_000, null])).toBe(false);
        expect(at([5_000, undefined])).toBe(false);
        expect(at([])).toBe(false);
        expect(behindBy({ height: 89_995, chain: 'edet-dev' }, { chain: 'edet-dev', heights: [90_000], floors: [95_000] })).toBeNull();
    });
});

describe('the rest', () => {
    it('reads a refusal code, and keeps anything else whole', () => {
        expect(refusalOf(new Error('home: /var/lib/edet'))).toEqual({ code: 'home', detail: '/var/lib/edet' });
        expect(refusalOf('not-found: not-found')).toEqual({ code: 'not-found', detail: 'not-found' });
        expect(refusalOf('Permission denied: x')).toEqual({ code: 'other', detail: 'Permission denied: x' });
    });

    it('shows memory in MiB below a GiB and in GiB above', () => {
        expect(memoryOf(27_897_856)).toEqual({ value: 27, unit: 'MiB' });
        expect(memoryOf(3.25 * 2 ** 30)).toEqual({ value: 3.3, unit: 'GiB' });
    });
});
