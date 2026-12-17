<script lang="ts">
    /**
     * **The network's status, a section of its own**: what a member acts on
     * first (`NetworkTrust`: the share of the voting power their nodes answer
     * for, a validator set to re-check, a node this app stopped reading
     * from), then the nodes themselves and whether they agree
     * (`NodeCluster`), then the ledger's own figures, its validators and the
     * state commitment (`NetworkStatus`). Which network, and its node
     * addresses, are a choice, made under Settings → Node connection.
     */
    import { _ } from 'svelte-i18n';

    import Explain from '../../components/Explain.svelte';
    import { networkNodes, nodeUrlLocked } from '../../lib/node';
    import NetworkStatus from './NetworkStatus.svelte';
    import NetworkTrust from './NetworkTrust.svelte';
    import NodeCluster from './NodeCluster.svelte';
</script>

<div class="network-container flex-column">
    <div class="network-card">
        <div class="settings-section flex-column nodes">
            <NetworkTrust />
            {#if !nodeUrlLocked}
                {#if $networkNodes.length > 1}
                    <NodeCluster />
                    <Explain
                        tone="plain"
                        summary={$_('network.crosscheckSummary', {
                            values: { n: $networkNodes.length },
                            default: `${$networkNodes.length} nodes of this network are compared with each other.`,
                        })}
                    >
                        {$_('network.crosscheck', {
                            values: { n: $networkNodes.length },
                            default: `Your app compares the state commitment of the ${$networkNodes.length} nodes of this network; the panel above shows whether they agree. The figures on screen come from one of them, on its word, unless the validators confirmed them — a figure they did not confirm is flagged, and your rule acts only on confirmed figures.`,
                        })}
                    </Explain>
                {:else}
                    <Explain
                        tone="notice"
                        icon="info"
                        summary={$_('network.singleSummary', {
                            default: 'This network declares one node, so its answers are checked against nothing.',
                        })}
                    >
                        {$_('network.single', { default: 'A second node is what makes a disagreement visible.' })}
                    </Explain>
                {/if}
            {/if}
        </div>

        <div class="settings-section">
            <NetworkStatus />
        </div>
    </div>
</div>

<style>
    .network-container {
        width: 100%;
        padding: 16px;
        box-sizing: border-box;
        align-items: center;
        max-width: var(--edet-column);
    }
    .network-card {
        width: 100%;
        max-width: 600px;
        display: flex;
        flex-direction: column;
        gap: 16px;
        text-align: left;
    }
    .nodes {
        gap: 12px;
    }
</style>
