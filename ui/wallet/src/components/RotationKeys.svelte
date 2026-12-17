<script lang="ts">
    /**
     * **What a guardian recovery hands a membership to**, on the request card
     * a guardian signs (`Requests.svelte`): the new key or keys in full, as the
     * member's new device shows its own (`PendingKeyWallet`), and the one
     * check that protects the member — read them back with the member out of
     * band before signing. The summary line names only the member; a guardian
     * who signs on it alone hands their standing and debts to whoever opened
     * the request.
     */
    import { _ } from 'svelte-i18n';

    import { rotationKeys } from '../lib/txSummary';
    import { memberName } from '../lib/display';

    export let tx: Record<string, any>;

    $: rotation = rotationKeys(tx);
    $: who = rotation ? $memberName(rotation.member) : '';
</script>

{#if rotation}
    <div class="rotation-keys">
        <span class="rotation-label">
            {$_('requests.rotationKeys', { values: { member: who }, default: `The new key this request moves ${who} to:` })}
        </span>
        {#each rotation.keys as key}
            <code class="rotation-key">{key}</code>
        {/each}
        <span class="rotation-check">
            {$_('requests.rotationCheck', {
                values: { member: who },
                default: `Confirm this key with ${who} in person or on a call before you sign: whoever holds it becomes ${who}, with their standing and their debts.`,
            })}
        </span>
    </div>
{/if}

<style>
    .rotation-keys {
        display: flex;
        flex-direction: column;
        gap: 6px;
        padding: 10px 12px;
        border-radius: 6px;
        border: 1px solid var(--mdc-theme-text-hint-on-background, rgba(0, 0, 0, 0.2));
        font-size: 0.9rem;
    }
    .rotation-key {
        font-family: monospace;
        word-break: break-all;
        font-size: 0.85rem;
    }
    .rotation-check {
        color: var(--mdc-theme-text-secondary-on-surface, #666);
        line-height: 1.45;
    }
</style>
