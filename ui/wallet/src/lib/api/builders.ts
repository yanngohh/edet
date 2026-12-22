/**
 * One builder per transaction kind, and the proposal kinds a governance proposal carries.
 */

import { asKey, asMember, type Key, type Party } from "./party";
import type { TxPlan } from "./signing";
import type { ArbTermsView, ContractView } from "./views";

// ------------------------------------------------------------- builders ----
// One builder per Tx kind: the JSON matches the node's serde encoding of
// `edet_state::Tx`, and `signers` matches apply/helpers.rs's require_signed calls.
// Every builder but the trade names members (`asMember`); a `Sale` takes
// parties, because either side of a trade may be a key with no account yet and
// that trade is what seats it.


export const tx = {
    /**
     * **A purchase: the one trade.** The buyer pays the seller `amount` at
     * once, in the ledger's order (`crates/state/src/sale/`): what the
     * seller owes the buyer by IOU nets first, then the buyer's balance, then
     * cover, as far as the community covers them — the buyer's debt to the
     * COMMUNITY grows, falling due in `maturityEpochs` — and past that an IOU
     * the seller holds on the buyer, due on the same date. What the seller
     * receives pays down what the seller owes, to anybody, and the rest is its
     * balance.
     *
     * Either side may be a `Party::Key`, which is how a newcomer's first trade
     * seats their account. The term matters only where the sale books
     * something; a sale that books nothing goes out with none
     * (`buyform.ts::saleTerm`). Consented arbitration terms, when present, are
     * pinned on the row and are the buyer's remedy for non-delivery.
     *
     * **The plan says whether the validators named the seller** (the lookup
     * that found them, `resolve.ts::Lookup`): `send` signs a purchase only for
     * `true`, and a plan built without the answer reads `false`.
     */
    sale(p: {
        seller: Party;
        buyer: Party;
        amount: number;
        maturityEpochs: number;
        arb?: ArbTermsView | null;
        /** Required, so a builder that has not asked who the seller is does not compile. */
        sellerConfirmed: boolean;
    }): TxPlan {
        return {
            tx: {
                Sale: {
                    seller: p.seller,
                    buyer: p.buyer,
                    amount: p.amount,
                    maturity_epochs: p.maturityEpochs,
                    arb: p.arb ?? null,
                },
            },
            signers: [p.seller, p.buyer],
            sellerConfirmed: p.sellerConfirmed === true,
        };
    },
    /**
     * **A payment to another community**, through the corridor to `partner`:
     * the sender buys from the corridor row, naming the key the partner is to
     * pay. FUNDED ONLY: what the row owes the sender by IOU nets, then the
     * sender's balance, then the cover its standing carries at this term, and
     * whatever is left is refused (`ET-COR-002`), never an IOU the row holds.
     * `route` names the chains past the partner the payment goes on to, the
     * beneficiary paid on the last (`corridor.ts::planRoute`); empty for the
     * partner's own member. Signed by the sender alone; the corridor side is
     * the chain's.
     */
    corridorSend(p: { sender: number; partner: string; beneficiary: Key; amount: number; maturityEpochs: number; route: string[] }): TxPlan {
        return {
            tx: {
                CorridorSend: {
                    sender: p.sender,
                    partner: p.partner,
                    beneficiary: p.beneficiary,
                    amount: p.amount,
                    maturity_epochs: p.maturityEpochs,
                    route: [...p.route],
                },
            },
            signers: [asMember(p.sender)],
        };
    },
    /**
     * **Move an IOU's due date later**, signed by its debtor AND its creditor
     * (`apply::extend`): either may start it, and the other signs from the
     * pending pool like any bilateral request. The ledger takes only a live
     * row that owes the community nothing, to a date later than the current
     * one and within `MAX_HORIZON_EPOCHS` of today (`lib/extend.ts`).
     *
     * `newMaturityEpoch` is an ABSOLUTE epoch, not a term. A row whose parties
     * the node did not name cannot be extended: the plan must name both.
     */
    extend(c: ContractView, newMaturityEpoch: number): TxPlan {
        if (typeof c.debtor !== "number" || typeof c.creditor !== "number") {
            throw new Error("an extension names both parties of the contract");
        }
        return {
            tx: { Extend: { contract: c.id, new_maturity_epoch: newMaturityEpoch } },
            signers: [asMember(c.debtor), asMember(c.creditor)],
        };
    },
    markExpired(c: ContractView): TxPlan {
        // Permissionless default crank. The epoch sweep marks every default
        // first, so a submitted one is refused.
        return { tx: { MarkExpired: { contract: c.id } }, signers: [] };
    },
    arbAttest(c: ContractView, arbiter: number, amount: number): TxPlan {
        return { tx: { ArbAttest: { contract: c.id, arbiter, amount } }, signers: [asMember(arbiter)] };
    },

    // Membership and seed members
    /**
     * Lower or leave the seed member role — an accepted liability rather than
     * a rank or a privilege (§Standing, §Adoption).
     *
     * It cannot RAISE a declaration at any capacity: a seed is a promise
     * from outside the community, and standing the community itself conferred
     * cannot stand in for one. Seeds rise through a ceremony — genesis, or
     * a seed amendment carried through governance (§Governance). LOWERING is
     * floored at the flow already committed through them (§Stability): the
     * debt did not shrink because the seed member changed their mind. `seed:
     * 0` from a seed member carrying nothing leaves the role.
     */
    declareSeed(member: number, seed: number): TxPlan {
        return { tx: { DeclareSeed: { member, seed } }, signers: [asMember(member)] };
    },
    /**
     * Register, rotate or retire the key this member's VALIDATOR signs
     * consensus with — never one of their member keys, and never able to sign
     * a transaction (`Member.consensus_key`). `null` retires it, which the
     * ledger refuses while the member still holds voting power
     * (`ET-VAL-004`); a key already claimed anywhere is `ET-VAL-005`.
     *
     * **`proof` is the key's own signature** over the chain and this member's
     * address, which the operator's node prints (`malachite keygen --prove`):
     * a key is registered only by the party that holds it (`ET-ADM-006`). A
     * retirement carries zeros.
     */
    setConsensusKey(member: number, key: Key | null, proof: Key | null): TxPlan {
        return {
            tx: { SetConsensusKey: { member, key, proof: key === null ? Array(64).fill(0) : (proof ?? []) } },
            signers: [asMember(member)],
        };
    },
    /** The permissionless forfeiture crank for a member in sustained exhaustion.
     *  The epoch sweep forfeits first, so a submitted one is refused unless the
     *  member has placed a bond since. */
    forfeitBonds(member: number): TxPlan {
        return { tx: { ForfeitBonds: { member } }, signers: [] };
    },
    /** **Leaving, in two acts** (`apply::exit`): the first asks to leave and
     *  dates it `EXIT_DELAY_EPOCHS` ahead; the second, once that day has come,
     *  leaves. The same transaction both times: the ledger tells them apart. */
    exit(member: number): TxPlan {
        return { tx: { Exit: { member } }, signers: [asMember(member)] };
    },
    /** **Calls off an exit asked for and not yet taken** (`apply::stay`). Bonded. */
    stay(member: number): TxPlan {
        return { tx: { Stay: { member } }, signers: [asMember(member)] };
    },

    // Guardians / key rotation
    registerGuardians(p: { member: number; guardians: number[]; threshold: number; vetoWindowEpochs: number }): TxPlan {
        return {
            tx: {
                RegisterGuardians: {
                    member: p.member,
                    guardians: p.guardians,
                    threshold: p.threshold,
                    veto_window_epochs: p.vetoWindowEpochs,
                },
            },
            signers: [asMember(p.member)],
        };
    },
    /**
     * **The guardians' threshold, and every key the rotation parks.** The new
     * device signs its own rotation (`ET-ROT-008`): a key a rotation names is
     * claimed from that moment, so nobody parks one they do not hold. Each new
     * key is a required party beside the guardians, a slot that always signs
     * whatever the threshold, and `minSigs` counts it.
     */
    rotateRequest(member: number, newKeys: Key[], guardians: number[], threshold: number): TxPlan {
        return {
            tx: { RotateRequest: { member, new_keys: newKeys } },
            signers: [...guardians.map(asMember), ...newKeys.map(asKey)],
            minSigs: Math.max(1, Math.min(threshold, guardians.length)) + newKeys.length,
        };
    },
    rotateVeto(member: number): TxPlan {
        return { tx: { RotateVeto: { member } }, signers: [asMember(member)] };
    },
    rotateFinalize(member: number): TxPlan {
        return { tx: { RotateFinalize: { member } }, signers: [] };
    },

    // Support: the share of the supporter's proceeds each beneficiary takes
    // (`lib/support.ts::listingEntries` builds the entries).
    listBeneficiaries(supporter: number, entries: [number, number][]): TxPlan {
        return { tx: { ListBeneficiaries: { supporter, entries } }, signers: [asMember(supporter)] };
    },

    // Governance. `kind` uses serde's external tagging of ProposalKind.
    propose(author: number, kind: Record<string, unknown>): TxPlan {
        return { tx: { Propose: { author, kind } }, signers: [asMember(author)] };
    },
    assent(member: number, proposal: number): TxPlan {
        return { tx: { Assent: { member, proposal } }, signers: [asMember(member)] };
    },
    /** The author takes back a proposal that is still open. */
    withdraw(author: number, proposal: number): TxPlan {
        return { tx: { Withdraw: { author, proposal } }, signers: [asMember(author)] };
    },
};

export const proposalKinds = {
    paramChange(key: string, value: number) {
        return { ParamChange: { key, value } };
    },
    redenominate(num: number, den: number) {
        return { Redenominate: { num, den } };
    },
    suspend(member: number) {
        return { Suspend: { member } };
    },
    unsuspend(member: number) {
        return { Unsuspend: { member } };
    },
    validatorPower(member: number, power: number) {
        return { ValidatorPower: { member, power } };
    },
    // A seed amendment names no beneficiary: it is the AUTHOR's own external
    // commitment, endorsed by the community (the paper's §Governance). A seed is a
    // standing consent to inherit debts, so one that named somebody else would
    // volunteer a member as a seed member — which is why there is no member
    // argument here to pass by mistake.
    seedAmendment(amount: number) {
        return { SeedAmendment: { amount } };
    },
    // The corridor votes. A partner set is `[consensus key, power]` pairs
    // sorted by key, as `GET /network/validators` serves it; a partner unit is
    // its `v_base` in its own minor units, as `GET /corridor/unit` serves it.
    // `forwarding` is the dial the vote leaves on: whether this community
    // forwards onward to the partner.
    openCorridor(partnerChainId: string, partnerSet: [Key, number][], partnerHeight: number, partnerUnit: number, forwarding: boolean) {
        return {
            OpenCorridor: {
                partner_chain_id: partnerChainId,
                partner_set: partnerSet,
                partner_height: partnerHeight,
                partner_unit: partnerUnit,
                forwarding,
            },
        };
    },
    closeCorridor(partnerChainId: string) {
        return { CloseCorridor: { partner_chain_id: partnerChainId } };
    },
    repointCorridor(
        partnerChainId: string,
        newChainId: string,
        partnerSet: [Key, number][],
        partnerHeight: number,
        partnerUnit: number,
        forwarding: boolean,
    ) {
        return {
            RepointCorridor: {
                partner_chain_id: partnerChainId,
                new_chain_id: newChainId,
                partner_set: partnerSet,
                partner_height: partnerHeight,
                partner_unit: partnerUnit,
                forwarding,
            },
        };
    },
    /** A corridor's rate: this ledger's minor units per one of the partner's, times 10^9. */
    corridorRate(partnerChainId: string, ratePpb: number) {
        return { CorridorRate: { partner_chain_id: partnerChainId, rate_ppb: ratePpb } };
    },
    /** Whether this community forwards onward to a partner: a switch at more than the half, on an open corridor. */
    corridorForwards(partnerChainId: string, forwarding: boolean) {
        return { CorridorForwards: { partner_chain_id: partnerChainId, forwarding } };
    },
};
