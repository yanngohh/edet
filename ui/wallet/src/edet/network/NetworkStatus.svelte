<script lang="ts">
    /**
     * **The network's status, in full**: the ledger's own figures, the
     * validators and the state commitment. The nodes themselves and whether
     * they agree are above it (`NodeCluster`), in the Network section
     * (`Network`), and so is what a member acts on — the share of the voting
     * power their nodes answer for, a validator set to refresh, a node this
     * app stopped reading from (`NetworkTrust`).
     *
     * **Each validator with its power and its share of the power**, from the
     * set `/network` serves (`validator_set`), each key named by the member
     * whose row the validators confirm holds it (`validators.ts::membersOfKeys`,
     * asked once per set), else shown as a key.
     */
    import { _ } from 'svelte-i18n';

    import MemberChip from '../../components/MemberChip.svelte';
    import StatCard from '../../components/StatCard.svelte';
    import Explain from '../../components/Explain.svelte';
    import { networkNodes, networkView } from '../../lib/node';
    import { membersOfKeys, withShares } from '../../lib/validators';
    import ConfirmMark from '../../components/ConfirmMark.svelte';
    import { confirmPublic, type Confirmation } from '../../lib/confirm';
    import { knownSet, SET_MAX_AGE_MS } from '../../lib/vouch';
    import { epochDate, lastPause } from '../../lib/epoch';
    import { formatNumber, formatPercentage } from '../../common/functions';
    import { amountsSealed, formatAmount } from '../../lib/display';

    $: net = $networkView;
    // Whether the validators signed the figures on this screen.
    let figures: Confirmation | null = null;
    $: if (net) void confirmPublic('network', net).then((c) => (figures = c));
    // The set this wallet counts validators' signatures with (`lib/vouch.ts`):
    // its fingerprint, where it is confirmed. A stale or absent one is a
    // notice in view (`NetworkTrust`), not a line in here.
    $: setConfirmed =
        !!$knownSet && !!net && $knownSet.chain === net.chain_id && Date.now() - $knownSet.confirmedAt <= SET_MAX_AGE_MS;
    // The last halt, if the chain ever stopped: a day with no block is no
    // ledger day, so every date past it fell that many days later
    // (`State::pauses`, `lib/epoch.ts`).
    $: halt = lastPause(net?.pauses);

    // Who holds each key of the set, asked again only when the set or the
    // validators the node names move.
    let names = new Map<string, number>();
    let namesFor = '';
    $: if (net) {
        const asked = `${net.chain_id}|${net.validator_set_fingerprint}|${(net.validators ?? []).join(',')}`;
        if (asked !== namesFor) {
            namesFor = asked;
            names = new Map();
            void membersOfKeys($networkNodes, net.chain_id, net.validators ?? []).then((m) => {
                if (namesFor === asked) names = m;
            });
        }
    }
    $: powers = withShares(net?.validator_set ?? [], names);
</script>

<div class="main-container flex-column">
    <Explain summary={$_('network.summary', { default: 'Your community ledger is replicated by its charter validators.' })}>
        {$_('network.intro', {
            default:
                'Every node commits the same blocks and must land on bit-identical state. The state commitment below is that fingerprint.',
        })}
    </Explain>

    {#if net}
        <ConfirmMark status={figures} showConfirmed />
        <div class="stat-grid">
            <StatCard label={$_('network.height', { default: 'Block height' })} value={String(net.height)} icon="layers"
                help={$_('network.heightHelp', { default: 'Committed blocks. Every block is an agreed, ordered batch of transactions.' })} />
            <!-- The number AND the day it is. This is the one screen where the
                 ledger's own unit is the subject, so the epoch stays the value
                 and the date sits beside it; everywhere else a date replaces
                 the number outright (`lib/epoch.ts`). -->
            <StatCard term="day" label={$_('network.epoch', { default: 'Epoch' })} value={String(net.epoch)} icon="schedule"
                detail={$epochDate(net.epoch)}
                help={$_('network.epochHelp', { default: 'The ledger clock: due dates, decay, and network recomputations tick per epoch. One epoch is one day the chain ran: a day with no block does not count.' })} />
            <StatCard label={$_('network.membersCount', { default: 'Members' })} value={`${net.active_members} / ${net.members}`} icon="group"
                help={$_('network.membersHelp', { default: 'Active members / all members ever admitted.' })} />
            <!-- §Adoption's honest signals. What must not sit here are two cards the
                 node has never served: an activity gauge and a "community
                 brake", both naming a governor this model does not run. There is no
                 macroprudential brake in this design and its absence is
                 deliberate (the paper, the paper's stability section) — so
                 the card read `NaN%` under help text promising the community
                 throttles credit centrally. A view that describes a mechanism
                 the chain does not run is read as a promise. -->
            <!-- On a sealed chain both aggregates are sealed for every caller:
                 an exact total read on both sides of a block is each covered
                 amount the contract rows round. The node buckets the amount
                 and floors the ratio to a whole percent, so 100% still means
                 the ceiling binds. -->
            <StatCard term="covered" label={$_('network.covered', { default: 'Covered credit' })} value={formatAmount((n) => formatNumber(n, 2), net.covered_credit, $amountsSealed)} icon="verified_user"
                help={$_('network.coveredHelp', { default: 'What the community is actually standing behind right now: the covered credit drawn through its seed members. The declared seed is an upper bound, not this.' })} />
            <StatCard term="seed" label={$_('network.seed', { default: 'External seed' })} value={formatNumber(net.external_seed, 2)} icon="park"
                help={$_('network.seedHelp', { default: 'Credit promised from outside the community — at founding, or by a later ceremony. It is the only thing that grows what the community can really carry, and only the seed members who promised it vote.' })} />
            <StatCard label={$_('network.utilisation', { default: 'Ceiling in use' })} value={Math.floor(net.utilisation * 100) + '%'} icon="donut_large"
                tone={net.utilisation >= 1 ? 'warn' : 'default'}
                help={$_('network.utilisationHelp', { default: 'How much of the community\'s seed is already committed. At 100% new obligations are still allowed, but they are uncovered — nobody throttles them.' })} />
            <StatCard label={$_('network.uncovered', { default: 'Uncovered obligations' })} value={String(net.uncovered_obligations)} icon="report"
                help={$_('network.uncoveredHelp', { default: 'Live obligations the community does not stand behind, borne by their creditors alone. A rising count means the seed is small, where the ceiling only tells you it is full.' })} />
            <StatCard label={$_('network.mempool', { default: 'Pending transactions' })} value={String(net.mempool)} icon="pending"
                help={$_('network.mempoolHelp', { default: 'Queued transactions waiting for the next block.' })} />
        </div>
        {#if halt}
            <p class="note">
                {#if halt.days === 1}
                    {$_('network.pausedOne', {
                        values: { date: $epochDate(halt.from_epoch) },
                        default: `The chain did not run for a day before ${$epochDate(halt.from_epoch)}: every date after that moved a day later.`,
                    })}
                {:else}
                    {$_('network.paused', {
                        values: { days: halt.days, date: $epochDate(halt.from_epoch) },
                        default: `The chain did not run for ${halt.days} days before ${$epochDate(halt.from_epoch)}: every date after that moved ${halt.days} days later.`,
                    })}
                {/if}
            </p>
        {/if}

        <h3 class="section-title">{$_('network.validatorsTitle', { default: 'Charter validators' })}</h3>
        {#if net.validators.length === 0}
            <p class="note">{$_('network.noValidators', { default: 'This node reports no validator set.' })}</p>
        {:else if powers.length === 0}
            <div class="validator-row">
                {#each net.validators as v}
                    <MemberChip memberId={v} />
                {/each}
            </div>
        {:else}
            <ul class="validator-powers">
                {#each powers as v (v.key)}
                    {@const share = formatPercentage(v.share * 100)}
                    <li>
                        {#if v.member !== null}
                            <MemberChip memberId={v.member} />
                        {:else}
                            <code class="mono">{v.key.slice(0, 12)}…</code>
                        {/if}
                        <span class="power">
                            {$_('network.validatorPower', {
                                values: { power: v.power, share },
                                default: `power ${v.power}, ${share} of the power`,
                            })}
                        </span>
                    </li>
                {/each}
            </ul>
        {/if}

        {#if setConfirmed && $knownSet}
            <h3 class="section-title">{$_('network.setTitle', { default: 'Validator set' })}</h3>
            <p class="note">
                <code class="mono">{$knownSet.fingerprint.slice(0, 16)}…</code>
                {$_('network.setConfirmed', {
                    default: 'Your app believes a figure when validators holding more than a third of this set\'s voting power signed it.',
                })}
            </p>
        {/if}

        <h3 class="section-title">{$_('network.commitmentTitle', { default: 'State commitment' })}</h3>
        <code class="hash">{net.state_hash}</code>
        <p class="note">
            {$_('network.devNote', {
                default:
                    'The validators order blocks with a Byzantine-fault-tolerant consensus: a block commits once more than two thirds of the voting power has signed it, and every honest node then lands on the same commitment.',
            })}
        </p>
    {/if}
</div>

<style>
    /* Inside the Network section's card, which brings the padding. */
    .main-container {
        width: 100%;
        padding: 0;
        box-sizing: border-box;
        gap: 14px;
    }
    .mono { font-family: monospace; }
    .stat-grid {
        display: grid;
        grid-template-columns: repeat(auto-fill, minmax(200px, 1fr));
        gap: 12px;
    }
    .section-title {
        color: var(--mdc-theme-primary);
        border-bottom: 2px solid var(--mdc-theme-primary);
        padding-bottom: 8px;
        margin: 8px 0 0;
        font-weight: 500;
    }
    .validator-row {
        display: flex;
        gap: 16px;
        flex-wrap: wrap;
    }
    .validator-powers {
        list-style: none;
        margin: 0;
        padding: 0;
        display: flex;
        flex-direction: column;
        gap: 8px;
    }
    .validator-powers li {
        display: flex;
        align-items: center;
        gap: 12px;
        flex-wrap: wrap;
    }
    .power {
        font-size: 0.85rem;
        color: var(--mdc-theme-text-secondary-on-surface, #888);
    }
    .hash {
        font-family: monospace;
        font-size: 0.8rem;
        word-break: break-all;
        padding: 10px 12px;
        border-radius: 6px;
        background: var(--mdc-theme-background, #f5f5f5);
        border: 1px dashed var(--mdc-theme-text-hint-on-background, #ccc);
    }
    :global(.dark-theme) .hash {
        background: rgba(255, 255, 255, 0.05);
        border-color: rgba(255, 255, 255, 0.15);
    }
    .note {
        margin: 0;
        font-size: 0.82rem;
        color: var(--mdc-theme-text-secondary-on-surface, #888);
        line-height: 1.45;
    }
</style>
