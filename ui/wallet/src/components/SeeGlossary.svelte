<script lang="ts">
    /**
     * **One line inside an opened explanation, pointing at its word** in Help
     * → Glossary (`lib/glossary.ts`). `StatCard` and `Explain` render it under
     * the text they open, never in their resting state and never inside a
     * sentence; one per explanation, so a screen says each word's meaning
     * once.
     */
    import { _ } from 'svelte-i18n';

    import { openGlossary } from '../lib/nav';

    /** A glossary id. */
    export let term: string;

    $: word = $_(`glossary.${term}.term`, { default: term });
</script>

<button type="button" class="see-glossary" on:click={() => openGlossary(term)}>
    <i class="material-icons" aria-hidden="true">menu_book</i>
    <span>{$_('glossary.see', { values: { term: word }, default: `See “${word}” in the Glossary` })}</span>
</button>

<style>
    .see-glossary {
        display: inline-flex;
        align-items: center;
        gap: 6px;
        background: none;
        border: none;
        padding: 4px 0 0;
        margin: 0;
        font: inherit;
        font-size: 0.82rem;
        color: var(--mdc-theme-primary);
        cursor: pointer;
        text-align: left;
    }
    .see-glossary i {
        font-size: 16px;
    }
    .see-glossary:hover span,
    .see-glossary:focus-visible span {
        text-decoration: underline;
    }
</style>
