<script lang="ts">
    /**
     * What an action will hold, said BEFORE it is signed — and only when it
     * holds something or cannot be afforded.
     *
     * The wording here is load-bearing and must never call this a fee. edet
     * charges nothing for a write: the amount is encumbered against the
     * submitter's own capacity, released after `bond_release_epochs`, and
     * credited to nobody. Telling a member they are "paying" would describe a
     * different system than the one they are using — and would be the one
     * thing the ledger promises never to do.
     *
     * **Silent unless it blocks or holds** (`lib/allowance.ts::bondNoticeLine`).
     * The bond schedule decides nothing a member consents to: free for ever,
     * covered by the allowance, or seated on a buyer's reach all hold nothing
     * of the signer's, and saying so under every form taught members to skip
     * the line that matters. What remains:
     *
     *   - the member cannot afford it (`short`): the remedy first, then the
     *     two numbers — at that point the action is about to be refused, and
     *     saying so first is the difference between a wallet that explains and
     *     one that merely reports `ET-BND-001`;
     *   - the member cannot afford it and another member signs it too
     *     (`short-shared`): the ledger sets it aside on the first signer
     *     that can, so the line says it rests on the other signer, in the
     *     plain tone, and promises no refusal;
     *   - it holds part of their capacity until a date (`reserves`), and, for
     *     a trade that opens somebody's account, one of the newcomers their
     *     standing carries as well (`seats`);
     *   - it holds at most that, and nothing if it only pays the seller's
     *     debts (`at-most`): the node quotes a ceiling where the price reads
     *     a book the other party has not signed for yet, and which it is the
     *     ledger decides when it commits, as it decides whose standing holds
     *     it, the first signer's in canonical order that can carry it
     *     (`bond::bonded_party`), the seller's where it comes first or the
     *     buyer's cannot.
     *
     * A device with no account is told nothing: a key's first trade is billed
     * to the member who signs it.
     *
     * The amount comes from the node's dry-run (`quoteBond`), never from a
     * schedule duplicated client-side. The member's POSITION comes from
     * their own gated member view. The two halves are deliberately separate
     * — see `TxBondView`'s doc comment for why the node will not report the
     * second one over an unauthenticated dry-run.
     */
    import { onDestroy } from 'svelte';
    import { _ } from 'svelte-i18n';

    import * as api from '../lib/api';
    import { bondNotice, bondNoticeLine } from '../lib/allowance';
    import { namedKeys, quoteBond, quoteKey } from '../lib/submit';
    import { myMember, networkView } from '../lib/node';
    import { currentActorId } from '../lib/actors';
    import { epochDate } from '../lib/epoch';
    import { formatNumber } from '../common/functions';

    /**
     * The action about to be taken. Only its transition CLASS is read — the
     * schedule prices the variant, not the field values — so a page may pass
     * its plan as far as the form has been filled in, and the quote is
     * correct from the moment the page opens rather than after the last
     * field; a sale priced on the book (`onBook`) is the exception, read at
     * its amount. Null renders nothing.
     */
    export let plan: api.TxPlan | null = null;
    /**
     * Whether the page reads this `Sale` as a repayment — free, because it
     * only nets what the seller owes the buyer by IOU (`lib/repay.ts`). Nothing on
     * the wire says so and the node prices it off the book, so a page that
     * holds the rows says which it expects, and the notice asks again when
     * that changes, with the plan as it then stands.
     */
    export let repayment = false;
    /**
     * Whether the node prices this `Sale` on the book at its AMOUNT
     * (`lib/buyform.ts::pricedOnBook`): a purchase that books nothing is free
     * when all of it pays down what the seller owes, so the notice asks again
     * as the amount moves, once the member stops typing.
     */
    export let onBook = false;

    let bond: api.TxBondView | null = null;
    let quotedFor: string | null = null;
    let timer: ReturnType<typeof setTimeout> | undefined;
    /** How long an amount must rest before a sale priced on the book is
     *  quoted again: one request per pause, not per keystroke. */
    const SETTLE_MS = 300;

    // Re-quote only when what the bond depends on changes — the variant (and,
    // for a sale, whether it only nets; for a trade, which keys it names; for
    // a sale priced on the book, its amount), not every field a member types.
    $: key = plan ? quoteKey(plan.tx, repayment, onBook) : null;
    $: if (key && key !== quotedFor) {
        quotedFor = key;
        bond = null;
        clearTimeout(timer);
        const asked = key;
        const draft = plan!;
        const repays = repayment;
        timer = setTimeout(
            () =>
                quoteBond(draft, repays).then((b) => {
                    // Guard against an out-of-order reply landing after the
                    // form has already moved to a different action.
                    if (asked === quotedFor) bond = b;
                }),
            onBook ? SETTLE_MS : 0,
        );
    }
    onDestroy(() => clearTimeout(timer));

    $: pos = $myMember?.operation_bond;
    // **What to say is decided in `lib/allowance`, and tested there**, because
    // this component cannot be. Absent position (an unsigned read, or a
    // viewer without full access) reads as unknown, never as zero: claiming
    // someone has no allowance left when we simply cannot see it would scare
    // them off an action that is in fact free. And holding an allowance is not
    // the same as this draft being covered by it — a trade that opens
    // somebody's account never is.
    $: state = bondNotice(bond, pos, plan ? namedKeys(plan.tx).length > 0 : false);
    /** Whether another member signs this draft too, and so may carry it. */
    $: cosigned = plan !== null && plan.signers.some((p) => 'Member' in p && p.Member !== $currentActorId);
    $: line = bondNoticeLine(state, $currentActorId !== null, cosigned);
    /** The day what it holds comes back: released at the boundary into
     *  `epoch + bond_release_epochs` (`State::release_bonds`). */
    $: backOn =
        bond && typeof $networkView?.epoch === 'number' ? $epochDate($networkView.epoch + Math.max(1, bond.release_epochs)) : '';
</script>

{#if bond && line === 'short' && pos}
    <div class="bond-notice short" role="note">
        <i class="material-icons bond-icon" aria-hidden="true">error_outline</i>
        <span class="bond-text">
            {$_('bond.short', {
                values: {
                    amount: formatNumber(bond.amount),
                    headroom: formatNumber(pos.headroom),
                },
                default: `Sell to pay down what you owe, or wait for what is set aside to come back: this needs ${formatNumber(bond.amount)} set aside, and only ${formatNumber(pos.headroom)} of your standing and the negative debt you hold is free.`,
            })}
        </span>
    </div>
{:else if bond && line === 'short-shared' && pos}
    <div class="bond-notice" role="note">
        <i class="material-icons bond-icon" aria-hidden="true">info_outline</i>
        <span class="bond-text">
            {$_('bond.shortShared', {
                values: {
                    amount: formatNumber(bond.amount),
                    headroom: formatNumber(pos.headroom),
                },
                default: `This needs ${formatNumber(bond.amount)} set aside, and only ${formatNumber(pos.headroom)} of your standing and the negative debt you hold is free: it goes through only if the other signer can set it aside.`,
            })}
        </span>
    </div>
{:else if bond && line === 'at-most'}
    <p class="bond-held" role="note">
        <i class="material-icons held-icon" aria-hidden="true">lock_clock</i>
        <span class="bond-text">
            {$_('bond.atMost', {
                values: { amount: formatNumber(bond.amount) },
                default: `Sets aside at most ${formatNumber(bond.amount)} of the standing or the negative debt of you or the seller, and nothing if it only pays down the seller's debts, which the ledger decides.`,
            })}
        </span>
    </p>
{:else if bond && (line === 'reserves' || line === 'seats')}
    <p class="bond-held" role="note">
        <i class="material-icons held-icon" aria-hidden="true">lock_clock</i>
        <span class="bond-text">
            {#if line === 'seats'}
                {$_('bond.seats', {
                    values: { amount: formatNumber(bond.amount), date: backOn },
                    default: `Sets aside ${formatNumber(bond.amount)} of your standing or the negative debt you hold until ${backOn}, and uses one of the newcomers you can bring in for as long as their account exists.`,
                })}
            {:else}
                {$_('bond.reserves', {
                    values: { amount: formatNumber(bond.amount), date: backOn },
                    default: `Sets aside ${formatNumber(bond.amount)} of your standing or the negative debt you hold until ${backOn}.`,
                })}
            {/if}
        </span>
    </p>
{/if}

<style>
    .bond-notice {
        display: flex;
        align-items: flex-start;
        gap: 8px;
        padding: 8px 12px;
        border-radius: 0 4px 4px 0;
        background: rgba(21, 101, 192, 0.06);
        border-left: 3px solid rgba(21, 101, 192, 0.45);
        font-size: 0.82rem;
        line-height: 1.45;
        color: var(--mdc-theme-text-secondary-on-surface, #555);
    }
    .bond-notice.short {
        background: rgba(211, 47, 47, 0.06);
        border-left-color: rgba(211, 47, 47, 0.5);
        color: #b71c1c;
    }
    .bond-icon {
        font-size: 18px;
        flex-shrink: 0;
        color: #1565c0;
    }
    .bond-notice.short .bond-icon {
        color: #d32f2f;
    }
    :global(.dark-theme) .bond-notice {
        background: rgba(21, 101, 192, 0.14);
        border-left-color: #64b5f6;
        color: #cfd8dc;
    }
    :global(.dark-theme) .bond-icon {
        color: #64b5f6;
    }
    :global(.dark-theme) .bond-notice.short {
        background: rgba(211, 47, 47, 0.14);
        border-left-color: #e57373;
        color: #ef9a9a;
    }
    :global(.dark-theme) .bond-notice.short .bond-icon {
        color: #e57373;
    }
    .bond-text {
        overflow-wrap: anywhere;
    }
    /* A hold is a fact, not a warning: one muted line. */
    .bond-held {
        margin: 0;
        display: flex;
        align-items: flex-start;
        gap: 6px;
        font-size: 0.8rem;
        line-height: 1.4;
        color: var(--mdc-theme-text-secondary-on-surface, #666);
    }
    .held-icon {
        font-size: 16px;
        flex-shrink: 0;
        opacity: 0.8;
    }
</style>
