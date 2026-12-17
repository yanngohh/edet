<script lang="ts">
    /**
     * SMUI's `Slider` that measures its track again whenever it changes size.
     *
     * MDC caches the track's rectangle, and the thumb is placed from that
     * copy. Anything that moves the track afterwards — a rotation, a page
     * opening while it is still laying out, the content above it changing
     * height, a fold opening — leaves the thumb where the OLD width put it,
     * off the end of the value bar that was redrawn. The root listener
     * (`App.svelte`) tells sliders about a resize a frame after it fires,
     * which on a rotation is before the new geometry has settled; this reads
     * the box again once it HAS changed, from the one place that knows: the
     * slider's own element.
     *
     * A range slider (`range`) binds `start`/`end`; a single one binds `value`.
     *
     * SMUI reads `disabled` into the slider once, at mount, and passes no later
     * change on, so one enabled after mounting would ignore every press. The
     * slider is mounted again whenever `disabled` changes; the bound values
     * carry over.
     */
    import Slider from '@smui/slider';
    import { onMount } from 'svelte';
    import { createBubbler } from 'svelte/legacy';

    export let range = false;
    /** No filled part from the left: for a value that is an offset either side
     *  of a middle, where a bar from the minimum would read as an amount. */
    export let plain = false;
    export let value: number | undefined = undefined;
    export let start: number | undefined = undefined;
    export let end: number | undefined = undefined;
    export let disabled = false;

    let slider: { layout: () => void } | undefined;
    let host: HTMLDivElement;
    const bubble = createBubbler();

    onMount(() => {
        const layout = () => slider?.layout();
        const raf = requestAnimationFrame(() => requestAnimationFrame(layout));
        const observer = typeof ResizeObserver !== 'undefined' ? new ResizeObserver(layout) : null;
        observer?.observe(host);
        return () => {
            cancelAnimationFrame(raf);
            observer?.disconnect();
        };
    });
</script>

<div class="slider-host" class:plain bind:this={host}>
    {#key disabled}
        {#if range}
            <Slider bind:this={slider} range bind:start bind:end {disabled} {...$$restProps} onSMUISliderInput={bubble('SMUISliderInput')} onSMUISliderChange={bubble('SMUISliderChange')} />
        {:else}
            <Slider bind:this={slider} bind:value {disabled} {...$$restProps} onSMUISliderInput={bubble('SMUISliderInput')} onSMUISliderChange={bubble('SMUISliderChange')} />
        {/if}
    {/key}
</div>

<style>
    .slider-host {
        width: 100%;
    }
    .slider-host.plain :global(.mdc-slider__track--active_fill) {
        border-color: transparent;
    }
</style>
