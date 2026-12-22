/**
 * The room the offline ribbon takes at the top of the screen.
 *
 * The ribbon is fixed over the top edge, and so are the app bar (its menu
 * button and its title), the drawer below it, the full-page screens and the
 * overlays: drawn over them, it hid the one button that opens the navigation
 * for as long as the wallet was offline. Its height is not a constant (the
 * "read on" line wraps on a phone, and the system bar's inset is part of it),
 * so it is measured, and published on the root as `--edet-ribbon`: the frame
 * takes it as its top inset, and every layer that starts at the top edge pads
 * it. It is removed with the ribbon, and nothing moves while the node answers.
 */
export const RIBBON_VAR = '--edet-ribbon';

/** Svelte action for the ribbon element: publishes its height while it is mounted. */
export function reserveTop(node: HTMLElement): { destroy(): void } {
    const root = document.documentElement;
    const publish = () => root.style.setProperty(RIBBON_VAR, `${node.offsetHeight}px`);
    publish();
    // The border box: the system inset is padding, and turning the phone
    // changes it without changing the text.
    const observer = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(publish);
    observer?.observe(node, { box: 'border-box' });
    return {
        destroy() {
            observer?.disconnect();
            root.style.removeProperty(RIBBON_VAR);
        },
    };
}
