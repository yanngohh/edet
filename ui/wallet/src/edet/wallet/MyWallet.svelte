<script lang="ts">
    import { _ } from 'svelte-i18n';
    import { onDestroy, onMount } from 'svelte';
    import Button, { Label } from '@smui/button';
    import CircularProgress from '@smui/circular-progress';
    import Fab from '@smui/fab';
    import { Icon } from '@smui/common';

    import AgentAvatar from '../../components/AgentAvatar.svelte';
    import QrCodeDisplay from '../../components/QrCodeDisplay.svelte';
    import StatCard from '../../components/StatCard.svelte';
    import StandingLine from '../../components/StandingLine.svelte';
    import Explain from '../../components/Explain.svelte';
    import ConfirmMark from '../../components/ConfirmMark.svelte';
    import { confirmMember, weakest, type Confirmation } from '../../lib/confirm';
    import EditWallet from './EditWallet.svelte';
    import PendingKeyWallet from './PendingKeyWallet.svelte';
    import SeedMemberCard from './SeedMemberCard.svelte';
    import ValidatorKeyCard from './ValidatorKeyCard.svelte';
    import { corridorsList, memberMissing, myMember, networkView, paramsView, proposalsView, firstLoadDone } from '../../lib/node';
    import { allowanceState, hasNoStanding } from '../../lib/allowance';
    import { homeCards, isSeedMember as seedMemberOf, proposedAsValidator, validatorKeyPlace } from '../../lib/home';
    import { currentActorId, heldSecret, keyring, pendingIdentity } from '../../lib/actors';
    import { buildPayQrPayload, mintInvite, payHubs, payOrigin, type Invite } from '../../lib/invite';
    import { knownSet } from '../../lib/vouch';
    import { canSeat, seatBlocker, seatsNow, seatsWaiting } from '../../lib/seats';
    import { chainIdIfDeclared } from '../../lib/submit';
    import { nowUnixSecs } from '../../lib/viewer';
    import { resumeActorChoice } from '../../common/onboardingStore';
    import { acceptancePolicy, ruleLine } from '../../lib/policy';
    import { copyText, debtFigure, formatDebt, memberName } from '../../lib/display';
    import { nextDue } from '../../lib/due';
    import { epochDate, epochsAsDays, joinedAtGenesis } from '../../lib/epoch';
    import { fadeDays, hasPartPastStamp, listsBeneficiaries, owedBack, partRows } from '../../lib/lapse';
    import { sectionRequest, SECTION } from '../../lib/nav';
    import { offline } from '../../lib/offline';
    import { formatNumber } from '../../common/functions';
    import { errorStore } from '../../common/errorStore';

    let editing = false;

    /**
     * The "pay me" QR carries a standing invitation to be bought from, so a
     * buyer with no account yet can park their purchase in the pool charged
     * to this member (`lib/invite.ts`). Minted once the secret and the chain
     * are both known — this screen mounts under the first-run wizard, before
     * either is — and again on a timer: it expires in a day and binds this
     * device's signature, so a fresh nonce keeps a captured one short-lived.
     * Without a secret or a declared chain the QR is the bare address, which
     * every buyer with an account reads as before.
     */
    const INVITE_TTL_SECS = 86_400;
    const INVITE_REMINT_MS = 10 * 60 * 1000;
    let invite: Invite | null = null;
    let inviteTimer: ReturnType<typeof setInterval> | null = null;

    function remintInvite() {
        const id = $currentActorId;
        const secret = id === null ? null : heldSecret(id);
        const chain = chainIdIfDeclared();
        // **The code carries this member's key whenever the device holds it.**
        // It used to be withheld while the standing carried no seat, so that a
        // buyer with no account would not open a purchase refused at this
        // member's signature; but the same key is what a payer on ANOTHER
        // ledger names to pay this member through a corridor, and a member
        // paid by nobody never comes to carry a seat (walked 2026-10-11: a
        // newcomer on a young ledger could not be paid across at all). The
        // seat is judged where it is spent: the scanned-offer card tells a
        // buyer with no account when the standing carries none, and the
        // ledger has the last word either way.
        invite = secret && chain ? mintInvite(secret, chain, nowUnixSecs() + INVITE_TTL_SECS) : null;
    }

    // Booleans and a string, so the statement re-runs when something it
    // reads actually flips, never on every poll of the network view.
    $: chainKnown = $networkView?.chain_id ?? '';
    $: secretKnown = $keyring !== undefined && $currentActorId !== null && heldSecret($currentActorId) !== null;
    // Named so the statement below re-runs when the seat flips, not on every
    // poll: the count beside the QR follows it.
    $: seatKnown = canSeat($myMember?.operation_bond);
    // Which budget blocks, where one does: the note under the QR and the
    // count beside it then read the same position, not two.
    $: seatBlock = seatBlocker($myMember?.operation_bond);
    $: if (secretKnown && chainKnown && typeof seatKnown === 'boolean') remintInvite();

    onMount(() => {
        inviteTimer = setInterval(remintInvite, INVITE_REMINT_MS);
    });
    onDestroy(() => {
        if (inviteTimer !== null) clearInterval(inviteTimer);
    });

    $: me = $myMember;
    // The validator set this wallet has CONFIRMED rides beside the chain id, so
    // a newcomer who scans it anchors on the seller they are buying from; and
    // the communities that forward to this one (`payHubs`), so a payer whose
    // ledger has no corridor here finds a way through one of them; and, after
    // a rotation, the key the account was seated with (`payOrigin`), which its
    // address derives from and a payer names it by.
    $: qrValue = me
        ? buildPayQrPayload(
              $networkView?.chain_id ?? '',
              me.address ?? '',
              invite,
              $knownSet && $knownSet.chain === ($networkView?.chain_id ?? '') ? $knownSet.fingerprint : null,
              payHubs($corridorsList),
              invite ? payOrigin($networkView?.chain_id ?? '', me.address, invite.keyHex, me) : null,
          )
        : '';
    $: net = $networkView;
    // The rule page's own name for the cap, quoted by the rule line below.
    $: capLabel = $_('acceptance.maxAmount', { default: 'Never sign more than' });
    $: loaded = !!me;
    $: dust = net?.dust ?? 0.01;
    // Operation bonds. Absent for a read without full access — treated as
    // unknown throughout (the newcomers card and both notes simply do not
    // render) rather than displayed as zero, which would read as "no
    // allowance left" and warn about a state the member is not in.
    $: bondPos = me?.operation_bond;
    // Which figures the home shows (`lib/home.ts`): the debt — one signed
    // figure, below zero a negative debt the community owes — capacity, the
    // newcomers the standing carries. The allowance and an open default are
    // alerts on the page, shown only when they block.
    $: cards = homeCards(me);
    // Standing and the write allowance, decided in `lib/allowance.ts` and
    // tested there, because both readings on this page were wrong and neither
    // could be tested here. `conferrable` is the quantity the bond gate reads;
    // this page asked `capacity`, which is a different question and answers
    // ZERO for a founding seed member.
    $: writeState = allowanceState(me ?? null, dust);
    // Sustained saturation is the precondition for forfeiture: past
    // `bond_forfeit_epochs` consecutive saturated epochs, anyone may crank
    // `ForfeitBonds` and the held reservations stop coming back. This is the
    // one bond state with a permanent consequence, so it gets an alert.
    $: forfeitAfter = $paramsView?.bond_forfeit_epochs;
    $: bondAtRisk = !!bondPos && forfeitAfter !== undefined && bondPos.saturated_epochs >= forfeitAfter;
    /**
     * **"suspended" opens its word's meaning**, as a contract's pills open
     * theirs (`ContractCard`): the pill is a button, its sentence a `title` a
     * pointer hovers and a line of the header a tap shows and hides. The
     * sentence is the glossary's definition, so the word is explained once.
     * The other statuses' pills stay labels.
     */
    let statusNote = false;
    $: suspendedNote = $_('glossary.suspended.definition', {
        default: "Barred from buying by the seed members' vote until unsuspended. Sales pay down their debts; leaving gives the reserve their negative debt.",
    });
    // Nobody is backing this account. It is NOT a rejection and must never read
    // as one — an account starts at zero by arithmetic rather than by rule, and
    // the way out is the uncovered tier: somebody takes a first risk, it is
    // repaid, and the repayment is what confers standing. The same state, and
    // the same advice, for a member whose backing has since lapsed.
    $: bootstrap = hasNoStanding(me ?? null, dust);
    // **Backed, but below the establishment floor.** `hasNoStanding` asks the
    // ledger's `established`, which needs the reach (or negative debt held)
    // at a twentieth of the reference unit; a member backed by less is not
    // established and is NOT unbacked: "Nobody is backing you" beside a
    // capacity of 19.96 was false (walk 3 on the handset, 2026-10-07).
    $: backedBy = (me?.backers ?? []).reduce((sum, b) => sum + (b.amount > 0 ? b.amount : 0), 0);
    // How many rows this member can bring in now, and its buyers' reach
    // carries for it (`seatsNow`): the ledger's own arithmetic rather than a
    // second rule beside it. The seats of its own its headroom cannot take
    // today wait, said once in the help (`seatsWaiting`).
    $: newcomersLeft = seatsNow(bondPos) ?? 0;
    $: newcomersWaiting = seatsWaiting(bondPos);
    // The node computes a cut only for a reader it has authenticated, and
    // omits capacity, backing and conferrable for anybody else — this wallet
    // included, until it can sign its reads. Absent is "not known yet",
    // never a zero: a zero says nobody backs you.
    $: unknownFigure = $_('community.capacityUnknown', { default: 'not yet known' });
    // The two roles a member may hold beyond trading: a seed member may
    // lower or withdraw a seed here, and a validator registers, rotates and
    // retires its consensus key (`ValidatorKeyCard`). Any other member whose
    // standing can pay for the write registers a key under Settings, since
    // the key comes before any proposal can name them (`lib/home.ts`).
    $: isSeedMember = seedMemberOf(me, dust);
    /**
     * **Standing fades unless trade renews it**, at the governed decay, and a
     * member who reads a capacity has to know that it is not a balance that
     * waits for them. Stated in days off the served half-life and the served
     * epoch length; said nothing where the node does not serve it.
     */
    $: halfLifeDays = epochsAsDays($paramsView?.stake_half_life_epochs, $paramsView ?? $networkView);
    /** How many members have put standing behind this one. */
    $: backerCount = (me?.backers ?? []).length;
    /**
     * The capacity card's help: what capacity is, who stands behind it — a
     * count, since each backer is a member who carried a debt of this one's
     * and was repaid — why a seed member's own seed is not in it — the cut
     * into a seed member draws only on the OTHER seed members, so a founder
     * reads zero while their seed backs everybody else — and how fast it goes
     * if nothing renews it.
     */
    $: capacityHelp = [
        $_('myWallet.capacityHelp', {
            default: 'How much more of a purchase the community will cover for you: what your negative debt does not pay, it pays the seller for you, and you owe it to the community. What you already owe it is taken off, so this is the ceiling on your next covered purchase. You may still buy beyond it — that part is an IOU the seller holds on you.',
        }),
        $_('myWallet.capacityHelpBackers', {
            values: { count: backerCount },
            default: `Members whose payments staked you: ${backerCount}. Each paid down a debt of yours with a payment of their own; standing cannot be bought, and selling earns none of it.`,
        }),
        isSeedMember
            ? $_('myWallet.capacityHelpSeed', {
                  default: 'Your own seed never covers your own debts: your capacity is only what reaches you from the other seed members, which is why it can read zero while your seed covers everybody else.',
              })
            : '',
        halfLifeDays !== null && halfLifeDays > 0
            ? $_('myWallet.capacityHelpDecay', {
                  values: { days: halfLifeDays },
                  default: `Standing fades unless trade renews it: a stake nobody renews halves in about ${halfLifeDays} days.`,
              })
            : '',
    ]
        .filter(Boolean)
        .join(' ');
    /**
     * **The debt: where this member stands, as one signed figure**
     * (`display.ts::debtFigure`) — above zero what they owe, below zero a
     * negative debt: what the community owes them, their balance. Never
     * both: a receipt pays down what is owed before anything is held.
     *
     * Above zero, the card names the debt that falls due first
     * (`due.ts::nextDue`), off the same record My contracts lists: every row
     * falling due on that date, said with the date. Below
     * zero, it says what a negative debt does and what the levy lends of it,
     * and the list below it what each part holds, earliest stamp first
     * (`lib/lapse.ts`): a seed member's leg left unpaid past its date is lent
     * a slice each day over the term after it, by the reserve, then by
     * seed members' balances, then by the parts of every balance past their
     * stamp, then by every balance in proportion to what it holds that day,
     * and paid back as the seed member sells; beyond
     * that nothing is taken from a part day by day, except that a listing
     * runs its holder's parts down into the beneficiaries' debts by each
     * part's stamp, the order the list keeps. What the levy took and has not
     * yet given back is shown beside the card while it is above zero,
     * whatever the debt.
     * So a part carries a date only for a member who lists beneficiaries,
     * the card says which of the two holds only where the listing is served,
     * and the window a listing takes is said in days off the served window
     * and epoch length.
     */
    $: debtNow = me ? debtFigure(me.debt, me.balance) : 0;
    /** What the levy took from this member's negative debt and has not yet
     *  given back (`lib/lapse.ts::owedBack`): shown only above zero. */
    $: levied = owedBack(me);
    $: lists = listsBeneficiaries(me);
    $: parts = partRows(me?.balance_parts, lists, $networkView?.epoch);
    /** A balance that has stood its window (a part at or past its stamp) and
     *  is not listed: said once, with the way to the listing. */
    $: parked = debtNow < 0 && lists !== true && hasPartPastStamp(me?.balance_parts, $networkView?.epoch);
    $: owedFirst = debtNow > 0 ? nextDue(me?.owes, $networkView?.epoch) : null;
    $: listingDays = fadeDays($networkView?.fade_epochs, $networkView);
    $: debtDetail =
        debtNow < 0
            ? lists === false
                ? $_('myWallet.keepsLine', {
                      default: 'Negative debt bears, in proportion and for as long as it is held, the losses those who stood behind the defaults have not yet made good, and is given back as they sell',
                  })
                : lists && listingDays !== null
                  ? $_('myWallet.fadeLine', {
                        values: { days: listingDays },
                        default: `While you list beneficiaries, a part created today runs down into their debts over ${listingDays} days`,
                    })
                  : ''
            : owedFirst?.past
              ? $_('myWallet.owedPast', {
                    values: { amount: formatNumber(owedFirst.dueTotal), date: $epochDate(owedFirst.contract.maturity_epoch) },
                    default: `${formatNumber(owedFirst.dueTotal)} of it fell due on ${$epochDate(owedFirst.contract.maturity_epoch)}`,
                })
              : owedFirst
                ? $_('myWallet.owedNext', {
                      values: { amount: formatNumber(owedFirst.dueTotal), date: $epochDate(owedFirst.contract.maturity_epoch) },
                      default: `${formatNumber(owedFirst.dueTotal)} of it falls due on ${$epochDate(owedFirst.contract.maturity_epoch)}`,
                  })
                : '';
    $: debtHelp = [
        $_('myWallet.debtHelp', {
            default: 'Where you stand, as one figure. Above zero it is what you owe — to the community, or to a seller who holds an IOU on you. Below zero it is a negative debt: the community owes you, and you spend it with any member, its newest part first. Never both at once: whatever you are paid pays what you owe first.',
        }),
        debtNow > 0
            ? $_('myWallet.debtHelpOwed', {
                  default: "Whatever you are paid for a sale, to anybody, pays what you owe down first — earliest due first, the part owed to the community before an IOU — and so does a supporter's share of their sales.",
              })
            : $_('myWallet.debtHelpKeeps', {
                  default: "Negative debt you hold pays any member and keeps its value, at the community's risk: nobody issues or redeems it, and it earns nothing. Each part has a date set when it was created, and keeps it when it changes hands. If the member that stood behind a covered default leaves its share unpaid past its date, the share is lent a slice each day over the term that follows: by the community's reserve first, then by seed members' negative debt, then by the parts of anyone's negative debt past their date, then by everyone's negative debt in proportion to what each holds that day. Negative debt bears, in proportion and for as long as it is held, the losses those who stood behind the defaults have not yet made good, and is given back as they sell. Otherwise, unless you list beneficiaries, nothing is taken from it day by day, however long you hold it.",
              }),
        debtNow <= 0 && listingDays !== null
            ? $_('myWallet.debtHelpLapse', {
                  values: { days: listingDays },
                  default: `If you list beneficiaries, each part runs down in a straight line to nothing by a day set when it was created, ${listingDays} days on for a part created today, and what it loses pays their debts to the community; what they do not owe stays with you.`,
              })
            : '',
    ]
        .filter(Boolean)
        .join(' ');

    /** Rows sellers this member owes have seated on its reach: each one is a
     *  newcomer it can no longer bring in itself, for as long as it stands. */
    $: drawnOnMe = bondPos?.seats_drawn_on_you ?? 0;
    $: newcomersHelp = [
        $_('myWallet.newcomersHelp', {
            default: "How many more people your standing can bring into the ledger — plus, once your own standing carries no more, the ones the members who owe you carry for you, at most one each. Bringing somebody in sets a small part of your standing, or of that member's, aside for as long as their account exists — it is not a fee, nobody receives it, and unlike a bond it does not come back the next day. More standing opens more; negative debt you hold brings nobody in.",
        }),
        drawnOnMe > 0
            ? $_('myWallet.newcomersDrawn', {
                  values: { count: drawnOnMe },
                  default: `Sellers you owe have brought ${drawnOnMe} in on your standing.`,
              })
            : '',
        newcomersWaiting > 0
            ? $_('myWallet.newcomersWaiting', {
                  values: { count: newcomersWaiting },
                  default: `Your standing carries ${newcomersWaiting} more that cannot be brought in today: a trade that opens an account also sets a small part of your standing aside, and none of it is free for that yet.`,
              })
            : '',
    ]
        .filter(Boolean)
        .join(' ');
    $: proposedValidator = proposedAsValidator($proposalsView?.proposals, me?.id);
    $: keyCardHere =
        !!me &&
        validatorKeyPlace({
            isValidator: me.is_validator,
            proposed: proposedValidator,
            registeredKey: me.consensus_key,
            hasStanding: !bootstrap,
        }) === 'wallet';

    async function copyAddress() {
        if (!me) return;
        if (await copyText(me.address ?? '')) {
            errorStore.pushError($_('common.copied', { default: 'Copied to clipboard' }), 'warning');
        }
    }

    // **Whether the validators signed the standing this page shows**
    // (`lib/confirm.ts`): capacity, backing, what may be conferred, the debt
    // and the balance its one figure is signed from, and the write allowance
    // — the reading node's word unless more than a third of the voting power
    // vouched for the same. A debt above zero names the debt due first, which
    // is the record's figure, so the mark then answers for both.
    let standing: Confirmation | null = null;
    let record: Confirmation | null = null;
    $: if (me) void confirmMember('standing', me.id, me).then((c) => (standing = c));
    $: if (me && owedFirst) void confirmMember('record', me.id, me).then((c) => (record = c));
    $: pageMark = owedFirst ? weakest(standing, record) : standing;
</script>

{#if editing}
    <EditWallet on:close={() => (editing = false)} />
{:else if $currentActorId === null && $pendingIdentity}
    <!--
        A key exists and the ledger has no row for it yet. That is a wallet
        with real contents — the key, the QR that gets it traded with, and
        the zeroes that are genuinely true of it — not an empty state.
    -->
    <PendingKeyWallet />
{:else if $currentActorId === null}
    <!--
        No key at all: somebody who skipped identity setup. The landing view
        is the first thing they read, so the way out belongs in the page and
        not behind Settings → Identity.
    -->
    <div class="center-container flex-column" style="gap: 12px;">
        <p>{$_('myWallet.noActor', { default: 'A wallet needs a key. This device holds none yet — look around, and set one up when you want to trade.' })}</p>
        <div class="button-stack">
        <Button variant="raised" onclick={() => resumeActorChoice()}>
              <Label>{$_('app.browsing.cta', { default: 'Set one up' })}</Label>
          </Button>
        </div>
    </div>
{:else if !loaded && !$firstLoadDone && !$offline}
    <div class="center-container">
        <CircularProgress class="circular-progress" indeterminate/>
    </div>
{:else if !me && $offline}
    <!-- No node is answering and nothing was kept of this account on the
         device (`lib/kept.ts`): not read, which is not empty. A spinner here
         waited for an answer nobody was going to give. -->
    <div class="center-container">
        <p>{$_('myWallet.notReadOffline', { default: 'Your account has not been read on this device yet. It is read as soon as a node answers.' })}</p>
    </div>
{:else if !me && $memberMissing}
    <div class="center-container">
        <p>{$_('myWallet.unknownMember', { default: 'This member does not exist on the ledger (anymore).' })}</p>
    </div>
{:else if !me}
    <!-- The node has not answered for this member yet (a read it refused or
         that met its budget): said as that, never as a member that is gone. -->
    <div class="center-container">
        <p>{$_('myWallet.unreadMember', { default: 'Your account could not be read from this node just now; it is read again at the next poll.' })}</p>
    </div>
{:else}
    <div class="flex-column main-container">
        <ConfirmMark status={pageMark} />
        <!-- **Where the member stands, said first**: the Debt card's figure
             and first date as one sentence (`StandingLine`); the card below
             keeps the figure, its detail and its help. -->
        <StandingLine member={me} />
        <div class="wallet-header" data-tour="wallet-header">
            <AgentAvatar memberId={me.id} size={64} />
            <div class="wallet-id flex-column">
                <span class="wallet-name">{$memberName(me.id)}</span>
                <span class="wallet-sub">
                    {#if joinedAtGenesis(me.joined_epoch)}
                        {$_('myWallet.memberFounding', { default: 'a founding member' })}
                    {:else}
                        {$_('myWallet.memberSince', {
                            values: { date: $epochDate(me.joined_epoch) },
                            default: `member since ${$epochDate(me.joined_epoch)}`,
                        })}
                    {/if}
                </span>
                <span class="badges">
                    {#if me.status === 'suspended'}
                        <button type="button" class="pill status-suspended" title={suspendedNote} aria-expanded={statusNote} on:click={() => (statusNote = !statusNote)}>
                            {$_('members.status.suspended', { default: 'suspended' })}
                        </button>
                    {:else}
                        <span class="pill status-{me.status}">{$_('members.status.' + me.status, { default: me.status })}</span>
                    {/if}
                    {#if me.is_validator}
                        <span class="pill validator">{$_('myWallet.validator', { default: 'validator' })}</span>
                    {/if}
                </span>
            </div>
            {#if me.status === 'suspended' && statusNote}
                <p class="pill-note status-note">{suspendedNote}</p>
            {/if}
            <!--
                **A row of its own, and not a line in the column beside the
                avatar.** The address is 42 monospace characters; that column
                is the viewport less about 172 px of avatar, padding and copy
                button, so holding all 42 there needs a 7.5 px font on a 360 dp
                handset. On its own row it has the whole card, and the size
                below fits it at every width a phone has.
            -->
            <span class="wallet-address">
                <code>{me.address}</code>
                <button
                    type="button"
                    class="copy-btn"
                    aria-label={$_('common.copy', { default: 'Copy' })}
                    title={$_('common.copy', { default: 'Copy' })}
                    on:click={copyAddress}
                >
                    <i class="material-icons" aria-hidden="true">content_copy</i>
                </button>
            </span>
            <div class="wallet-qr" data-tour="wallet-qr">
                <QrCodeDisplay value={qrValue} size={invite ? 200 : 160} level={invite ? 'L' : 'M'} />
                <span class="qr-hint">
                    {$_('myWallet.qrHint', { default: 'Selling? Have the buyer scan your address.' })}
                </span>
            </div>
            <!-- Below the QR, on a row of its own as the address has. Said
                 only while the standing carries no seat at all, where the
                 count below reads zero; a standing with seats and no headroom
                 for the work bond says nothing here (the count's help does),
                 since a sentence about seats under a count of ten read as
                 displaced once a first purchase had earned them. Only what
                 the QR cannot do: why is the count's help, and how standing
                 grows is the banner's, which shows beside it on every new
                 account. -->
            {#if secretKnown && chainKnown && seatBlock === 'reach'}
                <p class="qr-no-seat">
                    {$_('myWallet.qrNoSeat', {
                        default: 'A buyer with no account cannot use this yet. Buyers with an account can use it now.',
                    })}
                </p>
            {/if}
        </div>

        <!--
            The single most important sentence in the product.

            A newcomer's capacity is zero, and nothing they can do ALONE will
            change it: it is what the community has put behind them, and the
            community has not met them yet. Presented as a number that says
            "0", that reads as a rejection — and it is not one. It is the
            starting value of a quantity that is earned, and the way it is
            earned is that somebody takes a first, uncovered risk, the debt is
            repaid, and the repayment confers standing.

            So the banner says what to DO, not what is missing. Never "you have
            no credit".
        -->
        {#if bootstrap}
            <div class="bootstrap-banner flex-row">
                <Icon class="material-icons bootstrap-banner-icon">stars</Icon>
                <div class="bootstrap-banner-text">
                    <Explain
                        term="standing"
                        tone="plain"
                        summary={backedBy > dust
                            ? $_('myWallet.bootstrapBackedSummary', {
                                  values: { amount: formatNumber(backedBy, 2) },
                                  default: `Your standing is ${formatNumber(backedBy, 2)} so far — not yet as much as the community counts as established. Trade on: every payment that pays down what you owe adds to it.`,
                              })
                            : $_('myWallet.bootstrapSummary', {
                                  default: "You have no standing right now — every account starts there. Trade anyway: when somebody's payment pays down what you owe, that payment is what builds your standing.",
                              })}
                    >
                        {#if backedBy > dust}
                        {$_('myWallet.bootstrapBackedBody', {
                            default:
                                'Your capacity covers purchases as far as it reaches. Until your standing, or the negative debt you hold, reaches what the community counts as established, your free actions come with the counterparty: somebody with standing or negative debt has to be on the trade. The one exception is the action your first trade paid for: you can nominate guardians once on your own.',
                        })}
                        {:else}
                        {$_('myWallet.bootstrapBody', {
                            default:
                                'It is not a refusal, and it is also where standing goes if trade does not renew it. Until you have standing, what your negative debt does not pay is an IOU the seller holds on you; and until you have standing or negative debt of your own — what your sales were paid — your free actions come with the counterparty, so somebody with standing or negative debt has to be on the trade. The one exception is the action your first trade paid for: you can nominate guardians once on your own.',
                        })}
                        {/if}
                    </Explain>
                </div>
            </div>
        {/if}


        {#if (me.open_default ?? 0) > dust}
            <div class="default-note" role="alert">
                <!-- `plain` so the alert keeps its own red and its own size:
                     a tone that repaints would erase the thing that makes
                     this an alert. -->
                <Explain
                    term="default"
                    tone="plain"
                    summary={$_('myWallet.openDefaultSummary', {
                        values: { amount: formatNumber(me.open_default ?? 0) },
                        default: `You have an open default of ${formatNumber(me.open_default ?? 0)}.`,
                    })}
                >
                    {$_('myWallet.openDefaultNote', {
                        default:
                            'The standing it drew stays used up until you cure it, and you have no free actions until then. What you are paid pays it down; paid in full, it is cured.',
                    })}
                </Explain>
            </div>
        {/if}

        {#if bondAtRisk}
            <div class="default-note" role="alert">
                <Explain
                    term="bond"
                    tone="plain"
                    summary={$_('myWallet.bondForfeitSummary', {
                        values: { epochs: bondPos?.saturated_epochs ?? 0 },
                        default: `You have used up your free actions for ${bondPos?.saturated_epochs ?? 0} days running.`,
                    })}
                >
                    {$_('myWallet.bondForfeitNote', {
                        default:
                            'Sell to pay down what you owe, or slow down: bonds set aside this long can be forfeited by anyone, and then they stop coming back to you.',
                    })}
                </Explain>
            </div>
        {:else if writeState === 'spent'}
            <div class="probation-note" role="note">
                <Explain
                    term="freeActions"
                    tone="plain"
                    summary={$_('myWallet.bondSpentSummary', { default: 'You have used every free action for today.' })}
                >
                    {$_('myWallet.bondSpentNote', {
                        default:
                            'Further actions set aside a small bond of your standing or the negative debt you hold until the next day — it comes back to you, and nobody receives it. Paying down an IOU by selling to its holder, paying debts down from your negative debt and leaving stay free regardless.',
                    })}
                </Explain>
            </div>
        {/if}

        <div class="metrics-grid" data-tour="wallet-metrics" data-loaded={loaded ? 'true' : 'false'}>
            {#if cards.includes('debt')}
                <!-- ONE figure for where the member stands, signed: a member
                     who owes 80 reads 80.00, one the community owes 120 reads
                     -120.00, and there is no balance card beside it, since a
                     balance and a debt are never both held. -->
                <StatCard
                    term={debtNow < 0 ? 'negativeDebt' : 'debt'}
                    label={$_('myWallet.debt', { default: 'Debt' })}
                    value={formatDebt(formatNumber, me.debt, me.balance, false)}
                    detail={debtDetail}
                    icon="payments"
                    tone={debtNow > 0 ? 'warn' : debtNow < 0 ? 'good' : 'default'}
                    help={debtHelp}
                >
                    <!-- **What each part of a negative debt holds, earliest
                         stamp first**: the order a listing runs them down in;
                         the levy takes the parts past their stamp before it takes any balance in
                         proportion. Inside the Debt card, since
                         it is the same quantity, and only where it says more than
                         the figure above it: several parts, or a date where a
                         listing runs a part down. Without a listing a part keeps
                         its value past its stamp, so a date would say it ends. -->
                    {#if debtNow < 0 && (parts.length > 1 || parts.some((r) => r.runsDownBy !== null))}
                        <div class="parts">
                            <span class="parts-title">{$_('myWallet.partsTitle', { default: 'Part by part' })}</span>
                            <ul>
                                {#each parts as row (row.part.gone_epoch)}
                                    <li>
                                        <span class="part-amount">{formatNumber(row.part.amount)}</span>
                                        {#if row.runsDownBy !== null}
                                            <span>
                                                {$_('myWallet.partLine', {
                                                    values: { date: $epochDate(row.runsDownBy) },
                                                    default: `runs down into your beneficiaries' debts by ${$epochDate(row.runsDownBy)}`,
                                                })}
                                            </span>
                                        {/if}
                                    </li>
                                {/each}
                            </ul>
                        </div>
                    {/if}
                    <!-- **A balance nobody spends**, said once (`hasPartPastStamp`): it can be
                         listed, and the action opens the support circle. -->
                    {#if parked}
                        <div class="parts parked" role="note">
                            <span>
                                {$_('myWallet.parkedNote', {
                                    default:
                                        'Past its date, your negative debt may carry over a covered debt that falls due unpaid, which is then owed to you for a term. Negative debt you will not spend can go to beneficiaries: it pays down what the members you list owe the community, and stakes them from you.',
                                })}
                            </span>
                            <Button variant="outlined" onclick={() => sectionRequest.set(SECTION.support)}>
                                <Label>{$_('myWallet.parkedAction', { default: 'Open the support circle' })}</Label>
                            </Button>
                        </div>
                    {/if}
                </StatCard>
            {/if}
            <!-- ONE capacity card, because the model has one quantity. Two
                 would be an "Available to spend" card beside this one showing
                 `capacity - debt`, and `capacity` is ALREADY net of the credit
                 standing on the member: a covered obligation reserves flow
                 into them, so the cut the node answers with has it subtracted
                 out. Subtracting the debt again under-reported a member's own
                 limit by exactly their covered debt, and presented two numbers
                 for the question this design exists to have one answer to. -->
            {#if cards.includes('capacity')}
                <StatCard
                    term="capacity"
                    label={$_('myWallet.capacity', { default: 'Capacity' })}
                    value={me.capacity === undefined ? unknownFigure : formatNumber(me.capacity)}
                    icon="speed"
                    tone="good"
                    help={capacityHelp}
                />
            {/if}
            {#if cards.includes('newcomers')}
                <!-- **A row is a stock and the allowance is a rate.** Bringing
                     somebody in holds a piece of your standing for as long as
                     their account exists and nothing gives it back. Stated in
                     PEOPLE rather than in an amount, because that is what the
                     member is deciding. -->
                <StatCard
                    term="newcomer"
                    label={$_('myWallet.newcomers', { default: 'Newcomers you can bring in' })}
                    value={String(newcomersLeft)}
                    icon="person_add"
                    tone={newcomersLeft === 0 || newcomersWaiting > 0 ? 'warn' : 'default'}
                    help={newcomersHelp}
                />
            {/if}
        </div>

        <!-- **What the levy took from this member's negative
             debt and has yet to give back**: lent to a seed member's leg, it comes back
             as the seed member sells and as its defaulter pays through it, and
             an exit gives it up. Only above zero. Its figure is the headline's
             (`StandingLine`), said once there; this explains it. -->
        {#if levied !== null}
            <div class="parts owed-back" role="note">
                <span class="parts-title">
                    {$_('myWallet.leviedHeading', { default: 'Owed back to you' })}
                </span>
                <span>
                    {$_('myWallet.leviedBody', {
                        default: 'What your negative debt lent to cover a share of a default left unpaid by the member that stood behind it: a seed member, or the member that invited the defaulter or bought from it. It comes back to you as that member pays, by selling, and as the defaulter pays through it; leaving the community gives it up.',
                    })}
                </span>
            </div>
        {/if}

        {#if isSeedMember && me.seed}
            <SeedMemberCard member={me.id} seed={me.seed} conferrable={me.conferrable} />
        {/if}
        {#if keyCardHere}
            <ValidatorKeyCard
                member={me.id}
                isValidator={me.is_validator}
                proposed={proposedValidator}
                registeredKey={me.consensus_key ?? null}
            />
        {/if}

        <!-- The acceptance rule is a wallet setting, so its current state
             belongs on the wallet; the FAB opens it. -->
        <div class="rule-row">
            <i class="material-icons rule-icon" aria-hidden="true">tune</i>
            <span>{ruleLine($acceptancePolicy, $_, formatNumber, capLabel)}</span>
        </div>
    </div>

    <Fab
        color="primary"
        class="fab-edit"
        aria-label={$_('acceptance.title', { default: 'Acceptance rule' })}
        title={$_('acceptance.title', { default: 'Acceptance rule' })}
        onclick={() => (editing = true)}
    >
        <Icon class="material-icons">edit</Icon>
    </Fab>
{/if}

<style>
    .main-container {
        width: 100%;
        margin: 0;
        padding: 16px;
        /* Clear of the FAB below (`global.css`). */
        padding-bottom: var(--edet-fab-clear);
        box-sizing: border-box;
        gap: 16px;
        max-width: var(--edet-column);
    }

    .wallet-header {
        display: flex;
        align-items: center;
        gap: 16px;
        padding: 16px;
        border-radius: 12px;
        background: var(--mdc-theme-surface, #fff);
        border: 1px solid var(--mdc-theme-text-hint-on-background, rgba(0, 0, 0, 0.12));
        flex-wrap: wrap;
    }
    /* **A row of its own, centred**: the code a buyer scans is what the
       card is for when selling, so it is not tucked into a corner beside
       the name, at any width. 200 px with an invitation fits a 360 dp
       handset's card with room to spare. */
    .wallet-qr {
        flex-basis: 100%;
        display: flex;
        flex-direction: column;
        align-items: center;
        gap: 6px;
    }
    .wallet-qr .qr-hint {
        max-width: 200px;
    }
    .qr-no-seat {
        flex-basis: 100%;
        margin: 0;
        font-size: 0.9rem;
        line-height: 1.4;
        color: #e65100;
    }
    :global(.dark-theme) .qr-no-seat {
        color: #ffcc80;
    }
    .qr-hint {
        font-size: 0.75rem;
        text-align: center;
        color: var(--mdc-theme-text-secondary-on-surface, #666);
        line-height: 1.35;
    }
    :global(.dark-theme) .wallet-header {
        background: #1e1e1e;
        border-color: rgba(255, 255, 255, 0.1);
    }
    .wallet-name {
        font-size: 1.3rem;
        font-weight: 600;
    }
    .wallet-address {
        /* Its own line in the wrapping header, at any width. */
        flex-basis: 100%;
        display: flex;
        align-items: center;
        gap: 4px;
        min-width: 0;
    }
    .wallet-address code {
        font-family: monospace;
        /* 42 characters at monospace's 0.6em advance is 25.2em, and the row
           has the card's width less about 92 px of padding and copy button. So
           the size that fits is (w − 92) / 25.2, which 2.8vw is under from
           320 dp up; the cap is what every screen wide enough gets. Measured
           on a 408 dp handset, where 0.8rem overflowed by exactly one
           character — the failure this replaces. */
        font-size: min(0.8rem, 2.8vw);
        color: var(--mdc-theme-text-secondary-on-surface, #666);
        /* Last resort only: with the size above it never fires, and without it
           a narrower device than any tested would overflow the card instead. */
        overflow-wrap: anywhere;
    }
    .copy-btn {
        background: none;
        border: none;
        padding: 2px;
        cursor: pointer;
        color: var(--mdc-theme-text-secondary-on-surface, #999);
        display: inline-flex;
        flex-shrink: 0;
    }
    .copy-btn:hover {
        color: var(--mdc-theme-primary);
    }
    .copy-btn i {
        font-size: 16px;
    }
    .wallet-sub {
        color: var(--mdc-theme-text-secondary-on-surface, #666);
        font-size: 0.85rem;
    }
    .badges {
        margin-top: 6px;
        display: flex;
        gap: 6px;
        flex-wrap: wrap;
    }
    .pill {
        font-size: 0.72rem;
        padding: 2px 10px;
        border-radius: 999px;
        border: 1px solid currentColor;
    }
    /* The suspended pill is a button, so a finger can open its sentence,
       with the look of the other statuses' labels (`ContractCard`'s pills). */
    button.pill {
        font: inherit;
        font-size: 0.72rem;
        background: transparent;
        cursor: pointer;
        line-height: inherit;
    }
    button.pill[aria-expanded='true'] {
        outline: 2px solid currentColor;
        outline-offset: 1px;
    }
    /* Its own line in the wrapping header, as the address is. */
    .status-note {
        flex-basis: 100%;
    }
    .pill-note {
        margin: 0;
        font-size: 0.82rem;
        color: var(--mdc-theme-text-secondary-on-surface, #666);
    }
    .status-active { color: #2e7d32; }
    .status-suspended { color: #d32f2f; }
    .status-exited { color: #616161; }
    .pill.validator { color: #1565c0; }
    :global(.dark-theme) .status-active { color: #81c784; }
    :global(.dark-theme) .status-suspended { color: #e57373; }
    :global(.dark-theme) .pill.validator { color: #64b5f6; }

    .parts {
        display: flex;
        flex-direction: column;
        gap: 4px;
        margin-top: 6px;
        padding-top: 8px;
        border-top: 1px solid var(--mdc-theme-text-hint-on-background, rgba(0, 0, 0, 0.12));
        font-size: 0.85rem;
    }
    /* The levy note keeps its own box. */
    .parts.owed-back {
        margin-top: 0;
        padding: 10px 14px;
        border: 1px solid var(--mdc-theme-text-hint-on-background, rgba(0, 0, 0, 0.12));
        border-radius: 8px;
    }
    /* The note about a balance nobody spends: its action sits under it, not
       stretched across the card. */
    .parts.parked {
        align-items: flex-start;
        gap: 8px;
    }
    .parts-title {
        font-weight: 600;
    }
    .parts ul {
        list-style: none;
        margin: 0;
        padding: 0;
        display: flex;
        flex-direction: column;
        gap: 2px;
        color: var(--mdc-theme-text-secondary-on-surface, #666);
    }
    .parts li {
        display: flex;
        gap: 10px;
        flex-wrap: wrap;
        font-variant-numeric: tabular-nums;
    }
    .part-amount {
        font-weight: 600;
        min-width: 72px;
    }

    .metrics-grid {
        display: grid;
        grid-template-columns: repeat(auto-fill, minmax(220px, 1fr));
        gap: 12px;
    }

    .rule-row {
        display: flex;
        align-items: center;
        gap: 10px;
        padding: 10px 14px;
        border: 1px dashed var(--mdc-theme-text-hint-on-background, rgba(0, 0, 0, 0.2));
        border-radius: 8px;
        font-size: 0.85rem;
        line-height: 1.45;
        color: var(--mdc-theme-text-secondary-on-surface, #666);


    }
    .rule-icon {
        font-size: 20px;
        color: var(--mdc-theme-primary);
        flex-shrink: 0;
    }

    .bootstrap-banner {
        align-items: center;
        gap: 8px;
        padding: 8px 12px;
        background: rgba(76, 175, 80, 0.08);
        border-left: 3px solid rgba(76, 175, 80, 0.5);
        border-radius: 0 4px 4px 0;
        font-size: 0.85rem;
        color: #2e7d32;
    }
    :global(.bootstrap-banner-icon) {
        font-size: 20px !important;
        width: 20px;
        height: 20px;
        color: #43a047;
    }
    .bootstrap-banner-text {
        line-height: 1.4;
        flex: 1 1 auto;
        min-width: 0;
    }
    :global(.dark-theme) .bootstrap-banner {
        background: rgba(76, 175, 80, 0.12);
        border-left-color: #81c784;
        color: #a5d6a7;
    }
    :global(.dark-theme) :global(.bootstrap-banner-icon) {
        color: #81c784;
    }

    .probation-note,
    .default-note {
        padding: 8px 12px;
        border-radius: 0 4px 4px 0;
        font-size: 0.85rem;
        line-height: 1.4;
    }
    .probation-note {
        background: rgba(249, 168, 37, 0.08);
        border-left: 3px solid rgba(249, 168, 37, 0.6);
        color: #8d6e00;
    }
    :global(.dark-theme) .probation-note {
        color: #ffe082;
        background: rgba(249, 168, 37, 0.12);
    }
    .default-note {
        background: rgba(211, 47, 47, 0.06);
        border-left: 3px solid rgba(211, 47, 47, 0.5);
        color: #b71c1c;
    }
    :global(.dark-theme) .default-note {
        color: #ef9a9a;
        background: rgba(211, 47, 47, 0.12);
    }
</style>
