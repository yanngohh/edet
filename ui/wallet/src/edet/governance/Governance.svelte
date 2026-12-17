<script lang="ts">
    import { _ } from 'svelte-i18n';
    import Button, { Label } from '@smui/button';

    import NumericInput from '../../common/NumericInput.svelte';

    import MemberChip from '../../components/MemberChip.svelte';
    import AddressInput from '../../components/AddressInput.svelte';
    import Explain from '../../components/Explain.svelte';
    import CorridorProposal from './CorridorProposal.svelte';
    import ConfirmMark from '../../components/ConfirmMark.svelte';
    import { get } from 'svelte/store';
    import { confirmPublic, type Confirmation } from '../../lib/confirm';
    import { proposalsView, paramsView, myMember, networkView, activeBase } from '../../lib/node';
    import { currentActorId } from '../../lib/actors';
    import { formatAmount, memberName, othersRounded } from '../../lib/display';
    import { memberDetail, tx, proposalKinds, type MemberDetail, type ProposalView } from '../../lib/api';
    import { send } from '../../lib/submit';
    import {
        adoptionShare,
        assentVerdict,
        addsValidator,
        dialStep,
        electorateLapsed,
        firstWaitEnds,
        liveSeedShortfall,
        proposeVerdict,
        restatesTo,
        stepAllows,
        tookEffectAfterWait,
        voteLapse,
        waitsUntil,
    } from '../../lib/governance';
    import { soldLastTerm } from '../../lib/sales';
    import {
        closeLosesText,
        forwardsKindText,
        groupedFingerprint,
        proposalForwardingText,
        proposalSetFingerprint,
        proposalUnitText,
        rateKindText,
    } from '../../lib/corridor';
    import { epochDate } from '../../lib/epoch';
    import { formatNumber, parseNumber } from '../../common/functions';

    type KindChoice =
        | 'param_change'
        | 'redenominate'
        | 'suspend'
        | 'unsuspend'
        | 'validator_power'
        | 'seed_amendment'
        | 'open_corridor'
        | 'close_corridor'
        | 'repoint_corridor'
        | 'corridor_rate'
        | 'corridor_forwards';

    /**
     * **Inside Community**, for a member who neither holds seed nor validates
     * (`lib/nav.ts`): the proposals, where each stands, and the governed
     * constants. Assent is not theirs, so none is offered; PROPOSING is, and
     * stays: a seed amendment is exempt from the establishment floor
     * (`apply::propose`), and it is how an institution outside the seed asks to
     * be seated — hiding it would close the one door new seed comes through.
     * Its container is Community's, so it brings no padding of its own.
     */
    export let embedded = false;

    let showNew = false;
    let kindChoice: KindChoice = 'param_change';
    let paramKey = 'RiskK';
    let paramValueStr = '';
    let redenomNumStr = '1';
    let redenomDenStr = '1';
    let targetMember: number | null = null;
    let powerStr = '1';
    let seedAmountStr = '';
    /** What the corridor form builds (`CorridorProposal`), or null while it is not whole. */
    let corridorKind: Record<string, unknown> | null = null;
    let busy = false;

    $: me = $currentActorId;
    $: props = $proposalsView;
    $: prms = $paramsView;
    // Assent weight is the share of the community's EXTERNAL seed that
    // has assented — genesis plus every endorsed amendment — not a headcount.
    // And the share a proposal needs is ITS OWN (`ProposalView.threshold`),
    // and it needs MORE than that share, a tie failing: more than half for
    // most, more than two thirds for anything that changes who orders the
    // ledger or seats new outside backing. Measured against one ½·seed line,
    // every such proposal read as passing at a weight the ledger refuses.
    $: seed = props?.external_seed ?? 0;
    $: neededFor = (p: ProposalView): number => adoptionShare(p, props?.theta_adopt ?? 0.5) * seed;
    $: selectedParam = prms?.governed.find((g) => g.key === paramKey);
    /**
     * **Every dial moves one step an enactment** (`lib/governance.ts::dialStep`):
     * the form says how far this one may go from the value in force, and
     * says so before proposing where the typed value goes further — the
     * ledger refuses it at the proposal and at the enacting assent
     * (`ET-GOV-010`, `ET-GOV-012`).
     */
    $: chainTerm = prms?.min_maturity_epochs ?? $networkView?.min_maturity_epochs;
    $: selectedStep = selectedParam ? dialStep(selectedParam, chainTerm) : null;
    $: typedValue = parseNumber(paramValueStr);
    $: stepRefused =
        !!selectedParam && paramValueStr.trim() !== '' && Number.isFinite(typedValue) && !stepAllows(selectedParam, typedValue, chainTerm);

    // Who may assent, and why: `lib/governance.ts`. Members propose; the
    // ceremony enacts (§Governance), and offering the button to
    // everybody and let `ET-GOV-007` explain itself afterwards.
    $: dust = $networkView?.dust ?? 0.01;
    // The ledger's epoch, to tell a vote lapsed for silence (`voteLapse`).
    $: epochNow = $networkView?.epoch ?? null;
    // A power grant to a member who is not a validator now seats one whose
    // node the ledger cannot see (`addsValidator`), so the draft and every
    // such open proposal carry the warning.
    $: validators = $networkView?.validators ?? [];
    // **Said once, above the list**, where every open proposal would say it
    // again: this member's backing came from inside the community, so no
    // assent on the page is theirs to give.
    $: outsideElectorate =
        me !== null && !!$myMember && (props?.proposals ?? []).some((p) => assentVerdict(me, $myMember, p, dust, epochNow) === 'no-mandate');
    // **The seed this member votes with, where levy debt has hollowed it**
    // (`seed.live`): said once, above the list, with both figures.
    $: shortfall = liveSeedShortfall($myMember, dust, epochNow);
    // **A vote lapses after twelve terms without a signature**
    // (`seed.vote_lapses_at`): said within a term of the day, and once lapsed,
    // with what restores it; any applied signature does, an assent included.
    $: lapse = voteLapse($myMember, epochNow, chainTerm);
    // **Every vote lapsed** (`electorateLapsed`): the summary says nothing can
    // be enacted, never a share of a 0.00 seed; a seed member's own lapse is
    // the note below it, which says what restores it.
    $: nobodyVotes = !!props && electorateLapsed(props.external_seed, $networkView?.external_seed, dust);
    // **Propose on the ledger's own answer** (`operation_bond.may_propose`),
    // a seed amendment exempt.
    $: proposeBlocked = proposeVerdict($myMember, kindChoice) === 'nothing-to-lose';
    $: draftAddsValidator =
        kindChoice === 'validator_power' &&
        addsValidator({ type: 'validator_power', member: targetMember, power: Number(powerStr) || 0 }, validators);
    // **An act the live roll carries only because votes lapsed waits three
    // terms** (`waitsUntil`): the card says the day, and a seed member whose
    // vote has lapsed is told the first such day in place of the plain lapsed
    // line, with a signature that changes nothing else (`restatesTo`). Nothing
    // is said while nothing waits.
    $: roll = { seed, fallback: props?.theta_adopt ?? 0.5 };
    /** A seed member is told what stops a wait (`silence.ts` says the same
     *  to one who is away): any seed member's signature counts its vote
     *  again. */
    $: isSeedMember = ($myMember?.seed?.declared ?? 0) > 0;
    $: waitEnds = firstWaitEnds(props?.proposals ?? [], roll);
    $: restate = restatesTo($myMember, epochNow);
    $: lapsedLine =
        waitEnds !== null
            ? $_('governance.voteLapsedWaiting', {
                  values: { date: $epochDate(waitEnds) },
                  default: `Your vote has lapsed, and a proposal takes effect on ${$epochDate(waitEnds)} without it. Signing anything before then counts it again.`,
              })
            : $_('governance.voteLapsed', { default: 'Your vote has lapsed; sign anything to restore it.' });

    /** Restate this member's declaration as it stands: a signature that
     *  counts a lapsed vote again and changes nothing else. */
    async function restoreVote() {
        if (me === null || restate === null) return;
        busy = true;
        try {
            await send(tx.declareSeed(me, restate));
        } finally {
            busy = false;
        }
    }

    // **What a seed amendment's author sold in the last term** (`soldLastTerm`):
    // a seed member nobody buys from repays a lent leg only as it sells. Read
    // off the author's own detail, sealed to this reader as the node seals it
    // (exact for the author and a validator), once a day per author.
    let authors: Record<string, MemberDetail | null> = {};
    $: void loadAuthors(props?.proposals ?? [], me, epochNow);
    async function loadAuthors(list: ProposalView[], self: number | null, epoch: number | null) {
        const wanted = new Set(
            list.filter((p) => !p.enacted && p.kind.type === 'seed_amendment' && p.author !== self).map((p) => p.author),
        );
        for (const author of wanted) {
            const k = `${author}@${epoch}`;
            if (k in authors) continue;
            authors = { ...authors, [k]: null };
            try {
                const d = await memberDetail(get(activeBase), author);
                authors = { ...authors, [k]: (d as { error?: unknown }).error ? null : d };
            } catch {
                // Not shown: the card says nothing it was not served.
            }
        }
    }
    $: authorDetail = (p: ProposalView): MemberDetail | null =>
        p.author === me ? $myMember : (authors[`${p.author}@${epochNow}`] ?? null);

    function kindLabel(p: ProposalView): string {
        const k = p.kind;
        switch (k.type) {
            case 'param_change':
                return $_('governance.kind.paramChange', {
                    values: { key: k.key, value: formatNumber(k.value, 3) },
                    default: `Change ${k.key} to ${formatNumber(k.value, 3)}`,
                });
            case 'redenominate':
                return $_('governance.kind.redenominate', {
                    values: { num: k.num, den: k.den },
                    default: `Re-denominate every amount by ${k.num}/${k.den}`,
                });
            case 'suspend':
                return $_('governance.kind.suspend', { values: { member: $memberName(k.member) }, default: `Suspend ${$memberName(k.member)}` });
            case 'unsuspend':
                return $_('governance.kind.unsuspend', { values: { member: $memberName(k.member) }, default: `Unsuspend ${$memberName(k.member)}` });
            case 'validator_power':
                return $_('governance.kind.validatorPower', {
                    values: { member: $memberName(k.member), power: k.power },
                    default: `Set ${$memberName(k.member)}'s validator power to ${k.power}`,
                });
            case 'open_corridor':
                return $_('governance.kind.openCorridor', {
                    values: { chain: k.partner_chain_id },
                    default: `Open a corridor to ${k.partner_chain_id}`,
                });
            case 'close_corridor':
                return $_('governance.kind.closeCorridor', {
                    values: { chain: k.partner_chain_id },
                    default: `Close the corridor to ${k.partner_chain_id}`,
                });
            case 'repoint_corridor':
                return $_('governance.kind.repointCorridor', {
                    values: { chain: k.partner_chain_id, to: k.new_chain_id },
                    default: `Move the corridor to ${k.partner_chain_id} to ${k.new_chain_id}`,
                });
            case 'corridor_rate':
                return rateKindText(k, $_, formatNumber);
            case 'corridor_forwards':
                return forwardsKindText(k, $_);
            case 'seed_amendment':
                // The beneficiary is the proposal's author, always — the kind
                // carries no member of its own, because a seed is a consent
                // only its holder can give.
                return $_('governance.kind.seedAmendment', {
                    values: { member: $memberName(p.author), amount: formatNumber(k.amount, 2) },
                    default: `Admit ${$memberName(p.author)} as a seed member with a seed of ${formatNumber(k.amount, 2)} from outside`,
                });
            default:
                return k.type;
        }
    }

    function buildKind(): Record<string, unknown> | null {
        switch (kindChoice) {
            case 'param_change':
                return proposalKinds.paramChange(paramKey, parseNumber(paramValueStr));
            case 'redenominate':
                return proposalKinds.redenominate(Number(redenomNumStr) || 1, Number(redenomDenStr) || 1);
            case 'suspend':
                return targetMember === null ? null : proposalKinds.suspend(targetMember);
            case 'unsuspend':
                return targetMember === null ? null : proposalKinds.unsuspend(targetMember);
            case 'validator_power':
                return targetMember === null ? null : proposalKinds.validatorPower(targetMember, Number(powerStr) || 0);
            case 'seed_amendment': {
                const amount = parseNumber(seedAmountStr);
                return amount > 0 ? proposalKinds.seedAmendment(amount) : null;
            }
            case 'open_corridor':
            case 'close_corridor':
            case 'repoint_corridor':
            case 'corridor_rate':
            case 'corridor_forwards':
                return corridorKind;
        }
    }

    async function propose() {
        if (me === null) return;
        const kind = buildKind();
        if (!kind) return;
        busy = true;
        try {
            if (await send(tx.propose(me, kind))) showNew = false;
        } finally {
            busy = false;
        }
    }

    async function assent(p: ProposalView) {
        if (me === null) return;
        busy = true;
        try {
            await send(tx.assent(me, p.id));
        } finally {
            busy = false;
        }
    }

    /** Take back a proposal this member opened and nobody has enacted. */
    async function withdraw(p: ProposalView) {
        if (me === null) return;
        busy = true;
        try {
            await send(tx.withdraw(me, p.id));
        } finally {
            busy = false;
        }
    }

    // **Whether the validators signed the proposals and parameters shown**
    // (`lib/confirm.ts`): what a member votes on is the reading node's word
    // unless more than a third of the voting power vouched for the same.
    let governed: Confirmation | null = null;
    $: if (props && prms) {
        void Promise.all([confirmPublic('proposals', props), confirmPublic('params', prms)]).then(([a, b]) => {
            governed = a === 'contradicted' || b === 'contradicted' ? 'contradicted' : a === 'confirmed' && b === 'confirmed' ? 'confirmed' : 'unconfirmed';
        });
    }
</script>

<div class="main-container flex-column" class:embedded>
    <ConfirmMark status={governed} />
    <Explain
        term="seed"
        summary={nobodyVotes
            ? $_('governance.summaryLapsed', {
                  default: "Every seed member's vote has lapsed, so nothing can be enacted until one of them signs something.",
              })
            : $_('governance.summary', {
                  values: { seed: formatNumber(seed, 2) },
                  default: `A change enacts when seed members holding more than its share of the ${formatNumber(seed, 2)} external seed concur: more than half for most, a corridor's rate and its forwarding among them, more than two thirds for changing who orders the ledger, opening or moving a corridor, admitting a new seed or unsealing amounts. A tie does not carry it.`,
              })}
    >
        {$_('governance.intro', {
            default:
                'Constitutional changes happen by proposal and assent, and the vote belongs to the seed brought from outside the community. Every governed constant lives inside a hard safe range.',
        })}
        {$_('governance.stepNote', {
            default:
                'And every one moves one step an enactment, so each value it passes through can be voted back once the cooldown lets the next vote through: the stake decay ten per thousand, the cover horizon, the bond fraction, the seat fraction and the stake fraction within a factor of two, the window one term. The risk midpoint and the amendment rate move freely within their ranges.',
        })}
    </Explain>

    <h3 class="section-title">{$_('governance.proposalsTitle', { default: 'Proposals' })}</h3>
    <div class="button-stack">
        <Button variant="raised" disabled={me === null} onclick={() => (showNew = !showNew)}>
            <Label>{$_('governance.new', { default: 'New proposal' })}</Label>
        </Button>
    </div>

    {#if outsideElectorate}
        <p class="note">
            {$_('governance.noMandate', {
                default:
                    'Assent belongs to the seed members a ceremony admitted: the vote is a share of the seed brought from outside the community. Your standing came from inside it, so none of these is yours to sign.',
            })}
        </p>
    {/if}

    {#if lapse?.state === 'lapsed'}
        {#if restate !== null && me !== null}
            <!-- What the action does, behind the gray `?` beside it. -->
            <Explain tone="notice" icon="info" summary={lapsedLine}>
                {$_('governance.restoreVoteHelp', {
                    default: 'Restates your seed as it stands: a signature that changes nothing else.',
                })}
            </Explain>
            <div class="proposal-actions">
                <Button variant="outlined" disabled={busy} onclick={restoreVote}>
                    <Label>{$_('governance.restoreVote', { default: 'Count my vote again' })}</Label>
                </Button>
            </div>
        {:else}
            <p class="note">{lapsedLine}</p>
        {/if}
    {:else if lapse?.state === 'lapsing'}
        <p class="note">
            {$_('governance.voteLapsing', {
                values: { date: $epochDate(lapse.epoch) },
                default: `Your vote lapses on ${$epochDate(lapse.epoch)} unless you sign something.`,
            })}
        </p>
    {/if}

    {#if shortfall}
        <p class="note">
            {$_('governance.liveSeed', {
                values: { live: formatNumber(shortfall.live, 2), declared: formatNumber(shortfall.declared, 2) },
                default: `Your vote counts your seed less what you owe back: ${formatNumber(shortfall.live, 2)} of the ${formatNumber(shortfall.declared, 2)} you declared. Paying back what was lent to you restores it the same day.`,
            })}
        </p>
    {/if}

    {#if showNew}
        <div class="new-box">
            <label class="kind-select">
                <span class="k">{$_('governance.kindLabel', { default: 'Kind' })}</span>
                <select bind:value={kindChoice}>
                    <option value="param_change">{$_('governance.kinds.paramChange', { default: 'Change a governed constant' })}</option>
                    <option value="redenominate">{$_('governance.kinds.redenominate', { default: 'Re-denominate the unit' })}</option>
                    <option value="suspend">{$_('governance.kinds.suspend', { default: 'Suspend a member' })}</option>
                    <option value="unsuspend">{$_('governance.kinds.unsuspend', { default: 'Unsuspend a member' })}</option>
                    <option value="validator_power">{$_('governance.kinds.validatorPower', { default: 'Set validator power' })}</option>
                    <option value="seed_amendment">{$_('governance.kinds.seedAmendment', { default: 'Bring a seed from outside' })}</option>
                    <option value="open_corridor">{$_('governance.kinds.openCorridor', { default: 'Open a corridor to another community' })}</option>
                    <option value="close_corridor">{$_('governance.kinds.closeCorridor', { default: 'Close a corridor' })}</option>
                    <option value="repoint_corridor">{$_('governance.kinds.repointCorridor', { default: 'Move a corridor to a recovered chain' })}</option>
                    <option value="corridor_rate">{$_('governance.kinds.corridorRate', { default: "Set a corridor's rate" })}</option>
                    <option value="corridor_forwards">{$_('governance.kinds.corridorForwards', { default: "Switch a corridor's forwarding" })}</option>
                </select>
            </label>

            {#if kindChoice === 'param_change'}
                <div class="form-row">
                    <label class="kind-select">
                        <span class="k">{$_('governance.param', { default: 'Constant' })}</span>
                        <select bind:value={paramKey}>
                            {#each prms?.governed ?? [] as g (g.key)}
                                <option value={g.key}>{g.key}</option>
                            {/each}
                        </select>
                    </label>
                    <NumericInput
                        min={selectedParam?.min ?? 0}
                        bind:value={paramValueStr}
                        label={selectedParam
                            ? $_('governance.valueIn', {
                                  values: { min: selectedParam.min, max: selectedParam.max },
                                  default: `Value (${selectedParam.min} – ${selectedParam.max})`,
                              })
                            : $_('governance.value', { default: 'Value' })}
                    />
                </div>
                {#if selectedParam}
                    <p class="note">
                        {$_('governance.currentValue', {
                            values: { value: formatNumber(selectedParam.value, 3) },
                            default: `Current value: ${formatNumber(selectedParam.value, 3)}`,
                        })}
                        {#if selectedStep?.kind === 'step'}
                            {$_('governance.stepRange', {
                                values: { low: formatNumber(selectedStep.low, 3), high: formatNumber(selectedStep.high, 3) },
                                default: `One enactment moves it to between ${formatNumber(selectedStep.low, 3)} and ${formatNumber(selectedStep.high, 3)}.`,
                            })}
                        {:else if selectedStep?.kind === 'free'}
                            {$_('governance.stepFree', { default: 'It moves freely within its range.' })}
                        {:else if selectedStep?.kind === 'switch'}
                            {$_('governance.stepSwitch', {
                                default: 'A switch: unsealing amounts takes more than two thirds of the seed, since an amount once seen cannot be unseen.',
                            })}
                        {/if}
                    </p>
                    {#if selectedParam.key === 'StakeFraction'}
                        <p class="note">
                            {$_('governance.stakeFraction', {
                                default:
                                    "The largest share of a payer's capacity, or of a seed member's seed, that one stake carries: what a seed reaches through any one payee is at most this share of it.",
                            })}
                        </p>
                    {/if}
                    {#if stepRefused}
                        <p class="note warn">
                            {$_('governance.stepOutside', {
                                default: 'That is outside its range or more than one step from the value in force: the ledger refuses it.',
                            })}
                        </p>
                    {/if}
                {/if}
            {:else if kindChoice === 'redenominate'}
                <div class="form-row">
                    <NumericInput integer min={1} bind:value={redenomNumStr} label={$_('governance.num', { default: 'Numerator' })} />
                    <NumericInput integer min={1} bind:value={redenomDenStr} label={$_('governance.den', { default: 'Denominator' })} />
                </div>
                <Explain
                    tone="notice"
                    icon="info"
                    summary={$_('governance.redenomSummary', {
                        default: 'Re-denomination rescales every amount on the ledger atomically.',
                    })}
                >
                    {$_('governance.redenomNote', {
                        default: 'Prices, debts, stakes and history all move together; relative positions are untouched.',
                    })}
                </Explain>
            {:else if kindChoice === 'corridor_rate'}
                {#key kindChoice}
                    <CorridorProposal mode="rate" bind:kind={corridorKind} />
                {/key}
                <Explain
                    tone="notice"
                    icon="info"
                    summary={$_('corridor.rateSummary', {
                        default: "A corridor's rate is a dial like the cover horizon: more than half the seed carries a vote, one step at a time.",
                    })}
                >
                    {$_('corridor.rateNote', {
                        default:
                            "It is what a payment from that community pays here: this many units for each of theirs, floored to a cent. Either community re-denominating keeps it in real terms by itself.",
                    })}
                </Explain>
            {:else if kindChoice === 'corridor_forwards'}
                {#key kindChoice}
                    <CorridorProposal mode="forwards" bind:kind={corridorKind} />
                {/key}
                <Explain
                    tone="notice"
                    icon="info"
                    summary={$_('corridor.forwardsVoteSummary', {
                        default: 'Forwarding is a switch: more than half the seed carries a vote, and the same vote turns it back.',
                    })}
                />
            {:else if kindChoice === 'open_corridor' || kindChoice === 'close_corridor' || kindChoice === 'repoint_corridor'}
                {#key kindChoice}
                    <CorridorProposal
                        mode={kindChoice === 'open_corridor' ? 'open' : kindChoice === 'close_corridor' ? 'close' : 'repoint'}
                        bind:kind={corridorKind}
                    />
                {/key}
                <Explain
                    term="corridor"
                    tone="notice"
                    icon="info"
                    summary={$_('corridor.voteSummary', {
                        default: 'A corridor is an account of this ledger that stands for another community: more than two thirds of the seed carry it.',
                    })}
                >
                    {$_('corridor.voteNote', {
                        default:
                            "Payments cross it at a rate this community votes, one to one at the opening, funded from the payer's negative debt and cover, and each community's validators attest to the other what it sent. Closing it is refused while it has a bond set aside; a payment still waiting then is lost.",
                    })}
                </Explain>
            {:else if kindChoice === 'seed_amendment'}
                <div class="form-row">
                    <NumericInput min={0} bind:value={seedAmountStr} label={$_('governance.seedAmount', { default: 'Amount you stand behind' })} />
                </div>
                <Explain
                    term="seedMember"
                    tone="notice"
                    icon="info"
                    summary={$_('governance.seedSummary', {
                        default: 'You are asking to be admitted as a seed member. It is a liability, not a rank.',
                    })}
                >
                    {$_('governance.seedNote', {
                        default:
                            'The seed you bring comes from outside the community: if the members it reaches fail, this much of the loss becomes a debt you owe in goods and services. Nobody can propose this on your behalf, and you do not vote on your own.',
                    })}
                </Explain>
            {:else}
                <div class="form-row">
                    <AddressInput bind:value={targetMember} label={$_('governance.member', { default: "Member's address" })} />
                    {#if kindChoice === 'validator_power'}
                        <NumericInput integer min={0} bind:value={powerStr} label={$_('governance.power', { default: 'Power (0 removes)' })} />
                    {/if}
                </div>
                {#if draftAddsValidator}
                    <Explain
                        tone="notice"
                        icon="warning"
                        summary={$_('governance.newValidatorSummary', {
                            default: 'This member is not a validator now: confirm their node is running before this passes.',
                        })}
                    >
                        {$_('governance.newValidator', {
                            default:
                                'The ledger cannot see a node. Their node votes from the height this passes, with the consensus key they registered, so it has to be written with that key and synced by then. Power granted to a node that is not running is a vote nobody casts, and it lowers how many outages the set survives: with five validators and one not running, any single outage among the other four halts the chain.',
                        })}
                    </Explain>
                {/if}
            {/if}

            {#if proposeBlocked}
                <p class="note warn">
                    {$_('governance.proposeFloor', {
                        default:
                            'Your standing is not yet established enough to propose: that takes the seed reaching you, or negative debt you hold, above a small floor. Bringing a seed from outside is the one kind you may propose without it.',
                    })}
                </p>
            {/if}
            <div class="button-stack">
                <Button variant="raised" disabled={busy || proposeBlocked} onclick={propose}>
                    <Label>{$_('governance.submit', { default: 'Submit proposal' })}</Label>
                </Button>
                <Button variant="outlined" onclick={() => (showNew = false)}>
                    <Label>{$_('common.cancel', { default: 'Cancel' })}</Label>
                </Button>
            </div>
        </div>
    {/if}

    {#if (props?.proposals ?? []).length === 0}
        <p class="empty">{$_('governance.none', { default: 'No proposals yet.' })}</p>
    {:else}
        <div class="proposal-list">
            {#each props?.proposals ?? [] as p (p.id)}
                {@const verdict = assentVerdict(me, $myMember, p, dust, epochNow)}
                {@const canWithdraw = !p.enacted && me !== null && p.author === me}
                {@const waitAt = waitsUntil(p, roll)}
                {@const authorSold = !p.enacted && p.kind.type === 'seed_amendment' ? soldLastTerm(authorDetail(p)) : null}
                <div class="proposal-card" class:enacted={p.enacted}>
                    <div class="proposal-head">
                        <span class="proposal-id">#{p.id}</span>
                        <span class="proposal-kind">{kindLabel(p)}</span>
                        {#if p.enacted}
                            <span class="pill enacted-pill">{$_('governance.enacted', { default: 'enacted' })}</span>
                        {:else}
                            <span class="pill open-pill">
                                {$_('governance.assents', {
                                    values: { count: formatNumber(p.assented_seed, 2), threshold: formatNumber(neededFor(p), 2) },
                                    default: `${formatNumber(p.assented_seed, 2)} of the seed, more than ${formatNumber(neededFor(p), 2)} needed`,
                                })}
                            </span>
                        {/if}
                    </div>
                    {#if p.kind.type === 'open_corridor' || p.kind.type === 'repoint_corridor'}
                        {@const fingerprint = proposalSetFingerprint(p.kind)}
                        {@const unit = proposalUnitText(p.kind, $_, formatNumber)}
                        {@const forwards = proposalForwardingText(p.kind, $_)}
                        {#if fingerprint !== null}
                            <p class="note">
                                {$_('corridor.proposalSet', {
                                    values: { fingerprint: groupedFingerprint(fingerprint), height: p.kind.partner_height },
                                    default: `Records the validator set ${groupedFingerprint(fingerprint)}, read at height ${p.kind.partner_height}.`,
                                })}
                                {#if unit !== null}{unit}{/if}
                            </p>
                        {/if}
                        {#if forwards !== null}
                            <p class="note">{forwards}</p>
                        {/if}
                    {/if}
                    {#if !p.enacted && p.kind.type === 'close_corridor'}
                        {@const loses = closeLosesText(p.kind, $_)}
                        {#if loses !== null}
                            <p class="note">{loses}</p>
                        {/if}
                    {/if}
                    {#if !p.enacted && addsValidator(p.kind, validators)}
                        <Explain
                            tone="notice"
                            icon="warning"
                            summary={$_('governance.newValidatorSummary', {
                                default: 'This member is not a validator now: confirm their node is running before this passes.',
                            })}
                        >
                            {$_('governance.newValidator', {
                                default:
                                    'The ledger cannot see a node. Their node votes from the height this passes, with the consensus key they registered, so it has to be written with that key and synced by then. Power granted to a node that is not running is a vote nobody casts, and it lowers how many outages the set survives: with five validators and one not running, any single outage among the other four halts the chain.',
                            })}
                        </Explain>
                    {/if}
                    {#if waitAt !== null}
                        <p class="note">
                            {#if isSeedMember}
                                {$_('governance.waitsSeed', {
                                    values: { date: $epochDate(waitAt) },
                                    default: `It takes effect on ${$epochDate(waitAt)} unless a seed member signs: any signature counts the signer's vote again.`,
                                })}
                            {:else}
                                {$_('governance.waits', {
                                    values: { date: $epochDate(waitAt) },
                                    default: `It passes only because some seed members' votes have lapsed, so it takes effect on ${$epochDate(waitAt)} if it still passes then.`,
                                })}
                            {/if}
                        </p>
                    {:else if tookEffectAfterWait(p)}
                        <p class="note">
                            {$_('governance.tookEffectAfterWait', {
                                default: 'It took effect after a wait, since it passed only because some votes had lapsed.',
                            })}
                        </p>
                    {/if}
                    {#if authorSold !== null}
                        <p class="note">
                            {#if authorSold > 0}
                                {$_('governance.authorSold', {
                                    values: {
                                        member: $memberName(p.author),
                                        amount: formatAmount((n) => formatNumber(n, 2), authorSold, p.author !== me && $othersRounded),
                                    },
                                    default: `${$memberName(p.author)} sold ${formatAmount((n) => formatNumber(n, 2), authorSold, p.author !== me && $othersRounded)} in the last term.`,
                                })}
                            {:else}
                                {$_('governance.authorSoldNothing', {
                                    values: { member: $memberName(p.author) },
                                    default: `${$memberName(p.author)} sold nothing in the last term.`,
                                })}
                            {/if}
                        </p>
                    {/if}
                    <div class="proposal-body">
                        <span class="author">
                            {$_('governance.by', { default: 'proposed by' })} <MemberChip memberId={p.author} size={20} />
                        </span>
                        {#if (verdict === 'offer' && !embedded) || canWithdraw}
                            <div class="proposal-actions">
                                {#if verdict === 'offer' && !embedded}
                                    <Button variant="outlined" disabled={busy} onclick={() => assent(p)}>
                                        <Label>{$_('governance.assent', { default: 'Assent' })}</Label>
                                    </Button>
                                {/if}
                                {#if canWithdraw}
                                    <!-- The author's own word, which only the author takes back. -->
                                    <Button
                                        variant="outlined"
                                        disabled={busy}
                                        title={$_('governance.withdrawHelp', {
                                            default: 'Takes the proposal back for everyone; the assents it gathered are discarded.',
                                        })}
                                        onclick={() => withdraw(p)}
                                    >
                                        <Label>{$_('governance.withdraw', { default: 'Withdraw' })}</Label>
                                    </Button>
                                {/if}
                            </div>
                        {/if}
                        {#if verdict === 'assented'}
                            <span class="note">{$_('governance.youAssented', { default: 'You assented.' })}</span>
                        {:else if verdict === 'own-amendment'}
                            <span class="note">
                                {$_('governance.ownAmendment', {
                                    default:
                                        'This amendment admits you, so it is not yours to assent to — it would be a vote cast with the very seed it grants.',
                                })}
                            </span>
                        {/if}
                    </div>
                </div>
            {/each}
        </div>
    {/if}

    <h3 class="section-title">{$_('governance.paramsTitle', { default: 'Governed constants' })}</h3>
    <div class="params-table-wrap">
        <table class="params-table">
            <thead>
                <tr>
                    <th>{$_('governance.paramCol', { default: 'Constant' })}</th>
                    <th>{$_('governance.valueCol', { default: 'Value' })}</th>
                    <th>{$_('governance.rangeCol', { default: 'Safe range' })}</th>
                </tr>
            </thead>
            <tbody>
                {#each prms?.governed ?? [] as g (g.key)}
                    <tr>
                        <td class="mono">{g.key}</td>
                        <td>{formatNumber(g.value, 3)}</td>
                        <td class="mono">{g.min} – {g.max}</td>
                    </tr>
                {/each}
            </tbody>
        </table>
    </div>
</div>

<style>
    .main-container {
        width: 100%;
        padding: 16px;
        box-sizing: border-box;
        gap: 14px;
        max-width: var(--edet-column);
    }
    .main-container.embedded {
        padding: 0;
    }
    .section-title {
        color: var(--mdc-theme-primary);
        border-bottom: 2px solid var(--mdc-theme-primary);
        padding-bottom: 8px;
        margin: 8px 0 0;
        font-weight: 500;
    }
    .new-box {
        border: 1px dashed var(--mdc-theme-text-hint-on-background, #ccc);
        border-radius: 8px;
        padding: 14px;
        display: flex;
        flex-direction: column;
        gap: 12px;
    }
    .kind-select {
        display: flex;
        flex-direction: column;
        gap: 4px;
        min-width: 220px;
    }
    .kind-select .k {
        font-size: 0.8rem;
        color: var(--mdc-theme-text-secondary-on-surface, #666);
    }
    .kind-select select {
        padding: 10px 12px;
        border: 1px solid var(--mdc-theme-text-hint-on-background, #e0e0e0);
        border-radius: 4px;
        background: var(--mdc-theme-surface, #fff);
        color: var(--mdc-theme-on-surface);
        font-size: 1rem;
        font-family: inherit;
    }
    :global(.dark-theme) .kind-select select {
        background: #2a2a2a;
        border-color: rgba(255, 255, 255, 0.2);
        color: #fff;
    }
    .form-row {
        display: flex;
        gap: 14px;
        align-items: flex-end;
        flex-wrap: wrap;
    }
    .proposal-list {
        display: flex;
        flex-direction: column;
        gap: 10px;
    }
    .proposal-card {
        border: 1px solid var(--mdc-theme-text-hint-on-background, rgba(0, 0, 0, 0.12));
        border-left: 4px solid var(--mdc-theme-primary);
        border-radius: 8px;
        padding: 12px 16px;
        background: var(--mdc-theme-surface, #fff);
        display: flex;
        flex-direction: column;
        gap: 8px;
    }
    :global(.dark-theme) .proposal-card {
        background: #1e1e1e;
        border-top-color: rgba(255, 255, 255, 0.1);
        border-right-color: rgba(255, 255, 255, 0.1);
        border-bottom-color: rgba(255, 255, 255, 0.1);
    }
    .proposal-card.enacted {
        border-left-color: #43a047;
        opacity: 0.85;
    }
    .proposal-head {
        display: flex;
        align-items: center;
        gap: 12px;
        flex-wrap: wrap;
    }
    .proposal-id {
        font-family: monospace;
        color: var(--mdc-theme-text-secondary-on-surface, #888);
    }
    .proposal-kind {
        font-weight: 600;
    }
    .pill {
        margin-left: auto;
        font-size: 0.72rem;
        padding: 2px 10px;
        border-radius: 999px;
        border: 1px solid currentColor;
    }
    .enacted-pill { color: #2e7d32; }
    .open-pill { color: #1565c0; }
    :global(.dark-theme) .enacted-pill { color: #81c784; }
    :global(.dark-theme) .open-pill { color: #64b5f6; }
    .proposal-body {
        display: flex;
        align-items: center;
        gap: 14px;
        flex-wrap: wrap;
    }
    /* Assent and Withdraw on a row of their own under the author, at their
       own widths and side by side, wrapping only when the card is too narrow
       for both. A row of their own because beside the author a button either
       fits or wraps, and by its label's width (Withdraw is wider than Assent,
       and longer in some languages), so the two sat in different places.
       `.button-stack` gives every button a 14rem minimum and stretches it,
       which is for a decision that fills a row. */
    .proposal-actions {
        flex-basis: 100%;
        display: flex;
        flex-wrap: wrap;
        align-items: center;
        gap: 8px;
    }
    .author {
        font-size: 0.88rem;
        color: var(--mdc-theme-text-secondary-on-surface, #666);
        display: inline-flex;
        align-items: center;
        gap: 6px;
    }
    .params-table-wrap {
        overflow-x: auto;
    }
    .params-table {
        border-collapse: collapse;
        width: 100%;
    }
    .params-table th,
    .params-table td {
        text-align: left;
        padding: 8px 12px;
        border-bottom: 1px solid var(--mdc-theme-text-hint-on-background, rgba(0, 0, 0, 0.08));
        font-size: 0.9rem;
    }
    .params-table th {
        color: var(--mdc-theme-text-secondary-on-surface, #666);
        font-weight: 600;
    }
    .mono {
        font-family: monospace;
    }
    .note {
        margin: 0;
        font-size: 0.82rem;
        color: var(--mdc-theme-text-secondary-on-surface, #888);
    }
    .note.warn {
        color: #c62828;
    }
    :global(.dark-theme) .note.warn {
        color: #ef9a9a;
    }
    .empty {
        color: var(--mdc-theme-text-secondary-on-surface, #666);
    }
</style>
