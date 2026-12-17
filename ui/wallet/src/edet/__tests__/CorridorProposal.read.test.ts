/**
 * **The opening form builds no vote from a node it cannot believe.** A node
 * that serves the partner's real set under a header signed by a key outside
 * it, at an absurd height, used to have the form build an opening that
 * recorded that height; no set or unit update could then pass it and the
 * corridor lapsed. The form reads every node it is given and builds only
 * from what the set those answers name vouches for, at the smallest height.
 *
 * Mutation that bites: build from the first answer's own header again
 * (`readPartner(body, header height)`); the absurd height is proposed.
 */
import { beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { addMessages, init } from 'svelte-i18n';
import { fireEvent, render, waitFor } from '@testing-library/svelte';

const partnerAnswer = vi.fn();
vi.mock('../../lib/api', async (orig) => ({
    ...(await orig<typeof import('../../lib/api')>()),
    partnerAnswer: (...args: unknown[]) => partnerAnswer(...args),
}));

import Host from './CorridorProposalHost.svelte';
import { corridorsList, networkView } from '../../lib/node';
import { bytesToHex, derivePublicKey } from '../../lib/crypto';
import { PARTNER, partnerAnswerOf } from '../../lib/__tests__/helpers/corridor';
import en from '../../locales/en.json';

const secrets = [1, 2, 3].map((i) => new Uint8Array(32).fill(0x40 + i));
const outsider = new Uint8Array(32).fill(0x7f);
const body = {
    chain_id: PARTNER,
    validators: secrets.map((s) => ({ consensus_key: bytesToHex(derivePublicKey(s)), power: 1 })),
};
const unit = { chain_id: PARTNER, v_base_minor: 1_000_000 };
const ABSURD = Number.MAX_SAFE_INTEGER;

beforeAll(() => {
    addMessages('en', en as any);
    init({ fallbackLocale: 'en', initialLocale: 'en' });
});

beforeEach(() => {
    partnerAnswer.mockReset();
    networkView.set({ chain_id: 'edet-ours', epoch: 3 } as any);
    corridorsList.set([]);
});

/** Serve `byNode[url]` as each node's answers: [set signer, height] pairs. */
function serve(byNode: Record<string, [Uint8Array, number]>) {
    partnerAnswer.mockImplementation(async (url: string, path: string) => {
        const at = byNode[url];
        if (!at) throw new Error(`${url}: unreachable`);
        return partnerAnswerOf(url, path, path === '/corridor/unit' ? unit : body, at[0], at[1]);
    });
}

async function readWith(nodes: string): Promise<{ container: HTMLElement; kind: () => any }> {
    const { container, getByTestId } = render(Host, { props: { mode: 'open' } });
    const inputs = [...container.querySelectorAll('input')];
    await fireEvent.input(inputs[0], { target: { value: PARTNER } });
    await fireEvent.input(inputs[1], { target: { value: nodes } });
    const button = [...container.querySelectorAll('button')].find((b) => b.textContent?.trim() === 'Read its validators')!;
    await fireEvent.click(button);
    await waitFor(() => expect(partnerAnswer).toHaveBeenCalled());
    await waitFor(() => expect(button.disabled).toBe(false));
    return { container, kind: () => JSON.parse(getByTestId('kind').textContent ?? 'null') };
}

describe('the opening form, reading the partner', () => {
    it('builds nothing from one node whose header a key outside the set signed at an absurd height', async () => {
        serve({ 'http://liar:7001': [outsider, ABSURD] });
        const { container, kind } = await readWith('http://liar:7001');
        await waitFor(() => expect(container.textContent).toContain('No node answered with a validator set signed by a validator'));
        expect(kind()).toBeNull();
    });

    it('builds from every node given, at the smallest height the set’s validators attested', async () => {
        serve({ 'http://a:7001': [secrets[0], ABSURD], 'http://b:7001': [secrets[1], 120], 'http://c:7001': [secrets[2], 121] });
        const { kind } = await readWith('http://a:7001 http://b:7001 http://c:7001');
        await waitFor(() => expect(kind()).not.toBeNull());
        const k = kind().OpenCorridor;
        expect(k.partner_height).toBe(120);
        expect(k.partner_unit).toBe(1_000_000);
        expect(k.partner_set).toHaveLength(3);
    });

    it('reads the nodes a network code names', async () => {
        serve({ 'http://a:7001': [secrets[0], 9], 'http://b:7001': [secrets[1], 8] });
        const code = `edet://network?c=${PARTNER}&n=${encodeURIComponent('http://a:7001')}&n=${encodeURIComponent('http://b:7001')}`;
        const { kind } = await readWith(code);
        await waitFor(() => expect(kind()).not.toBeNull());
        expect(kind().OpenCorridor.partner_height).toBe(8);
        expect(partnerAnswer.mock.calls.map((c) => c[0]).sort()).toEqual([
            'http://a:7001',
            'http://a:7001',
            'http://b:7001',
            'http://b:7001',
        ]);
    });
});
