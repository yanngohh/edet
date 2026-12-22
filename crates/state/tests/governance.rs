//! Who governs, and why the measure is a share of the external seed.
//!
//! The assent weight was a cut — `capacity(assenters) + Σ seed the assenters
//! declared`, over the declared total — and it was capturable, and underneath
//! the capture it was measuring the wrong thing. Both are constructions here,
//! and both are the reason the weight is now a share of the EXTERNAL seed.
//!
//! **The capture.** Every declared seed entered that numerator twice at face
//! value: as a source arc feeding the tail's capacity, and as the tail's own
//! seed. So a chain of accomplices, each fake-backed by all the previous ones
//! (two signatures and no delivery) and each declaring the maximum the §Standing cap
//! allows, doubled the tail's weight per link while the coalition's real
//! capacity never moved.
//!
//! **The deeper fault, which no cap on the capture would have fixed.** A cut
//! measures who the seed REACHES, not who put it up: a founder declaring the
//! whole seed and backing one member for all of it has capacity zero, and the
//! member they backed enacted alone. That is the measure meaning the wrong
//! thing rather than an attack on it, and it is why the split that was proposed —
//! constitutional kinds on the seed, "advisory" constants left on the cut —
//! was not taken. There is no tier on which a wrong measure is fine.
//!
//! So: **the ceremony governs, for every kind.** `Σ external seed of the
//! assenters` over `Σ external seed`. Members still propose.

mod common;

use std::collections::BTreeSet;

use common::{key, Chain, SEED};
use edet_state::errors::*;
use edet_state::state::State;
use edet_state::tx::Tx;
use edet_state::types::*;

fn seed_of(c: &Chain, id: MemberId) -> f64 {
    State::from_minor(c.st.seed_members.get(&id).copied().unwrap_or(0))
}

/// A member's ceremony-seated seed. The same map as `seed_of` since the
/// two are one map: a declaration cannot be raised, so every unit of every
/// seed came through genesis or an amendment. Kept as a separate reading
/// because the two answer different questions.
fn external_of(c: &Chain, id: MemberId) -> f64 {
    seed_of(c, id)
}

/// Every governed constant, bit for bit, so a probe can assert that a refused
/// coalition moved NOTHING rather than only the one field it thought to check.
fn constants(c: &Chain) -> Vec<u64> {
    [
        ParamKey::RiskK,
        ParamKey::SealAmounts,
        ParamKey::BondFraction,
        ParamKey::StakeDecay,
        ParamKey::SeedRate,
        ParamKey::CoverHorizon,
        ParamKey::FadeTerms,
        ParamKey::SeatFraction,
        ParamKey::StakeFraction,
        ParamKey::PassLife,
        ParamKey::CoverWindow,
    ]
    .into_iter()
    .map(|k| c.st.params.get(k).to_bits())
    .chain([c.st.params.v_base.to_bits(), c.st.params.dust.to_bits(), c.st.params.theta_adopt.to_bits()])
    .collect()
}

/// The construction: one honest round-trip seeds the head of a
/// chain, and every accomplice after it is fake-backed by ALL the previous
/// ones and then tries to declare the maximum its own capacity would carry.
///
/// Nothing here is forged. Every settlement takes the two signatures it is
/// supposed to take, and the community's real capacity is exactly the one
/// honest trade throughout — which is the point.
///
/// **Every declaration in it is refused**: a seed may only be seated by a
/// ceremony, so the chain cannot start, let alone double per link. The helper
/// asserts the refusal rather than skipping the call, because the coalition's
/// whole leverage is that the call SUCCEEDS — a version of this that simply
/// stopped declaring would stay green if the door opened.
fn chain_of_accomplices(c: &mut Chain, founders: usize, honest: f64, links: usize) -> Vec<MemberId> {
    let mut js = Vec::new();
    let j1 = founders as MemberId;
    c.back(0, j1, honest);
    js.push(j1);
    c.err(Tx::DeclareSeed { member: j1, seed: c.cap(j1) }, &[key(j1 as usize)], ET_SED_ABOVE_CAPACITY);
    for n in 1..links {
        let j = (founders + n) as MemberId;
        for &prev in &js {
            c.back(prev, j, honest * 4096.0);
        }
        let cap = c.cap(j);
        c.err(Tx::DeclareSeed { member: j, seed: cap }, &[key(j as usize)], ET_SED_ABOVE_CAPACITY);
        js.push(j);
    }
    assert!(js.iter().all(|j| seed_of(c, *j) == 0.0), "not one accomplice holds a seed");
    js
}

/// Would the OLD weight have carried this coalition? Asserted inside each
/// capture probe rather than described in prose, so the gate says exactly what
/// it is defending and fails loudly if the construction ever stops being one.
fn the_old_weight(c: &Chain, assenters: &[MemberId]) -> f64 {
    let declared: u64 = c.st.seed_members.values().sum();
    let own: u64 = assenters.iter().filter_map(|id| c.st.seed_members.get(id)).sum();
    (c.st.capacity_of_set(assenters) + State::from_minor(own)) / State::from_minor(declared)
}

// ------------------------------------------------------------ the capture --

/// **Seed 15,000, one honest 300 trade, seven accomplices — and the tail alone
/// took the validator set.**
///
/// The realistic scene: six founders at 2500 apiece. The whole coalition's real
/// capacity is the single 300 trade that started it, start to finish. Under the
/// cut the tail's own weight was 9,600 of capacity plus 9,600 of declared
/// seed over a declared total of 34,200 — 0.56, past Θ — and it enacted
/// `ValidatorPower{tail, 1e6}`, removed the founder's power, and suspended the
/// founder.
///
/// **Two independent refusals now stand between the coalition and the vote**,
/// and the probe holds both. The declarations are refused outright, so the
/// inflation never happens — 15,000 declared, not 34,200, and the tail's
/// capacity stays at the one honest trade rather than reaching 9,600. And the
/// weight is a share of the seed, so even the capacity they DO hold buys
/// nothing. The second is what this file is about, so the scene keeps a member
/// the founders genuinely backed as well: real capacity, no ceremony, no vote.
#[test]
fn a_chain_of_internal_declarations_carries_no_vote() {
    let mut c = Chain::founded(6, 12);
    c.validator(0);
    let js = chain_of_accomplices(&mut c, 6, 300.0, 7);
    let tail = *js.last().unwrap();

    // The construction, pinned. If any of these move, the probe below is
    // measuring some other scene and its green means nothing.
    assert_eq!(c.st.external_seed(), 15_000.0, "the roll is the seed the founders put up, and nothing else");
    assert_eq!(seed_of(&c, tail), 0.0, "the tail declares nothing, because it may not");
    assert_eq!(c.cap(tail), 300.0, "and its capacity is the one honest trade, not 9,600");
    assert_eq!(c.st.capacity_of_set(&js), 300.0, "one honest trade is the whole coalition's real capacity");
    assert!(js.iter().all(|j| external_of(&c, *j) == 0.0), "no ceremony seated any of them");

    // The other half, which the refusal above must not be allowed to hide:
    // a member the founders backed for real holds capacity the old measure
    // would have counted, and holds no vote.
    let honest_recipient: MemberId = 17;
    c.back(0, honest_recipient, 2500.0);
    assert_eq!(c.cap(honest_recipient), 2500.0);
    assert!(
        the_old_weight(&c, &[honest_recipient]) >= c.st.params.theta_adopt / 6.0,
        "PROVEN: the old weight gave the recipient a share it never earned, {}",
        the_old_weight(&c, &[honest_recipient])
    );
    let honest_pid = c.st.next_proposal;
    c.ok(
        Tx::Propose { author: honest_recipient, kind: ProposalKind::ParamChange { key: ParamKey::RiskK, value: 1.0 } },
        &[key(honest_recipient as usize)],
    );
    c.err(
        Tx::Assent { member: honest_recipient, proposal: honest_pid },
        &[key(honest_recipient as usize)],
        ET_GOV_NO_MANDATE,
    );

    // The tail registers a consensus key first, so the proposal below is
    // admissible on its own terms and the refusal this probe is about is the
    // MANDATE — a probe whose target is refused for a second reason measures
    // the second reason.
    c.ok(c.set_key(tail, tail as usize), &[key(tail as usize)]);

    // And now it carries nothing. Not the tail alone, and not the coalition
    // entire — which under the old rule held 34,200 of declared standing
    // between them and today holds none at all.
    let pid = c.st.next_proposal;
    c.ok(
        Tx::Propose { author: tail, kind: ProposalKind::ValidatorPower { member: tail, power: 1_000_000 } },
        &[key(tail as usize)],
    );
    for &j in &js {
        c.err(Tx::Assent { member: j, proposal: pid }, &[key(j as usize)], ET_GOV_NO_MANDATE);
    }
    assert!(!c.st.proposals[&pid].enacted);
    assert!(c.st.proposals[&pid].assents.is_empty(), "a refused assent leaves no trace, so it cannot accumulate");
    assert_eq!(c.st.validators, [(0, 1)].into_iter().collect(), "the validator set is untouched");
    assert_eq!(c.status(0), MemberStatus::Active, "and so is the founder");
}

/// The smallest form the audit found, and the sharpest: seed 100, one
/// founder, three links — a declared 500 against an external 100 — and the
/// tail alone enacts `ValidatorPower{tail, 1e6}` against a founder holding a
/// power of 1.
#[test]
fn the_smallest_capture_is_refused_too() {
    let mut c = Chain::founded_with(&[100.0], 8);
    c.validator(0);
    let js = chain_of_accomplices(&mut c, 1, 100.0, 3);
    let tail = *js.last().unwrap();
    c.ok(c.set_key(tail, tail as usize), &[key(tail as usize)]);

    assert_eq!(c.st.external_seed(), 100.0, "500 was declared here once; the door it came through is shut");
    assert_eq!(c.st.capacity_of_set(&js), 100.0, "the coalition never held more than the one honest trade");

    let pid = c.st.next_proposal;
    c.ok(
        Tx::Propose { author: tail, kind: ProposalKind::ValidatorPower { member: tail, power: 1_000_000 } },
        &[key(tail as usize)],
    );
    c.err(Tx::Assent { member: tail, proposal: pid }, &[key(tail as usize)], ET_GOV_NO_MANDATE);
    assert_eq!(c.st.validators, [(0, 1)].into_iter().collect());
}

/// **One measure, every kind** — the half of the decision that goes beyond
/// what was proposed.
///
/// One proposal offered to leave the "advisory constants" on the cut. `ParamKey` does
/// not have any: `StakeDecay` at either end of its safe range is a credit
/// freeze enacted as a rounding rule, `BondFraction` at its ceiling is
/// censorship by arithmetic (both in `Params::safe_range`'s own words), and
/// `SeedRate` governs how fast the electorate itself may grow now that the
/// seed is the electorate. What was left as genuinely advisory was one key,
/// and a second weight for one key would install "one economic act, two code
/// paths, opposite rules" — this model's most expensive shape — deliberately.
///
/// So the coalition that captured the cut is walked over the WHOLE alphabet of
/// proposals, and the probe asserts not just that each was refused but that
/// every governed constant is bit-unchanged afterwards.
#[test]
fn every_proposal_kind_answers_to_the_ceremony() {
    let mut c = Chain::founded(6, 12);
    c.validator(0);
    let js = chain_of_accomplices(&mut c, 6, 300.0, 7);
    let tail = *js.last().unwrap();
    let accomplice = js[0];
    c.ok(c.set_key(tail, tail as usize), &[key(tail as usize)]);
    let before = constants(&c);

    let kinds = [
        ProposalKind::ParamChange { key: ParamKey::RiskK, value: 0.25 },
        ProposalKind::ParamChange { key: ParamKey::SealAmounts, value: 1.0 },
        ProposalKind::ParamChange { key: ParamKey::BondFraction, value: 0.02 },
        ProposalKind::ParamChange { key: ParamKey::SeatFraction, value: 0.005 },
        ProposalKind::ParamChange { key: ParamKey::StakeDecay, value: 988.0 },
        ProposalKind::ParamChange { key: ParamKey::SeedRate, value: 0.001 },
        ProposalKind::Redenominate { num: 3, den: 2 },
        ProposalKind::Suspend { member: 0 },
        ProposalKind::Unsuspend { member: 0 },
        ProposalKind::ValidatorPower { member: tail, power: 1_000_000 },
        ProposalKind::SeedAmendment { amount: 100.0 },
    ];
    for kind in kinds {
        let pid = c.st.next_proposal;
        c.ok(Tx::Propose { author: tail, kind }, &[key(tail as usize)]);
        // The tail assents its own where it may, and an accomplice assents the
        // amendment — whose author is its beneficiary and may not vote on it.
        let voter =
            if matches!(c.st.proposals[&pid].kind, ProposalKind::SeedAmendment { .. }) { accomplice } else { tail };
        c.err(Tx::Assent { member: voter, proposal: pid }, &[key(voter as usize)], ET_GOV_NO_MANDATE);
        assert!(!c.st.proposals[&pid].enacted, "nothing the coalition proposed may enact");
    }
    assert_eq!(constants(&c), before, "every governed constant bit-unchanged");
    assert_eq!(c.st.validators, [(0, 1)].into_iter().collect());
    assert_eq!(c.status(0), MemberStatus::Active);
    // Proposing was never the thing to refuse: members put changes on the
    // record, and the ceremony decides. Eleven proposals stand, none enacted.
    assert_eq!(c.st.proposals.len(), 11);
    assert!(c.st.proposals.values().all(|p| !p.enacted && p.assents.is_empty()));
}

// -------------------------------------------- the measure, not the capture --

/// **The seed votes where it was put up, not where it reached** — the second
/// caveat, and the one that decided against keeping a cut anywhere.
///
/// A founder declares the whole seed and backs one member for all of it. The
/// founder's own capacity is zero: a cut into a seed member draws on the OTHER
/// seed members, and there are none. So under the cut the member they backed
/// held 100% of the weight and enacted alone, while the only person who had
/// accepted a liability held their seed term and nothing else.
///
/// This is not a capture — every step is honest and intended — which is
/// exactly why capping the capture would not have reached it.
#[test]
fn the_seed_votes_where_it_was_put_up_not_where_it_reached() {
    let mut c = Chain::founded(1, 1);
    c.back(0, 1, SEED);
    assert_eq!(c.cap(0), 0.0, "the founder who put up the whole seed has no capacity of their own");
    assert_eq!(c.cap(1), SEED, "and the member they backed holds all of it");
    assert!(
        the_old_weight(&c, &[1]) >= c.st.params.theta_adopt,
        "PROVEN: under the cut, the recipient was the electorate"
    );

    let pid = c.st.next_proposal;
    c.ok(Tx::Propose { author: 1, kind: ProposalKind::ParamChange { key: ParamKey::RiskK, value: 1.0 } }, &[key(1)]);
    c.err(Tx::Assent { member: 1, proposal: pid }, &[key(1)], ET_GOV_NO_MANDATE);
    assert_eq!(c.st.params.risk_k, edet_kernel::constants::RISK_K, "the recipient enacts nothing");

    // The founder does, and alone — they are the whole ceremony.
    c.ok(Tx::Assent { member: 0, proposal: pid }, &[key(0)]);
    assert_eq!(c.st.params.risk_k, 1.0);
}

/// **The enacting sets are upward-closed**: assenting can only ever help.
///
/// That is the least a voting rule must promise, and under the cut it was a
/// patch rather than a property — the second term existed precisely because a
/// cut over a set draws seed only from seed members OUTSIDE it, so a
/// seed member joining a coalition removed their own seed from what fed it.
/// A share of the seed is a plain sum over a deduplicated set, so monotonicity
/// is structural. Walked over all 32 subsets of five unequal founders.
#[test]
fn assenting_can_only_ever_help() {
    let seeds = [100.0, 200.0, 400.0, 800.0, 1600.0];
    let enacts = |members: &[MemberId]| -> bool {
        let mut c = Chain::founded_with(&seeds, 0);
        let pid = c.st.next_proposal;
        c.ok(
            Tx::Propose { author: 0, kind: ProposalKind::ParamChange { key: ParamKey::RiskK, value: 1.0 } },
            &[key(0)],
        );
        for &m in members {
            c.ok(Tx::Assent { member: m, proposal: pid }, &[key(m as usize)]);
        }
        c.st.proposals[&pid].enacted
    };
    let all: Vec<MemberId> = (0..seeds.len() as MemberId).collect();
    let subset = |mask: u32| -> Vec<MemberId> { all.iter().copied().filter(|&m| mask >> m & 1 == 1).collect() };

    let carries: Vec<bool> = (0..32).map(|mask| enacts(&subset(mask))).collect();
    for mask in 0..32u32 {
        for bit in 0..5 {
            let bigger = mask | 1 << bit;
            assert!(
                !carries[mask as usize] || carries[bigger as usize],
                "{:?} enacted and its superset {:?} did not",
                subset(mask),
                subset(bigger)
            );
        }
    }
    assert!(carries[0b11111], "the whole community must be able to govern itself");
    assert!(!carries[0b01111], "and 1500 of 3100 must not — Θ is a real bar, not a formality");
    assert!(carries[0b10000], "while 1600 alone clears it");
}

// ------------------------------------------------------------ the electorate --

/// **The electorate grows by exactly the door that grows the seed**, and by no
/// other. An endorsed newcomer votes the amount that was endorsed — not the
/// capacity they may later earn, and not the seed they may later declare
/// against it.
#[test]
fn the_electorate_grows_only_through_the_ceremony() {
    let mut c = Chain::founded(4, 2);
    let newcomer = 4;
    assert_eq!(c.st.external_seed(), 4.0 * SEED);

    // Before: backed to the hilt, capacity 2500, and mute.
    c.back(0, newcomer, SEED);
    assert_eq!(c.cap(newcomer), SEED);
    let pid = c.st.next_proposal;
    c.ok(
        Tx::Propose { author: newcomer, kind: ProposalKind::ParamChange { key: ParamKey::RiskK, value: 1.0 } },
        &[key(newcomer as usize)],
    );
    c.err(Tx::Assent { member: newcomer, proposal: pid }, &[key(newcomer as usize)], ET_GOV_NO_MANDATE);

    // A declaration against that capacity is refused outright — it is the
    // capture in miniature, and it is why the weight is not the declared
    // total. **Both refusals are asserted**, because the vote must stay
    // unbuyable if the declaration door ever opens.
    c.err(Tx::DeclareSeed { member: newcomer, seed: SEED }, &[key(newcomer as usize)], ET_SED_ABOVE_CAPACITY);
    assert_eq!(seed_of(&c, newcomer), 0.0);
    c.err(Tx::Assent { member: newcomer, proposal: pid }, &[key(newcomer as usize)], ET_GOV_NO_MANDATE);

    // The ceremony does, and for exactly what it endorsed.
    let amount = 100.0;
    let amendment = c.st.next_proposal;
    c.ok(
        Tx::Propose { author: newcomer, kind: ProposalKind::SeedAmendment { amount } },
        &[key(newcomer as usize), key(0)],
    );
    for a in [0u64, 1, 2] {
        c.ok(Tx::Assent { member: a, proposal: amendment }, &[key(a as usize)]);
    }
    assert!(c.st.proposals[&amendment].enacted);
    assert_eq!(external_of(&c, newcomer), amount, "seated for what was endorsed");
    assert_eq!(c.st.external_seed(), 4.0 * SEED + amount, "and the denominator grew by the same");
    c.ok(Tx::Assent { member: newcomer, proposal: pid }, &[key(newcomer as usize)]);
    assert!(!c.st.proposals[&pid].enacted, "100 of 10,100 is not Θ — the seat is real, and it is small");
}

/// **Amending dilutes a coalition that stays fixed, and compounds one that
/// takes in what it seats** — which is why an amendment takes two thirds.
///
/// Every amendment enlarges the seed, which is governance's own denominator,
/// so a FIXED coalition is diluted by exactly the commitment it admits:
/// measured, four of six founders a hair over two thirds endorse one
/// amendment, and next epoch the same four carry nothing. But the member the
/// ceremony seated is in the electorate the moment it is seated, and a
/// coalition that re-forms around it holds more of the seed than before — at
/// the ordinary bar a half became two thirds this way in nine epochs, and two
/// thirds is the bar for who orders the ledger (`adoption_threshold`).
#[test]
fn amending_dilutes_a_fixed_coalition_and_the_bar_is_two_thirds() {
    // One founder a hair over the others, so four of six are just past two
    // thirds: every bar is strict, and four exactly equal sixths are a tie.
    let mut c = Chain::founded_with(&[SEED + 10.0, SEED, SEED, SEED, SEED, SEED], 2);
    let seed = 6.0 * SEED + 10.0;
    assert_eq!(c.st.external_seed(), seed);

    let amount = c.st.params.seed_rate_bounded() * seed;
    // Three of six is a half, and a half moves no amendment.
    let first = c.st.next_proposal;
    c.ok(Tx::Propose { author: 6, kind: ProposalKind::SeedAmendment { amount } }, &[key(6), key(0)]);
    for a in [0u64, 1, 2] {
        c.ok(Tx::Assent { member: a, proposal: first }, &[key(a as usize)]);
    }
    assert!(!c.st.proposals[&first].enacted, "a half of the seed does not move the vote");
    // Four of six are a hair over two thirds, so this coalition can act and
    // has nothing spare — the sharpest place to measure a dilution.
    c.ok(Tx::Assent { member: 3, proposal: first }, &[key(3)]);
    assert!(c.st.proposals[&first].enacted, "four of six are a hair over two thirds");
    assert_eq!(c.st.external_seed(), seed + amount);

    // The same four, next epoch, with the epoch's allowance restored: the
    // coalition is now 10,000 of 15,300 and carries nothing.
    c.goto(1);
    let second = c.st.next_proposal;
    c.ok(Tx::Propose { author: 7, kind: ProposalKind::SeedAmendment { amount } }, &[key(7), key(0)]);
    for a in [0u64, 1, 2, 3] {
        c.ok(Tx::Assent { member: a, proposal: second }, &[key(a as usize)]);
    }
    assert!(!c.st.proposals[&second].enacted, "the fixed coalition was diluted by the seed it admitted");

    // The member the ceremony seated carries it: the coalition that takes in
    // what it seats is not diluted, which is the property the higher bar is for.
    c.ok(Tx::Assent { member: 6, proposal: second }, &[key(6)]);
    assert!(c.st.proposals[&second].enacted, "the member the ceremony seated is in the electorate now");
}

/// **Zero is absorbing here too, and this is the one behaviour the change
/// costs.** Under the cut, a community whose external seed had lapsed could
/// still govern on the strength of internal declarations. It cannot now: the
/// denominator is the seed, and a community that has withdrawn every external
/// commitment has no mandate to change anything — including, and this is the
/// honest half, the amendment that would give it one.
///
/// That is the same statement §Adoption makes about credit, applied to votes: what a
/// community can never do is leave the state of having seeded nothing.
#[test]
fn a_community_that_has_withdrawn_its_seed_cannot_govern() {
    let mut c = Chain::founded(1, 1);
    c.back(0, 1, SEED);
    // The member the founder backed cannot take the role over: a declaration
    // against conferred capacity is refused, so the community's
    // seed cannot survive its founder by this route.
    c.err(Tx::DeclareSeed { member: 1, seed: SEED }, &[key(1)], ET_SED_ABOVE_CAPACITY);

    // The proposal is drafted while the community still has a seed, because
    // after the withdrawal nobody can WRITE either: the write floor reads the
    // seed's reach, and a community whose seed has gone reaches nobody. That
    // is the same fact one layer down, and it would otherwise hide the assent
    // refusal this probe is about behind a bond refusal.
    let pid = c.st.next_proposal;
    c.ok(Tx::Propose { author: 1, kind: ProposalKind::ParamChange { key: ParamKey::RiskK, value: 1.0 } }, &[key(1)]);

    // The founder leaves the role. Nothing is committed through them, so §Stability's
    // floor is zero and the withdrawal is ordinary.
    c.ok(Tx::DeclareSeed { member: 0, seed: 0.0 }, &[key(0)]);
    assert_eq!(c.st.external_seed(), 0.0, "the seed is gone, and nothing internal was ever standing in for it");

    c.err(Tx::Assent { member: 1, proposal: pid }, &[key(1)], ET_GOV_NO_MANDATE);
    c.err(Tx::Assent { member: 0, proposal: pid }, &[key(0)], ET_GOV_NO_MANDATE);
    assert!(!c.st.proposals[&pid].enacted);
}

/// **A withdrawal takes the vote down with it, and the endorsement cannot be
/// topped up from inside.**
///
/// The old form of this probe pinned an ORDERING: a declaration was part
/// endorsed and part declared against the member's own capacity, and a
/// withdrawal retracted the internal half first, so a member who trimmed a
/// 2,600 declaration to 500 kept the 100 the ceremony had seated. There is no
/// internal half any longer — a raise is refused, so the whole of a
/// declaration is what a ceremony put there — which retires the ordering and
/// leaves the property it was protecting: the electorate is exactly the roll,
/// and it follows a withdrawal down to nothing.
#[test]
fn a_withdrawal_takes_the_endorsed_vote_with_it() {
    let mut c = Chain::founded(4, 1);
    let m = 4;
    c.back(0, m, SEED);
    let amount = 100.0;
    let pid = c.st.next_proposal;
    c.ok(Tx::Propose { author: m, kind: ProposalKind::SeedAmendment { amount } }, &[key(m as usize), key(0)]);
    for a in [0u64, 1, 2] {
        c.ok(Tx::Assent { member: a, proposal: pid }, &[key(a as usize)]);
    }
    assert_eq!(external_of(&c, m), amount, "the ceremony seated it, and it is the whole of their seed");
    // Their own capacity is 2,500 and buys them not one unit more of it.
    assert_eq!(c.cap(m), SEED);
    c.err(Tx::DeclareSeed { member: m, seed: SEED + amount }, &[key(m as usize)], ET_SED_ABOVE_CAPACITY);
    assert_eq!(external_of(&c, m), amount);

    let electorate: BTreeSet<MemberId> = c.st.seed_members.keys().copied().collect();
    assert_eq!(electorate, [0, 1, 2, 3, m].into_iter().collect());

    // Down, and the vote goes with it.
    c.ok(Tx::DeclareSeed { member: m, seed: 40.0 }, &[key(m as usize)]);
    assert_eq!(external_of(&c, m), 40.0);
    c.ok(Tx::DeclareSeed { member: m, seed: 0.0 }, &[key(m as usize)]);
    assert_eq!(external_of(&c, m), 0.0, "and leaving the role leaves the electorate");
    let pid = c.st.next_proposal;
    c.ok(Tx::Propose { author: 0, kind: ProposalKind::ParamChange { key: ParamKey::RiskK, value: 1.0 } }, &[key(0)]);
    c.err(Tx::Assent { member: m, proposal: pid }, &[key(m as usize)], ET_GOV_NO_MANDATE);
}

/// **An assent outlives the seed that gave it.** A seed member assents to a
/// proposal still short of its bar, then withdraws its seed and leaves the
/// electorate. The proposal keeps the assent, which counts for nothing from
/// then on, and the row stays on the ledger because a proposal names it
/// (`apply::retire_empty_rows`). The state is legal and the audit lets it
/// stand: an assent is asked to be a member's, never a seed member's today.
///
/// Mutation that bites: ask `invariants::proposals_hold` for a seed member;
/// the audit halts on the withdrawal.
#[test]
fn an_assent_outlives_the_seed_that_gave_it() {
    let mut c = Chain::founded(4, 1);
    let leaver = 3u64;
    let pid = c.st.next_proposal;
    c.ok(Tx::Propose { author: 0, kind: ProposalKind::ParamChange { key: ParamKey::RiskK, value: 1.0 } }, &[key(0)]);
    c.ok(Tx::Assent { member: leaver, proposal: pid }, &[key(leaver as usize)]);
    assert!(!c.st.proposals[&pid].enacted, "one of four seed members is short of the bar");
    c.ok(Tx::DeclareSeed { member: leaver, seed: 0.0 }, &[key(leaver as usize)]);
    assert!(!c.st.seed_members.contains_key(&leaver), "the member left the electorate");
    assert!(c.st.proposals[&pid].assents.contains(&leaver), "and the proposal kept its assent");
}

// ------------------------------------------- who orders the ledger --

/// **Half the seed changes a constant; it does not change who orders the
/// ledger.**
///
/// At one threshold for every kind, whoever holds half the external seed can —
/// alone, in one epoch — remove every other validator down to the ledger's own
/// floor of one and suspend anybody who objects. What makes that different in
/// kind from an over-far parameter is recoverability: a constant is moved back through the same door, and every
/// value inside its constitutional range is one the ledger keeps working at,
/// while the coalition that holds the validator set decides which blocks
/// exist, including the ones that would undo it.
///
/// Six founders at 2,500 apiece. Three of them are exactly half the seed,
/// which is Θ on the nose and moves nothing, since every bar is strict; four
/// are more than half and move a constant, and are exactly two thirds, which
/// moves no validator.
#[test]
fn half_the_seed_moves_a_constant_and_not_the_validator_set() {
    let mut c = Chain::founded(6, 0);
    for v in [0u64, 4, 5] {
        c.validator(v);
    }
    let half = [0u64, 1, 2];
    let four = [0u64, 1, 2, 3];

    // The bar, measured on a kind that is not about the order.
    let param = c.st.next_proposal;
    c.ok(Tx::Propose { author: 0, kind: ProposalKind::ParamChange { key: ParamKey::RiskK, value: 0.6 } }, &[key(0)]);
    for &a in &half {
        c.ok(Tx::Assent { member: a, proposal: param }, &[key(a as usize)]);
    }
    assert!(!c.st.proposals[&param].enacted, "PROVEN: three of six is Θ_adopt exactly, and a tie fails");
    c.ok(Tx::Assent { member: 3, proposal: param }, &[key(3)]);
    assert!(c.st.proposals[&param].enacted, "four of six are more than half");
    assert_eq!(c.st.params.risk_k, 0.6);

    // The same four, on the validator set. Refused for want of mass rather
    // than refused outright — the assents are recorded and simply do not
    // reach the bar, which is what makes this a threshold and not a veto.
    let removal = c.st.next_proposal;
    c.ok(Tx::Propose { author: 0, kind: ProposalKind::ValidatorPower { member: 4, power: 0 } }, &[key(0)]);
    for &a in &four {
        c.ok(Tx::Assent { member: a, proposal: removal }, &[key(a as usize)]);
    }
    assert!(!c.st.proposals[&removal].enacted, "two thirds on the nose must not remove a validator");
    assert!(c.st.validators.contains_key(&4), "and the set is untouched");

    // Suspension is the same act one name over, and it is in the same class:
    // suspension removes a validator, and a rule keyed on the proposal KIND alone
    // would have left this door open.
    let suspend = c.st.next_proposal;
    c.ok(Tx::Propose { author: 0, kind: ProposalKind::Suspend { member: 4 } }, &[key(0)]);
    for &a in &four {
        c.ok(Tx::Assent { member: a, proposal: suspend }, &[key(a as usize)]);
    }
    assert!(!c.st.proposals[&suspend].enacted, "nor suspend one");
    assert_eq!(c.status(4), MemberStatus::Active);

    // More than two thirds does both. The fifth founder is the whole of the
    // difference.
    c.ok(Tx::Assent { member: 5, proposal: removal }, &[key(5)]);
    assert!(c.st.proposals[&removal].enacted, "five of six clear the validator bar");
    assert!(!c.st.validators.contains_key(&4));
    c.ok(Tx::Assent { member: 5, proposal: suspend }, &[key(5)]);
    assert!(c.st.proposals[&suspend].enacted);
    assert_eq!(c.status(4), MemberStatus::Suspended);
}

/// **Suspending a member who orders nothing is an ordinary proposal**, so the
/// higher bar is a rule about the ACT rather than about the word: it reads the
/// target's voting power off committed state, which every node agrees on.
#[test]
fn suspending_a_member_who_is_not_a_validator_takes_the_ordinary_bar() {
    let mut c = Chain::founded(6, 1);
    c.validator(0);
    let ordinary = 6u64;
    let pid = c.st.next_proposal;
    c.ok(Tx::Propose { author: 0, kind: ProposalKind::Suspend { member: ordinary } }, &[key(0)]);
    for a in [0u64, 1, 2] {
        c.ok(Tx::Assent { member: a, proposal: pid }, &[key(a as usize)]);
    }
    assert!(!c.st.proposals[&pid].enacted, "half the seed is a tie, and a tie fails");
    c.ok(Tx::Assent { member: 3, proposal: pid }, &[key(3)]);
    assert!(c.st.proposals[&pid].enacted, "more than half suspends a member who runs no validator");
    assert_eq!(c.status(ordinary), MemberStatus::Suspended);
}

/// **A validator whose signing key the ledger cannot name cannot be seated**,
/// in either direction: no power without a registered consensus key, and no
/// retiring the key while the power stands.
///
/// One key for both roles makes a validator host compromise hand the attacker
/// the operator's economic identity. The set fails CLOSED on a validator it
/// cannot resolve, which is a halt, so the ledger must never reach a state with
/// one in it.
#[test]
fn voting_power_needs_a_registered_consensus_key() {
    let mut c = Chain::founded(6, 1);
    c.validator(0);
    let operator = 6u64;
    c.back(0, operator, SEED);

    // Proposed and refused at the door: the operator has registered nothing.
    c.err(
        Tx::Propose { author: 0, kind: ProposalKind::ValidatorPower { member: operator, power: 1 } },
        &[key(0)],
        ET_VAL_NO_CONSENSUS_KEY,
    );

    // The key is the member's own act, it is not one of `keys`, and it can
    // never sign a transaction.
    let ck = common::consensus_key(operator as usize);
    c.ok(c.set_key(operator, operator as usize), &[key(operator as usize)]);
    assert_eq!(c.st.members[&operator].consensus_key, Some(ck));
    assert!(!c.st.members[&operator].keys.contains(&ck), "a consensus key is not a member key");
    assert_eq!(c.st.member_of_key(&ck), None, "and it resolves to nobody as a signer");
    c.err(Tx::Exit { member: operator }, &[ck], ET_MEM_NOT_SIGNER);

    // Nobody else may take it, and it may not be somebody's member key.
    c.err(c.set_key(1, operator as usize), &[key(1)], ET_VAL_KEY_IN_USE);
    // A member key proves possession only if it is a curve point its holder
    // signs with: here member 1 holds member 0's key, and the claim refuses it.
    let proof =
        edet_swarm::keys::consensus_proof(operator as usize, &c.st.chain_id, &c.st.members[&1].address.unwrap());
    c.err(Tx::SetConsensusKey { member: 1, key: Some(key(0)), proof }, &[key(1)], ET_ADM_BAD_PROOF);

    // Now the community can seat them. Five of six, because seating a
    // validator is a change to who orders the ledger, more than two thirds.
    let pid = c.st.next_proposal;
    c.ok(Tx::Propose { author: 0, kind: ProposalKind::ValidatorPower { member: operator, power: 1 } }, &[key(0)]);
    for a in [0u64, 1, 2, 3, 4] {
        c.ok(Tx::Assent { member: a, proposal: pid }, &[key(a as usize)]);
    }
    assert_eq!(c.st.validators.get(&operator), Some(&1));

    // And the key cannot be retired out from under the power.
    c.err(Chain::clear_key(operator), &[key(operator as usize)], ET_VAL_NO_CONSENSUS_KEY);
    assert_eq!(c.st.members[&operator].consensus_key, Some(ck));
}

/// **A holder may propose; a key with nothing may not.** A shop the seed does
/// not reach sells 500 to a member the seed backs and holds what it was paid:
/// it can write on that negative debt (the free allowance reads it), so it
/// can put a change on the record, which is all a member's franchise is. It
/// carries no vote. A key holding nothing is refused at the floor even with
/// somebody else paying for the write.
///
/// Mutation that bites: read `conferrable` above dust again in
/// `apply::propose`; the shop's capacity is zero and its proposal is
/// `ET-GOV-001`.
#[test]
fn a_holder_may_propose_and_a_key_with_nothing_may_not() {
    let mut c = Chain::founded(1, 3);
    let (shop, buyer, nobody) = (1u64, 2u64, 3u64);
    c.back(0, buyer, 600.0);
    c.lend(shop, buyer, 500.0);
    assert_eq!(c.st.members[&shop].pos, State::to_minor(500.0), "the shop holds what it was paid");
    assert_eq!(c.st.conferrable(shop), 0.0, "and the seed reaches it for nothing");

    let kind = ProposalKind::ParamChange { key: ParamKey::RiskK, value: 1.0 };
    let pid = c.st.next_proposal;
    c.ok(Tx::Propose { author: shop, kind: kind.clone() }, &[key(shop as usize)]);
    assert_eq!(c.st.proposals[&pid].author, shop, "the holder's change is on the record");
    c.err(Tx::Assent { member: shop, proposal: pid }, &[key(shop as usize)], ET_GOV_NO_MANDATE);

    c.err(Tx::Propose { author: nobody, kind }, &[key(nobody as usize), key(buyer as usize)], ET_GOV_NOT_ESTABLISHED);
}

// ------------------------------------------------------- the review's probes --

mod final_review_governance {
    use super::*;

    fn enact_by(c: &mut Chain, author: MemberId, kind: ProposalKind) -> ProposalId {
        let pid = c.st.next_proposal;
        c.ok(Tx::Propose { author, kind }, &[key(author as usize)]);
        c.ok(Tx::Assent { member: author, proposal: pid }, &[key(author as usize)]);
        assert!(c.st.proposals[&pid].enacted, "the author holds more than half alone in this fixture");
        pid
    }

    /// **The second assent refuses.** The assent set absorbed a duplicate
    /// silently, so a re-assent was admitted without limit — free, and a
    /// durable replay id each time.
    ///
    /// Mutation that bites: drop the `contains` check in `assent`.
    #[test]
    fn a_second_assent_is_refused() {
        let mut c = Chain::founded(3, 0);
        let pid = c.st.next_proposal;
        c.ok(
            Tx::Propose { author: 0, kind: ProposalKind::ParamChange { key: ParamKey::RiskK, value: 1.0 } },
            &[key(0)],
        );
        c.ok(Tx::Assent { member: 0, proposal: pid }, &[key(0)]);
        for _ in 0..8 {
            c.err(Tx::Assent { member: 0, proposal: pid }, &[key(0)], ET_GOV_ALREADY_ASSENTED);
        }
        assert_eq!(c.st.proposals[&pid].assents.len(), 1);
        assert!(!c.st.proposals[&pid].enacted, "one of three is below the bar");
        c.ok(Tx::Assent { member: 1, proposal: pid }, &[key(1)]);
        assert!(c.st.proposals[&pid].enacted, "and a second voter still carries it");
    }

    /// **The author takes a proposal back while it is open, and it leaves the
    /// ledger with its assents.** A proposal written with a wrong figure had
    /// no exit but a year of retention, gathering assents for what nobody
    /// meant to pass.
    ///
    /// Mutation that bites: drop the `remove` in `withdraw`; the proposal
    /// stays and the assent below is admitted.
    #[test]
    fn an_author_withdraws_an_open_proposal_and_it_is_gone() {
        let mut c = Chain::founded(3, 0);
        let pid = c.st.next_proposal;
        c.ok(
            Tx::Propose { author: 0, kind: ProposalKind::ParamChange { key: ParamKey::RiskK, value: 1.0 } },
            &[key(0)],
        );
        c.ok(Tx::Assent { member: 1, proposal: pid }, &[key(1)]);
        c.ok(Tx::Withdraw { author: 0, proposal: pid }, &[key(0)]);
        assert!(!c.st.proposals.contains_key(&pid), "the row and its assents are gone");

        // The second call refuses, which is what lets it be free; nobody can
        // assent to what is gone; and the id is not handed out again.
        c.err(Tx::Withdraw { author: 0, proposal: pid }, &[key(0)], ET_GOV_UNKNOWN_PROPOSAL);
        c.err(Tx::Assent { member: 2, proposal: pid }, &[key(2)], ET_GOV_UNKNOWN_PROPOSAL);
        let next = c.st.next_proposal;
        c.ok(
            Tx::Propose { author: 0, kind: ProposalKind::ParamChange { key: ParamKey::RiskK, value: 1.0 } },
            &[key(0)],
        );
        assert_eq!(next, pid + 1, "a withdrawn id is not reused");
        assert!(c.st.proposals.contains_key(&next));
    }

    /// **A proposal is its author's own word**: nobody else may take it back,
    /// not a seed member, not the whole of the electorate, and an enacted one
    /// is a record that nobody may.
    ///
    /// Mutation that bites: drop the author check; member 1 removes 0's
    /// proposal.
    #[test]
    fn only_the_author_withdraws_and_only_while_it_is_open() {
        let mut c = Chain::founded(3, 0);
        let pid = c.st.next_proposal;
        c.ok(
            Tx::Propose { author: 0, kind: ProposalKind::ParamChange { key: ParamKey::RiskK, value: 1.0 } },
            &[key(0)],
        );
        c.err(Tx::Withdraw { author: 1, proposal: pid }, &[key(1)], ET_GOV_NOT_AUTHOR);
        assert!(c.st.proposals.contains_key(&pid), "somebody else's word stays");

        let done = c.st.next_proposal;
        c.ok(
            Tx::Propose { author: 0, kind: ProposalKind::ParamChange { key: ParamKey::RiskK, value: 2.0 } },
            &[key(0)],
        );
        c.ok(Tx::Assent { member: 0, proposal: done }, &[key(0)]);
        c.ok(Tx::Assent { member: 1, proposal: done }, &[key(1)]);
        c.err(Tx::Withdraw { author: 0, proposal: done }, &[key(0)], ET_GOV_UNKNOWN_PROPOSAL);
        assert!(c.st.proposals[&done].enacted, "an enacted proposal is a record");
    }

    /// **A suspended author may take back only what a suspended member may
    /// hold**: a reinstatement. The rest waits for them, as it waited for
    /// their assent.
    #[test]
    fn a_suspended_author_withdraws_only_a_reinstatement() {
        let mut c = Chain::founded_with(&[5_001.0, 3_000.0, 2_000.0], 1);
        c.back(1, 3, 500.0);
        let open = c.st.next_proposal;
        c.ok(
            Tx::Propose { author: 1, kind: ProposalKind::ParamChange { key: ParamKey::RiskK, value: 1.0 } },
            &[key(1)],
        );
        enact_by(&mut c, 0, ProposalKind::Suspend { member: 1 });
        c.err(Tx::Withdraw { author: 1, proposal: open }, &[key(1)], ET_MEM_NOT_ACTIVE);
        assert!(c.st.proposals.contains_key(&open));

        let back = c.st.next_proposal;
        c.ok(Tx::Propose { author: 1, kind: ProposalKind::Unsuspend { member: 1 } }, &[key(1), key(3)]);
        c.ok(Tx::Withdraw { author: 1, proposal: back }, &[key(1)]);
        assert!(!c.st.proposals.contains_key(&back));
    }

    /// **The sanctioned may propose and vote on reinstatement, and on nothing
    /// else.** Half the seed suspended everyone else and withdrew, and no
    /// proposal of any kind could ever enact again: the suspended could not
    /// vote, the withdrawer held no seed, and the electorate had sanctioned
    /// itself out of existence. A vote on reinstatement alone undoes that
    /// without moving anybody's weight — a majority of the seed cannot be held
    /// suspended, and a minority still cannot reinstate itself.
    ///
    /// Mutation that bites: `require_active` back in `assent` and `propose`;
    /// the first `Propose` below is `ET-MEM-002` and nothing enacts again.
    #[test]
    fn the_sanctioned_may_vote_on_reinstatement_and_on_nothing_else() {
        let mut c = Chain::founded_with(&[5_001.0, 3_000.0, 2_000.0], 1);
        // The ordinary member's standing comes from a seed that stays: 0 is
        // about to withdraw, and reach through a withdrawn seed is nothing.
        c.back(1, 3, 500.0);
        enact_by(&mut c, 0, ProposalKind::Suspend { member: 1 });
        enact_by(&mut c, 0, ProposalKind::Suspend { member: 2 });
        c.ok(Tx::DeclareSeed { member: 0, seed: 0.0 }, &[key(0)]);
        assert!(!c.st.seed_members.contains_key(&0), "the withdrawer holds no seed");
        assert_eq!(c.st.external_seed(), 5_000.0, "and every unit left is a suspended member's");

        // Suspended, 1 may put reinstatement on the record — paid for by 3, an
        // ordinary member with standing, since a suspended budget is zero —
        // and nothing else.
        let pid = c.st.next_proposal;
        c.ok(Tx::Propose { author: 1, kind: ProposalKind::Unsuspend { member: 1 } }, &[key(1), key(3)]);
        c.err(
            Tx::Propose { author: 1, kind: ProposalKind::Suspend { member: 3 } },
            &[key(1), key(3)],
            ET_MEM_NOT_ACTIVE,
        );
        c.err(
            Tx::Propose { author: 1, kind: ProposalKind::ParamChange { key: ParamKey::RiskK, value: 1.0 } },
            &[key(1), key(3)],
            ET_MEM_NOT_ACTIVE,
        );
        // Three fifths of the seed, suspended, carries its own reinstatement.
        c.ok(Tx::Assent { member: 1, proposal: pid }, &[key(1)]);
        assert!(c.st.proposals[&pid].enacted);
        assert_eq!(c.status(1), MemberStatus::Active);

        // Two fifths cannot; once 1 is back, 1 carries it.
        let pid = c.st.next_proposal;
        c.ok(Tx::Propose { author: 2, kind: ProposalKind::Unsuspend { member: 2 } }, &[key(2), key(3)]);
        c.ok(Tx::Assent { member: 2, proposal: pid }, &[key(2)]);
        assert!(!c.st.proposals[&pid].enacted, "a minority cannot reinstate itself");
        c.ok(Tx::Assent { member: 1, proposal: pid }, &[key(1)]);
        assert!(c.st.proposals[&pid].enacted);
        assert_eq!(c.status(2), MemberStatus::Active);
    }

    /// **The validator floor is genesis data, and every removal path holds
    /// it.** Held only at the ceremony, a four was a three on one member's
    /// free `Exit` and a one after three, on no vote at all.
    ///
    /// Mutation that bites: read `k::MIN_VALIDATORS` again in `exit`; the
    /// founder leaves and the set is three.
    #[test]
    fn the_validator_floor_holds_every_removal_path() {
        let mut c = Chain::founded(4, 1);
        for i in 0..5 {
            c.validator(i);
        }
        c.st.params.min_validators = 4;
        assert_eq!(State::default().params.min_validators, 1, "the dev chain founds at one");

        // Five validators: the ordinary member may leave.
        c.ask_to_leave(4, &[key(4)]);
        c.ok(Tx::Exit { member: 4 }, &[key(4)]);
        assert_eq!(c.st.validators.len(), 4);
        // At the floor nobody may — not by exit, not by vote, not by suspension.
        c.ok(Tx::DeclareSeed { member: 0, seed: 0.0 }, &[key(0)]);
        c.ask_to_leave(0, &[key(0)]);
        c.err(Tx::Exit { member: 0 }, &[key(0)], ET_VAL_LAST_VALIDATOR);

        let pid = c.st.next_proposal;
        c.ok(Tx::Propose { author: 1, kind: ProposalKind::ValidatorPower { member: 2, power: 0 } }, &[key(1)]);
        c.ok(Tx::Assent { member: 1, proposal: pid }, &[key(1)]);
        c.ok(Tx::Assent { member: 3, proposal: pid }, &[key(3)]);
        c.err(Tx::Assent { member: 2, proposal: pid }, &[key(2)], ET_VAL_LAST_VALIDATOR);
        assert!(!c.st.proposals[&pid].enacted);

        let pid = c.st.next_proposal;
        c.ok(Tx::Propose { author: 1, kind: ProposalKind::Suspend { member: 2 } }, &[key(1)]);
        c.ok(Tx::Assent { member: 1, proposal: pid }, &[key(1)]);
        c.ok(Tx::Assent { member: 3, proposal: pid }, &[key(3)]);
        c.err(Tx::Assent { member: 2, proposal: pid }, &[key(2)], ET_VAL_LAST_VALIDATOR);
        assert_eq!(c.st.validators.len(), 4);
        assert_eq!(c.status(2), MemberStatus::Active);
    }

    /// **A unit that would round to nothing is refused at both doors**, the
    /// bond's and the seat's. Zero is absorbing everywhere else; here it would
    /// open — every bonded class free, or every seat free — after enough
    /// downward re-denomination with a fraction at its floor. Each dial starts
    /// a step above the value under test, so the step band is never what
    /// refuses it.
    ///
    /// Mutation that bites: drop `unit_survives`; the proposals below are
    /// admitted and the assent enacts a free ledger. Check only the bond's
    /// fraction in `units_survive`; the re-denomination that rounds the seat
    /// unit away alone is admitted.
    #[test]
    fn a_unit_that_would_round_to_nothing_is_refused_at_both_doors() {
        for dial in [ParamKey::BondFraction, ParamKey::SeatFraction] {
            let mut c = Chain::founded(1, 0);
            c.st.params.gov_cooldown_epochs = 0;
            c.st.params.v_base = 5.0;
            c.st.params.set(dial, 0.002);
            c.err(
                Tx::Propose { author: 0, kind: ProposalKind::ParamChange { key: dial, value: 0.001 } },
                &[key(0)],
                ET_GOV_OUT_OF_RANGE,
            );
            c.ok(Tx::Propose { author: 0, kind: ProposalKind::ParamChange { key: dial, value: 0.004 } }, &[key(0)]);

            // And at enactment, when the base moved after the proposal was
            // written.
            c.st.params.v_base = 10.0;
            let pid = c.st.next_proposal;
            c.ok(Tx::Propose { author: 0, kind: ProposalKind::ParamChange { key: dial, value: 0.001 } }, &[key(0)]);
            c.st.params.v_base = 5.0;
            c.err(Tx::Assent { member: 0, proposal: pid }, &[key(0)], ET_GOV_OUT_OF_RANGE);
            assert!(!c.st.proposals[&pid].enacted, "{dial:?}");
            assert!(c.st.proposals[&pid].assents.is_empty(), "refused before the first write");
        }

        // At the genesis fractions of a hundredth, a base of 1.20 keeps both
        // units at a cent after the raise and rounds them away after the cut.
        let mut c = Chain::founded(1, 0);
        c.st.params.v_base = 1.2;
        c.err(Tx::Propose { author: 0, kind: ProposalKind::Redenominate { num: 2, den: 3 } }, &[key(0)], ET_GOV_BAND);
        c.ok(Tx::Propose { author: 0, kind: ProposalKind::Redenominate { num: 3, den: 2 } }, &[key(0)]);
        // The seat unit alone: a bond unit of three cents survives the cut, a
        // seat unit of a cent does not.
        c.st.params.v_base = 5.0;
        c.st.params.seat_fraction = 0.002;
        c.err(Tx::Propose { author: 0, kind: ProposalKind::Redenominate { num: 2, den: 3 } }, &[key(0)], ET_GOV_BAND);
    }
}

/// **A half of the seed cannot amend its way to two thirds.** Assent is
/// weighted by the seed and an amendment adds seed to its author, so at the
/// ordinary bar a coalition holding exactly half raised `SeedRate` to its
/// ceiling, passed one amendment an epoch to members holding nothing, held
/// 67.8% after nine epochs and removed an honest validator at the two-thirds
/// bar — the higher bar for the order was one door deep.
///
/// Mutation that bites: take `SeedAmendment` out of the higher class in
/// `adoption_threshold`.
#[test]
fn a_half_of_the_seed_cannot_amend_its_way_to_the_validator_bar() {
    // A (0) holds a hair over half the seed, which carries every ordinary
    // act; H1 (1) and H2 (2) the rest; 3..=12 are A's members with nothing,
    // to author amendments A would carry.
    let mut c = Chain::founded_with(&[5_001.0, 2_500.0, 2_500.0], 10);
    for v in 0..3 {
        c.validator(v);
    }
    let share = |c: &Chain| -> f64 {
        let total: u64 = c.st.seed_members.values().sum();
        let mine: u64 =
            c.st.seed_members
                .iter()
                .filter(|(&id, _)| id == 0 || id >= 3)
                .map(|(_, &s)| s)
                .sum();
        mine as f64 / total as f64
    };

    let held = share(&c);
    // The rate can still be raised at the ordinary bar: it is a parameter.
    let pid = c.st.next_proposal;
    c.ok(
        Tx::Propose { author: 0, kind: ProposalKind::ParamChange { key: ParamKey::SeedRate, value: 0.05 } },
        &[key(0)],
    );
    c.ok(Tx::Assent { member: 0, proposal: pid }, &[key(0)]);
    assert!(c.st.proposals[&pid].enacted);

    for (epoch, author) in (1u64..=10).zip(3u64..) {
        let amount = edet_state::seed::headroom(&c.st);
        let pid = c.st.next_proposal;
        c.ok(Tx::Propose { author, kind: ProposalKind::SeedAmendment { amount } }, &[key(author as usize), key(0)]);
        c.ok(Tx::Assent { member: 0, proposal: pid }, &[key(0)]);
        assert!(!c.st.proposals[&pid].enacted, "epoch {epoch}: half the seed moved the vote");
        c.goto(epoch);
    }
    assert_eq!(share(&c), held, "the coalition holds exactly what it held");

    let pid = c.st.next_proposal;
    c.ok(Tx::Propose { author: 0, kind: ProposalKind::ValidatorPower { member: 1, power: 0 } }, &[key(0)]);
    c.ok(Tx::Assent { member: 0, proposal: pid }, &[key(0)]);
    assert!(!c.st.proposals[&pid].enacted, "and cannot remove an honest validator");
    assert!(c.st.validators.contains_key(&1));
}

// ------------------------------------------- the author's own amendment --

/// Open a seed amendment by `author` and carry it with `assenters`, in that
/// order, stopping at the assent that enacts it. Returns whether it enacted.
fn amend(c: &mut Chain, author: MemberId, payer: MemberId, amount: f64, assenters: &[MemberId]) -> bool {
    let pid = c.st.next_proposal;
    let signers =
        if author == payer { vec![key(author as usize)] } else { vec![key(author as usize), key(payer as usize)] };
    c.ok(Tx::Propose { author, kind: ProposalKind::SeedAmendment { amount } }, &signers);
    for &a in assenters {
        if c.st.proposals[&pid].enacted {
            break;
        }
        c.ok(Tx::Assent { member: a, proposal: pid }, &[key(a as usize)]);
    }
    c.st.proposals[&pid].enacted
}

/// **The author of a seed amendment abstains; it does not vote no.** The bar
/// is two thirds of the seed OTHER than the author's, because the author may
/// not assent and a seed counted in the base but never in the numerator is a
/// standing refusal. Counted in, any seed member holding more than a third of
/// the seed could never be raised by anybody — the one institution a
/// consortium community has, and both of two equal founders.
///
/// Mutation that bites: measure a seed amendment against the whole seed in
/// `adoption_threshold` — the founder at half is never raised, and neither of
/// two equal founders is.
#[test]
fn a_seed_member_above_a_third_is_raised_by_two_thirds_of_the_rest() {
    let mut c = Chain::founded_with(&[5_000.0, 2_500.0, 2_500.0], 1);
    let amount = edet_state::seed::headroom(&c.st);
    let before = seed_of(&c, 0);
    let pid = c.st.next_proposal;
    assert!(!amend(&mut c, 0, 0, amount, &[1]), "half of the rest is not two thirds of it");
    c.err(Tx::Assent { member: 0, proposal: pid }, &[key(0)], ET_SEED_CONFLICTED);
    c.ok(Tx::Assent { member: 2, proposal: pid }, &[key(2)]);
    assert!(c.st.proposals[&pid].enacted, "all of the rest carries it, whatever the author holds");
    assert_eq!(seed_of(&c, 0), before + amount);

    // The same two carry the next one: the author's raise moved nothing in
    // the base it is measured against.
    c.goto(1);
    let amount = edet_state::seed::headroom(&c.st);
    assert!(amend(&mut c, 0, 0, amount, &[1, 2]), "a consenting rest is still the rest after a raise");

    // Two equal founders raise each other, which the whole-seed base forbade.
    let mut c = Chain::founded(2, 1);
    let amount = edet_state::seed::headroom(&c.st);
    assert!(amend(&mut c, 0, 0, amount, &[1]), "the other founder is the whole of the rest");
    c.goto(1);
    let amount = edet_state::seed::headroom(&c.st);
    assert!(amend(&mut c, 1, 1, amount, &[0]), "and the other way round");
}

/// **A sole seed member is still never raised on its own word.** With the
/// author out of the base there is nobody left in it: the author's assent is
/// refused, a member holding no seed has no mandate, and nothing enacts.
#[test]
fn a_sole_seed_member_cannot_raise_itself() {
    let mut c = Chain::founded(1, 1);
    let amount = edet_state::seed::headroom(&c.st);
    let pid = c.st.next_proposal;
    c.ok(Tx::Propose { author: 0, kind: ProposalKind::SeedAmendment { amount } }, &[key(0)]);
    c.err(Tx::Assent { member: 0, proposal: pid }, &[key(0)], ET_SEED_CONFLICTED);
    c.err(Tx::Assent { member: 1, proposal: pid }, &[key(1)], ET_GOV_NO_MANDATE);
    c.goto(3);
    assert!(!c.st.proposals[&pid].enacted);
    assert_eq!(seed_of(&c, 0), SEED);
}

/// **Whatever the author's abstention enacts, a second row already did.** A
/// seed amendment is exempt from the establishment floor, so a seed member
/// raises itself today through a row it controls: the row proposes, the seed
/// member assents to it with its own seed. The ledger cannot tell that row
/// from a stranger. So the whole-seed base froze the honest institution and
/// bounded nothing: `Σ_A ≥ θ(E − a)` implies `Σ_A + a ≥ θE`.
///
/// Held over every assenting set of every author, in communities of two to
/// five seed members with seeds drawn apart, through the real ledger both
/// ways — the claim is over a set, so it is tested over the sets. The count
/// of cases the whole-seed base refused says the probe is not vacuous.
#[test]
fn the_authors_abstention_enacts_nothing_a_second_row_would_not() {
    let mut rng: u64 = 0x5eed_a11c;
    let mut draw = |lo: u64, hi: u64| {
        rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        lo + (rng >> 33) % (hi - lo)
    };
    let mut vectors: Vec<Vec<f64>> = vec![vec![2_500.0, 2_500.0], vec![5_000.0, 2_500.0, 2_500.0]];
    for n in 2..=5 {
        for _ in 0..4 {
            vectors.push((0..n).map(|_| draw(100, 5_000) as f64).collect());
        }
    }
    let (mut cases, mut newly) = (0u32, 0u32);
    for seeds in &vectors {
        let n = seeds.len();
        let base = Chain::founded_with(seeds, 1);
        let row = n as MemberId;
        let amount = edet_state::seed::headroom(&base.st) / 2.0;
        let total: f64 = seeds.iter().sum();
        let theta = base.st.params.theta_adopt_validator;
        for author in 0..n as MemberId {
            let others: Vec<MemberId> = (0..n as MemberId).filter(|&m| m != author).collect();
            for mask in 0u32..(1 << others.len()) {
                let set: Vec<MemberId> = others
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| mask & (1 << i) != 0)
                    .map(|(_, &m)| m)
                    .collect();
                let mut direct = base.clone_for_control();
                let enacted = amend(&mut direct, author, author, amount, &set);
                let mut second = base.clone_for_control();
                let mut with_author = set.clone();
                with_author.push(author);
                let via_row = amend(&mut second, row, author, amount, &with_author);
                assert!(
                    !enacted || via_row,
                    "seeds {seeds:?}, author {author}, assent {set:?}: the abstention enacted what a second row could not"
                );
                let assented: f64 = set.iter().map(|&m| seeds[m as usize]).sum();
                cases += 1;
                if enacted && assented / total < theta {
                    newly += 1;
                }
            }
        }
    }
    assert!(newly > 0, "no case the whole-seed base refused was reached in {cases}: the probe proves nothing");
}

/// **Decay moves one step an enactment, and walks back the way it came.**
/// Decay drops an edge it takes to nothing, so a ratio moved too far erases
/// standing faster than the cooldown lets the next vote move it back: at the
/// floor of its range a backing of 1,000 is 42 thirty epochs later, and the
/// undo waits ninety. So one enactment moves the ratio at most ten per
/// thousand from the ratio in force, asked where it is proposed and again at
/// the assent that would enact it, against the ratio in force then: two
/// proposals written at 998, one up to 999 and one down to 988, each a step,
/// and once the first enacts the second is eleven away and refused. Step by
/// step the ratio walks down and back up, each step one cooldown apart.
///
/// Mutation that bites: drop the step from `apply::propose`, and the floor
/// is proposed in one vote; drop it from `apply::assent`, and the second
/// proposal enacts eleven from the ratio in force.
#[test]
fn a_decay_moves_one_step_an_enactment_and_walks_back_the_same_way() {
    use edet_kernel::constants as k;
    let decay = |value: f64| ProposalKind::ParamChange { key: ParamKey::StakeDecay, value };
    let propose = |c: &mut Chain, value: f64| -> ProposalId {
        let pid = c.st.next_proposal;
        c.ok(Tx::Propose { author: 0, kind: decay(value) }, &[key(0)]);
        pid
    };
    let cool = |c: &mut Chain| {
        let next = c.st.epoch + c.st.params.gov_cooldown_epochs + 1;
        c.goto(next);
    };
    let mut c = Chain::founded(1, 1);
    let genesis = k::STAKE_DECAY_NUM as f64;
    let step = k::STAKE_DECAY_STEP as f64;
    assert_eq!(c.st.params.stake_decay, genesis);
    c.err(Tx::Propose { author: 0, kind: decay(900.0) }, &[key(0)], ET_GOV_STEP);
    c.err(Tx::Propose { author: 0, kind: decay(genesis - step - 1.0) }, &[key(0)], ET_GOV_STEP);

    let up = propose(&mut c, genesis + 1.0);
    let down = propose(&mut c, genesis - step);
    c.ok(Tx::Assent { member: 0, proposal: up }, &[key(0)]);
    assert_eq!(c.st.params.stake_decay, genesis + 1.0, "a step up enacts");
    cool(&mut c);
    c.err(Tx::Assent { member: 0, proposal: down }, &[key(0)], ET_GOV_STEP);
    assert!(!c.st.proposals[&down].assents.contains(&0), "a refused assent is not recorded");
    assert_eq!(c.st.params.stake_decay, genesis + 1.0, "and nothing moved");

    let start = c.st.params.stake_decay;
    for value in [start - step, start - 2.0 * step, start - 3.0 * step, start - 2.0 * step, start - step, start] {
        let pid = propose(&mut c, value);
        c.ok(Tx::Assent { member: 0, proposal: pid }, &[key(0)]);
        assert_eq!(c.st.params.stake_decay, value, "one step to {value}");
        cool(&mut c);
    }
}

// --------------------------------------------------- one step an enactment --

/// The sole seed member proposes `value` for `key`, returning the id.
fn propose_dial(c: &mut Chain, key_: ParamKey, value: f64) -> ProposalId {
    let pid = c.st.next_proposal;
    c.ok(Tx::Propose { author: 0, kind: ProposalKind::ParamChange { key: key_, value } }, &[key(0)]);
    pid
}

/// Past the cooldown, so the next vote on the same dial may enact.
fn cool(c: &mut Chain) {
    let next = c.st.epoch + c.st.params.gov_cooldown_epochs + 1;
    c.goto(next);
}

/// The sole seed member proposes and enacts `value` for `key`, then waits out
/// the cooldown.
fn walk(c: &mut Chain, key_: ParamKey, value: f64) {
    let pid = propose_dial(c, key_, value);
    c.ok(Tx::Assent { member: 0, proposal: pid }, &[key(0)]);
    assert_eq!(c.st.params.get(key_), value, "{key_:?} one step to {value}");
    cool(c);
}

/// A proposal of `value` for `key` refused with `code` at the proposal.
fn refused(c: &mut Chain, key_: ParamKey, value: f64, code: Code) {
    c.err(Tx::Propose { author: 0, kind: ProposalKind::ParamChange { key: key_, value } }, &[key(0)], code);
}

/// **The cover horizon moves within a factor of two an enactment, at both
/// doors.** From a year, half a year passes and a month is refused at the
/// proposal; a month is reached by a walk, 365 → 183 → 92 → 46 → 30, the
/// cooldown between each. At the assent: two proposals written against the
/// year, half and double, and once the half enacts the double is four times
/// the horizon in force and refused, unrecorded. The chain's term still
/// floors the walk.
///
/// Mutations that bite: drop `dial_step_holds` from `apply::propose`, and
/// 365 → 30 is proposed; drop it from `apply::assent`, and 730 enacts over
/// 183.
#[test]
fn the_cover_horizon_moves_within_a_factor_of_two_at_both_doors() {
    let h = ParamKey::CoverHorizon;
    let mut c = Chain::founded(1, 0);
    refused(&mut c, h, 30.0, ET_GOV_DIAL_STEP);
    refused(&mut c, h, 182.0, ET_GOV_DIAL_STEP);
    refused(&mut c, h, 731.0, ET_GOV_DIAL_STEP);

    let half = propose_dial(&mut c, h, 183.0);
    let double = propose_dial(&mut c, h, 730.0);
    c.ok(Tx::Assent { member: 0, proposal: half }, &[key(0)]);
    assert_eq!(c.st.params.cover_horizon_epochs(), 183, "half a year enacts");
    cool(&mut c);
    c.err(Tx::Assent { member: 0, proposal: double }, &[key(0)], ET_GOV_DIAL_STEP);
    assert!(!c.st.proposals[&double].assents.contains(&0), "a refused assent is not recorded");
    assert_eq!(c.st.params.cover_horizon_epochs(), 183, "and nothing moved");

    for value in [92.0, 46.0, 30.0] {
        walk(&mut c, h, value);
    }
    assert_eq!(c.st.params.cover_horizon_epochs(), 30, "a month, one step at a time");
    refused(&mut c, h, 29.0, ET_GOV_OUT_OF_RANGE);
}

/// **The bond fraction and the seat fraction move within a factor of two,
/// inside their ranges, at both doors.** From the genesis hundredth, two
/// hundredths passes and a tenth is refused; out of range is refused as on
/// any dial; at the assent, a step from a value that has since moved.
///
/// Mutation that bites: drop `dial_step_holds` from `apply::propose`; a
/// fraction of a tenth is proposed in one vote.
#[test]
fn the_bond_and_seat_fractions_move_within_a_factor_of_two_at_both_doors() {
    for dial in [ParamKey::BondFraction, ParamKey::SeatFraction] {
        let mut c = Chain::founded(1, 0);
        refused(&mut c, dial, 0.0005, ET_GOV_OUT_OF_RANGE);
        refused(&mut c, dial, 0.11, ET_GOV_OUT_OF_RANGE);
        refused(&mut c, dial, 0.10, ET_GOV_DIAL_STEP);
        refused(&mut c, dial, 0.004, ET_GOV_DIAL_STEP);

        let up = propose_dial(&mut c, dial, 0.02);
        let down = propose_dial(&mut c, dial, 0.005);
        c.ok(Tx::Assent { member: 0, proposal: up }, &[key(0)]);
        assert_eq!(c.st.params.get(dial), 0.02, "{dial:?}: a step up enacts");
        cool(&mut c);
        c.err(Tx::Assent { member: 0, proposal: down }, &[key(0)], ET_GOV_DIAL_STEP);
        assert_eq!(c.st.params.get(dial), 0.02, "{dial:?}: a quarter of the value in force is refused");

        for value in [0.04, 0.08, 0.10, 0.05, 0.025, 0.0125, 0.01] {
            walk(&mut c, dial, value);
        }
    }
}

/// **The window moves a term an enactment.** From three terms, two passes and
/// one is refused at the proposal; one is reached a cooldown later; at the
/// assent, a proposal of four written against three is refused once two is
/// in force.
///
/// Mutation that bites: drop `dial_step_holds` from `apply::assent`; the
/// window jumps from two terms to four.
#[test]
fn the_window_moves_a_term_an_enactment() {
    let f = ParamKey::FadeTerms;
    let mut c = Chain::founded(1, 0);
    refused(&mut c, f, 1.0, ET_GOV_DIAL_STEP);
    let down = propose_dial(&mut c, f, 2.0);
    let up = propose_dial(&mut c, f, 4.0);
    c.ok(Tx::Assent { member: 0, proposal: down }, &[key(0)]);
    assert_eq!(c.st.params.fade_terms, 2.0, "a term down enacts");
    cool(&mut c);
    c.err(Tx::Assent { member: 0, proposal: up }, &[key(0)], ET_GOV_DIAL_STEP);
    walk(&mut c, f, 1.0);
    walk(&mut c, f, 2.0);
}

/// **Unsealing takes two thirds.** Every other dial moved too far is moved
/// back by the same door; an amount once served in the clear has been seen.
/// Six founders of equal seed: four of them, more than half, carry an
/// ordinary constant and not the visibility policy, since four of six are
/// exactly two thirds and a tie fails; a fifth carries it.
///
/// Mutation that bites: take `SealAmounts` out of the higher class in
/// `adoption_threshold`; four of six unseal.
#[test]
fn unsealing_takes_two_thirds() {
    let mut c = Chain::founded(6, 0);
    c.st.params.seal_amounts = 1.0;
    let ordinary = propose_dial(&mut c, ParamKey::RiskK, 1.0);
    let unseal = propose_dial(&mut c, ParamKey::SealAmounts, 0.0);
    for a in 0..4u64 {
        c.ok(Tx::Assent { member: a, proposal: ordinary }, &[key(a as usize)]);
        c.ok(Tx::Assent { member: a, proposal: unseal }, &[key(a as usize)]);
    }
    assert!(c.st.proposals[&ordinary].enacted, "more than half the seed moves the advisory midpoint");
    assert!(!c.st.proposals[&unseal].enacted, "and does not unseal");
    assert_eq!(c.st.params.seal_amounts, 1.0);
    c.ok(Tx::Assent { member: 4, proposal: unseal }, &[key(4)]);
    assert!(c.st.proposals[&unseal].enacted, "five of six are more than two thirds");
    assert_eq!(c.st.params.seal_amounts, 0.0);
}

/// The franchise scene: seed members S and W at 10,000 each, the levy on. S's
/// own key K is backed by S for `taken` and buys that much from X on S's seed,
/// and never pays; S, holding nothing, owes the whole of it as a leg, which
/// falls due unpaid. Returns the chain at the leg's date, and its members
/// `(s, w, x, y, b)`: Y holds no seed, B is a buyer W stands behind.
fn a_founder_that_never_repays(taken: f64) -> (Chain, ContractId, [MemberId; 5]) {
    let (s, w, k, x, y, b) = (0u64, 1u64, 2u64, 3u64, 4u64, 5u64);
    let mut c = Chain::founded_with(&[10_000.0, 10_000.0], 4);
    c.st.params.lapse = true;
    c.back(s, k, taken);
    let row = c.lend(x, k, taken);
    assert!(c.st.contracts[&row].covered && c.st.contracts[&row].uncovered == 0, "covered on S's seed");
    let due = c.st.contracts[&row].maturity_epoch;
    c.goto(due + 1);
    let leg = c.st.members[&s].legs[0].0;
    assert_eq!(c.st.contracts[&leg].outstanding, State::to_minor(taken), "S owes the whole of it as a leg");
    let date = c.st.contracts[&leg].maturity_epoch;
    c.goto(date);
    (c, leg, [s, w, x, y, b])
}

/// Y proposes raising its own seed by 100, W paying for the write; W assents.
/// Whether W's assent alone enacted it.
fn w_alone_carries_an_amendment(c: &mut Chain) -> bool {
    let (w, y) = (1u64, 4u64);
    let pid = c.st.next_proposal;
    c.ok(
        Tx::Propose { author: y, kind: ProposalKind::SeedAmendment { amount: 100.0 } },
        &[key(y as usize), key(w as usize)],
    );
    c.ok(Tx::Assent { member: w, proposal: pid }, &[key(w as usize)]);
    c.st.proposals[&pid].enacted
}

/// **A seed member whose levy debt stands unpaid three terms past its date
/// votes with what is left.** S's own key takes 9,950 of goods on S's seed and
/// never pays, and S lets the leg fall due: the levy lends it over the next
/// term. Inside its term, and inside the three terms after the leg's date, S
/// votes with its whole declaration: W's half of the seed carries no
/// two-thirds act alone. A day past them, S votes with the 50 its unpaid levy
/// debt leaves, in the base as in the count, and W's assent alone carries a
/// seed amendment. S sells 9,950, its receipt pays the levy back, and its
/// weight is back the same day: W alone carries nothing again. A founder the
/// levy debt has taken whole is refused an assent, as anybody outside the
/// electorate is. The declaration keeps everything else: S's seed still
/// stands at 10,000 throughout, while the amendment rate is measured on the
/// live seed, so the hollow part widens no door.
///
/// Mutations that bite: read the declaration in `apply::governance_mass`
/// (`seed_members.get`, as before the live seed); W alone carries nothing a
/// day past the grace either. Measure `seed::rate_base` on the declarations;
/// an amendment of 300 is admitted where the live roll admits 201.
#[test]
fn a_seed_member_whose_levy_debt_stands_three_terms_past_its_date_votes_with_what_is_left() {
    let (mut c, leg, [s, w, _, y, b]) = a_founder_that_never_repays(9_950.0);
    let term = c.st.params.min_maturity_epochs;
    let date = c.st.contracts[&leg].maturity_epoch;
    assert_eq!(c.st.live_seed_minor(s), State::to_minor(10_000.0), "inside its term S votes whole");

    c.goto(date + edet_kernel::constants::LEVY_FRANCHISE_TERMS * term);
    assert_eq!(c.st.contracts[&leg].owed, Owed::Levy, "the levy lent the leg over the term after its date");
    assert_eq!(c.st.live_seed_minor(s), State::to_minor(10_000.0), "and inside the grace S still votes whole");
    assert!(!w_alone_carries_an_amendment(&mut c), "so half the seed carries no two-thirds act");

    c.goto(c.st.epoch + 1);
    assert_eq!(c.st.live_seed_minor(s), State::to_minor(50.0), "a day past it, S votes with what is left");
    assert_eq!(c.st.seed_members[&s], State::to_minor(10_000.0), "its declaration standing");
    assert!(w_alone_carries_an_amendment(&mut c), "and W's assent alone carries the amendment");
    assert_eq!(c.st.seed_members.get(&y), Some(&State::to_minor(100.0)));
    // The rate is measured on the live seed too: a fiftieth of 10,050 is
    // 201, and a hollow 9,950 widens no door.
    c.err(
        Tx::Propose { author: y, kind: ProposalKind::SeedAmendment { amount: 300.0 } },
        &[key(y as usize), key(w as usize)],
        ET_SEED_RATE,
    );

    // S sells to B, whom W backs now, and its receipt pays the levy back.
    c.back(w, b, 10_000.0);
    c.lend(s, b, 9_950.0);
    assert_eq!(c.st.contracts[&leg].lent, 0, "S paid back what the levy lent");
    assert_eq!(c.st.live_seed_minor(s), State::to_minor(10_000.0), "and its weight is back");
    assert!(!w_alone_carries_an_amendment(&mut c), "W alone carries nothing again");
}

/// **A founder its levy debt has taken whole is refused an assent.** The
/// scene above with all 10,000 taken: past the grace S's live seed is
/// nothing, and its assent is refused `ET-GOV-007`, as an assent from outside
/// the electorate is.
#[test]
fn a_founder_its_levy_debt_has_taken_whole_is_refused_an_assent() {
    let (mut c, leg, [s, w, _, y, _]) = a_founder_that_never_repays(10_000.0);
    let term = c.st.params.min_maturity_epochs;
    let date = c.st.contracts[&leg].maturity_epoch;
    c.goto(date + edet_kernel::constants::LEVY_FRANCHISE_TERMS * term + 1);
    assert_eq!(c.st.live_seed_minor(s), 0);
    let pid = c.st.next_proposal;
    c.ok(
        Tx::Propose { author: y, kind: ProposalKind::SeedAmendment { amount: 100.0 } },
        &[key(y as usize), key(w as usize)],
    );
    c.err(Tx::Assent { member: s, proposal: pid }, &[key(s as usize)], ET_GOV_NO_MANDATE);
}

/// Propose `kind` as `author` and assent it by each of `by`; whether it enacted.
fn carried(c: &mut Chain, author: MemberId, kind: ProposalKind, by: &[MemberId]) -> bool {
    let pid = c.st.next_proposal;
    c.ok(Tx::Propose { author, kind }, &[key(author as usize)]);
    for &m in by {
        if c.st.proposals[&pid].enacted {
            break;
        }
        c.ok(Tx::Assent { member: m, proposal: pid }, &[key(m as usize)]);
    }
    c.st.proposals[&pid].enacted
}

/// **Two thirds guards nothing against the founders.** Of four equal founders,
/// each a validator, three hold three quarters: they remove the fourth from
/// the validator set and suspend it now that it holds no power. Two of them
/// are exactly two thirds of the seed other than a third's, and a tie raises
/// nobody. Of five equal founders, three hold three fifths and cannot remove
/// the fifth. So a community founds with five or more, none holding a third.
///
/// Four equal founders have no coalition between a half and two thirds, so
/// which bar a suspension answers to is held by
/// `suspending_a_member_who_is_not_a_validator_takes_the_ordinary_bar`.
///
/// Mutation that bites: compare the bar inclusively in `apply::standing`;
/// two of the rest raise one of the three.
#[test]
fn three_of_four_equal_founders_own_the_ledger_and_three_of_five_do_not() {
    let mut four = Chain::founded(4, 0);
    for i in 0..4 {
        four.validator(i);
    }
    let three = [0u64, 1, 2];
    assert!(carried(&mut four, 0, ProposalKind::ValidatorPower { member: 3, power: 0 }, &three), "the fourth removed");
    assert!(!carried(&mut four, 0, ProposalKind::Suspend { member: 3 }, &[0, 1]), "half the seed is a tie");
    assert!(carried(&mut four, 0, ProposalKind::Suspend { member: 3 }, &three), "then suspended by the three");
    assert_eq!(four.status(3), MemberStatus::Suspended);
    assert!(
        !carried(&mut four, 0, ProposalKind::SeedAmendment { amount: 200.0 }, &[1, 2]),
        "two of the rest are exactly two thirds of it, and raise nobody"
    );

    let mut five = Chain::founded(5, 0);
    for i in 0..5 {
        five.validator(i);
    }
    assert!(
        !carried(&mut five, 0, ProposalKind::ValidatorPower { member: 4, power: 0 }, &three),
        "three of five hold three fifths, short of two thirds"
    );
}

// --------------------------------------------------------------- silence --

/// A seed member signs a transition that changes nothing: it restates its
/// declaration, a bonded write that applies.
fn sign(c: &mut Chain, m: MemberId) {
    let seed = State::from_minor(c.st.seed_members[&m]);
    c.ok(Tx::DeclareSeed { member: m, seed }, &[key(m as usize)]);
}

/// How long a seed member may go without a signature: twelve of the chain's
/// terms.
fn silence(c: &Chain) -> u64 {
    edet_kernel::constants::FRANCHISE_SILENCE_TERMS * c.st.params.min_maturity_epochs
}

/// A two-thirds act: sealing amounts, the visibility policy.
fn seal() -> ProposalKind {
    ProposalKind::ParamChange { key: ParamKey::SealAmounts, value: 1.0 }
}

/// The silence scene: founders A and B at 3,000, C at 1,000 and D at 3,000.
/// The first block stamps all four at epoch 1; A, B and C sign at epoch 200,
/// A proposing the two-thirds act and assenting it; D never signs again.
/// Returns the chain at epoch 200 and the proposal.
fn a_founder_gone_silent() -> (Chain, ProposalId) {
    let mut c = Chain::founded_with(&[3_000.0, 3_000.0, 1_000.0, 3_000.0], 0);
    c.st.params.seal_amounts = 0.0;
    c.goto(1);
    for f in 0..4u64 {
        assert_eq!(c.st.members[&f].last_signed_epoch, 1, "the first block stamps every founder");
    }
    c.goto(200);
    let pid = c.st.next_proposal;
    c.ok(Tx::Propose { author: 0, kind: seal() }, &[key(0)]);
    c.ok(Tx::Assent { member: 0, proposal: pid }, &[key(0)]);
    sign(&mut c, 1);
    sign(&mut c, 2);
    (c, pid)
}

/// The epochs an act carried only by silence waits: three of the chain's
/// terms.
fn wait(c: &Chain) -> u64 {
    edet_kernel::constants::LEVY_FRANCHISE_TERMS * c.st.params.min_maturity_epochs
}

/// **A founder silent for twelve terms blocks a two-thirds act no more, three
/// terms after the act first carries by its silence.** D holds three tenths
/// of the seed and signs nothing after the first block. On the last epoch of
/// its window it votes whole: B's assent beside A's makes 6,000 of 10,000,
/// short of two thirds. A day later D votes with nothing, out of the count and
/// out of the base, and the same assent carries the act on 6,000 of the 7,000
/// that signed; with D's silence set aside it is still 6,000 of 10,000, so the
/// assent is recorded, nothing is enacted, and the wait starts that day. The
/// act takes effect at the boundary three terms on, with no assent, and not a
/// day before. D's declaration stands throughout.
///
/// Mutations that bite: drop the silence test from `State::live_seed_minor`;
/// D stands in the base for ever and the act never carries. Read only the
/// live bar in `apply::standing`; B's assent enacts the act that day. End the
/// wait one boundary late in `apply::wait_on_silence` (`>` for `>=`); it is
/// not enacted three terms on.
#[test]
fn a_founder_silent_for_twelve_terms_blocks_a_two_thirds_act_no_more_after_three_terms() {
    let (mut c, pid) = a_founder_gone_silent();
    let (b, d) = (1u64, 3u64);
    let w = silence(&c);
    c.goto(1 + w);
    assert_eq!(c.st.vote_lapses_at(d), Some(1 + w));
    assert_eq!(c.st.live_seed_minor(d), State::to_minor(3_000.0), "the last epoch of its window, D votes whole");
    let mut control = c.clone_for_control();
    control.ok(Tx::Assent { member: b, proposal: pid }, &[key(b as usize)]);
    assert!(!control.st.proposals[&pid].enacted, "6,000 of 10,000 is short of two thirds");
    assert_eq!(control.st.proposals[&pid].waits_from, None, "and nothing waits");

    c.goto(2 + w);
    assert_eq!(c.st.live_seed_minor(d), 0, "a day past it, D votes with nothing");
    assert_eq!(c.st.seed_members[&d], State::to_minor(3_000.0), "its declaration standing");
    c.ok(Tx::Assent { member: b, proposal: pid }, &[key(b as usize)]);
    assert!(!c.st.proposals[&pid].enacted, "6,000 of 7,000 carries it only by D's silence");
    assert_eq!(c.st.proposals[&pid].waits_from, Some(2 + w), "so its wait starts with the assent");
    assert_eq!(c.st.params.seal_amounts, 0.0);

    c.goto(2 + w + wait(&c) - 1);
    assert!(!c.st.proposals[&pid].enacted, "the day before its three terms are up it still waits");
    c.goto(2 + w + wait(&c));
    assert!(c.st.proposals[&pid].enacted, "and the boundary three terms on enacts it");
    assert_eq!(c.st.proposals[&pid].waits_from, Some(2 + w), "the row keeps the record that it waited");
    assert_eq!(c.st.params.seal_amounts, 1.0);
}

/// **An act carried with silence set aside enacts at the assent, as it always
/// has.** D has lapsed, and A, B and C hold 7,000 of the 10,000 declared: past
/// two thirds on the live roll and on the declarations alike, so C's assent
/// enacts the act there and then, and nothing waits.
///
/// Mutation that bites: in `apply::standing`, call the act carried by silence
/// whenever any seed member's vote has lapsed; C's assent starts a wait
/// instead.
#[test]
fn an_act_carried_with_silence_set_aside_enacts_at_the_assent() {
    let (mut c, pid) = a_founder_gone_silent();
    let (b, cc, d) = (1u64, 2u64, 3u64);
    c.goto(2 + silence(&c));
    assert_eq!(c.st.live_seed_minor(d), 0, "D has lapsed");
    c.ok(Tx::Assent { member: cc, proposal: pid }, &[key(cc as usize)]);
    assert!(!c.st.proposals[&pid].enacted, "4,000 of 7,000 is short of two thirds");
    assert_eq!(c.st.proposals[&pid].waits_from, None);
    c.ok(Tx::Assent { member: b, proposal: pid }, &[key(b as usize)]);
    assert!(c.st.proposals[&pid].enacted, "7,000 of 10,000 carries it whoever is silent");
    assert_eq!(c.st.proposals[&pid].waits_from, None, "and it never waited");
    assert_eq!(c.st.params.seal_amounts, 1.0);
}

/// **A lapsed member's signature during the wait clears it, and the act does
/// not take effect.** B's assent starts the wait as above; a term in, D
/// restates its declaration, a signature that changes nothing else, and votes
/// whole again: at the next boundary 6,000 of 10,000 is short of two thirds,
/// the wait is cleared, and at the day it would have ended nothing is
/// enacted.
///
/// Mutation that bites: in `apply::wait_on_silence`, leave the wait standing
/// where the live roll no longer carries the act (the `Standing::Short` arm);
/// D's signature clears nothing.
#[test]
fn a_lapsed_members_signature_during_the_wait_clears_it_and_the_act_does_not_enact() {
    let (mut c, pid) = a_founder_gone_silent();
    let (b, d) = (1u64, 3u64);
    let start = 2 + silence(&c);
    c.goto(start);
    c.ok(Tx::Assent { member: b, proposal: pid }, &[key(b as usize)]);
    assert_eq!(c.st.proposals[&pid].waits_from, Some(start));

    let term = c.st.params.min_maturity_epochs;
    c.goto(start + term);
    sign(&mut c, d);
    assert_eq!(c.st.live_seed_minor(d), State::to_minor(3_000.0), "D's signature counts its vote again");
    c.goto(start + term + 1);
    assert_eq!(c.st.proposals[&pid].waits_from, None, "the next boundary clears the wait");
    c.goto(start + wait(&c));
    assert!(!c.st.proposals[&pid].enacted, "and nothing takes effect the day it would have");
    assert_eq!(c.st.params.seal_amounts, 0.0);
}

/// **A fresh wait starts when the act carries by silence again, and runs its
/// own three terms.** A RiskK change carried at the ordinary bar by A and C,
/// 4,000 of the seed: short while every founder votes. B signs at epoch 100,
/// D last at the first block, so D lapses first, at 362, and the change
/// carries on 4,000 of the 7,000 left, by D's silence: its wait starts there.
/// D signs and clears it. B lapses at 461 and the change carries by silence
/// once more, on 4,000 of 7,000 again: a fresh wait starts at that boundary,
/// with no assent, it is not enacted on the old wait's clock, and it takes
/// effect three terms after the fresh start.
///
/// Mutation that bites: in `apply::wait_on_silence`, leave the wait standing
/// when the live roll no longer carries the act; the old start survives and
/// the change is enacted the day B lapses.
#[test]
fn a_fresh_wait_starts_when_the_act_carries_by_silence_again() {
    let (a, b, cc, d) = (0u64, 1u64, 2u64, 3u64);
    let mut c = Chain::founded_with(&[3_000.0, 3_000.0, 1_000.0, 3_000.0], 0);
    c.goto(1);
    c.goto(100);
    sign(&mut c, b);
    c.goto(300);
    let pid = c.st.next_proposal;
    c.ok(
        Tx::Propose { author: a, kind: ProposalKind::ParamChange { key: ParamKey::RiskK, value: 1.25 } },
        &[key(a as usize)],
    );
    c.ok(Tx::Assent { member: a, proposal: pid }, &[key(a as usize)]);
    c.ok(Tx::Assent { member: cc, proposal: pid }, &[key(cc as usize)]);
    assert_eq!(c.st.proposals[&pid].waits_from, None, "4,000 of 10,000 is short of a half");

    let first = 2 + silence(&c);
    c.goto(first);
    assert_eq!(c.st.live_seed_minor(d), 0, "D lapses first");
    assert_eq!(c.st.proposals[&pid].waits_from, Some(first), "and the change carries by its silence");
    c.goto(first + 18);
    sign(&mut c, d);
    c.goto(first + 19);
    assert_eq!(c.st.proposals[&pid].waits_from, None, "D's signature cleared it");

    let again = 101 + silence(&c);
    c.goto(again - 1);
    assert_eq!(c.st.proposals[&pid].waits_from, None, "B still votes on the last day of its window");
    c.goto(again);
    assert_eq!(c.st.live_seed_minor(b), 0, "B has lapsed");
    assert_eq!(c.st.proposals[&pid].waits_from, Some(again), "and a fresh wait starts at that boundary");
    assert!(again >= first + wait(&c), "fixture: the old wait's clock has run");
    assert!(!c.st.proposals[&pid].enacted, "not enacted on the old wait's clock");
    c.goto(again + wait(&c) - 1);
    assert!(!c.st.proposals[&pid].enacted);
    c.goto(again + wait(&c));
    assert!(c.st.proposals[&pid].enacted, "three terms after the fresh start");
    assert_eq!(c.st.params.risk_k, 1.25);
}

/// **Members lapsing into a carried act start its wait with no assent.** A and
/// B assent the two-thirds act on the day they sign last before D's window
/// runs out: 6,000 of 10,000, short. Nobody assents after; at the boundary D
/// lapses the live roll carries it on 6,000 of 7,000 by D's silence alone,
/// and the wait starts there. Three terms on it takes effect.
///
/// Mutation that bites: drop the `(Standing::BySilence, None)` arm of
/// `apply::wait_on_silence`; nothing starts the wait and the act never takes
/// effect without another assent.
#[test]
fn members_lapsing_into_a_carried_act_start_its_wait_with_no_assent() {
    let (mut c, pid) = a_founder_gone_silent();
    let (b, d) = (1u64, 3u64);
    c.ok(Tx::Assent { member: b, proposal: pid }, &[key(b as usize)]);
    assert!(!c.st.proposals[&pid].enacted, "6,000 of 10,000 is short");
    let lapse = 2 + silence(&c);
    c.goto(lapse - 1);
    assert_eq!(c.st.proposals[&pid].waits_from, None);
    c.goto(lapse);
    assert_eq!(c.st.live_seed_minor(d), 0);
    assert_eq!(c.st.proposals[&pid].waits_from, Some(lapse), "the boundary D lapses at starts the wait");
    c.goto(lapse + wait(&c));
    assert!(c.st.proposals[&pid].enacted, "and three terms on it takes effect");
    assert_eq!(c.st.params.seal_amounts, 1.0);
}

/// **A guard refusing at the end of the wait leaves it waiting, and it takes
/// effect at the first boundary the guard allows.** A RiskK change carried by
/// A and C on 4,000 of the 7,000 that signed, with D silent: over half on the
/// live roll and 4,000 of 10,000 with silence set aside, so it waits. A term
/// in, A, B and C enact another RiskK change outright, and its cooldown runs
/// past the first wait's end: at that boundary the enactment is refused, the
/// wait stands, and the change takes effect the day the cooldown lets it.
///
/// Mutations that bite: in `apply::wait_on_silence`, enact without
/// `apply::enactment_holds`; the first change is enacted inside the cooldown.
/// Clear the wait where a guard refuses; it never takes effect.
#[test]
fn a_guard_refusing_at_the_end_of_the_wait_leaves_it_waiting_until_it_allows() {
    let (mut c, _) = a_founder_gone_silent();
    let (a, b, cc) = (0u64, 1u64, 2u64);
    let risk = |value: f64| ProposalKind::ParamChange { key: ParamKey::RiskK, value };
    let start = 2 + silence(&c);
    c.goto(start);
    let first = c.st.next_proposal;
    c.ok(Tx::Propose { author: a, kind: risk(1.25) }, &[key(a as usize)]);
    c.ok(Tx::Assent { member: a, proposal: first }, &[key(a as usize)]);
    c.ok(Tx::Assent { member: cc, proposal: first }, &[key(cc as usize)]);
    assert_eq!(c.st.proposals[&first].waits_from, Some(start), "4,000 of 7,000 carries it by D's silence");

    let term = c.st.params.min_maturity_epochs;
    c.goto(start + term);
    assert!(carried(&mut c, a, risk(1.5), &[a, b, cc]), "7,000 of 10,000 enacts the second outright");
    let cooled = start + term + c.st.params.gov_cooldown_epochs;
    assert!(cooled > start + wait(&c), "fixture: the cooldown runs past the first wait's end");

    c.goto(start + wait(&c));
    assert!(!c.st.proposals[&first].enacted, "refused inside the cooldown");
    assert_eq!(c.st.proposals[&first].waits_from, Some(start), "its wait standing");
    assert_eq!(c.st.params.risk_k, 1.5);
    c.goto(cooled - 1);
    assert!(!c.st.proposals[&first].enacted);
    c.goto(cooled);
    assert!(c.st.proposals[&first].enacted, "the first boundary the cooldown allows enacts it");
    assert_eq!(c.st.params.risk_k, 1.25);
}

/// **Retention never drops a waiting proposal.** On a chain whose term is 200
/// epochs three terms are 600, longer than the 365 a proposal is kept from
/// the epoch it opened. A and B put a two-thirds act on the record a hundred
/// epochs before D's twelve terms of silence run out; the wait starts the day
/// D lapses, and the proposal is kept past its retention through the
/// boundary that enacts it.
///
/// Mutation that bites: count the retention from `opened_epoch` alone in
/// `apply::prune_closed_rows`; the proposal is dropped a year after it opened
/// and the act never takes effect.
#[test]
fn retention_never_drops_a_waiting_proposal() {
    let (a, b, cc, d) = (0u64, 1u64, 2u64, 3u64);
    let mut c = Chain::founded_with(&[3_000.0, 3_000.0, 1_000.0, 3_000.0], 0);
    c.st.params.seal_amounts = 0.0;
    c.st.params.min_maturity_epochs = 200;
    c.goto(1);
    let lapse = 2 + silence(&c);
    let opened = lapse - 100;
    c.goto(opened);
    let pid = c.st.next_proposal;
    c.ok(Tx::Propose { author: a, kind: seal() }, &[key(a as usize)]);
    c.ok(Tx::Assent { member: a, proposal: pid }, &[key(a as usize)]);
    c.ok(Tx::Assent { member: b, proposal: pid }, &[key(b as usize)]);
    sign(&mut c, cc);
    c.goto(lapse);
    assert_eq!(c.st.live_seed_minor(d), 0);
    assert_eq!(c.st.proposals[&pid].waits_from, Some(lapse));
    let end = lapse + wait(&c);
    assert!(end > opened + edet_kernel::constants::PROPOSAL_RETENTION_EPOCHS, "fixture: the wait outlives retention");
    c.goto(opened + edet_kernel::constants::PROPOSAL_RETENTION_EPOCHS + 1);
    assert!(c.st.proposals.contains_key(&pid), "kept past its retention while it waits");
    c.goto(end - 1);
    assert!(c.st.proposals.get(&pid).is_some_and(|p| !p.enacted), "to the last day of its wait");
    c.goto(end);
    assert_eq!(c.st.params.seal_amounts, 1.0, "and enacted at its end");
    assert!(c.st.proposals[&pid].enacted, "its row the record of it");
}

/// **An act enacted at a boundary leaves its record.** No transaction in any
/// block carries a boundary enactment, so the proposal's row is its only
/// trace. A and B put a two-thirds act on the record 300 epochs before D's
/// silence carries it; it waits from that boundary and is enacted at the
/// boundary three terms on, by then more than the 365 epochs a proposal is
/// kept from its opening. It is still there the next day, enacted, with the
/// epoch its wait started, and a retention past the end of its wait; the day
/// after that it is gone.
///
/// Mutations that bite: clear `waits_from` in `apply::enact`, or count the
/// retention from `opened_epoch` alone in `apply::prune_closed_rows`; the
/// enacted proposal is gone the day it takes effect.
#[test]
fn an_act_enacted_at_a_boundary_stays_on_the_record_a_retention_past_its_wait() {
    let (a, b, cc, d) = (0u64, 1u64, 2u64, 3u64);
    let retention = edet_kernel::constants::PROPOSAL_RETENTION_EPOCHS;
    let mut c = Chain::founded_with(&[3_000.0, 3_000.0, 1_000.0, 3_000.0], 0);
    c.st.params.seal_amounts = 0.0;
    c.goto(1);
    let lapse = 2 + silence(&c);
    let opened = lapse - 300;
    c.goto(opened);
    let pid = c.st.next_proposal;
    c.ok(Tx::Propose { author: a, kind: seal() }, &[key(a as usize)]);
    c.ok(Tx::Assent { member: a, proposal: pid }, &[key(a as usize)]);
    c.ok(Tx::Assent { member: b, proposal: pid }, &[key(b as usize)]);
    // A, B and C sign again before their own windows run out; D never does.
    c.goto(lapse - 10);
    for m in [a, b, cc] {
        sign(&mut c, m);
    }
    c.goto(lapse);
    assert_eq!(c.st.live_seed_minor(d), 0);
    assert_eq!(c.st.proposals[&pid].waits_from, Some(lapse), "D's silence starts the wait");
    let end = lapse + wait(&c);
    assert!(end > opened + retention, "fixture: it takes effect past a retention from its opening");
    c.goto(end);
    assert_eq!(c.st.params.seal_amounts, 1.0, "enacted at the boundary its wait ends at");
    c.goto(end + 1);
    let p = c.st.proposals.get(&pid).expect("still on the record the next day");
    assert!(p.enacted);
    assert_eq!(p.waits_from, Some(lapse), "with the epoch its wait started");
    c.goto(end + retention);
    assert!(c.st.proposals.contains_key(&pid), "a retention past the end of its wait");
    c.goto(end + retention + 1);
    assert!(!c.st.proposals.contains_key(&pid), "and not a day more");
}

/// **The author may withdraw a proposal while it waits.** Withdrawn the day
/// after its wait starts, it is gone, and nothing takes effect three terms
/// on.
///
/// Mutation that bites: refuse `Withdraw` of a proposal with a wait in
/// `apply::withdraw`; the author cannot take it back.
#[test]
fn the_author_may_withdraw_a_proposal_while_it_waits() {
    let (mut c, pid) = a_founder_gone_silent();
    let (a, b) = (0u64, 1u64);
    let start = 2 + silence(&c);
    c.goto(start);
    c.ok(Tx::Assent { member: b, proposal: pid }, &[key(b as usize)]);
    assert_eq!(c.st.proposals[&pid].waits_from, Some(start));
    c.goto(start + 1);
    c.ok(Tx::Withdraw { author: a, proposal: pid }, &[key(a as usize)]);
    assert!(!c.st.proposals.contains_key(&pid), "withdrawn while it waits");
    c.goto(start + wait(&c));
    assert_eq!(c.st.params.seal_amounts, 0.0, "and nothing takes effect");
}

/// **A silent founder's next signature restores its weight at once.** Past its
/// window D restates its declaration, and votes whole in that same epoch: A
/// and B carry no two-thirds act again.
///
/// Mutation that bites: drop `stamp_signers` from `apply::apply_with_cache`;
/// D's restatement restores nothing and A and B carry the act.
#[test]
fn a_silent_founders_next_signature_restores_its_weight_at_once() {
    let (mut c, _) = a_founder_gone_silent();
    let d = 3u64;
    let w = silence(&c);
    c.goto(2 + w);
    assert_eq!(c.st.live_seed_minor(d), 0);
    sign(&mut c, d);
    assert_eq!(c.st.members[&d].last_signed_epoch, 2 + w);
    assert_eq!(c.st.live_seed_minor(d), State::to_minor(3_000.0), "its signature restores it the same epoch");
    assert!(!carried(&mut c, 0, seal(), &[0, 1]), "and A and B carry no two-thirds act");
}

/// **A founder inside its window votes whole, to the last epoch.** D signs at
/// epoch 100: its vote stands through epoch 100 + 360 and lapses at the next,
/// whatever it declared.
#[test]
fn a_founder_inside_its_window_votes_whole() {
    let mut c = Chain::founded(4, 0);
    let d = 3u64;
    c.goto(100);
    sign(&mut c, d);
    let w = silence(&c);
    assert_eq!(w, 360, "twelve terms of 30");
    for e in [101, 100 + w / 2, 100 + w] {
        c.goto(e);
        assert_eq!(c.st.live_seed_minor(d), State::to_minor(SEED), "epoch {e}: inside the window");
    }
    c.goto(101 + w);
    assert_eq!(c.st.live_seed_minor(d), 0, "past it");
}

/// **An assent is the signature that restores a lapsed vote**, decided: the
/// founder signing it is not silent. D, past its window, assents A's ordinary
/// proposal and is weighed whole, in the count and in the base: 6,000 of
/// 10,000 carries a half. Refused, an envelope restores nothing: D's assent to
/// its own seed amendment (`ET-SED-002`), refused after the stamp, leaves it
/// lapsed, and so does a write refused at dispatch.
///
/// Mutations that bite: stamp the assenter after the mandate test, or not at
/// all, in `apply::assent`; D is refused `ET-GOV-007`. Keep the stamp when the
/// assent is refused; D's own amendment restores it. Stamp the signers in
/// `apply::apply_with_cache` whatever the outcome; the refused write restores
/// it.
#[test]
fn a_lapsed_founders_assent_is_the_signature_that_restores_it() {
    let d = 3u64;
    let mut c = Chain::founded_with(&[3_000.0, 3_000.0, 1_000.0, 3_000.0], 0);
    c.goto(1);
    // D's own amendment, put on the record on the day it last signs.
    let own = c.st.next_proposal;
    c.ok(Tx::Propose { author: d, kind: ProposalKind::SeedAmendment { amount: 10.0 } }, &[key(d as usize)]);
    c.goto(200);
    for f in 0..3u64 {
        sign(&mut c, f);
    }
    let w = silence(&c);
    c.goto(2 + w);
    assert_eq!(c.st.live_seed_minor(d), 0, "D has lapsed");

    // Refused after the stamp: an author's assent to its own amendment.
    c.err(Tx::Assent { member: d, proposal: own }, &[key(d as usize)], ET_SEED_CONFLICTED);
    assert_eq!(c.st.members[&d].last_signed_epoch, 1, "a refused assent stamps nothing");
    assert_eq!(c.st.live_seed_minor(d), 0);
    // Refused at dispatch: a write naming a contract that is not there.
    assert_eq!(c.apply(common::bonded_dud(), &[key(d as usize)]), Err(Error(ET_CTR_UNKNOWN)));
    assert_eq!(c.st.live_seed_minor(d), 0, "nor does a refused write");

    // A's ordinary proposal: A alone is 3,000 of the 7,000 that signed.
    let pid = c.st.next_proposal;
    c.ok(Tx::Propose { author: 0, kind: ProposalKind::ParamChange { key: ParamKey::RiskK, value: 1.0 } }, &[key(0)]);
    c.ok(Tx::Assent { member: 0, proposal: pid }, &[key(0)]);
    assert!(!c.st.proposals[&pid].enacted, "3,000 of 7,000 is short of a half");
    c.ok(Tx::Assent { member: d, proposal: pid }, &[key(d as usize)]);
    assert!(c.st.proposals[&pid].enacted, "D's assent restores it and weighs it whole: 6,000 of 10,000");
    assert_eq!(c.st.members[&d].last_signed_epoch, 2 + w);
    assert_eq!(c.st.live_seed_minor(d), State::to_minor(3_000.0));
}

/// **A fresh chain's founders are not silenced by its first blocks' climb.**
/// Genesis seats them at epoch 0 and the clock is 20,000 days on: the first
/// block climbs as far as the clamp, 10,000, and the founders, never stamped,
/// read as signing now; the second reaches the wall clock and stamps them
/// there. Their window runs from 20,000.
///
/// Mutations that bite: stamp at the first advance from epoch 0, clamped or
/// not, in `State::begin_block`; every founder is stamped 10,000 and has
/// lapsed by 20,000. Read an unstamped row's epoch as 0 in
/// `State::vote_lapses_at`; every founder has lapsed in the climb.
#[test]
fn a_fresh_chains_founders_are_not_silenced_by_the_first_blocks_climb() {
    let mut c = Chain::founded(4, 0);
    let climb = edet_kernel::constants::epoch_start(20_000);
    c.begin(climb);
    assert_eq!(c.st.epoch, 10_000, "the first block climbs as far as the clamp");
    for f in 0..4u64 {
        assert_eq!(c.st.members[&f].last_signed_epoch, 0, "nobody is stamped mid-climb");
        assert_eq!(c.st.live_seed_minor(f), State::to_minor(SEED), "and nobody is silenced");
    }
    c.begin(climb + 1);
    assert_eq!(c.st.epoch, 20_000, "the second reaches the wall clock");
    let w = silence(&c);
    for f in 0..4u64 {
        assert_eq!(c.st.members[&f].last_signed_epoch, 20_000, "and stamps every founder there");
        assert_eq!(c.st.vote_lapses_at(f), Some(20_000 + w));
    }
    c.goto(20_000 + w);
    assert_eq!(c.st.live_external_minor(), State::to_minor(4.0 * SEED), "a year on they all still vote");
    c.goto(20_001 + w);
    assert_eq!(c.st.live_external_minor(), 0, "and a day later none of them, having signed nothing");
}

/// **A suspended founder's vote does not lapse, and reinstatement restarts
/// its window.** Suspension silences a voter without removing its weight, and
/// a suspended member may sign only a lowering of its seed, its exit or an
/// assent to its own reinstatement. D's seed is wholly drawn (X borrows the
/// whole 3,000 on D's stake), so even the lowering is refused; suspended on
/// half the seed and silent past twelve terms, D still stands in the base,
/// where A and B are short of two thirds, and its assent to its Unsuspend is
/// admitted. Reinstated at epoch 400, by A's assent and not its own, D's
/// window runs from there: it votes whole at 760 and lapses at 761.
///
/// Mutations that bite: drop the suspended clause from
/// `State::vote_lapses_at`; D has lapsed at 362 and A and B carry a
/// two-thirds act over it, the suspension having done what an election
/// could not. Drop the stamp from `Unsuspend`'s enactment; D's window runs
/// from its assent at 362 and it has lapsed by 760.
#[test]
fn a_suspended_founders_vote_does_not_lapse_and_reinstatement_restarts_its_window() {
    let (a, b, cc, d, x) = (0u64, 1u64, 2u64, 3u64, 4u64);
    let mut c = Chain::founded_with(&[3_000.0, 3_000.0, 1_000.0, 3_000.0], 1);
    c.st.params.seal_amounts = 0.0;
    c.goto(1);
    // D stands behind X for its whole seed, and X draws all of it.
    c.back(d, x, 3_000.0);
    let claim = c.st.next_contract;
    c.ok(
        Tx::Sale {
            seller: Party::Member(a),
            buyer: Party::Member(x),
            amount: 3_000.0,
            maturity_epochs: 364,
            arb: None,
            offline: None,
        },
        &[key(a as usize), key(x as usize)],
    );
    assert!(c.st.contracts[&claim].covered && c.st.contracts[&claim].uncovered == 0, "covered on D's seed");
    assert_eq!(c.st.seed_floor(d), c.st.seed_members[&d], "D's seed is wholly drawn");
    assert_eq!(c.st.members[&d].last_signed_epoch, 1, "and D signs nothing after epoch 1");

    c.goto(200);
    assert!(carried(&mut c, a, ProposalKind::Suspend { member: d }, &[a, b]), "half the seed suspends D");
    assert_eq!(c.st.members[&d].status, MemberStatus::Suspended);
    sign(&mut c, cc);
    let w = silence(&c);
    c.goto(2 + w);
    c.err(Tx::DeclareSeed { member: d, seed: 2_900.0 }, &[key(d as usize)], ET_SED_BELOW_COMMITTED);
    assert_eq!(c.st.members[&d].last_signed_epoch, 1, "silent a year, its lowering refused");
    assert_eq!(c.st.vote_lapses_at(d), None, "the clock does not run under a sanction");
    assert_eq!(c.st.live_seed_minor(d), State::to_minor(3_000.0), "so D still votes whole");
    assert_eq!(c.st.live_external_minor(), State::to_minor(10_000.0), "and stands in the base");
    assert!(!carried(&mut c, a, seal(), &[a, b]), "A and B are short of two thirds: 6,000 of 10,000");

    let back = c.st.next_proposal;
    c.ok(Tx::Propose { author: a, kind: ProposalKind::Unsuspend { member: d } }, &[key(a as usize)]);
    c.ok(Tx::Assent { member: d, proposal: back }, &[key(d as usize)]);
    assert!(!c.st.proposals[&back].enacted, "D's own assent is admitted, and alone carries nothing");
    // X repays, so no default lands on D before the rest of the scene.
    c.ok(
        Tx::Sale {
            seller: Party::Member(x),
            buyer: Party::Member(a),
            amount: 3_000.0,
            maturity_epochs: 0,
            arb: None,
            offline: None,
        },
        &[key(a as usize), key(x as usize)],
    );
    assert_eq!(c.st.contracts[&claim].outstanding, 0, "the claim is paid");

    c.goto(400);
    c.ok(Tx::Assent { member: a, proposal: back }, &[key(a as usize)]);
    assert!(c.st.proposals[&back].enacted, "A's assent reinstates D");
    assert_eq!(c.st.members[&d].status, MemberStatus::Active);
    assert_eq!(c.st.members[&d].last_signed_epoch, 400, "and the reinstatement starts D's window");
    c.goto(400 + w);
    assert_eq!(c.st.live_seed_minor(d), State::to_minor(3_000.0), "silent since, D votes whole a year on");
    c.goto(401 + w);
    assert_eq!(c.st.live_seed_minor(d), 0, "and lapses the day after");
}

/// The silence-of-the-others scene: founders A (the author), B, C and D, with
/// the first block stamping all four at epoch 1. A signs at the last epoch of
/// its window and nobody else signs again, so past `2 + silence` A alone
/// stands on the live roll. Returns the chain at that epoch.
fn every_other_founder_gone_silent() -> Chain {
    let mut c = Chain::founded_with(&[3_000.0, 3_000.0, 2_000.0, 2_000.0], 0);
    c.goto(1);
    c.goto(silence(&c));
    sign(&mut c, 0);
    c.goto(2 + silence(&c));
    for f in 1..4u64 {
        assert_eq!(c.st.live_seed_minor(f), 0, "founder {f} has lapsed");
    }
    assert_eq!(c.st.live_external_minor(), State::to_minor(3_000.0), "A alone stands on the live roll");
    c
}

/// **An act carried only by silence needs one assent.** The author of a seed
/// amendment abstains, so its bar is two thirds of the seed other than its
/// own: nothing once every other seed member has lapsed, and the assent of
/// nobody weighs nothing, so an amendment no seed member has assented never
/// clears it. B, C and D sign nothing for twelve terms; A queues three
/// amendments, each the most an epoch admits, and not one is assented. The
/// others' silence starts no wait and takes nothing into effect, through the
/// terms of the wait and the boundaries that would compound the queue. Then
/// B signs by assenting the first: B votes whole again, stands in A's base,
/// and the first alone waits three terms and takes effect; the other two,
/// with no assent, never do.
///
/// Mutation that bites: in `apply::standing`, drop the test for a live assent
/// from the live bar; the three are carried by silence on the first boundary
/// and compound one a boundary once the wait is out.
#[test]
fn an_amendment_carried_by_every_other_founders_silence_needs_one_assent() {
    let a = 0u64;
    let mut c = every_other_founder_gone_silent();
    let before = c.st.seed_members[&a];
    let start = c.st.epoch;
    let queue: Vec<ProposalId> = (0..3)
        .map(|_| {
            let amount = edet_state::seed::headroom(&c.st);
            let pid = c.st.next_proposal;
            c.ok(Tx::Propose { author: a, kind: ProposalKind::SeedAmendment { amount } }, &[key(a as usize)]);
            pid
        })
        .collect();
    let kind = c.st.proposals[&queue[0]].kind.clone();
    assert_eq!(edet_state::apply::adoption_threshold(&c.st, a, &kind), 0.0, "fixture: the bar is nothing");

    // Through the wait and the boundaries after it that would compound them.
    c.goto(start + wait(&c) + 6);
    for pid in &queue {
        assert_eq!(c.st.proposals[pid].waits_from, None, "proposal {pid}: the others' silence starts no wait");
        assert!(!c.st.proposals[pid].enacted, "proposal {pid}: nobody assented it");
    }
    assert_eq!(c.st.seed_members[&a], before, "and A's declaration has not moved");

    // One live assent from a seed member other than the author restores it.
    let b = 1u64;
    let at = c.st.epoch;
    c.ok(Tx::Assent { member: b, proposal: queue[0] }, &[key(b as usize)]);
    assert_eq!(c.st.proposals[&queue[0]].waits_from, Some(at), "B's assent carries it by the others' silence");
    assert!(!c.st.proposals[&queue[0]].enacted, "and it waits");
    c.goto(at + wait(&c) - 1);
    assert!(!c.st.proposals[&queue[0]].enacted, "the day before its three terms are up");
    c.goto(at + wait(&c));
    assert!(c.st.proposals[&queue[0]].enacted, "the boundary three terms on takes it effect");
    assert!(c.st.seed_members[&a] > before, "A is raised by the one that was assented");
    c.goto(at + wait(&c) + 6);
    for pid in &queue[1..] {
        assert_eq!(c.st.proposals[pid].waits_from, None, "proposal {pid}: still no wait");
        assert!(!c.st.proposals[pid].enacted, "proposal {pid}: still no assent");
    }
}

/// **A sole seed member is never raised on its own word, through the wait
/// either.** The author's assent is refused and a member holding no seed has
/// no mandate, so no amendment of a one-member roll has an assent to count:
/// none starts a wait or takes effect, however long the chain stands.
///
/// Mutation that bites: none of its own; it is the sole-member case of the
/// probe above, which it must not break (`a_sole_seed_member_cannot_raise_itself`
/// is the refusal of the assent).
#[test]
fn a_sole_seed_members_amendment_neither_waits_nor_takes_effect() {
    let mut c = Chain::founded(1, 1);
    let amount = edet_state::seed::headroom(&c.st);
    let pid = c.st.next_proposal;
    c.ok(Tx::Propose { author: 0, kind: ProposalKind::SeedAmendment { amount } }, &[key(0)]);
    c.goto(wait(&c) + 6);
    assert_eq!(c.st.proposals[&pid].waits_from, None);
    assert!(!c.st.proposals[&pid].enacted);
    assert_eq!(seed_of(&c, 0), SEED);
}

/// **An assent whose maker has since lapsed counts for nothing, so it is not
/// the one assent.** B assents A's amendment on the day it is put on the
/// record, while every founder votes: short of the bar, recorded. B signs
/// nothing after, A keeps signing, and twelve terms on B has lapsed: the live
/// roll is A alone, the bar is nothing, and the one recorded assent weighs
/// nothing on it. No wait starts. B signs again, its assent counts, and the
/// wait starts at the next boundary.
///
/// Mutation that bites: in `apply::standing`, test the assenting set for a
/// member other than the author and not for live weight; the recorded assent
/// of a member long silent starts the wait the day B lapses.
#[test]
fn an_assent_whose_maker_has_since_lapsed_is_not_the_one_assent() {
    let (a, b) = (0u64, 1u64);
    let mut c = Chain::founded_with(&[3_000.0, 3_000.0, 2_000.0, 2_000.0], 0);
    c.goto(1);
    let amount = edet_state::seed::headroom(&c.st);
    let pid = c.st.next_proposal;
    c.ok(Tx::Propose { author: a, kind: ProposalKind::SeedAmendment { amount } }, &[key(a as usize)]);
    c.ok(Tx::Assent { member: b, proposal: pid }, &[key(b as usize)]);
    assert!(!c.st.proposals[&pid].enacted, "3,000 of the 7,000 other than A's is short of two thirds");
    c.goto(silence(&c));
    sign(&mut c, a);
    let lapse = 2 + silence(&c);
    c.goto(lapse);
    assert_eq!(c.st.live_seed_minor(b), 0, "B has lapsed");
    assert_eq!(c.st.live_external_minor(), State::to_minor(3_000.0), "A alone stands on the live roll");
    assert_eq!(c.st.proposals[&pid].waits_from, None, "B's old assent starts no wait the day it lapses");
    c.goto(lapse + 2);
    assert_eq!(c.st.proposals[&pid].waits_from, None, "nor after it");

    sign(&mut c, b);
    assert_eq!(c.st.live_seed_minor(b), State::to_minor(3_000.0), "B signs and votes whole again");
    c.goto(lapse + 3);
    assert_eq!(c.st.proposals[&pid].waits_from, Some(lapse + 3), "its assent counts again, by the others' silence");
    assert!(!c.st.proposals[&pid].enacted);
}

/// **The author of an ordinary act is a seed member whose own assent counts.**
/// Only a seed amendment's author abstains. With B, C and D silent a year, A
/// proposes and assents an ordinary change: carried by their silence, it
/// waits three terms and takes effect, as in the silence scene.
///
/// Mutation that bites: in `apply::standing`, require an assent of a member
/// other than the author whatever the kind; A's change never takes effect.
#[test]
fn the_author_of_an_ordinary_act_assents_it_as_a_seed_member() {
    let a = 0u64;
    let mut c = every_other_founder_gone_silent();
    let pid = c.st.next_proposal;
    c.ok(
        Tx::Propose { author: a, kind: ProposalKind::ParamChange { key: ParamKey::RiskK, value: 1.25 } },
        &[key(a as usize)],
    );
    let start = c.st.epoch;
    c.ok(Tx::Assent { member: a, proposal: pid }, &[key(a as usize)]);
    assert_eq!(c.st.proposals[&pid].waits_from, Some(start), "A alone carries it by the others' silence");
    c.goto(start + wait(&c));
    assert!(c.st.proposals[&pid].enacted);
    assert_eq!(c.st.params.risk_k, 1.25);
}
