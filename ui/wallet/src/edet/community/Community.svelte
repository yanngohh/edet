<script lang="ts">
    import { _ } from 'svelte-i18n';
    import { get } from 'svelte/store';
    import Button, { Label } from '@smui/button';
    import Textfield from '@smui/textfield';
    import Fab from '@smui/fab';
    import { Icon } from '@smui/common';

    import AgentAvatar from '../../components/AgentAvatar.svelte';
    import MemberChip from '../../components/MemberChip.svelte';
    import Explain from '../../components/Explain.svelte';
    import ConfirmMark from '../../components/ConfirmMark.svelte';
    import { confirmMember, type Confirmation } from '../../lib/confirm';
    import NumericInput from '../../common/NumericInput.svelte';
    import { membersList, listTruncation, networkView, activeBase, refresh, contractsList, corridorsList, myMember, proposalsView } from '../../lib/node';
    import { governsFromDrawer, roleOf } from '../../lib/nav';
    import Governance from '../governance/Governance.svelte';
    import { dealingsWith, hasDealings } from '../../lib/dealings';
    import { currentActorId } from '../../lib/actors';
    import { nicknames, setNickname } from '../../lib/names';
    import { formatAmount, formatDebt, memberName, othersRounded, shortAddress } from '../../lib/display';
    import { epochDate, joinedAtGenesis } from '../../lib/epoch';
    import * as api from '../../lib/api';
    import { tx } from '../../lib/api';
    import { hexToBytes } from '../../lib/crypto';
    import { send } from '../../lib/submit';
    import { formatNumber, parseNumber } from '../../common/functions';
    import { errorStore } from '../../common/errorStore';
    import { MAX_ADJUSTMENT, withOffset, subjectivePricing } from '../../lib/pricing';
    import { pricingEdited, savePricing } from '../../lib/guarded';
    import ReauthDialog from '../../components/ReauthDialog.svelte';
    import AppSlider from '../../components/AppSlider.svelte';

    let busy = false;

    let expanded: number | null = null;
    let detail: api.MemberDetail | null = null;
    let renaming: number | null = null;
    let renameDraft = '';
    let rotating: number | null = null;
    let rotateKeyHex = '';
    /**
     * **"suspended" opens its word's meaning**, as a contract's pills open
     * theirs (`ContractCard`): the pill is a button, its sentence a `title` a
     * pointer hovers and a line a tap shows and hides. The sentence is the
     * glossary's definition, so the word is explained once. A button cannot
     * sit inside the row's own, so a suspended row carries its pill on a line
     * under it, in the name's column; the other statuses' pills stay labels.
     */
    let statusNoteOf: number | null = null;
    $: suspendedNote = $_('glossary.suspended.definition', {
        default: "Barred from buying by the seed members' vote until unsuspended. Sales pay down their debts; leaving gives the reserve their negative debt.",
    });

    $: me = $currentActorId;
    $: dust = $networkView?.dust ?? 0.01;
    // The ledger's own record, as counts: what the community has seen come
    // good and what stands unpaid. Read for trusting the ledger, not anybody.
    // **A default is said beside what it is out of**: the members in default
    // among the accounts, since one default is several contracts and a share
    // of it is no contract at all (`/network`'s `members_in_default`); and the
    // contracts paid beside those of them that came good after falling due: a
    // bare count of defaults read as the end of every debt that fell due, and
    // kept a whole town in cash. A node that serves no count of members in
    // default is shown no line, never a zero. **The accounts are the members
    // that have not left**, active and suspended: `/network` counts every row,
    // the exited among them (`members`), and the active ones
    // (`active_members`), and `/members` says each row's status, so the
    // suspended are counted off it.
    $: record = $networkView;
    $: suspended = $membersList.filter((m) => m.status === 'suspended').length;
    $: recordValues =
        record && typeof record.members_in_default === 'number' && typeof record.active_members === 'number'
            ? {
                  accounts: record.active_members + suspended,
                  inDefault: record.members_in_default,
                  paid: record.contracts_paid,
                  cured: record.contracts_cured ?? 0,
                  open: record.contracts_open,
              }
            : null;
    $: recordEmpty = !!recordValues && recordValues.paid + recordValues.open + recordValues.inDefault === 0;
    /**
     * **Governance, for a member who holds no vote**: neither a seed member
     * nor a validator (`lib/nav.ts`). The drawer lists it for those who vote;
     * everybody else finds the same proposals and constants here, folded,
     * with proposing open to them and no assent offered.
     */
    $: governanceHere = !governsFromDrawer(roleOf($myMember, dust));
    $: openProposals = ($proposalsView?.proposals ?? []).filter((p) => !p.enacted).length;
    /** The pieces of one member's dealings with me that are not zero. */
    function dealingParts(them: number): string[] {
        if (me === null) return [];
        const d = dealingsWith($contractsList, me, them);
        if (!hasDealings(d)) return [$_('community.dealingsNone', { default: 'You have never traded with them on edet.' })];
        const parts: string[] = [
            $_('community.dealingsContracts', { values: { n: d.contracts }, default: `${d.contracts} contracts between you` }),
        ];
        if (d.paidMe > 0) parts.push($_('community.dealingsPaidMe', { values: { n: d.paidMe }, default: `they paid ${d.paidMe} debts in full from trades with you` }));
        if (d.pastDueToMe > 0) parts.push($_('community.dealingsPastDue', { values: { n: d.pastDueToMe }, default: `past due on ${d.pastDueToMe} IOUs to you` }));
        if (d.owedToMeOpen > 0) parts.push($_('community.dealingsOwedToMe', { values: { n: d.owedToMeOpen }, default: `they owe you ${d.owedToMeOpen} open IOUs` }));
        if (d.iPaid > 0) parts.push($_('community.dealingsIPaid', { values: { n: d.iPaid }, default: `you paid ${d.iPaid} debts in full from trades with them` }));
        if (d.iOweOpen > 0) parts.push($_('community.dealingsIOwe', { values: { n: d.iOweOpen }, default: `you owe them ${d.iOweOpen} open IOUs` }));
        return parts;
    }

    async function toggleDetail(id: number) {
        if (expanded === id) {
            expanded = null;
            detail = null;
            return;
        }
        expanded = id;
        detail = null;
        try {
            const d = await api.memberDetail(get(activeBase), id);
            if (expanded === id) detail = (d as any).error ? null : d;
        } catch {
            detail = null;
        }
    }

    /**
     * Guardian recovery: request a key rotation for a member who lost
     * their device. They create a NEW recovery phrase on their new device
     * and hand you the derived public key, pasted here — recovery never
     * exposes their secret. When the guardian threshold is above one, the
     * request goes to the other guardians' Requests inbox for co-signing;
     * the rotation then waits out the veto window (the old key can block a
     * theft) before anyone can finalize it.
     */
    async function rotateKeys(id: number) {
        if (me === null || !detail?.guardian) return;
        let key: number[];
        try {
            const bytes = hexToBytes(rotateKeyHex.trim());
            if (bytes.length !== 32) throw new Error('bad length');
            key = Array.from(bytes);
        } catch {
            errorStore.pushError($_('community.badKey', { default: 'The public key must be 64 hex characters.' }));
            return;
        }
        busy = true;
        try {
            const ok = await send(
                tx.rotateRequest(id, [key], detail.guardian.guardians, detail.guardian.threshold),
            );
            if (ok) {
                rotating = null;
                rotateKeyHex = '';
                await refresh();
            }
        } finally {
            busy = false;
        }
    }

    function startRename(id: number) {
        renaming = id;
        renameDraft = $nicknames[id] ?? '';
    }

    function saveRename() {
        if (renaming === null) return;
        setNickname(renaming, renameDraft);
        renaming = null;
    }

    /** The offset as a sentence: "You read this member as 25% riskier", "…40% safer",
     *  or as the community does. No sign: "−40% safer" says less and more at once. */
    function priceLabel(offset: number): string {
        if (offset === 0) return $_('community.priceNone', { default: 'You read this member as the community does' });
        const pct = Math.round(Math.abs(offset) * 100);
        return offset > 0
            ? $_('community.priceWorse', { values: { pct }, default: `You read this member as ${pct}% riskier` })
            : $_('community.priceBetter', { values: { pct }, default: `You read this member as ${pct}% safer` });
    }

    /**
     * **Your own reading of a member asks a fresh proof**: a negative offset
     * lowers their score and moves their requests from held into signed by
     * this device, so it is written like the rule (`guarded.ts::savePricing`).
     * A cancelled proof leaves the stored reading, and the slider is drawn
     * again at it.
     */
    let reauth: ReauthDialog;
    let sliderEpoch = 0;
    async function price(member: number, offset: number) {
        const next = withOffset($subjectivePricing, member, offset);
        if (pricingEdited(next) && !(await reauth.ask('policy'))) {
            sliderEpoch += 1;
            return;
        }
        savePricing(next);
    }

    // **Whether the validators signed the row a member opened**
    // (`lib/confirm.ts`): its capacity, the debt and the balance its signed
    // figure is made of, and its open default. Asked for the
    // row opened, not for every row of the list — a question per row per
    // node would be the whole list read N times over.
    let rowConfirmation: Confirmation | null = null;
    $: {
        const row = expanded === null ? undefined : $membersList.find((m) => m.id === expanded);
        rowConfirmation = null;
        if (row) {
            const asked = row.id;
            void confirmMember('row', row.id, row).then((c) => {
                if (expanded === asked) rowConfirmation = c;
            });
        }
    }
</script>

<div class="main-container flex-column">
    <Explain term="capacity" summary={$_('community.summary', { default: 'Everyone on your community ledger.' })}>
        {$_('community.intro', {
            default:
                "Capacity is how much more the community will cover for each of them. It comes from standing, which is built when somebody's payment pays down a debt of theirs, so it starts at zero for everybody and nobody can grant it directly.",
        })}
    </Explain>

    {#if recordValues}
        <p class="record">
            {#if recordEmpty}
                {$_('community.recordNone', {
                    values: { accounts: recordValues.accounts },
                    default: `${recordValues.accounts} accounts · no contract through edet yet`,
                })}
            {:else if recordValues.paid === 1}
                {$_('community.recordOne', {
                    values: recordValues,
                    default: `${recordValues.accounts} accounts, ${recordValues.inDefault} of them in default · 1 contract paid through edet, ${recordValues.cured} late · ${recordValues.open} open`,
                })}
            {:else}
                {$_('community.record', {
                    values: recordValues,
                    default: `${recordValues.accounts} accounts, ${recordValues.inDefault} of them in default · ${recordValues.paid} contracts paid through edet, ${recordValues.cured} of them late · ${recordValues.open} open`,
                })}
            {/if}
        </p>
    {/if}

    {#if governanceHere}
        <div class="governance-fold">
            <Explain
                tone="plain"
                icon="how_to_vote"
                summary={$_('community.governanceSummary', {
                    values: { open: openProposals },
                    default: `Governance — open proposals: ${openProposals}`,
                })}
            >
                <Governance embedded />
            </Explain>
        </div>
    {/if}

    {#if $listTruncation['/members']}
        <p class="truncated">
            {$_('community.truncated', {
                values: { shown: $listTruncation['/members']?.shown, total: $listTruncation['/members']?.total },
                default: `This node sent ${$listTruncation['/members']?.shown} of ${$listTruncation['/members']?.total} members. Somebody missing from this list may still be on the ledger — look them up by their address.`,
            })}
        </p>
    {/if}

    <div class="member-list">
        {#each $membersList as m (m.id)}
            {@const rounded = $othersRounded && m.id !== me}
            <div class="member-row" class:me={m.id === me}>
                <button class="member-main" type="button" on:click={() => toggleDetail(m.id)} aria-expanded={expanded === m.id}>
                    <AgentAvatar memberId={m.id} size={36} />
                    <span class="member-name-block">
                        <span class="member-name">{$memberName(m.id)}{m.id === me ? ' · ' + $_('community.you', { default: 'you' }) : ''}</span>
                        {#if $nicknames[m.id] && m.address}
                            <span class="member-address">{shortAddress(m.address)}</span>
                        {/if}
                        {#if m.status !== 'suspended'}
                            <span class="pill status-{m.status}">{$_('members.status.' + m.status, { default: m.status })}</span>
                        {/if}
                    </span>
                    <!-- Another member's amounts are rounded UP to a power of two
                         for this viewer while `SealAmounts` is on (unless the
                         viewer is a validator), and marked "≈"; the viewer's
                         own row is exact. The debt is ONE signed figure, below
                         zero a negative debt the community owes the member
                         (`display.ts::debtFigure`), and sealed it is still the
                         rounded debt or the rounded balance negated.
                         `conferrable` is shown only where a
                         node serves it — the list rows do not, and a zero in
                         its place read as "may back nobody". -->
                    <span class="member-stats" title={rounded ? $_('contracts.sealedTitle', { default: 'Rounded up to conceal the exact figure — not the precise amount.' }) : undefined}>
                        <span class="stat"><span class="k">{$_('community.capacity', { default: 'capacity' })}</span> {m.capacity === undefined ? $_('community.capacityUnknown', { default: 'not yet known' }) : formatAmount(formatNumber, m.capacity, rounded)}</span>
                        <span class="stat"><span class="k">{$_('community.debt', { default: 'debt' })}</span> {formatDebt(formatNumber, m.debt, m.balance, rounded)}</span>
                        {#if m.conferrable !== undefined}
                            <span class="stat"><span class="k">{$_('community.confers', { default: 'stakes a share of' })}</span> {formatAmount(formatNumber, m.conferrable, rounded)}</span>
                        {/if}
                        {#if (m.seed ?? 0) > 0}
                            <span class="stat"><span class="k">{$_('community.seed', { default: 'seed' })}</span> {formatNumber(m.seed ?? 0)}</span>
                        {/if}
                        {#if (m.open_default ?? 0) > dust}
                            <span class="stat bad"><span class="k">{$_('community.default', { default: 'default' })}</span> {formatAmount(formatNumber, m.open_default ?? 0, rounded)}</span>
                        {/if}
                    </span>
                    <i class="material-icons expand-icon" aria-hidden="true">{expanded === m.id ? 'expand_less' : 'expand_more'}</i>
                </button>
                {#if m.status === 'suspended'}
                    <div class="member-status">
                        <button
                            type="button"
                            class="pill status-suspended"
                            title={suspendedNote}
                            aria-expanded={statusNoteOf === m.id}
                            on:click={() => (statusNoteOf = statusNoteOf === m.id ? null : m.id)}
                        >
                            {$_('members.status.suspended', { default: 'suspended' })}
                        </button>
                        {#if statusNoteOf === m.id}
                            <p class="pill-note">{suspendedNote}</p>
                        {/if}
                    </div>
                {/if}

                {#if expanded === m.id}
                    <div class="member-detail">
                        <ConfirmMark status={rowConfirmation} account />
                        {#if typeof m.corridor === 'string'}
                            {@const corridor = ($corridorsList ?? []).find((c) => c.partner === m.corridor)}
                            <!-- A corridor row is a community's position toward another
                                 community, never a person: it has no nickname to give,
                                 and its figures are public. -->
                            <p class="dealings">
                                {$_('corridor.rowNote', {
                                    values: { chain: m.corridor },
                                    default: `This community's position toward ${m.corridor}: the negative debt it holds and what it owes them. It is public to everyone.`,
                                })}
                                {#if corridor && corridor.sends_in_flight > 0}
                                    {$_('corridor.rowInFlight', {
                                        values: { n: corridor.sends_in_flight },
                                        default: `${corridor.sends_in_flight} payments to them wait on their answer.`,
                                    })}
                                {/if}
                            </p>
                        {:else if renaming === m.id}
                            <div class="form-stack">
                                <Textfield label={$_('community.rename', { default: 'Local display name' })} bind:value={renameDraft} />
                                <div class="button-stack">
                                <Button variant="outlined" onclick={saveRename}><Label>{$_('common.save', { default: 'Save' })}</Label></Button>
                                </div>
                            </div>
                        {:else}
                            <div class="button-stack">
                            <Button variant="outlined" onclick={() => startRename(m.id)}>
                                  <Label>{$_('community.renameBtn', { default: 'Rename locally' })}</Label>
                              </Button>
                            </div>
                        {/if}

                        {#if m.id !== me && typeof m.corridor !== 'string'}
                            <p class="dealings">
                                <span class="k">{$_('community.dealings', { default: 'Dealings with you' })}:</span>
                                {dealingParts(m.id).join(' · ')}
                            </p>
                        {/if}
                        {#if detail}
                            {#if typeof m.corridor !== 'string'}<code class="detail-address">{detail.address}</code>{/if}
                            <div class="detail-grid">
                                <span>{#if joinedAtGenesis(detail.joined_epoch)}{$_('community.founding', { default: 'A founding member' })}{:else}{$_('community.joined', { values: { date: $epochDate(detail.joined_epoch) }, default: `Joined ${$epochDate(detail.joined_epoch)}` })}{/if}</span>
                                <!-- Absent on a read the node answered anonymously: not known, never zero. -->
                                {#if detail.backers}<span>{$_('community.backedBy', { values: { n: detail.backers.length }, default: `Staked by ${detail.backers.length}` })}</span>{/if}
                                {#if detail.is_validator}<span>{$_('community.validator', { default: 'Charter validator' })}</span>{/if}
                            </div>
                            <!--
                                Who has actually put standing behind this
                                member. Not a sponsorship and not a vouch: an
                                edge appears when somebody carried this member's
                                debt and was repaid, so the list is a record of
                                settled trade rather than of anybody's opinion.
                                That is why it cannot be bought, and why
                                selling earns none of it.
                            -->
                            {#if detail.backers && detail.backers.length > 0}
                                <div class="sponsor-row">
                                    <span class="k">{$_('community.backers', { default: 'Staked by' })}:</span>
                                    {#each detail.backers as b}
                                        <MemberChip memberId={b.member} size={20} />
                                    {/each}
                                </div>
                            {/if}

                            <!--
                                What this member knows about that member and the
                                ledger does not. It moves the app's own score
                                for them and nothing else: it is never sent
                                anywhere, nobody else can read it, and it
                                cannot reach past the guards the acceptance
                                rule already applies.
                            -->
                            {#if m.id !== me}
                                <div class="price-row">
                                    {#key sliderEpoch}
                                        <AppSlider
                                            plain
                                            min={-MAX_ADJUSTMENT}
                                            max={MAX_ADJUSTMENT}
                                            step={0.05}
                                            value={$subjectivePricing.adjustments[m.id] ?? 0}
                                            on:SMUISliderChange={(e) => price(m.id, Number(e.detail.value))}
                                        />
                                    {/key}
                                    <span class="price-value">
                                        {priceLabel($subjectivePricing.adjustments[m.id] ?? 0)}
                                    </span>
                                </div>
                                <Explain
                                    summary={$_('community.priceSummary', {
                                        default: 'Your own reading of this member, kept on this device.',
                                    })}
                                >
                                    {$_('community.priceNote', {
                                        default:
                                            'The community scores them from what it has put behind them and what they owe. Move this to the right if you think worse of them than that, to the left if better. It changes only what your own wallet decides for you.',
                                    })}
                                </Explain>
                            {/if}

                            <div class="detail-actions">
                                {#if me !== null && m.id !== me && detail.guardian && detail.guardian.guardians.includes(me) && !detail.pending_rotation}
                                    {#if rotating === m.id}
                                        <div class="rotate-form">
                                            <Explain
                                                summary={$_('community.rotateSummary', {
                                                    default: 'Paste the public key from their NEW device.',
                                                })}
                                            >
                                                {$_('community.rotateBody', {
                                                    default:
                                                        'It must have been created there with a fresh recovery phrase. The new device signs the request too, from its own Requests: a key becomes the account\'s only if its holder agrees. If the guardian threshold is above one, the other guardians will find this in their Requests inbox to co-sign. The rotation waits out the veto window before it can be finalized.',
                                                })}
                                            </Explain>
                                            <div class="form-stack">
                                                <Textfield
                                                    label={$_('community.rotateKey', { default: 'New public key (64 hex chars)' })}
                                                    bind:value={rotateKeyHex}
                                                />
                                                <div class="button-stack">
                                                <Button variant="raised" disabled={busy || !rotateKeyHex.trim()} onclick={() => rotateKeys(m.id)}>
                                                    <Label>{$_('community.rotateConfirm', { default: 'Request rotation' })}</Label>
                                                </Button>
                                                <Button variant="outlined" onclick={() => { rotating = null; rotateKeyHex = ''; }}>
                                                    <Label>{$_('common.cancel', { default: 'Cancel' })}</Label>
                                                </Button>
                                                </div>
                                            </div>
                                        </div>
                                    {:else}
                                        <div class="button-stack">
                                        <Button variant="outlined" disabled={busy} onclick={() => { rotating = m.id; rotateKeyHex = ''; }}>
                                              <Label>{$_('community.rotate', { default: 'Move an account to a new key' })}</Label>
                                          </Button>
                                        </div>
                                    {/if}
                                {/if}
                            </div>
                        {:else}
                            <p class="intro">{$_('common.loading', { default: 'Loading…' })}</p>
                        {/if}
                    </div>
                {/if}
            </div>
        {/each}
    </div>
</div>

<ReauthDialog bind:this={reauth} />

<style>
    .governance-fold {
        border: 1px solid var(--mdc-theme-text-hint-on-background, rgba(0, 0, 0, 0.12));
        border-radius: 8px;
        padding: 8px 12px;
    }
    :global(.dark-theme) .governance-fold {
        border-color: rgba(255, 255, 255, 0.1);
    }
    .price-row {
        display: flex;
        align-items: center;
        gap: 12px;
        flex-wrap: wrap;
    }
    .price-value {
        font-size: 0.9rem;
        color: var(--mdc-theme-text-secondary-on-surface, #666);
        font-variant-numeric: tabular-nums;
    }
    .price-note {
        margin: 0;
        font-size: 0.85rem;
        line-height: 1.45;
        color: var(--mdc-theme-text-secondary-on-surface, #666);
    }
    .main-container {
        width: 100%;
        padding: 16px;
        box-sizing: border-box;
        gap: 14px;
        max-width: var(--edet-column);
    }
    .intro {
        margin: 0;
        color: var(--mdc-theme-text-secondary-on-surface, #666);
        line-height: 1.5;
    }
    .record {
        margin: 0;
        font-size: 0.9rem;
        color: var(--mdc-theme-text-secondary-on-surface, #666);
    }
    .dealings {
        margin: 0;
        font-size: 0.9rem;
    }
    .dealings .k {
        color: var(--mdc-theme-text-secondary-on-surface, #888);
    }
    .truncated {
        margin: 0;
        color: var(--mdc-theme-text-secondary-on-surface, #666);
        line-height: 1.5;
        font-style: italic;
    }
    .form-row {
        display: flex;
        gap: 14px;
        align-items: flex-end;
        flex-wrap: wrap;
    }
    .member-list {
        display: flex;
        flex-direction: column;
        gap: 8px;
    }
    .member-row {
        border: 1px solid var(--mdc-theme-text-hint-on-background, rgba(0, 0, 0, 0.12));
        border-radius: 8px;
        background: var(--mdc-theme-surface, #fff);
        overflow: hidden;
    }
    :global(.dark-theme) .member-row {
        background: #1e1e1e;
        border-color: rgba(255, 255, 255, 0.1);
    }
    .member-row.me {
        border-color: var(--mdc-theme-primary);
    }
    .member-main {
        width: 100%;
        display: flex;
        align-items: center;
        gap: 12px;
        padding: 10px 14px;
        background: none;
        border: none;
        font: inherit;
        color: var(--mdc-theme-on-surface);
        cursor: pointer;
        text-align: left;
    }
    .member-name-block {
        display: flex;
        flex-direction: column;
        gap: 3px;
        min-width: 120px;
    }
    .member-name {
        font-weight: 600;
    }
    .member-address {
        font-family: monospace;
        font-size: 0.75rem;
        color: var(--mdc-theme-text-secondary-on-surface, #888);
    }
    .member-stats {
        display: flex;
        gap: 16px;
        flex-wrap: wrap;
        margin-left: auto;
        font-size: 0.88rem;
    }
    .stat .k {
        color: var(--mdc-theme-text-secondary-on-surface, #888);
        font-size: 0.75rem;
        margin-right: 4px;
    }
    .stat.bad {
        color: #d32f2f;
    }
    .expand-icon {
        color: var(--mdc-theme-text-secondary-on-surface, #999);
    }
    .member-detail {
        border-top: 1px dashed var(--mdc-theme-text-hint-on-background, #ddd);
        padding: 12px 14px;
        display: flex;
        flex-direction: column;
        gap: 12px;
    }
    .detail-address {
        font-family: monospace;
        font-size: 0.78rem;
        color: var(--mdc-theme-text-secondary-on-surface, #888);
        overflow-wrap: anywhere;
    }
    .detail-grid {
        display: flex;
        gap: 18px;
        flex-wrap: wrap;
        font-size: 0.9rem;
        color: var(--mdc-theme-text-secondary-on-surface, #555);
    }
    .sponsor-row {
        display: flex;
        gap: 10px;
        align-items: center;
        flex-wrap: wrap;
        font-size: 0.9rem;
    }
    .sponsor-row .k {
        color: var(--mdc-theme-text-secondary-on-surface, #888);
    }
    .detail-actions {
        display: flex;
        gap: 12px;
        align-items: flex-end;
        flex-wrap: wrap;
    }
    .vouch-form {
        display: flex;
        gap: 8px;
        align-items: flex-end;
    }
    .rotate-form {
        display: flex;
        flex-direction: column;
        gap: 10px;
        width: 100%;
        border: 1px dashed var(--mdc-theme-text-hint-on-background, #ccc);
        border-radius: 8px;
        padding: 12px;
    }
    .pill {
        font-size: 0.72rem;
        padding: 1px 8px;
        border-radius: 999px;
        border: 1px solid currentColor;
        align-self: flex-start;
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
    /* Under the row's button, in the name's column: the row's padding, the
       36 px avatar and the 12 px gap beside it. */
    .member-status {
        display: flex;
        flex-direction: column;
        gap: 4px;
        padding: 0 14px 10px 62px;
    }
    .pill-note {
        margin: 0;
        font-size: 0.82rem;
        color: var(--mdc-theme-text-secondary-on-surface, #666);
    }
    .status-active { color: #2e7d32; }
    .status-suspended { color: #d32f2f; }
    .status-exited { color: #616161; }
    :global(.dark-theme) .status-active { color: #81c784; }
    :global(.dark-theme) .status-suspended { color: #e57373; }
</style>
