<script lang="ts">
    /**
     * **The glossary: each concept the wallet names, once, with its one line**
     * (`lib/glossary.ts`), alphabetical by the word in the member's language,
     * and narrowed by a search over the words and their lines. A "see" line in
     * an opened explanation lands here scrolled to its word
     * (`nav.ts::glossaryRequest`), after the shell has put the new section back
     * at its top; a search that would hide that word gives way to it.
     */
    import { onDestroy, tick } from 'svelte';
    import { _, locale } from 'svelte-i18n';
    import Textfield from '@smui/textfield';

    import { GLOSSARY, alphabetical, glossaryAnchor, search } from '../../lib/glossary';
    import { glossaryRequest } from '../../lib/nav';

    /** The shell resets a new section's scroll for 150 ms (`App.svelte`). */
    const AFTER_RESET_MS = 200;

    let shown: string | null = null;
    let query = '';
    let timer: ReturnType<typeof setTimeout> | undefined;

    $: sorted = alphabetical(GLOSSARY, (id) => $_(`glossary.${id}.term`, { default: id }), $locale);
    $: entries = search(
        sorted,
        query,
        (id) => $_(`glossary.${id}.term`, { default: id }),
        (id) => $_(`glossary.${id}.definition`, { default: '' }),
    );

    function scrollTo(id: string): void {
        document.getElementById(glossaryAnchor(id))?.scrollIntoView?.({ block: 'center' });
    }

    async function show(id: string): Promise<void> {
        // Out of the update that ran this first: a search cleared inside it
        // would not reach `entries`, declared above.
        await tick();
        if (!entries.some((e) => e.id === id)) {
            query = '';
            await tick();
        }
        shown = id;
        await tick();
        scrollTo(id);
        clearTimeout(timer);
        timer = setTimeout(() => scrollTo(id), AFTER_RESET_MS);
        glossaryRequest.set(null);
    }

    $: if ($glossaryRequest !== null) void show($glossaryRequest);
    onDestroy(() => clearTimeout(timer));
</script>

<div class="glossary flex-column">
    <span class="setting-label">{$_('glossary.title', { default: 'Glossary' })}</span>
    <p class="intro">{$_('glossary.intro', { default: 'Each thing the wallet shows has one word, defined once here.' })}</p>
    <Textfield
        class="search"
        label={$_('glossary.search', { default: 'Search words' })}
        bind:value={query}
        type="search"
        input$spellcheck="false"
        input$autocapitalize="off"
    />
    {#if entries.length === 0}
        <p class="intro">{$_('glossary.noMatch', { values: { query: query.trim() }, default: `No word matches “${query.trim()}”.` })}</p>
    {/if}
    <dl>
        {#each entries as entry (entry.id)}
            <div class="entry" class:shown={shown === entry.id} id={glossaryAnchor(entry.id)}>
                <dt>{$_(`glossary.${entry.id}.term`, { default: entry.id })}</dt>
                <dd>{$_(`glossary.${entry.id}.definition`, { default: '' })}</dd>
            </div>
        {/each}
    </dl>
</div>

<style>
    .setting-label {
        font-weight: 600;
        margin-bottom: 8px;
        color: var(--mdc-theme-primary);
        font-size: 1.1rem;
    }
    .intro {
        margin: 0 0 8px;
        color: var(--mdc-theme-text-secondary-on-surface, #666);
        line-height: 1.5;
    }
    .glossary :global(.search) {
        width: 100%;
        max-width: var(--edet-measure);
        margin-bottom: 8px;
    }
    dl {
        margin: 0;
        display: flex;
        flex-direction: column;
        gap: 2px;
    }
    .entry {
        padding: 8px 10px;
        border-radius: 6px;
        border-left: 3px solid transparent;
        transition: background 0.3s;
    }
    .entry.shown {
        background: rgba(98, 0, 238, 0.06);
        border-left-color: var(--mdc-theme-primary);
    }
    :global(.dark-theme) .entry.shown {
        background: rgba(255, 255, 255, 0.06);
    }
    dt {
        font-weight: 600;
    }
    dd {
        margin: 2px 0 0;
        line-height: 1.45;
        color: var(--mdc-theme-text-secondary-on-surface, #666);
        max-width: var(--edet-measure);
    }
</style>
