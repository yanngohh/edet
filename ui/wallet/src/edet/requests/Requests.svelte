<script lang="ts">
    import { _ } from 'svelte-i18n';
    import Button, { Label } from '@smui/button';

    import MemberChip from '../../components/MemberChip.svelte';
    import DefaultNote from '../../components/DefaultNote.svelte';
    import Explain from '../../components/Explain.svelte';
    import ExtendTerms from '../../components/ExtendTerms.svelte';
    import OfferIntake from '../../components/OfferIntake.svelte';
    import TradeTerms from '../../components/TradeTerms.svelte';
    import ConfirmMark from '../../components/ConfirmMark.svelte';
    import SigningRow from '../../components/SigningRow.svelte';
    import RotationKeys from '../../components/RotationKeys.svelte';
    import { createSettling } from '../../lib/settling';
    import { confirmIdentity, confirmMember, confirmPublic, namedByValidators, type Confirmation } from '../../lib/confirm';
    import { oppositeOf } from '../../lib/counterparty';
    import { contractsList, copiesOf, corridorsList, customChainId, membersList, myMember, networkId, networkView, paramsView, pendingView } from '../../lib/node';
    import { currentActorId, pendingIdentity } from '../../lib/actors';
    import { memberName, othersRounded } from '../../lib/display';
    import { epochDate } from '../../lib/epoch';
    import { checkPending, declinePending, declinePendingAsKey, envelopeRefusal, pendingCoverage, rejectionMessage, signPending, signPendingAsKey } from '../../lib/submit';
    import { autoDecisions, coveredWhole, decisionInDefault, decisionUnpaid, grantedAmount, noteSigned, scoredDebtor } from '../../lib/autosign';
    import { inDefaultOf } from '../../lib/inDefault';
    import { leftUnpaidPhrase } from '../../lib/due';
    import { acceptancePolicy } from '../../lib/policy';
    import { conservativeInputs, riskInputsOf, riskOf } from '../../lib/risk';
    import { riskLabel, riskLabelText, type RiskLabel } from '../../lib/riskLabel';
    import { hasRule, subjectivePricing, subjectiveRiskOf } from '../../lib/pricing';
    import { txSummary } from '../../lib/txSummary';
    import { extendedContract } from '../../lib/extend';
    import { entryTrade, isMirror, mirrorPaid, readMirror, type Mine } from '../../lib/corridor';
    import { netsEntirely } from '../../lib/repay';
    import { formatDateTime, formatNumber } from '../../common/functions';
    import { derivePublicKey } from '../../lib/crypto';
    import { asKey, asMember, partyKeyHex, partyMember, samePartyAs, type BookedView, type Party, type PendingEntryView } from '../../lib/api';

    let busy = false;
    // Which request the wallet is working on, so ITS button says so: signing
    // checks the request, signs it and waits on the node, and a button that only
    // greys out looks like a tap that did nothing.
    let working: string | null = null;
    // Signed or declined and still listed: the spinner stays until the poll drops it.
    const settling = createSettling();
    $: settling.prune(awaiting.map((e) => e.digest));
    // Review dry-runs, keyed by digest, refreshed lazily per entry: the
    // verdict, and what the sale books where the node served it, which the
    // payment line then reads as exact (`TradeTerms`'s `booked`).
    let checks: Record<string, { ok: boolean; code?: string; booked?: BookedView }> = {};

    $: me = $currentActorId;
    // **A key with no account yet is a party too**: the newcomer whose first
    // purchase is waiting here signs as the key (`PendingKeyWallet`), so the
    // terms read its side and the buttons sign with it, where a member id
    // would leave both without a viewer and Sign a silent no-op.
    $: keySecret = me === null ? $pendingIdentity : null;
    $: viewer = me !== null ? asMember(me) : keySecret ? asKey(derivePublicKey(keySecret)) : null;
    $: awaiting = $pendingView?.awaiting_me ?? [];
    $: mine = $pendingView?.mine ?? [];
    // A request signed now books now, so its due date is today's epoch plus
    // its term — and a term past the cover horizon is flagged in the line
    // itself (`txSummary`), which says it to this member where they are a party.
    $: summarize = (e: PendingEntryView) =>
        txSummary(e.tx, {
            mirrorPaidMinor: paidOf(e),
            t: $_,
            nameOf: $memberName,
            fmt: (n, d) => formatNumber(n, d ?? 2),
            dateOf: $epochDate,
            epoch: $networkView?.epoch,
            coverHorizon: $networkView?.cover_horizon_epochs,
            netsEntirely: paysBack,
            me,
            myKey: me === null && keySecret ? derivePublicKey(keySecret) : null,
        });
    // **A sale that only nets what its seller owes its buyer by IOU** — a
    // repayment, or a part payment that still moves no balance — read off this
    // member's own contracts the way the ledger reads the book
    // (`lib/repay.ts`). Nothing on the request says so. It grants no credit,
    // so it has no buyer to score, and it is described as the seller paying
    // the buyer back.
    $: dust = $networkView?.dust ?? 0;
    $: paysBack = (tx: Record<string, any>): boolean => netsEntirely(tx, $contractsList, dust);
    // **A payment arriving through a corridor is read as the sale it is**, the
    // corridor row the buyer (`lib/corridor.ts`): the same terms, payment line
    // and score as any request, and no invitation, since nobody invited this
    // payment and the row seats a newcomer. One that does not say what its
    // evidence says is shown as it is and not offered for a signature.
    $: ownParty = ((): Mine =>
        me !== null
            ? { member: me, keys: [...($myMember?.keys ?? []), ...($myMember?.retired_keys ?? [])] }
            : { member: null, keys: keySecret ? [Array.from(derivePublicKey(keySecret), (b) => b.toString(16).padStart(2, '0')).join('')] : [] })();
    $: tradeOf = (e: PendingEntryView): Record<string, any> =>
        entryTrade(e, ownParty, $networkView?.chain_id, $corridorsList)?.tx ?? e.tx;
    $: mirrorUnsound = (e: PendingEntryView): boolean =>
        isMirror(e.tx) && !readMirror(e, ownParty, $networkView?.chain_id).ok;
    // **A payment that goes on past this community** is this ledger's to
    // forward, by a crank nobody signs, and never a beneficiary's to mirror
    // (`ET-COR-005`): said as such, not as a mismatch.
    $: mirrorRouted = (e: PendingEntryView): boolean => {
        const read = isMirror(e.tx) ? readMirror(e, ownParty, $networkView?.chain_id) : null;
        return read !== null && !read.ok && read.problem === 'route';
    };
    // **What a payment from another community pays here, held to this
    // ledger's rate** (`corridor.ts::mirrorPaid`): the partner's amount in the
    // evidence at the rate `/corridors` lists, against the figure the node
    // served beside the entry. Said in the summary where it holds; where it
    // does not, the request is contradicted and neither button acts on it.
    $: paidOf = (e: PendingEntryView): number | null => {
        const paid = mirrorPaid(e, $corridorsList);
        return paid.state === 'checked' ? paid.paidMinor : null;
    };
    $: paidContradicted = (e: PendingEntryView): boolean => mirrorPaid(e, $corridorsList).state === 'contradicted';
    // **Whether the validators signed the rate it is read at**: the corridors
    // as `/corridors` lists them, confirmed like any figure.
    let rates: Confirmation | null = null;
    $: if ($corridorsList && awaiting.some((e) => isMirror(e.tx))) {
        void confirmPublic('corridors', $corridorsList).then((c) => (rates = c));
    }
    $: debtorOf = (e: PendingEntryView): number | null =>
        me === null || paysBack(tradeOf(e)) ? null : scoredDebtor(tradeOf(e), me);
    // The creditor being paid back is the one whose signature discharges it.
    $: paidToMe = (e: PendingEntryView): boolean =>
        me !== null && paysBack(e.tx) && partyMember((e.tx as { Sale: { buyer: Party } }).Sale.buyer) === me;
    // The same score the acceptance rule read when it left this one to you.
    $: scoreOf = (e: PendingEntryView): number | null => {
        if (me === null) return null;
        const debtor = debtorOf(e);
        if (debtor === null) return null;
        const row = $membersList.find((m) => m.id === debtor);
        // riskOf itself returns null both for "no row" and for "row present
        // but its risk fields are hidden" (authenticated reads) —
        // either way this review score is unavailable, never guessed. A row
        // rounded for this viewer is scored at the bound the rule reads.
        return riskOf(row, $paramsView, $othersRounded);
    };
    // Whether the buyer's capacity covers the whole purchase, as the rule
    // reads it: which of its two thresholds a held request stands against.
    $: coveredOf = (e: PendingEntryView): boolean => {
        const debtor = debtorOf(e);
        if (debtor === null) return false;
        const row = $membersList.find((m) => m.id === debtor);
        const open = row?.open_default;
        const clean = typeof open === 'number' && Number.isFinite(open) && open <= ($networkView?.dust ?? 0);
        return clean && coveredWhole(row ?? null, grantedAmount(e.tx), $othersRounded);
    };
    // **The member's own price, where they have set one** — shown BESIDE the
    // ledger's rather than in place of it. The protocol's score is the
    // community's reading; a client that replaced it silently would be
    // presenting a private judgement as a public fact.
    $: mineOf = (e: PendingEntryView): number | null => {
        if (me === null) return null;
        const debtor = debtorOf(e);
        if (debtor === null || !hasRule($subjectivePricing, debtor)) return null;
        const inputs = riskInputsOf($membersList.find((m) => m.id === debtor));
        if (inputs === null) return null;
        return subjectiveRiskOf(debtor, conservativeInputs(inputs, $othersRounded), $paramsView, $subjectivePricing);
    };
    // **Whether the validators signed the figures this score is read from.**
    // A person signs these by hand, on the reading node's word unless more
    // than a third of the voting power vouched for the same row
    // (`lib/confirm.ts`); a contradiction says the reading node is lying.
    let confirmations: Record<number, Confirmation> = {};
    $: {
        for (const e of awaiting) {
            const debtor = debtorOf(e);
            if (debtor === null) continue;
            void confirmMember('risk', debtor, $membersList.find((m) => m.id === debtor)).then((c) => {
                if (confirmations[debtor] !== c) confirmations = { ...confirmations, [debtor]: c };
            });
        }
    }
    $: confirmationOf = (e: PendingEntryView): Confirmation | null => {
        const debtor = debtorOf(e);
        return debtor === null ? null : (confirmations[debtor] ?? null);
    };
    // **Whether the validators signed who the other side of a request is.** A
    // sale names its counterparty by id and the line above names it by the
    // address this node lists for that id, which a node that listed the real
    // seller's address on an accomplice's row would have the member pay
    // (`lib/confirm.ts::confirmIdentity`). Asked of every request that puts
    // this member opposite a member.
    let identities: Record<number, Confirmation> = {};
    $: {
        for (const e of awaiting) {
            const opposite = oppositeOf(e.tx, viewer);
            if (opposite === null) continue;
            const id = opposite.member;
            const row = $membersList.find((m) => m.id === id);
            void confirmIdentity(id, { id, address: row?.address }).then((c) => {
                if (identities[id] !== c) identities = { ...identities, [id]: c };
            });
        }
    }
    $: identityOf = (e: PendingEntryView): Confirmation | null => {
        const opposite = oppositeOf(e.tx, viewer);
        return opposite === null ? null : (identities[opposite.member] ?? null);
    };
    // **A purchase this member would PAY for is held until the validators
    // named the seller**: the signature refuses it too (`submit.ts::signPending`).
    $: sellerNamed = (e: PendingEntryView): boolean => namedByValidators(identityOf(e));
    $: sellerHeld = (e: PendingEntryView): boolean => oppositeOf(e.tx, viewer)?.seller === true && !sellerNamed(e);
    /**
     * **A score at its ceiling for a reason is named, not shown**
     * (`lib/riskLabel.ts`): "no history yet" for a buyer nobody has backed,
     * "at their limit" for one drawn to their ceiling, read off the same
     * inputs as the figure it replaces, and "in default" for a buyer in
     * default, whatever it scores. A counterparty with no history is never
     * declined by machine, so with the rule on that one is held for you.
     */
    $: labelOf = (e: PendingEntryView, score: number | null): RiskLabel | null => {
        const debtor = debtorOf(e);
        if (debtor === null) return null;
        const row = $membersList.find((m) => m.id === debtor);
        const inputs = riskInputsOf(row);
        return riskLabel(inputs && conservativeInputs(inputs, $othersRounded), score, row?.open_default, dust, row?.seed);
    };
    /**
     * **The buyer's open default, said on the request that would leave it
     * owing** (`lib/inDefault.ts`), off its row and every row this device
     * holds: nothing for a party that would not owe. A key with no account
     * yet, asked to sell, owes nobody anything a sale could net, so its
     * buyer is the member that would owe.
     */
    $: defaultOf = (e: PendingEntryView) => {
        const opposite = me === null ? oppositeOf(tradeOf(e), viewer) : null;
        const debtor = me !== null ? debtorOf(e) : opposite !== null && !opposite.seller ? opposite.member : null;
        if (debtor === null) return null;
        const row = $membersList.find((m) => m.id === debtor);
        const rounded = $othersRounded && typeof row?.corridor !== 'string';
        const known = inDefaultOf(debtor, row, rounded, dust, [...$contractsList, ...($myMember?.owed ?? [])]);
        return known === null ? null : { member: debtor, known };
    };
    $: pct = (r: number) => Math.round(r * 100);
    // **The row an extension asks to move**, read off this member's own
    // contracts: who owes whom, how much, and the date it stands at, which the
    // request's one line does not carry.
    $: extendOf = (e: PendingEntryView) => extendedContract(e.tx, $contractsList);
    // **A request nothing later can mend is not offered for a signature**: its
    // window has closed, or the envelope is spent or unreadable. Signing it
    // would put the signature in the pool and lose the trade at proposal.
    $: refusalOf = (e: PendingEntryView): string | null =>
        envelopeRefusal(e, $networkView?.epoch, checks[e.digest]?.ok === false ? checks[e.digest]?.code : undefined);
    // **A request whose served digest does not cover what it shows is
    // contradicted**, and neither button acts on it: a signature would sign
    // something unseen, and a decline would remove whatever entry the node
    // keys on that digest — the member's own real request
    // (`submit.ts::pendingCoverage`). Read again when the chain this device
    // signs for changes.
    $: signingChain = `${$networkView?.chain_id ?? ''}|${$networkId}|${$customChainId}`;
    $: contradicted = (e: PendingEntryView): boolean => signingChain !== '' && pendingCoverage(e) === 'contradicted';
    $: noteCodeOf = (e: PendingEntryView): string | null =>
        refusalOf(e) ?? (checks[e.digest] && !checks[e.digest].ok ? (checks[e.digest].code ?? 'ET-UNKNOWN') : null);

    $: for (const e of awaiting) {
        if (!(e.digest in checks)) {
            checks[e.digest] = { ok: true };
            void checkPending(e).then((r) => {
                checks = { ...checks, [e.digest]: r };
            });
        }
    }

    /**
     * Who this request is still waiting on.
     *
     * A required party may be a KEY rather than a member — the
     * newcomer whose account this very trade will seat — and there is no name
     * to look up for somebody the ledger has not met. They are shown by the
     * short form of their key, which is the only name they have.
     */
    function waitingOn(e: PendingEntryView): string {
        return e.required
            .filter((p) => !e.signed_by.some((s) => samePartyAs(s, p)))
            .map((p) => {
                const id = partyMember(p);
                if (id !== null) return $memberName(id);
                const hex = partyKeyHex(p) ?? '';
                // One expression for the short form, used as the value AND
                // inside the default: written twice, the inline copy carried
                // the ellipsis as literal text where `en.json` carries it
                // inside `{key}`, and the drift gate reads the fixed text.
                const short = `${hex.slice(0, 8)}…`;
                return $_('requests.newcomer', {
                    values: { key: short },
                    default: `a new account (${short})`,
                });
            })
            .join(', ');
    }

    /**
     * The short form of the key that opened this entry on my invitation, or
     * null when a member opened it. One expression for the value AND the
     * default, for the same reason `waitingOn` has one: the ellipsis lives
     * inside `{key}` in `en.json`, and the drift gate reads the fixed text.
     */
    /**
     * A purchase's summary already names both parties, and whoever opened it
     * is one of them (a key on the seller's invitation included), so a
     * "from" line beside it prints the same address a second time.
     */
    function summaryNamesInitiator(e: PendingEntryView): boolean {
        // A mirror's summary names the corridor and the sender it comes from.
        if (isMirror(e.tx)) return true;
        const sale = (e.tx as { Sale?: { seller: Party; buyer: Party } }).Sale;
        if (!sale) return false;
        const parties = [sale.seller, sale.buyer];
        if (parties.some((p) => partyMember(p) === e.initiator)) return true;
        return e.opener ? parties.some((p) => samePartyAs(p, e.opener as Party)) : false;
    }

    function openedByKey(e: PendingEntryView): string | null {
        const hex = e.opener ? partyKeyHex(e.opener) : null;
        return hex === null ? null : `${hex.slice(0, 8)}…`;
    }

    async function sign(e: PendingEntryView) {
        busy = true;
        working = e.digest;
        try {
            // A purchase signed here draws on the buyer as the rule's own
            // signatures do, until a reading shows it (`autosign.ts::granted`).
            if (!keySecret) noteSigned(e);
            // Asked only of a request that has this member pay a seller: any
            // other has no seller to name, and a plain no would refuse it.
            const named = oppositeOf(e.tx, viewer)?.seller === true ? sellerNamed(e) : undefined;
            if (await (keySecret ? signPendingAsKey(e, keySecret, named) : signPending(e, named))) settling.add(e.digest);
        } finally {
            busy = false;
            working = null;
        }
    }

    async function decline(e: PendingEntryView) {
        busy = true;
        working = e.digest;
        try {
            const no = (x: PendingEntryView) => (keySecret ? declinePendingAsKey(x, keySecret) : declinePending(x));
            if (await no(e)) {
                settling.add(e.digest);
                // **A payment several nodes offered is declined at each**
                // (`copiesOf`): the next node's copy would take its place.
                for (const copy of copiesOf(e.digest)) await no(copy);
            }
        } finally {
            busy = false;
            working = null;
        }
    }

</script>

<div class="main-container flex-column">
    <Explain term="risk" summary={$_('requests.summary', { default: 'Transactions that need more than one signature meet here.' })}>
        {$_('requests.intro', {
            default:
                'What others ask of you, and what you sent that still waits on them. Nothing binds until every required party has signed from their own device.',
        })}
    </Explain>

    {#if !$acceptancePolicy.auto}
        <Explain
            term="acceptanceRule"
            tone="notice"
            icon="tune"
            summary={$_('requests.autoOffSummary', { default: 'Your acceptance rule is off, so every request waits here.' })}
        >
            {$_('requests.autoOff', {
                default: 'Turn it on from My Wallet to have purchases the community covers whole signed for you.',
            })}
        </Explain>
    {/if}

    <h3 class="section-title">{$_('requests.awaitingTitle', { default: 'Awaiting your signature' })}</h3>
    <OfferIntake />
    {#if awaiting.length === 0}
        <p class="empty">{$_('requests.noneAwaiting', { default: 'Nothing waits on you.' })}</p>
    {:else}
        <div class="list">
            {#each awaiting as e (e.digest)}
                {@const score = scoreOf(e)}
                {@const label = labelOf(e, score)}
                {@const price = mineOf(e)}
                {@const priceLabel = labelOf(e, price)}
                {@const extended = extendOf(e)}
                {@const owing = defaultOf(e)}
                <div class="request-card">
                    <div class="request-head">
                        <span class="summary">{summarize(e)}</span>
                        {#if isMirror(e.tx) && paidOf(e) !== null}<ConfirmMark status={rates} />{/if}
                        <ConfirmMark status={identityOf(e)} />
                    </div>
                    <div class="request-meta">
                        {#if !summaryNamesInitiator(e)}
                        <span class="from">
                            {$_('requests.from', { default: 'from' })}
                            {#if openedByKey(e) !== null}
                                <!-- Opened by a key on this member's invitation: the
                                     newcomer's own first purchase, charged to me. -->
                                {$_('requests.newcomer', {
                                    values: { key: openedByKey(e) },
                                    default: `a new account (${openedByKey(e)})`,
                                })}
                            {:else}
                                <MemberChip memberId={e.initiator} size={20} />
                            {/if}
                        </span>
                        {/if}
                        {#if score !== null}
                            <span class="risk-pill">
                                {#if label === 'no-history' && $acceptancePolicy.auto}
                                    {$_('requests.heldNewcomer', { default: 'no history yet, so this one is yours to judge' })}
                                {:else if label !== null}
                                    {riskLabelText(label, $_)}
                                {:else if $acceptancePolicy.auto && coveredOf(e) && score > $acceptancePolicy.accept}
                                    {$_('requests.heldCovered', {
                                        values: {
                                            risk: pct(score),
                                            accept: pct($acceptancePolicy.accept),
                                        },
                                        default: `risk ${pct(score)}% — your rule signs a covered purchase up to ${pct($acceptancePolicy.accept)}%`,
                                    })}
                                {:else if $acceptancePolicy.auto && !coveredOf(e) && score < $acceptancePolicy.reject}
                                    {$_('requests.heldBand', {
                                        values: {
                                            risk: pct(score),
                                            reject: pct($acceptancePolicy.reject),
                                        },
                                        default: `risk ${pct(score)}% — your rule declines an IOU from ${pct($acceptancePolicy.reject)}%`,
                                    })}
                                {:else}
                                    {$_('requests.riskOnly', {
                                        values: { risk: pct(score) },
                                        default: `risk ${pct(score)}%`,
                                    })}
                                {/if}
                            </span>
                            <ConfirmMark status={confirmationOf(e)} />
                        {/if}
                        {#if price !== null}
                            <span class="risk-pill">
                                {#if priceLabel !== null}
                                    {$_('requests.yourPriceLabel', {
                                        values: { label: riskLabelText(priceLabel, $_) },
                                        default: `your rule: ${riskLabelText(priceLabel, $_)}`,
                                    })}
                                {:else}
                                    {$_('requests.yourPrice', {
                                        values: { risk: pct(price) },
                                        default: `your rule: ${pct(price)}%`,
                                    })}
                                {/if}
                            </span>
                        {/if}
                    </div>
                    {#if owing}<DefaultNote member={owing.member} known={owing.known} />{/if}
                    <TradeTerms showDue={false} tx={tradeOf(e)} {viewer} booked={checks[e.digest]?.booked ?? null} />
                    {#if extended}<ExtendTerms contract={extended} />{/if}
                    <RotationKeys tx={e.tx} />
                    {#if paidToMe(e)}
                        <!-- Being paid back asks the creditor to confirm a
                             delivery nobody else saw: their signature is what
                             discharges the debt, and no rule of theirs signs it. -->
                        <p class="repay-note">
                            {$_('requests.repayNote', {
                                default:
                                    'Sign only once you have received what it pays for. It comes off what they owe you, and your signature is what discharges it.',
                            })}
                        </p>
                    {/if}
                    {#if contradicted(e)}
                        <p class="invalid-note" role="alert">
                            {$_('requests.contradicted', {
                                default:
                                    'This request does not match the digest it was served with, so this device will neither sign nor decline it: either could act on a different request. The node that served it is not telling the truth about it.',
                            })}
                        </p>
                    {:else if paidContradicted(e)}
                        <p class="invalid-note" role="alert">
                            {$_('requests.mirrorPaidContradicted', {
                                default:
                                    "What this request says you are paid is not what this community's rate gives for the payment its evidence carries, so this device will neither sign nor decline it while they differ.",
                            })}
                        </p>
                    {:else if mirrorRouted(e)}
                        <p class="invalid-note" role="alert">
                            {$_('requests.mirrorRouted', {
                                default:
                                    'This payment goes on past this community to another one, so it is carried on by this community and is not yours to sign.',
                            })}
                        </p>
                    {:else if mirrorUnsound(e)}
                        <p class="invalid-note" role="alert">
                            {$_('requests.mirrorUnsound', {
                                default:
                                    "This payment does not match the partner's evidence it carries, or it is not made to you, so this device will not sign it.",
                            })}
                        </p>
                    {:else if sellerHeld(e)}
                        <p class="invalid-note" role="alert">
                            {$_('requests.sellerUnconfirmed', {
                                default:
                                    'The validators have not named this seller: only the node you read from has. This device signs a purchase only for a seller they named; try again in a moment.',
                            })}
                        </p>
                    {:else if noteCodeOf(e) !== null}
                        <p class="invalid-note" role="alert">
                            {$_('requests.invalidNow', {
                                values: { reason: rejectionMessage(noteCodeOf(e) ?? 'ET-UNKNOWN') },
                                default: `As things stand this would be rejected: ${rejectionMessage(noteCodeOf(e) ?? 'ET-UNKNOWN')}`,
                            })}
                        </p>
                    {/if}
                    <SigningRow working={working === e.digest || $settling.has(e.digest)} min="9rem">
                        <Button
                            variant="raised"
                            disabled={busy || refusalOf(e) !== null || contradicted(e) || paidContradicted(e) || mirrorUnsound(e) || sellerHeld(e)}
                            onclick={() => sign(e)}
                        >
                            <Label>{$_('requests.sign', { default: 'Sign' })}</Label>
                        </Button>
                        <Button variant="outlined" disabled={busy || contradicted(e) || paidContradicted(e)} onclick={() => decline(e)}>
                            <Label>{$_('requests.decline', { default: 'Decline' })}</Label>
                        </Button>
                    </SigningRow>
                    <span class="digest-line mono">{e.digest.slice(0, 12)}…</span>
                </div>
            {/each}
        </div>
    {/if}

    <h3 class="section-title">{$_('requests.mineTitle', { default: 'Waiting on others' })}</h3>
    {#if mine.length === 0}
        <p class="empty">{$_('requests.noneMine', { default: 'No open requests of yours.' })}</p>
    {:else}
        <div class="list">
            {#each mine as e (e.digest)}
                {@const extended = extendOf(e)}
                <div class="request-card mine">
                    <div class="request-head">
                        <span class="summary">{summarize(e)}</span>
                    </div>
                    <div class="request-meta">
                        <span>
                            {$_('requests.waitingOn', {
                                values: { names: waitingOn(e) },
                                default: `Waiting on: ${waitingOn(e)}`,
                            })}
                        </span>
                        <span class="digest mono">{e.digest.slice(0, 12)}…</span>
                    </div>
                    <TradeTerms showDue={false} tx={e.tx} {viewer} />
                    {#if extended}<ExtendTerms contract={extended} />{/if}
                    <RotationKeys tx={e.tx} />
                    {#if contradicted(e)}
                        <p class="invalid-note" role="alert">
                            {$_('requests.contradicted', {
                                default:
                                    'This request does not match the digest it was served with, so this device will neither sign nor decline it: either could act on a different request. The node that served it is not telling the truth about it.',
                            })}
                        </p>
                    {/if}
                    <div class="button-stack">
                        {#if me !== null && (e.initiator === me || e.required.some((p) => partyMember(p) === me))}
                            <Button variant="outlined" disabled={busy || contradicted(e)} onclick={() => decline(e)}>
                                <Label>{$_('requests.withdraw', { default: 'Withdraw' })}</Label>
                            </Button>
                        {/if}
                    </div>
                </div>
            {/each}
        </div>
    {/if}

    {#if $autoDecisions.length > 0}
        <h3 class="section-title">{$_('requests.autoTitle', { default: 'Decided by your rule' })}</h3>
        <div class="list">
            {#each $autoDecisions as d (d.digest)}
                {@const unpaid = decisionUnpaid(d)}
                {@const owing = decisionInDefault(d)}
                <div class="request-card auto" class:declined={d.band === 'reject'}>
                    <div class="request-head">
                        <span class="summary">{txSummary(d.tx, { t: $_, nameOf: $memberName, fmt: (n, dd) => formatNumber(n, dd ?? 2), dateOf: $epochDate, me })}</span>
                    </div>
                    <div class="request-meta">
                        <span class="risk-pill">
                            {#if d.repayment}
                                {$_('requests.autoRepaid', { default: 'signed for you — it pays down what you owe them' })}
                            {:else if d.covered}
                                {$_('requests.autoCovered', { default: 'signed for you — the community covers all of it' })}
                            {:else if d.label}
                                {d.band === 'accept'
                                    ? $_('requests.autoSignedLabel', {
                                          values: { label: riskLabelText(d.label, $_) },
                                          default: `signed for you — ${riskLabelText(d.label, $_)}`,
                                      })
                                    : $_('requests.autoDeclinedLabel', {
                                          values: { label: riskLabelText(d.label, $_) },
                                          default: `declined for you — ${riskLabelText(d.label, $_)}`,
                                      })}
                            {:else}
                                {d.band === 'accept'
                                    ? $_('requests.autoSigned', {
                                          values: { risk: pct(d.risk) },
                                          default: `signed for you — risk ${pct(d.risk)}%`,
                                      })
                                    : $_('requests.autoDeclined', {
                                          values: { risk: pct(d.risk) },
                                          default: `declined for you — risk ${pct(d.risk)}%`,
                                      })}
                            {/if}
                        </span>
                        <!-- The list survives a restart, which is the point:
                             the member was elsewhere while it was written. A
                             date is what makes it readable afterwards. -->
                        <span class="when">{formatDateTime(d.at)}</span>
                        <span class="digest mono">{d.digest.slice(0, 12)}…</span>
                    </div>
                    {#if owing}<DefaultNote member={d.debtor} known={owing} />{/if}
                    <!-- **What a sale the rule signed left owed to the
                         community** (`autosign.ts::signedLeftUnpaid`): the
                         member read no card for it, so the line is here. -->
                    {#if unpaid}
                        <p class="unpaid-note">{leftUnpaidPhrase(unpaid, $_, $epochDate)}</p>
                    {/if}
                </div>
            {/each}
        </div>
    {/if}
</div>

<style>
    .main-container {
        width: 100%;
        padding: 16px;
        box-sizing: border-box;
        gap: 14px;
        max-width: var(--edet-column);
    }
    .section-title {
        color: var(--mdc-theme-primary);
        border-bottom: 2px solid var(--mdc-theme-primary);
        padding-bottom: 8px;
        margin: 8px 0 0;
        font-weight: 500;
    }
    .list {
        display: flex;
        flex-direction: column;
        gap: 10px;
    }
    .request-card {
        border: 1px solid var(--mdc-theme-text-hint-on-background, rgba(0, 0, 0, 0.12));
        border-left: 4px solid #1565c0;
        border-radius: 8px;
        padding: 12px 16px;
        background: var(--mdc-theme-surface, #fff);
        display: flex;
        flex-direction: column;
        gap: 8px;
    }
    /* The three theme sides, plus the BASE edge — `#1565c0` is unreadable on
       #1e1e1e. This ties on specificity with the status modifiers below and
       loses to them on source order, so `mine`, `auto` and `declined` still
       show; only the default edge is re-themed. */
    :global(.dark-theme) .request-card {
        background: #1e1e1e;
        border-top-color: rgba(255, 255, 255, 0.1);
        border-right-color: rgba(255, 255, 255, 0.1);
        border-bottom-color: rgba(255, 255, 255, 0.1);
        border-left-color: #64b5f6;
    }
    .request-card.mine {
        border-left-color: var(--mdc-theme-text-secondary-on-surface, #9e9e9e);
        opacity: 0.92;
    }
    .request-card.auto {
        border-left-color: #2e7d32;
        opacity: 0.9;
    }
    .request-card.auto.declined {
        border-left-color: #c62828;
    }
    /* A pill wraps inside its card: on a phone a label as long as a held
       request's reason ran past the card's edge. */
    .risk-pill {
        font-size: 0.75rem;
        padding: 2px 10px;
        border-radius: 12px;
        border: 1px solid currentColor;
        color: var(--mdc-theme-text-secondary-on-surface, #777);
        max-width: 100%;
        box-sizing: border-box;
        overflow-wrap: anywhere;
    }
    .summary {
        font-weight: 600;
        line-height: 1.45;
    }
    .request-meta {
        display: flex;
        gap: 16px;
        align-items: center;
        flex-wrap: wrap;
        font-size: 0.85rem;
        color: var(--mdc-theme-text-secondary-on-surface, #666);
    }
    .from {
        display: inline-flex;
        align-items: center;
        gap: 6px;
    }
    .digest {
        margin-left: auto;
    }
    .digest-line {
        align-self: flex-end;
        font-size: 0.75rem;
        color: var(--mdc-theme-text-secondary-on-surface, #777);
    }
    .when {
        font-variant-numeric: tabular-nums;
        opacity: 0.75;
    }
    .mono {
        font-family: monospace;
    }
    .invalid-note {
        margin: 0;
        font-size: 0.85rem;
        color: #b71c1c;
        background: rgba(211, 47, 47, 0.06);
        border-left: 3px solid rgba(211, 47, 47, 0.5);
        padding: 6px 10px;
        border-radius: 0 4px 4px 0;
    }
    :global(.dark-theme) .invalid-note {
        color: #ef9a9a;
        background: rgba(211, 47, 47, 0.12);
    }
    .repay-note {
        margin: 0;
        font-size: 0.85rem;
        color: var(--mdc-theme-text-secondary-on-surface, #666);
    }
    .unpaid-note {
        margin: 0;
        font-size: 0.85rem;
        color: #e65100;
    }
    :global(.dark-theme) .unpaid-note {
        color: #ffcc80;
    }
    .empty {
        color: var(--mdc-theme-text-secondary-on-surface, #666);
    }
</style>
