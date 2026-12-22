<script lang="ts">
    /**
     * **The purchase a seller signed while no node answered, shown back**:
     * the buyer's code with the seller's signature beside it
     * (`lib/cosigned.ts`), on the same panel a buyer's own code is shown on
     * (`RecordTrade.svelte`). The seller's device keeps it and sends it once a
     * node answers; the buyer may scan it and send it too, whichever of the
     * two reaches a node first.
     */
    import { _ } from 'svelte-i18n';
    import { createEventDispatcher } from 'svelte';
    import Button, { Label } from '@smui/button';

    import Explain from './Explain.svelte';
    import QrCodeDisplay from './QrCodeDisplay.svelte';
    import { copyText } from '../lib/display';
    import { errorStore } from '../common/errorStore';

    export let code: string;

    const dispatch = createEventDispatcher<{ done: void }>();

    async function copy() {
        if (await copyText(code)) {
            errorStore.pushError($_('common.copied', { default: 'Copied to clipboard' }), 'warning');
        }
    }
</script>

<div class="offer-panel">
    <QrCodeDisplay value={code} size={260} level="L" />
    <Explain summary={$_('offers.signedCodeSummary', { default: 'Signed by both of you: let the buyer scan it too.' })}>
        {$_('offers.signedCodeBody', {
            default:
                'No node is answering, so this device keeps the purchase and sends it as soon as one does. The buyer can take this code in and send it too: whichever of you reaches a node first sends it, and the ledger records it once. Until then it is kept under Transactions.',
        })}
    </Explain>
    <div class="button-stack">
        <Button variant="outlined" onclick={copy}>
            <Label>{$_('offers.copy', { default: 'Copy as text' })}</Label>
        </Button>
        <Button variant="raised" onclick={() => dispatch('done')}>
            <Label>{$_('transactions.offerDone', { default: 'Done' })}</Label>
        </Button>
    </div>
</div>

<style>
    .offer-panel {
        display: flex;
        flex-direction: column;
        align-items: center;
        gap: 14px;
        text-align: center;
    }
</style>
