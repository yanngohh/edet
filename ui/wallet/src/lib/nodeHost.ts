/**
 * **The node on this computer**: a validator (or a follower) its member runs
 * beside the desktop app as a systemd service, watched, started and stopped
 * from the Node section.
 *
 * The node is its own program, run by its service whether this app is open or
 * not; the app links none of it. The Rust side (`src-tauri/src/node_host.rs`)
 * keeps the service's name, reads the service, the node's loopback ports and
 * the files of its home, and starts and stops the service; this module asks it
 * and turns a reading into what the screen says (`nodeState`).
 *
 * **Where the section is listed** (`nodeSectionShown`): the Tauri desktop
 * app on Linux, once a node is set up under Settings. Never in a browser
 * (there is no service to read), never on a phone (a phone runs no validator),
 * never on a desktop that names no node. Once set up it stays listed whatever
 * the node is doing, a stopped node included, so its operator sees it stopped;
 * only removing it under Settings takes it away, and that leaves the node and
 * its service as they are.
 *
 * Nothing here signs, submits or reads the ledger's views.
 */

import { derived, writable } from 'svelte/store';
import { invoke } from '@tauri-apps/api/core';

import { isTauri } from './api';
import { isTauriAndroid, withTimeout } from '../common/vault';

/** Whether the service is a system service or one of this account's. */
export type NodeScope = 'system' | 'user';

/** What the member named (`node_host.rs::HostConfig`). */
export interface NodeHostConfig {
    unit: string;
    scope: NodeScope;
}

/** The node as its service runs it, read off the service's command. */
export interface NodeCommand {
    home: string;
    client_port: number | null;
    metrics_port: number | null;
    halt_at: number | null;
}

/** What setting a node up found (`node_host.rs::Setup`). */
export interface NodeHostSetup extends NodeHostConfig {
    command: NodeCommand;
}

/** systemd's word on the service (`node_host.rs::UnitState`). */
export interface UnitState {
    load: string;
    active: string;
    sub: string;
    main_pid: number;
    started_secs: number | null;
    exited_secs: number | null;
    /** How the main process last ended: `exited` with `exit_status` its
     *  status, `killed` or `dumped` with `exit_status` the signal, `''` where
     *  it has not run. */
    exit_code: '' | 'exited' | 'killed' | 'dumped';
    exit_status: number;
    result: string;
}

/** The node's `/health`: 200 `ok`, or 503 with its halt. */
export interface NodeHealth {
    status: number;
    halted_at_height: number | null;
    error: string | null;
    reason: string | null;
}

/** The figures read off the node's metrics page. */
export interface NodeMetrics {
    height: number | null;
    tip_age_secs: number | null;
    halted: boolean | null;
    peers: number | null;
    round: number | null;
    resident_bytes: number | null;
}

/** `status.json`: the last committed height, its chain, and when the node
 *  wrote it, by this computer's clock. */
export interface NodeStatusFile {
    height: number;
    modified_secs: number;
    chain_id: string | null;
}

/** One reading (`node_host.rs::Reading`). Every time is this computer's
 *  clock, in unix seconds. */
export interface NodeReading {
    now_secs: number;
    unit: UnitState | null;
    unit_error: string | null;
    command: NodeCommand | null;
    command_problem: string | null;
    health: NodeHealth | null;
    metrics: NodeMetrics | null;
    status: NodeStatusFile | null;
    protocol: number | null;
}

/** Lines of the service's log, and what `journalctl` said beside them. */
export interface NodeLog {
    lines: string[];
    note: string | null;
}

// ------------------------------------------------------------ the section ----

/** Where this app runs, as far as a node goes. */
export interface NodeHostEnv {
    /** The Tauri app, not a browser. */
    tauri: boolean;
    android: boolean;
    /** The Rust side can watch a service here (Linux). */
    supported: boolean;
}

/** Whether this app can be told about a node at all: the Settings entry. */
export function canHostNode(env: NodeHostEnv): boolean {
    return env.tauri && !env.android && env.supported;
}

/** Whether the drawer lists the Node section: a node is set up here. */
export function nodeSectionShown(env: NodeHostEnv, config: NodeHostConfig | null): boolean {
    return canHostNode(env) && config !== null;
}

/** `canHostNode` for this app, once `loadNodeHost` has asked. */
export const nodeHostSupported = writable(false);
/** The node set up here, or none. */
export const nodeHost = writable<NodeHostConfig | null>(null);
/** `nodeSectionShown` for this app. */
export const nodeHere = derived([nodeHostSupported, nodeHost], ([$supported, $config]) =>
    nodeSectionShown({ tauri: $supported, android: false, supported: $supported }, $config),
);

/** How long a read may take before this app stops waiting: the Rust side
 *  bounds each of its own steps, and this only catches a wedge. */
const READ_MS = 20_000;
/** A start or a stop may wait on the administrator's password. */
const ACT_MS = 130_000;

/** Ask, once at boot, whether this app can watch a node and which one it does. */
export async function loadNodeHost(): Promise<void> {
    if (!isTauri() || isTauriAndroid()) return;
    let supported = false;
    try {
        supported = await withTimeout(invoke<boolean>('node_supported'), READ_MS, 'node_supported');
    } catch {
        supported = false;
    }
    const env = { tauri: true, android: false, supported };
    nodeHostSupported.set(canHostNode(env));
    if (!canHostNode(env)) return;
    try {
        nodeHost.set(await withTimeout(invoke<NodeHostConfig | null>('node_config'), READ_MS, 'node_config'));
    } catch {
        nodeHost.set(null);
    }
}

/**
 * **Why a node could not be set up**: the code before the Rust side's first
 * colon (`node_host.rs::set_up`), each worded by the Settings entry, and
 * `other` for anything else, with the words that came with it.
 */
export type NodeRefusal =
    | 'unit-name'
    | 'scope'
    | 'systemctl'
    | 'not-found'
    | 'not-node'
    | 'no-home'
    | 'bad-value'
    | 'no-client-port'
    | 'home'
    | 'other';

const REFUSALS: readonly NodeRefusal[] = [
    'unit-name',
    'scope',
    'systemctl',
    'not-found',
    'not-node',
    'no-home',
    'bad-value',
    'no-client-port',
    'home',
];

/** A refusal's code and the words after it. */
export function refusalOf(error: unknown): { code: NodeRefusal; detail: string } {
    const text = error instanceof Error ? error.message : String(error ?? '');
    const colon = text.indexOf(':');
    const code = colon > 0 ? text.slice(0, colon) : '';
    const known = REFUSALS.find((r) => r === code);
    return known ? { code: known, detail: text.slice(colon + 1).trim() } : { code: 'other', detail: text };
}

/** Set a node up: refused unless the service runs one this app can watch. */
export async function setNodeHost(unit: string, scope: NodeScope): Promise<NodeHostSetup> {
    const setup = await withTimeout(invoke<NodeHostSetup>('node_set', { unit: unit.trim(), scope }), READ_MS, 'node_set');
    nodeHost.set({ unit: setup.unit, scope: setup.scope });
    return setup;
}

/** Forget the node: the node and its service are left as they are. */
export async function forgetNodeHost(): Promise<void> {
    await withTimeout(invoke('node_forget'), READ_MS, 'node_forget');
    nodeHost.set(null);
}

export function readNode(): Promise<NodeReading> {
    return withTimeout(invoke<NodeReading>('node_read'), READ_MS, 'node_read');
}

/** How many lines of the log the screen shows. */
export const LOG_LINES = 200;

export function nodeLog(lines = LOG_LINES): Promise<NodeLog> {
    return withTimeout(invoke<NodeLog>('node_log', { lines }), READ_MS, 'node_log');
}

/** The halt lines among the last `HALT_SCAN_LINES` of the log. */
export const HALT_SCAN_LINES = 5_000;

export function nodeHalts(): Promise<NodeLog> {
    return withTimeout(invoke<NodeLog>('node_halts'), READ_MS, 'node_halts');
}

export function startNode(): Promise<void> {
    return withTimeout(invoke<void>('node_start'), ACT_MS, 'node_start');
}

export function stopNode(): Promise<void> {
    return withTimeout(invoke<void>('node_stop'), ACT_MS, 'node_stop');
}

// -------------------------------------------------------------- the state ----

/**
 * **How long with no block before the screen says so**, in seconds. A chain
 * that runs commits an empty block a second, and a validator that is down
 * costs a round of three seconds and more at each height it would have
 * proposed; a stall (no quorum) commits nothing at all, and the node goes on
 * answering `ok` with nothing halted, so the time since its last block is
 * the only sign of it. The screen says what it measures, "no block for N
 * seconds", and never why.
 */
export const STALL_SECS = 15;

/** How the main process last ended. */
export type Ended =
    /** Exit status 0: the node stopped itself (`--halt-at`). */
    | { how: 'itself' }
    | { how: 'status'; status: number }
    /** SIGTERM or SIGINT: stopped, as `systemctl stop` stops it. */
    | { how: 'stopped' }
    | { how: 'signal'; signal: number }
    /** systemd keeps no record of its last run: it has not run since systemd
     *  started, or it ran, ended cleanly and systemd unloaded the unit since
     *  (a unit nothing wants, such as one not enabled, is unloaded once
     *  inactive, and its record with it). */
    | { how: 'unrecorded' };

export type NodeState =
    /** systemd knows no such service. */
    | { kind: 'missing' }
    /** systemctl gave no answer. */
    | { kind: 'unknown'; why: string }
    /** The service's command is no longer one this app reads. */
    | { kind: 'unreadable'; problem: string }
    | { kind: 'stopped'; ended: Ended; failed: boolean; upgradeAt: number | null }
    /** Ended, and systemd starts it again by its `Restart=`. */
    | { kind: 'restarting'; ended: Ended }
    | { kind: 'stopping' }
    /** Its process runs and its client port does not answer yet. */
    | { kind: 'starting'; sinceSecs: number | null }
    | { kind: 'halted'; height: number | null; error: string | null; reason: string | null }
    | { kind: 'stalled'; height: number; quietSecs: number }
    | { kind: 'committing'; height: number }
    /** It answers, and nothing here gives its height. */
    | { kind: 'answering' }
    /** Its health check answered neither `ok` nor a halt. */
    | { kind: 'odd'; status: number };

/** A height, and since when this app has seen it (its own reading's clock). */
export interface HeightSeen {
    height: number;
    sinceSecs: number;
    /** This app saw the height change to it: `sinceSecs` is then no earlier
     *  than its block. At the first sighting it is not: the block may be
     *  older than anything this app has seen. */
    moved: boolean;
}

/** The node's last committed height: `status.json`, else the metrics page. */
export function localHeight(r: NodeReading): number | null {
    return r.status?.height ?? r.metrics?.height ?? null;
}

/** Track the height from reading to reading. */
export function nextSeen(prev: HeightSeen | null, r: NodeReading): HeightSeen | null {
    const height = localHeight(r);
    if (height === null) return prev;
    if (prev && prev.height === height) return prev;
    return { height, sinceSecs: r.now_secs, moved: prev !== null };
}

/**
 * **When this node last committed a block**, by this computer's clock: when
 * it wrote `status.json`, which it does after every commit, a block taken by
 * sync included. Without the file, the moment this app saw the height move
 * to the one it shows now, which is no earlier than the block, so a "no
 * block for N seconds" read off it is never longer than the truth; and
 * before it has seen the height move, it does not know.
 */
export function lastBlockSecs(r: NodeReading, seen: HeightSeen | null): number | null {
    if (r.status) return r.status.modified_secs;
    return seen?.moved ? seen.sinceSecs : null;
}

function endedOf(unit: UnitState): Ended {
    switch (unit.exit_code) {
        case 'exited':
            return unit.exit_status === 0 ? { how: 'itself' } : { how: 'status', status: unit.exit_status };
        case 'killed':
        case 'dumped':
            // 15 SIGTERM, 2 SIGINT: what a stop sends.
            return unit.exit_status === 15 || unit.exit_status === 2
                ? { how: 'stopped' }
                : { how: 'signal', signal: unit.exit_status };
        default:
            return { how: 'unrecorded' };
    }
}

/** **What the node is doing**, from one reading. */
export function nodeState(r: NodeReading, seen: HeightSeen | null): NodeState {
    const unit = r.unit;
    if (!unit) return { kind: 'unknown', why: r.unit_error ?? '' };
    if (unit.load !== 'loaded') return { kind: 'missing' };
    if (unit.active === 'inactive' || unit.active === 'failed') {
        const ended = endedOf(unit);
        const haltAt = r.command?.halt_at ?? null;
        // Its last block is the one its command stops it at: it stopped
        // there by itself, or (with no record of how it ended) its last
        // block is that one. An error exit is neither.
        const reached = haltAt !== null && (r.status?.height ?? -1) >= haltAt;
        const upgradeAt = reached && (ended.how === 'itself' || ended.how === 'unrecorded') ? haltAt : null;
        return { kind: 'stopped', ended, failed: unit.active === 'failed', upgradeAt };
    }
    if (unit.active === 'activating' && unit.sub.startsWith('auto-restart')) {
        return { kind: 'restarting', ended: endedOf(unit) };
    }
    if (unit.active === 'deactivating') return { kind: 'stopping' };
    if (unit.active === 'activating') return { kind: 'starting', sinceSecs: unit.started_secs };
    if (r.command_problem) return { kind: 'unreadable', problem: r.command_problem };
    const health = r.health;
    if (health?.status === 503 || r.metrics?.halted === true) {
        return {
            kind: 'halted',
            height: health?.halted_at_height ?? null,
            error: health?.error ?? null,
            reason: health?.reason ?? null,
        };
    }
    if (!health) return { kind: 'starting', sinceSecs: unit.started_secs };
    if (health.status !== 200) return { kind: 'odd', status: health.status };
    const height = localHeight(r);
    if (height === null) return { kind: 'answering' };
    const last = lastBlockSecs(r, seen);
    if (last === null) {
        // No time for its last block. Watched at this height for longer than
        // `STALL_SECS`, it has committed nothing for at least that long; less
        // than that, and nothing is known either way.
        const watched = seen && seen.height === height ? r.now_secs - seen.sinceSecs : 0;
        return watched > STALL_SECS ? { kind: 'stalled', height, quietSecs: watched } : { kind: 'answering' };
    }
    const quietSecs = Math.max(0, r.now_secs - last);
    return quietSecs > STALL_SECS ? { kind: 'stalled', height, quietSecs } : { kind: 'committing', height };
}

// -------------------------------------------------------------- the pace ----

/** A height at a time, this computer's clock. */
export interface Sample {
    at: number;
    height: number;
}

/** The pace is read over this many seconds of readings. */
export const PACE_WINDOW_SECS = 60;
/** And not over fewer than this. */
export const PACE_MIN_SECS = 10;

/** Add a reading's height, keeping the window. */
export function addSample(samples: Sample[], r: NodeReading): Sample[] {
    const height = localHeight(r);
    if (height === null) return samples;
    // A height that went DOWN is another store (a snapshot carried in, a home
    // moved aside): the pace starts again from it.
    const kept = samples.filter((s) => s.at > r.now_secs - PACE_WINDOW_SECS && s.height <= height);
    return [...kept, { at: r.now_secs, height }];
}

/** Blocks a second over the window, or null over fewer than `PACE_MIN_SECS`. */
export function paceOf(samples: Sample[]): number | null {
    if (samples.length < 2) return null;
    const first = samples[0];
    const last = samples[samples.length - 1];
    const span = last.at - first.at;
    if (span < PACE_MIN_SECS) return null;
    return (last.height - first.height) / span;
}

// ------------------------------------------------------- behind the network --

/**
 * How many blocks behind before the screen says so: the wallet's reading of
 * the network and this one are a poll or two apart, a block a second each.
 */
export const BEHIND_BLOCKS = 10;

/**
 * **How far this node is behind the network the wallet reads**, or null.
 *
 * The network's height is the highest the wallet's declared nodes answered
 * (`node.ts::clusterNodes`, and the node it reads from). It is compared only
 * where this node's chain (`status.json`'s `chain_id`) is the chain the
 * wallet signs for: a height of another chain measures nothing here. The
 * screen shows the two heights; it does not say why the gap is there.
 *
 * **`stranded`: no node the wallet reads still holds the next block**, the
 * first this node lacks, so it cannot take what it missed by sync and needs a
 * state carried to it. Said only where every node that answered names its
 * floor (`history_floor`) and each is past that block: a node that names
 * none may still hold it.
 */
export function behindBy(
    local: { height: number | null; chain: string | null },
    network: { chain: string | null; heights: (number | null | undefined)[]; floors: (number | null | undefined)[] },
): { blocks: number; top: number; stranded: boolean; next: number } | null {
    if (local.height === null || !local.chain || !network.chain || local.chain !== network.chain) return null;
    const heights = network.heights.filter((h): h is number => typeof h === 'number' && Number.isFinite(h));
    if (heights.length === 0) return null;
    const top = Math.max(...heights);
    const blocks = top - local.height;
    if (blocks < BEHIND_BLOCKS) return null;
    const next = local.height + 1;
    const stranded =
        network.floors.length > 0 && network.floors.every((f) => typeof f === 'number' && Number.isFinite(f) && f > next);
    return { blocks, top, stranded, next };
}

/** Bytes as the screen shows them: MiB below a GiB, GiB above, one decimal. */
export function memoryOf(bytes: number): { value: number; unit: 'MiB' | 'GiB' } {
    const mib = bytes / 2 ** 20;
    return mib >= 1024 ? { value: Math.round((mib / 1024) * 10) / 10, unit: 'GiB' } : { value: Math.round(mib), unit: 'MiB' };
}
