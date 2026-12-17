<script lang="ts">
    /**
     * Whether validators holding more than a third of the voting power signed
     * the figures beside this mark (`lib/confirm.ts`). `null` while asking.
     *
     * **Confirmed is the normal state and is not written.** A mark appears
     * where something is wrong or missing — the figures are not confirmed, or
     * the validators signed different ones — so it is seen. The Network section,
     * whose subject is the confirmation, asks for it (`showConfirmed`).
     *
     * An unconfirmed mark names its cause where the cause is standing and
     * this device's own (`node.ts::unconfirmedCause`): a wallet declared with
     * nodes of too few validators, or with no set, read "not confirmed" on
     * every figure as if the validators had refused, when nothing they sign
     * can ever reach this device. The explanation and the way out are said
     * once, under Network (`NetworkTrust`); the mark only points there.
     */
    import { _ } from 'svelte-i18n';

    import type { Confirmation } from '../lib/confirm';
    import { currentActorId } from '../lib/actors';
    import { unconfirmedCause } from '../lib/node';

    export let status: Confirmation | null = null;
    /**
     * The figures are another account's, which a node serves only to a reader
     * with an account of its own (`confirm.ts::confirmMember`): on a device
     * with none yet that is why they stay unconfirmed, and it is said.
     */
    export let account = false;
    export let showConfirmed = false;
</script>

{#if status === 'confirmed' && showConfirmed}
    <span class="mark confirmed" title={$_('confirm.confirmedHelp', { default: 'Validators holding more than a third of the voting power signed these figures.' })}>
        ✓ {$_('confirm.confirmed', { default: 'Confirmed' })}
    </span>
{:else if status === 'contradicted'}
    <span class="mark contradicted" role="alert">
        ⚠ {$_('confirm.contradicted', { default: 'The validators signed different figures — do not act on these' })}
    </span>
{:else if status === 'unconfirmed'}
    <span class="mark unconfirmed">
        {#if account && $currentActorId === null}
            {$_('confirm.unconfirmedNoAccount', { default: 'Not confirmed: this device has no account to read them with yet' })}
        {:else if $unconfirmedCause === 'lowPower'}
            {$_('confirm.unconfirmedLowPower', { default: 'Not confirmed: your app reads too few validators' })}
        {:else if $unconfirmedCause === 'staleSet'}
            {$_('confirm.unconfirmedStaleSet', { default: 'Not confirmed: the validator set is stale' })}
        {:else if $unconfirmedCause === 'noSet'}
            {$_('confirm.unconfirmedNoSet', { default: 'Not confirmed: no validator set declared' })}
        {:else}
            {$_('confirm.unconfirmed', { default: 'Not confirmed by the validators' })}
        {/if}
    </span>
{/if}

<style>
    .mark {
        font-size: 0.78rem;
        white-space: nowrap;
    }
    .confirmed {
        color: #2e7d32;
    }
    .contradicted {
        color: #d32f2f;
        font-weight: 600;
        white-space: normal;
    }
    .unconfirmed {
        color: var(--mdc-theme-text-secondary-on-surface, #888);
        white-space: normal;
    }
</style>
