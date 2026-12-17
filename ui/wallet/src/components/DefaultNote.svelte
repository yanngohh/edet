<script lang="ts">
    /**
     * **A counterparty's open default, on the request that would leave it
     * owing** (`lib/inDefault.ts`): how much is unpaid, and since when where
     * this device can tell. Its own line, under the request's figures.
     */
    import { _ } from 'svelte-i18n';

    import { inDefaultPhrase, type InDefault } from '../lib/inDefault';
    import { memberName } from '../lib/display';
    import { epochDate } from '../lib/epoch';
    import { formatNumber } from '../common/functions';

    export let member: number;
    export let known: InDefault;
</script>

<p class="default-note">{inDefaultPhrase($memberName(member), known, $_, (n) => formatNumber(n), $epochDate)}</p>

<style>
    .default-note {
        margin: 0;
        font-size: 0.85rem;
        line-height: 1.45;
        color: #c62828;
    }
    :global(.dark-theme) .default-note {
        color: #ef9a9a;
    }
</style>
