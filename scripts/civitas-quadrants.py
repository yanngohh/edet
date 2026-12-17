#!/usr/bin/env python3
r"""Read the four quadrant towns' bars, and the reading asked beside them, off their indexes.

The towns are Used, Used thinly, Tried then left and Not used: one civitas run
each, indexed by the binary that ran it (`edet-civitas index <run>`). This
reads `<run>/player/run.json` and `<run>/player/days.jsonl` and nothing else,
days 1 to `--upto`. It defines nothing after the fact: every term below was
fixed before any bar was read, and a bar that cannot be read as defined is
reported unread.

Who is who. The cooperative is the person `run.json` marks `anchor`; the town
administration the one it marks `supplier`; a **home** is every other person.
A ledger sale names its parties by person index (`world::Sale`), a contract
by member id; the day's `members` map one to the other.

**A service** is a drawn trade with `or` set, bought by a home. What became
of it, one outcome each:
- **won by the cooperative**: recorded on edet with the cooperative (its
  seller the cooperative) and delivered: the cooperative's signature applied
  on its order on or before the last day read; or, where the index holds no
  order for it (the definition's "a service of its with no order"), its
  request signed by the cooperative. A request with no order that the
  cooperative declined, or that it had neither signed nor declined by the
  last close, was asked and not won. With no order
  in the pool no member is paired to supply it (`World::pair_orders`); the
  cooperative's reasons for declining such requests call each a repayment in
  kind it holds nothing to deliver for. The reading counts them apart;
- **asked, not won**: recorded with the cooperative and not delivered:
  declined by the cooperative, withdrawn by the home (its own decline),
  lapsed, or still in the cooperative's pool at the last close (waiting); a
  request with no order is waiting until the day its offer names as its
  last (`not_after_epoch`), and lapsed after it;
- **paid to the administration**: never recorded, paid in cash
  (`settled.paid`);
- **not bought**: never recorded, and the buyer's cash did not pay it.
An offer every party declined on the day it was recorded settles in cash
that day (`declined`), and is read as asked and not won, by whoever declined
it; what its cash did is shown apart.

**Cash-short** is the trade's own `cash_short`. A buyer **holds an account**
on a day when it was a member at the previous day's close (day 1: the
founders).

The bars (written before the tapes; "won" as delivered, amended before any
tape):
1. In each town, of the services whose buyer holds an account, the
   cooperative's share by count is higher among the cash-short than among the
   others over the days read; read where each group holds at least 20
   services.
2. The cooperative's share of the homes' services by value is higher in Used
   than in Used thinly, and higher in Tried then left than in Not used.
3. The share of the homes' booked value spent at another member within thirty
   days of receipt is higher in Used than in Tried then left. Fixed before it
   was read: a home's **booked value** is the full amount of every ledger sale
   it made (what paid down its own debt included); the receipts read are
   those of days 1-60, so each has its thirty days; **spent** is a purchase
   the home paid from its balance, matched to its receipts oldest first, at
   any member but itself, the cooperative included. A receipt adds to what
   can be matched only what it left in the home's balance: its amount less
   what it paid down of the home's own debt and of those its support lists.
   Shown beside, not as the bar: receipts of days 1-90; the cooperative left
   out; and negative debt only, where a receipt is what the sale paid the
   home in negative debt (the buyer's balance and the community's cover, the
   IOU left out), both what is matched and what the share is of.
4. In Not used the cooperative wins less than a fifth of the homes' services
   by value.

The reading (no pass mark): per term, the services' outcomes by count and by
value, split by cash-short and by account; per card; the work sold to the
cooperative, booked, and the work its note carried that it left off edet
(which it does not buy, and no cash moves: `World::anchor_records`), and
what the balance it earned bought; the administration's cash, unpaid bills
and first booked trade; defaults, the seed members' own purchases apart, and
those of the cooperative's own sales by whom.

**A default** is counted once a purchase: a ledger sale's debt (its covered
part, its IOU, or both, one row from the day it was booked) past its due day
unpaid at that day's close, cured or not, the due day being the one in force
when it fell (an extension signed before moves it). Not counted as purchases:
a row the buyer's balance paid whole (`owed` "paid": never a debt), a seed
member's share of somebody else's covered default (`owed` "community"), and
the rows a default is cut into later. **By value**, what was unpaid at that
close, of the value booked of the purchases due; the booked amount of those
that defaulted is shown beside. A purchase due on the last day read is not
yet due.

**The demand bars, exploratory**: written after bars 1-4 were read, on the
same tapes (`c-BARS.md`, 2026-12-17), so a reading, never a test fixed before
the tapes. A purchase **open to edet** is a drawn trade on the buyer's own day
(`person` is the buyer), the buyer a home holding an account, and either a
service or a seller holding an account; **put on edet** is the trade's
`recorded`.
A. In each town, the share put on edet by count is higher among the
   cash-short than among the others; read where each group holds 20.
B. The share put on edet by value is higher in Used than in Used thinly, and
   in Tried then left than in Not used.
Readings beside them: after the cooperative declined a home's service, and
after it delivered one, the share of that home's next service it recorded
with the cooperative again; per term, of the trades between two homes
holding accounts that were put on edet, the share every offer of which was
declined by the day's close. A home's own note did not say what a purchase
would leave it owing; the note of a home asked to sign one did.

Run by hand, never by `ci`:
  python3 scripts/civitas-quadrants.py [--upto 90] used=RUN used-thinly=RUN tried-then-left=RUN not-used=RUN

Stdlib-only.
"""

from __future__ import annotations

import argparse
import collections
import json
import sys
from pathlib import Path

TOWNS = ("used", "used-thinly", "tried-then-left", "not-used")
TITLE = {"used": "Used", "used-thinly": "Used thinly", "tried-then-left": "Tried then left", "not-used": "Not used"}
TERMS = ((1, 30), (31, 60), (61, 90))

WON = "won by the cooperative"
DECLINED = "declined by the cooperative"
WITHDRAWN = "withdrawn"
LAPSED = "lapsed"
WAITING = "waiting"
PAID = "paid to the administration"
NOT_BOUGHT = "not bought"
ASKED = (DECLINED, WITHDRAWN, LAPSED, WAITING)
OUTCOMES = (WON, *ASKED, PAID, NOT_BOUGHT)

RESPEND_DAYS = 30
BAR3_RECEIPTS_UPTO = 60
BAR1_MIN = 20


def units(minor: int) -> str:
    return f"{minor / 100:,.2f}"


def share(a: float, b: float) -> str:
    return f"{100 * a / b:.1f}%" if b else "n/a"


class Service:
    __slots__ = ("day", "buyer", "amount", "cash_short", "account", "outcome", "no_order", "cash_after")

    def __init__(self, day, buyer, amount, cash_short, account):
        self.day, self.buyer, self.amount = day, buyer, amount
        self.cash_short, self.account = cash_short, account
        self.outcome, self.no_order, self.cash_after = None, False, None


class Town:
    def __init__(self, key: str, run: Path, upto: int):
        player = run / "player"
        self.key, self.title, self.upto = key, TITLE[key], upto
        r = json.loads((player / "run.json").read_text())
        with (player / "days.jsonl").open() as f:
            self.days = [d for d in map(json.loads, f) if d["tick"] <= upto]
        ticks = [d["tick"] for d in self.days]
        if ticks != list(range(1, upto + 1)):
            sys.exit(f"{key}: the index holds days {ticks[:1]}..{ticks[-1:]}, not 1..{upto}")
        persons = r["persons"]
        anchors = [p["index"] for p in persons if p.get("anchor") is True]
        suppliers = [p["index"] for p in persons if p.get("supplier") is True]
        if len(anchors) != 1 or len(suppliers) != 1:
            sys.exit(f"{key}: {len(anchors)} cooperative(s) and {len(suppliers)} administration(s) in run.json")
        self.coop, self.admin = anchors[0], suppliers[0]
        self.homes = {p["index"] for p in persons} - {self.coop, self.admin}
        self.founders = {p["index"] for p in persons if p.get("founder") is True}
        self.card = {p["index"]: p.get("card_name") or "?" for p in persons}
        self.person_of: dict[int, int] = {}
        for d in self.days:
            self.person_of.update({m["id"]: m["person"] for m in d["members"]})
        self.member_of = {p: m for m, p in self.person_of.items()}
        self._acts()
        self._services()

    # -- what was done to the offers ---------------------------------------------------------
    def _acts(self) -> None:
        self.orders: dict[str, dict] = {}
        self.served: dict[str, int] = {}
        self.declines: dict[str, list[tuple[int, int]]] = collections.defaultdict(list)
        self.not_after: dict[str, int | None] = {}
        for d in self.days:
            t = d["tick"]
            for dg, o in (d.get("orders") or {}).items():
                self.orders.setdefault(dg, o)
            for e in d["events"]:
                fired = [(a["person"], a) for a in e.get("fired", [])]
                lived = [(e["person"], a) for a in e.get("acts", [])] if e.get("event") == "day" else []
                for person, a in fired + lived:
                    act, res = a["act"], a["result"]
                    dg = act.get("digest")
                    if act["act"] == "offer" and res.get("result") == "opened":
                        self.not_after[res["digest"]] = act.get("not_after_epoch")
                    if act["act"] == "sign" and res.get("result") == "applied" and person == self.coop and dg:
                        self.served.setdefault(dg, t)
                    if act["act"] == "decline" and res.get("result") == "declined" and dg:
                        self.declines[dg].append((t, person))
        self.pool_at_close = set(self.days[-1].get("orders") or {})
        self.last_epoch = self.days[-1]["epoch"]

    def _asked_outcome(self, refs: list[str]) -> tuple[str, bool]:
        order = next((r for r in refs if r in self.orders), None)
        digests = [order] if order else refs
        if any(dg in self.served for dg in digests):
            return WON, order is None
        dec = sorted(x for dg in digests for x in self.declines.get(dg, []))
        if dec:
            return (DECLINED if dec[0][1] == self.coop else WITHDRAWN), order is None
        if order is None:
            last = [self.not_after.get(dg) for dg in refs]
            open_ = any(x is None or x >= self.last_epoch for x in last)
            return (WAITING if open_ else LAPSED), True
        if order in self.pool_at_close:
            return WAITING, False
        return LAPSED, False

    def _services(self) -> None:
        self.services: list[Service] = []
        self.unmatched_cash = 0
        self.order_refs = collections.Counter()
        members_before = set(self.founders)
        for d in self.days:
            t = d["tick"]
            cash = collections.defaultdict(list)
            for s in d["settled"]:
                cash[(s["buyer"], s["seller"], s["amount"])].append(s["paid"])

            def paid(buyer, seller, amount):
                left = cash.get((buyer, seller, amount))
                if not left:
                    self.unmatched_cash += 1
                    return None
                return left.pop(0)

            for x in d["trades"]:
                if x.get("or") is None or x["buyer"] not in self.homes:
                    continue
                s = Service(t, x["buyer"], x["amount"], x["cash_short"], x["buyer"] in members_before)
                for r in x["refs"]:
                    if r in self.orders:
                        self.order_refs[r] += 1
                if x["seller"] == self.coop and x["recorded"] and not x["declined"]:
                    s.outcome, s.no_order = self._asked_outcome(x["refs"])
                elif x["recorded"]:
                    # Every offer that recorded it declined that day: asked, not won; settled in cash after.
                    s.outcome, s.no_order = self._asked_outcome(x["refs"])
                    if s.outcome == WON:
                        sys.exit(f"{self.key}: a service declined on day {t} reads as delivered")
                    s.cash_after = paid(x["buyer"], x["seller"], x["amount"])
                else:
                    s.outcome = PAID if paid(x["buyer"], x["seller"], x["amount"]) else NOT_BOUGHT
                self.services.append(s)
            members_before = {m["person"] for m in d["members"]}

    # -- the purchases on the ledger, for defaults ---------------------------------------------
    def purchases(self) -> list[dict]:
        """Every ledger sale's debt once, from the day it was booked: due, defaulted, unpaid at its due close."""
        first: dict[int, tuple[int, dict]] = {}
        hist: dict[int, dict[int, dict]] = collections.defaultdict(dict)
        for d in self.days:
            for c in d["contracts"]:
                first.setdefault(c["id"], (d["epoch"], c))
                hist[c["id"]][d["epoch"]] = c
        last = {c["id"]: c for c in self.days[-1]["contracts"]}
        if set(first) != set(last):
            sys.exit(f"{self.key}: a contract row left the index")
        out = []
        for cid, (epoch, c) in sorted(first.items()):
            if c["owed"] in ("community", "paid") or epoch != c["created_epoch"]:
                continue
            row = last[cid]
            r = {"debtor": c["debtor"], "creditor": c["creditor"], "original": c["original"], "status": row["status"],
                 "due": row["maturity_epoch"] < self.last_epoch, "default": row["status"] in ("expired", "cured"), "unpaid": 0}
            if r["default"]:
                at = hist[cid].get(row["maturity_epoch"])
                if at is None or at["status"] != "active" or not at["outstanding"] or not r["due"]:
                    sys.exit(f"{self.key}: contract {cid} defaulted with nothing unpaid at its due close")
                r["unpaid"] = at["outstanding"]
            out.append(r)
        return out

    # -- the bars ------------------------------------------------------------------------------
    def coop_share_by_value(self) -> tuple[int, int]:
        return sum(s.amount for s in self.services if s.outcome == WON), sum(s.amount for s in self.services)

    def bar1(self) -> dict:
        out = {}
        for short in (True, False):
            g = [s for s in self.services if s.account and s.cash_short == short]
            out[short] = (sum(1 for s in g if s.outcome == WON), len(g))
        return out

    def respend(self, receipts_upto: int, coop_counts: bool, negative_debt_only: bool) -> tuple[int, int, collections.Counter]:
        """What of the homes' receipts of days 1..receipts_upto was spent at another member within thirty days."""
        queue: dict[int, collections.deque] = collections.defaultdict(collections.deque)
        spent, received = 0, 0
        at = collections.Counter()
        for d in self.days:
            t = d["tick"]
            for s in d["sales"]:
                buyer, seller = s["buyer"], s["seller"]
                if buyer in self.homes and s["balance"] > 0:
                    left, q = s["balance"], queue[buyer]
                    while left and q:
                        r = q[0]
                        take = min(left, r[1])
                        r[1] -= take
                        left -= take
                        if r[2] and t - r[0] <= RESPEND_DAYS and (coop_counts or seller != self.coop):
                            spent += take
                            at["the cooperative" if seller == self.coop else "the administration" if seller == self.admin else "a home"] += take
                        if r[1] == 0:
                            q.popleft()
                if seller in self.homes:
                    if negative_debt_only:
                        kept = s["balance"] + s["covered"]
                    else:
                        kept = s["amount"] - sum(a for _, a in s["paid_down"]) - sum(a for _, a in s["supported"])
                        kept = max(0, kept)
                    counted = t <= receipts_upto
                    if counted:
                        received += kept if negative_debt_only else s["amount"]
                    if kept:
                        queue[seller].append([t, kept, counted])
        return spent, received, at


    # -- the demand bars (exploratory) -----------------------------------------------------------
    def open_purchases(self) -> list[tuple[int, dict]]:
        """Drawn trades on the buyer's own day, the buyer a home holding an account, a service or a member's sale."""
        out, before = [], set(self.founders)
        for d in self.days:
            for x in d["trades"]:
                if x["person"] != x["buyer"] or x["buyer"] not in self.homes or x["buyer"] not in before:
                    continue
                if x.get("or") is None and x["seller"] not in before:
                    continue
                out.append((d["tick"], x))
            before = {m["person"] for m in d["members"]}
        return out


# -- the report ----------------------------------------------------------------------------------
def verdict(holds: bool | None) -> str:
    return "UNREAD" if holds is None else "holds" if holds else "FAILS"


def report_bars(T: dict[str, Town]) -> None:
    print("# Bars")
    print()
    print("## Bar 1: need, within a town (account holders' services, the cooperative's share by count)")
    towns = []
    for k in TOWNS:
        b = T[k].bar1()
        (ws, ns), (wo, no) = b[True], b[False]
        read = ns >= BAR1_MIN and no >= BAR1_MIN
        holds = (ws / ns > wo / no) if read else None
        towns.append(holds)
        print(f"- {T[k].title}: cash-short {ws}/{ns} ({share(ws, ns)}), others {wo}/{no} ({share(wo, no)}): {verdict(holds)}"
              + ("" if read else f" (a group under {BAR1_MIN})"))
    read = [h for h in towns if h is not None]
    print(f"- bar 1: {verdict(all(read) if read else None)} (read in {len(read)} towns, holds in {sum(read)}; unread in {len(towns) - len(read)})")
    print("- beside, not the bar: of the same services, the share recorded with the cooperative, won or not")
    for k in TOWNS:
        acc = [s for s in T[k].services if s.account]
        asked = lambda g: sum(1 for s in g if s.outcome == WON or s.outcome in ASKED)
        gs = [s for s in acc if s.cash_short]
        go = [s for s in acc if not s.cash_short]
        print(f"  - {T[k].title}: cash-short {asked(gs)}/{len(gs)} ({share(asked(gs), len(gs))}), "
              f"others {asked(go)}/{len(go)} ({share(asked(go), len(go))})")
    print()
    print("## Bar 2: need, across towns (the cooperative's share of the homes' services by value)")
    sv = {k: T[k].coop_share_by_value() for k in TOWNS}
    for k in TOWNS:
        print(f"- {T[k].title}: {units(sv[k][0])} of {units(sv[k][1])} ({share(*sv[k])})")
    r = lambda k: sv[k][0] / sv[k][1] if sv[k][1] else None
    halves = []
    for a, b in (("used", "used-thinly"), ("tried-then-left", "not-used")):
        h = None if r(a) is None or r(b) is None else r(a) > r(b)
        halves.append(h)
        print(f"  - {T[a].title} above {T[b].title}: {verdict(h)}")
    print(f"  - bar 2: {verdict(None if None in halves else all(halves))}")
    print()
    print("## Bar 3: local trade, across towns (homes' booked value of days 1-60 spent at another member within 30 days)")
    variants = (
        ("the bar", BAR3_RECEIPTS_UPTO, True, False),
        ("beside: receipts of days 1-90", 90, True, False),
        ("beside: negative debt only (balance and cover paid, matched to it alone)", BAR3_RECEIPTS_UPTO, True, True),
        ("beside: the cooperative left out", BAR3_RECEIPTS_UPTO, False, False),
    )
    for name, upto, coop, nd in variants:
        res = {k: T[k].respend(min(upto, T[k].upto), coop, nd) for k in ("used", "tried-then-left")}
        line = "; ".join(f"{T[k].title} {units(res[k][0])} of {units(res[k][1])} ({share(res[k][0], res[k][1])})" for k in res)
        a, b = (res[k][0] / res[k][1] if res[k][1] else None for k in ("used", "tried-then-left"))
        h = None if a is None or b is None else a > b
        print(f"- {name}: {line}: {verdict(h)}")
        if name == "the bar":
            for k in res:
                print(f"  - {T[k].title}, spent at: " + ", ".join(f"{w} {units(v)}" for w, v in res[k][2].most_common()))
    for k in ("used-thinly", "not-used"):
        s, rcv, _ = T[k].respend(BAR3_RECEIPTS_UPTO, True, False)
        print(f"- not in the bar, {T[k].title}: {units(s)} of {units(rcv)} ({share(s, rcv)})")
    print()
    print("## Bar 4: Not used (the cooperative wins less than a fifth of the homes' services by value)")
    w, n = sv["not-used"]
    print(f"- {units(w)} of {units(n)} ({share(w, n)}): {verdict(n > 0 and w / n < 0.2 if n else None)}")
    print()


def report_demand(T: dict[str, Town]) -> None:
    print("# Demand bars (exploratory: written after bars 1-4 were read)")
    print()
    print("## A: need, within a town (purchases open to edet, the share put on edet by count)")
    towns = []
    for k in TOWNS:
        P = [x for _, x in T[k].open_purchases()]
        g = {c: (sum(x["recorded"] for x in P if x["cash_short"] == c), sum(1 for x in P if x["cash_short"] == c)) for c in (True, False)}
        (ws, ns), (wo, no) = g[True], g[False]
        read = ns >= BAR1_MIN and no >= BAR1_MIN
        holds = (ws / ns > wo / no) if read else None
        towns.append(holds)
        print(f"- {T[k].title}: cash-short {ws}/{ns} ({share(ws, ns)}), others {wo}/{no} ({share(wo, no)}): {verdict(holds)}"
              + ("" if read else f" (a group under {BAR1_MIN})"))
    read = [h for h in towns if h is not None]
    print(f"- A: {verdict(all(read) if read else None)} (read in {len(read)} towns, holds in {sum(read)}; unread in {len(towns) - len(read)})")
    print()
    print("## B: need, across towns (purchases open to edet, the share put on edet by value)")
    v = {}
    for k in TOWNS:
        P = [x for _, x in T[k].open_purchases()]
        v[k] = (sum(x["amount"] for x in P if x["recorded"]), sum(x["amount"] for x in P))
        print(f"- {T[k].title}: {units(v[k][0])} of {units(v[k][1])} ({share(*v[k])}), {len(P)} purchases")
    halves = []
    for a, b in (("used", "used-thinly"), ("tried-then-left", "not-used")):
        h = None if not v[a][1] or not v[b][1] else v[a][0] / v[a][1] > v[b][0] / v[b][1]
        halves.append(h)
        print(f"  - {T[a].title} above {T[b].title}: {verdict(h)}")
    print(f"  - B: {verdict(None if None in halves else all(halves))}")
    print()
    print("## Reading: the home's next service, recorded with the cooperative again")
    for k in TOWNS:
        t = T[k]
        svc = collections.defaultdict(list)
        for d in t.days:
            for x in d["trades"]:
                if x.get("or") is not None and x["buyer"] in t.homes:
                    svc[x["buyer"]].append((d["tick"], x))
        after = {"declined": [0, 0], "delivered": [0, 0]}
        for L in svc.values():
            for i, (day, x) in enumerate(L):
                if not x["recorded"]:
                    continue
                o, _ = t._asked_outcome(x["refs"])
                if o == WON:
                    order = next((r for r in x["refs"] if r in t.orders), None)
                    ev = ("delivered", t.served.get(order or x["refs"][0], day))
                elif o == DECLINED:
                    ev = ("declined", min(dd for r in x["refs"] for dd, who in t.declines.get(r, []) if who == t.coop))
                else:
                    continue
                nxt = next((y for dd, y in L[i + 1:] if dd > ev[1]), None)
                if nxt is not None:
                    after[ev[0]][1] += 1
                    after[ev[0]][0] += bool(nxt["recorded"])
        (a, n), (b, m) = after["declined"], after["delivered"]
        print(f"- {t.title}: after a decline {a}/{n} ({share(a, n)}); after a delivery {b}/{m} ({share(b, m)})")
    print()
    print("## Reading: the other side's answer (trades between two homes holding accounts, put on edet: the share declined)")
    for k in TOWNS:
        t = T[k]
        row, before = [], set(t.founders)
        rec, dec = collections.Counter(), collections.Counter()
        for d in t.days:
            term = next(i for i, (lo, hi) in enumerate(TERMS) if lo <= d["tick"] <= hi)
            for x in d["trades"]:
                if (x["recorded"] and x["buyer"] != x["seller"] and x["buyer"] in t.homes and x["seller"] in t.homes
                        and x["buyer"] in before and x["seller"] in before):
                    rec[term] += 1
                    dec[term] += bool(x["declined"])
            before = {m["person"] for m in d["members"]}
        for i, (lo, hi) in enumerate(TERMS):
            if lo <= t.upto:
                row.append(f"days {lo}-{hi} {dec[i]}/{rec[i]} ({share(dec[i], rec[i])})")
        print(f"- {t.title}: " + "; ".join(row))
    print()


def outcome_line(ss: list[Service]) -> str:
    n, v = len(ss), sum(s.amount for s in ss)
    parts = []
    for o in (WON, "asked, not won", PAID, NOT_BOUGHT):
        g = [s for s in ss if (s.outcome in ASKED if o == "asked, not won" else s.outcome == o)]
        parts.append(f"{o} {len(g)} ({share(len(g), n)}), {units(sum(s.amount for s in g))} ({share(sum(s.amount for s in g), v)})")
    return f"{n} services, {units(v)}: " + "; ".join(parts)


def report_reading(t: Town) -> None:
    print(f"## {t.title}")
    print()
    print("Services by term:")
    for lo, hi in TERMS:
        if lo > t.upto:
            continue
        ss = [s for s in t.services if lo <= s.day <= hi]
        print(f"- days {lo}-{hi}: {outcome_line(ss)}")
        for label, f in (("cash-short", lambda s: s.cash_short), ("not cash-short", lambda s: not s.cash_short),
                         ("account", lambda s: s.account), ("no account", lambda s: not s.account)):
            g = [s for s in ss if f(s)]
            if g:
                print(f"  - {label}: {outcome_line(g)}")
    asked = collections.Counter(s.outcome for s in t.services if s.outcome in ASKED)
    print("- asked, not won, over the run: " + ", ".join(f"{o} {asked[o]}" for o in ASKED))
    no_order = collections.Counter(s.outcome for s in t.services if s.no_order)
    print(f"- requests with no order on the index: {sum(no_order.values())}"
          + (" (" + ", ".join(f"{o} {n}" for o, n in no_order.most_common()) + ")" if no_order else "")
          + f", {units(sum(s.amount for s in t.services if s.no_order))}; "
          f"declined the day recorded, paid in cash after: {sum(1 for s in t.services if s.cash_after)} "
          f"of {sum(1 for s in t.services if s.cash_after is not None)}; "
          f"orders named by more than one service: {sum(1 for n in t.order_refs.values() if n > 1)}; "
          f"cash outcomes not found on the index: {t.unmatched_cash}")
    print()
    print("Services by the buyer's card, over the run (cards with 5 or more):")
    by = collections.defaultdict(list)
    for s in t.services:
        by[t.card[s.buyer]].append(s)
    for c, ss in sorted(by.items(), key=lambda x: -len(x[1])):
        if len(ss) < 5:
            continue
        w = [s for s in ss if s.outcome == WON]
        print(f"- {c}: {len(ss)}, won by the cooperative {len(w)} ({share(len(w), len(ss))}), "
              f"{share(sum(s.amount for s in w), sum(s.amount for s in ss))} by value")
    print()
    work_booked = collections.Counter()
    for d in t.days:
        for s in d["sales"]:
            if s["buyer"] == t.coop and s["seller"] in t.homes:
                work_booked[(d["tick"] - 1) // 30] += s["amount"]
    left_off = [x for d in t.days for x in d["trades"] if x["buyer"] == t.coop and x["seller"] in t.homes and not x["recorded"]]
    print("Work sold to the cooperative: booked " + " / ".join(units(work_booked[i]) for i in range(len(TERMS)))
          + f" by term; lines of its own note it left off edet, not bought: {len(left_off)}, {units(sum(x['amount'] for x in left_off))}"
          " (a line repeats each morning its order is paired)")
    print("- what the balance it earned bought: " + bought_with_coop_pay(t))
    print()
    print("The administration:")
    for lo, hi in TERMS:
        if lo > t.upto:
            continue
        ps = [p for d in t.days if lo <= d["tick"] <= hi for p in d["purses"] if p["person"] == t.admin]
        if ps:
            print(f"- days {lo}-{hi}: cash at the close {units(ps[-1]['cash'])}, lowest {units(min(p['cash'] for p in ps))}; "
                  f"unpaid bills (arrears) at the close {units(ps[-1]['arrears'])}, highest {units(max(p['arrears'] for p in ps))}")
    for side in ("buyer", "seller"):
        first = next(((d, s) for d in t.days for s in d["sales"] if s[side] == t.admin), None)
        if first:
            d, s = first
            p = next(p for p in d["purses"] if p["person"] == t.admin)
            print(f"- its first booked trade as the {side}: day {d['tick']}, {units(s['amount'])} with person {s['seller' if side == 'buyer' else 'buyer']}"
                  f"{' (a bill)' if s.get('bill') else ''}; its cash that day {units(p['cash'])}, unpaid bills {units(p['arrears'])}")
        else:
            print(f"- no booked trade with the administration as the {side}")
    print()
    fid = {t.member_of[p] for p in t.founders if p in t.member_of}
    cid = t.member_of.get(t.coop)
    P = t.purchases()
    due = [r for r in P if r["due"]]
    for label, sel in (("all", lambda r: True), ("the seed members' own purchases left out", lambda r: r["debtor"] not in fid)):
        g = [r for r in due if sel(r)]
        dd = [r for r in g if r["default"]]
        booked, unpaid, dflt_booked = (sum(r["original"] for r in g), sum(r["unpaid"] for r in dd), sum(r["original"] for r in dd))
        print(f"Defaults, {label}: {len(dd)} of {len(g)} purchases due ({share(len(dd), len(g))}); unpaid at the due close "
              f"{units(unpaid)} of {units(booked)} booked ({share(unpaid, booked)}); booked amount of those that defaulted "
              f"{units(dflt_booked)} ({share(dflt_booked, booked)}); cured since {sum(1 for r in dd if r['status'] == 'cured')}")
    own = [r for r in due if r["creditor"] == cid]
    od = [r for r in own if r["default"]]
    by = collections.defaultdict(list)
    for r in od:
        by[t.person_of.get(r["debtor"])].append(r)
    print(f"- of the cooperative's own sales: {len(od)} of {len(own)} due ({share(len(od), len(own))}), unpaid at the due close "
          f"{units(sum(r['unpaid'] for r in od))} of {units(sum(r['original'] for r in own))} booked; by whom: "
          + (", ".join(f"{t.card.get(p, '?')} (person {p}) {len(v)}, {units(sum(r['unpaid'] for r in v))}"
                       for p, v in sorted(by.items(), key=lambda x: -sum(r["unpaid"] for r in x[1]))) or "nobody"))
    print()


def bought_with_coop_pay(t: Town) -> str:
    """What homes bought with the balance the cooperative's purchases left them, matched oldest first."""
    queue: dict[int, collections.deque] = collections.defaultdict(collections.deque)
    at = collections.Counter()
    for d in t.days:
        for s in d["sales"]:
            buyer, seller = s["buyer"], s["seller"]
            if buyer in t.homes and s["balance"] > 0:
                left, q = s["balance"], queue[buyer]
                while left and q:
                    r = q[0]
                    take = min(left, r[1])
                    r[1] -= take
                    left -= take
                    if r[2]:
                        at["the cooperative" if seller == t.coop else "the administration" if seller == t.admin else "a home"] += take
                    if r[1] == 0:
                        q.popleft()
            if seller in t.homes:
                kept = max(0, s["amount"] - sum(a for _, a in s["paid_down"]) - sum(a for _, a in s["supported"]))
                if kept:
                    queue[seller].append([d["tick"], kept, buyer == t.coop])
    return ", ".join(f"at {w} {units(v)}" for w, v in at.most_common()) or "nothing"


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--upto", type=int, default=90, help="the last day read (default 90)")
    ap.add_argument("towns", nargs=4, metavar="TOWN=RUN", help="each of " + ", ".join(TOWNS))
    a = ap.parse_args()
    runs = dict(x.split("=", 1) for x in a.towns)
    if set(runs) != set(TOWNS):
        sys.exit(f"name each of {', '.join(TOWNS)} once")
    T = {k: Town(k, Path(runs[k]), a.upto) for k in TOWNS}
    print(f"Days 1-{a.upto}.")
    print()
    report_bars(T)
    report_demand(T)
    print("# The reading")
    print()
    for k in TOWNS:
        report_reading(T[k])


if __name__ == "__main__":
    main()
