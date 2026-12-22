<script lang="ts">
    /**
     * **The node on this computer**: what it is doing, its figures, its halts
     * and its log, start and stop, and where it stands in a coordinated
     * upgrade. Listed only where a node is set up under Settings
     * (`lib/nodeHost.ts::nodeSectionShown`), and listed while it is stopped.
     *
     * Read every `POLL_MS` while open, from the service, the node's loopback
     * ports and its home (`src-tauri/src/node_host.rs`); what each status is
     * read from is `nodeHost.ts::nodeState`'s. The node's own halt sentences
     * are shown as it wrote them. Start and stop are the service's; stop asks
     * first. Nothing here signs or submits anything.
     */
    import { onDestroy, onMount } from 'svelte';
    import { _ } from 'svelte-i18n';
    import Button, { Label } from '@smui/button';

    import Explain from '../../components/Explain.svelte';
    import Fold from '../../components/Fold.svelte';
    import StatCard from '../../components/StatCard.svelte';
    import { formatDateTime, formatNumber } from '../../common/functions';
    import { clusterNodes, networkView } from '../../lib/node';
    import { viewerChain } from '../../lib/viewer';
    import {
        HALT_SCAN_LINES,
        LOG_LINES,
        addSample,
        behindBy,
        localHeight,
        memoryOf,
        nodeHalts,
        nodeHost,
        nodeLog,
        nodeState,
        nextSeen,
        paceOf,
        readNode,
        startNode,
        stopNode,
        type HeightSeen,
        type NodeLog,
        type NodeReading,
        type NodeState,
        type Sample,
    } from '../../lib/nodeHost';

    /** How often the node is read while this screen is open. */
    const POLL_MS = 5_000;
    /** The halts are read again every this many readings. */
    const HALTS_EVERY = 6;

    let reading: NodeReading | null = null;
    let readError = '';
    let seen: HeightSeen | null = null;
    let samples: Sample[] = [];
    let halts: NodeLog | null = null;
    let haltsError = '';
    let log: NodeLog | null = null;
    let logError = '';
    let logOpen = false;
    let acting = false;
    let actError = '';
    let askingStop = false;
    let polls = 0;
    let busy = false;
    let timer: ReturnType<typeof setInterval> | undefined;

    const message = (e: unknown) => (e instanceof Error ? e.message : String(e));

    async function refreshHalts(): Promise<void> {
        try {
            halts = await nodeHalts();
            haltsError = '';
        } catch (e) {
            haltsError = message(e);
        }
    }

    async function refreshLog(): Promise<void> {
        try {
            log = await nodeLog(LOG_LINES);
            logError = '';
        } catch (e) {
            logError = message(e);
        }
    }

    async function poll(): Promise<void> {
        if (busy) return;
        busy = true;
        try {
            const r = await readNode();
            seen = nextSeen(seen, r);
            samples = addSample(samples, r);
            reading = r;
            readError = '';
        } catch (e) {
            readError = message(e);
        }
        if (polls % HALTS_EVERY === 0) await refreshHalts();
        if (logOpen) await refreshLog();
        polls += 1;
        busy = false;
    }

    onMount(() => {
        void poll();
        timer = setInterval(() => void poll(), POLL_MS);
    });
    onDestroy(() => clearInterval(timer));

    // The log is read when it is opened, not before.
    $: if (logOpen && log === null) void refreshLog();

    async function act(which: 'start' | 'stop'): Promise<void> {
        askingStop = false;
        acting = true;
        actError = '';
        try {
            await (which === 'start' ? startNode() : stopNode());
        } catch (e) {
            actError =
                which === 'start'
                    ? $_('node.startFailed', { values: { why: message(e) }, default: `Not started: ${message(e)}` })
                    : $_('node.stopFailed', { values: { why: message(e) }, default: `Not stopped: ${message(e)}` });
        }
        acting = false;
        polls = 0;
        await poll();
    }

    $: state = reading ? nodeState(reading, seen) : (null as NodeState | null);
    $: height = reading ? localHeight(reading) : null;
    $: pace = paceOf(samples);
    $: paceSpan = samples.length > 1 ? samples[samples.length - 1].at - samples[0].at : 0;
    $: metrics = reading?.metrics ?? null;
    $: command = reading?.command ?? null;
    $: unit = reading?.unit ?? null;
    /** The process runs: what its loopback ports say is about it. */
    $: running = state !== null && ['starting', 'halted', 'stalled', 'committing', 'answering', 'odd', 'unreadable'].includes(state.kind);
    $: canStart = state?.kind === 'stopped' || state?.kind === 'restarting';
    $: canStop = running || state?.kind === 'restarting';
    $: chain = reading?.status?.chain_id ?? null;
    $: behind = behindBy(
        { height, chain },
        {
            chain: $viewerChain || null,
            heights: [...$clusterNodes.filter((n) => n.up).map((n) => n.height), $networkView?.height],
            floors: [...$clusterNodes.filter((n) => n.up).map((n) => n.floor), $networkView?.history_floor],
        },
    );
    $: otherChain = chain && $viewerChain && chain !== $viewerChain ? chain : null;
    $: memory = metrics?.resident_bytes != null ? memoryOf(metrics.resident_bytes) : null;
    $: system = $nodeHost?.scope === 'system';
    /** The home as the upgrade's command names it. */
    $: homeShown = command?.home ?? 'DIR';
    $: upgradeReached = state?.kind === 'stopped' && state.upgradeAt !== null;

    function headline(s: NodeState, t: typeof $_): string {
        switch (s.kind) {
            case 'committing':
                return t('node.state.committing', { default: 'Committing blocks' });
            case 'stalled':
                return t('node.state.stalled', {
                    values: { seconds: s.quietSecs },
                    default: `No block for ${s.quietSecs} seconds`,
                });
            case 'halted':
                return s.height !== null
                    ? t('node.state.halted', { values: { height: s.height }, default: `Halted at block ${s.height}` })
                    : t('node.state.haltedNoHeight', { default: 'Halted' });
            case 'starting':
                return t('node.state.starting', { default: 'Starting' });
            case 'stopped':
                return t('node.state.stopped', { default: 'Stopped' });
            case 'restarting':
                return t('node.state.restarting', { default: 'Restarting' });
            case 'stopping':
                return t('node.state.stopping', { default: 'Stopping' });
            case 'answering':
            case 'odd':
            case 'unreadable':
                return t('node.state.running', { default: 'Running' });
            case 'missing':
                return t('node.state.missing', { default: 'No such service' });
            case 'unknown':
                return t('node.state.unknown', { default: 'Not known' });
        }
    }

    function ended(s: NodeState, t: typeof $_): string {
        if (s.kind !== 'stopped' && s.kind !== 'restarting') return '';
        if (s.kind === 'stopped' && s.upgradeAt !== null) {
            return s.ended.how === 'itself'
                ? t('node.ended.upgrade', {
                      values: { height: s.upgradeAt },
                      default: `It stopped at block ${s.upgradeAt}, as its service's command asked (--halt-at).`,
                  })
                : t('node.ended.atHaltHeight', {
                      values: { height: s.upgradeAt },
                      default: `Its last block is ${s.upgradeAt}, the block its service's command stops it at (--halt-at).`,
                  });
        }
        switch (s.ended.how) {
            case 'itself':
                return t('node.ended.itself', { default: 'It stopped by itself, with no error.' });
            case 'status':
                return t('node.ended.status', {
                    values: { status: s.ended.status },
                    default: `It ended with error status ${s.ended.status}.`,
                });
            case 'stopped':
                return t('node.ended.stopped', { default: 'It was ended from outside, as Stop ends it.' });
            case 'signal':
                return t('node.ended.signal', {
                    values: { signal: s.ended.signal },
                    default: `It was ended by signal ${s.ended.signal}.`,
                });
            case 'unrecorded':
                return t('node.ended.unrecorded', { default: 'systemd keeps no record of how it last ended.' });
        }
    }

    function refusal(code: string, t: typeof $_): string {
        switch (code) {
            case 'not-node':
                return t('settings.node.refused.notNode', {
                    default: 'That service does not run a node: its command is not edet-node malachite with options.',
                });
            case 'no-home':
                return t('settings.node.refused.noHome', { default: "That service's command names no --home." });
            case 'bad-value':
            default:
                return t('settings.node.refused.badValue', {
                    default: "That service's command has a port or a block height that is not a number.",
                });
        }
    }

    $: unitLine = $nodeHost
        ? system
            ? $_('node.unitSystem', { values: { unit: $nodeHost.unit }, default: `${$nodeHost.unit}, a system service` })
            : $_('node.unitUser', { values: { unit: $nodeHost.unit }, default: `${$nodeHost.unit}, a service of this account` })
        : '';
    $: tone = state?.kind === 'committing' ? 'good' : state?.kind === 'halted' || state?.kind === 'stalled' ? 'bad' : 'default';
</script>

<div class="node-container flex-column">
    <div class="node-card">
        <!-- What it is doing -->
        <div class="settings-section flex-column status">
            <p class="unit-line">{unitLine}</p>
            {#if readError && !reading}
                <p class="problem" role="alert">
                    {$_('node.readFailed', { values: { why: readError }, default: `The app could not read the node: ${readError}` })}
                </p>
            {:else if !state}
                <p class="note">{$_('common.loading', { default: 'Loading…' })}</p>
            {:else}
                <h3 class="state tone-{tone}" data-state={state.kind}>{headline(state, $_)}</h3>
                {#if state.kind === 'halted'}
                    {#if state.error || state.reason}
                        <div class="node-words">
                            <span class="words-label">{$_('node.saysLabel', { default: 'In its own words:' })}</span>
                            {#if state.error}<p lang="en">{state.error}</p>{/if}
                            {#if state.reason}<p lang="en">{state.reason}</p>{/if}
                        </div>
                    {/if}
                {:else if state.kind === 'starting'}
                    <p class="note">
                        {$_('node.detail.starting', {
                            default: 'It does not answer yet: a node answers once it has opened and checked its ledger, which takes longer the larger the ledger is.',
                        })}
                    </p>
                {:else if state.kind === 'answering'}
                    <p class="note">{$_('node.detail.answering', { default: 'It answers; whether it commits blocks is known once its next block comes.' })}</p>
                {:else if state.kind === 'odd'}
                    <p class="note">
                        {$_('node.detail.odd', {
                            values: { status: state.status },
                            default: `Its health check answered with status ${state.status}: neither healthy nor halted.`,
                        })}
                    </p>
                {:else if state.kind === 'unreadable'}
                    <p class="note">{refusal(state.problem, $_)}</p>
                {:else if state.kind === 'missing'}
                    <p class="note">
                        {$_('node.detail.missing', {
                            values: { unit: $nodeHost?.unit ?? '' },
                            default: `systemd knows no service named ${$nodeHost?.unit ?? ''}.`,
                        })}
                    </p>
                {:else if state.kind === 'unknown'}
                    <p class="note">
                        {$_('node.systemctlSaid', { values: { why: state.why }, default: `systemctl: ${state.why}` })}
                    </p>
                {:else if state.kind === 'stopped' || state.kind === 'restarting'}
                    <p class="note">{ended(state, $_)}</p>
                    {#if unit?.exited_secs}
                        <p class="note">
                            {$_('node.endedAt', {
                                values: { time: formatDateTime(unit.exited_secs * 1000) },
                                default: `Ended ${formatDateTime(unit.exited_secs * 1000)}`,
                            })}
                        </p>
                    {/if}
                    {#if state.kind === 'restarting'}
                        <p class="note">{$_('node.detail.restarting', { default: 'systemd starts it again by itself.' })}</p>
                    {:else if state.failed}
                        <p class="note">{$_('node.detail.failed', { default: 'systemd does not start it again by itself.' })}</p>
                    {/if}
                {/if}
                {#if running && unit?.started_secs}
                    <p class="note">
                        {$_('node.since', {
                            values: { time: formatDateTime(unit.started_secs * 1000) },
                            default: `Running since ${formatDateTime(unit.started_secs * 1000)}`,
                        })}
                    </p>
                {/if}

                <div class="stat-grid">
                    {#if height !== null}
                        <StatCard label={$_('network.height', { default: 'Block height' })} value={formatNumber(height, 0)} icon="layers" />
                    {/if}
                    {#if running && pace !== null}
                        <StatCard
                            label={$_('node.pace', { default: 'Blocks a second' })}
                            value={formatNumber(pace, 2)}
                            icon="speed"
                            detail={$_('node.paceOver', { values: { seconds: paceSpan }, default: `over the last ${paceSpan} seconds` })}
                        />
                    {/if}
                    {#if metrics?.peers != null}
                        <StatCard label={$_('node.peers', { default: 'Peers connected' })} value={String(metrics.peers)} icon="hub" />
                    {/if}
                    {#if memory}
                        <StatCard label={$_('node.memory', { default: 'Memory' })} value={`${formatNumber(memory.value, memory.unit === 'GiB' ? 1 : 0)} ${memory.unit}`} icon="memory" />
                    {/if}
                    {#if metrics?.round != null && metrics.round > 0}
                        <StatCard
                            label={$_('node.round', { default: 'Consensus round' })}
                            value={String(metrics.round)}
                            icon="replay"
                            help={$_('node.roundHelp', {
                                default: 'Each height starts at round 0; a later round means the earlier ones ended without a block.',
                            })}
                        />
                    {/if}
                </div>
                {#if behind}
                    <p class="problem">
                        {$_('node.behind', {
                            values: { blocks: formatNumber(behind.blocks, 0), top: formatNumber(behind.top, 0) },
                            default: `${formatNumber(behind.blocks, 0)} blocks behind the nodes this app reads, which are at block ${formatNumber(behind.top, 0)}.`,
                        })}
                    </p>
                    {#if behind.stranded}
                        <p class="problem">
                            {$_('node.stranded', {
                                values: { next: formatNumber(behind.next, 0) },
                                default: `None of them still holds block ${formatNumber(behind.next, 0)}, the first this node lacks, so it cannot catch up by itself: carry it a state from one of them, with export-snapshot there and import-snapshot here while this node is stopped.`,
                            })}
                        </p>
                    {/if}
                {:else if otherChain}
                    <p class="note">
                        {$_('node.otherChain', {
                            values: { chain: otherChain, wallet: $viewerChain },
                            default: `This node keeps the chain ${otherChain}, and this app signs for ${$viewerChain}: their heights are not compared.`,
                        })}
                    </p>
                {/if}
                {#if running && command}
                    {#if command.metrics_port === null}
                        <p class="note">
                            {$_('node.noMetrics', {
                                default: "Peers and memory come from the node's metrics page, which its service's command does not turn on (--metrics).",
                            })}
                        </p>
                    {:else if !metrics}
                        <p class="note">
                            {$_('node.metricsSilent', {
                                values: { port: command.metrics_port },
                                default: `Its metrics page, at 127.0.0.1:${command.metrics_port}, does not answer.`,
                            })}
                        </p>
                    {/if}
                {/if}
            {/if}

            <!-- Start and stop: the service's, each an explicit act. -->
            {#if state && (canStart || canStop)}
                <div class="button-stack">
                    {#if canStart}
                        <Button variant="raised" onclick={() => act('start')} disabled={acting}>
                            <Label>{$_('node.start', { default: 'Start' })}</Label>
                        </Button>
                    {/if}
                    {#if canStop}
                        <Button variant="outlined" onclick={() => (askingStop = true)} disabled={acting}>
                            <Label>{$_('node.stop', { default: 'Stop' })}</Label>
                        </Button>
                    {/if}
                </div>
                {#if system}
                    <p class="note">{$_('node.adminNote', { default: 'A system service: the computer may ask for an administrator\'s password.' })}</p>
                {/if}
            {/if}
            {#if actError}
                <p class="problem" role="alert">{actError}</p>
            {/if}
        </div>

        <!-- A coordinated upgrade -->
        {#if reading && (reading.protocol !== null || command)}
            <div class="settings-section flex-column">
                <h3 class="section-title">{$_('node.upgrade.title', { default: 'Coordinated upgrade' })}</h3>
                {#if reading.protocol !== null}
                    <p class="note">
                        {$_('node.upgrade.protocol', {
                            values: { version: reading.protocol },
                            default: `Its ledger is written for protocol ${reading.protocol}.`,
                        })}
                    </p>
                {/if}
                {#if command?.halt_at != null && !upgradeReached}
                    <p class="note">
                        {$_('node.upgrade.haltAt', {
                            values: { height: command.halt_at },
                            default: `Its service's command stops it once it has committed block ${command.halt_at} (--halt-at).`,
                        })}
                    </p>
                {/if}
                <Explain
                    tone="plain"
                    summary={$_('node.upgrade.stepsSummary', { default: 'How the validators cross an upgrade together.' })}
                >
                    <ol class="steps">
                        <li>
                            {$_('node.upgrade.step1', {
                                default: 'They agree a block far enough ahead, and each adds --halt-at with that block to its service\'s command and restarts it on the edet-node it runs now.',
                            })}
                        </li>
                        <li>{$_('node.upgrade.step2', { default: 'Each node commits that block and stops by itself.' })}</li>
                        <li>
                            {$_('node.upgrade.step3', {
                                values: { home: homeShown },
                                default: `With all of them stopped, each runs the new edet-node: edet-node malachite upgrade --home ${homeShown}. It prints the state's commitment at that block, and they compare it, one value on every validator, before anybody starts.`,
                            })}
                        </li>
                        <li>
                            {$_('node.upgrade.step4', {
                                default: 'Each takes --halt-at off and starts the new edet-node: the next block is decided once more than two thirds of the voting power is back.',
                            })}
                        </li>
                    </ol>
                </Explain>
            </div>
        {/if}

        <!-- Halts, from its log -->
        <div class="settings-section flex-column">
            <h3 class="section-title">{$_('node.halts.title', { default: 'Halts' })}</h3>
            {#if haltsError}
                <p class="note">{$_('node.logFailed', { values: { why: haltsError }, default: `Its log could not be read: ${haltsError}` })}</p>
            {:else if halts}
                {#if halts.lines.length > 0}
                    <pre class="log" lang="en">{halts.lines.join('\n')}</pre>
                {:else if !halts.note}
                    <p class="note">
                        {$_('node.halts.none', {
                            values: { lines: formatNumber(HALT_SCAN_LINES, 0) },
                            default: `No halt among the last ${formatNumber(HALT_SCAN_LINES, 0)} lines of its log.`,
                        })}
                    </p>
                {/if}
                {#if halts.note}
                    <p class="note" lang="en">{$_('node.logNote', { values: { note: halts.note }, default: `journalctl: ${halts.note}` })}</p>
                {/if}
            {/if}
        </div>

        <!-- Its log, read only while open -->
        <div class="settings-section flex-column">
            <Fold
                heading
                bind:open={logOpen}
                title={$_('node.log.title', { values: { lines: LOG_LINES }, default: `Its log, the last ${LOG_LINES} lines` })}
            >
                {#if logError}
                    <p class="note">{$_('node.logFailed', { values: { why: logError }, default: `Its log could not be read: ${logError}` })}</p>
                {:else if log}
                    <pre class="log" lang="en">{log.lines.join('\n')}</pre>
                    {#if log.note}
                        <p class="note" lang="en">{$_('node.logNote', { values: { note: log.note }, default: `journalctl: ${log.note}` })}</p>
                    {/if}
                {/if}
            </Fold>
        </div>
    </div>
</div>

{#if askingStop}
    <div class="lock-overlay" role="alertdialog" aria-modal="true" aria-labelledby="stop-title" aria-describedby="stop-body">
        <div class="lock-shell">
            <h3 id="stop-title" class="lock-title">{$_('node.stopTitle', { default: 'Stop the node?' })}</h3>
            <p id="stop-body" class="lock-body">
                {$_('node.stopBody', {
                    default: 'Until it is started again it commits no blocks and answers nothing. If it is a validator, the network orders blocks without its vote, for as long as the others hold enough of the voting power.',
                })}
            </p>
            <div class="button-stack">
                <Button variant="outlined" onclick={() => (askingStop = false)}>
                    <Label>{$_('common.cancel', { default: 'Cancel' })}</Label>
                </Button>
                <Button variant="raised" onclick={() => act('stop')}>
                    <Label>{$_('node.stop', { default: 'Stop' })}</Label>
                </Button>
            </div>
        </div>
    </div>
{/if}

<style>
    .node-container {
        width: 100%;
        padding: 16px;
        box-sizing: border-box;
        align-items: center;
        max-width: var(--edet-column);
    }
    .node-card {
        width: 100%;
        max-width: 600px;
        display: flex;
        flex-direction: column;
        gap: 16px;
        text-align: left;
    }
    .status {
        gap: 10px;
    }
    .unit-line {
        margin: 0;
        font-family: monospace;
        font-size: 0.85rem;
        color: var(--mdc-theme-text-secondary-on-surface, #666);
        overflow-wrap: anywhere;
    }
    .state {
        margin: 0;
        font-size: 1.2rem;
        font-weight: 600;
        color: var(--mdc-theme-primary);
    }
    .state.tone-good {
        color: #2e7d32;
    }
    .state.tone-bad {
        color: var(--mdc-theme-error, #d32f2f);
    }
    :global(.dark-theme) .state.tone-good {
        color: #81c784;
    }
    .note {
        margin: 0;
        font-size: 0.9rem;
        line-height: 1.45;
        color: var(--mdc-theme-text-secondary-on-surface, #666);
    }
    .problem {
        margin: 0;
        font-size: 0.9rem;
        line-height: 1.45;
        color: #e65100;
    }
    :global(.dark-theme) .problem {
        color: #ffcc80;
    }
    .node-words {
        display: flex;
        flex-direction: column;
        gap: 4px;
        padding: 10px 12px;
        border-left: 3px solid var(--mdc-theme-error, #d32f2f);
        border-radius: 4px;
        background: var(--mdc-theme-background, #f5f5f5);
    }
    :global(.dark-theme) .node-words {
        background: rgba(255, 255, 255, 0.06);
    }
    .node-words p {
        margin: 0;
        font-size: 0.9rem;
        line-height: 1.45;
        overflow-wrap: anywhere;
    }
    .words-label {
        font-size: 0.8rem;
        color: var(--mdc-theme-text-secondary-on-surface, #666);
    }
    .stat-grid {
        display: grid;
        grid-template-columns: repeat(auto-fill, minmax(160px, 1fr));
        gap: 12px;
    }
    .section-title {
        color: var(--mdc-theme-primary);
        border-bottom: 2px solid var(--mdc-theme-primary);
        padding-bottom: 8px;
        margin: 0 0 8px;
        font-weight: 500;
    }
    .steps {
        margin: 0;
        padding-left: 20px;
        display: flex;
        flex-direction: column;
        gap: 6px;
    }
    .log {
        margin: 0;
        max-height: 360px;
        overflow: auto;
        font-family: monospace;
        font-size: 0.75rem;
        line-height: 1.4;
        white-space: pre-wrap;
        overflow-wrap: anywhere;
        padding: 10px 12px;
        border-radius: 6px;
        background: var(--mdc-theme-background, #f5f5f5);
    }
    :global(.dark-theme) .log {
        background: rgba(255, 255, 255, 0.06);
    }
    .lock-overlay {
        position: fixed;
        inset: 0;
        z-index: 6000;
        background: rgba(0, 0, 0, 0.6);
        display: flex;
        align-items: center;
        justify-content: center;
        padding: 16px;
        /* Below the offline ribbon, which is above this layer (`lib/ribbon.ts`). */
        padding-top: calc(16px + var(--edet-ribbon, 0px));
    }
    .lock-shell {
        background: var(--mdc-theme-surface, #fff);
        border-radius: 12px;
        padding: 16px;
        width: min(440px, 100%);
        box-sizing: border-box;
        display: flex;
        flex-direction: column;
        gap: 12px;
    }
    :global(.dark-theme) .lock-shell {
        background: #1e1e1e;
    }
    .lock-title {
        margin: 0;
        color: var(--mdc-theme-primary);
        font-size: 1.1rem;
    }
    .lock-body {
        margin: 0;
        font-weight: 500;
    }
</style>
