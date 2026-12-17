<script lang="ts">
    /** An `Explain` with a body, for the glossary line's test. */
    import Explain from '../Explain.svelte';

    export let term = '';
</script>

<Explain summary="How much more of a purchase is covered." {term}>The body.</Explain>
