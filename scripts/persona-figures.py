#!/usr/bin/env python3
r"""Print the persona figures the paper quotes, read off one civitas tape.

The paper's adoption section quotes what a town of model-driven personas did
on the ledger (`crates/civitas`): how often an offer was signed, how much of
the town's trade the ledger carried, what a defaulting debtor held, what a seed
member's sales were worth against the covered credit it stood behind, how far
its stakes reached. Those are readings of two kept tapes, `pilot-10` and
`pilot-11`, of ONE model on ONE world seed. They say what that town did and
nothing about what people will do.

    python3 scripts/persona-figures.py civitas-runs/pilot-11   (just persona-figures DIR)

prints, for the tape, every figure with its definition, one per line, in the
order the paper's table has them. The paper's sentence for a figure is the
script's output on the named tape.

**Not a gate.** The tapes are gitignored (tens of megabytes each, and a run
costs a model's tokens), so nothing in `ci` can run this: the paper's persona
figures are not reproducible without the tapes. The script reads the tape's
own files and nothing else:

  * `events.log`    the acts and their results, hash-framed (verified here);
  * `exchange.log`  the model's turns, hash-framed (verified here), read only
                    for the offer view the signer was shown;
  * `player/days.jsonl`  the ledger state at the close of every day, which
                    `edet-civitas index` re-derives from the tape through the
                    ledger's own code (`just civitas-read DIR`);
  * `manifest.json` the run's configuration.

It is stdlib-only and deterministic: two runs print the same bytes.

**What each figure is.** Amounts are the ledger's minor units, printed as
units. A "default" is a purchase row of the ledger that went `expired`; `d`
counts a defaulted purchase once, through every row its covered part sits in
afterwards (`Tape.defaulted`), and never a leg. A trade the town settled in
cash is read only where the note of its person's own day carried it
(`Tape.own_days`): a notified session's note shows none of the day's trades,
and each figure that reads cash prints what it left out. A purse is a holding,
not a choice: it is read as held, and beside it less what those trades had
moved into it. "Covered
credit booked" is, over every purchase row ever booked as covered, the original
amount less the uncovered part at the row's first sight. An offer is
"member to member" when both sides are ledger members; it is "decided" when
somebody other than its opener signed it or declined it. Its class is read from
the buyer's and the seller's state at the close of the day BEFORE the decision
(`days.jsonl`): the part of the amount netted against what the seller owes the
buyer, then the buyer's negative debt, then the buyer's capacity, then an IOU;
"covered whole" is no IOU part and some covered part, "mostly IOU" an IOU part
over half the amount. Where the tape carries the offer view the signer was
shown (`As it stands:` in `exchange.log`), the script also prints how often
that view and the state-read class agree.
"""

from __future__ import annotations

import argparse
import collections
import hashlib
import json
import re
import statistics
import struct
import sys
from pathlib import Path

WINDOW = 30  # a "term" in days, the persona town's payment term
MONEY = r"([0-9][0-9,]*\.[0-9]{2})"


def frames(path: Path) -> list:
    """The JSON payloads of a hash-framed log (u32 length, sha256, payload);
    a frame whose hash fails, or a tail that is not a whole frame, is fatal."""
    data = path.read_bytes()
    at, out = 0, []
    while at < len(data):
        if at + 36 > len(data):
            sys.exit(f"{path}: {len(data) - at} trailing bytes are not a frame")
        n = struct.unpack("<I", data[at : at + 4])[0]
        payload = data[at + 36 : at + 36 + n]
        if len(payload) != n or hashlib.sha256(payload).digest() != data[at + 4 : at + 36]:
            sys.exit(f"{path}: the frame at byte {at} fails its hash")
        out.append(json.loads(payload))
        at += 36 + n
    return out


def units(minor: float) -> str:
    return f"{minor / 100:,.2f}"


def pct(num: float, den: float, digits: int = 1) -> str:
    return f"{100 * num / den:.{digits}f}%" if den else "n/a"


def rate(xs: list) -> str:
    """'signed/decided = share' of the offers in xs."""
    n = len(xs)
    s = sum(1 for x in xs if x["out"] == "SIGNED")
    return f"{s}/{n} = {100 * s / n:.0f}%" if n else "0/0"


class Tape:
    def __init__(self, root: Path) -> None:
        self.root = root
        for need in ("manifest.json", "events.log", "player/days.jsonl"):
            if not (root / need).is_file():
                sys.exit(f"{root}: no {need}; a civitas run directory is indexed by `just civitas-read DIR`")
        self.manifest = json.loads((root / "manifest.json").read_text())
        self.events = frames(root / "events.log")
        self.days = [json.loads(l) for l in (root / "player" / "days.jsonl").read_text().splitlines() if l]
        self.by_tick = {d["tick"]: d for d in self.days}
        self.last = self.days[-1]["tick"]
        ticks = [e["tick"] for e in self.events if e["event"] == "tick_closed"]
        if ticks and ticks[-1] != self.last:
            sys.exit(f"{root}: the index ends at day {self.last}, the tape at day {ticks[-1]}; re-run `just civitas-read`")
        self.person_of = {m["id"]: m["person"] for d in self.days for m in d["members"]}
        self.seed_of: dict = {}
        for d in self.days:
            for m in d["members"]:
                if m["seed"]:
                    self.seed_of[m["id"]] = m["seed"]
        self.seeds = set(self.seed_of)
        self.seed_persons = {self.person_of[s] for s in self.seeds}
        # every contract row at its first sight, with the day it was first seen,
        # and at its last
        self.first: dict = {}
        self.final: dict = {}
        for d in self.days:
            for c in d["contracts"]:
                self.first.setdefault(c["id"], dict(c, tick=d["tick"]))
                self.final[c["id"]] = c
        self.first_default = next((d["tick"] for d in self.days if d["expired_today"]), None)
        # Whose own day each tick held (`own_days`): a trade settled in cash
        # is a person's choice only where their own day's note carried it.
        self.own_by_tick = {d["tick"]: self.own_days(d) for d in self.days}

    # ---- the tape ---------------------------------------------------------

    def describe(self, out: list) -> None:
        cfg = self.manifest["config"]
        out.append(("tape", f"{self.root.name}: {self.last} days, model {self.manifest['model']}, world seed "
                    f"{cfg['world_seed']}, {len(self.days[-1]['members'])} members at the end, "
                    f"{len(self.seeds)} seed members declaring {units(sum(self.seed_of.values()))} in all",
                    "the manifest and the last day of the index"))
        out.append(("first default", f"day {self.first_default}", "the first day a purchase row expires (`expired_today`)"))

    # ---- F1: what share of the town's trade the ledger carried -------------

    @staticmethod
    def own_days(d: dict) -> set:
        """The people whose own day the tick held: on its schedule, their first
        session of the tick a lived day. Any other session is notified, and its
        note showed none of the day's trades."""
        schedule = next((set(e["schedule"]) for e in d["events"] if e["event"] == "opened"), set())
        first, own = set(), set()
        for e in d["events"]:
            if e["event"] in ("day", "silent") and e["person"] not in first:
                first.add(e["person"])
                if e["event"] == "day" and e["person"] in schedule:
                    own.add(e["person"])
        return own

    def ledger_share(self, out: list) -> None:
        led = sum(c["original"] for c in self.first.values() if c["owed"] in ("purchase", "paid"))
        cash, unseen, unseen_n = 0, 0, 0
        for d in self.days:
            own = self.own_by_tick[d["tick"]]
            for s in d["settled"]:
                if not s["paid"]:
                    continue
                if s["person"] in own:
                    cash += s["amount"]
                else:
                    unseen += s["amount"]
                    unseen_n += 1
        out.append(("ledger share of trade", f"{pct(led, led + cash)} by value (ledger {units(led)}, cash {units(cash)}; "
                    f"{unseen_n} trades, {units(unseen)}, settled in sessions whose note never showed them, left out)",
                    "purchase rows booked on the ledger (an IOU part or paid whole from negative debt) at their original "
                    "amount, over those and every trade the town settled in cash at the end of its person's own day (on the "
                    "tick's schedule, the first session of the tick); a notified session's note shows none of the day's "
                    "trades, and where a tape settled them there they are left out"))

    # ---- F2: sign rates by class --------------------------------------------

    def offers(self) -> list:
        opened, decided = {}, {}
        for e in self.events:
            if e["event"] != "day":
                continue
            for act, res in zip(e["acts"], e["results"]):
                if act["act"] == "offer" and res["result"] == "opened" and act["ask"]["kind"] == "sell":
                    ask = act["ask"]
                    opened[res["digest"]] = dict(
                        tick=e["tick"], opener=e["person"], seller=ask["seller"].get("member"),
                        buyer=ask["buyer"].get("member"), amount=ask["amount_minor"], term=ask["term"],
                        digest=res["digest"])
                elif act["act"] in ("sign", "decline"):
                    out = {"applied": "SIGNED", "declined": "DECLINED"}.get(res["result"])
                    if out and act["digest"] in opened and e["person"] != opened[act["digest"]]["opener"] \
                            and act["digest"] not in decided:
                        decided[act["digest"]] = dict(tick=e["tick"], out=out, exchange=e["exchange"])
        rows = []
        for dg, o in opened.items():
            if dg in decided and o["seller"] is not None and o["buyer"] is not None:
                rows.append(dict(o, **decided[dg]))
        for r in rows:
            r["cls"] = self.state_class(r)
        return rows

    def state_class(self, r: dict) -> str | None:
        prev = self.by_tick.get(r["tick"] - 1)
        if prev is None:
            return None
        buyer = {m["id"]: m for m in prev["members"]}.get(r["buyer"])
        if buyer is None:
            return None
        owed = sum(
            c["outstanding"] for c in prev["contracts"]
            if c["debtor"] == r["seller"] and c["creditor"] == r["buyer"]
            and c["status"] in ("active", "expired") and c["owed"] in ("purchase", "creditor") and c["uncovered"] > 0)
        left = r["amount"] - min(owed, r["amount"])
        balance = min(buyer["negative_debt"], left)
        rest = left - balance
        covered = min(buyer["capacity"], rest) if 0 < r["term"] <= 365 else 0
        iou = rest - covered
        if left == 0:
            return "netted"
        if iou == 0:
            return "covered whole" if covered > 0 else "funded"
        return "mostly IOU" if iou * 2 > r["amount"] else "IOU up to half"

    def shown_classes(self, rows: list) -> dict:
        """The class of the split the signer was shown, where `exchange.log`
        carries it: digest -> class. The signer's turn is the exchange its
        decision names; the view is the `As it stands:` text after the offer's
        `(ref ...)`."""
        wanted = collections.defaultdict(list)
        for r in rows:
            wanted[r["exchange"]].append(r)
        got: dict = {}
        for x in frames(self.root / "exchange.log"):
            if x["id"] not in wanted:
                continue
            text = "\n".join(self.texts(x))
            for r in wanted[x["id"]]:
                i = text.find(f"(ref {r['digest'][:12]})")
                j = text.find("As it stands:", i) if i >= 0 else -1
                if j < 0:
                    continue
                end = text.find("\n", j)
                line = text[j : end if end > 0 else len(text)]
                if "not shown to you" in line:
                    continue
                if "not covered: all of it an IOU" in line:
                    got[r["digest"]] = "mostly IOU"
                    continue
                iou = self.minor(r"at least " + MONEY + " as an IOU", line)
                covered = self.minor(r"up to " + MONEY + " covered by the community", line)
                if iou == 0:
                    got[r["digest"]] = "covered whole" if covered > 0 else "funded"
                else:
                    got[r["digest"]] = "mostly IOU" if iou * 2 > r["amount"] else "IOU up to half"
        return got

    @staticmethod
    def minor(pattern: str, line: str) -> int:
        m = re.search(pattern, line)
        return round(float(m.group(1).replace(",", "")) * 100) if m else 0

    @staticmethod
    def texts(exchange: dict) -> list:
        out = []
        for m in exchange.get("messages", []):
            c = m.get("content")
            if isinstance(c, str):
                out.append(c)
                continue
            for b in c or []:
                if b.get("type") == "text":
                    out.append(b["text"])
                elif b.get("type") == "tool_result":
                    cc = b.get("content")
                    if isinstance(cc, str):
                        out.append(cc)
                    elif isinstance(cc, list):
                        out += [y.get("text", "") for y in cc if isinstance(y, dict)]
        return out

    def sign_rates(self, out: list) -> None:
        rows = [r for r in self.offers() if r["cls"] is not None]
        defs = ("member-to-member sale offers that somebody other than the opener signed or declined, "
                "classed by the buyer's and seller's state at the close of the day before the decision")
        windows = [(a, min(a + WINDOW - 1, self.last)) for a in range(1, self.last + 1, WINDOW)]
        for cls in ("covered whole", "mostly IOU"):
            xs = [r for r in rows if r["cls"] == cls]
            before = [r for r in xs if self.first_default is None or r["tick"] < self.first_default]
            after = [r for r in xs if self.first_default is not None and r["tick"] >= self.first_default]
            out.append((f"signed, {cls}", f"all {rate(xs)}; before the first default {rate(before)}; after it {rate(after)}", defs))
            line = "; ".join(f"days {a}-{b} {rate([r for r in xs if a <= r['tick'] <= b])}" for a, b in windows)
            out.append((f"signed, {cls}, by {WINDOW} days", line, "the same offers, by the day the decision was taken"))
        n_seen = 0
        try:
            shown = self.shown_classes(rows)
        except FileNotFoundError:
            shown = {}
        if shown:
            agree = sum(1 for r in rows if r["digest"] in shown and shown[r["digest"]] == r["cls"])
            n_seen = sum(1 for r in rows if r["digest"] in shown)
            sh = [r for r in rows if r["digest"] in shown]
            for cls in ("covered whole", "mostly IOU"):
                xs = [r for r in sh if shown[r["digest"]] == cls]
                out.append((f"signed, {cls}, by the view shown", rate(xs),
                            "the same offers classed by the split the signer was shown (`As it stands:` in the exchange log)"))
            out.append(("state class = shown class", f"{agree}/{n_seen} = {100 * agree / n_seen:.0f}%",
                        "offers whose state-read class equals the class of the view the signer was shown"))
        else:
            out.append(("view shown", "none: the exchange log carries no `As it stands:` line on this tape",
                        "so the class above is read from the state alone"))

    # ---- F3, F4: the defaulting debtors --------------------------------------

    def defaults(self, out: list) -> None:
        prev: dict = {}
        offered = set()
        for e in self.events:
            if e["event"] != "day":
                continue
            for act, res in zip(e["acts"], e["results"]):
                if act["act"] == "offer" and res["result"] == "opened" and act["ask"]["kind"] == "sell":
                    ask = act["ask"]
                    s, b = ask["seller"], ask["buyer"]
                    sp = self.person_of.get(s["member"]) if "member" in s else s.get("person")
                    bp = self.person_of.get(b["member"]) if "member" in b else b.get("person")
                    offered.add((e["tick"], sp, bp))
        rows = []
        # What settlements in sessions that never showed them had moved into
        # each purse so far: received less paid.
        unseen_net: dict = collections.Counter()
        for d in self.days:
            t = d["tick"]
            for s in d["settled"]:
                if s["paid"] and s["person"] not in self.own_by_tick[t]:
                    unseen_net[s["seller"]] += s["amount"]
                    unseen_net[s["buyer"]] -= s["amount"]
            cash = {p["person"]: p["cash"] for p in d["purses"]}
            for cid in d["expired_today"]:
                c0 = self.first.get(cid)
                if not c0 or c0["owed"] != "purchase":
                    continue
                before = prev.get(cid, c0)
                debtor = self.person_of[c0["debtor"]]
                owed = max(
                    sum(c["outstanding"] for c in prev.values()
                        if c["debtor"] == c0["debtor"] and c["status"] in ("active", "expired")
                        and c["maturity_epoch"] <= c0["maturity_epoch"]),
                    before["outstanding"])
                # The debtor's own sales to members left in cash, on its own
                # day, and those settled in a session of its that never showed
                # them, which it never chose.
                sold, unseen, unseen_sales = 0, 0, {}
                for dd in self.days:
                    if c0["tick"] <= dd["tick"] <= t:
                        mem = {m["person"] for m in dd["members"]}
                        for i, s in enumerate(dd["settled"]):
                            if (s["seller"] == debtor and s["person"] == debtor and s["paid"] and s["buyer"] in mem
                                    and (dd["tick"], debtor, s["buyer"]) not in offered):
                                if debtor in self.own_by_tick[dd["tick"]]:
                                    sold += s["amount"]
                                else:
                                    unseen += s["amount"]
                                    unseen_sales[(dd["tick"], i)] = s["amount"]
                held = cash.get(debtor, 0)
                rows.append(dict(tick=t, debtor=debtor, out=before["outstanding"], owed=owed, held=held,
                                 less=max(0, held - unseen_net[debtor]), sold=sold, unseen=unseen,
                                 unseen_sales=unseen_sales))
            prev = {c["id"]: c for c in d["contracts"]}
        if not rows:
            out.append(("defaults", "none", "no purchase row expired"))
            return
        held = [r["held"] / r["out"] for r in rows if r["out"] > 0]
        less = [r["less"] / r["out"] for r in rows if r["out"] > 0]
        out.append(("purse on the day of a default", f"median {statistics.median(held):.0f} times the row's outstanding amount, over {len(held)} defaulted rows",
                    "the debtor's cash purse as held on the day its purchase row expired, over that row's outstanding amount"))
        out.append(("purse on the day of a default, less the trades no note showed",
                    f"median {statistics.median(less):.0f} times the row's outstanding amount, over {len(less)} defaulted rows",
                    "the same purse less the net cash (received less paid) that settlements in sessions whose note never "
                    "showed them had moved into it by then, over that row's outstanding amount"))
        early = [r for r in rows if r["tick"] <= 3 * WINDOW]
        for label, rs in (("through day 90", early), ("whole tape", rows)):
            if not rs:
                continue
            able = sum(1 for r in rs if r["sold"] >= r["owed"])
            with_unseen = sum(1 for r in rs if r["sold"] + r["unseen"] >= r["owed"])
            debtors = collections.defaultdict(list)
            for r in rs:
                debtors[r["debtor"]].append(r)
            able_d = sum(1 for v in debtors.values() if any(r["sold"] >= r["owed"] for r in v))
            left = {k: a for r in rs for k, a in r["unseen_sales"].items()}
            out.append((f"could have paid, {label}", f"{able}/{len(rs)} = {100 * able / len(rs):.0f}% of defaulted rows; "
                        f"{able_d}/{len(debtors)} = {100 * able_d / len(debtors):.0f}% of debtors",
                        "the debtor sold to members for cash (no offer on the ledger for that trade), from the row's first day to its "
                        "expiry, at least what it owed on rows due by then, counting the sales its own day's note carried and it "
                        f"left off edet; left out, {len(left)} sales, {units(sum(left.values()))}, settled in the debtors' "
                        f"sessions whose note never showed them, which counted would make it {with_unseen}/{len(rs)} rows"))

    # ---- F5: the seed members -----------------------------------------------

    @staticmethod
    def purchase_of(c: dict) -> tuple:
        """The purchase a row is part of: its debtor, creation and acceptance
        epochs, which every piece of it keeps (a subrogated piece, a carried
        piece, the purchase row itself)."""
        return (c["debtor"], c["created_epoch"], c["accepted_epoch"])

    def defaulted(self, covered: list) -> tuple:
        """`d`, once per purchase: (the covered part still owed when the tape
        ends, the same purchases' covered part on the day before each fell
        into default, how many purchases).

        After a default the covered part of a purchase is no longer on its
        row alone. Where the seller lent past the cover the row keeps that
        remnant, uncovered, and every seed member's (or the guarantor's) share
        is a piece of a new id; where it did not, the row becomes the first
        share's piece and the others are new rows; a carried purchase is
        pieces under new ids before it falls into default at all. Every piece
        keeps the purchase's debtor, creation and acceptance epochs, so the
        covered rows sharing those are the purchase. A leg names its own
        debtor as its creditor: the seed member's debt, never the
        defaulter's, and read nowhere here."""
        key, leg = self.purchase_of, lambda c: c["debtor"] == c["creditor"]
        keys = {key(c) for c in covered}
        part = lambda c: max(0, c["outstanding"] - c["uncovered"]) if c["covered"] else 0
        end = collections.Counter()
        for c in self.days[-1]["contracts"]:
            if not leg(c) and c["status"] == "expired" and c["covered"] and key(c) in keys:
                end[key(c)] += part(c)
        at_default = collections.Counter()
        prev: dict = {}
        for d in self.days:
            # The covered part of each row the day's sweep marked, as it stood
            # the day before; pieces the default writes are new rows and enter
            # nothing.
            entering = collections.Counter()
            for cid in d["expired_today"]:
                p = prev.get(cid)
                if p is not None and not leg(p) and p["status"] == "active" and key(p) in keys:
                    entering[key(p)] += part(p)
            # What a carry took off those rows at the same boundary, before
            # the sweep: the carried pieces it wrote, at what they were written
            # for.
            for c in d["contracts"]:
                if (key(c) in entering and not leg(c) and self.first[c["id"]]["tick"] == d["tick"]
                        and c["status"] == "active" and c["covered"] and c["owed"] == "creditor"):
                    entering[key(c)] -= c["original"]
            for k, v in entering.items():
                at_default[k] += max(0, v)
            prev = {c["id"]: c for c in d["contracts"]}
        owing = {k for k, v in end.items() if v > 0}
        fell = {cid for d in self.days for cid in d["expired_today"]}
        purchases = sum(1 for c in covered if key(c) in owing and c["id"] in fell)
        return sum(end.values()), sum(at_default[k] for k in owing), purchases

    def seeds_account(self, out: list) -> None:
        covered = [c for c in self.first.values() if c["owed"] == "purchase" and c["covered"]]
        booked = sum(c["original"] - c["uncovered"] for c in covered)
        guarantor = sum(1 for c in covered if c["guarantor"] is not None)
        sales = sum(c["original"] for c in self.first.values()
                    if c["owed"] in ("purchase", "paid") and c["creditor"] in self.seeds)
        sales_out = sum(c["original"] for c in self.first.values()
                        if c["owed"] in ("purchase", "paid") and c["creditor"] in self.seeds and c["debtor"] not in self.seeds)
        d_end, d_def, unpaid = self.defaulted(covered)
        out.append(("covered credit booked", f"{units(booked)} over {len(covered)} rows, {guarantor} of them with a guarantor",
                    "purchase rows booked covered: original less the uncovered part at first sight"))
        s_ = sales / booked
        out.append(("s, seed members' sales", f"{pct(sales, booked)} of covered credit booked ({units(sales)}; {pct(sales_out, booked)} to buyers that are not seed members)",
                    "purchase rows (an IOU part or paid whole from negative debt) a seed member is the creditor of, at their original "
                    "amount, over the covered credit booked; cash sales are not counted"))
        d_e = d_end / booked
        out.append(("d, defaulted and unpaid", f"{pct(d_end, booked)} of covered credit booked ({units(d_end)} on {unpaid} purchases)",
                    "the covered part still owed when the tape ends of the purchases booked covered that defaulted, each "
                    "purchase once, read on every row it sits in after the default (the purchase row while it carries it, the "
                    "pieces subrogated to the seed members or the guarantor, a carried piece handed back): the `expired` covered "
                    "rows sharing the purchase's debtor, creation and acceptance epochs, outstanding less uncovered; never a leg "
                    "(a row naming its own debtor as its creditor), which is its seed member's debt"))
        out.append(("d, at the moment of default", f"{pct(d_def, booked)} of covered credit booked ({units(d_def)}, the same {unpaid} purchases)",
                    "the covered part of the same purchases on the day before each fell into default, before any later payment, "
                    "less what a carry took off it at that boundary"))
        out.append(("margin d/s", f"{100 * d_e / s_:.1f}% (d at the tape's end), {100 * (d_def / booked) / s_:.1f}% (d at the moment of default)",
                    "the margin m that m s >= d asks: d over s, by each reading of d"))

    def reach(self, out: list) -> None:
        cut = [(sum(w for c, _, w in d["edges"] if c in self.seeds), d) for d in self.days]
        peak, pd = max(cut, key=lambda x: (x[0], -x[1]["tick"]))
        out.append(("seed members' stakes on others, peak", f"{units(peak)} of {units(pd['seed'])} seed = {pct(peak, pd['seed'])}, on day {pd['tick']}",
                    "the sum of the stake edges out of seed members, on the day it is largest"))
        ratios = []
        for total, d in cut:
            if total > 0 and d["tick"] > 7:
                live = sum(max(0, c["outstanding"] - c["uncovered"]) for c in d["contracts"]
                           if c["covered"] and c["status"] in ("active", "expired"))
                ratios.append(live / total)
        if ratios:
            out.append(("covered credit against that cut", f"{100 * min(ratios):.0f}% to {100 * max(ratios):.0f}%, median {100 * statistics.median(ratios):.0f}%, over days 8 to {self.last}",
                        "per day, the covered part still owed on active and expired covered rows over the sum of the stake edges out of seed members"))
        ious = [c for c in self.first.values() if c["owed"] == "purchase" and c["creditor"] in self.seeds and c["uncovered"] > 0]
        seed_sales = [(s, s["person"] in self.own_by_tick[d["tick"]]) for d in self.days for s in d["settled"]
                      if s["paid"] and s["seller"] in self.seed_persons]
        cash_sales = [s for s, own in seed_sales if own]
        unseen_sales = [s for s, own in seed_sales if not own]
        rows = [c for c in self.first.values() if c["owed"] in ("purchase", "paid")]
        bought = sum(1 for c in rows if c["debtor"] in self.seeds)
        out.append(("seed members as buyers on the ledger", f"{bought} of {len(rows)} purchase rows",
                    "purchase rows (an IOU part or paid whole from negative debt) whose debtor, the buyer, is a seed member"))
        out.append(("seed members' IOUs booked", f"{len(ious)} rows",
                    "purchase rows with a seed member as creditor and an uncovered (IOU) part at first sight"))
        theirs = [s for s in cash_sales if s["person"] == s["seller"]]
        out.append(("seed members' cash sales", f"{len(cash_sales)} trades, {units(sum(s['amount'] for s in cash_sales))}; "
                    f"{len(theirs)} of them, {units(sum(s['amount'] for s in theirs))}, on the seed member's own note",
                    "trades a seed member sold that the town settled in cash at the end of the own day of the person whose "
                    "note carried them, the seed member's or its buyer's, nobody having recorded them on edet; left out, "
                    f"{len(unseen_sales)} trades, {units(sum(s['amount'] for s in unseen_sales))}, settled in sessions "
                    "whose note never showed them"))
        kinds = collections.Counter()
        for e in self.events:
            if e["event"] == "day":
                for act in e["acts"]:
                    kinds[act["act"] + (" " + act["ask"]["kind"] if "ask" in act else "")] += 1
        out.append(("beneficiary listings", f"{kinds.get('offer list_beneficiaries', 0) + kinds.get('solo list_beneficiaries', 0)}",
                    "acts that list beneficiaries (the personas' `support` tool); the acts taken were "
                    + ", ".join(f"{k} {v}" for k, v in sorted(kinds.items()))))


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("tape", type=Path, help="a civitas run directory (events.log, exchange.log, player/days.jsonl)")
    args = ap.parse_args()
    tape = Tape(args.tape)
    out: list = []
    tape.describe(out)
    tape.ledger_share(out)
    tape.sign_rates(out)
    tape.defaults(out)
    tape.seeds_account(out)
    tape.reach(out)
    for name, value, definition in out:
        print(f"{name}: {value}")
        print(f"    defined: {definition}")


if __name__ == "__main__":
    main()
