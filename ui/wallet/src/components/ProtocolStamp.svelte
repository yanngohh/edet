<script lang="ts">
    /**
     * **The app's version, the chain this device declares and the protocol
     * stamp the node speaks**, as the drawer shows them: "0.8.1 · protocol 11 ·
     * edet-dev". The chain is the declaration's (`declaredChainId`), the
     * node's own word only where nothing is declared. The stamp is `/network`'s
     * `protocol` (`codec::PROTOCOL_VERSION`, the shape of the state and of
     * what crosses a corridor), a figure the reading node serves like any
     * other, so it is confirmed the same way (`lib/confirm.ts`) and carries the
     * usual mark where the validators did not sign it or signed another.
     * Nothing is said of it while no network answers: the version alone.
     */
    import { _ } from 'svelte-i18n';

    import ConfirmMark from './ConfirmMark.svelte';
    import { confirmPublic, type Confirmation } from '../lib/confirm';
    import { customChainId, networkId, networkView, nodeUp } from '../lib/node';
    import { declaredChainId } from '../lib/networks';

    export let version: string;

    let status: Confirmation | null = null;
    $: net = $nodeUp ? $networkView : null;
    $: chain = declaredChainId($networkId, $customChainId) ?? (typeof net?.chain_id === 'string' ? net.chain_id : null);
    $: protocol = net && Number.isSafeInteger(net.protocol) && net.protocol >= 0 ? net.protocol : null;
    $: if (net && protocol !== null) {
        void confirmPublic('protocol', net).then((c) => (status = c));
    } else {
        status = null;
    }
</script>

<span class="stamp">
    <span class="line">
        <span class="part">{version}</span>{#if protocol !== null}{' · '}<span class="part">{$_('app.protocol', { values: { n: protocol }, default: `protocol ${protocol}` })}</span>{/if}{#if chain}{' · '}<span class="part">{chain}</span>{/if}
    </span>
    {#if protocol !== null}<ConfirmMark {status} />{/if}
</span>

<style>
    .stamp {
        display: inline-flex;
        flex-direction: column;
        gap: 2px;
    }
    /* The line wraps between its parts, never inside one, so a long chain id
       goes to the next line whole instead of being clipped by the drawer. */
    .line {
        white-space: normal;
        overflow-wrap: anywhere;
    }
    .part {
        white-space: nowrap;
    }
</style>
