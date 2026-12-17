"""The §Security claims, probed against the reference implementation.

These are not the kernel's own tests restated. They are the claims the design
MAKES, checked against an independent max-flow — so a claim that survives here
survived an implementation that shares no code with the one it is about.

Every probe asserts over a SET where the claim is about a set. Every defect this
model has carried was a bound asserted over a set and tested over a singleton,
and a per-account check passes in every one of them.
"""

from __future__ import annotations

import edet_ref as ref

SEED = 250_000
HONEST = 30_000  # 300.00, one ordinary trade


def founded(k):
    return {i: SEED for i in range(k)}


def back(edges, seeds, payer, debtor, n):
    """Payer backs debtor for everything they may confer."""
    ref.stake(edges, payer, debtor, 1 << 40, ref.conferrable(edges, {}, {}, seeds, payer, n))


def cut(edges, seeds, targets, n):
    return ref.capacity(edges, {}, {}, seeds, targets, n)


def minting_identities_confers_nothing():
    """Sixty keys minted BESIDE a backed set add nothing to what the set holds.

    Measured on sixty keys with no edges at all this would be the cut of an
    empty graph, which is zero by construction and says nothing. So the keys
    are embedded where an adversary would put them: a set S of ten members,
    each backed by one ordinary trade with a founder, stakes every key, and
    every key stakes S back, for three rounds at whatever each may confer.
    Each key then holds real capacity on its own, and the claim is about the
    SET: S together with its keys holds exactly what S held before a key was
    minted, and so does S — ten trades, well under the seed, so the equality is
    the cut's and not the seed's ceiling.
    """
    seeds, e, n = founded(6), {}, 200
    members = list(range(10, 20))
    for i, m in enumerate(members):
        ref.stake(e, i % 6, m, HONEST, ref.conferrable(e, {}, {}, seeds, i % 6, n))
    before = cut(e, seeds, members, n)
    assert before == len(members) * HONEST < sum(seeds.values())
    keys = list(range(100, 160))
    for _ in range(3):
        for i, k in enumerate(keys):
            back(e, seeds, members[i % len(members)], k, n)
            back(e, seeds, k, members[(i + 1) % len(members)], n)
    backed_alone = min(cut(e, seeds, [k], n) for k in keys)
    together = cut(e, seeds, members + keys, n)
    after = cut(e, seeds, members, n)
    return (
        backed_alone > 0 and together == before and after == before,
        f"60 keys each backed for at least {backed_alone}: S with its keys {together}, S alone {after}, S before {before}",
    )


def wash_trading_confers_nothing():
    seeds, e, n = founded(6), {}, 60
    for _ in range(1000):
        back(e, seeds, 40, 41, n)
        back(e, seeds, 41, 40, n)
    return cut(e, seeds, [40, 41], n) == 0, "2000 cycles between two accounts nobody backs"


def selling_confers_nothing():
    """Flow runs payer to debtor, so standing is evidence of having OWED and been paid down."""
    seeds, e, n = founded(6), {}, 120
    buyers = list(range(10, 30))
    for i, b in enumerate(buyers):
        back(e, seeds, i % 6, b, n)
    seller = 90
    for _ in range(100):
        for b in buyers:
            back(e, seeds, seller, b, n)
    before = cut(e, seeds, [seller], n)
    back(e, seeds, buyers[0], seller, n)  # one honoured purchase
    return before == 0 and cut(e, seeds, [seller], n) == SEED, "2000 sales then one purchase"


def one_seed_is_lent_once():
    ok = True
    for k in (2, 5, 20, 100):
        seeds, e, n = {0: SEED}, {}, k + 2
        for d in range(1, k + 1):
            back(e, seeds, 0, d, n)
        singles = all(cut(e, seeds, [d], n) == SEED for d in range(1, k + 1))
        together = cut(e, seeds, list(range(1, k + 1)), n) == SEED
        ok = ok and singles and together
    return ok, "k = 2, 5, 20, 100: each looks fully backed, together they are one seed"


def a_seed_member_is_bounded_by_what_they_declared():
    seeds, e, n = founded(6), {}, 80
    sybils = list(range(50, 70))
    for _ in range(50):
        for s in sybils:
            back(e, seeds, 0, s, n)
            back(e, seeds, s, 0, n)  # back-staking
    return cut(e, seeds, sybils, n) == SEED, "20 sybils, 50 rounds, with back-staking"


def a_coalition_cannot_seed_itself():
    """True, and it measures the DECLARERS. See the probe below for who the
    credit actually went to."""
    seeds, e, n = dict(founded(6)), {}, 80
    back(e, seeds, 0, 50, n)
    external = cut(e, seeds, [50], n)
    coalition = [50] + list(range(60, 75))
    ok = True
    for _ in range(8):
        for m in coalition:
            c = cut(e, seeds, [m], n)
            if c > 0 and m not in seeds:
                seeds[m] = c
        for m in coalition:
            for s in coalition:
                back(e, seeds, m, s, n)
        outside = {k: v for k, v in seeds.items() if k not in coalition}
        ok = ok and cut(e, outside, coalition, n) == external
    return ok, "8 rounds of self-appointment, pinned at external backing"


def a_coalition_cannot_seed_the_accounts_it_backs():
    """Seeding the accounts a coalition BACKS, measured against the reference.

    The probe above is true and answers about the wrong party. A coalition
    cannot seed ITSELF — a cut over a set draws only on seed members
    outside it — and a rule that let it declare against conferred capacity
    would let it seed the accounts it BACKS, which is where the credit
    goes. Twelve joiners wash-backing each other behind a seed of 100, each
    declaring the maximum its own capacity admits, then one fresh sybil apiece:
    the sybils' cut runs to 2,048x the seed, every unit of it covered by the
    ledger's own label, with every invariant satisfied.

    Measured both ways, because a rule has to be measured against the
    counterfactual: `declared` is the declarable rule, `seated` is the one this
    ledger runs (a seed is a source only where a ceremony put it). The claim
    is the second column, and the first is what says the scene is the one that
    matters.
    """
    seed = 10_000  # 100.00
    joiners = list(range(20, 32))
    sybils = list(range(40, 52))
    n = 200

    def build(internal_declarations):
        seeds, e = {0: seed}, {}
        back(e, seeds, 0, joiners[0], n)
        for i, j in enumerate(joiners):
            for prev in joiners[:i]:
                back(e, seeds, prev, j, n)
            if internal_declarations:
                c = cut(e, seeds, [j], n)
                if c > 0:
                    seeds[j] = c
        for j, sy in zip(joiners, sybils):
            back(e, seeds, j, sy, n)
        return seeds, e

    seed_d, e_d = build(True)
    seed_s, e_s = build(False)
    declared = cut(e_d, seed_d, sybils, n)
    seated = cut(e_s, seed_s, sybils, n)
    return (
        declared > 100 * seed and seated <= seed,
        f"12 joiners, 12 sybils on a seed of {seed}: declarable rule covers {declared} "
        f"({declared // seed}x), ceremony-seated rule covers {seated}",
    )


def usage_cannot_back_covered_credit():
    """Zero is absorbing: with no seed member, trade creates nothing, for ever."""
    seeds, e, n = {}, {}, 60
    for _ in range(500):
        back(e, seeds, 10, 11, n)
        back(e, seeds, 11, 12, n)
    return len(e) == 0 and cut(e, seeds, list(range(10, 13)), n) == 0, "1000 trades, no seed members"


def a_pool_funded_from_inside_relabels_the_seed():
    """A mutual pool funded by a levy on payments adds nothing to the seed.

    §Recourse's load-bearing measurement, and the paper had been citing it without
    a probe behind it. A levy is a share of a payment, and a payment is a
    signature, so the pool is funded by exactly the quantity
    `ass:free-signatures` says cannot back covered credit. Two halves:

    - **Founderless.** Nothing may be conferred, so nothing is staked, so the
      levy is a percentage of nothing — for ever, however much trade happens.
    - **Covered.** Measure the community WITH the pool in the target set: the
      cut is still exactly the seed. A pool funded from inside is a
      re-labelling of the seed rather than an addition to it, which is why
      retiring the ledger's loss pool cost the model nothing it had.
    """
    POOL = 900
    LEVY_NUM, LEVY_DEN = 1, 20

    def levy(edges, seeds, payer, debtor, n):
        """Pay payer->debtor, then stake the pool's share of it."""
        back(edges, seeds, payer, debtor, n)
        share = edges.get((payer, debtor), 0) * LEVY_NUM // LEVY_DEN
        ref.stake(edges, payer, POOL, share, ref.conferrable(edges, {}, {}, seeds, payer, n))

    # Founderless: 10,000 payments, and the pool is worth zero throughout.
    seeds, e, n = {}, {}, 1000
    for i in range(10_000):
        levy(e, seeds, 10 + (i % 5), 20 + (i % 7), n)
    founderless = cut(e, seeds, [POOL], n) == 0 and len(e) == 0

    # Covered: the pool accumulates real stake, and the community measured
    # TOGETHER WITH it still owes exactly the seed.
    seeds, e, n = founded(6), {}, 1000
    members = list(range(10, 30))
    for i, m in enumerate(members):
        back(e, seeds, i % 6, m, n)
    for i in range(10_000):
        levy(e, seeds, members[i % len(members)], members[(i + 1) % len(members)], n)
    funded = cut(e, seeds, [POOL], n) > 0
    seed = 6 * SEED
    together = cut(e, seeds, members + [POOL], n) == seed

    return (
        founderless and funded and together,
        f"10,000 levied payments: founderless pool 0; covered, members+pool = the seed {seed}",
    )


def one_ledger_hosts_many_communities():
    """The boundary between two communities is the absence of a path."""
    seeds, e, n = {0: SEED, 1: SEED}, {}, 40
    bakers, library = [10, 11], [20, 21]
    for m in bakers:
        back(e, seeds, 0, m, n)
    for m in library:
        back(e, seeds, 1, m, n)
    apart = cut(e, seeds, bakers, n) == SEED and cut(e, seeds, library, n) == SEED
    together = cut(e, seeds, bakers + library, n) == 2 * SEED
    back(e, seeds, bakers[0], library[0], n)  # one trade across
    joined = cut(e, seeds, library, n) > SEED
    return apart and together and joined, "two co-ops on one ledger, separate until they trade"


def decay_keeps_every_live_hold_carried():
    """Decay leaves every live hold still carried by the graph, as a SET.

    The floor is built into `ref.decay` — an arc never decays below what is
    reserved on it — so reading one arc back would restate the construction;
    the ledger's own statement of that, through the real transition function,
    is `crates/state/tests/model.rs::decay_cannot_release_live_collateral`.
    What this measures is the consequence the floor exists for and the arc
    rule does not state: after decay, the independent max-flow into the
    debtors TOGETHER still carries every hold reserved on them (invariant 4's
    witness stays feasible), over holds two hops long. And the counterfactual,
    so the scene is one where the floor is what does it: the same graph
    decayed with no floor carries well under what is held.
    """
    seeds, e, n = founded(6), {}, 60
    debtors = [20, 21]
    for u, mid, d in ((0, 10, 20), (1, 11, 21)):
        back(e, seeds, u, mid, n)
        back(e, seeds, mid, d, n)
    reserved, committed = {}, {}
    held = 0
    for d in debtors:
        h = ref.reserve(e, reserved, committed, seeds, d, n, 200_000)
        assert h is not None, "the scene must be able to reserve what it measures"
        held += ref.held_amount(h)
    floored, bare = dict(e), dict(e)
    floored_parts, bare_parts = {}, {}
    for _ in range(24):
        ref.decay(floored, reserved, 977, 1000, floored_parts)
        ref.decay(bare, {}, 977, 1000, bare_parts)
    carried = cut(floored, seeds, debtors, n)
    unfloored = cut(bare, seeds, debtors, n)
    return (
        carried >= held and unfloored < held,
        f"24 epochs, {held} held over two hops: the decayed graph carries {carried}, and {unfloored} without the floor",
    )


def a_colluder_passes_on_exactly_what_they_hold():
    """`cor:collusion`: a non-seeding colluder is a vertex separator.

    A claim's wording matching is not the same as its measurement existing, so
    this runs it rather than restating it.

    One honest 300 trade backs the colluder, who then puts everything they may
    confer behind forty accounts, which pump each other for eight rounds at
    whatever each may confer. Every path into the ring passes through the
    colluder, so the ring — measured as a SET, which is the quantifier the
    corollary uses — holds exactly what the colluder holds, and holds it
    however many accounts are in the ring and however large the stakes between
    them.
    """
    seeds, e, n = founded(6), {}, 200
    colluder, ring = 50, list(range(60, 100))
    ref.stake(e, 0, colluder, HONEST, ref.conferrable(e, {}, {}, seeds, 0, n))
    held = cut(e, seeds, [colluder], n)
    worst = 0
    for _ in range(8):
        confer = ref.conferrable(e, {}, {}, seeds, colluder, n)
        for a in ring:
            ref.stake(e, colluder, a, 1 << 40, confer)
        for a in ring:
            confer = ref.conferrable(e, {}, {}, seeds, a, n)
            for b in ring:
                ref.stake(e, a, b, 1 << 40, confer)
        worst = max(worst, cut(e, seeds, ring, n), cut(e, seeds, ring + [colluder], n))
    return (
        held == HONEST and worst == HONEST,
        f"own capacity {HONEST}, 40 accounts pumping 8 rounds: region capacity {worst}",
    )


def attacking_costs_what_participating_costs():
    """`cor:linear`: capacity extracted is linear in real backing, at 1.00x.

    The other claim the paper measured against a formulation that no longer
    exists. An adversary buys genuine relationships one at a time and spreads
    the proceeds over five keys; what the five hold TOGETHER is what was put
    behind them, at every k from 1 to 20. Splitting across identities is what
    the ratio is testing — a per-account reading would pass in a scene where
    the set overshot.
    """
    seeds, e, n = founded(6), {}, 200
    honest, keys = list(range(10, 30)), list(range(100, 105))
    for i, h in enumerate(honest):
        back(e, seeds, i % 6, h, n)
    ratios = set()
    for k in range(1, 21):
        h = honest[k - 1]
        ref.stake(e, h, keys[(k - 1) % len(keys)], HONEST, ref.conferrable(e, {}, {}, seeds, h, n))
        ratios.add(cut(e, seeds, keys, n) / (k * HONEST))
    return ratios == {1.0}, "1-20 genuine relationships across five keys: ratio 1.00"


def a_write_floor_is_not_spent_by_somebody_elses_credit():
    """`prop:write-floor` is GROSS of live credit.

    The floor is the max-flow over the arcs a ceremony seated, and a member's
    own debt and encumbrance come off it afterwards. Read on the RESIDUAL graph
    instead — which the implementation did, mirroring `conferrable`, where
    netting is the whole point — it also came off for everybody ELSE's debt, and
    a member's own came off twice.

    Measured here on the mathematics rather than on the ledger: two members
    backed identically by one small seed member, a second larger seed member
    that reaches neither, and one of the two draws its backer dry. Community
    utilisation **20%**; the other member has borrowed nothing.
    """
    seeds, e, n = {0: HONEST, 1: 4 * HONEST}, {}, 60
    external = dict(seeds)
    quiet, borrower = 10, 11
    for m in (quiet, borrower):
        ref.stake(e, 0, m, HONEST, ref.conferrable(e, {}, {}, seeds, 0, n))

    floor_before = ref.capacity(e, {}, {}, external, [quiet], n)
    held = ref.reserve(e, {}, {}, seeds, borrower, n, HONEST)
    reserved = {k: v for k, v in held["edges"].items()}
    committed = dict(held["seed"])
    assert ref.held_amount(held) == HONEST

    credit_after = ref.capacity(e, reserved, committed, seeds, [quiet], n)
    floor_after = ref.capacity(e, {}, {}, external, [quiet], n)
    floor_residual = ref.capacity(e, reserved, committed, external, [quiet], n)
    utilisation = sum(committed.values()) / sum(seeds.values())
    return (
        floor_before == floor_after == HONEST and credit_after == 0 and floor_residual == 0,
        f"utilisation {utilisation:.0%}: their credit {credit_after}, their floor {floor_after} "
        f"(residual reading gave {floor_residual})",
    )


def the_write_floor_gives_a_coalition_what_it_gives_honest_members():
    """§H's 1.00x parity, re-measured under the gross reading.

    §H moved the write floor off the declared seed because a chain of internal
    declarations doubled it per accomplice — 614,400 at twelve links against a
    real cut of 300. Taking the floor gross of live credit changes the netting
    and must not change that: the arcs it runs over are still the covered ones,
    so a declaration nobody covered is still worth nothing to it.

    **The ledger refuses those declarations outright**, so this is the second
    line rather than the first, and it is kept for exactly that reason: it
    models the door being open and shows the write floor holding anyway. `seeds`
    here is a rule the transition function does not implement, and `external`
    is the one it does.
    """
    ratios = set()
    for k in (3, 7, 12):
        seeds, e, n = founded(6), {}, 200
        external = dict(seeds)
        # The register's own construction: one honest round-trip seeds the head,
        # every accomplice after it is fake-backed by ALL the previous ones —
        # the fan-in is where the doubling came from, not the chain — and then
        # declares the maximum §Standing allows.
        chain = list(range(20, 20 + k))
        ref.stake(e, 0, chain[0], HONEST, ref.conferrable(e, {}, {}, seeds, 0, n))
        seeds[chain[0]] = ref.capacity(e, {}, {}, seeds, [chain[0]], n)
        for a in chain[1:]:
            for prev in chain[: chain.index(a)]:
                ref.stake(e, prev, a, HONEST * 4096, ref.conferrable(e, {}, {}, seeds, prev, n))
            seeds[a] = ref.capacity(e, {}, {}, seeds, [a], n)
        declared = sum(seeds[a] for a in chain)
        coalition = sum(ref.capacity(e, {}, {}, external, [a], n) for a in chain)

        uw2, e2 = founded(6), {}
        honest = list(range(40, 40 + k))
        for h in honest:
            ref.stake(e2, 0, h, HONEST, ref.conferrable(e2, {}, {}, uw2, 0, n))
        theirs = sum(ref.capacity(e2, {}, {}, dict(uw2), [h], n) for h in honest)
        ratios.add(coalition / theirs)
        # Non-vacuity: the scene has to still be the one §H measured. What the
        # chain DECLARES runs away — 1.33x the floor at three links, 9x at
        # seven, 171x at twelve, with the last accomplice alone declaring
        # 307,200 — while what the seed reaches stays k trades of 300.
        assert declared > coalition, f"the chain must still inflate what it declares at k={k}"
        assert coalition == k * HONEST, f"and the floor must stay one honest trade each at k={k}"
        inflation = declared / coalition
    return ratios == {1.0}, f"k = 3, 7, 12 against k honest members: ratio 1.00 (declared runs to {inflation:.0f}x)"


def the_bound_holds_under_mixed_traffic():
    """§Standing on the RESERVE path, driven until the ceiling binds.

    Everything above is a `capacity()` query, and this design has already paid
    once for a table measured on one path only: reserving against twenty-one
    debtors of one seed member yielded 52,500 against a cut of 2,500, because
    the seed arc every one of them shares was not charged. So this drives the
    reservation path itself — four thousand deterministic reserve and release
    steps over a two-hop graph — and audits invariant 1 at BOTH quantifiers
    after every one: the aggregate set, and (every eighth step) each family of
    debtors drawing through one seed member, which is the family a per-account
    check is blind to.

    Two claims come out of one run. The bound holds under traffic that presses
    it — a third of the reservations are refused, so it binds rather than
    idles — and a payment gives back the whole path, since releasing every
    live hold at the end drains reserved and committed to exactly zero. A
    proportional release would strand the upstream hop of every multi-hop hold
    and leave a residue here.
    """
    seeds, e, n = founded(6), {}, 120
    first, second = list(range(10, 30)), list(range(40, 50))
    for i, b in enumerate(first):
        back(e, seeds, i % 6, b, n)
    for j, s in enumerate(second):
        back(e, seeds, first[j % len(first)], s, n)
    debtors = first + second
    ceiling = cut(e, seeds, debtors, n)

    reserved, committed, live = {}, {}, []
    seed = [12345]

    def roll(mod):
        """A deterministic schedule: a probe that differs per run is not a gate."""
        seed[0] = (seed[0] * 1103515245 + 12345) % (1 << 31)
        return seed[0] % mod

    checks = violations = peak = refused = 0
    for step in range(4000):
        if live and roll(3) == 0:
            _, held = live.pop(roll(len(live)))
            ref.release(reserved, committed, held)
        else:
            d = debtors[roll(len(debtors))]
            held = ref.reserve(e, reserved, committed, seeds, d, n, (roll(30) + 1) * 10_000)
            if held is None:
                refused += 1
            else:
                live.append((d, held))
        drawn = sum(committed.values())
        peak = max(peak, drawn)
        checks += 1
        violations += drawn > ceiling
        if step % 8 == 0:
            for u in seeds:
                through = sorted({d for d, h in live if u in h["seed"]})
                if not through:
                    continue
                checks += 1
                total = sum(ref.held_amount(h) for d, h in live if d in through)
                violations += total > cut(e, seeds, through, n)

    for _, held in live:
        ref.release(reserved, committed, held)
    drained = not reserved and not committed
    return (
        violations == 0 and drained and refused > 0 and peak > ceiling * 3 // 4,
        f"4,000 steps, {checks} set checks, {violations} violations; peak {peak} against a ceiling of {ceiling}",
    )


def seats_are_bounded_by_the_cut():
    """`cor:seats`: a row is a stock, and its price is a reservation on the graph.

    Each seat takes one bond unit of flow from the seed to its SPONSOR, on a
    reservation map of its own, and nothing releases it. So the rows a set can
    seat are bounded by the peak of the arcs reaching that set from outside,
    over the bond unit — and the whole point of measuring it here is that the
    reference shares no code with the kernel that enforces it.

    The farm shape: one seed member, one operator behind a real 500.00 edge,
    children behind wash edges of 100.00. The operator seats until refused, and
    the count is checked at every prefix as well as at the end, because a bound
    that holds only in aggregate is a bound tested at the wrong quantifier.
    """
    unit = 2_000  # BOND_UNIT_FRACTION x v_base = 0.02 x 1,000, in minor units
    n = 400
    seeds = {0: SEED}
    edges = {(0, 1): 50_000}  # one honest edge of 500.00
    seat_reserved, seat_committed = {}, {}

    seats = 0
    children = []
    for i in range(2, 60):
        held = ref.reserve(edges, seat_reserved, seat_committed, seeds, 1, n, unit, own_seed=True)
        if held is None:
            break
        seats += 1
        children.append(i)
        # The wash the farm pays each child, which is what would make the child
        # a seater under a per-account price. It is internal to the set, so it
        # crosses no boundary and buys nothing.
        edges[(1, i)] = 10_000
        # And the prefix has to hold too, not only the final count.
        boundary = sum(w for (c, d), w in edges.items() if d in children + [1] and c not in children + [1])
        boundary += seeds.get(1, 0)
        if unit * seats > boundary:
            return False, f"{seats} seats past a boundary of {boundary} at prefix {i}"

    boundary = sum(w for (c, d), w in edges.items() if d in children + [1] and c not in children + [1])
    exact = boundary // unit
    return (
        seats == exact,
        f"one edge of 500.00 carries {seats} rows against a cut of {boundary} over a unit of {unit}",
    )


PROBES = [
    minting_identities_confers_nothing,
    wash_trading_confers_nothing,
    selling_confers_nothing,
    one_seed_is_lent_once,
    a_seed_member_is_bounded_by_what_they_declared,
    a_coalition_cannot_seed_itself,
    a_coalition_cannot_seed_the_accounts_it_backs,
    usage_cannot_back_covered_credit,
    a_pool_funded_from_inside_relabels_the_seed,
    one_ledger_hosts_many_communities,
    decay_keeps_every_live_hold_carried,
    a_colluder_passes_on_exactly_what_they_hold,
    attacking_costs_what_participating_costs,
    the_bound_holds_under_mixed_traffic,
    a_write_floor_is_not_spent_by_somebody_elses_credit,
    the_write_floor_gives_a_coalition_what_it_gives_honest_members,
    seats_are_bounded_by_the_cut,
]


def run():
    failures = 0
    for probe in PROBES:
        ok, detail = probe()
        print(f"  {'PASS' if ok else 'FAIL'}  {probe.__name__:48s} {detail}")
        failures += not ok
    return failures
