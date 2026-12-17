<script lang="ts">
    /**
     * **A pay QR that declares the validator set is asked about, never
     * obeyed.**
     *
     * The set decides whose signatures count, so it is learnt only from a
     * declaration (`vouch.ts`), and a member's pay QR is one of them: a wallet
     * on a `custom` network with no set of its own, or one past the age limit,
     * can take the seller's. But
     * what the QR declares is the seller's word, and a fingerprint no honest
     * node serves pins the wallet to a set nothing will ever confirm, until the
     * member edits it by hand. So the member is shown what the code declares
     * and where it is changed, and decides; nothing is written before.
     *
     * **The same confirmation asks before the wallet re-checks the set it
     * already declares** (`declared`, from Settings): the fingerprint shown is
     * the member's own, and accepting replaces the stale set it descends from, if a node serves the fingerprint.
     */
    import { _ } from 'svelte-i18n';
    import Button, { Label } from '@smui/button';

    /** The fingerprint the code declares. */
    export let fingerprint: string;
    /** The chain it declares it for: the wallet's own, or it is not offered. */
    export let chain: string;
    /** It would replace a set past the age limit rather than none. */
    export let stale = false;
    /** The fingerprint is the one this wallet already declares, to be
     *  re-checked rather than a code's offer. */
    export let declared = false;
    export let onAccept: () => void;
    export let onDismiss: () => void;
</script>

<div
    class="anchor-offer"
    role="group"
    aria-label={declared
        ? $_('addressInput.recheckSummary', { default: 'Re-check the validators your wallet counts.' })
        : $_('addressInput.anchorSummary', { default: 'This code also names the validators your wallet counts.' })}
>
    <span class="summary">
        <i class="material-icons" aria-hidden="true">verified_user</i>
        {#if declared}
            {$_('addressInput.recheckSummary', { default: 'Re-check the validators your wallet counts.' })}
        {:else}
            {$_('addressInput.anchorSummary', { default: 'This code also names the validators your wallet counts.' })}
        {/if}
    </span>
    <span class="body">
        {#if declared}
            {$_('addressInput.recheckBody', {
                values: { chain },
                default: `Your wallet declares this set for ${chain}. The one it holds was last confirmed more than a month ago, so nothing it reads can be confirmed. Re-checking takes the set your nodes serve under this fingerprint in place of that one, and changes nothing if none serves it. Go on only if you still trust whoever gave you the fingerprint as you would whoever runs the network.`,
            })}
        {:else if stale}
            {$_('addressInput.anchorBodyStale', {
                values: { chain },
                default: `It declares their set for ${chain}. The one your wallet holds for this network was last confirmed more than a month ago, so nothing it reads can be confirmed until a fresh one is declared. Use it only if you trust whoever showed you this code as you would whoever runs the network: a wrong one confirms nothing until you change it, in Settings beside the chain id.`,
            })}
        {:else}
            {$_('addressInput.anchorBody', {
                values: { chain },
                default: `It declares their set for ${chain}, and your wallet has none for this network yet, so nothing it reads can be confirmed until one is set. Use it only if you trust whoever showed you this code as you would whoever runs the network: a wrong one confirms nothing until you change it, in Settings beside the chain id.`,
            })}
        {/if}
    </span>
    <code class="fingerprint">{fingerprint}</code>
    <div class="button-stack">
        <Button variant="outlined" onclick={onDismiss}>
            <Label>{$_('addressInput.anchorDismiss', { default: 'Not now' })}</Label>
        </Button>
        <Button variant="raised" onclick={onAccept}>
            <Label>
                {#if declared}
                    {$_('addressInput.recheckUse', { default: 'Re-check' })}
                {:else}
                    {$_('addressInput.anchorUse', { default: 'Use this set' })}
                {/if}
            </Label>
        </Button>
    </div>
</div>

<style>
    .anchor-offer {
        display: flex;
        flex-direction: column;
        gap: 6px;
        margin-top: 6px;
        padding: 10px 12px;
        border-radius: 8px;
        border: 1px solid var(--mdc-theme-primary, #1565c0);
        font-size: 0.85rem;
        line-height: 1.45;
    }
    .summary {
        display: inline-flex;
        align-items: center;
        gap: 6px;
        font-weight: 600;
    }
    .summary i {
        font-size: 18px;
        color: var(--mdc-theme-primary, #1565c0);
    }
    .body {
        color: var(--mdc-theme-text-secondary-on-surface, #666);
    }
    .fingerprint {
        font-size: 0.8rem;
        word-break: break-all;
    }
</style>
