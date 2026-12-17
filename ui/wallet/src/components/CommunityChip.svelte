<script lang="ts">
    /**
     * **The community as a party**, where a contract's parties are drawn: a
     * share of a default is owed to it, not to its own debtor
     * (`due.ts::legOwedToCommunity`). Drawn like a member's chip, with the
     * Community section's icon in place of an avatar.
     */
    import { _ } from 'svelte-i18n';

    export let size = 24;
</script>

<span class="community-chip">
    <i class="material-icons" aria-hidden="true" style="font-size: {size}px">groups</i>
    <span class="community-chip-name">{$_('contracts.theCommunity', { default: 'the community' })}</span>
</span>

<style>
    .community-chip {
        display: inline-flex;
        align-items: center;
        gap: 6px;
        vertical-align: middle;
    }
    .community-chip .material-icons {
        color: var(--mdc-theme-text-secondary-on-surface, #666);
    }
    .community-chip-name {
        font-weight: 500;
    }
</style>
