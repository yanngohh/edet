<script lang="ts">
    /**
     * **The nodes a device declared, in view**: whether they agree on the state
     * commitment and, for each, its address, whether it answers, the block it
     * has and which one this device reads. It sits in the Network section
     * (`Network`), above the sentence on how the nodes are compared and the
     * figures behind it (`NetworkStatus`).
     *
     * Nothing renders for one node: there is nothing to compare, and the
     * connection card says so in its own words.
     */
    import { _ } from 'svelte-i18n';

    import { clusterNodes, federation } from '../../lib/node';

    $: reachable = $clusterNodes.filter((n) => n.up && n.hash);
    // Judged at a height two nodes both reported, never at the moment each
    // answered: every block changes the commitment (`lib/roots.ts`).
    $: verdict = $federation;
    /** The address a member would recognise: host and port, no scheme. */
    const where = (url: string): string => url.replace(/^[a-z]+:\/\//i, '').replace(/\/$/, '');
</script>

{#if $clusterNodes.length > 1}
    <div class="cluster-panel">
        <div class="cluster-head">
            <span class="cluster-title">{$_('network.cluster', { default: 'Federation' })}</span>
            <span>
                {#if reachable.length === 0}
                    <span class="muted">{$_('network.noNodes', { default: 'no nodes reachable' })}</span>
                {:else if verdict.verdict === 'diverged'}
                    <span class="disagree">✗ {$_('network.diverged', { default: 'diverged' })}</span>
                {:else if verdict.verdict === 'agree'}
                    <span class="agree">✓ {$_('network.agree', { values: { count: verdict.nodes, height: verdict.height }, default: `${verdict.nodes} agree at block ${verdict.height}` })}</span>
                {:else}
                    <span class="muted">{$_('network.pending', { default: 'comparing — no block two nodes both reported yet' })}</span>
                {/if}
            </span>
        </div>
        <div class="node-row">
            {#each $clusterNodes as n (n.url)}
                <span class="node-pill" class:self={n.self} title={n.url}>
                    <span class="node-dot {n.up ? 'up' : 'down'}"></span>
                    <span class="node-name">
                        {$_('network.node', { values: { index: n.index }, default: `node ${n.index}` })}
                        {#if n.self} · {$_('network.selfNode', { default: 'in use' })}{/if}
                    </span>
                    <span class="mono muted">{where(n.url)}</span>
                    <!-- A line of its own, named: wrapped after the address it
                         began with a "·", and "h8887 · 0569eda1" told nobody
                         which figure was the commitment. -->
                    {#if n.up}
                        <span class="node-at mono muted">
                            {$_('network.nodeAt', {
                                values: { height: n.height, hash: n.hash?.slice(0, 8) ?? '' },
                                default: `block ${n.height} · commitment ${n.hash?.slice(0, 8) ?? ''}`,
                            })}
                        </span>
                    {/if}
                </span>
            {/each}
        </div>
    </div>
{/if}

<style>
    .cluster-panel {
        border: 1px solid var(--mdc-theme-text-hint-on-background, rgba(0, 0, 0, 0.12));
        border-radius: 8px;
        padding: 14px;
        background: var(--mdc-theme-surface, #fff);
        display: flex;
        flex-direction: column;
        gap: 10px;
        /* The sentence it sits above. */
        margin-bottom: 4px;
    }
    :global(.dark-theme) .cluster-panel {
        background: #1e1e1e;
        border-color: rgba(255, 255, 255, 0.1);
    }
    .cluster-head {
        display: flex;
        justify-content: space-between;
        align-items: center;
        gap: 12px;
        flex-wrap: wrap;
    }
    .cluster-title {
        color: var(--mdc-theme-primary);
        font-weight: 500;
    }
    .node-row {
        display: flex;
        flex-direction: column;
        gap: 8px;
    }
    .node-pill {
        display: flex;
        align-items: center;
        flex-wrap: wrap;
        gap: 4px 8px;
        padding: 8px 12px;
        border-radius: 6px;
        border: 1px solid var(--mdc-theme-text-hint-on-background, rgba(0, 0, 0, 0.2));
        color: var(--mdc-theme-on-surface);
        font-size: 0.85rem;
    }
    .node-pill.self {
        border-color: var(--mdc-theme-primary);
    }
    .node-pill.self .node-name {
        color: var(--mdc-theme-primary);
        font-weight: 600;
    }
    /* Under the name, past the dot (8px) and the gap (8px). */
    .node-at {
        flex-basis: 100%;
        padding-left: 16px;
    }
    .node-dot {
        width: 8px;
        height: 8px;
        border-radius: 50%;
        display: inline-block;
        flex-shrink: 0;
    }
    .node-dot.up { background: #43a047; }
    .node-dot.down { background: #d32f2f; }
    .agree { color: #2e7d32; }
    .disagree { color: #d32f2f; font-weight: 600; }
    .muted { color: var(--mdc-theme-text-secondary-on-surface, #888); }
    .mono { font-family: monospace; }
</style>
