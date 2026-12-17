/**
 * **A consensus key is registered with its own proof.** The ledger names a
 * key only once it has signed, over the chain and the member's address, that
 * it is held (`ET-ADM-006`): a key published before it is registered cannot be
 * taken by somebody else. So the card asks for the proof beside the key, says
 * what the server needs to print it, sends both in the registration, and
 * sends a retirement with no key and a proof of zeros.
 *
 * Mutations that bite: drop `proof` from `tx.setConsensusKey` (the plan names
 * none), or register without reading `proofStr` (a malformed proof is sent).
 */
import { beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { addMessages, init } from 'svelte-i18n';
import { fireEvent, render } from '@testing-library/svelte';
import { get } from 'svelte/store';

import en from '../../locales/en.json';

const sendMock = vi.fn(async (_plan: unknown) => true);
vi.mock('../../lib/submit', () => ({ send: (plan: unknown) => sendMock(plan) }));

import ValidatorKeyCard from '../wallet/ValidatorKeyCard.svelte';
import { membersList, networkView } from '../../lib/node';
import { errorStore } from '../../common/errorStore';

beforeAll(() => {
    addMessages('en', en as never);
    init({ fallbackLocale: 'en', initialLocale: 'en' });
});

beforeEach(() => {
    sendMock.mockClear();
    errorStore.clearErrors();
    networkView.set({ chain_id: 'edet-test' } as never);
    membersList.set([{ id: 5, address: '0x' + '55'.repeat(20), keys: [], status: 'active' }] as never);
});

const KEY = 'c7'.repeat(32);
const PROOF = Array.from({ length: 64 }, (_, i) => (i * 3 + 1) & 0xff);
const PROOF_HEX = PROOF.map((b) => b.toString(16).padStart(2, '0')).join('');

const props = { member: 5, isValidator: false, proposed: false, registeredKey: 'aa'.repeat(32) };
const inputs = (c: HTMLElement) => [...c.querySelectorAll('input')] as HTMLInputElement[];
const button = (c: HTMLElement, text: string) =>
    [...c.querySelectorAll('button')].find((b) => b.textContent?.includes(text)) as HTMLButtonElement;

describe('registering a validator key', () => {
    it('sends the key with the proof typed beside it', async () => {
        const { container } = render(ValidatorKeyCard, { props });
        const [key, proof] = inputs(container);
        await fireEvent.input(key, { target: { value: KEY } });
        await fireEvent.input(proof, { target: { value: PROOF_HEX } });
        await fireEvent.click(button(container, 'Rotate'));
        expect(sendMock).toHaveBeenCalledOnce();
        const plan = sendMock.mock.calls[0][0] as { tx: unknown; signers: unknown[] };
        expect(plan.tx).toEqual({
            SetConsensusKey: { member: 5, key: Array(32).fill(0xc7), proof: PROOF },
        });
        expect(plan.signers).toEqual([{ Member: 5 }]);
    });

    it('sends nothing without a proof of 128 hex digits', async () => {
        const { container } = render(ValidatorKeyCard, { props });
        const [key, proof] = inputs(container);
        await fireEvent.input(key, { target: { value: KEY } });
        for (const bad of ['', PROOF_HEX.slice(2), PROOF_HEX + '00', 'zz'.repeat(64)]) {
            await fireEvent.input(proof, { target: { value: bad } });
            await fireEvent.click(button(container, 'Rotate'));
        }
        expect(sendMock).not.toHaveBeenCalled();
        expect(get(errorStore).some((e) => e.message.includes('128-character proof'))).toBe(true);
    });

    it('retires the key with no key and a proof of zeros', async () => {
        const { container } = render(ValidatorKeyCard, { props });
        await fireEvent.click(button(container, 'Retire the key'));
        expect(sendMock).toHaveBeenCalledOnce();
        const plan = sendMock.mock.calls[0][0] as { tx: unknown };
        expect(plan.tx).toEqual({ SetConsensusKey: { member: 5, key: null, proof: Array(64).fill(0) } });
    });

    it('says what the server prints the proof for: this chain and this account', () => {
        const { container } = render(ValidatorKeyCard, { props });
        expect(container.textContent).toContain(
            `--prove --chain-id edet-test --member 0x${'55'.repeat(20)}`,
        );
    });
});
