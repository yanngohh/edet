<script lang="ts">
    // The form with the kind it builds on the page, so a test reads it.
    import CorridorProposal from '../governance/CorridorProposal.svelte';

    export let mode: 'open' | 'repoint' = 'open';
    let kind: Record<string, unknown> | null = null;
</script>

<CorridorProposal {mode} bind:kind />
<pre data-testid="kind">{JSON.stringify(kind)}</pre>
