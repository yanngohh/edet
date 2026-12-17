<script lang="ts">
    import AgentAvatar from './AgentAvatar.svelte';
    import { addressOf, memberName } from '../lib/display';
    import { currentActorId } from '../lib/actors';

    export let memberId: number;
    export let size = 24;
    /** Extra text after the name (e.g. a status). */
    export let detail: string = '';
    /** What to call the viewer's own member instead of their address, where
     *  the row is theirs anyway (a contract between them and someone else). */
    export let selfLabel: string = '';
</script>

<span class="member-chip" title={$addressOf(memberId) ?? undefined}>
    <AgentAvatar {memberId} {size} />
    <span class="member-chip-name">{selfLabel && memberId === $currentActorId ? selfLabel : $memberName(memberId)}</span>
    {#if detail}
        <span class="member-chip-detail">{detail}</span>
    {/if}
</span>

<style>
    .member-chip {
        display: inline-flex;
        align-items: center;
        gap: 6px;
        vertical-align: middle;
    }
    .member-chip-name {
        font-weight: 500;
    }
    .member-chip-detail {
        color: var(--mdc-theme-text-secondary-on-surface, #666);
        font-size: 0.85em;
    }
</style>
