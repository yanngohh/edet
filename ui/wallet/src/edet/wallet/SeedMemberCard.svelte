<script lang="ts">
    /**
     * **Lowering or withdrawing a seed** — the one thing `DeclareSeed`
     * still does (`apply::declare_seed`).
     *
     * A seed is seated by a ceremony (genesis or an endorsed seed
     * amendment) and never raised through this door, so the form offers the
     * two directions that exist: lower it, or leave the role. The floor is the
     * flow already drawn through the seed member — the debt did not shrink
     * because they changed their mind — and the ledger enforces it
     * (`ET-SED-004`); the card shows the figure and lets that refusal speak
     * rather than second-guessing it. Withdrawing it, lowering it by at least
     * a `MAX_INSTALLMENTS`th of it, or lowering it onto that floor, is free
     * (`bond::bond_multiple`), and that belongs to a suspended seed member
     * too; the card names the step in the member's own figure
     * (`lib/seedStep.ts`).
     *
     * **What the member may confer sits here, beside the seed that bounds
     * it.** For a seed member it is the declared seed rather than their
     * capacity (`State::conferrable`), a different figure from the capacity
     * card's; for anybody else it IS the capacity, and is not shown.
     */
    import { _ } from 'svelte-i18n';
    import Button, { Label } from '@smui/button';

    import Explain from '../../components/Explain.svelte';
    import NumericInput from '../../common/NumericInput.svelte';
    import type { SeedMemberView } from '../../lib/api';
    import { tx } from '../../lib/api';
    import { send } from '../../lib/submit';
    import { errorStore } from '../../common/errorStore';
    import { formatNumber, parseNumber } from '../../common/functions';
    import { freeSeedStep } from '../../lib/seedStep';

    export let member: number;
    export let seed: SeedMemberView;
    /** What this member's stakes are a set share of (`State::conferrable`);
     *  absent where the node did not serve it to this reader. */
    export let conferrable: number | undefined = undefined;

    let amountStr = '';
    let busy = false;

    $: step = freeSeedStep(seed.declared);

    async function lower(to: number) {
        busy = true;
        try {
            if (await send(tx.declareSeed(member, to))) amountStr = '';
        } finally {
            busy = false;
        }
    }

    function lowerTyped() {
        const to = parseNumber(amountStr);
        if (!(to >= 0) || !(to < seed.declared)) {
            errorStore.pushError(
                $_('seedMember.badAmount', {
                    values: { declared: formatNumber(seed.declared) },
                    default: `Enter an amount below your current ${formatNumber(seed.declared)}. A seed is raised only by a ceremony.`,
                }),
            );
            return;
        }
        void lower(to);
    }
</script>

<div class="role-card">
    <span class="role-title">{$_('seedMember.title', { default: 'Your seed' })}</span>
    <span class="role-line">
        {$_('seedMember.line', {
            values: { declared: formatNumber(seed.declared), committed: formatNumber(seed.committed) },
            default: `You stand behind ${formatNumber(seed.declared)}; ${formatNumber(seed.committed)} of it is drawn through you right now.`,
        })}
    </span>
    {#if conferrable !== undefined}
        <Explain
            term="stake"
            tone="plain"
            summary={$_('seedMember.conferrable', {
                values: { amount: formatNumber(conferrable) },
                default: `Each stake you place is at most a set share of ${formatNumber(conferrable)}, your seed.`,
            })}
        >
            {$_('seedMember.conferrableHelp', {
                default: 'A stake is placed when a payment of yours pays down what somebody owes, and yours is a share of your declared seed rather than of your capacity. It costs you nothing and is not a negative debt you spend.',
            })}
        </Explain>
    {/if}
    <Explain
        term="seed"
        tone="plain"
        summary={$_('seedMember.summary', {
            values: { amount: formatNumber(step) },
            default: `You may lower it or withdraw it here — never raise it. Withdrawing it, lowering it by ${formatNumber(step)} or more, or lowering it to exactly what is drawn through you, is free; any other lowering is secured by a bond.`,
        })}
    >
        {$_('seedMember.body', {
            default:
                'A seed is raised only by a ceremony the community endorses. It cannot go below what is drawn through you: credit your seed already covers stays covered, so the ledger refuses a lower figure until that credit is paid. Withdrawing it entirely leaves the role, and your share of the vote with it.',
        })}
    </Explain>
    <div class="form-stack">
        <NumericInput bind:value={amountStr} label={$_('seedMember.newAmount', { default: 'Lower it to' })} />
        <div class="button-stack">
        <Button variant="outlined" disabled={busy} onclick={lowerTyped}>
            <Label>{$_('seedMember.lower', { default: 'Lower' })}</Label>
        </Button>
        <Button variant="outlined" disabled={busy} onclick={() => lower(0)}>
            <Label>{$_('seedMember.withdraw', { default: 'Withdraw entirely' })}</Label>
        </Button>
        </div>
    </div>
</div>

<style>
    .role-card {
        border: 1px solid var(--mdc-theme-text-hint-on-background, rgba(0, 0, 0, 0.12));
        border-radius: 12px;
        padding: 12px 16px;
        display: flex;
        flex-direction: column;
        gap: 8px;
        background: var(--mdc-theme-surface, #fff);
    }
    :global(.dark-theme) .role-card {
        background: #1e1e1e;
        border-color: rgba(255, 255, 255, 0.1);
    }
    .role-title {
        font-weight: 600;
    }
    .role-line {
        font-size: 0.9rem;
        color: var(--mdc-theme-text-secondary-on-surface, #666);
    }
</style>
