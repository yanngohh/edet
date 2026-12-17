import { beforeEach, describe, expect, it } from 'vitest';
import { get } from 'svelte/store';

import {
    addressOf,
    amountsSealed,
    contractRounded,
    debtFigure,
    formatAmount,
    formatDebt,
    memberName,
    othersRounded,
    shortAddress,
} from '../display';
import { formatNumber } from '../../common/functions';
import { updateSetting } from '../../common/localizationSettings';
import { nameChain, nicknamesByChain, setNickname } from '../names';
import { membersList, myMember, paramsView } from '../node';
import type { MemberSummary, ParamsView } from '../api';

const member = (id: number, address: string): MemberSummary => ({
    id,
    address,
    keys: ['aa'.repeat(32)],
    status: 'active',
    capacity: 0,
    debt: 0,
    balance: 0,
    open_default: 0,
    d_in: 0,
    d_out: 0,
});

const ADDR = '0x1a2b3c4d5e6f708192a3b4c5d6e7f80912345678';

beforeEach(() => {
    window.localStorage.clear();
    nicknamesByChain.set({});
    nameChain.set('edet-test');
    membersList.set([member(0, ADDR)]);
    paramsView.set(null);
});

describe('shortAddress', () => {
    it('compacts long addresses and passes null through', () => {
        expect(shortAddress(ADDR)).toBe('0x1a2b3c…5678');
        expect(shortAddress(null)).toBeNull();
        expect(shortAddress('0xshort')).toBe('0xshort');
    });
});

describe('addressOf', () => {
    it('resolves a member id to its ledger address', () => {
        expect(get(addressOf)(0)).toBe(ADDR);
        expect(get(addressOf)(99)).toBeNull();
    });
});

const paramsWithSeal = (value: number): ParamsView => ({
    governed: [{ key: 'SealAmounts', value, min: 0, max: 1, last_amend_epoch: null }],
    v_base: 0,
    dust: 0.01,
    epoch_secs: 60,
    epoch_offset_secs: 600,
    min_maturity_epochs: 1,
    cover_horizon_epochs: 365,
    lapse_epochs: 30,
    fade_epochs: 60,
    direct_after_own_epochs: 10,
    gov_cooldown_epochs: 1,
    last_redenom_epoch: null,
});

describe('amountsSealed', () => {
    it('is false before the governed SealAmounts param crosses 0.5', () => {
        paramsView.set(paramsWithSeal(0.4));
        expect(get(amountsSealed)).toBe(false);
        paramsView.set(null);
        expect(get(amountsSealed)).toBe(false);
    });

    it('is true once SealAmounts is armed (>= 0.5)', () => {
        paramsView.set(paramsWithSeal(0.5));
        expect(get(amountsSealed)).toBe(true);
        paramsView.set(paramsWithSeal(1));
        expect(get(amountsSealed)).toBe(true);
    });
});

/**
 * **Sealing is per viewer.** The node rounds up only what the viewer is not
 * entitled to see exactly: a member's own row and the contracts they are
 * party to are exact, and a validator reads everything exactly. Marking a
 * member's own capacity "≈" told them their exact figure was a guess.
 */
describe('what is rounded for this viewer', () => {
    it('is nothing while the policy is off', () => {
        paramsView.set(paramsWithSeal(0));
        myMember.set(null);
        expect(get(othersRounded)).toBe(false);
        expect(contractRounded({ debtor: 5, creditor: 6 }, 1, get(othersRounded))).toBe(false);
    });

    it("is other members' figures for a member who is not a validator", () => {
        paramsView.set(paramsWithSeal(1));
        myMember.set({ id: 1, is_validator: false } as any);
        expect(get(othersRounded)).toBe(true);
    });

    it('is nothing for a validator, who is served every figure exactly', () => {
        paramsView.set(paramsWithSeal(1));
        myMember.set({ id: 1, is_validator: true } as any);
        expect(get(othersRounded)).toBe(false);
    });

    it('is never a contract the viewer is party to', () => {
        expect(contractRounded({ debtor: 1, creditor: 6 }, 1, true)).toBe(false);
        expect(contractRounded({ debtor: 5, creditor: 1 }, 1, true)).toBe(false);
        expect(contractRounded({ debtor: 5, creditor: 6 }, 1, true)).toBe(true);
        // A non-party is told nothing about who the parties are.
        expect(contractRounded({}, 1, true)).toBe(true);
        expect(contractRounded({ debtor: 5, creditor: 6 }, null, true)).toBe(true);
    });
});

describe('formatAmount', () => {
    const fmt = (n: number) => n.toFixed(2);

    it('marks the value as approximate only when sealed', () => {
        expect(formatAmount(fmt, 30, false)).toBe('30.00');
        expect(formatAmount(fmt, 30, true)).toBe('≈ 30.00');
    });
});

/**
 * **A member's debt is ONE signed figure, `debt − balance`**: the wallet
 * labels it "Debt", so a member who owes 80 reads 80.00 and one the community
 * owes 120 reads -120.00 — a negative debt. The ledger never holds both, so
 * the figure is the debt itself or the balance negated — and sealing keeps
 * that shape, since the node rounds each UP and a zero stays zero.
 */
describe('debtFigure', () => {
    beforeEach(() => updateSetting('numberFormat', 'dot-comma'));

    it('is the debt for a member who owes, the balance negated for one the community owes', () => {
        expect(debtFigure(80, 0)).toBe(80);
        expect(debtFigure(0, 120)).toBe(-120);
        expect(debtFigure(0, 0)).toBe(0);
        expect(Object.is(debtFigure(0, 0), -0)).toBe(false);
        // Exactly the amount, at every size the wire carries.
        expect(debtFigure(0.07, 0)).toBe(0.07);
        expect(debtFigure(0, 1234.56)).toBe(-1234.56);
        expect(debtFigure(2 ** 40, 0)).toBe(2 ** 40);
    });

    it('is the exact net if a view ever broke the invariant, never an f64 artefact', () => {
        // Nothing the ledger serves holds both; a view that did still reads
        // as debt − balance, and 0.1 − 0.3 is not -0.19999999999999998.
        expect(debtFigure(0.1, 0.3)).toBe(-0.2);
        expect(debtFigure(80, 50)).toBe(30);
    });

    it('renders a negative debt with a leading minus, in both number formats', () => {
        expect(formatDebt(formatNumber, 80, 0, false)).toBe('80.00');
        expect(formatDebt(formatNumber, 0, 120, false)).toBe('-120.00');
        expect(formatDebt(formatNumber, 0, 1234.5, false)).toBe('-1,234.50');
        expect(formatDebt(formatNumber, 0, 0, false)).toBe('0.00');
        updateSetting('numberFormat', 'comma-dot');
        expect(formatDebt(formatNumber, 0, 1234.5, false)).toBe('-1.234,50');
        expect(formatDebt(formatNumber, 1234.5, 0, false)).toBe('1.234,50');
    });

    it("keeps another member's sealed figure marked, and it is still the rounded debt or the rounded balance negated", () => {
        // A debt of 80 is served as 128 to a viewer not entitled to it, and
        // the zero balance beside it as 0: the row reads a bound on the size.
        expect(formatDebt(formatNumber, 128, 0, true)).toBe('≈ 128.00');
        expect(formatDebt(formatNumber, 0, 256, true)).toBe('≈ -256.00');
        expect(formatDebt(formatNumber, 0, 0, true)).toBe('≈ 0.00');
    });
});

describe('memberName', () => {
    it('prefers nickname, then short address, then #id', () => {
        expect(get(memberName)(0)).toBe('0x1a2b3c…5678');
        setNickname(0, 'Ada');
        expect(get(memberName)(0)).toBe('Ada');
        // Unknown member (not on the ledger / list not loaded): #id fallback.
        expect(get(memberName)(99)).toBe('#99');
    });
});
