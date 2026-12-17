/**
 * **Support is directed proceeds**: a supporter names members and the SHARE of
 * what its sales bring in that goes to each (`Tx::ListBeneficiaries`,
 * `sale::split`).
 *
 * What a sale brings in pays the supporter's own debts falling due within
 * `NetworkView.direct_after_own_epochs` first; each beneficiary then takes its
 * share of the rest to pay down what it owes, earliest due first, and never
 * more: what a beneficiary does not owe stays with the supporter
 * (`sale::split`). So a member who owes nothing takes nothing until it borrows
 * again, and a circle carries a project by paying down what it bought on its
 * own credit. The supporter's payment is a payment like any other, so it
 * stakes the beneficiary it pays down.
 *
 * The listing is the supporter's alone. Being paid cannot hurt anybody, so no
 * beneficiary approves it, and nothing caps it by a stake.
 *
 * This module is the one place the wallet states the ledger's rules for a
 * listing, so the editor refuses what the ledger would refuse and says why:
 * each share in (0, 1], the shares summing to at most one, never the supporter
 * itself, at most `MAX_BENEFICIARIES` of them (`apply::list_beneficiaries`,
 * `ET-CAS-001`, `ET-CAS-003`).
 */

/** `apply::list_beneficiaries`'s bound on one listing (`ET-CAS-003`). */
export const MAX_BENEFICIARIES = 64;

/** Why a listing would be refused, in the order the ledger asks. */
export type ShareProblem =
    /** More entries than one listing may hold (`ET-CAS-003`). */
    | 'too-many'
    /** A share names the supporter itself (`ET-CAS-001`): what is not shared
     *  already pays the supporter's own debts and stays with it. */
    | 'self'
    /** A share that is not a fraction in (0, 1] (`ET-CAS-001`). */
    | 'bad-share'
    /** The shares sum to more than one (`ET-CAS-001`). */
    | 'over';

/**
 * **Would the ledger take this listing?** `null` when it would, else the first
 * reason it would not. The sum is taken the way the ledger takes it: per
 * member, in ascending id, in `f64` — the order `BTreeMap::values().sum()`
 * walks — so a listing this passes is one every replica sums to at most one.
 */
export function shareProblem(entries: readonly (readonly [number, number])[], supporter: number): ShareProblem | null {
    if (entries.length > MAX_BENEFICIARIES) return 'too-many';
    const byMember = new Map<number, number>();
    for (const [member, share] of entries) {
        if (member === supporter) return 'self';
        if (!Number.isFinite(share) || share <= 0 || share > 1) return 'bad-share';
        byMember.set(member, (byMember.get(member) ?? 0) + share);
    }
    return ledgerSum(byMember) > 1 ? 'over' : null;
}

/** The ledger's sum of a listing: per member, ascending id, in `f64`. */
function ledgerSum(byMember: Map<number, number>): number {
    let sum = 0;
    for (const id of [...byMember.keys()].sort((a, b) => a - b)) sum += byMember.get(id)!;
    return sum;
}

/**
 * **The entries a listing is sent as**, from the editor's rows: every member
 * but the supporter, with a share above `floor`, in ascending id. The rows
 * carry the supporter's own row too — what nobody else takes stays with the
 * supporter, and the editor shows it as a share like the others — but the
 * ledger refuses a share naming the supporter, so it is never sent.
 *
 * Rounded shares summing to exactly one can sum to a hair above it in `f64`;
 * the largest share gives up that hair, never a unit anybody can see, so a
 * listing that gives everything away is not refused for its rounding.
 */
export function listingEntries(
    rows: readonly { member: number; share: number }[],
    supporter: number,
    floor = 0,
): [number, number][] {
    const out: [number, number][] = rows
        .filter((r) => r.member !== supporter && Number.isFinite(r.share) && r.share > floor)
        .map((r): [number, number] => [r.member, Math.min(1, r.share)])
        .sort((a, b) => a[0] - b[0]);
    for (let guard = 0; guard < 8 && out.length > 0; guard++) {
        const sum = ledgerSum(new Map(out));
        if (sum <= 1) break;
        let largest = 0;
        for (let i = 1; i < out.length; i++) if (out[i][1] > out[largest][1]) largest = i;
        out[largest] = [out[largest][0], out[largest][1] - (sum - 1) - Number.EPSILON];
    }
    return out;
}

/** What the supporter keeps of a sale's proceeds once every share is taken,
 *  as a fraction: one less the shares, never below zero. */
export function keptShare(entries: readonly (readonly [number, number])[]): number {
    const given = entries.reduce((s, [, share]) => s + (Number.isFinite(share) && share > 0 ? share : 0), 0);
    return Math.max(0, 1 - given);
}
