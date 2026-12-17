/**
 * The recovery-phrase path of the identity step.
 *
 * A phrase is the identity, so the field asks no keyboard to learn, correct
 * or capitalise it, and it does not outlive the step: leaving clears it, not
 * only a restore that worked. And a key no member holds yet — a phone whose
 * first trade has not landed — can wait for that trade here too, but only
 * once the member has seen the key and said so: a phrase typed wrong is a key
 * nobody made, and a trade seated on it could not be restored from paper.
 *
 * Mutations that bite: Back setting the mode alone (the phrase is still in
 * the field when the path is opened again); holding the key the moment
 * `whois` answers null (`setPendingSecret` before anybody was asked).
 */
import { beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { addMessages, init } from 'svelte-i18n';
import { fireEvent, render, waitFor } from '@testing-library/svelte';

vi.mock('../../../lib/node', async (orig) => ({
    ...(await orig<typeof import('../../../lib/node')>()),
    refreshSoon: vi.fn(),
    // Whether the validators confirm the seat is `whois-confirm.test.ts`'s
    // subject; here they agree with the reading node unless a case says not.
    confirmedSeat: vi.fn(async (_key: number[], _secret: Uint8Array, claimed: number) => claimed),
}));
vi.mock('../../../lib/actors', async (orig) => ({
    ...(await orig<typeof import('../../../lib/actors')>()),
    chooseActor: vi.fn(),
    rememberSecret: vi.fn(),
    setNickname: vi.fn(),
    setPendingSecret: vi.fn(),
}));
vi.mock('../../../lib/viewer', async (orig) => ({
    ...(await orig<typeof import('../../../lib/viewer')>()),
    keyProof: vi.fn(() => ({ headers: {} })),
}));
vi.mock('../../../lib/submit', async (orig) => ({
    ...(await orig<typeof import('../../../lib/submit')>()),
    chainIdOrReport: vi.fn(() => 'edet-test'),
}));
vi.mock('../../../lib/api', async (orig) => ({
    ...(await orig<typeof import('../../../lib/api')>()),
    whois: vi.fn(async () => ({ member: null })),
}));
vi.mock('../../../common/onboardingStore', async (orig) => ({
    ...(await orig<typeof import('../../../common/onboardingStore')>()),
    // Opened on the phrase path, as after "start over from the phrase".
    consumeRestoreRequest: vi.fn(() => true),
    advance: vi.fn(),
    markKeyHeld: vi.fn(),
}));

import ActorChoiceStep from '../ActorChoiceStep.svelte';
import * as actors from '../../../lib/actors';
import * as api from '../../../lib/api';
import * as node from '../../../lib/node';
import * as onboarding from '../../../common/onboardingStore';
import { firstLoadDone } from '../../../lib/node';
import { bytesToHex, derivePublicKey, generatePhrase, secretFromPhrase } from '../../../lib/crypto';

beforeAll(() => {
    addMessages('en', {});
    init({ fallbackLocale: 'en', initialLocale: 'en' });
});

beforeEach(() => {
    vi.clearAllMocks();
    vi.mocked(api.whois).mockResolvedValue({ member: null } as any);
    vi.mocked(onboarding.consumeRestoreRequest).mockReturnValue(true);
    firstLoadDone.set(true);
});

const button = (container: HTMLElement, text: string) =>
    [...container.querySelectorAll('button')].find((b) => b.textContent?.includes(text)) as HTMLButtonElement;

async function typePhrase(container: HTMLElement, phrase: string): Promise<HTMLTextAreaElement> {
    const area = container.querySelector('textarea') as HTMLTextAreaElement;
    await fireEvent.input(area, { target: { value: phrase } });
    return area;
}

describe('the recovery-phrase field', () => {
    it('asks no keyboard to learn, correct or capitalise it', () => {
        const { container } = render(ActorChoiceStep);
        const area = container.querySelector('textarea') as HTMLTextAreaElement;
        expect(area.getAttribute('autocomplete')).toBe('off');
        expect(area.getAttribute('spellcheck')).toBe('false');
        expect(area.getAttribute('autocapitalize')).toBe('off');
        expect(area.getAttribute('autocorrect')).toBe('off');
    });

    it('is cleared by leaving the path, not only by a restore that worked', async () => {
        const { container } = render(ActorChoiceStep);
        await typePhrase(container, generatePhrase());
        await fireEvent.click(button(container, 'Back'));
        await fireEvent.click(button(container, 'I have a recovery phrase'));
        expect((container.querySelector('textarea') as HTMLTextAreaElement).value).toBe('');
    });
});

describe('a key no member holds yet', () => {
    it('is shown, and held here for its first trade only when the member says so', async () => {
        const phrase = generatePhrase();
        const keyHex = bytesToHex(derivePublicKey(secretFromPhrase(phrase)));
        // Copied as the vault's slot copies it, since the step zeroes its own.
        const held: string[] = [];
        vi.mocked(actors.setPendingSecret).mockImplementation((s) => void held.push(bytesToHex(Uint8Array.from(s))));
        const { container } = render(ActorChoiceStep);
        await typePhrase(container, phrase);
        await fireEvent.click(button(container, 'Restore'));
        await waitFor(() => expect(container.querySelector('.unseated-key code')?.textContent).toBe(keyHex));
        expect(actors.setPendingSecret).not.toHaveBeenCalled();
        expect(onboarding.advance).not.toHaveBeenCalled();

        await fireEvent.click(button(container, 'Wait for its first trade here'));
        expect(held).toEqual([bytesToHex(secretFromPhrase(phrase))]);
        expect(onboarding.markKeyHeld).toHaveBeenCalledOnce();
        expect(onboarding.advance).toHaveBeenCalledOnce();
        expect(actors.rememberSecret).not.toHaveBeenCalled();
    });

    it('keeps nothing when the member goes back, and leaves the phrase to correct', async () => {
        const phrase = generatePhrase();
        const { container } = render(ActorChoiceStep);
        await typePhrase(container, phrase);
        await fireEvent.click(button(container, 'Restore'));
        await waitFor(() => expect(container.querySelector('.unseated-key')).not.toBeNull());
        await fireEvent.click(button(container, 'Back'));
        expect(container.querySelector('.unseated-key')).toBeNull();
        expect(actors.setPendingSecret).not.toHaveBeenCalled();
        expect((container.querySelector('textarea') as HTMLTextAreaElement).value).toBe(phrase);
    });
});

describe('a key a member holds', () => {
    /** Mutation that bites: file the key under `who.member` again without
     *  `confirmedSeat`; a forged answer files it under somebody else's id. */
    it('is not restored on the reading node\'s word alone', async () => {
        vi.mocked(api.whois).mockResolvedValue({ member: 7 } as any);
        vi.mocked(node.confirmedSeat).mockResolvedValueOnce(null);
        const { container } = render(ActorChoiceStep);
        await typePhrase(container, generatePhrase());
        await fireEvent.click(button(container, 'Restore'));
        await waitFor(() => expect(node.confirmedSeat).toHaveBeenCalledOnce());
        expect(actors.rememberSecret).not.toHaveBeenCalled();
        expect(actors.chooseActor).not.toHaveBeenCalled();
    });

    it('is restored as that member, as before', async () => {
        vi.mocked(api.whois).mockResolvedValue({ member: 7 } as any);
        const { container } = render(ActorChoiceStep);
        await typePhrase(container, generatePhrase());
        await fireEvent.click(button(container, 'Restore'));
        await waitFor(() => expect(actors.chooseActor).toHaveBeenCalledWith(7));
        expect(actors.rememberSecret).toHaveBeenCalledOnce();
        expect(actors.setPendingSecret).not.toHaveBeenCalled();
    });
});

/**
 * **A community that does not answer is said, not waited on for ever**: the
 * step that needs a first reading of the ledger names the node after ten
 * seconds and offers the network step again, and a node that answers later
 * still opens it. Mutation that bites: the timer removed, which leaves the
 * spinner for ever.
 */
describe('a community that does not answer', () => {
    it('says so after ten seconds, offers the network again, and still opens when it answers', async () => {
        vi.useFakeTimers();
        try {
            vi.mocked(onboarding.consumeRestoreRequest).mockReturnValue(false);
            firstLoadDone.set(false);
            const { container } = render(ActorChoiceStep);
            await vi.advanceTimersByTimeAsync(9_000);
            expect(container.textContent).toContain('Connecting to your community');
            expect(container.textContent).not.toContain('Nothing has answered');
            await vi.advanceTimersByTimeAsync(1_000);
            expect(container.textContent).toContain('Nothing has answered');
            await fireEvent.click(button(container, 'Choose the network again'));
            const { get } = await import('svelte/store');
            expect(get(onboarding.onboardingStep)).toBe('network-choice');
            firstLoadDone.set(true);
            await vi.advanceTimersByTimeAsync(0);
            expect(container.textContent).not.toContain('Nothing has answered');
            expect(container.textContent).toContain('Create a new identity');
        } finally {
            vi.useRealTimers();
        }
    });
});
