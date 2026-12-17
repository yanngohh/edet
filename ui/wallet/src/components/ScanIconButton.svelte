<script lang="ts">
    /**
     * The QR glyph that sits beside a field a scan can fill. One look
     * everywhere a camera is offered — an address, a network code, a key, a
     * buyer's code — so a member learns it once; the label is what a screen
     * reader and a long-press say it scans. The field beside it is one line,
     * and a textarea only where it takes several codes (the arbiter list,
     * one per line).
     */
    import IconButton from '@smui/icon-button';
    import { createBubbler } from 'svelte/legacy';

    export let label: string;
    export let disabled = false;

    const bubble = createBubbler();
</script>

<IconButton class="material-icons" aria-label={label} title={label} {disabled} onclick={bubble('click')}>qr_code_scanner</IconButton>
