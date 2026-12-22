<script lang="ts">
    /**
     * **The fresh proof an act that outlives the session asks for**
     * (`lib/reauth.ts`), as one dialog every such act opens: `ask(act)`
     * resolves true once the proof is minted, false when the member cancels.
     *
     * What it asks follows what the device has, most demanding first: the
     * vault passphrase where one is set, under the unlock screen's backoff;
     * the screen lock through the system prompt on Android; otherwise a
     * confirmation, which says plainly that anybody holding the device
     * unlocked could press it, and that a vault passphrase is what changes
     * that.
     */
    import { onDestroy } from 'svelte';
    import { _ } from 'svelte-i18n';
    import Button, { Label } from '@smui/button';
    import Textfield from '@smui/textfield';

    import {
        proofKind,
        proveByConfirming,
        proveWithDevice,
        proveWithPassphrase,
        type GuardedAct,
        type ProofKind,
    } from '../lib/reauth';
    import { unlockWaitMs } from '../lib/unlockBackoff';

    let open = false;
    let act: GuardedAct = 'export';
    /** What this act touches, said under the act's own line (`ask`'s second argument). */
    let detail = '';
    let kind: ProofKind = 'confirm';
    let passphrase = '';
    let busy = false;
    let wrong = false;
    let deviceRefused = false;
    let waitMs = 0;
    let ticker: ReturnType<typeof setInterval> | null = null;
    let settle: ((ok: boolean) => void) | null = null;
    $: waitSeconds = Math.ceil(waitMs / 1000);

    function tickWait(): void {
        waitMs = unlockWaitMs();
        if (waitMs === 0 && ticker !== null) {
            clearInterval(ticker);
            ticker = null;
        }
    }
    function startTicking(): void {
        if (ticker === null && waitMs > 0) ticker = setInterval(tickWait, 250);
    }
    onDestroy(() => {
        if (ticker !== null) clearInterval(ticker);
        finish(false);
    });

    /** What the act does, said once, above what is asked. */
    function actLine(a: GuardedAct): string {
        switch (a) {
            case 'export':
                return $_('reauth.act.export', { default: 'This writes every secret key on this device into a backup file.' });
            case 'passphrase':
                return $_('reauth.act.passphrase', { default: 'This changes what it takes to open your vault.' });
            case 'forget':
                return $_('reauth.act.forget', { default: 'This removes an identity from this device.' });
            case 'import':
                return $_('reauth.act.import', { default: 'This replaces a key this device holds with the one in the backup.' });
            case 'network':
                return $_('reauth.act.network', { default: 'This changes the network, and the chain your signatures bind to.' });
            case 'exit':
                return $_('reauth.act.exit', { default: 'You leave the community for good: a key that has left cannot rejoin as itself.' });
            case 'recovery':
                return $_('reauth.act.recovery', {
                    default: 'This puts your seed behind re-founding the ledger under a new validator set, and the code cannot be taken back.',
                });
            case 'policy':
                return $_('reauth.act.policy', {
                    default: 'This changes what this device signs for you, without asking, while the app is open.',
                });
        }
    }

    function finish(ok: boolean): void {
        const resolve = settle;
        settle = null;
        open = false;
        passphrase = '';
        wrong = false;
        busy = false;
        resolve?.(ok);
    }

    /**
     * Ask for a fresh proof for `next`; true once it is minted. `what` names
     * what the act touches, where the act's line alone does not (which
     * identity, what it cannot undo).
     */
    export async function ask(next: GuardedAct, what = ''): Promise<boolean> {
        finish(false);
        act = next;
        detail = what;
        kind = await proofKind();
        deviceRefused = false;
        waitMs = kind === 'passphrase' ? unlockWaitMs() : 0;
        startTicking();
        open = true;
        // **The system prompt waits for Confirm**, as the passphrase field
        // does: opened with the dialog, it covered the act's line and Cancel,
        // so the member met a fingerprint request for something not yet read
        // and had no way to say no to it but to fail it.
        return new Promise<boolean>((resolve) => (settle = resolve));
    }

    async function askDevice(): Promise<void> {
        if (busy) return;
        busy = true;
        deviceRefused = false;
        try {
            const r = await proveWithDevice(act, {
                title: $_('reauth.title', { default: 'Confirm it is you' }),
                subtitle: actLine(act),
            });
            if (r === 'ok') {
                finish(true);
                return;
            }
            // A device that cannot ask confirms instead, and says so.
            if (r === 'unavailable') kind = await proofKind();
            else deviceRefused = true;
        } finally {
            busy = false;
        }
    }

    async function submitPassphrase(): Promise<void> {
        if (busy || passphrase === '' || waitMs > 0) return;
        busy = true;
        wrong = false;
        try {
            const r = await proveWithPassphrase(act, passphrase);
            if (r.ok) {
                finish(true);
                return;
            }
            wrong = r.tried;
            waitMs = r.waitMs;
            startTicking();
        } finally {
            busy = false;
        }
    }

    async function confirm(): Promise<void> {
        if (busy) return;
        busy = true;
        try {
            if (await proveByConfirming(act)) finish(true);
            else kind = await proofKind();
        } finally {
            busy = false;
        }
    }
</script>

{#if open}
    <div class="reauth-overlay" role="dialog" aria-modal="true" aria-labelledby="reauth-title">
        <form class="reauth-shell" on:submit|preventDefault={() => (kind === 'passphrase' ? submitPassphrase() : kind === 'confirm' ? confirm() : askDevice())}>
            <h3 id="reauth-title" class="reauth-title">{$_('reauth.title', { default: 'Confirm it is you' })}</h3>
            <p class="reauth-act">{actLine(act)}</p>
            {#if detail}
                <p class="reauth-note">{detail}</p>
            {/if}
            {#if kind === 'passphrase'}
                <Textfield
                    bind:value={passphrase}
                    type="password"
                    label={$_('unlock.passphrase', { default: 'Passphrase' })}
                    input$autocomplete="current-password"
                    style="width: 100%"
                    invalid={wrong}
                />
                {#if wrong}
                    <p class="reauth-error" role="alert">
                        {$_('unlock.wrong', { default: 'That passphrase does not open this vault.' })}
                    </p>
                {/if}
                {#if waitMs > 0}
                    <p class="reauth-note" role="status" aria-live="polite">
                        {$_('unlock.wait', {
                            values: { seconds: waitSeconds },
                            default: `Each wrong passphrase doubles the wait before the next one is tried, and closing the app does not shorten it. Seconds left: ${waitSeconds}.`,
                        })}
                    </p>
                {/if}
            {:else if kind === 'device'}
                <p class="reauth-note">
                    {$_('reauth.device', { default: 'Confirm opens your screen lock.' })}
                </p>
                {#if deviceRefused}
                    <p class="reauth-error" role="alert">
                        {$_('reauth.deviceRefused', { default: 'Not confirmed. Nothing was done.' })}
                    </p>
                {/if}
            {:else}
                <p class="reauth-note">
                    {$_('reauth.confirmOnly', {
                        default:
                            'This device has nothing to ask you for, so anybody using it unlocked could press this. A vault passphrase, set under Backup & security, is what this would ask for instead.',
                    })}
                </p>
            {/if}
            <div class="button-stack">
                <Button variant="outlined" type="button" onclick={() => finish(false)}>
                    <Label>{$_('common.cancel', { default: 'Cancel' })}</Label>
                </Button>
                <Button
                    variant="raised"
                    type="submit"
                    disabled={busy || (kind === 'passphrase' && (passphrase === '' || waitMs > 0))}
                >
                    <Label>{$_('common.confirm', { default: 'Confirm' })}</Label>
                </Button>
            </div>
        </form>
    </div>
{/if}

<style>
    .reauth-overlay {
        position: fixed;
        inset: 0;
        z-index: 6000;
        background: rgba(0, 0, 0, 0.6);
        display: flex;
        align-items: center;
        justify-content: center;
        padding: 16px;
        /* Below the offline ribbon, which is above this layer (`lib/ribbon.ts`). */
        padding-top: calc(16px + var(--edet-ribbon, 0px));
    }
    .reauth-shell {
        background: var(--mdc-theme-surface, #fff);
        border-radius: 12px;
        padding: 16px;
        width: min(440px, 100%);
        box-sizing: border-box;
        display: flex;
        flex-direction: column;
        gap: 12px;
    }
    :global(.dark-theme) .reauth-shell {
        background: #1e1e1e;
    }
    .reauth-title {
        margin: 0;
        color: var(--mdc-theme-primary);
        font-size: 1.1rem;
    }
    .reauth-act {
        margin: 0;
        font-weight: 500;
    }
    .reauth-note {
        margin: 0;
        font-size: 0.9rem;
        color: var(--mdc-theme-text-secondary-on-surface, #666);
        line-height: 1.45;
    }
    .reauth-error {
        margin: 0;
        font-size: 0.9rem;
        color: var(--mdc-theme-error, #d32f2f);
    }
</style>
