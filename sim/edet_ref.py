"""A reference implementation of the v0.8.1 capacity model.

The point of this file is that it is NOT the Rust kernel written twice.
Capacity is a maximum flow, and `scipy.sparse.csgraph.maximum_flow` is an
independent implementation of maximum flow by people who had never heard of
this project — so agreement between the two says the Rust kernel computes the
right *mathematics*, not that two copies of one algorithm agree with each other.

**What is independent, and what is not.** The max-flow is. The NETWORK it runs
on is this project's, built here to the same modelling choices the kernel
makes, so a choice both share is a choice this file cannot catch: one source
arc per seed member carrying its seed net of what is committed, the measured
set's own seed members excluded (`own_seed` drops that for the write
layer), stakes net of what is reserved as the only arcs between accounts, and
a hold taken as one augmentation that later holds never re-route. What seed
map to hand it is the ledger's choice and not the model's: new cover nets
each seed member's seed by what its declarer owes (`State::seed_available`),
and a caller here passes whichever map it is measuring. Agreement says the
kernel computes the maximum flow of the network these choices describe; that
the choices are right is argued in the paper and tested in the state suite.

Everything is integer, in minor units, exactly as the kernel is. Max-flow over
floating point puts branch decisions behind epsilon comparisons: two replicas
can agree on the value and still take different augmenting paths, which is a
consensus fault rather than a rounding one. **scipy's maximum flow is int32**,
so every arc here — and every fixture `gen_fixtures.py` writes for the
kernel to replay — stays below 2^31 minor units (21,474,836.47). NumPy refuses
a larger arc outright (`OverflowError`), so a scene past it is a scene this
reference cannot pin, and the kernel's `u64` range above it is covered by the
state suite alone.
"""

from __future__ import annotations

import numpy as np
from scipy.sparse import csr_matrix
from scipy.sparse.csgraph import maximum_flow

# scipy's maximum_flow works in int32, so a sink arc cannot be "very large" —
# it has to be a real number that cannot overflow when arcs are summed during
# augmentation. The total declared seed is the exact bound: every unit of flow
# crosses exactly one seed arc, so no cut can ever exceed it, and using it
# keeps the sink arcs non-binding without inventing a magic constant.


def capacity(edges, reserved, committed, seed_members, targets, n, own_seed=False):
    """Maximum flow into `targets` from the seed members outside them.

    `edges` and `reserved` are dicts keyed `(payer, debtor)`; `committed` and
    `seed_members` are dicts keyed by seed member. Seed members INSIDE the
    measured set seed it nothing — the one clause that stops a coalition
    seeding itself.

    `own_seed` drops that clause for a target's OWN arc. It is a CREDIT rule,
    and the write layer is the one reading that does not want it: a member's own
    declaration already counts in what they may spend, and a founding
    seed member holds seed and no in-stakes.
    """
    targets = set(targets)
    if not targets or n == 0:
        return 0

    # Node layout: 0..n-1 accounts, n source, n+1 sink.
    src, snk = n, n + 1
    rows, cols, vals = [], [], []

    def arc(u, v, c):
        if c > 0:
            rows.append(u)
            cols.append(v)
            vals.append(int(c))

    for (c, d), w in edges.items():
        if c < n and d < n:
            arc(c, d, w - reserved.get((c, d), 0))
    for u, seed in seed_members.items():
        if u < n and (own_seed or u not in targets):
            arc(src, u, seed - committed.get(u, 0))
    ceiling = sum(seed_members.values()) or 1
    for t in targets:
        if t < n:
            arc(t, snk, ceiling)

    if not vals:
        return 0
    # scipy wants a dense-ish CSR over the node count, and duplicate (u,v)
    # pairs summed — which cannot occur here, since `edges` is keyed by the
    # pair and each seed member contributes one source arc.
    graph = csr_matrix((vals, (rows, cols)), shape=(n + 2, n + 2), dtype=np.int32)
    return int(maximum_flow(graph, src, snk).flow_value)


def conferrable(edges, reserved, committed, seed_members, member, n):
    """A member's declared seed if they are a seed member, else their own capacity.

    The two are different quantities and the model turns on not conflating
    them: capacity is how much the community will carry YOU, seed is how much
    you have promised to carry others.
    """
    if member in seed_members:
        return seed_members[member]
    return capacity(edges, reserved, committed, seed_members, [member], n)


def stake(edges, payer, debtor, amount, may_confer):
    """The §Standing stake rule: a payment writes a peak, capped by what the payer may confer."""
    if payer == debtor:
        return
    placed = min(amount, may_confer)
    if placed > 0:
        edges[(payer, debtor)] = max(edges.get((payer, debtor), 0), placed)


SUB_UNITS = 1_000_000


def decay(edges, reserved, num, den, parts=None):
    """Decay every edge by num/den, never below its live reservation.

    The part of a stake below a minor unit is carried in `parts`, in millionths,
    so every stake decays geometrically whatever its size, as the kernel's does
    (`flow::decay`): floored to whole minor units each epoch, a stake of 500
    units or less lost one unit an epoch. A caller decaying over several epochs
    passes the same `parts` each time.
    """
    if den == 0 or num >= den:
        return
    if parts is None:
        parts = {}
    for k in list(edges):
        floor = reserved.get(k, 0)
        exact = (edges[k] * SUB_UNITS + parts.get(k, 0)) * num // den
        if exact < floor * SUB_UNITS:
            edges[k], rest = floor, 0
        else:
            edges[k], rest = exact // SUB_UNITS, exact % SUB_UNITS
        if edges[k] > 0 and rest > 0:
            parts[k] = rest
        else:
            parts.pop(k, None)
        if edges[k] == 0:
            del edges[k]


def reserve(edges, reserved, committed, seed_members, debtor, n, amount, own_seed=False):
    """§Standing: take exactly `amount` of flow into `debtor` and return what it took.

    Returns `None` and changes nothing if the residual cannot carry it;
    otherwise mutates `reserved` and `committed` and returns the augmentation
    as ``{"edges": {(c, d): units}, "seed": {u: units}}``.

    **Both halves of the path are charged.** The seed arc is the one every
    debtor of a seed member shares, and leaving it uncharged is the difference
    between a bound and a suggestion — measured before the kernel corrected it,
    one seed of 2500 carried 250,000 across a hundred debtors.

    The amount is imposed by capping the SINK arc rather than by asking for a
    maximum and truncating it: scipy computes a maximum flow, and a maximum
    truncated after the fact is not an augmentation of the size requested.

    **Ledger edges are split through a node of their own**, which is not
    decoration. scipy reports its answer as an antisymmetric flow matrix, so
    two accounts that back each OTHER — an ordinary pair, and the shape the
    wash probe builds deliberately — are reported netted: 5 one way and 0 the
    other is indistinguishable from 6 and 1. A decomposition is what a
    reservation records, so it has to be unambiguous, and a dedicated node per
    DIRECTED pair is what makes it so without a second flow implementation.
    """
    if amount <= 0:
        return {"edges": {}, "seed": {}}

    src, snk = n, n + 1
    mid = {}
    for key in sorted(edges):
        c, d = key
        if c < n and d < n and edges[key] - reserved.get(key, 0) > 0:
            mid[key] = n + 2 + len(mid)
    size = n + 2 + len(mid)

    rows, cols, vals = [], [], []

    def arc(u, v, c):
        if c > 0:
            rows.append(u)
            cols.append(v)
            vals.append(int(c))

    for key, m in mid.items():
        c, d = key
        free = edges[key] - reserved.get(key, 0)
        arc(c, m, free)
        arc(m, d, free)
    seed_node = {}
    for u, seed in sorted(seed_members.items()):
        if u < n and (own_seed or u != debtor):
            free = seed - committed.get(u, 0)
            if free > 0:
                seed_node[u] = free
                arc(src, u, free)
    arc(debtor, snk, amount)

    if not vals:
        return None
    graph = csr_matrix((vals, (rows, cols)), shape=(size, size), dtype=np.int32)
    res = maximum_flow(graph, src, snk)
    if int(res.flow_value) < amount:
        return None

    flow = res.flow.tocsr()
    held_edges = {}
    for key, m in mid.items():
        units = int(flow[key[0], m])
        if units > 0:
            held_edges[key] = units
    held_seed = {}
    for u in seed_node:
        units = int(flow[src, u])
        if units > 0:
            held_seed[u] = units

    for key, units in held_edges.items():
        reserved[key] = reserved.get(key, 0) + units
    for u, units in held_seed.items():
        committed[u] = committed.get(u, 0) + units
    return {"edges": held_edges, "seed": held_seed}


def release(reserved, committed, held):
    """§Standing: a payment gives back precisely what the purchase took.

    Not a proportional credit across the arcs incident to the debtor — that is
    the inverse of nothing, and it strands the upstream half of every multi-hop
    path, so settling an obligation destroys capacity nothing was behind.
    """
    for key, units in held["edges"].items():
        left = reserved.get(key, 0) - units
        if left > 0:
            reserved[key] = left
        else:
            reserved.pop(key, None)
    for u, units in held["seed"].items():
        left = committed.get(u, 0) - units
        if left > 0:
            committed[u] = left
        else:
            committed.pop(u, None)


def held_amount(held):
    """What a reservation holds, read off the seed side.

    Every covered unit crosses exactly one seed arc, so the seed side IS
    the total — which is also why §Verification's second invariant can compare it against
    the book exactly rather than approximately.
    """
    return sum(held["seed"].values())
