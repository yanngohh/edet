<script lang="ts">
  /**
   * Final onboarding step: a plain-language explainer of the debt/credit
   * model, shown once after the guided tour and before the wizard closes.
   *
   * The five load-bearing facts, explicit up front:
   *   1. Buying pays the seller at once: balance, the community's cover,
   *      and past that an IOU the seller chooses to take.
   *   2. Selling, to anybody, pays down what you owe.
   *   3. Unpaid debt defaults after its maturity.
   *   4. Capacity is earned standing — the backing others have staked on you,
   *      not a limit anybody grants and not one you can raise alone.
   *   5. Negative debt keeps its value, at the community's risk: a slice
   *      each day over a term is lent to a seed member's share of a covered
   *      default left unpaid past its date, from the reserve, then seed
   *      members' balances, then the parts of every balance past their
   *      window, then every balance in proportion, and the seed member pays
   *      it back as it sells; otherwise it keeps its value, unless a listing
   *      runs it down into the beneficiaries' debts.
   *
   * And the one figure the wallet shows for all of it: the debt, above zero
   * what you owe, below zero a negative debt the community owes you.
   */
  import { _ } from 'svelte-i18n';
  import Button, { Label } from '@smui/button';

  import { networkView } from '../../lib/node';
  import { fadeDays } from '../../lib/lapse';
  import { advance, markEconomicsSeen } from '../../common/onboardingStore';
  import { lsSet } from '../../common/safeStorage';

  $: minMaturity = $networkView?.min_maturity_epochs ?? 30;
  // The genesis window — three terms of the kernel's default — only until
  // `/network` has answered: a part created now carries a window this many
  // epochs long (`lib/lapse.ts`), a span the community governs. A listing
  // runs the part down by its end; the levy takes a part past its window before it takes any balance in proportion.
  $: fade = $networkView?.fade_epochs ?? 90;
  $: windowDays = fadeDays(fade, $networkView) ?? fade;

  function onContinue() {
    // Persist "seen" so a returning user on this device isn't shown the
    // explainer again, mirroring the tour's `edet-tour-seen` flag.
    lsSet('edet-economics-seen', '1');
    markEconomicsSeen();
    // **A step advances; only the sequencer decides what is next.** This one
    // ended the wizard outright while it happened to be last, and truncated
    // the whole sequence the moment it stopped being — no key step, no tour.
    // `advance()` reaches `complete` when nothing is outstanding, and that
    // unmounts the overlay just the same.
    advance();
  }
</script>

<div class="step">
  <h2 class="step-title">
    {$_('onboarding.economicsIntro.title', { default: 'How buying and selling works' })}
  </h2>
  <p class="step-body">
    {$_('onboarding.economicsIntro.intro', {
      default:
        'Nobody issues a negative debt on edet: it is what a member was paid for what they sold, and the community covers purchases its members cannot pay yet. Your wallet shows one figure, your debt: above zero it is what you owe — the community, or a seller — and below zero the community owes you, a negative debt you spend with any member. Here is what that means for you.',
    })}
  </p>

  <ul class="points">
    <li class="point">
      <span class="point-icon material-icons" aria-hidden="true">shopping_cart</span>
      <div class="point-text">
        <span class="point-title">
          {$_('onboarding.economicsIntro.point1Title', { default: 'Buying pays the seller at once' })}
        </span>
        <span class="point-body">
          {$_('onboarding.economicsIntro.point1Body', {
            default:
              'You pay from your negative debt first. What it does not pay, the community covers as far as your capacity reaches — a debt you owe the community, not the seller. Past that the seller may take an IOU on you: their own risk, and their decision.',
          })}
        </span>
      </div>
    </li>
    <li class="point">
      <span class="point-icon material-icons" aria-hidden="true">storefront</span>
      <div class="point-text">
        <span class="point-title">
          {$_('onboarding.economicsIntro.point2Title', { default: 'Selling pays what you owe' })}
        </span>
        <span class="point-body">
          {$_('onboarding.economicsIntro.point2Body', {
            default:
              'Whatever you are paid for a sale, to anybody, pays down your debts first, earliest due first; only the rest becomes your negative debt. Nobody has to buy anything back from you.',
          })}
        </span>
      </div>
    </li>
    <li class="point">
      <span class="point-icon material-icons" aria-hidden="true">schedule</span>
      <div class="point-text">
        <span class="point-title">
          {$_('onboarding.economicsIntro.point3Title', { default: 'Unpaid debt defaults' })}
        </span>
        <span class="point-body">
          {$_('onboarding.economicsIntro.point3Body', {
            values: { epochs: minMaturity },
            default: `What a purchase books has a due date (at least ${minMaturity} days on). Still unpaid after it, it is marked a default automatically, except the part the community covered, which members' negative debt past its date may first carry over one more term. As far as the community covered it, those who stood behind that part step in and hold your debt instead, and your standing stays consumed until it is paid; an IOU left unpaid is the seller's loss alone. Members in the middle of the path that staked you lose nothing. Whatever you are paid later still pays it down, and paid in full it is cured.`,
          })}
        </span>
      </div>
    </li>
    <li class="point">
      <span class="point-icon material-icons" aria-hidden="true">balance</span>
      <div class="point-text">
        <span class="point-title">
          {$_('onboarding.economicsIntro.point4Title', { default: 'Your capacity comes from your standing' })}
        </span>
        <span class="point-body">
          {$_('onboarding.economicsIntro.point4Body', {
            default:
              'How much the community covers for you is not a bank limit and not a score: it comes from the standing members have staked on you, placed when a payment of theirs pays down what you owe. Nobody grants it, and you cannot raise it alone. A brand-new community starts with everyone at zero — the first purchases are IOUs their sellers hold, and paying them is what builds the standing for the next ones.',
          })}
        </span>
      </div>
    </li>
    <li class="point">
      <span class="point-icon material-icons" aria-hidden="true">hourglass_bottom</span>
      <div class="point-text">
        <span class="point-title">
          {$_('onboarding.economicsIntro.point5Title', { default: "Your negative debt keeps its value, at the community's risk" })}
        </span>
        <span class="point-body">
          {$_('onboarding.economicsIntro.point5Body', {
            values: { days: windowDays },
            default: `Each part has a date, set when it is created: ${windowDays} days on for a part created today. If the member that stood behind a covered default leaves its share unpaid past its date, the share is lent a slice each day over the term that follows: by the community's reserve first, then by seed members' negative debt, then by the parts of anyone's negative debt past their date, then by everyone's negative debt in proportion to what each holds that day. Negative debt bears, in proportion and for as long as it is held, the losses those who stood behind the defaults have not yet made good, and is given back as they sell. Otherwise, unless you list beneficiaries, nothing is taken from it day by day, however long you hold it; if you do, each part runs down into their debts to the community by its date, and what they do not owe stays with you.`,
          })}
        </span>
      </div>
    </li>
  </ul>

  <div class="guardian-cta" role="note">
    <span class="cta-icon material-icons" aria-hidden="true">shield</span>
    <div class="cta-text">
      <span class="cta-title">
        {$_('onboarding.economicsIntro.guardianCtaTitle', {
          default: 'Name your guardians before you need them',
        })}
      </span>
      <span class="cta-body">
        {$_('onboarding.economicsIntro.guardianCtaBody', {
          default:
            'Nominate guardians early (Settings → Guardians): trusted members who together can move your account to a new key if this device is ever lost. A rotation waits out a veto window during which your current key can block a theft. Guardians can only be nominated while you still control your key.',
        })}
      </span>
    </div>
  </div>

  <div class="button-stack">
    <Button variant="raised" onclick={onContinue}>
      <Label>{$_('onboarding.economicsIntro.continue', { default: 'Got it, continue' })}</Label>
    </Button>
  </div>
</div>

<style>
  .step {
    display: flex;
    flex-direction: column;
    gap: 18px;
    max-width: 640px;
    margin: 0 auto;
  }
  .step-title {
    margin: 0;
    color: var(--mdc-theme-primary);
  }
  .step-body {
    margin: 0;
    color: var(--mdc-theme-text-secondary-on-surface);
    line-height: 1.5;
  }
  .points {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 14px;
  }
  .point {
    display: flex;
    gap: 14px;
    align-items: flex-start;
    padding: 14px 16px;
    border-radius: 8px;
    border: 1px solid var(--mdc-theme-text-hint-on-background, rgba(0, 0, 0, 0.12));
    background: var(--mdc-theme-surface, #fff);
  }
  :global(.dark-theme) .point {
    background: #1e1e1e;
    border-color: rgba(255, 255, 255, 0.1);
  }
  .point-icon {
    font-size: 24px !important;
    color: var(--mdc-theme-primary);
    flex-shrink: 0;
  }
  .point-text {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .point-title {
    font-weight: 600;
    font-size: 1rem;
    color: var(--mdc-theme-on-surface);
  }
  .point-body {
    color: var(--mdc-theme-text-secondary-on-surface);
    line-height: 1.45;
    font-size: 0.95rem;
  }
  .guardian-cta {
    display: flex;
    gap: 14px;
    align-items: flex-start;
    padding: 14px 16px;
    border-radius: 8px;
    border: 1px solid rgba(46, 125, 50, 0.4);
    background: rgba(46, 125, 50, 0.06);
  }
  :global(.dark-theme) .guardian-cta {
    background: rgba(46, 125, 50, 0.12);
    border-color: rgba(46, 125, 50, 0.3);
  }
  .cta-icon {
    font-size: 24px !important;
    color: #2e7d32;
    flex-shrink: 0;
  }
  :global(.dark-theme) .cta-icon {
    color: #a5d6a7;
  }
  .cta-text {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .cta-title {
    font-weight: 600;
    font-size: 1rem;
    color: var(--mdc-theme-on-surface);
  }
  .cta-body {
    color: var(--mdc-theme-text-secondary-on-surface);
    line-height: 1.45;
    font-size: 0.95rem;
  }
</style>
