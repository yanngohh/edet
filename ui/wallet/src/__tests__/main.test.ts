/**
 * **The entry mounts the app the way Svelte 5 mounts a component.** A `new
 * App({ target })` left from Svelte 4 throws before anything renders, and the
 * page stays blank in the browser and in the APK alike; no other test loads
 * `main.ts`. The app is a stub here: the entry's one job is to put it in
 * `#app`.
 *
 * Mutation that bites: `new App({ target })` in place of `mount(App, ...)`.
 */
import { expect, it, vi } from 'vitest';

vi.mock('../App.svelte', async () => ({ default: (await import('./fixtures/Mounted.svelte')).default }));

it('puts the app in #app', async () => {
    document.body.innerHTML = '<div id="app"></div>';
    await import('../main');
    expect(document.getElementById('app')?.textContent).toBe('mounted');
});
