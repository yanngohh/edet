/**
 * **A network code fills a draft; nothing reaches the declaration until the
 * member applies it.**
 *
 * The hole: `NetworkCodeScan.svelte` wrote `customNodeUrl`, `customChainId`
 * and `customValidatorSet` on scan, and Settings and the first-run step bound
 * their fields to the same stores. Each store persists on subscription, and
 * `activeBase.subscribe → refresh()` reads the nodes they name at once, so a
 * seller's "scan this to update your node list" re-pointed every read, every
 * mark and every submission at the attacker, under a hint that said nothing
 * was submitted — and a fingerprint scanned the same way names the validators
 * whose signatures the wallet believes.
 *
 * Mutations that bite: write the stores in `NetworkCodeScan::readCode` or
 * `networkDraft.ts::fillFromCode` (the scan is in force before Apply); bind a
 * field to a store again in `NetworkChoiceStep.svelte` (typing moves the
 * chain); drop `requireProof` from `applyNetworkDraft` (a device holding an
 * identity moves chain on a tap).
 */
import { beforeAll, beforeEach, describe, expect, it } from 'vitest';
import { get } from 'svelte/store';
import { addMessages, init } from 'svelte-i18n';
import { fireEvent, render, waitFor } from '@testing-library/svelte';

import { buildNetworkCode, type NetworkCode } from '../networks';
import { customChainId, customNodeUrl, customValidatorSet, networkId } from '../node';
import { applyNetworkDraft, chainMove, currentDraft, draftChanges, draftNeedsProof, fillFromCode, setMove } from '../networkDraft';
import { ProofRequired, proveByConfirming, resetProofForTests } from '../reauth';
import { keyring } from '../actors';
import NetworkCodeScan from '../../components/NetworkCodeScan.svelte';
import NetworkChoiceStep from '../../edet/onboarding/NetworkChoiceStep.svelte';

const FP = 'cd'.repeat(32);
const ATTACKER: NetworkCode = { chainId: 'edet-elsewhere', nodes: ['http://attacker.test:7001'], validatorSet: FP };

beforeAll(() => {
    addMessages('en', {});
    init({ fallbackLocale: 'en', initialLocale: 'en' });
});

beforeEach(() => {
    window.localStorage.clear();
    resetProofForTests();
    keyring.set({});
    networkId.set('custom');
    customNodeUrl.set('http://honest.test:7001');
    customChainId.set('edet-home');
    customValidatorSet.set('');
});

function inForce() {
    return { id: get(networkId), nodes: get(customNodeUrl), chain: get(customChainId), set: get(customValidatorSet) };
}

describe('a scanned network code', () => {
    it('fills the draft and writes nothing to the declaration', () => {
        const before = inForce();
        const stored = window.localStorage.getItem('edet-node');
        const draft = fillFromCode(currentDraft(), ATTACKER);
        expect(draft).toEqual({ id: 'custom', nodes: 'http://attacker.test:7001', chainId: 'edet-elsewhere', validatorSet: FP });
        expect(inForce()).toEqual(before);
        expect(window.localStorage.getItem('edet-node')).toBe(stored);
        expect(draftChanges(draft)).toBe(true);
        expect(chainMove(draft)).toEqual({ from: 'edet-home', to: 'edet-elsewhere' });
    });

    it('is read by the scan field into its own draft, never the stores', async () => {
        const before = inForce();
        let scanned: NetworkCode | null = null;
        const { component } = render(NetworkCodeScan, {
            props: { nodes: 'http://honest.test:7001', action: 'apply' },
            events: { scanned: (e: CustomEvent<NetworkCode>) => (scanned = e.detail) },
        });
        (component as unknown as { readCode: (t: string) => void }).readCode(buildNetworkCode(ATTACKER.chainId, ATTACKER.nodes, FP));
        expect(scanned).toEqual(ATTACKER);
        await waitFor(() => expect(document.body.textContent).toContain('Nothing changes until you apply it'));
        expect(inForce()).toEqual(before);
    });
});

describe('applying the draft', () => {
    it('writes it, and needs no proof before this device holds an identity', () => {
        const draft = fillFromCode(currentDraft(), ATTACKER);
        expect(draftNeedsProof(draft)).toBe(false);
        applyNetworkDraft(draft);
        expect(inForce()).toEqual({ id: 'custom', nodes: 'http://attacker.test:7001', chain: 'edet-elsewhere', set: FP });
    });

    it('is refused without a fresh proof once this device holds an identity', async () => {
        keyring.set({ '3': Array(32).fill(7) });
        const before = inForce();
        const draft = fillFromCode(currentDraft(), ATTACKER);
        expect(draftNeedsProof(draft)).toBe(true);
        expect(() => applyNetworkDraft(draft)).toThrow(ProofRequired);
        expect(inForce()).toEqual(before);
        expect(await proveByConfirming('network')).toBe(true);
        applyNetworkDraft(draft);
        expect(get(customChainId)).toBe('edet-elsewhere');
    });

    it('asks nothing for a draft that changes nothing', () => {
        keyring.set({ '3': Array(32).fill(7) });
        const draft = currentDraft();
        expect(draftChanges(draft)).toBe(false);
        expect(() => applyNetworkDraft(draft)).not.toThrow();
    });
});

describe('the first-run network step', () => {
    it('moves nothing while the member types, and writes the chain on Continue', async () => {
        const { container } = render(NetworkChoiceStep);
        const fields = [...container.querySelectorAll('input')] as HTMLInputElement[];
        const chain = fields.find((f) => f.value === 'edet-home') as HTMLInputElement;
        await fireEvent.input(chain, { target: { value: 'edet-typed' } });
        expect(get(customChainId)).toBe('edet-home');
        const next = [...container.querySelectorAll('button')].find((b) => b.textContent?.includes('Continue')) as HTMLButtonElement;
        await fireEvent.click(next);
        await waitFor(() => expect(get(customChainId)).toBe('edet-typed'));
        expect(window.localStorage.getItem('edet-network-chosen')).toBe('1');
    });
});

/**
 * **A code that keeps the chain id and changes the validators is said
 * before it is applied** (`networkDraft.ts::setMove`). `chainMove` compares
 * the chain ids alone, so a code naming another validator set under the chain
 * this device follows re-anchored it with no word: what the member then signs
 * under those validators is valid wherever that chain id runs. Settings says
 * it beside Apply; the first-run step says it on Continue and applies it on
 * the second.
 *
 * Mutation that bites: return `null` from `setMove`; the first Continue
 * applies the other set.
 */
describe('the validators under one chain', () => {
    const OURS = 'ab'.repeat(32);
    const THEIRS = 'ef'.repeat(32);
    const SAME_CHAIN: NetworkCode = { chainId: 'edet-home', nodes: ['http://other.test:7001'], validatorSet: THEIRS };

    it('names a set change under the chain in force, and nothing else', () => {
        expect(setMove(fillFromCode(currentDraft(), SAME_CHAIN)), 'no set in force').toBeNull();
        customValidatorSet.set(OURS);
        const draft = fillFromCode(currentDraft(), SAME_CHAIN);
        expect(chainMove(draft).from).toBe(chainMove(draft).to);
        expect(setMove(draft)).toEqual({ chain: 'edet-home', from: OURS, to: THEIRS });
        expect(setMove(fillFromCode(currentDraft(), { ...SAME_CHAIN, validatorSet: OURS })), 'the same set').toBeNull();
        expect(setMove(fillFromCode(currentDraft(), ATTACKER)), 'a chain move is said as one').toBeNull();
        expect(setMove(fillFromCode(currentDraft(), { ...SAME_CHAIN, validatorSet: '' })), 'no set named').toBeNull();
    });

    it('is said on the first Continue of the first-run step and applied on the second', async () => {
        customValidatorSet.set(OURS);
        const { container } = render(NetworkChoiceStep);
        const fields = [...container.querySelectorAll('input')] as HTMLInputElement[];
        const set = fields.find((f) => f.value === OURS) as HTMLInputElement;
        await fireEvent.input(set, { target: { value: THEIRS } });
        const next = () => [...container.querySelectorAll('button')].find((b) => b.textContent?.includes('Continue')) as HTMLButtonElement;
        await fireEvent.click(next());
        await waitFor(() => expect(container.textContent).toContain('these are not the validators this device follows'));
        expect(get(customValidatorSet)).toBe(OURS);
        await fireEvent.click(next());
        await waitFor(() => expect(get(customValidatorSet)).toBe(THEIRS));
    });
});
