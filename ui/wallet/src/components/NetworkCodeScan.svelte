<script lang="ts">
    /**
     * The `custom` network's node field, with the QR glyph beside it: a scan
     * fills the three fields of the DRAFT the screen is editing (the node URLs
     * here, the chain id and the fingerprint below, `lib/networkDraft.ts`)
     * instead of typing them. A scan only FILLS: nothing reaches the network
     * declaration until the member reads the fields and presses Continue or
     * Apply, and nothing is submitted, signed or trusted by the scan itself —
     * the code is the same out-of-band declaration the typed fields are, from
     * whoever runs the network, and a code that does not parse fills nothing.
     */
    import { createEventDispatcher } from 'svelte';
    import { _ } from 'svelte-i18n';
    import Textfield from '@smui/textfield';
    import QrScanner from './QrScanner.svelte';
    import ScanIconButton from './ScanIconButton.svelte';
    import { parseNetworkCode, type NetworkCode } from '../lib/networks';

    /** The draft's node URLs, one per line (bound). */
    export let nodes: string;
    /** The button that writes the draft: the first-run step's Continue, or Settings' Apply. */
    export let action: 'continue' | 'apply' = 'continue';

    const dispatch = createEventDispatcher<{ scanned: NetworkCode }>();
    let scanning = false;
    let state: 'idle' | 'filled' | 'bad' = 'idle';

    /** Read a scanned code into the draft. Exported for its test. */
    export function readCode(text: string): void {
        scanning = false;
        const code = parseNetworkCode(text);
        if (!code) {
            state = 'bad';
            return;
        }
        nodes = code.nodes.join('\n');
        dispatch('scanned', code);
        state = 'filled';
    }
</script>

<div class="network-scan">
    <div class="field-row">
        <Textfield
            textarea
            label={$_('settings.connection.nodes', { default: 'Node URLs (one per line)' })}
            bind:value={nodes}
            style="flex: 1; min-width: 0;"
            input$spellcheck="false"
            input$autocapitalize="off"
        />
        <ScanIconButton
            label={$_('settings.connection.scan', { default: 'Scan a network code' })}
            on:click={() => ((scanning = true), (state = 'idle'))}
        />
    </div>
    {#if state === 'filled'}
        <span class="hint">
            {#if action === 'apply'}
                {$_('settings.connection.scanFilledApply', {
                    default: 'Filled in below. Nothing changes until you apply it — check the fields first.',
                })}
            {:else}
                {$_('settings.connection.scanFilled', {
                    default: 'Filled in below. Check the fields, then continue — nothing was submitted.',
                })}
            {/if}
        </span>
    {:else if state === 'bad'}
        <span class="hint bad">
            {$_('settings.connection.scanBad', {
                default: 'That is not a network code, so nothing was filled in.',
            })}
        </span>
    {/if}
</div>

{#if scanning}
    <QrScanner
        title={$_('settings.connection.scanTitle', { default: 'Scan a network code' })}
        on:scanned={(e) => readCode(e.detail)}
        on:close={() => (scanning = false)}
    />
{/if}

<style>
    .network-scan {
        display: flex;
        flex-direction: column;
        gap: 6px;
    }
    .field-row {
        display: flex;
        align-items: flex-end;
        gap: 2px;
    }
    .hint {
        font-size: 0.9rem;
        color: var(--mdc-theme-text-secondary-on-surface);
    }
    .hint.bad {
        color: var(--mdc-theme-error, #b00020);
    }
</style>
