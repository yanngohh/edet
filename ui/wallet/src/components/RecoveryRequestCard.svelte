<script lang="ts">
    /**
     * **A request to recover a frozen ledger, as a seed member is asked to
     * sign it** (`lib/recovery.ts`). Nothing in the app offers a recovery: the
     * card exists only while a request code that reached the buyer's-code
     * intake is on screen, and it keeps nothing once dismissed (what was
     * signed is kept by `recovery.ts::rememberAssent`, apart from the card).
     *
     * What it may sign is decided by `recoveryVerdict` from the request, this
     * wallet's declared chain, today's day, the member's declared seed and
     * what the validators' nodes serve as the last block, asked of every
     * declared node ANONYMOUSLY and believed at more than a third of the power
     * (`vouch.ts::confirmedRead`), beside the height those answers were read
     * at (`recovery.ts::headClass`). Not `confirm.ts::confirmPublic`: there a
     * mismatch strikes the node that was read, and here a mismatch is the
     * REQUEST's — a ledger still running, or another state — and the card says
     * so and refuses to sign. So does a request for a block below the highest
     * this device ever saw confirmed (`vouch.ts::lastConfirmedHeight`), however
     * long ago: a set that aged out confirms nothing, which must not make the
     * old block of a running ledger signable. An unconfirmed head (a frozen ledger's
     * survivors may hold a third or less) is signable once the warning is on
     * screen.
     *
     * **The set it accepts is shown, not only its hash**: the request carries
     * each validator's consensus key and power, the fingerprint recomputed
     * from them when the code was read (`recovery.ts::parseRecoveryRequest`),
     * each key named by the member whose row the validators confirm holds it
     * (`validators.ts::membersOfKeys`), with its power and share, so a seed
     * member compares the roll with what the operators agreed.
     *
     * **Signing asks a fresh proof** (`reauth.ts`, `guarded.ts::signRecoveryAssent`),
     * decided: the code leaves the device, cannot be taken back, puts the
     * member's seed behind re-founding the ledger and accepts the new
     * validator set, so it outlives the session as the other guarded acts do.
     *
     * **A request for a state this member already assented to re-founding, as
     * another ledger or under another validator set, says so** before it is
     * signed (`recovery.ts::earlierAssent`, kept by `signRecoveryAssent`): two
     * re-foundings of one state split the community. A notice, never a
     * refusal: a first re-founding that never started is a reason to sign a
     * second.
     */
    import { _ } from 'svelte-i18n';
    import { get } from 'svelte/store';
    import Button, { Label } from '@smui/button';

    import Explain from './Explain.svelte';
    import QrCodeDisplay from './QrCodeDisplay.svelte';
    import ReauthDialog from './ReauthDialog.svelte';
    import { currentActorId, heldSecret } from '../lib/actors';
    import { customChainId, myMember, networkId, networkNodes, networkView } from '../lib/node';
    import { memberName } from '../lib/display';
    import { membersOfKeys, withShares } from '../lib/validators';
    import { declaredChainId } from '../lib/networks';
    import { confirmedHeights, confirmedRead } from '../lib/vouch';
    import { chainIdOrReport, custodyOrReport } from '../lib/submit';
    import { copyText } from '../lib/display';
    import { zero } from '../lib/crypto';
    import { epochOffsetSecs, epochSecs, epochStartMs } from '../lib/epoch';
    import { formatDate, formatPercentage } from '../common/functions';
    import { errorStore } from '../common/errorStore';
    import { signRecoveryAssent } from '../lib/guarded';
    import {
        calendarDay,
        earlierAssent,
        headClass,
        headFigures,
        headOf,
        nodeHeadClass,
        recoveryRequest,
        recoveryVerdict,
        signable,
        signedRecoveries,
        type NodeHead,
        type RecoveryHead,
        type RecoveryRequest,
    } from '../lib/recovery';

    export let request: RecoveryRequest;

    /** While the validators' nodes are asked; nothing is signed meanwhile. */
    let reading = true;
    let head: RecoveryHead | null = null;
    /** The height the validators' answers were read at (`headClass`). */
    let reference: number | null = null;
    /** What each declared node answered, in the order declared
     *  (`recovery.ts::nodeHeadClass`): a contradiction names its nodes. */
    let nodes: NodeHead[] = [];
    /** The members the validators confirm hold the new set's keys. */
    let names = new Map<string, number>();
    $: named = withShares(request.set, names);
    /** The assent code once signed. Shown, never stored. */
    let assent: string | null = null;

    $: chainId = declaredChainId($networkId, $customChainId);
    $: me = $currentActorId;
    // The member's own detail, and only once it is this member's: a seed
    // read off another identity's row would sign for the wrong standing.
    $: mySeed = me !== null && $myMember?.id === me ? ($myMember.seed?.declared ?? 0) : null;
    // Recomputed at every poll, so a card left open past midnight moves on.
    $: today = calendarDay(Date.now(), epochSecs($networkView), epochOffsetSecs($networkView));
    // The highest block this device ever saw the validators confirm on this
    // ledger, aged by nothing: a request for an earlier block is for a state
    // the ledger had moved past.
    $: lastSeen = chainId === null ? null : ($confirmedHeights[chainId] ?? null);
    $: verdict = recoveryVerdict(request, { chainId, today, me, mySeed, head, reference, lastSeen });
    $: shown = headClass(request, head, reference);
    // What this member already assented to for the state this request re-founds.
    $: earlier = earlierAssent(request, me, $signedRecoveries);
    $: date = formatDate(epochStartMs(request.day, epochSecs($networkView), epochOffsetSecs($networkView)));
    $: fingerprint = `${request.fingerprint.slice(0, 16)}…`;
    $: from = request.from;
    $: to = request.to;
    $: height = request.height;
    // The block the contradiction names: the one they signed, else the
    // height their answers were read at.
    $: served = head?.height ?? reference ?? 0;

    // Asked once per request on screen: the intake keys the card on it, and an
    // answer that comes back for a request no longer shown is dropped.
    let asked: RecoveryRequest | null = null;
    $: if (request !== asked) {
        asked = request;
        readHead(request, chainId);
    }

    function readHead(req: RecoveryRequest, chain: string | null) {
        head = null;
        reference = null;
        nodes = [];
        names = new Map();
        // Another ledger's request is not checked against this one's nodes.
        if (req.from !== chain) {
            reading = false;
            return;
        }
        reading = true;
        // Who holds each key of the new set, among the ledger's validators,
        // as their own rows say it where the validators confirm them.
        void membersOfKeys(get(networkNodes), req.from, get(networkView)?.validators ?? []).then((m) => {
            if (asked === req) names = m;
        });
        let at: number | null = null;
        let each: NodeHead[] = [];
        void confirmedRead<string>(
            get(networkNodes),
            '/head',
            req.from,
            headFigures,
            (a, b) => a === b,
            () => null,
            (why) => console.info(`[recovery] the head is not confirmed: ${why}`),
            (h) => (at = h),
            (reads) =>
                (each = reads.map((r) => ({
                    url: r.url,
                    head: headOf(r.value),
                    at: r.vouch?.height ?? null,
                    inSet: r.inSet,
                }))),
        )
            .catch(() => null)
            .then((v) => {
                if (asked !== req) return;
                head = headOf(v);
                reference = at;
                nodes = each;
                reading = false;
            });
    }

    let reauth: ReauthDialog;

    async function sign() {
        if (reading || me === null || !signable(verdict)) return;
        // The chain the signature binds to is the declared one, and the node
        // must agree, as for every signature this device makes.
        const chain = chainIdOrReport();
        if (chain === null || chain !== request.from) return;
        if (!custodyOrReport()) return;
        const member = me;
        if (!(await reauth.ask('recovery'))) return;
        // The card may have moved on while the dialog was up.
        if (asked !== request || me !== member || !signable(verdict)) return;
        const secret = heldSecret(member);
        if (!secret) {
            errorStore.pushError($_('recovery.noKey', { default: 'This device does not hold this identity’s key, so it cannot sign.' }));
            return;
        }
        try {
            assent = signRecoveryAssent(request, member, secret);
        } finally {
            zero(secret);
        }
    }

    async function copy() {
        if (assent !== null && (await copyText(assent))) {
            errorStore.pushError($_('common.copied', { default: 'Copied to clipboard' }), 'warning');
        }
    }

    function close() {
        recoveryRequest.set(null);
    }
</script>

<div class="recovery-card">
    <span class="summary">
        {$_('recovery.what', {
            values: { from, height, date, to, fingerprint },
            default: `A request to re-found the ledger ${from} from block ${height}, as it stood on ${date}, as the ledger ${to} under a new validator set (${fingerprint}).`,
        })}
    </span>

    <div class="set">
        <span class="status">{$_('recovery.setTitle', { default: 'Who the new set gives the power to:' })}</span>
        <ul>
            {#each named as v (v.key)}
                {@const share = formatPercentage(v.share * 100)}
                <li>
                    {#if v.member !== null}
                        {@const name = $memberName(v.member)}
                        {$_('recovery.setMember', {
                            values: { name, power: v.power, share },
                            default: `${name}: power ${v.power}, ${share} of the power`,
                        })}
                    {:else}
                        {@const key = `${v.key.slice(0, 12)}…`}
                        {$_('recovery.setKey', {
                            values: { key, power: v.power, share },
                            default: `Key ${key}: power ${v.power}, ${share} of the power; no member's account this device could confirm names it`,
                        })}
                    {/if}
                </li>
            {/each}
        </ul>
        <span class="status">
            {$_('recovery.setCheck', {
                default:
                    'Compare this with the set whoever runs the recovery agreed with the operators, every validator and its power, before you sign: your signature accepts this set and no other.',
            })}
        </span>
    </div>

    {#if assent === null}
        {#if verdict === 'another-ledger'}
            <p class="invalid" role="alert">
                {$_('recovery.anotherLedger', {
                    values: { from },
                    default: `This request is for the ledger ${from}, which is not the one your wallet reads, so it cannot be signed here.`,
                })}
            </p>
        {:else}
            {#if verdict === 'moved-on'}
                <p class="invalid" role="alert">
                    {$_('recovery.movedOn', {
                        values: { height, seen: lastSeen },
                        default: `This device last saw the validators confirm block ${lastSeen} on this ledger, past block ${height}, the one this request names, so the ledger had moved on from it and the request cannot be signed.`,
                    })}
                </p>
            {:else if reading}
                <p class="status">
                    {$_('recovery.reading', { default: 'Asking the validators’ nodes which block the ledger last committed…' })}
                </p>
            {:else if shown === 'confirmed'}
                <p class="status confirmed">
                    {$_('recovery.confirmed', {
                        default: 'The validators confirm it: their nodes still serve this block as the last one committed.',
                    })}
                </p>
            {:else if shown === 'contradicted'}
                <p class="invalid" role="alert">
                    {$_('recovery.contradicted', {
                        values: { height: served },
                        default: `The validators contradict it: their nodes serve block ${served} as the last, not the state this request names, so it cannot be signed. The ledger may still be running, or the request is for another state.`,
                    })}
                </p>
                <p class="status">
                    {$_('recovery.contradictedNodes', {
                        values: { height },
                        default: `If whoever runs the recovery tells you the ledger stopped at block ${height}, the nodes marked below as contradicting this request say otherwise: remove their addresses in Settings, then scan or paste the request again.`,
                    })}
                </p>
            {:else}
                <p class="status warning" role="alert">
                    {$_('recovery.unconfirmed', {
                        default: 'Nothing confirms it yet: too few of the validators’ nodes answered for this device to know where the ledger stopped. Sign only if you know from whoever runs the recovery that it stopped there.',
                    })}
                </p>
            {/if}
            {#if !reading && nodes.length > 0}
                <div class="answers">
                    <span class="status">{$_('recovery.answers', { default: 'What each node answered:' })}</span>
                    <ul>
                        {#each nodes as n (n.url)}
                            {@const said = nodeHeadClass(request, n)}
                            {#if said === 'agrees' && n.head}
                                <li class="agrees">
                                    {$_('recovery.answerAgrees', {
                                        values: { url: n.url, height: n.head.height },
                                        default: `${n.url}: block ${n.head.height}, the one this request names`,
                                    })}
                                </li>
                            {:else if said === 'contradicts' && n.head}
                                {@const hash = `${n.head.appHash.slice(0, 12)}…`}
                                <li class="contradicts">
                                    {$_('recovery.answerContradicts', {
                                        values: { url: n.url, height: n.head.height, hash },
                                        default: `${n.url}: block ${n.head.height} (${hash}), which contradicts this request`,
                                    })}
                                </li>
                            {:else}
                                <li>
                                    {$_('recovery.answerUncounted', {
                                        values: { url: n.url },
                                        default: `${n.url}: no answer signed by a validator this device knows`,
                                    })}
                                </li>
                            {/if}
                        {/each}
                    </ul>
                </div>
            {/if}
            {#if verdict === 'future'}
                <p class="invalid" role="alert">
                    {$_('recovery.future', {
                        default: 'It is dated a day that has not come yet on this device’s clock, so it cannot be signed.',
                    })}
                </p>
            {:else if verdict === 'not-seed'}
                <p class="invalid" role="alert">
                    {$_('recovery.notSeed', {
                        default: 'Only a seed member’s signature counts toward a recovery, and this identity holds no seed.',
                    })}
                </p>
            {/if}
            {#if earlier !== null && (reading || signable(verdict))}
                {@const assented = earlier.to}
                {@const assentedFingerprint = `${earlier.fingerprint.slice(0, 16)}…`}
                <p class="status warning" role="alert">
                    {#if earlier.to !== request.to}
                        {$_('recovery.assentedElsewhere', {
                            values: { height, from, assented },
                            default: `You already signed a request to re-found block ${height} of the ledger ${from} as the ledger ${assented}.`,
                        })}
                    {:else}
                        {$_('recovery.assentedOtherSet', {
                            values: { height, from, to, assentedFingerprint },
                            default: `You already signed a request to re-found block ${height} of the ledger ${from} as the ledger ${to}, under another validator set (${assentedFingerprint}).`,
                        })}
                    {/if}
                    {$_('recovery.assentedWhy', {
                        default: 'Two re-foundings of one state split the community: each takes the seed members who signed it. Sign this one too only if the first never started.',
                    })}
                </p>
            {/if}
            <!-- What signing means, to whoever could sign: an identity with no
                 seed has nothing to put behind it, whichever check refuses
                 it first (a request dated tomorrow reads `future`). -->
            {#if mySeed !== null && mySeed > 0}
                <Explain
                    summary={$_('recovery.meaning', {
                        default: 'Signing puts your seed behind this recovery. It goes ahead once seed members holding more than two thirds of the seed’s vote have signed, or more than half once the ledger has stood still for three terms.',
                    })}
                >
                    {$_('recovery.more', {
                        default:
                            'A ledger whose validators lost a third of their voting power for good commits nothing more, so no vote on it can admit new ones. A recovery founds a new ledger from the last block they certified: the ledger is copied as it stood and nothing in it changes, so your identity and everything on your account carry over. Your signature also accepts the new validator set, so sign only a request you know comes from whoever runs the recovery. Once it is done, they publish a network code for the new ledger, which you scan in Settings.',
                    })}
                </Explain>
            {/if}
        {/if}
        <div class="button-stack">
            <Button variant="raised" disabled={reading || !signable(verdict)} onclick={sign}>
                <Label>{$_('recovery.sign', { default: 'Sign' })}</Label>
            </Button>
            <Button variant="outlined" onclick={close}>
                <Label>{$_('recovery.dismiss', { default: 'Dismiss' })}</Label>
            </Button>
        </div>
    {:else}
        <p class="status">
            {$_('recovery.signed', {
                default: 'Signed. Send this code to whoever runs the recovery: let them scan it, or copy it into a message.',
            })}
        </p>
        <div class="code">
            <QrCodeDisplay value={assent} size={240} level="L" />
        </div>
        <code class="assent">{assent}</code>
        <div class="button-stack">
            <Button variant="outlined" onclick={copy}>
                <Label>{$_('recovery.copy', { default: 'Copy as text' })}</Label>
            </Button>
            <Button variant="raised" onclick={close}>
                <Label>{$_('recovery.done', { default: 'Done' })}</Label>
            </Button>
        </div>
    {/if}
</div>

<ReauthDialog bind:this={reauth} />

<style>
    .recovery-card {
        border: 1px solid var(--mdc-theme-text-hint-on-background, rgba(0, 0, 0, 0.12));
        border-left: 4px solid #1565c0;
        border-radius: 8px;
        padding: 12px 16px;
        background: var(--mdc-theme-surface, #fff);
        display: flex;
        flex-direction: column;
        gap: 8px;
        min-width: 0;
    }
    :global(.dark-theme) .recovery-card {
        background: #1e1e1e;
        border-top-color: rgba(255, 255, 255, 0.1);
        border-right-color: rgba(255, 255, 255, 0.1);
        border-bottom-color: rgba(255, 255, 255, 0.1);
        border-left-color: #64b5f6;
    }
    .summary {
        font-weight: 600;
        overflow-wrap: anywhere;
    }
    .status,
    .invalid {
        margin: 0;
        font-size: 0.85rem;
        line-height: 1.45;
    }
    .status {
        color: var(--mdc-theme-text-secondary-on-surface, #666);
    }
    .confirmed {
        color: #2e7d32;
    }
    .warning {
        color: #e65100;
    }
    :global(.dark-theme) .warning {
        color: #ffb74d;
    }
    .invalid {
        color: var(--mdc-theme-error, #d32f2f);
    }
    .set ul {
        margin: 4px 0;
        padding-left: 18px;
        font-size: 0.85rem;
        overflow-wrap: anywhere;
    }
    .answers ul {
        margin: 4px 0 0;
        padding-left: 18px;
        font-size: 0.8rem;
        overflow-wrap: anywhere;
    }
    .answers .contradicts {
        color: var(--mdc-theme-error, #d32f2f);
    }
    .answers .agrees {
        color: #2e7d32;
    }
    .code {
        display: flex;
        justify-content: center;
        padding: 8px 0;
    }
    .assent {
        font-size: 0.8rem;
        word-break: break-all;
    }
</style>
