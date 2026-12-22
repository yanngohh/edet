<script lang="ts">
    /**
     * Recording a purchase (Transactions → FAB): the one way to trade.
     *
     * **A purchase pays the seller at once**, and the seller's signature
     * completes it: what the seller owes this member by IOU nets first, then
     * this member's balance pays, then the community covers them as far as
     * their capacity reaches — a debt to the community, due on the term below
     * — and whatever is left is an IOU the seller holds on them, due the same
     * day (`crates/state/src/sale/`). Where that signature is collected
     * depends only on who the buyer is. A member's purchase parks in the
     * node's pending pool and the seller's app finds it under Requests. A key
     * with no account yet cannot open a pool entry (keys are free, so the
     * pool's occupancy is paid by a member), so its purchase leaves this device
     * as a CODE shown to the seller (`lib/offer.ts`); their signature creates
     * the account and records the purchase at once. Selling is being bought
     * from: the buyer records the purchase, the seller signs.
     *
     * A purchase FROM a key the ledger does not know seats the seller, a
     * purchase BY one seats the buyer, and both are this screen.
     *
     * **While no node answers** (`lib/offline.ts`) a member's purchase has no
     * pool to park in either, so it leaves as the same code, on the same
     * panel, naming the member by the key this device signs with — which the
     * ledger resolves to the member's account. Only a seller the validators
     * named to this device can be chosen then (`lib/named.ts`), the refusals
     * this device can check on what it last read are checked first
     * (`lib/cosigned.ts::localSaleRefusal`), and it names no panel. **It
     * signs a stretch of the member's count** (`lib/pass.ts`): from where
     * this device stands, as far as the purchase is expected to be covered
     * and no further than the ceiling of the member's pass, which the code
     * carries for the seller; the window ends no later than the pass's epoch
     * and the ledger's longest window. With no pass still good the stretch is
     * empty, and the form says why and that the community covers none of it.
     *
     * **At rest the form leads with where the member stands**
     * (`components/StandingLine.svelte`), then asks who and how much
     * (`lib/buyform.ts`). How it will be paid, part by part
     * (`components/PaymentLine.svelte`), folds behind "How this is paid",
     * closed until the member opens it; while no node answers it is how it is
     * expected to be paid, on the member's own figures as last read and the
     * pass, and says what that rests on. The term and the optional panel have
     * defaults that serve an ordinary purchase (the network's minimum term, no
     * panel), so they fold behind one disclosure whose closed line says what
     * they are. A purchase that books nothing goes out with no term
     * (`buyform.ts::saleTerm`), except offline, where the ledger asks for one.
     */
    import { _ } from 'svelte-i18n';
    import { createEventDispatcher } from 'svelte';
    import Button, { Label } from '@smui/button';
    import Checkbox from '@smui/checkbox';
    import FormField from '@smui/form-field';
    import Textfield from '@smui/textfield';

    import ActionPage from '../../components/ActionPage.svelte';
    import Explain from '../../components/Explain.svelte';
    import ConfirmMark from '../../components/ConfirmMark.svelte';
    import { confirmMember, confirmPublic, type Confirmation } from '../../lib/confirm';
    import AddressInput from '../../components/AddressInput.svelte';
    import BondNotice from '../../components/BondNotice.svelte';
    import PaymentLine from '../../components/PaymentLine.svelte';
    import QrCodeDisplay from '../../components/QrCodeDisplay.svelte';
    import QrScanner from '../../components/QrScanner.svelte';
    import ScanIconButton from '../../components/ScanIconButton.svelte';
    import NumericInput from '../../common/NumericInput.svelte';
    import SigningRow from '../../components/SigningRow.svelte';
    import StandingLine from '../../components/StandingLine.svelte';
    import { contractsList, corridorsList, customChainId, membersList, myMember, networkId, networkView, routeTo } from '../../lib/node';
    import { declaredChainId } from '../../lib/networks';
    import { foreignPay, keyBytes, payThereText, routeText, unfunded, UNFUNDED_CODE } from '../../lib/corridor';
    import { currentActorId, heldSecret, pendingIdentity } from '../../lib/actors';
    import { estimatedEpoch, offline } from '../../lib/offline';
    import { localSaleRefusal } from '../../lib/cosigned';
    import { filingNow } from '../../lib/filing';
    import { buyerPlan, coverWindowOf, keptPass, promisesOf, stretchFor, type BuyerPlan } from '../../lib/pass';
    import PassLine from '../../components/PassLine.svelte';
    import { asKey, asMember, partyMember, tx, type ArbTermsView, type Party, type RouteView } from '../../lib/api';
    import { counterpartyIsUnbacked, paymentLine, stoodBehind, tradeParties } from '../../lib/trade';
    import { composeOffer, openInvited, precheck, rejectionMessage, send } from '../../lib/submit';
    import { arbiterFromScan, resolveCounterparty, withArbiterLine } from '../../lib/resolve';
    import { canSeat, seatBlocker, seatUnit } from '../../lib/seats';
    import { derivePublicKey } from '../../lib/crypto';
    import { copyText, memberName } from '../../lib/display';
    import { buyOptionsLine, followAuto, pricedOnBook, saleTerm } from '../../lib/buyform';
    import { epochDate, epochIsDay } from '../../lib/epoch';
    import { rememberOffer, type OpenOffer } from '../../lib/offer';
    import {
        arbWindowProblem,
        awardCeiling,
        decidingFew,
        defaultArbWindow,
        defaultQuorum,
        MAX_WINDOW_EPOCHS,
        partyOnPanel,
    } from '../../lib/arbitration';
    import type { Invite, PayInput } from '../../lib/invite';
    import { formatNumber, parseNumber } from '../../common/functions';
    import { owedTo, saleOutcome, toMinor, totalOwed, MINOR } from '../../lib/repay';
    import { errorStore } from '../../common/errorStore';

    const dispatch = createEventDispatcher<{ close: void }>();

    let other: number | null = null;
    /**
     * The counterparty as a PARTY. Usually `{ Member }`; `{ Key }` when they
     * have no account yet, in which case recording this trade is what seats
     * them — or when this device has none and names the seller by key. The
     * transaction always names this, never `other`.
     */
    let otherParty: Party | null = null;
    /** Whether `otherParty` is a figure the validators named (or the code's
     *  own key): a purchase is not signed for a seller nothing vouched for
     *  (`lib/submit.ts::requireConfirmedSeller`). */
    let sellerConfirmed = false;
    /** The seller's invitation, when their QR carried one. */
    let invite: Invite | null = null;
    /** A scanned pay code minted on ANOTHER chain, as parsed: paid along a
     *  route to that chain when this ledger has one (`lib/corridor.ts::foreignPay`). */
    let foreign: PayInput | null = null;
    /** The route views read for this form, by the chain asked (`null` where
     *  the node answered none): one read each, never polled. */
    let routes: Map<string, RouteView | null> = new Map();
    const askedRoutes = new Set<string>();
    let amountStr = '';
    let maturityStr = '';
    let submitting = false;
    /** The code a buyer shows the seller, once the purchase is signed: a
     *  keyed buyer's where the pool did not take it, a member's made with no
     *  node answering. */
    let offer: OpenOffer | null = null;
    /** The pool was tried on an invitation and refused; the code is plan B. */
    let fallback = false;
    /** The code was made with no node answering, so how it is paid is what
     *  it is expected to be, which the panel says in view, not behind its
     *  help. Fixed when the code is made, so a node answering meanwhile does
     *  not unsay it. */
    let madeOffline = false;

    // Optional arbitration terms, pinned on the row the purchase writes. The
    // window is counted from the day the trade is signed, and follows the
    // maturity — outliving it by a month — until the member types one of
    // their own.
    let withArb = false;
    let arbAddresses = '';
    let scanningArbiter = false;

    function onArbiterScanned(e: CustomEvent<string>) {
        scanningArbiter = false;
        const line = arbiterFromScan(e.detail);
        if (line === null) {
            errorStore.pushError(
                $_('addressInput.invalid', { default: 'Not an address (0x + 40 hex) or public key (64 hex).' }),
            );
            return;
        }
        arbAddresses = withArbiterLine(arbAddresses, line);
    }
    let arbQuorumStr = '';
    let arbWindowStr = '';
    let arbCapStr = '';
    let lastAutoWindow = '';
    let lastAutoQuorum = '';
    let lastAutoMaturity = '';

    $: me = $currentActorId;
    /**
     * **Where a code from another chain is paid**: along the route this ledger
     * has to it (`lib/corridor.ts::planRoute`): the corridor open to it, a
     * partner forwarding there, or a hub the code names; or nowhere. The chain
     * compared is the one this device signs for (the declaration), never the
     * code's word. A route view the search needs is read once, then the
     * decision is taken again on it.
     */
    $: decision = foreign ? foreignPay(foreign, declaredChainId($networkId, $customChainId), $corridorsList, me !== null, routes) : null;
    $: if (decision?.kind === 'searching' && !askedRoutes.has(decision.ask)) void askRoute(decision.ask);
    async function askRoute(to: string): Promise<void> {
        askedRoutes.add(to);
        const view = await routeTo(to);
        routes = new Map(routes).set(to, view);
    }
    $: viaCorridor = decision?.kind === 'corridor' ? decision : null;
    /** The way it takes, on the form: "Through <partner>, then <hub>, to <chain>". */
    $: routeLine = viaCorridor ? routeText(viaCorridor.partner, viaCorridor.route, $_) : null;
    /**
     * **About what arrives there**, at each rate on the way as the home node
     * last saw it (`partner_rate_ppb`, and the onward rates the partners'
     * nodes reported: words, never the ledger's): marked unconfirmed, and the
     * person paid consents to the exact figure when they sign
     * (`lib/corridor.ts::payThereText`).
     */
    $: estimated = viaCorridor !== null && viaCorridor.rates.every((r) => r !== null);
    $: thereLine = viaCorridor ? payThereText(amount, viaCorridor.rates, $_, (n, d) => formatNumber(n, d ?? 2)) : null;
    $: pendingSecret = $pendingIdentity;
    /** A key with no account: the buyer this trade will seat. */
    $: keyed = me === null && pendingSecret !== null;
    /** A member buying while no node answers: the purchase leaves as a code. */
    $: offlineBuy = $offline && !keyed && me !== null;
    /**
     * **What a purchase made now with no node answering rests on**
     * (`lib/pass.ts::buyerPlan`): the pass kept, where this device's count
     * stands across the stretches it promised, how far the pass lets it
     * reach, and the last day it is covered in.
     */
    $: plan = offlineBuy && $networkView ? planNow($keptPass, $networkView) : null;
    function planNow(kept: typeof $keptPass, view: NonNullable<typeof $networkView>): BuyerPlan {
        return buyerPlan(kept, promisesOf(filingNow()), view.epoch, estimatedEpoch(view), coverWindowOf(view.chain_id));
    }
    /** Offline nothing names a panel (`count::screen`). */
    $: panelAllowed = !viaCorridor && !offlineBuy;
    /**
     * The visible line, whichever this device is. A key with no account
     * changes what happens NEXT — the seller's signature is what creates the
     * row — and that is material enough to stay on the line rather than fold
     * behind it with the mechanics. With no node answering nothing is paid
     * until the ledger orders the purchase, and the cover rests on the pass,
     * so the line says that instead of "at once" and the capacity.
     */
    $: buySummary = keyed
        ? $_('transactions.keyedSummary', {
              default:
                  'Buying pays the seller at once — and you have no account yet, so their signature creates one. Their standing covers this first purchase as far as it reaches, and what it does not cover is an IOU they hold on you.',
          })
        : offlineBuy
          ? $_('transactions.purchaseSummaryOffline', {
                default:
                    "Buying with no node answering pays the seller only once the ledger orders it: from your negative debt, then the community's cover, expected only as far as your pass reaches, then an IOU the seller holds.",
            })
          : $_('transactions.purchaseSummary', {
                default:
                    "Buying pays the seller at once: from your negative debt, then the community's cover as far as your capacity carries it, then an IOU the seller holds.",
            });
    $: meParty = me !== null ? asMember(me) : pendingSecret ? asKey(derivePublicKey(pendingSecret)) : null;
    $: dust = $networkView?.dust ?? 0.01;
    $: otherRow = other === null ? undefined : $membersList.find((m) => m.id === other);
    /**
     * A separate question, and only about arbitration: an agreed panel is the
     * only thing that binds somebody with no standing to an outcome. Not a mark
     * against them — every account starts at zero — so never said of a member
     * whose zero is an open default.
     */
    $: otherUnbacked = counterpartyIsUnbacked(otherRow?.backing, dust, otherRow?.seed, otherRow?.open_default);
    $: minMaturity = $networkView?.min_maturity_epochs ?? 1;
    // The other bound on the term: past it the community covers none of the
    // purchase, capacity or not, and the page says so before the member signs.
    $: coverHorizon = $networkView?.cover_horizon_epochs;
    // The bond notice prices the purchase `submit` sends, so it names the same
    // parties from the same place.
    $: noticeParties = tradeParties('buy', meParty ?? asMember(0), otherParty ?? asMember(0));
    $: epoch = $networkView?.epoch ?? 0;
    // The term follows the network's minimum until the member types their
    // own — including the minimum arriving after the form opened, which a
    // one-time seed from the fallback would never have picked up.
    $: {
        const auto = String(minMaturity);
        maturityStr = followAuto(maturityStr, lastAutoMaturity, auto);
        lastAutoMaturity = auto;
    }
    /**
     * **The day what the purchase books falls due**, which the seller reads
     * off their request and the buyer, typing a count, never saw. Counted
     * from today: it is booked when the seller signs. A term below the floor
     * is refused, so it has no date to show; and a purchase that books nothing
     * dates nothing.
     */
    $: termEpochs = Number(maturityStr);
    $: dueDate =
        $networkView?.epoch !== undefined && Number.isInteger(termEpochs) && termEpochs >= minMaturity
            ? $epochDate(epoch + termEpochs)
            : null;
    /** An epoch is a day on this chain, so the term is asked for in days —
     *  the same number, named in the word the member counts in. */
    $: termInDays = epochIsDay($networkView);
    $: {
        const auto = String(defaultArbWindow(Number(maturityStr) || minMaturity));
        if (arbWindowStr === '' || arbWindowStr === lastAutoWindow) arbWindowStr = auto;
        lastAutoWindow = auto;
    }
    // The quorum follows the panel — a majority of it (`defaultQuorum`) —
    // until the member types one of their own, like the window.
    $: arbCount = new Set(
        arbAddresses
            .split('\n')
            .map((l) => l.trim())
            .filter(Boolean),
    ).size;
    $: {
        const auto = String(defaultQuorum(arbCount));
        if (arbQuorumStr === '' || arbQuorumStr === lastAutoQuorum) arbQuorumStr = auto;
        lastAutoQuorum = auto;
    }
    $: arbFew = decidingFew(Number(arbQuorumStr) || 1);
    /**
     * A seller named by key has no row, and this member's signature is what
     * would seat it — out of this member's own reach. Refused here, in the
     * wallet's words, rather than at a signature after the seller has been
     * told a trade was coming.
     */
    $: seatsSeller = me !== null && otherParty !== null && 'Key' in otherParty;
    $: noSeat = seatsSeller && !canSeat($myMember?.operation_bond);
    // The floor on a first payment to a key the other community has no row for:
    // this node cannot know whether it has one, so the rule is said, in the
    // seat unit this ledger serves.
    $: firstFloor = seatUnit($myMember?.operation_bond);
    $: seatBlock = noSeat ? seatBlocker($myMember?.operation_bond) : null;

    /**
     * **What this purchase nets, when the seller owes this member by IOU.** A
     * purchase nets first what its seller owes its buyer by IOU, due-date
     * first, and the ledger decides what that makes it — nobody chooses
     * (`lib/repay.ts`): a REPAYMENT when it only nets (free, moving no
     * balance, its term unused), an ordinary sale that still only nets
     * (bonded), or one that nets some and pays the rest like any purchase.
     * Read off this member's own contracts, the way the ledger reads the book.
     * A panel on it makes it an ordinary purchase, never a free repayment.
     */
    $: owedToMe =
        me !== null && viaCorridor
            ? owedTo($contractsList, viaCorridor.row, me)
            : me !== null && other !== null && otherParty !== null && 'Member' in otherParty
              ? owedTo($contractsList, other, me)
              : [];
    $: amount = parseNumber(amountStr);
    $: purchase = saleOutcome(owedToMe, amount, dust);
    $: repayment = !withArb && purchase.kind === 'repayment';
    /**
     * **How it will be paid**, on this member's own figures: exact, since the
     * balance and the capacity are their own. A key holds nothing, and its
     * first purchase is covered on the SELLER's standing (`sale::guarantee`),
     * which it cannot read: the line then says whose standing covers it,
     * never that nobody does. Read at the term chosen, which is what decides
     * whether the community covers anything.
     */
    $: chosenTerm = Math.max(minMaturity, Number(maturityStr) || minMaturity);
    /**
     * **This member's own first purchase, stood behind** where it was seated
     * by selling to a member (`lib/trade.ts::stoodBehind`): covered on that
     * member's standing, which this member cannot read, so the line names
     * whose standing it is rather than promising an IOU.
     */
    $: stood = keyed
        ? null
        : stoodBehind($myMember?.stood, $networkView?.epoch, (id) => $membersList.find((m) => m.id === id)?.status, null);
    // Offline the cover is the pass's: from where this device's count stands
    // to the pass's ceiling, nothing with no pass (`plan.room`).
    $: line =
        amount > 0
            ? paymentLine({
                  amount,
                  owedByIou: totalOwed(owedToMe),
                  balance: keyed ? 0 : ($myMember?.balance ?? null),
                  capacity: keyed ? undefined : plan ? plan.room / MINOR : $myMember?.capacity,
                  rounded: false,
                  maturityEpochs: chosenTerm,
                  coverHorizon,
                  dust,
                  guarantor: keyed && other !== null,
                  stood: plan ? null : stood,
              })
            : null;
    /** Whether the bond notice prices it at its amount (`lib/buyform.ts`). */
    $: onBook = pricedOnBook({ repayment, withArb, line, dust });
    /** The seller, as the payment line names them. */
    $: sellerName = viaCorridor ? $memberName(viaCorridor.row) : other !== null ? $memberName(other) : '';
    /** A payment through a corridor is funded only: what the payment line
     *  leaves as an IOU is refused (`ET-COR-002`), so the form says so and
     *  does not sign it. */
    $: unfundedNow = viaCorridor !== null && unfunded(line);
    /** What the folded term-and-panel line says (`lib/buyform.ts`). */
    $: options = buyOptionsLine({ dueDate, line, dust, withArb: withArb && panelAllowed, arbiters: arbCount });
    $: optionsSummary = [
        options.due === 'date'
            ? $_('transactions.optionsDue', { values: { date: dueDate }, default: `Due ${dueDate}` })
            : options.due === 'nothing'
              ? $_('transactions.optionsNothingDue', { default: 'Nothing new falls due' })
              : $_('transactions.optionsTermInvalid', { values: { min: minMaturity }, default: `Due in: at least ${minMaturity}` }),
        options.panel === null
            ? $_('transactions.optionsNoPanel', { default: 'no panel' })
            : $_('transactions.optionsPanel', { values: { n: options.panel }, default: `panel of ${options.panel}` }),
    ].join(' · ');

    async function resolveArbTerms(amount: number, maturity: number): Promise<ArbTermsView | null> {
        const windowEpochs = Number(arbWindowStr);
        const problem = arbWindowProblem(windowEpochs, maturity);
        if (problem !== null) {
            errorStore.pushError(
                problem === 'before-due'
                    ? $_('transactions.arbWindowBeforeDue', {
                          values: { maturity },
                          default: `The panel's window would close before the debt falls due. Make it at least ${maturity} days, so it is still open when delivery can be judged.`,
                      })
                    : $_('transactions.arbWindowBad', {
                          values: { max: MAX_WINDOW_EPOCHS },
                          default: `The panel's window is a whole number of days, from 1 to ${MAX_WINDOW_EPOCHS}.`,
                      }),
            );
            return null;
        }
        const lines = arbAddresses
            .split('\n')
            .map((l) => l.trim())
            .filter(Boolean);
        const ids: number[] = [];
        for (const line of lines) {
            const r = await resolveCounterparty(line);
            if (r.kind !== 'member' || !r.confirmed) {
                // Not looked up is not unknown: the node did not say. And a
                // node's word alone names nobody: the panel decides an award
                // the seller pays, so each arbiter is a figure the validators
                // named.
                errorStore.pushError(
                    r.kind === 'unknown'
                        ? $_('transactions.arbUnknown', {
                              values: { address: line },
                              default: `Unknown arbiter address: ${line}`,
                          })
                        : r.kind === 'member' || (r.kind === 'unreachable' && r.unconfirmed)
                          ? $_('transactions.arbUnconfirmed', {
                                values: { address: line },
                                default: `The validators have not named the arbiter address ${line}: only the node you read from has. Try again in a moment.`,
                            })
                          : $_('transactions.arbUnreachable', {
                                values: { address: line },
                                default: `The arbiter address ${line} could not be looked up: the node did not answer. Try again in a moment.`,
                            }),
                );
                return null;
            }
            ids.push(r.member);
        }
        // Neither of the two can be on the panel: the ledger refuses it, but
        // only once the seller has signed.
        const onPanel = meParty && otherParty ? partyOnPanel(ids, [partyMember(meParty), partyMember(otherParty)]) : null;
        if (onPanel !== null) {
            errorStore.pushError(
                $_('transactions.arbIsParty', {
                    values: { address: lines[ids.indexOf(onPanel)] },
                    default: `Neither the buyer nor the seller can be an arbiter, and ${lines[ids.indexOf(onPanel)]} is one of you. Name somebody else.`,
                }),
            );
            return null;
        }
        return {
            arbiters: [...new Set(ids)],
            quorum: Math.max(1, Number(arbQuorumStr) || 1),
            window_epochs: windowEpochs,
            // Empty means the amount — never 0, which would cap every award
            // at nothing (`lib/arbitration.ts::awardCeiling`).
            award_cap: awardCeiling(arbCapStr.trim() === '' ? null : parseNumber(arbCapStr), amount),
        };
    }

    /**
     * **Paying through a corridor**: a `CorridorSend` from this member to the
     * corridor row, naming the key the code carries. Signed by the sender
     * alone and funded only; the dry run in `send` says `ET-COR-002` in the
     * words the form already has, and nothing is signed.
     */
    async function submitCorridor() {
        if (!viaCorridor || me === null) return;
        const amount = parseNumber(amountStr);
        if (!(amount > 0)) {
            errorStore.pushError($_('transactions.badAmount', { default: 'Enter a positive amount.' }));
            return;
        }
        if (unfundedNow) {
            errorStore.pushError(rejectionMessage(UNFUNDED_CODE));
            return;
        }
        const term = saleTerm({ line, dust, chosen: Math.max(minMaturity, Number(maturityStr) || minMaturity) });
        submitting = true;
        try {
            const plan = tx.corridorSend({
                sender: me,
                partner: viaCorridor.partner,
                beneficiary: keyBytes(viaCorridor.keyHex),
                amount,
                maturityEpochs: term,
                route: viaCorridor.route,
            });
            if (await send(plan)) dispatch('close');
        } finally {
            submitting = false;
        }
    }

    async function submit() {
        if (viaCorridor) return submitCorridor();
        if (meParty === null || otherParty === null) return;
        const amount = parseNumber(amountStr);
        if (!(amount > 0)) {
            errorStore.pushError($_('transactions.badAmount', { default: 'Enter a positive amount.' }));
            return;
        }
        const maturity = Math.max(minMaturity, Number(maturityStr) || minMaturity);
        // A purchase that books nothing — netted, and paid from this member's
        // balance — goes out term-less, so it can only pay
        // (`lib/buyform.ts::saleTerm`); offline the ledger asks for a term.
        const term = saleTerm({ line, dust, chosen: maturity, offline: offlineBuy });
        submitting = true;
        try {
            // The buyer is this device; the seller signs from theirs.
            const { seller, buyer } = tradeParties('buy', meParty, otherParty);
            const arb = withArb && !offlineBuy ? await resolveArbTerms(amount, maturity) : null;
            if (withArb && !offlineBuy && arb === null) return;
            if (keyed && pendingSecret) {
                // A key's half sits in the pool only on the seller's
                // invitation, which their QR carries; without one, or if the
                // pool refuses, the same signed envelope leaves as a code. No
                // dry run either way: the node answers a verdict only to a
                // party it can name, and the seller's device runs it, where
                // it is one.
                const made = await composeOffer({ seller, amount, maturityEpochs: term, arb, sellerConfirmed }, pendingSecret);
                if (!made) return;
                const sent = invite ? (await openInvited(made.offer, invite)) === 'sent' : false;
                rememberOffer({ ...made.open, sent });
                if (sent) {
                    // Said for the buyer, who has never seen the seller's app:
                    // what happens next and what to do if nothing does.
                    errorStore.pushError(
                        $_('transactions.sentToSeller', {
                            values: { seller: sellerName },
                            default: `Sent to ${sellerName}, whose app now asks them to sign it. Once they sign, the purchase shows in your history; if they cannot see it, show them the code kept under Transactions.`,
                        }),
                        'warning',
                    );
                    dispatch('close');
                    return;
                }
                fallback = invite !== null;
                madeOffline = false;
                offer = made.open;
                return;
            }
            if (offlineBuy && me !== null) {
                // No pool to park it in and no dry run to ask: what can be
                // checked on what this device last read is checked here, and
                // the purchase leaves as a code, as a first purchase does.
                const secret = heldSecret(me);
                if (!secret) {
                    errorStore.pushError(
                        $_('requests.cannotSign', { default: 'None of the required signatures can be produced on this device.' }),
                    );
                    return;
                }
                const view = $networkView;
                if (!view) return;
                // **The stretch it signs**: from where this device's count
                // stands, as far as the line expects covered, never past the
                // pass's ceiling; empty with no pass.
                const now = planNow($keptPass, view);
                const covered = line?.covered ?? 0;
                const stretch = stretchFor(now.position, now.pass ? now.position + now.room : now.position, toMinor(covered));
                const terms = { passEpoch: now.passEpoch, lo: stretch.lo, hi: stretch.hi };
                const refusal = localSaleRefusal(
                    {
                        amount,
                        maturityEpochs: term,
                        arb,
                        seller: partyMember(seller),
                        buyer: me,
                        // A suspended seller may still be paid in full by the
                        // cover, which is the ledger's to read: only an
                        // account gone for good is refused here.
                        sellerStatus: otherRow?.status === 'exited' ? 'exited' : undefined,
                        buyerStatus: $myMember?.id === me ? $myMember.status : undefined,
                        offline: terms,
                    },
                    { dust, minMaturity },
                );
                if (refusal !== null) {
                    errorStore.pushError(rejectionMessage(refusal));
                    return;
                }
                const expected = {
                    covered: (stretch.hi - stretch.lo) / MINOR,
                    iou: line?.iou ?? 0,
                    passEpoch: now.pass?.readEpoch ?? null,
                    coverUntil: now.coverUntil,
                };
                const made = await composeOffer(
                    {
                        seller,
                        amount,
                        maturityEpochs: term,
                        arb,
                        sellerConfirmed,
                        offline: { terms, pass: now.shown, expected, window: coverWindowOf(view.chain_id) },
                    },
                    secret,
                );
                if (!made) return;
                rememberOffer(made.open);
                fallback = false;
                madeOffline = true;
                offer = made.open;
                return;
            }
            const sale = tx.sale({ seller, buyer, amount, maturityEpochs: term, arb, sellerConfirmed });
            const chk = await precheck(sale);
            let ok = false;
            if (chk.ok) {
                ok = await send(sale);
            } else {
                errorStore.pushError(rejectionMessage(chk.code ?? 'ET-UNKNOWN'));
            }
            // Recorded (committed, or parked for the counterparty's signature):
            // back to the history, where it now shows.
            if (ok) dispatch('close');
        } finally {
            submitting = false;
        }
    }

    async function copyOffer() {
        if (offer && (await copyText(offer.payload))) {
            errorStore.pushError($_('common.copied', { default: 'Copied to clipboard' }), 'warning');
        }
    }

    // **Whether the validators signed the terms this form reads** — the
    // epoch a due date counts from, the cover horizon, the maturity floor
    // (`lib/confirm.ts`).
    let terms: Confirmation | null = null;
    $: if ($networkView) void confirmPublic('terms', $networkView).then((c) => (terms = c));
    // And the member's own figures the payment line is read from — the
    // balance and the capacity (`standing`).
    let standing: Confirmation | null = null;
    $: if (me !== null && $myMember && $myMember.id === me) {
        void confirmMember('standing', me, $myMember).then((c) => (standing = c));
    }
</script>

<ActionPage
    icon={offer ? 'qr_code_2' : 'shopping_cart'}
    title={offer
        ? $_('transactions.offerTitle', { default: 'Show this to the seller' })
        : viaCorridor
          ? $_('corridor.payTitle', { default: 'Pay another community' })
          : $_('transactions.purchase', { default: 'Record a purchase' })}
    on:close={() => dispatch('close')}
>
    {#if offer}
        <!-- The purchase is signed; what is left is the seller's half, and it
             cannot wait on the node: a key that has no account has no entry
             there, and with no node answering there is no node. -->
        <div class="offer-panel">
            <QrCodeDisplay value={offer.payload} size={260} level="L" />
            {#if madeOffline && offer.expected}
                <p class="offline-mark">
                    <i class="material-icons" aria-hidden="true">wifi_off</i>
                    <span>
                        {#if offer.expected.coverUntil !== null && offer.expected.passEpoch !== null && offer.expected.covered <= 0}
                            {$_('transactions.offerOfflineMarkNone', {
                                values: { iou: formatNumber(offer.expected.iou) },
                                default: `Made with no node answering. Your pass leaves no room for it: the community covers none of it, and ${formatNumber(offer.expected.iou)} is expected as an IOU you owe the seller.`,
                            })}
                        {:else if offer.expected.coverUntil !== null && offer.expected.passEpoch !== null}
                            {$_('transactions.offerOfflineMark', {
                                values: {
                                    covered: formatNumber(offer.expected.covered),
                                    iou: formatNumber(offer.expected.iou),
                                    date: $epochDate(offer.expected.coverUntil),
                                },
                                default: `Made with no node answering. Expected: ${formatNumber(offer.expected.covered)} covered by the community and ${formatNumber(offer.expected.iou)} as an IOU you owe the seller, if it reaches the ledger by ${$epochDate(offer.expected.coverUntil)}; after that, the covered part is an IOU too.`,
                            })}
                        {:else}
                            {$_('transactions.offerOfflineMarkNoPass', {
                                values: { iou: formatNumber(offer.expected.iou) },
                                default: `Made with no node answering and with no pass: the community covers none of it, and ${formatNumber(offer.expected.iou)} is expected as an IOU you owe the seller.`,
                            })}
                        {/if}
                    </span>
                </p>
            {/if}
            <Explain
                summary={fallback
                    ? $_('transactions.offerFallback', {
                          default: "The seller's app could not take it through the node, so show them this code instead.",
                      })
                    : $_('transactions.offerSummary', {
                          default: 'Show this to the seller — their signature completes the purchase.',
                      })}
            >
                {#if keyed}
                    {$_('transactions.offerBody', {
                        default:
                            'Your purchase is signed on this device. They scan the code, or you send them the text; they check it and sign, and their signature creates your account and records the purchase at once. The code stays under Transactions until then.',
                    })}
                {:else}
                    {$_('transactions.offerBodyOffline', {
                        default:
                            'Your purchase is signed on this device. They scan the code, or you send them the text; they check it and sign. Whichever of you reaches a node first sends it, and the ledger records it once. The code stays under Transactions until then, and if they show you their signed code back, take it in there.',
                    })}
                {/if}
            </Explain>
            <div class="button-stack">
                <Button variant="outlined" onclick={copyOffer}>
                    <Label>{$_('offers.copy', { default: 'Copy as text' })}</Label>
                </Button>
                <Button variant="raised" onclick={() => dispatch('close')}>
                    <Label>{$_('transactions.offerDone', { default: 'Done' })}</Label>
                </Button>
            </div>
        </div>
    {:else}
        <ConfirmMark status={terms} />
        <!-- Where the buyer stands, said first: what they hold, or what they
             owe and when. A key with no account holds and owes nothing, and
             its summary below says so. -->
        {#if !keyed && $myMember && $myMember.id === me}
            <StandingLine member={$myMember} />
        {/if}
        <Explain term="covered" summary={buySummary}>
            {$_('transactions.purchaseExplainer', {
                default:
                    "Enter the seller's wallet address or scan their QR. The purchase binds once they sign it from their app.",
            })}
            {#if keyed}
                {$_('transactions.keyedExplainer', {
                    default:
                        'This purchase reaches the seller on their invitation, which their QR carries; without one it leaves this device as a code you show them. Either way their signature creates your account and records the purchase at once.',
                })}
            {/if}
        </Explain>
        {#if offlineBuy}
            <!-- Said where the member decides, once: what happens instead of
                 the pool, and who can be paid this way. -->
            <Explain
                tone="notice"
                icon="wifi_off"
                summary={$_('transactions.offlineSummary', {
                    default: 'No node is answering, so this purchase leaves as a code you show the seller.',
                })}
            >
                {$_('transactions.offlineExplainer', {
                    default:
                        'Only a seller the validators named to this device can be paid this way. Their signature completes it, and whichever of you reaches a node first sends it. It names no arbitration panel. Your pass shows the seller how far the community covers what you buy from your count; how this purchase is expected to be paid is below.',
                })}
            </Explain>
            {#if plan}<PassLine {plan} />{/if}
        {/if}

        <!-- One row when there is room for it: who and how much. The
             address needs the most space, so it is the field that stretches;
             when the column narrows, whole fields wrap rather than shrinking
             into unreadable slivers. -->
        <div class="form-grid">
            <div class="cell cell-address">
                <AddressInput
                    bind:value={other}
                    bind:party={otherParty}
                    bind:confirmed={sellerConfirmed}
                    bind:invite
                    bind:foreign
                    acceptForeign
                    newcomers={!keyed}
                    byKey={keyed}
                    label={$_('transactions.sellerAddress', { default: "Seller's address" })}
                    exclude={me === null ? [] : [me]}
                />
            </div>
            {#if decision && decision.kind !== 'home' && decision.kind !== 'unknown'}
                <div class="cell cell-address">
                    {#if decision.kind === 'corridor' && decision.route.length === 0}
                        <Explain
                            term="corridor"
                            tone="notice"
                            icon="swap_horiz"
                            summary={$_('corridor.paySummary', {
                                values: { chain: decision.partner },
                                default: `You are paying someone on ${decision.partner}, through the corridor to it.`,
                            })}
                        >
                            {$_('corridor.payBody', {
                                values: { chain: decision.partner },
                                default:
                                    'It is paid at once from your negative debt and your cover, and recorded there when whoever it names signs it from their own app. If they do not, it is refunded to you.',
                            })}
                            {$_('corridor.payRateNote', {
                                default:
                                    "What arrives there is this amount at that community's own rate: the person you pay sees the exact figure and consents to it when they sign.",
                            })}
                        </Explain>
                    {:else if decision.kind === 'corridor'}
                        <!-- **A payment carried on past the partner**: the way it
                             takes is said on the form, the mechanism once, behind
                             the line that names it. -->
                        <Explain
                            term="corridor"
                            tone="notice"
                            icon="alt_route"
                            summary={$_('corridor.paySummaryRouted', {
                                values: { chain: decision.to },
                                default: `You are paying someone on ${decision.to}, through communities that carry it on.`,
                            })}
                        >
                            {$_('corridor.payRoutedBody', {
                                default:
                                    'It is paid at once from your negative debt and your cover. Each community on the way carries it on through its own corridor, on the standing its own members gave that corridor, and charges nothing for it. It is recorded there when whoever it names signs it from their own app; if they do not, or a community on the way cannot carry it, it is refunded to you.',
                            })}
                            {$_('corridor.payRoutedRateNote', {
                                default:
                                    "What arrives there is this amount at each community's own rate on the way: the person you pay sees the exact figure and consents to it when they sign.",
                            })}
                        </Explain>
                        {#if routeLine !== null}
                            <p class="rule">{routeLine}</p>
                        {/if}
                    {:else if decision.kind === 'searching'}
                        <p class="rule">
                            {$_('corridor.searching', { values: { chain: decision.chain }, default: `Looking for a way to ${decision.chain}…` })}
                        </p>
                    {:else if decision.kind === 'no-route'}
                        <p class="no-seat" role="alert">
                            {$_('corridor.noRoute', {
                                values: { chain: decision.chain },
                                default: `This community has no route to ${decision.chain}: no corridor to it, and none of the communities it has a corridor to forwards there.`,
                            })}
                        </p>
                    {:else if decision.kind === 'no-key'}
                        <p class="no-seat" role="alert">
                            {$_('corridor.noKey', {
                                values: { chain: decision.chain },
                                default: `This code belongs to ${decision.chain} and does not carry the key to pay there. Ask them to show their code again.`,
                            })}
                        </p>
                    {:else if decision.kind === 'no-account'}
                        <p class="no-seat" role="alert">
                            {$_('corridor.noAccount', {
                                default: 'A payment to another community is made from an account here, and this device has none yet.',
                            })}
                        </p>
                    {/if}
                    {#if viaCorridor}
                        {#if thereLine !== null}
                            <p class="rule">{thereLine}{#if estimated}{' '}<ConfirmMark status="unconfirmed" />{/if}</p>
                        {/if}
                        {#if firstFloor !== null}
                            <p class="rule">
                                {$_('corridor.payFirst', {
                                    values: { chain: viaCorridor.to, unit: formatNumber(firstFloor, 2) },
                                    default: `A first payment to a key with no account on ${viaCorridor.to} must be at least that community's seat unit (here ${formatNumber(firstFloor, 2)}; theirs may differ).`,
                                })}
                            </p>
                        {/if}
                    {/if}
                </div>
            {/if}
            {#if otherUnbacked}
                <div class="cell cell-address">
                    <Explain
                        term="standing"
                        tone="notice"
                        icon="info"
                        summary={$_('transactions.unbackedSummary', {
                            default: 'They have no standing yet, so nothing binds them to deliver.',
                        })}
                    >
                        {$_('transactions.unbackedCounterparty', {
                            default:
                                'That is not a mark against them — every account starts there. If the amount matters to you, name an arbiter below: it is the only thing that binds somebody with no standing to an outcome.',
                        })}
                    </Explain>
                </div>
            {/if}
            <div class="cell cell-amount">
                <NumericInput
                    style="width: 100%;"
                    bind:value={amountStr}
                    label={$_('transactions.amount', { default: 'Amount' })}
                />
            </div>
        </div>

        {#if repayment}
            <Explain
                term="paysDown"
                tone="notice"
                icon="info"
                summary={$_('transactions.repaysSummary', {
                    values: { amount: formatNumber(amount) },
                    default: `This purchase pays down ${formatNumber(amount)} of what they owe you.`,
                })}
            >
                {$_('transactions.repaysFree', {
                    default: 'It only pays down what they owe you by IOU: no negative debt moves, nothing new is booked, the due date is not used, and it is free.',
                })}
            </Explain>
        {:else if !withArb && purchase.kind === 'nets'}
            <Explain
                term="paysDown"
                tone="notice"
                icon="info"
                summary={$_('transactions.netsSummary', {
                    values: { amount: formatNumber(amount) },
                    default: `This purchase pays down ${formatNumber(amount)} of what they owe you.`,
                })}
            >
                {$_('transactions.netsBonded', {
                    default:
                        'No negative debt moves and nothing new is booked, but it is not free: a part payment below the installment floor of the IOU it stops on is an ordinary sale, and sets aside a bond like one.',
                })}
            </Explain>
        {:else if line && (otherParty !== null || viaCorridor)}
            <!-- **The four parts fold behind one line**, closed at rest: what
                 nets, what negative debt pays, what the community covers and
                 what is an IOU, each a tap away before signing. While no node
                 answers they are what is expected, on the figures last read
                 and the pass, and the line says what that rests on. -->
            {#if !keyed && !offlineBuy}<ConfirmMark status={standing} />{/if}
            <Explain tone="plain" icon="receipt_long" summary={$_('payment.howPaid', { default: 'How this is paid' })}>
                <PaymentLine
                    {line}
                    direction="buy"
                    {sellerName}
                    buyerName={$_('community.you', { default: 'you' })}
                    horizon={coverHorizon}
                    titled={false}
                    stoodName={stood && !plan ? $memberName(stood.by) : ''}
                    expected={plan ? { coverUntil: plan.coverUntil } : null}
                />
            </Explain>
        {/if}

        <!-- **One disclosure for the term and the panel**, whose closed line
             says what they are: the day it falls due, and whether a panel is
             agreed. The defaults — the network's minimum term, no panel — are
             what an ordinary purchase wants. -->
        <div class="more-options">
            <Explain tone="plain" icon="tune" summary={optionsSummary}>
                <div class="options-body">
                    <div class="maturity-field">
                        <NumericInput
                            integer
                            style="width: 100%;"
                            min={minMaturity}
                            bind:value={maturityStr}
                            label={termInDays
                                ? $_('transactions.maturityDays', { values: { min: minMaturity }, default: `Due in (days, min ${minMaturity})` })
                                : $_('transactions.maturity', { values: { min: minMaturity }, default: `Due in (epochs, min ${minMaturity})` })}
                        />
                        {#if dueDate !== null && options.due === 'date'}
                            <span class="due-line">
                                {$_('transactions.dueIfSignedToday', {
                                    values: { date: dueDate },
                                    default: `Whatever it books falls due ${dueDate} if the seller signs it today.`,
                                })}
                            </span>
                        {/if}
                    </div>
                    <Explain
                        term="dueDate"
                        summary={$_('transactions.maturitySummary', {
                            values: { date: $epochDate(epoch) },
                            default: `What it books and is still unpaid after that day is marked a default automatically the next day; the part the community covered may first be carried over a term. Today is ${$epochDate(epoch)}.`,
                        })}
                    >
                        {$_('transactions.maturityDisclosure', {
                            default:
                                "Your standing stays consumed. As far as the community covered it, those who stood behind that part step in and hold your debt instead; an IOU left unpaid is the seller's loss. Either way, whatever you are paid later still pays it down.",
                        })}
                    </Explain>

                    {#if panelAllowed}
                    <FormField>
                        <Checkbox bind:checked={withArb} />
                        {#snippet label()}
                            <span>
                                {$_('transactions.arbToggle', { default: 'Agree on an arbitration panel (optional, immutable after)' })}
                            </span>
                        {/snippet}
                    </FormField>
                    {/if}
                    {#if withArb && panelAllowed}
                        <div class="arb-box">
                            <div class="arb-row">
                                <Textfield
                                    textarea
                                    label={$_('transactions.arbiters', { default: 'Arbiter addresses (one per line)' })}
                                    bind:value={arbAddresses}
                                    style="flex: 1; min-width: 0;"
                                />
                                <ScanIconButton
                                    label={$_('addressInput.scan', { default: 'Scan QR code' })}
                                    on:click={() => (scanningArbiter = true)}
                                />
                            </div>
                            <div class="form-row">
                                <NumericInput integer min={1} bind:value={arbQuorumStr} label={$_('transactions.arbQuorum', { default: 'Quorum' })} />
                                <NumericInput integer min={1} bind:value={arbWindowStr} label={$_('transactions.arbWindow', { default: 'Window (days from signing)' })} />
                                <NumericInput bind:value={arbCapStr} label={$_('transactions.arbCap', { default: 'Award ceiling (empty: the amount)' })} />
                            </div>
                            {#if arbCount > 0}
                                <p class="arb-few">
                                    {$_('transactions.arbDecidingFew', {
                                        values: { few: arbFew, count: arbCount },
                                        default: `If the others do not attest, ${arbFew} of ${arbCount} arbiters who agree decide the award.`,
                                    })}
                                </p>
                            {/if}
                            <Explain
                                summary={$_('transactions.arbSummary', {
                                    default: 'Your remedy if what you bought is not delivered — paid back to you by the seller.',
                                })}
                            >
                                {$_('transactions.arbExplainer', {
                                    default:
                                        "The window opens when the seller signs and should outlive the due date, so the panel can still judge the delivery once the debt falls due. When it closes, and only if at least the quorum attested, the median of every attestation is what the seller pays you back, up to the ceiling and never more than the amount: from the seller's negative debt first, then in negative debt the community covers as far as the seller's standing reaches, and as an IOU you hold for the rest. Nothing compels an arbiter to attest.",
                                })}
                            </Explain>
                        </div>
                    {/if}
                </div>
            </Explain>
        </div>

        <!-- Priced on the purchase `submit` sends. One the book may find free
             — a repayment, or one that books nothing and may only pay the
             seller's debts down — is priced on itself, since the node reads
             the same book to say so (`lib/buyform.ts::pricedOnBook`). -->
        <BondNotice
            plan={viaCorridor && me !== null
                ? tx.corridorSend({
                      sender: me,
                      partner: viaCorridor.partner,
                      beneficiary: keyBytes(viaCorridor.keyHex),
                      amount: 0,
                      maturityEpochs: saleTerm({ line, dust, chosen: minMaturity }),
                      route: viaCorridor.route,
                  })
                : tx.sale({
                      ...noticeParties,
                      amount: onBook ? amount : 0,
                      maturityEpochs: saleTerm({ line, dust, chosen: minMaturity }),
                      // A quote signs nothing; read as unnamed, were it ever sent.
                      sellerConfirmed: false,
                  })}
            repayment={repayment && !viaCorridor}
            onBook={onBook && !viaCorridor}
        />
        {#if unfundedNow}
            <p class="no-seat" role="alert">{rejectionMessage(UNFUNDED_CODE)}</p>
        {/if}
        {#if noSeat && seatBlock === 'headroom'}
            <p class="no-seat" role="alert">
                {$_('transactions.noSeatHeadroom', {
                    default: 'They have no account yet, and this purchase cannot open one today: opening one also sets a small part of your standing aside, and none of it is free yet. Selling pays down what you owe and frees it; until then, pay for this in cash.',
                })}
            </p>
        {:else if noSeat}
            <p class="no-seat" role="alert">
                {$_('transactions.noSeat', {
                    default: 'They have no account yet, and your standing can bring in no newcomer right now, so this purchase cannot open one. Pay for it in cash today, or try again once your standing has grown, or once a customer who owes you has standing.',
                })}
            </p>
        {:else if seatsSeller && !viaCorridor}
            <!-- The consent the seating carries (`Seat.stood`): signing this
                 purchase opens the seller's account and stands behind its
                 first purchase, which the ledger covers on this member's
                 standing. -->
            <p class="stands-behind">
                {$_('transactions.standsBehindSeller', {
                    default: "They have no account yet, so this purchase opens one, and you stand behind their first purchase, from anybody, up to this purchase's amount, for one term: if they do not pay it, you owe the community what it covered, and they then owe it to you.",
                })}
            </p>
        {/if}

        {#if !viaCorridor && otherParty !== null && !sellerConfirmed}
            <p class="no-seat" role="alert">
                {$_('transactions.sellerUnconfirmed', {
                    default: 'The validators have not named this seller: only the node you read from has. Scan their code, or try again in a moment.',
                })}
            </p>
        {/if}

        <SigningRow working={submitting}>
            <Button
                variant="raised"
                disabled={submitting || (viaCorridor ? unfundedNow : otherParty === null || noSeat || !sellerConfirmed)}
                onclick={submit}
            >
                <Label>
                    {viaCorridor
                        ? $_('corridor.pay', { default: 'Pay' })
                        : $_('transactions.record', { default: 'Record purchase' })}
                </Label>
            </Button>
            <Button variant="outlined" disabled={submitting} onclick={() => dispatch('close')}>
                <Label>{$_('common.cancel', { default: 'Cancel' })}</Label>
            </Button>
        </SigningRow>
    {/if}
</ActionPage>

{#if scanningArbiter}
    <QrScanner
        title={$_('addressInput.scan', { default: 'Scan QR code' })}
        on:scanned={onArbiterScanned}
        on:close={() => (scanningArbiter = false)}
    />
{/if}

<style>
    .offer-panel {
        display: flex;
        flex-direction: column;
        align-items: center;
        gap: 14px;
        text-align: center;
    }
    .offline-mark {
        margin: 0;
        display: inline-flex;
        align-items: center;
        gap: 6px;
        font-size: 0.9rem;
        color: #e65100;
    }
    .offline-mark .material-icons {
        font-size: 18px;
    }
    :global(.dark-theme) .offline-mark {
        color: #ffcc80;
    }
    /* One line when the column is wide enough, wrapping by whole fields when
       it is not. Flex bases rather than media queries: the form sits in a
       content column whose width has little to do with the viewport's (the
       drawer takes a bite out of it). */
    .form-grid {
        display: flex;
        flex-wrap: wrap;
        gap: 12px 18px;
        align-items: flex-start;
        width: 100%;
    }
    .cell {
        min-width: 0;
    }
    .cell-address {
        flex: 3 1 300px;
    }
    .cell-amount {
        flex: 1 1 140px;
        max-width: 220px;
    }
    /* On a phone the amount sits on its own line, and that line is as wide as
       the address above it. */
    @media (max-width: 600px) {
        .cell-amount {
            flex-basis: 100%;
            max-width: none;
        }
    }
    .more-options {
        border-top: 1px dashed var(--mdc-theme-text-hint-on-background, #ccc);
        padding-top: 8px;
    }
    .options-body {
        display: flex;
        flex-direction: column;
        gap: 10px;
        padding-top: 6px;
    }
    .maturity-field {
        display: flex;
        flex-direction: column;
        gap: 4px;
    }
    /* Capped only where the row is wide; on a phone it is as wide as the
       fields above it. */
    @media (min-width: 601px) {
        .maturity-field {
            max-width: 280px;
        }
    }
    .due-line {
        font-size: 0.8rem;
        color: var(--mdc-theme-text-secondary-on-surface, #666);
        line-height: 1.35;
    }
    /* The arbitration panel's three numbers: same idea, all equal, and each
       wide enough for its whole label — one to a line on a phone. */
    .form-row {
        display: grid;
        grid-template-columns: repeat(auto-fit, minmax(min(100%, 280px), 1fr));
        gap: 12px 18px;
        align-items: start;
    }
    .arb-row {
        display: flex;
        align-items: flex-end;
        gap: 2px;
    }
    .arb-box {
        border: 1px dashed var(--mdc-theme-text-hint-on-background, #ccc);
        border-radius: 8px;
        padding: 12px;
        display: flex;
        flex-direction: column;
        gap: 10px;
    }
    .arb-few {
        margin: 0;
        font-size: 0.9rem;
        opacity: 0.8;
    }
    .rule {
        margin: 6px 0 0;
        font-size: 0.85rem;
        line-height: 1.4;
    }
    .no-seat {
        margin: 0;
        font-size: 0.9rem;
        color: #d32f2f;
    }
    :global(.dark-theme) .no-seat {
        color: #e57373;
    }
    .stands-behind {
        margin: 0;
        font-size: 0.9rem;
    }
</style>
