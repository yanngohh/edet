<script lang="ts">
    /**
     * A section of a page that opens and closes: a title and a chevron, and
     * its body only when asked for.
     *
     * For a page that carries several different jobs (a vault's status, a
     * passphrase, a backup file, what to do when a key is lost): one screen of
     * all of them at once is a wall, and tabs do not fit a phone's width. A
     * native `<details>`, so it needs no script to open and reads correctly to
     * a screen reader.
     */
    export let title: string;
    export let open = false;
    /** The fold IS a card's title: drawn as a card of settings titles itself
     *  (`.setting-label`), with no rule above it. */
    export let heading = false;
</script>

<details class="fold" class:heading bind:open>
    <summary>
        <span class="fold-title">{title}</span>
        <i class="material-icons chevron" aria-hidden="true">expand_more</i>
    </summary>
    <div class="fold-body">
        <slot />
    </div>
</details>

<style>
    .fold {
        border-top: 1px solid var(--mdc-theme-text-hint-on-background, rgba(0, 0, 0, 0.12));
    }
    :global(.dark-theme) .fold {
        border-top-color: rgba(255, 255, 255, 0.1);
    }
    summary {
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: 12px;
        padding: 12px 0;
        cursor: pointer;
        list-style: none;
    }
    summary::-webkit-details-marker {
        display: none;
    }
    .fold-title {
        font-weight: 600;
        font-size: 1rem;
    }
    .chevron {
        color: var(--mdc-theme-text-secondary-on-surface, #666);
        transition: transform 0.2s;
    }
    details[open] > summary .chevron {
        transform: rotate(180deg);
    }
    .fold.heading {
        border-top: none;
    }
    .fold.heading > summary {
        padding: 0;
    }
    .fold.heading .fold-title {
        color: var(--mdc-theme-primary);
        font-size: 1.1rem;
    }
    .fold.heading > .fold-body {
        padding: 12px 0 0;
    }
    .fold-body {
        display: flex;
        flex-direction: column;
        gap: 12px;
        padding: 0 0 16px;
    }
</style>
