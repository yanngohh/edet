<script lang="ts">
    /**
     * **What a boot that could not open the vault says, by cause.** Three
     * causes, three texts: the OS key store did not answer over a vault sealed
     * under its key (`custodyUnavailable`: a fault that usually clears, so
     * trying again comes first and is the main action), the key store holds a
     * key it cannot open (`custodyUnreadable`), or the vault itself did not
     * open. Nothing on this screen writes anything but the member's own
     * "start over", which asks twice: once to show what it does, once to do it.
     */
    import { _ } from 'svelte-i18n';
    import Button, { Label as ButtonLabel } from '@smui/button';

    import { custodyUnavailable, custodyUnreadable } from '../common/vault';

    /** While the member's start-over runs. */
    export let resetting = false;
    export let onRetry: () => void;
    export let onStartOver: () => void;

    let confirmReset = false;
</script>

<div class="full-page-center">
    <div class="flex-column" style="align-items: center; gap: 12px; max-width: 480px; text-align: center;">
        <i class="material-icons" style="font-size: 40px; color: var(--mdc-theme-error, #d32f2f);" aria-hidden="true">{$custodyUnreadable || $custodyUnavailable ? 'phonelink_lock' : 'lock'}</i>
        <p>
            {#if $custodyUnavailable}
                {$_('app.custodyUnavailable', {
                    default:
                        'The key store on this device did not answer, so your vault could not be opened. Nothing has been changed; this is usually a fault that clears on its own. Try again in a moment.',
                })}
            {:else if $custodyUnreadable}
                {$_('app.custodyUnreadable', {
                    default:
                        'This device holds the key that opens your vault, and cannot open it. Usually the phone was restored or reset and the key store that protected it stayed behind; sometimes it is a fault that clears on its own. Nothing has been changed.',
                })}
            {:else}
                {$_('app.vaultError', {
                    default:
                        'The identity vault on this device could not be opened. Your keys are intact but unreadable (corrupt browser storage?). You can try again, or start this device over from your recovery phrase.',
                })}
            {/if}
        </p>
        {#if confirmReset}
            <p class="reset-warning" role="alert">
                {$_('app.resetConfirmBody', {
                    default:
                        'Starting over discards the vault on this device for good, with every identity sealed in it. Your recovery phrase brings an identity back; an identity you hold no phrase or backup file for does not come back.',
                })}
            </p>
        {/if}
        <div class="button-stack">
            <Button variant={$custodyUnavailable ? 'raised' : 'outlined'} disabled={resetting} onclick={onRetry}>
                <ButtonLabel>{$_('app.retryBoot', { default: 'Try again' })}</ButtonLabel>
            </Button>
            {#if confirmReset}
                <Button variant="raised" disabled={resetting} onclick={onStartOver}>
                    <ButtonLabel>{$_('app.resetConfirm', { default: 'Discard it and restore from my phrase' })}</ButtonLabel>
                </Button>
            {:else}
                <Button variant={$custodyUnavailable ? 'outlined' : 'raised'} disabled={resetting} onclick={() => (confirmReset = true)}>
                    <ButtonLabel>{$_('app.resetVault', { default: 'Restore from my recovery phrase' })}</ButtonLabel>
                </Button>
            {/if}
        </div>
    </div>
</div>

<style>
    .reset-warning {
        margin: 0;
        font-size: 0.9rem;
        color: var(--mdc-theme-error, #d32f2f);
    }
</style>
