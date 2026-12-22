/**
 * **Stop asks first; start does not; removing the node asks first and leaves
 * it running.**
 *
 * Stop: the button opens a confirmation saying what a stopped node no longer
 * does, and only its Stop asks the service to stop; Cancel leaves it running.
 * Start is an explicit act of its own, with nothing to warn about, offered
 * only while the node is stopped.
 *
 * Remove (Settings): a confirmation saying the node and its service are left
 * as they are, and only its Remove forgets the node; Cancel keeps it.
 *
 * Mutations that bite: call `stopNode` from the first button (a validator
 * stops with nobody asked); offer Stop on a stopped node or Start on a running
 * one; call `forgetNodeHost` from the first Remove.
 */
import { beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { addMessages, init } from 'svelte-i18n';
import { fireEvent, render, waitFor } from '@testing-library/svelte';

const { readNode, stopNode, startNode, forgetNodeHost } = vi.hoisted(() => ({
    readNode: vi.fn(),
    stopNode: vi.fn(async () => {}),
    startNode: vi.fn(async () => {}),
    forgetNodeHost: vi.fn(async () => {}),
}));
vi.mock('../../lib/nodeHost', async (orig) => ({
    ...(await orig<typeof import('../../lib/nodeHost')>()),
    readNode,
    stopNode,
    startNode,
    forgetNodeHost,
    nodeHalts: vi.fn(async () => ({ lines: [], note: null })),
    nodeLog: vi.fn(async () => ({ lines: [], note: null })),
}));

import NodeScreen from '../node/NodeScreen.svelte';
import NodeHostSettings from '../NodeHostSettings.svelte';
import { nodeHost, nodeHostSupported, type NodeReading } from '../../lib/nodeHost';

const NOW = Math.floor(Date.now() / 1000);

const running: NodeReading = {
    now_secs: NOW,
    unit: {
        load: 'loaded',
        active: 'active',
        sub: 'running',
        main_pid: 4242,
        started_secs: NOW - 60,
        exited_secs: null,
        exit_code: '',
        exit_status: 0,
        result: 'success',
    },
    unit_error: null,
    command: { home: '/var/lib/edet', client_port: 7001, metrics_port: null, halt_at: null },
    command_problem: null,
    health: { status: 200, halted_at_height: null, error: null, reason: null },
    metrics: null,
    status: { height: 42, modified_secs: NOW, chain_id: 'edet-dev' },
    protocol: 25,
};

const stopped: NodeReading = {
    ...running,
    unit: { ...running.unit!, active: 'inactive', sub: 'dead', main_pid: 0, exited_secs: NOW - 5, exit_code: 'killed', exit_status: 15 },
    health: null,
};

beforeAll(() => {
    addMessages('en', {});
    init({ fallbackLocale: 'en', initialLocale: 'en' });
});

beforeEach(() => {
    readNode.mockReset();
    stopNode.mockClear();
    startNode.mockClear();
    forgetNodeHost.mockClear();
    nodeHost.set({ unit: 'edet-node.service', scope: 'user' });
    nodeHostSupported.set(true);
});

const button = (root: ParentNode, text: string) =>
    [...root.querySelectorAll('button')].find((b) => b.textContent?.trim() === text) as HTMLButtonElement | undefined;

describe('Stop', () => {
    it('asks first, and only the confirmation stops the node; Cancel leaves it running', async () => {
        readNode.mockResolvedValue(running);
        const { container, findByText } = render(NodeScreen);
        await findByText('Committing blocks');
        expect(button(container, 'Start')).toBeUndefined();

        await fireEvent.click(button(container, 'Stop')!);
        const dialog = container.ownerDocument.querySelector('[role="alertdialog"]') as HTMLElement;
        expect(dialog).not.toBeNull();
        expect(dialog.textContent).toContain('Stop the node?');
        expect(dialog.textContent).toContain('commits no blocks and answers nothing');
        expect(stopNode).not.toHaveBeenCalled();

        await fireEvent.click(button(dialog, 'Cancel')!);
        expect(container.ownerDocument.querySelector('[role="alertdialog"]')).toBeNull();
        expect(stopNode).not.toHaveBeenCalled();

        await fireEvent.click(button(container, 'Stop')!);
        const again = container.ownerDocument.querySelector('[role="alertdialog"]') as HTMLElement;
        await fireEvent.click(button(again, 'Stop')!);
        await waitFor(() => expect(stopNode).toHaveBeenCalledTimes(1));
        expect(startNode).not.toHaveBeenCalled();
    });

    it('is not offered on a stopped node, and Start starts it with nothing to confirm', async () => {
        readNode.mockResolvedValue(stopped);
        const { container, findByText } = render(NodeScreen);
        await findByText('Stopped');
        expect(container.textContent).toContain('It was ended from outside, as Stop ends it.');
        expect(button(container, 'Stop')).toBeUndefined();

        await fireEvent.click(button(container, 'Start')!);
        await waitFor(() => expect(startNode).toHaveBeenCalledTimes(1));
        expect(container.ownerDocument.querySelector('[role="alertdialog"]')).toBeNull();
        expect(stopNode).not.toHaveBeenCalled();
    });

    it('shows systemd\'s refusal in its own words', async () => {
        readNode.mockResolvedValue(stopped);
        startNode.mockRejectedValueOnce(new Error('Interactive authentication required.'));
        const { container, findByText } = render(NodeScreen);
        await findByText('Stopped');
        await fireEvent.click(button(container, 'Start')!);
        await findByText('Not started: Interactive authentication required.');
    });
});

describe('Remove, under Settings', () => {
    it('asks first, says the node is left as it is, and Cancel keeps it', async () => {
        const { container } = render(NodeHostSettings);
        await fireEvent.click(button(container, 'Remove')!);
        const dialog = container.ownerDocument.querySelector('[role="alertdialog"]') as HTMLElement;
        expect(dialog.textContent).toContain('The node and its service are left as they are');
        await fireEvent.click(button(dialog, 'Cancel')!);
        expect(forgetNodeHost).not.toHaveBeenCalled();
        expect(container.ownerDocument.querySelector('[role="alertdialog"]')).toBeNull();

        await fireEvent.click(button(container, 'Remove')!);
        const again = container.ownerDocument.querySelector('[role="alertdialog"]') as HTMLElement;
        await fireEvent.click(button(again, 'Remove')!);
        await waitFor(() => expect(forgetNodeHost).toHaveBeenCalledTimes(1));
    });

    it('is not offered where this app cannot watch a node', () => {
        nodeHostSupported.set(false);
        const { container } = render(NodeHostSettings);
        expect(container.textContent?.trim()).toBe('');
    });
});
