#!/usr/bin/env python3
"""Regenerate `fixtures/kernel.json` from the reference implementation.

Each case is a whole scene — a stake graph, a seed member set, a measured
account set — and the expected answer scipy's maximum flow gives for it.
`crates/kernel/tests/fixtures.rs` replays every one against the Rust kernel and
demands BIT-IDENTICAL agreement, which is a stronger demand than a
fixtures made and is available here only because the whole capacity path is
integer. A tolerance would be hiding something: two exact algorithms over the
same integers have nothing to disagree about.
"""

from __future__ import annotations

import json
import pathlib

import edet_ref as ref

SEED = 250_000  # 2500.00 in minor units


def founded(k):
    return {i: SEED for i in range(k)}


def case(name, why, edges, seed_members, targets, n, reserved=None, committed=None, own_seed=False):
    reserved = reserved or {}
    committed = committed or {}
    return {
        "name": name,
        "why": why,
        "n": n,
        "edges": [[list(k), v] for k, v in sorted(edges.items())],
        "reserved": [[list(k), v] for k, v in sorted(reserved.items())],
        "committed": [[k, v] for k, v in sorted(committed.items())],
        "seed_members": [[k, v] for k, v in sorted(seed_members.items())],
        "targets": sorted(targets),
        "own_seed": own_seed,
        "capacity": ref.capacity(edges, reserved, committed, seed_members, targets, n, own_seed),
    }


def build():
    cases = []

    # A key nobody has backed is worth nothing, by arithmetic.
    cases.append(case("fresh key", "no incident stakes", {}, founded(6), [42], 60))

    # One backed newcomer, and the chain that carries their standing onward
    # undiminished — while the chain AS A SET can only owe one seed.
    chain = {(0, 10): SEED, (10, 11): SEED, (11, 12): SEED}
    cases.append(case("backed newcomer", "one hop from a seed member", chain, founded(6), [10], 60))
    cases.append(case("three hops out", "standing propagates undiminished", chain, founded(6), [12], 60))
    cases.append(case("the chain as a set", "simultaneous use is one seed", chain, founded(6), [10, 11, 12], 60))

    # Wash trading between two accounts nobody backs.
    wash = {(40, 41): SEED, (41, 40): SEED}
    cases.append(case("wash pair", "internal edges never cross the set's own boundary", wash, founded(6), [40, 41], 60))

    # One seed member, many debtors: the scene that hid the worst defect this
    # model has carried. Each debtor looks fully backed; together they are one
    # seed, and only the SET says so.
    for k in (2, 5, 20):
        many = {(0, d): SEED for d in range(1, k + 1)}
        cases.append(
            case(f"one seed, {k} debtors", "the seed arc is shared", many, {0: SEED}, list(range(1, k + 1)), k + 2)
        )
        cases.append(case(f"one seed, {k} debtors, singleton", "a per-account check passes here", many, {0: SEED}, [1], k + 2))

    # A coalition cannot seed itself: appointing your own accomplices adds
    # nothing, because the measurement excludes them along with you.
    coalition = {(0, 50): SEED, (50, 60): SEED, (60, 50): SEED}
    seeds = {**founded(6), 50: SEED, 60: SEED}
    cases.append(case("self-seeding coalition", "seed comes only from outside the set", coalition, seeds, [50, 60], 80))

    # Reservation: the residual is what a later query sees, on both halves of
    # the path — the stake edges and the seed arc every debtor shares.
    backed = {(0, 10): SEED}
    cases.append(
        case(
            "partially drawn",
            "free capacity is the stake net of what is held",
            backed,
            founded(6),
            [10],
            60,
            reserved={(0, 10): 200_000},
            committed={0: 200_000},
        )
    )
    cases.append(
        case(
            "fully drawn",
            "and nothing is left when it is all held",
            backed,
            founded(6),
            [10],
            60,
            reserved={(0, 10): SEED},
            committed={0: SEED},
        )
    )

    # A seed member withdrawn to the committed floor still carries what stands
    # on them; below it, the bound breaks — which is why §Stability floors it.
    cases.append(case("seed at its floor", "a legal withdrawal holds the bound", backed, {0: 200_000}, [10], 60,
                      reserved={(0, 10): 200_000}, committed={0: 200_000}))

    # The write layer's reading, where a member's own declaration counts. The
    # exclusion above is a CREDIT rule; measured both ways on the same scene,
    # the difference IS the target's free seed.
    for own in (False, True):
        cases.append(case("a founder with no in-stakes", "seed and nothing backing them", {}, founded(2), [0], 20, own_seed=own))
        cases.append(
            case(
                "a founder already drawn on",
                "the residual of their own arc",
                {},
                founded(2),
                [0],
                20,
                committed={0: 200_000},
                own_seed=own,
            )
        )
        cases.append(
            case(
                "a founder who is also backed",
                "their own arc adds to what reaches them",
                {(1, 0): SEED},
                founded(2),
                [0],
                20,
                own_seed=own,
            )
        )
        cases.append(
            case(
                "a self-seeding coalition, write layer",
                "own seed is one member's, not the set's",
                coalition,
                seeds,
                [50, 60],
                80,
                own_seed=own,
            )
        )

    return {"version": "0.8.1", "units": "minor", "cases": cases}


if __name__ == "__main__":
    out = pathlib.Path(__file__).parent / "fixtures" / "kernel.json"
    out.parent.mkdir(exist_ok=True)
    out.write_text(json.dumps(build(), indent=2) + "\n")
    print(f"wrote {out} ({len(build()['cases'])} cases)")
