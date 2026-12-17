<script lang="ts">
    /**
     * **Move my balance to another community**: a send to my own key on the
     * partner, through the corridor to it, for an amount up to the balance I
     * hold. It is the one migration this ledger offers, and it moves a balance
     * and nothing else: standing is held in other members' stakes and a debt
     * stays where it is owed, so both stay here.
     *
     * Reached only where a corridor is open. Once the send shows Paid, the
     * balance is there under this identity's key and the member may declare
     * that community's network (the existing declaration) and keep the identity.
     * The explanation is said once, behind the `?`.
     */
    import { _ } from 'svelte-i18n';
    import Button, { Label } from '@smui/button';

    import Explain from '../../components/Explain.svelte';
    import NumericInput from '../../common/NumericInput.svelte';
    import { corridorsList, mySends, myMember } from '../../lib/node';
    import { currentActorId, heldSecret } from '../../lib/actors';
    import { bytesToHex, derivePublicKey } from '../../lib/crypto';
    import { corridorStatusOf, keyBytes, sendDestination, sendLabel, sendStatusText } from '../../lib/corridor';
    import { formatNumber, parseNumber } from '../../common/functions';
    import { errorStore } from '../../common/errorStore';
    import { tx } from '../../lib/api';
    import { send } from '../../lib/submit';

    let asking = false;
    let partner = '';
    let amountStr = '';
    let busy = false;

    $: me = $currentActorId;
    $: open = ($corridorsList ?? []).filter((c) => c.status === 'open');
    $: balance = $myMember?.balance ?? 0;
    $: amount = parseNumber(amountStr);
    $: if (partner === '' && open.length > 0) partner = open[0].partner;
    /** My own key, the one the secret this device holds derives. */
    $: ownKeyHex = ((): string | null => {
        const secret = me === null ? null : heldSecret(me);
        return secret ? bytesToHex(derivePublicKey(secret)) : null;
    })();
    /** My sends to myself, newest first. */
    $: moved = $mySends.filter((s) => ownKeyHex !== null && s.beneficiary === ownKeyHex);
    $: arrived = moved.find((s) => sendLabel(s.status) === 'paid') ?? null;
    $: tooMuch = amount > balance;

    function openForm(): void {
        asking = true;
        // Said in the member's own number format, which `parseNumber` reads back.
        amountStr = balance > 0 ? formatNumber(balance) : '';
    }

    async function move(): Promise<void> {
        if (me === null || ownKeyHex === null || !(amount > 0) || tooMuch) {
            errorStore.pushError($_('transactions.badAmount', { default: 'Enter a positive amount.' }));
            return;
        }
        busy = true;
        try {
            // Up to the balance it books nothing, so it goes out with no term and
            // only pays; the dry run says if the ledger finds otherwise.
            const ok = await send(
                tx.corridorSend({ sender: me, partner, beneficiary: keyBytes(ownKeyHex), amount, maturityEpochs: 0, route: [] }),
            );
            if (ok) asking = false;
        } finally {
            busy = false;
        }
    }
</script>

{#if me !== null && open.length > 0}
    <div class="move">
        <Explain
            tone="plain"
            icon="swap_horiz"
            summary={$_('corridor.moveSummary', { default: 'Move my negative debt to another community' })}
        >
            <p class="part">
                {$_('corridor.moveBody', {
                    default:
                        'Sends the negative debt you hold to your own key on that community, through its corridor. What stays here stays here: your debts and your standing, which others hold and nobody can carry over.',
                })}
            </p>
        </Explain>

        {#if arrived}
            <p class="arrived">
                {$_('corridor.movedPaid', {
                    values: { chain: sendDestination(arrived) },
                    default: `Paid on ${sendDestination(arrived)}. You can now declare that community's network under Node connection in Settings and keep this identity.`,
                })}
            </p>
        {/if}

        {#each moved as s (`${s.partner}/${s.n}`)}
            <p class="line">
                {formatNumber(s.amount_minor / 100)} → {sendDestination(s)} · {sendStatusText(s.status, s.partner, $_, corridorStatusOf($corridorsList, s.partner))}
            </p>
        {/each}

        {#if asking}
            <div class="form">
                <label class="pick">
                    <span class="k">{$_('corridor.moveTo', { default: 'Community' })}</span>
                    <select bind:value={partner}>
                        {#each open as c (c.partner)}
                            <option value={c.partner}>{c.partner}</option>
                        {/each}
                    </select>
                </label>
                <NumericInput bind:value={amountStr} label={$_('corridor.moveAmount', { default: 'Amount' })} />
                <p class="hint" class:bad={tooMuch}>
                    {$_('corridor.moveUpTo', {
                        values: { balance: formatNumber(balance) },
                        default: `Up to the negative debt you hold, ${formatNumber(balance)}.`,
                    })}
                </p>
                <div class="button-stack">
                    <Button variant="raised" disabled={busy || !(amount > 0) || tooMuch} onclick={move}>
                        <Label>{$_('corridor.moveSend', { default: 'Send' })}</Label>
                    </Button>
                    <Button variant="outlined" disabled={busy} onclick={() => (asking = false)}>
                        <Label>{$_('common.cancel', { default: 'Cancel' })}</Label>
                    </Button>
                </div>
            </div>
        {:else}
            <div class="button-stack">
                <Button variant="outlined" disabled={balance <= 0} onclick={openForm}>
                    <Label>{$_('corridor.moveButton', { default: 'Move my negative debt' })}</Label>
                </Button>
            </div>
        {/if}
    </div>
{/if}

<style>
    .move {
        display: flex;
        flex-direction: column;
        gap: 10px;
        margin: 0 0 12px;
    }
    .part {
        margin: 0;
    }
    .form {
        display: flex;
        flex-direction: column;
        gap: 10px;
    }
    .pick {
        display: flex;
        flex-direction: column;
        gap: 4px;
    }
    .pick select {
        padding: 10px 12px;
        border: 1px solid var(--mdc-theme-text-hint-on-background, #e0e0e0);
        border-radius: 4px;
        background: var(--mdc-theme-surface, #fff);
        color: var(--mdc-theme-on-surface);
        font-size: 1rem;
        font-family: inherit;
    }
    :global(.dark-theme) .pick select {
        background: #2a2a2a;
        border-color: rgba(255, 255, 255, 0.2);
        color: #fff;
    }
    .k,
    .hint {
        font-size: 0.85rem;
        color: var(--mdc-theme-text-secondary-on-surface, #666);
    }
    .hint {
        margin: 0;
    }
    .hint.bad {
        color: var(--mdc-theme-error, #d32f2f);
    }
    .line,
    .arrived {
        margin: 0;
        font-size: 0.9rem;
        line-height: 1.45;
    }
    .arrived {
        color: var(--mdc-theme-primary, #1565c0);
    }
</style>
