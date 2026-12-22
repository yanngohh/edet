<script lang="ts">
    /**
     * The wallet's acceptance rule (My Wallet → FAB): two thresholds over the
     * advisory risk score. What the community covers whole is signed without
     * you up to the first and waits for you above it, never declined; what
     * would leave you an IOU waits for you, and is declined from the second.
     */
    import { _ } from 'svelte-i18n';
    import { createEventDispatcher } from 'svelte';
    import Button, { Label } from '@smui/button';
    import Checkbox from '@smui/checkbox';
    import Dialog, { Title, Content, Actions } from '@smui/dialog';
    import FormField from '@smui/form-field';
    import Slider from '../../components/AppSlider.svelte';

    import ActionPage from '../../components/ActionPage.svelte';
    import AddressInput from '../../components/AddressInput.svelte';
    import MemberChip from '../../components/MemberChip.svelte';
    import { formatNumber } from '../../common/functions';
    import ReauthDialog from '../../components/ReauthDialog.svelte';
    import { currentActorId } from '../../lib/actors';
    import { policyEdited, pricingEdited, savePolicy } from '../../lib/guarded';
    import type { TrustedMember } from '../../lib/policy';
    import Explain from '../../components/Explain.svelte';
    import Fold from '../../components/Fold.svelte';
    import NumericInput from '../../common/NumericInput.svelte';
    import { parseNumber } from '../../common/functions';
    import { acceptancePolicy, DEFAULT_POLICY, DEFAULT_TERMS, normalizePolicy, termCeiling } from '../../lib/policy';
    import { backgroundArmed, needsBatteryExemption, openBatteryOptimisationSettings } from '../../lib/background';
    import { subjectivePricing } from '../../lib/pricing';
    import { networkView, paramsView } from '../../lib/node';
    import { epochIsDay } from '../../lib/epoch';
    import { riskK } from '../../lib/risk';

    const dispatch = createEventDispatcher<{ close: void }>();

    /**
     * **Writing the rule asks a fresh proof** (`lib/reauth.ts`): with it on,
     * this device signs credit in the member's name while the vault is open.
     * The act spends the proof itself (`guarded.ts::savePolicy`); a rule left
     * as it was asks nothing, and a cancelled proof saves nothing at all,
     * the member's own K included.
     */
    let reauth: ReauthDialog;

    const STEP = 0.01;
    /** The personal-K slider's step, and the width of "no rule". */
    const K_STEP = 0.05;
    /** Its ceiling. `Params::safe_range(RiskK)` is (0.25, 5.0); a member's own
     *  reading need not stay inside a range governance set for the community,
     *  but there is no sense past the point where every account reads risky. */
    const K_MAX = 5;

    let auto = $acceptancePolicy.auto;
    let background = $acceptancePolicy.background;
    /**
     * The one-time battery briefing, shown between saving the switch on and the
     * OS screen where the exemption is granted.
     *
     * **A redirect with no sentence in front of it is a member dropped into a
     * settings screen they did not ask for**, with no idea which of its
     * controls they came for. So the instruction comes first and the redirect
     * is what its button does. It fires only where there is such a screen
     * (Android), only on the transition from off to on — turning the mode on
     * is when the member is deciding about it, and every later save would be
     * nagging — and only while the exemption has NOT already been granted
     * (`needsBatteryExemption`), because a prompt for something already done
     * is one people learn to dismiss unread.
     */
    let askBattery = false;
    let accept = $acceptancePolicy.accept;
    let reject = $acceptancePolicy.reject;
    // NumericInput is the app's one numeric control and it binds text —
    // parsed locale-aware on save, exactly like the amounts everywhere else.
    let maxAmountStr = String($acceptancePolicy.maxAmount);
    /**
     * **The longest term the rule signs**, from one of the chain's terms to
     * the cover horizon, three terms until the member types their own
     * (`policy.ts::termCeiling`). Shown as the figure in force, so the field
     * opens on the number the rule reads; a value left at the default is
     * saved as the default, which goes on following the chain's term.
     */
    $: chainTerm = $paramsView?.min_maturity_epochs ?? $networkView?.min_maturity_epochs;
    $: horizon = $networkView?.cover_horizon_epochs ?? $paramsView?.cover_horizon_epochs;
    $: defaultTerm = termCeiling({ maxTermEpochs: null }, chainTerm, horizon);
    $: termInDays = epochIsDay($networkView);
    let maxTermStr = $acceptancePolicy.maxTermEpochs === null ? '' : String($acceptancePolicy.maxTermEpochs);
    $: if (maxTermStr === '' && defaultTerm !== null) maxTermStr = String(defaultTerm);
    $: termMin = chainTerm ?? 1;
    $: termMax = horizon ?? undefined;
    /**
     * **The most accepted offline from one buyer**, a figure the member types
     * themselves, for every buyer; empty, the default, is none
     * (`policy.ts::AcceptancePolicy.offlineMax`). Not tied to the rule's
     * switch: it bounds what the member signs by hand while no node answers.
     */
    let offlineMaxStr = $acceptancePolicy.offlineMax === null ? '' : String($acceptancePolicy.offlineMax);
    // The people signed on their name: a copy the form edits and `save`
    // writes whole, like every other field of the rule.
    let trusted: TrustedMember[] = $acceptancePolicy.trusted.map((t) => ({ ...t }));
    let trustMember: number | null = null;
    let trustAmountStr = '';
    $: me = $currentActorId;

    function addTrusted() {
        if (trustMember === null) return;
        const maxAmount = parseNumber(trustAmountStr);
        if (!(maxAmount > 0)) return;
        trusted = [...trusted.filter((t) => t.member !== trustMember), { member: trustMember, maxAmount }];
        trustMember = null;
        trustAmountStr = '';
    }

    function dropTrusted(member: number) {
        trusted = trusted.filter((t) => t.member !== member);
    }

    // The member's own K, in place of the governed one. The slider's default
    // position IS the governed value, and the reading beside it says so — a
    // dial whose zero is somebody else's number has to show that number.
    $: governedK = riskK($paramsView);
    let personalK: number | null = $subjectivePricing.personalK;
    $: kValue = personalK ?? governedK;

    // Turning the rule off turns this off with it, on screen and not only on
    // save: a box left visibly ticked while disabled reads as "still on", and
    // `save` stores `auto && background` — so the tick would be claiming
    // something the next save contradicts.
    $: if (!auto) background = false;

    // MDC's range slider needs the thumbs apart.
    $: if (reject < accept + STEP) reject = Math.min(1, accept + STEP);

    $: acceptPct = Math.round(accept * 100);
    $: rejectPct = Math.round(reject * 100);

    async function save() {
        const wasBackground = $acceptancePolicy.background;
        const maxAmount = parseNumber(maxAmountStr);
        // Held inside one term and the horizon; the default's own figure is
        // saved as the default, so it keeps following the chain's term.
        const typedTerm = Math.round(Number(maxTermStr));
        const maxTermEpochs =
            Number.isFinite(typedTerm) && typedTerm > 0
                ? (() => {
                      const held = termCeiling({ maxTermEpochs: typedTerm }, chainTerm, horizon) ?? typedTerm;
                      return held === defaultTerm ? null : held;
                  })()
                : null;
        const typedOffline = offlineMaxStr.trim() === '' ? NaN : parseNumber(offlineMaxStr);
        const offlineMax = Number.isFinite(typedOffline) && typedOffline >= 0 ? typedOffline : null;
        const rule = {
            auto,
            // No meaning without the rule itself, and a stored `true` under a
            // rule that is off would arm the moment the rule came back on —
            // which is not what the member last decided.
            background: auto && background,
            accept,
            reject,
            maxAmount: Number.isFinite(maxAmount) ? Math.max(0, maxAmount) : 0,
            maxTermEpochs,
            trusted,
            offlineMax,
        };
        // Within a step of the governed value is "no rule", not "the same rule
        // written down": a stored personal K would go on meaning the old
        // number after governance moved it.
        const mine = Math.abs(kValue - governedK) < K_STEP / 2 ? null : kValue;
        const pricing = { ...$subjectivePricing, personalK: mine };
        // The rule and the member's own K are one Save and one proof: a lower
        // K reads every account as safer, which widens what is signed.
        if ((policyEdited(rule) || pricingEdited(pricing)) && !(await reauth.ask('policy'))) return;
        savePolicy(rule, pricing);
        // The rule is SAVED either way: the briefing is about the platform
        // around it, not about whether the member meant to turn it on.
        if (auto && background && !wasBackground && (await needsBatteryExemption())) {
            askBattery = true;
            return;
        }
        dispatch('close');
    }

    function openBattery() {
        askBattery = false;
        void openBatteryOptimisationSettings();
        dispatch('close');
    }

    function restoreDefaults() {
        const d = normalizePolicy(DEFAULT_POLICY);
        auto = d.auto;
        background = d.background;
        accept = d.accept;
        reject = d.reject;
        maxAmountStr = String(d.maxAmount);
        maxTermStr = defaultTerm === null ? '' : String(defaultTerm);
        offlineMaxStr = '';
        personalK = null;
        trusted = [];
    }
</script>

<ActionPage icon="tune" title={$_('acceptance.title', { default: 'Acceptance rule' })} on:close={() => dispatch('close')}>
    <Explain term="acceptanceRule" summary={$_('acceptance.summary', { default: 'Set the rule once instead of judging every purchase.' })}>
        {$_('acceptance.intro', {
            default:
                'Every purchase you sell into needs your signature. One the community covers whole pays you at once, and if the buyer does not pay, the community bears it, not you: the app signs it for you when the buyer’s score from the ledger is at or below your first threshold, keeps it for you above it, and never declines it. One that would leave you an IOU — the part the buyer’s capacity does not cover — is yours to judge: the app keeps it for you, and declines it when the score is at or above your second threshold.',
        })}
    </Explain>

    <div class="settings-section section">
        <span class="setting-label">{$_('acceptance.autoTitle', { default: 'Automatic decisions' })}</span>
        <FormField>
            <Checkbox bind:checked={auto} />
            {#snippet label()}
                <span>{$_('acceptance.autoLabel', { default: 'Decide incoming requests automatically' })}</span>
            {/snippet}
        </FormField>
        <Explain
            tone="notice"
            summary={$_('acceptance.scopeSummary', { default: 'It decides purchases you sell into, and signs a creditor’s purchase that only pays down what you owe them.' })}
        >
            {$_('acceptance.scopeNote', {
                default:
                    'A request the ledger would reject is never signed, and neither is one due past the cover horizon — it would be uncovered whatever the buyer’s capacity — or later than the limit you set below, nor one from a buyer carrying an open default. People you sign on their name are signed within their amount either way. A creditor\'s purchase from you with no due date, for no more than you owe them, is signed too: it can only pay down your debt. Key rotations, guardian changes, arbitration and governance always wait for you, whatever they score. Before it acts, the app asks every node of your network, and acts only on figures that validators holding more than a third of the voting power signed.',
            })}
        </Explain>

        <FormField>
            <Checkbox bind:checked={background} disabled={!auto} />
            {#snippet label()}
                <span class:off={!auto}>
                    {$_('acceptance.backgroundLabel', { default: 'Keep deciding while the app is in the background' })}
                </span>
            {/snippet}
        </FormField>
        <Explain
            tone="notice"
            summary={$_('acceptance.backgroundSummary', {
                default: 'The rule works while the app is behind something else, not once it is closed.',
            })}
        >
            {$_('acceptance.backgroundNote', {
                default:
                    'The rule signs on this device, so it decides for as long as this app is running. With this on, closing the window hides it instead, and a phone keeps a notice in your shade while edet works. A phone left unplugged and still, with the screen off, may slow edet’s checks, so a decision there can take longer; some phones also stop apps in the background unless their battery use is set to unrestricted.',
            })}
        </Explain>
        <Explain
            tone="notice"
            summary={$_('acceptance.deviceSummary', { default: 'The rule and the signing key live on this device.' })}
        >
            {$_('acceptance.deviceNote', {
                default:
                    'Requests are decided while the app is running, in front or in the background. Nothing can sign in your name once it is closed.',
            })}
        </Explain>
        <!-- What the SAVED rule is actually doing, which is not always what it
             asked for: a desktop with no system tray and a phone that refused the
             service both leave this device deciding only while the app is in
             front, and a member who is not told that believes otherwise. -->
        {#if $acceptancePolicy.background && !$backgroundArmed}
            <p class="note warn">
                {$_('acceptance.backgroundUnavailable', {
                    default: 'This device could not keep the rule running in the background.',
                })}
            </p>
        {/if}
    </div>

    <div class="settings-section section" class:off={!auto}>
        <span class="setting-label">{$_('acceptance.bandTitle', { default: 'Thresholds' })}</span>
        <div class="band-legend">
            <span class="legend safe">
                <i class="material-icons" aria-hidden="true">verified_user</i>
                {$_('acceptance.safe', { default: 'Signed for you' })}
                <b>{$_('acceptance.safeWhen', { values: { accept: acceptPct }, default: `covered whole, at ${acceptPct}% or less` })}</b>
            </span>
            <span class="legend manual">
                <i class="material-icons" aria-hidden="true">visibility</i>
                {$_('acceptance.manual', { default: 'Waits for you' })}
                <b>{$_('acceptance.manualWhen', { values: { accept: acceptPct, reject: rejectPct }, default: `covered above ${acceptPct}%, an IOU under ${rejectPct}%` })}</b>
            </span>
            <span class="legend unsafe">
                <i class="material-icons" aria-hidden="true">warning</i>
                {$_('acceptance.unsafe', { default: 'Declined for you' })}
                <b>{$_('acceptance.unsafeWhen', { values: { reject: rejectPct }, default: `an IOU at ${rejectPct}% or more` })}</b>
            </span>
        </div>

        <div
            class="band-bar"
            role="img"
            aria-label={$_('acceptance.bandBar', {
                values: { accept: acceptPct, reject: rejectPct },
                default: `A purchase covered whole is signed up to ${acceptPct}% risk and waits for you above it; an IOU waits for you under ${rejectPct}% and is declined from ${rejectPct}%`,
            })}
        >
            <div class="seg safe" style={`width: ${acceptPct}%`}></div>
            <div class="seg manual" style={`width: ${rejectPct - acceptPct}%`}></div>
            <div class="seg unsafe" style={`width: ${100 - rejectPct}%`}></div>
        </div>

        <Slider range bind:start={accept} bind:end={reject} min={0} max={1} step={STEP} disabled={!auto} />

        <div class="threshold-row">
            <span>{$_('acceptance.acceptThreshold', { default: 'Sign a covered purchase at or below' })} <b>{acceptPct}%</b></span>
            <span>{$_('acceptance.rejectThreshold', { default: 'Decline an IOU at or above' })} <b>{rejectPct}%</b></span>
        </div>
    </div>

    <div class="settings-section section">
        <span class="setting-label">{$_('acceptance.limitsTitle', { default: 'Limits' })}</span>
        <NumericInput
            bind:value={maxAmountStr}
            disabled={!auto}
            label={$_('acceptance.maxAmount', { default: 'Never sign more than' })}
        />
        <Explain
            tone="notice"
            summary={$_('acceptance.maxAmountSummary', { default: 'Anything above this waits for you, however it is covered.' })}
        >
            {$_('acceptance.maxAmountNote', {
                default:
                    'Cover says who bears a default, not how much one request signs away in your name. Leave it at 0 and every purchase you sell into waits for you.',
            })}
        </Explain>
        <!-- **The seller's lever on time**: the longest term the rule signs. A
             longer one is left for the member, never declined. -->
        <NumericInput
            integer
            min={termMin}
            bind:value={maxTermStr}
            disabled={!auto}
            label={termInDays
                ? $_('acceptance.maxTermDays', { default: 'Signed for you when due within (days)' })
                : $_('acceptance.maxTermEpochs', { default: 'Signed for you when due within (epochs)' })}
        />
        <Explain
            term="dueDate"
            tone="notice"
            summary={$_('acceptance.maxTermSummary', {
                default: 'A request due later waits for you, however it is covered.',
            })}
        >
            {$_('acceptance.maxTermNote', {
                values: { terms: DEFAULT_TERMS, min: termMin, max: termMax ?? '—' },
                default: `The buyer chooses the due date, and what the community covers pays you at once whatever it is. But a distant due date locks the community's cover until then, so the rule signs one due within ${DEFAULT_TERMS} of the community's terms unless you choose otherwise, from ${termMin} to ${termMax ?? '—'}, and leaves a later one for you to read.`,
            })}
        </Explain>
        <!-- **What one buyer's purchases signed while no node answers may come
             to**, where the member wants a ceiling on them at all. Read when
             they sign, rule on or off. -->
        <NumericInput
            bind:value={offlineMaxStr}
            label={$_('acceptance.offlineMax', { default: 'Accept from one buyer while offline, at most' })}
        />
        <Explain
            term="iou"
            tone="notice"
            summary={$_('acceptance.offlineMaxSummary', {
                default: 'While no node answers, one buyer’s purchases waiting on this device stay within this. Left empty, there is no ceiling.',
            })}
        >
            {$_('acceptance.offlineMaxNote', {
                default: "While no node answers, the community covers a purchase you sign as far as the buyer's pass reaches, if it reaches the ledger within the pass's cover window; the rest is an IOU you hold alone, and the card shows how it is expected to be paid before you sign. Left empty, nothing here limits what you sign while no node answers; a figure you set applies to every buyer.",
            })}
        </Explain>
    </div>

    <div class="settings-section section">
        <span class="setting-label">
            {$_('acceptance.personalK', { default: 'How much standing you want to see' })}
        </span>
        <Slider bind:value={kValue} min={K_STEP} max={K_MAX} step={K_STEP} />
        <Explain
            term="risk"
            tone="notice"
            summary={$_('acceptance.personalKSummary', { default: "Your own reading of the community's one scale." })}
        >
            {$_('acceptance.personalKNote', {
                default:
                    'Move it right to want more standing on somebody before the app signs a covered purchase of theirs for you, or keeps an IOU of theirs for you instead of declining it; left to want less. Leave it where it starts and you are using the community’s number.',
            })}
        </Explain>
        <p class="note">
            {$_('acceptance.personalKCurrent', {
                values: { mine: kValue.toFixed(2), community: governedK.toFixed(2) },
                default: `Yours: ${kValue.toFixed(2)}. The community’s: ${governedK.toFixed(2)}.`,
            })}
        </p>
    </div>

    <!-- **The people signed on their name are part of the rule**, folded
         like every other section a page carries more than one of: closed
         while the list is empty, open once it names somebody. -->
    <div class="settings-section section" class:off={!auto}>
        <Fold
            heading
            title={trusted.length > 0
                ? $_('acceptance.trustedTitleCount', {
                      values: { count: trusted.length },
                      default: `People signed on their name · ${trusted.length}`,
                  })
                : $_('acceptance.trustedTitle', { default: 'People signed on their name' })}
            open={trusted.length > 0}
        >
            <Explain
                tone="notice"
                summary={$_('acceptance.trustedSummary', {
                    default: 'A regular whose purchases you sign whatever they score, while what they owe you stays within an amount.',
                })}
            >
                {$_('acceptance.trustedNote', {
                    default:
                        'Somebody with no standing scores as a stranger for as long as nobody has staked them — even a customer you have known for years. Name them here and their purchases are signed for you as long as everything they owe you, the new purchase included, stays within the amount and they are not in default. The ledger still refuses what it would refuse, and nothing that would make you the debtor is ever signed.',
                })}
            </Explain>
            {#each trusted as t (t.member)}
                <div class="trusted-row">
                    <MemberChip memberId={t.member} size={20} />
                    <span class="trusted-amount">
                        {$_('acceptance.trustedUpTo', { values: { amount: formatNumber(t.maxAmount) }, default: `while owing you at most ${formatNumber(t.maxAmount)}` })}
                    </span>
                    <Button variant="outlined" disabled={!auto} onclick={() => dropTrusted(t.member)}>
                        <Label>{$_('common.remove', { default: 'Remove' })}</Label>
                    </Button>
                </div>
            {/each}
            <div class="form-stack">
                <AddressInput
                    bind:value={trustMember}
                    label={$_('acceptance.trustedAddress', { default: "Their address" })}
                    exclude={[...(me === null ? [] : [me]), ...trusted.map((t) => t.member)]}
                />
                <NumericInput bind:value={trustAmountStr} label={$_('acceptance.trustedAmount', { default: 'Owing you at most' })} />
                <div class="button-stack">
                <Button variant="outlined" disabled={!auto || trustMember === null} onclick={addTrusted}>
                    <Label>{$_('acceptance.trustedAdd', { default: 'Add' })}</Label>
                </Button>
                </div>
            </div>
        </Fold>
    </div>

    <div class="button-stack">
        <Button variant="raised" onclick={() => void save()}><Label>{$_('common.save', { default: 'Save' })}</Label></Button>
        <Button variant="outlined" onclick={() => dispatch('close')}>
            <Label>{$_('common.cancel', { default: 'Cancel' })}</Label>
        </Button>
        <Button variant="outlined" onclick={restoreDefaults}>
            <Label>{$_('acceptance.reset', { default: 'Restore defaults' })}</Label>
        </Button>
    </div>
</ActionPage>

<ReauthDialog bind:this={reauth} />

<Dialog bind:open={askBattery} aria-labelledby="battery-title" aria-describedby="battery-body">
    <Title id="battery-title">{$_('acceptance.batteryTitle', { default: 'One setting is Android’s, not ours' })}</Title>
    <Content id="battery-body">
        {$_('acceptance.batteryBody', {
            default:
                'Some phones stop apps running in the background to save battery, and edet cannot exempt itself. On the next screen, allow edet to run in the background — set its battery use to unrestricted. Even then, a phone left unplugged and still with the screen off may slow edet’s checks, so a decision can take longer.',
        })}
    </Content>
    <Actions>
        <Button onclick={() => { askBattery = false; dispatch('close'); }}>
            <Label>{$_('acceptance.batteryLater', { default: 'Not now' })}</Label>
        </Button>
        <Button variant="raised" onclick={openBattery}>
            <Label>{$_('acceptance.batteryOpen', { default: 'Open battery settings' })}</Label>
        </Button>
    </Actions>
</Dialog>

<style>
    /* The label beside a disabled box, dimmed with it: MDC dims the control
       and leaves the text at full contrast, which reads as an active choice. */
    .off {
        opacity: 0.55;
    }
    .note.warn {
        color: #c62828;
    }
    :global(.dark-theme) .note.warn {
        color: #ef9a9a;
    }
    /* Each part of the rule is a card of settings (`.settings-section`,
       global), titled as Settings titles its cards. */
    .section {
        display: flex;
        flex-direction: column;
        gap: 12px;
    }
    .setting-label {
        font-weight: 600;
        color: var(--mdc-theme-primary);
        font-size: 1.1rem;
    }
    .band-legend {
        display: flex;
        gap: 16px;
        flex-wrap: wrap;
        font-size: 0.85rem;
    }
    .legend {
        display: inline-flex;
        align-items: center;
        gap: 6px;
    }
    .legend i {
        font-size: 18px;
    }
    .legend b {
        font-variant-numeric: tabular-nums;
    }
    .legend.safe { color: #2e7d32; }
    /* Darker than the amber of the band itself: this is text on white. */
    .legend.manual { color: #8d6e00; }
    .legend.unsafe { color: #c62828; }
    :global(.dark-theme) .legend.safe { color: #81c784; }
    :global(.dark-theme) .legend.manual { color: #ffe082; }
    :global(.dark-theme) .legend.unsafe { color: #ef9a9a; }
    .band-bar {
        display: flex;
        height: 14px;
        border-radius: 999px;
        overflow: hidden;
        background: var(--mdc-theme-text-hint-on-background, rgba(0, 0, 0, 0.08));
    }
    .seg {
        height: 100%;
        transition: width 120ms ease;
    }
    .seg.safe { background: #43a047; }
    .seg.manual { background: #fbc02d; }
    .seg.unsafe { background: #e53935; }
    .threshold-row {
        display: flex;
        gap: 24px;
        flex-wrap: wrap;
        font-size: 0.9rem;
        color: var(--mdc-theme-text-secondary-on-surface, #666);
    }
    .threshold-row b {
        font-variant-numeric: tabular-nums;
        color: var(--mdc-theme-on-surface);
    }
    .trusted-row {
        display: flex;
        align-items: center;
        gap: 12px;
        flex-wrap: wrap;
    }
    .trusted-amount {
        font-size: 0.9rem;
        color: var(--mdc-theme-text-secondary-on-surface, #666);
    }
    .note {
        margin: 0;
        font-size: 0.82rem;
        line-height: 1.45;
        color: var(--mdc-theme-text-secondary-on-surface, #888);
    }
</style>
