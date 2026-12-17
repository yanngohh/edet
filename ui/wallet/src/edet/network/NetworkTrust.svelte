<script lang="ts">
    /**
     * **What a member acts on about the network, in view**: how much of the
     * voting power the nodes they declared answer for — at a third or less
     * nothing can ever be confirmed — a validator set that is missing or has
     * not been re-confirmed for a month, and a node this app stopped reading
     * from, with the way back. Everything else about the network is detail
     * (`NetworkStatus`, below it in the Network section).
     */
    import { _ } from 'svelte-i18n';
    import Button, { Label } from '@smui/button';

    import AnchorOffer from '../../components/AnchorOffer.svelte';
    import Explain from '../../components/Explain.svelte';
    import { customValidatorSet, declaredPower, distrustedNodes, networkId, networkView, recheckValidatorSet, refresh, trustAgain } from '../../lib/node';
    import { declaredSetAnchor } from '../../lib/networks';
    import { knownSet, SET_MAX_AGE_MS } from '../../lib/vouch';
    import { formatDateTime } from '../../common/functions';

    $: net = $networkView;
    // The share of the voting power the declared nodes answered for.
    $: covered = $declaredPower && $declaredPower.total > 0 ? $declaredPower.covered / $declaredPower.total : null;
    // The set this wallet counts validators' signatures with (`lib/vouch.ts`).
    $: setState =
        !$knownSet || !net || $knownSet.chain !== net.chain_id
            ? 'none'
            : Date.now() - $knownSet.confirmedAt > SET_MAX_AGE_MS
              ? 'stale'
              : 'confirmed';

    // **A stale set is re-checked from here**, on the fingerprint this device
    // declares, behind the confirmation a pay code's offer gets (`AnchorOffer`):
    // the nodes are asked first, and the set is replaced only when one serves
    // the declaration; otherwise the set held stays and the member is told.
    $: declared = declaredSetAnchor($networkId, $customValidatorSet);
    let rechecking = false;
    let unserved = false;
    $: if (setState !== 'stale' || !declared) {
        rechecking = false;
        unserved = false;
    }

    async function recheck(): Promise<void> {
        rechecking = false;
        unserved = !(await recheckValidatorSet(net?.chain_id ?? ''));
        void refresh();
    }
</script>

<div class="trust flex-column">
    {#if covered !== null && covered * 3 <= 1}
        <Explain tone="notice" icon="warning" summary={$_('network.powerLowSummary', { values: { pct: Math.round(covered * 100) }, default: `The nodes you declared answer for ${Math.round(covered * 100)}% of the voting power.` })}>
            {$_('network.powerLow', {
                default: 'Nothing can be confirmed below a third, so every figure stays unconfirmed and your rule waits for you. Declare nodes run by more of the validators.',
            })}
        </Explain>
    {:else if covered !== null}
        <p class="note">
            {$_('network.powerOk', { values: { pct: Math.round(covered * 100) }, default: `The nodes you declared answer for ${Math.round(covered * 100)}% of the voting power.` })}
        </p>
    {/if}

    {#if net && setState === 'stale'}
        <Explain tone="notice" icon="info" summary={$_('network.setStaleSummary', { default: 'The validator set was last confirmed more than a month ago.' })}>
            {$_('network.setStale', {
                default:
                    'Nothing is confirmed until the set is declared afresh. Re-check the validators to take the set your nodes serve under the fingerprint you declared, or, on a network you entered yourself, scan a member\'s pay code and accept the set it carries.',
            })}
        </Explain>
        {#if declared}
            {#if rechecking}
                <AnchorOffer fingerprint={declared} chain={net.chain_id} declared onAccept={recheck} onDismiss={() => (rechecking = false)} />
            {:else}
                <div class="button-stack">
                    <Button onclick={() => (rechecking = true)}><Label>{$_('network.recheck', { default: 'Re-check the validators' })}</Label></Button>
                </div>
                {#if unserved}
                    <p class="note">{$_('network.recheckNone', { default: 'No node serves the fingerprint you declared, so nothing was changed.' })}</p>
                {/if}
            {/if}
        {/if}
    {:else if net && setState === 'none'}
        <Explain tone="notice" icon="info" summary={$_('network.setNoneSummary', { default: 'No validator set is declared for this network.' })}>
            {$_('network.setNone', {
                default: 'Nothing on these screens is confirmed, and your rule waits for you. The fingerprint comes from whoever runs the network, beside the chain id, or with a member\'s pay code.',
            })}
        </Explain>
    {/if}

    {#if $distrustedNodes.length > 0}
        <Explain tone="notice" icon="warning" summary={$_('network.distrustedSummary', { default: 'This app has stopped reading from a node of your network.' })}>
            {$_('network.distrustedBody', {
                default: 'It showed figures the validators did not sign, round after round. Its operator may have a fault to fix, or may be misreporting; you can read from it again once you have reason to.',
            })}
            {#each $distrustedNodes as d (d.url)}
                <p class="note">
                    <code class="mono">{d.url}</code> · {formatDateTime(d.at)}
                </p>
                <div class="button-stack">
                    <Button onclick={() => trustAgain(d.url)}><Label>{$_('network.trustAgain', { default: 'Read from it again' })}</Label></Button>
                </div>
            {/each}
        </Explain>
    {/if}
</div>

<style>
    .trust {
        gap: 8px;
    }
    .note {
        margin: 0;
        font-size: 0.85rem;
        color: var(--mdc-theme-text-secondary-on-surface, #888);
        line-height: 1.45;
    }
    .mono {
        font-family: monospace;
        overflow-wrap: anywhere;
    }
</style>
