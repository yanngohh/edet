<script lang="ts">
    import SigningRow from '../SigningRow.svelte';

    export let working = false;
</script>

<SigningRow {working}>
    <button type="button">Sign</button>
    <button type="button">Decline</button>
</SigningRow>
