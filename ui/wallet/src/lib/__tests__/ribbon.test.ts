/**
 * The offline ribbon covers nothing.
 *
 * It was fixed over the top edge, above the app bar: the menu button and half
 * the screen's title were under it for as long as the wallet was offline.
 * Layout is not computed under jsdom, so this holds the two halves of the fix
 * apart: the action publishes the ribbon's measured height, and every layer
 * fixed at the top edge (the frame the app bar and the drawer sit in, the
 * full-page screens, the overlays) starts below it.
 */
import { readFileSync, readdirSync, statSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { RIBBON_VAR, reserveTop } from '../ribbon';

const SRC = join(dirname(fileURLToPath(import.meta.url)), '..', '..');
const GLOBAL_CSS = join(SRC, '..', 'public', 'global.css');

function ribbon(height: number): HTMLElement {
    const node = document.createElement('div');
    Object.defineProperty(node, 'offsetHeight', { configurable: true, get: () => height });
    document.body.appendChild(node);
    return node;
}

describe('reserveTop', () => {
    afterEach(() => {
        vi.unstubAllGlobals();
        document.documentElement.style.removeProperty(RIBBON_VAR);
        document.body.innerHTML = '';
    });

    it('publishes the ribbon height while mounted and takes it back when the ribbon goes', () => {
        const node = ribbon(58);
        const action = reserveTop(node);
        expect(document.documentElement.style.getPropertyValue(RIBBON_VAR)).toBe('58px');
        action.destroy();
        expect(document.documentElement.style.getPropertyValue(RIBBON_VAR)).toBe('');
    });

    it('follows the ribbon when its text wraps or the phone turns', () => {
        let height = 36;
        const node = document.createElement('div');
        Object.defineProperty(node, 'offsetHeight', { configurable: true, get: () => height });
        let resized: (() => void) | null = null;
        const observe = vi.fn();
        const disconnect = vi.fn();
        vi.stubGlobal(
            'ResizeObserver',
            class {
                constructor(cb: () => void) {
                    resized = cb;
                }
                observe = observe;
                disconnect = disconnect;
            },
        );
        const action = reserveTop(node);
        expect(observe).toHaveBeenCalledWith(node, { box: 'border-box' });
        expect(document.documentElement.style.getPropertyValue(RIBBON_VAR)).toBe('36px');
        height = 74;
        resized!();
        expect(document.documentElement.style.getPropertyValue(RIBBON_VAR)).toBe('74px');
        action.destroy();
        expect(disconnect).toHaveBeenCalled();
        expect(document.documentElement.style.getPropertyValue(RIBBON_VAR)).toBe('');
    });
});

/** Every `.svelte` file under `src`, and the global stylesheet. */
function stylesheets(): Array<[string, string]> {
    const out: Array<[string, string]> = [[GLOBAL_CSS, readFileSync(GLOBAL_CSS, 'utf8')]];
    const walk = (dir: string) => {
        for (const name of readdirSync(dir)) {
            const path = join(dir, name);
            if (name === '__tests__' || name === 'node_modules') continue;
            if (statSync(path).isDirectory()) walk(path);
            else if (name.endsWith('.svelte')) out.push([path, readFileSync(path, 'utf8')]);
        }
    };
    walk(SRC);
    return out;
}

describe('the layers at the top edge', () => {
    it('the ribbon publishes its height, and the frame the app bar and drawer sit in takes it as its top inset', () => {
        const app = readFileSync(join(SRC, 'App.svelte'), 'utf8');
        expect(app).toMatch(/class="connection-banner"[^>]*use:reserveTop/);
        const frame = app.match(/\.drawer-frame \{([^{}]*)\}/)?.[1] ?? '';
        expect(frame).toMatch(/--edet-inset-t:[^;]*var\(--edet-ribbon/);
        // The bar, the drawer, its scrim and the scrolling content are all
        // placed from `--edet-bar`, which is built on that inset.
        expect(frame).toMatch(/--edet-bar: calc\(56px \+ var\(--edet-inset-t\)\)/);
    });

    it('every fixed layer that starts at the top edge starts below the ribbon', () => {
        const unpadded: string[] = [];
        for (const [path, text] of stylesheets()) {
            for (const m of text.matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
                const [, selector, body] = m;
                if (!/position:\s*fixed/.test(body)) continue;
                if (!/(^|[\s;])(top|inset):\s*0(px)?\s*;/.test(body)) continue;
                if (selector.includes('.connection-banner')) continue;
                if (!body.includes('--edet-ribbon')) unpadded.push(`${path}: ${selector.trim()}`);
            }
        }
        expect(unpadded).toEqual([]);
    });
});
