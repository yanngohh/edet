<script lang="ts">
    /**
     * The buttons of a decision that signs, or — while the signature is being
     * made and sent — a throbber in their place.
     *
     * A disabled button that stays where it was reads as a tap that did
     * nothing, and signing checks the request, signs it and waits on the node,
     * which takes long enough to notice. The buttons come back when it is
     * over (or refused, in which case the error says so).
     */
    import { _ } from 'svelte-i18n';
    import CircularProgress from '@smui/circular-progress';

    export let working = false;
    /** The narrowest a button may get before they stack (see `.button-stack`). */
    export let min = '14rem';
</script>

{#if working}
    <div class="signing" role="status" aria-live="polite">
        <CircularProgress class="circular-progress" indeterminate />
        <span>{$_('requests.signing', { default: 'Signing…' })}</span>
    </div>
{:else}
    <div class="button-stack" style={`--button-min: ${min}`}>
        <slot />
    </div>
{/if}

<style>
    .signing {
        display: flex;
        align-items: center;
        justify-content: center;
        gap: 12px;
        min-height: 56px;
        color: var(--mdc-theme-text-secondary-on-surface, #666);
    }
</style>
