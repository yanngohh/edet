import { describe, expect, it } from 'vitest';

import { asKey, asMember, signPlanWithDigest, tx, proposalKinds, type ContractView } from '../api';
import { derivePublicKey, hexToBytes, verifyDigest } from '../crypto';

/** Arbitrary deterministic test secret for member `id`. */
const testSecret = (id: number): Uint8Array => new Uint8Array(32).fill((id + 10) & 0xff);

const contract = (over: Partial<ContractView> = {}): ContractView => ({
    id: 7,
    debtor: 2,
    creditor: 5,
    outstanding: 30,
    original: 30,
    status: 'active',
    maturity_epoch: 40,
    created_epoch: 10, accepted_epoch: 10,
    owed: 'purchase',
    community_part: 30,
    creditor_part: 0,
    in_kind: over.in_kind ?? over.creditor_part ?? 0,
    covered: true,
    uncovered: 0,
    arb: null,
    arb_attested: [],
    arb_awarded: false,
    ...over,
});

describe('tx builders', () => {
    /**
     * **A purchase is the one trade**, and it carries the panel itself: there
     * is no second transition for a trade with arbitration terms.
     */
    it('sale carries its arbitration terms, or null, in the wire shape', () => {
        const arb = { arbiters: [2, 5], quorum: 2, window_epochs: 60, award_cap: 40 };
        const plan = tx.sale({ seller: asMember(1), buyer: asMember(0), amount: 30, maturityEpochs: 30, arb, sellerConfirmed: true });
        expect(plan.tx).toEqual({
            Sale: { seller: { Member: 1 }, buyer: { Member: 0 }, amount: 30, maturity_epochs: 30, arb },
        });
        expect(plan.signers).toEqual([{ Member: 1 }, { Member: 0 }]);
    });

    /**
     * The validator's consensus key, registered or retired by the member's
     * own signature, in exactly the shape `tx-digest.test.ts` pins against the
     * ledger's encoding (`SetConsensusKey { member, key: Option<Key>, proof }`).
     * The proof is the key's own signature over the chain and the member's
     * address, which the operator's node prints: a retirement has no key to
     * prove and carries zeros.
     */
    it('setConsensusKey carries the key and its proof, is signed by the member alone, and null retires', () => {
        const key = Array(32).fill(199);
        const proof = Array.from({ length: 64 }, (_, i) => i);
        const plan = tx.setConsensusKey(7, key, proof);
        expect(plan.tx).toEqual({ SetConsensusKey: { member: 7, key, proof } });
        expect(plan.signers).toEqual([{ Member: 7 }]);
        expect(tx.setConsensusKey(7, null, null).tx).toEqual({
            SetConsensusKey: { member: 7, key: null, proof: Array(64).fill(0) },
        });
        // Whatever a caller passes beside a retirement, the encoding is zeros:
        // one act has one encoding.
        expect(tx.setConsensusKey(7, null, proof).tx).toEqual(tx.setConsensusKey(7, null, null).tx);
    });

    it('sale is co-signed by seller and buyer', () => {
        const plan = tx.sale({ seller: asMember(3), buyer: asMember(4), amount: 12.5, maturityEpochs: 30, sellerConfirmed: true });
        expect(plan.tx).toEqual({
            Sale: { seller: { Member: 3 }, buyer: { Member: 4 }, amount: 12.5, maturity_epochs: 30, arb: null },
        });
        expect(plan.signers).toEqual([{ Member: 3 }, { Member: 4 }]);
    });

    /**
     * **A trade may name a counterparty by KEY, and that is what creates their
     * account.** There is no create-account transaction to build any
     * more: the key travels in the transaction itself, its holder signs like
     * any other party, and the row appears with the trade. The wire shape is
     * serde's external tagging, which is why this pins the literal.
     */
    it('a trade can name a counterparty who has no account yet', () => {
        const key = derivePublicKey(testSecret(9));
        const plan = tx.sale({ seller: asMember(1), buyer: asKey(key), amount: 400, maturityEpochs: 30, sellerConfirmed: true });
        expect(plan.tx).toEqual({
            Sale: { seller: { Member: 1 }, buyer: { Key: key }, amount: 400, maturity_epochs: 30, arb: null },
        });
        expect(plan.signers).toEqual([{ Member: 1 }, { Key: key }]);
    });

    /**
     * **The builders are the alphabet the ledger runs**: no transition that
     * moves a debt onto somebody else, no approval of a supporter, no
     * separate booking beside the purchase. A wallet that still built one
     * would sign a transaction every node refuses at decode.
     */
    it('builds nothing the ledger does not run', () => {
        for (const gone of ['accept', 'transfer', 'approveSupporter', 'repay']) {
            expect((tx as Record<string, unknown>)[gone], gone).toBeUndefined();
        }
    });

    it('markExpired and rotateFinalize are permissionless', () => {
        expect(tx.markExpired(contract()).signers).toEqual([]);
        expect(tx.rotateFinalize(3).signers).toEqual([]);
    });

    it('rotateRequest requires the guardian threshold, not every guardian, and every new key', () => {
        const key = Array(32).fill(1);
        const plan = tx.rotateRequest(4, [key], [7, 8, 9], 2);
        // The new device signs its own rotation (`ET-ROT-008`): its key is a
        // required party beside the guardians, and counts in `minSigs`.
        expect(plan.signers).toEqual([asMember(7), asMember(8), asMember(9), asKey(key)]);
        expect(plan.minSigs).toBe(2 + 1);
        // Threshold is clamped to the guardian count.
        expect(tx.rotateRequest(4, [key], [7], 5).minSigs).toBe(1 + 1);
        // Every key the rotation parks signs.
        const two = tx.rotateRequest(4, [key, Array(32).fill(2)], [7, 8], 1);
        expect(two.signers.slice(2)).toEqual([asKey(key), asKey(Array(32).fill(2))]);
        expect(two.minSigs).toBe(1 + 2);
    });

    /**
     * **There is no create-account builder, and the alphabet no longer has the
     * transition.** One would be unbillable by construction, so it could
     * only ever be bounded by a ledger-wide per-epoch counter — a censorship
     * lever rather than a quota. A wallet that still offered it would build a
     * transaction every node refuses at decode.
     */
    it('has no account-creation builder at all', () => {
        expect((tx as Record<string, unknown>).openAccount).toBeUndefined();
    });

    it('arbAttest is signed by the arbiter alone', () => {
        const plan = tx.arbAttest(contract(), 8, 15);
        expect(plan.tx).toEqual({ ArbAttest: { contract: 7, arbiter: 8, amount: 15 } });
        expect(plan.signers).toEqual([asMember(8)]);
    });

    it('listBeneficiaries is signed by the supporter alone', () => {
        const plan = tx.listBeneficiaries(4, [[2, 0.25]]);
        expect(plan.tx).toEqual({ ListBeneficiaries: { supporter: 4, entries: [[2, 0.25]] } });
        expect(plan.signers).toEqual([asMember(4)]);
    });

    it('governance kinds use serde external tagging', () => {
        expect(proposalKinds.paramChange('XStar', 0.6)).toEqual({ ParamChange: { key: 'XStar', value: 0.6 } });
        expect(proposalKinds.validatorPower(2, 0)).toEqual({ ValidatorPower: { member: 2, power: 0 } });
    });
});

describe('signPlanWithDigest', () => {
    const digest = hexToBytes('ab'.repeat(32));
    const nonce = Array(16).fill(1);
    const notAfterEpoch = 30;

    it('signs with each unique signer and real ed25519 signatures', () => {
        const signed = signPlanWithDigest(
            { tx: { Exit: { member: 9 } }, signers: [asMember(1), asMember(1), asMember(2)] },
            digest,
            nonce,
            notAfterEpoch,
            (p) => testSecret(('Member' in p ? p.Member : 0) as number),
        );
        expect(signed.nonce).toEqual(nonce);
        expect(signed.not_after_epoch).toBe(notAfterEpoch);
        expect(signed.signers).toEqual([derivePublicKey(testSecret(1)), derivePublicKey(testSecret(2))]);
        expect(signed.signatures).toHaveLength(2);
        expect(verifyDigest(signed.signatures[0], digest, signed.signers[0])).toBe(true);
        expect(verifyDigest(signed.signatures[1], digest, signed.signers[1])).toBe(true);
        // Cross-check: signature 0 does not verify under signer 1's key.
        expect(verifyDigest(signed.signatures[0], digest, signed.signers[1])).toBe(false);
    });

    it('resolves secrets through the provided secretOf', () => {
        const custom = new Uint8Array(32).fill(77);
        const signed = signPlanWithDigest(
            { tx: { Exit: { member: 9 } }, signers: [asMember(3)] },
            digest,
            nonce,
            notAfterEpoch,
            () => custom,
        );
        expect(signed.signers).toEqual([derivePublicKey(custom)]);
        expect(verifyDigest(signed.signatures[0], digest, signed.signers[0])).toBe(true);
    });
});
