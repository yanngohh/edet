//! `edet-swarm` — run the corpus, search fresh seeds, replay one, or take the
//! distributional reading.
//!
//! The search is deliberately OUT of band. A randomised search inside a gate
//! is a gate that goes red for a reason nobody can reproduce; what goes in the
//! gate is the pinned corpus, and what a search finds becomes a corpus entry.

use std::collections::BTreeMap;

use edet_swarm::driver::Audit;
use edet_swarm::population::Population;
use edet_swarm::run::{run, run_population, run_population_state, Run};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = args.first().map(|s| s.as_str()).unwrap_or("help");
    let flags = parse(&args);
    let code = match cmd {
        "corpus" => corpus(&flags),
        "search" => search(&flags),
        "replay" => replay(&flags),
        "q2" => q2(&flags),
        "support" => support(&flags),
        "lapse" => lapse(&flags),
        "municipality" => municipality(&flags),
        "producer" => producer(&flags),
        "carry" => carry(&flags),
        "fraction" => fraction(&flags),
        _ => {
            usage();
            0
        }
    };
    std::process::exit(code);
}

fn usage() {
    eprintln!(
        "edet-swarm — a population of behaving agents over the real transition function

  corpus                                   run every pinned entry and report
  search  --from N --count N [--population P] [--ticks T] [--members N]
  replay  --seed S --population P --ticks T [--until T] [--members N]
  q2      --seeds N --population P --ticks T [--members N]
  support --seeds N [--from N] [--members N] [--season T] [--ticks T] [--share F] [--unlisted K] [--terms 30:60,60:90,90:100]
  lapse   --seeds N [--from N] [--members N] [--ticks T] [--hoarders F] [--fade 1,2,4]
  producer --seeds N [--from N] [--members N] [--ticks T] [--season T] [--producers P] [--share F] [--sells F]
  municipality --seeds N [--from N] [--members N] [--ticks T] [--share F] [--rate F] [--amount M] [--bill E:M]
  carry   --seeds N [--from N] [--members N] [--ticks T]
  fraction --seeds N [--from N] [--members N] [--ticks T] [--phi 1,0.5,0.25] [--populations honest,everything]

populations: {}",
        Population::all_names().join(", ")
    );
}

// --------------------------------------------------------------- the flags --

fn parse(args: &[String]) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let mut i = 1;
    while i < args.len() {
        if let Some(name) = args[i].strip_prefix("--") {
            let value = args.get(i + 1).cloned().unwrap_or_else(|| "true".into());
            out.insert(name.to_string(), value);
            i += 2;
        } else {
            i += 1;
        }
    }
    out
}

fn num(f: &BTreeMap<String, String>, name: &str, default: u64) -> u64 {
    f.get(name).and_then(|v| v.parse().ok()).unwrap_or(default)
}

fn text(f: &BTreeMap<String, String>, name: &str, default: &str) -> String {
    f.get(name).cloned().unwrap_or_else(|| default.to_string())
}

fn members(f: &BTreeMap<String, String>) -> Option<usize> {
    f.get("members").and_then(|v| v.parse().ok())
}

// ------------------------------------------------------------- the commands --

fn corpus(_f: &BTreeMap<String, String>) -> i32 {
    let entries = match edet_swarm::corpus::load() {
        Ok(e) => e,
        Err(e) => {
            eprintln!("{e}");
            return 2;
        }
    };
    let mut bad = 0;
    for entry in &entries {
        let report = match run(&entry.run) {
            Ok(r) => r,
            Err(e) => {
                println!("{:<26} could not run: {e}", entry.name);
                bad += 1;
                continue;
            }
        };
        let same = report.summary == entry.expect;
        let mark = if same { "pinned" } else { "MOVED" };
        println!(
            "{:<26} {mark:<7} {} ticks, {} members, {} rows, root {}",
            entry.name,
            report.summary.ticks,
            report.summary.members_final,
            report.summary.accepted_minor,
            &report.summary.state_root[..8.min(report.summary.state_root.len())]
        );
        if let Some(v) = &report.violation {
            println!("  {v}");
            bad += 1;
        }
        if !same {
            bad += 1;
        }
    }
    if bad > 0 {
        eprintln!("\n{bad} entries moved. `just swarm-pin` rewrites them — read the diff.");
    }
    i32::from(bad > 0)
}

/// Fresh seeds, in parallel, one seed per thread. Runs are independent by
/// construction, so the only thing parallelism can change is wall clock.
fn search(f: &BTreeMap<String, String>) -> i32 {
    use rayon::prelude::*;
    let from = num(f, "from", 1);
    let count = num(f, "count", 256);
    let population = text(f, "population", "everything");
    let ticks = num(f, "ticks", 365);
    let members = members(f);
    let found: Vec<_> = (from..from + count)
        .into_par_iter()
        .filter_map(|seed| {
            let cfg = Run {
                seed,
                population: population.clone(),
                members,
                ticks,
                // A search wants throughput and a violation named exactly, and
                // it gets both: the tick audit finds it, and the replay in
                // `EveryTransition` names the transition.
                audit: Audit::EveryTick,
                metrics_every: 0,
                measure_ceiling: false,
            };
            run(&cfg).ok().and_then(|r| r.violation)
        })
        .collect();
    for v in &found {
        println!("{}", serde_json::to_string_pretty(v).unwrap_or_default());
        println!("{v}");
    }
    if found.is_empty() {
        println!("{count} seeds of `{population}` over {ticks} ticks: no invariant broken.");
        0
    } else {
        1
    }
}

fn replay(f: &BTreeMap<String, String>) -> i32 {
    let ticks = num(f, "ticks", 365);
    let cfg = Run {
        seed: num(f, "seed", 1),
        population: text(f, "population", "everything"),
        members: members(f),
        ticks,
        audit: Audit::EveryTransition,
        metrics_every: num(f, "metrics-every", 30),
        measure_ceiling: false,
    };
    let until = num(f, "until", ticks);
    let mut pop = match Population::named(&cfg.population) {
        Some(p) => p,
        None => {
            eprintln!("no population named {}", cfg.population);
            return 2;
        }
    };
    if let Some(n) = cfg.members {
        pop.resize(n);
    }
    let report = run_population(&cfg, &pop, until);
    println!("{}", serde_json::to_string_pretty(&report).unwrap_or_default());
    match &report.violation {
        Some(v) => {
            eprintln!("\n{v}");
            1
        }
        None => 0,
    }
}

/// **Every figure is a ratio against a control aged identically.** An epoch
/// advance decays every stake, so a control that has not advanced the same
/// number of epochs is not a control — and an absolute reading off this box is
/// a figure about the box.
fn q2(f: &BTreeMap<String, String>) -> i32 {
    let seeds = num(f, "seeds", 50);
    let population = text(f, "population", "everything");
    let ticks = num(f, "ticks", 365);
    let members = members(f);
    let Some(pop) = Population::named(&population) else {
        eprintln!("no population named {population}");
        return 2;
    };
    let mut pop = pop;
    if let Some(n) = members {
        pop.resize(n);
    }
    if !pop.has_treatment() {
        eprintln!(
            "`{population}` has no treatment seat: the treatment IS the control, and every ratio would read \
             1.000 for want of a comparison. Q2 is for a population with something to replace."
        );
        return 2;
    }
    let control = pop.control();

    // One seed is one thread: runs are independent by construction, so the
    // only thing parallelism can change is wall clock.
    use rayon::prelude::*;
    let pairs: Vec<(Agg, Agg)> = (1..=seeds)
        .into_par_iter()
        .map(|seed| {
            let cfg = Run {
                seed,
                population: population.clone(),
                members,
                ticks,
                audit: Audit::EveryTick,
                metrics_every: ticks,
                measure_ceiling: true,
            };
            let mut t = Agg::default();
            let mut c = Agg::default();
            t.add(&run_population(&cfg, &pop, ticks));
            c.add(&run_population(&cfg, &control, ticks));
            (t, c)
        })
        .collect();
    let mut t = Agg::default();
    let mut c = Agg::default();
    for (a, b) in &pairs {
        t.merge(a);
        c.merge(b);
    }
    println!("\n`{population}`, seeds 1..={seeds}, {ticks} ticks, treatment over a control aged identically\n");
    println!("{:<32} {:^21} {:^21} {:>10}", "", "treatment", "control", "ratio");
    row("covered share", t.covered, t.accepted, c.covered, c.accepted);
    row("deadlocked ticks", t.deadlocked, t.ticks, c.deadlocked, c.ticks);
    row("top-decile capacity", t.top.0, t.top.1, c.top.0, c.top.1);
    row("capacity held by non-conferrers", t.hoarded.0, t.hoarded.1, c.hoarded.0, c.hoarded.1);
    row("rows a ceiling pushed uncovered", t.ceiling, t.rows, c.ceiling, c.rows);
    println!(
        "\nNothing here is pinned and nothing is written into the tree. Quote a figure only\nbeside the command that printed it, this seed range and this population."
    );
    0
}

#[derive(Default)]
struct Agg {
    accepted: u64,
    covered: u64,
    ticks: u64,
    deadlocked: u64,
    rows: u64,
    ceiling: u64,
    top: (u64, u64),
    hoarded: (u64, u64),
}

impl Agg {
    fn merge(&mut self, o: &Agg) {
        self.accepted += o.accepted;
        self.covered += o.covered;
        self.ticks += o.ticks;
        self.deadlocked += o.deadlocked;
        self.rows += o.rows;
        self.ceiling += o.ceiling;
        self.top.0 += o.top.0;
        self.top.1 += o.top.1;
        self.hoarded.0 += o.hoarded.0;
        self.hoarded.1 += o.hoarded.1;
    }

    fn add(&mut self, r: &edet_swarm::run::Report) {
        let s = &r.summary;
        self.accepted += s.accepted_minor;
        self.covered += s.covered_minor;
        self.ticks += s.ticks;
        self.deadlocked += s.deadlocked_ticks;
        self.ceiling += s.ceiling_uncovered;
        self.rows += s.rows_accepted;
        self.top.0 += s.capacity.top_decile.0;
        self.top.1 += s.capacity.top_decile.1;
        self.hoarded.0 += s.capacity.non_conferrer_share.0;
        self.hoarded.1 += s.capacity.non_conferrer_share.1;
    }
}

/// One line of the table: both shares, exactly, and the ratio between them.
///
/// **Both numerator and denominator are printed**, because a ratio alone
/// cannot say whether it is a ratio of anything: `0 / 0` against `0 / 0` is
/// "neither population did this", which reads as 1.000 and means nothing at
/// all. That case prints a dash rather than a number.
fn row(name: &str, tn: u64, td: u64, cn: u64, cd: u64) {
    let f = |n: u64, d: u64| if d == 0 { 0.0 } else { n as f64 / d as f64 };
    let (a, b) = (f(tn, td), f(cn, cd));
    let ratio = if tn == 0 && cn == 0 {
        "        — ".to_string()
    } else if b == 0.0 {
        "        ∞ ".to_string()
    } else {
        format!("{:>10.3}", a / b)
    };
    println!("{name:<32} {tn:>10} / {td:<10} {cn:>10} / {cd:<10} {ratio}");
}

// ------------------------------------------------------------- support --

/// **Support through a bad season**, in two arms over the same seeds: nobody
/// supports the members who stop selling, or six supporters direct a share of
/// their sales proceeds to them. Every trade is a purchase, as the wallet
/// records it.
///
/// From `--season` on, the last three members sell nothing, buy nothing and
/// take no new credit; six members who have traded with them since genesis
/// list them that same tick at `--share` of their proceeds between them. What
/// is read is what the three were marked in default for, beside what the
/// supporters themselves were, and total standing. Nothing here is pinned.
fn support(f: &BTreeMap<String, String>) -> i32 {
    use edet_state::types::{ContractStatus, MemberId};
    use edet_swarm::archetypes::Archetype;
    let seeds = num(f, "seeds", 20);
    let from = num(f, "from", 1);
    let season = num(f, "season", 90);
    let ticks = num(f, "ticks", season + 90);
    let n = members(f).unwrap_or(30);
    let share: f64 = text(f, "share", "0.3").parse().unwrap_or(0.3);
    let terms: Vec<(u64, u64)> = text(f, "terms", "30:100")
        .split(',')
        .filter_map(|t| t.split_once(':').and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?))))
        .collect();
    let Some(mut base) = Population::named("honest") else { return 2 };
    base.honest.sell_share = 1.0;
    base.honest.terms = terms.clone();
    base.resize(n);
    let seed_count = base.seed_members.len();
    let benef: Vec<MemberId> = ((n - 3)..n).map(|i| i as MemberId).collect();
    // Members who stop selling too and whom nobody lists: nothing but a
    // listing's line relieves a debtor, so they show what the three would
    // meet unlisted.
    let unlisted_n = num(f, "unlisted", 0) as usize;
    let unlisted: Vec<MemberId> = ((n - 3 - unlisted_n)..(n - 3)).map(|i| i as MemberId).collect();
    let supporters: Vec<MemberId> = (seed_count..seed_count + 6).map(|i| i as MemberId).collect();

    let arm = |supported: bool| -> Population {
        let mut pop = base.clone();
        let h = base.honest.clone();
        pop.seed_members = pop
            .seed_members
            .iter()
            .map(|&(_, s)| (Archetype::Honest(h.clone()), s))
            .collect();
        pop.ordinary = (seed_count..n)
            .map(|i| {
                let id = i as MemberId;
                let mut p = h.clone();
                p.list_at = season;
                if benef.contains(&id) || unlisted.contains(&id) {
                    p.season_from = season;
                }
                if supported && supporters.contains(&id) {
                    p.benef = benef.clone();
                    p.benef_share = share;
                }
                Archetype::Honest(p)
            })
            .collect();
        pop
    };
    let without_lapse = |mut p: Population| {
        p.params.lapse = Some(false);
        p
    };
    let arms = [
        ("nobody supports", arm(false)),
        ("supported", arm(true)),
        ("nobody, rule off", without_lapse(arm(false))),
        ("supported, rule off", without_lapse(arm(true))),
    ];

    // One seed of one arm, audited after every transition: what a violation
    // the sweep reported is reproduced with.
    if let (Some(seed), Some(a)) =
        (f.get("seed").and_then(|s| s.parse::<u64>().ok()), f.get("arm").and_then(|s| s.parse::<usize>().ok()))
    {
        let cfg = Run {
            seed,
            population: "honest".into(),
            members: Some(n),
            ticks,
            audit: Audit::EveryTransition,
            metrics_every: ticks,
            measure_ceiling: false,
        };
        let (r, _) = run_population_state(&cfg, &arms[a].1, ticks);
        match &r.violation {
            Some(v) => println!("{}: {v}", arms[a].0),
            None => println!("{}: no violation", arms[a].0),
        }
        return if r.violation.is_some() { 1 } else { 0 };
    }
    use rayon::prelude::*;
    println!(
        "\nsupport: {n} members, beneficiaries {benef:?} stop selling at tick {season}, supporters {supporters:?} \
         directing {share} of their proceeds, {ticks} ticks, terms {terms:?}, seeds {from}..={}\n",
        from + seeds - 1
    );
    println!(
        "{:<20} {:>14} {:>12} {:>12} {:>14} {:>14} {:>14}",
        "", "benef. default", "benef. ever", "supp. ever", "total stake", "total capacity", "unlisted ever"
    );
    for (name, pop) in &arms {
        let rows: Vec<[u64; 6]> = (from..from + seeds)
            .into_par_iter()
            .map(|seed| {
                let cfg = Run {
                    seed,
                    population: "honest".into(),
                    members: Some(n),
                    ticks,
                    audit: Audit::EveryTick,
                    metrics_every: ticks,
                    measure_ceiling: false,
                };
                let (r, st) = run_population_state(&cfg, pop, ticks);
                if let Some(v) = &r.violation {
                    eprintln!("VIOLATION, seed {seed}: {v}");
                }
                // What stands in default at the end, and every row that was
                // ever in default: one a later receipt cured is `Cured`, and
                // nothing is retired inside the run.
                let mut o = [0u64; 6];
                for c in st.contracts.values() {
                    let now = c.status == ContractStatus::Expired;
                    let ever = now || c.status == ContractStatus::Cured;
                    if benef.contains(&c.debtor) {
                        if now {
                            o[0] += c.outstanding;
                        }
                        o[1] += u64::from(ever);
                    } else if supporters.contains(&c.debtor) {
                        o[2] += u64::from(ever);
                    } else if unlisted.contains(&c.debtor) {
                        o[5] += u64::from(ever);
                    }
                }
                o[3] = st.edges.values().sum();
                o[4] = st.members.keys().map(|&id| st.capacity_raw_minor(id)).sum();
                o
            })
            .collect();
        let t = rows.iter().fold([0u64; 6], |mut a, r| {
            for k in 0..6 {
                a[k] += r[k];
            }
            a
        });
        println!("{name:<20} {:>14} {:>12} {:>12} {:>14} {:>14} {:>14}", t[0], t[1], t[2], t[3], t[4], t[5]);
    }
    println!(
        "\nMinor units and rows, summed over seeds: rule off runs `Params::lapse` false, so no listing runs negative \
         debt down and no leg is levied; benef. default is what stands expired at the end, and \
         the two ever columns count rows the sweep marked, cured since or not. Nothing here is pinned; quote a \
         figure beside `just swarm-support`, its seed range and its flags."
    );
    0
}

/// **Negative debt that is never spent**, read on the real transition function: a
/// fraction of the members sell and never buy (`Archetype::Hoarder`), and the
/// arms run the same seeds with the rule off (`Params::lapse`: no listing's
/// line, no levy for legs) and on, at every window `--fade` names (in terms,
/// `ParamKey::FadeTerms`, which stamps each part). A control with nobody
/// hoarding is aged the same ticks at each window.
/// It reads the debt left in default, the volume traded and covered, what
/// the levy took from holders and lent from the reserve and what the
/// hand-back returned over the run (`BoundaryFlows`), and the negative debt
/// still held at the end.
fn lapse(f: &BTreeMap<String, String>) -> i32 {
    use edet_state::types::ContractStatus;
    use edet_swarm::archetypes::{hoarder, Archetype};
    let seeds = num(f, "seeds", 8);
    let from = num(f, "from", 1);
    let ticks = num(f, "ticks", 365);
    let n = members(f).unwrap_or(40);
    let share: f64 = text(f, "hoarders", "0.2").parse().unwrap_or(0.2);
    let windows: Vec<f64> = text(f, "fade", "2").split(',').filter_map(|w| w.trim().parse().ok()).collect();
    let Some(mut base) = Population::named("honest") else { return 2 };
    base.resize(n);
    let seed_count = base.seed_members.len();
    let hoard = ((n - seed_count) as f64 * share).round() as usize;

    let arm = |hoarding: bool, lapse: Option<bool>, fade: Option<f64>| -> Population {
        let mut pop = base.clone();
        pop.params.lapse = lapse;
        pop.params.fade_terms = fade;
        let h = base.honest.clone();
        pop.seed_members = pop
            .seed_members
            .iter()
            .map(|&(_, s)| (Archetype::Honest(h.clone()), s))
            .collect();
        pop.ordinary = (seed_count..n)
            .map(|i| {
                if hoarding && i >= n - hoard {
                    Archetype::Hoarder(hoarder::Params::default())
                } else {
                    Archetype::Honest(h.clone())
                }
            })
            .collect();
        pop
    };
    let mut arms = vec![("hoarders, rule off".to_string(), arm(true, Some(false), None))];
    for &w in &windows {
        arms.push((format!("nobody hoards, {w} terms"), arm(false, None, Some(w))));
        arms.push((format!("hoarders, {w} terms"), arm(true, None, Some(w))));
    }
    use rayon::prelude::*;
    println!(
        "\nlapse: {n} members, {hoard} of them selling and never buying, {ticks} ticks, seeds {from}..={}\n",
        from + seeds - 1
    );
    println!(
        "{:<26} {:>12} {:>13} {:>13} {:>11} {:>11} {:>10} {:>11} {:>10} {:>11} {:>6} {:>6}",
        "",
        "in default",
        "traded",
        "covered",
        "levied",
        "from resv",
        "handed bk",
        "owed bk",
        "reserve",
        "held",
        "resid",
        "wiped"
    );
    for (name, pop) in &arms {
        let rows: Vec<[u64; 11]> = (from..from + seeds)
            .into_par_iter()
            .map(|seed| {
                let cfg = Run {
                    seed,
                    population: "honest".into(),
                    members: Some(n),
                    ticks,
                    audit: Audit::EveryTick,
                    metrics_every: ticks,
                    measure_ceiling: false,
                };
                let (r, st) = run_population_state(&cfg, pop, ticks);
                if let Some(v) = &r.violation {
                    eprintln!("VIOLATION, seed {seed}: {v}");
                }
                let in_default: u64 = st
                    .contracts
                    .values()
                    .filter(|c| c.status == ContractStatus::Expired)
                    .map(|c| c.outstanding)
                    .sum();
                let held: u64 = st.members.values().map(|m| m.pos).sum();
                let owed_back: u64 = st
                    .contracts
                    .values()
                    .filter(|c| matches!(c.status, ContractStatus::Active | ContractStatus::Expired))
                    .map(|c| c.lent)
                    .sum();
                let over = |f: fn(&edet_swarm::metrics::Metrics) -> u64| r.ticks.iter().map(f).sum::<u64>();
                [
                    in_default,
                    r.summary.accepted_minor,
                    r.summary.covered_minor,
                    over(|m| m.levied_minor),
                    over(|m| m.reserve_lent_minor),
                    over(|m| m.handed_back_minor),
                    owed_back,
                    st.recovered,
                    held,
                    over(|m| m.reserve_unexplained_minor),
                    over(|m| m.wiped),
                ]
            })
            .collect();
        let t = rows.iter().fold([0u64; 11], |mut a, r| {
            for k in 0..11 {
                a[k] += r[k];
            }
            a
        });
        println!(
            "{name:<26} {:>12} {:>13} {:>13} {:>11} {:>11} {:>10} {:>11} {:>10} {:>11} {:>6} {:>6}",
            t[0], t[1], t[2], t[3], t[4], t[5], t[6], t[7], t[8], t[9], t[10]
        );
    }
    println!(
        "\nMinor units, summed over seeds: rule off runs `Params::lapse` false, so no leg is levied; in default \
         is what stands expired at the end; traded and covered are the price; levied, from resv and handed bk \
         are what the levy took from holders, what it lent from the reserve and what the \
         hand-back returned, over the run; owed bk what the levy has lent the seed members' legs and they still \
         owe back at the end; reserve and held what the reserve and the holders hold at the end; \
         resid what of the reserve's moves the three do not explain; wiped how many times a boundary took a \
         holder's whole balance. Nothing here is pinned; quote a figure \
         beside `just swarm-lapse`, its seed range and its flags."
    );
    0
}

/// **A town hall's debt, drained by its residents**, on the real transition
/// function. One member buys works and maintenance all year on the
/// community's cover and sells nothing it was not asked for
/// (`Archetype::Municipality`); the arms are what drains it: nobody, a share
/// of every resident's proceeds listed to it, or a bill every `E` ticks
/// recorded as a purchase of services — each with the rule on and off.
/// It reads the town's rows that ever fell into default, what every leg was
/// written at (its defaults' and everybody's), what the town bought, its
/// capacity at the end and the residents' own rows ever in default.
fn municipality(f: &BTreeMap<String, String>) -> i32 {
    use edet_state::types::{ContractStatus, MemberId};
    use edet_swarm::archetypes::{municipality as town, Archetype};
    let seeds = num(f, "seeds", 20);
    let from = num(f, "from", 1);
    let ticks = num(f, "ticks", 365);
    let n = members(f).unwrap_or(30);
    let share: f64 = text(f, "share", "0.1").parse().unwrap_or(0.1);
    let mut tp = town::Params::default();
    tp.rate = text(f, "rate", "0.5").parse().unwrap_or(tp.rate);
    tp.mean_amount_minor = num(f, "amount", tp.mean_amount_minor);
    let bill: Option<(u64, u64)> = text(f, "bill", "30:10000")
        .split_once(':')
        .and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?)));
    let Some(mut base) = Population::named("honest") else { return 2 };
    base.honest.sell_share = 1.0;
    base.honest.terms = vec![(30, 100)];
    base.resize(n);
    let seed_count = base.seed_members.len();
    let hall = (n - 1) as MemberId;

    let arm = |drain: &str, lapse: bool| -> Population {
        let mut pop = base.clone();
        let mut h = base.honest.clone();
        if drain == "share" {
            h.benef = vec![hall];
            h.benef_share = share;
            h.list_at = 1;
        }
        pop.seed_members = pop
            .seed_members
            .iter()
            .map(|&(_, s)| (Archetype::Honest(h.clone()), s))
            .collect();
        let mut t = tp.clone();
        t.tax = if drain == "bill" { bill } else { None };
        pop.ordinary =
            (seed_count..n)
                .map(|i| {
                    if i as MemberId == hall {
                        Archetype::Municipality(t.clone())
                    } else {
                        Archetype::Honest(h.clone())
                    }
                })
                .collect();
        if !lapse {
            pop.params.lapse = Some(false);
        }
        pop
    };
    let arms = [
        ("nobody drains", arm("none", true)),
        ("a share", arm("share", true)),
        ("a bill", arm("bill", true)),
        ("nobody, rule off", arm("none", false)),
        ("a share, rule off", arm("share", false)),
        ("a bill, rule off", arm("bill", false)),
    ];
    use rayon::prelude::*;
    println!(
        "\nmunicipality: {n} members, member {hall} buys at rate {} a mean of {} on {}-epoch terms; share {share}, \
         bill {bill:?}, {ticks} ticks, seeds {from}..={}\n",
        tp.rate,
        tp.mean_amount_minor,
        tp.term,
        from + seeds - 1
    );
    println!(
        "{:<20} {:>12} {:>14} {:>12} {:>14} {:>14} {:>12}",
        "", "town ever", "town default", "legs written", "town bought", "town capacity", "resid. ever"
    );
    for (name, pop) in &arms {
        let rows: Vec<[u64; 6]> = (from..from + seeds)
            .into_par_iter()
            .map(|seed| {
                let cfg = Run {
                    seed,
                    population: "honest".into(),
                    members: Some(n),
                    ticks,
                    audit: Audit::EveryTick,
                    metrics_every: ticks,
                    measure_ceiling: false,
                };
                let (r, st) = run_population_state(&cfg, pop, ticks);
                if let Some(v) = &r.violation {
                    eprintln!("VIOLATION, seed {seed}: {v}");
                }
                let mut o = [0u64; 6];
                for c in st.contracts.values() {
                    let now = c.status == ContractStatus::Expired;
                    let ever = now || c.status == ContractStatus::Cured;
                    // Every leg, its debtor named where a creditor would
                    // stand, at what it was written: owed, paid, lent by the
                    // levy, or closed as written where a balance paid it. It
                    // is its debtor's row, counted ever in default whoever it
                    // is owed to, and no purchase.
                    let leg = c.debtor == c.creditor;
                    if leg {
                        o[2] += c.original;
                    }
                    if c.debtor == hall {
                        o[0] += u64::from(ever);
                        if now {
                            o[1] += c.outstanding;
                        }
                        if !leg {
                            o[3] += c.original;
                        }
                    } else {
                        o[5] += u64::from(ever);
                    }
                }
                o[4] = st.capacity_raw_minor(hall);
                o
            })
            .collect();
        let t = rows.iter().fold([0u64; 6], |mut a, r| {
            for k in 0..6 {
                a[k] += r[k];
            }
            a
        });
        println!("{name:<20} {:>12} {:>14} {:>12} {:>14} {:>14} {:>12}", t[0], t[1], t[2], t[3], t[4], t[5]);
    }
    println!(
        "\nRows and minor units, summed over seeds: rule off runs `Params::lapse` false, so no listing runs \
         negative debt down and no leg is levied; town ever and resid. ever count rows the sweep marked, legs \
         among them, cured since or not; legs written is what every leg was written at, everybody's: the part of a share its \
         member's balance did not pay at the default, or the whole share where it paid all of it (a leg closed as \
         written); town bought is what its rows were for. Nothing here is pinned; quote a figure beside `just swarm-municipality`, its seeds and its flags."
    );
    0
}

/// **A net producer: sells a lot and rarely buys**, on the real transition
/// function. `P` members trade often, are the seller in `sells` of their
/// trades, and hold a surplus; three
/// others stop selling at `season`. The arms are the producers listing nobody
/// or listing the three for `share` of their proceeds, each with the rule on
/// and off. It reads the three's rows ever in default and what they leave in
/// default, the producers' stake on them, everybody else's rows ever in
/// default, what the producers sold and their capacity.
fn producer(f: &BTreeMap<String, String>) -> i32 {
    use edet_state::types::{ContractStatus, MemberId};
    use edet_swarm::archetypes::Archetype;
    let seeds = num(f, "seeds", 20);
    let from = num(f, "from", 1);
    let season = num(f, "season", 90);
    let ticks = num(f, "ticks", 365);
    let n = members(f).unwrap_or(30);
    let p_count = num(f, "producers", 3) as usize;
    let share: f64 = text(f, "share", "0.3").parse().unwrap_or(0.3);
    let sells: f64 = text(f, "sells", "0.95").parse().unwrap_or(0.95);
    let Some(mut base) = Population::named("honest") else { return 2 };
    base.honest.sell_share = 1.0;
    base.honest.terms = vec![(30, 100)];
    base.resize(n);
    let seed_count = base.seed_members.len();
    let producers: Vec<MemberId> = (seed_count..seed_count + p_count).map(|i| i as MemberId).collect();
    let benef: Vec<MemberId> = ((n - 3)..n).map(|i| i as MemberId).collect();

    let arm = |listed: bool, lapse: bool| -> Population {
        let mut pop = base.clone();
        let h = base.honest.clone();
        pop.seed_members = pop
            .seed_members
            .iter()
            .map(|&(_, s)| (Archetype::Honest(h.clone()), s))
            .collect();
        pop.ordinary = (seed_count..n)
            .map(|i| {
                let id = i as MemberId;
                let mut p = h.clone();
                if producers.contains(&id) {
                    p.rate = 0.7;
                    p.lend_share = sells;
                    if listed {
                        p.benef = benef.clone();
                        p.benef_share = share;
                        p.list_at = 1;
                    }
                }
                if benef.contains(&id) {
                    p.season_from = season;
                }
                Archetype::Honest(p)
            })
            .collect();
        if !lapse {
            pop.params.lapse = Some(false);
        }
        pop
    };
    let arms = [
        ("list nobody", arm(false, true)),
        ("list the three", arm(true, true)),
        ("nobody, rule off", arm(false, false)),
        ("the three, rule off", arm(true, false)),
    ];
    use rayon::prelude::*;
    println!(
        "\nproducer: {n} members, {producers:?} sell in {sells} of their trades at rate 0.7; \
         {benef:?} stop selling at tick {season}; share {share}, {ticks} ticks, seeds {from}..={}\n",
        from + seeds - 1
    );
    println!(
        "{:<20} {:>12} {:>14} {:>14} {:>12} {:>14} {:>14}",
        "", "benef. ever", "benef. default", "stake on them", "others ever", "producers sold", "prod. capacity"
    );
    for (name, pop) in &arms {
        let rows: Vec<[u64; 6]> = (from..from + seeds)
            .into_par_iter()
            .map(|seed| {
                let cfg = Run {
                    seed,
                    population: "honest".into(),
                    members: Some(n),
                    ticks,
                    audit: Audit::EveryTick,
                    metrics_every: ticks,
                    measure_ceiling: false,
                };
                let (r, st) = run_population_state(&cfg, pop, ticks);
                if let Some(v) = &r.violation {
                    eprintln!("VIOLATION, seed {seed}: {v}");
                }
                let mut o = [0u64; 6];
                for c in st.contracts.values() {
                    let now = c.status == ContractStatus::Expired;
                    let ever = now || c.status == ContractStatus::Cured;
                    if benef.contains(&c.debtor) {
                        o[0] += u64::from(ever);
                        if now {
                            o[1] += c.outstanding;
                        }
                    } else if !producers.contains(&c.debtor) {
                        o[3] += u64::from(ever);
                    }
                    if producers.contains(&c.creditor) && c.debtor != c.creditor {
                        o[4] += c.original;
                    }
                }
                for &p in &producers {
                    for &b in &benef {
                        o[2] += st.edges.get(&(p as usize, b as usize)).copied().unwrap_or(0);
                    }
                    o[5] += st.capacity_raw_minor(p);
                }
                o
            })
            .collect();
        let t = rows.iter().fold([0u64; 6], |mut a, r| {
            for k in 0..6 {
                a[k] += r[k];
            }
            a
        });
        println!("{name:<20} {:>12} {:>14} {:>14} {:>12} {:>14} {:>14}", t[0], t[1], t[2], t[3], t[4], t[5]);
    }
    println!(
        "\nRows and minor units, summed over seeds: rule off runs `Params::lapse` false, so no listing runs \
         negative debt down and no leg is levied; ever counts rows the sweep marked, cured since or not; stake on \
         them is the producers' edges to the three at the end. Nothing here is pinned; quote a figure beside `just \
         swarm-producer`, its seeds and its flags."
    );
    0
}

/// **What the carry leaves the honest members** (`sale::carry`), on the mixed
/// population (`everything`): the rows they answer for, their own and the
/// newcomers' they greeted, that fell due unpaid, and those left unpaid a
/// whole term, summed over every honest agent (`Strategy::tallies`) where the
/// replay's probe line names one. Two arms over the same seeds: the honest
/// member nets a carried piece in kind with its holder as the piece falls due,
/// which rests on the holder signing, or pays its pieces only by selling
/// (`honest::Params::nets_carried`).
fn carry(f: &BTreeMap<String, String>) -> i32 {
    use edet_swarm::archetypes::Archetype;
    use edet_swarm::run::run_population_watched;
    let seeds = num(f, "seeds", 9);
    let from = num(f, "from", 12);
    let ticks = num(f, "ticks", 365);
    let Some(mut netting) = Population::named("everything") else { return 2 };
    if let Some(n) = members(f) {
        netting.resize(n);
    }
    let mut selling = netting.clone();
    selling.honest.nets_carried = false;
    for a in selling
        .seed_members
        .iter_mut()
        .map(|(a, _)| a)
        .chain(selling.ordinary.iter_mut())
    {
        if let Archetype::Honest(h) = a {
            h.nets_carried = false;
        }
    }
    use rayon::prelude::*;
    println!("\ncarry: the everything population, {ticks} ticks, seeds {from}..={}\n", from + seeds - 1);
    println!(
        "{:<14} {:>9} {:>14} {:>7} {:>12} {:>11} {:>9} {:>7}",
        "", "fell due", "fell due, own", "a term", "a term, own", "worst seed", "its rows", "broken"
    );
    for (name, pop) in [("nets in kind", &netting), ("sells only", &selling)] {
        let rows: Vec<(u64, [u64; 4], bool)> = (from..from + seeds)
            .into_par_iter()
            .map(|seed| {
                let cfg = Run {
                    seed,
                    population: "everything".into(),
                    members: members(f),
                    ticks,
                    audit: Audit::EveryTick,
                    metrics_every: ticks,
                    measure_ceiling: false,
                };
                let ended = run_population_watched(&cfg, pop, ticks, &mut |_| {});
                if let Some(v) = &ended.report.violation {
                    eprintln!("VIOLATION, seed {seed}: {v}");
                }
                let honest = ended.tallies.get("honest");
                let of = |k: &str| honest.and_then(|t| t.get(k)).copied().unwrap_or(0);
                (
                    seed,
                    [of("fell due"), of("fell due, own"), of("a term"), of("a term, own")],
                    ended.report.violation.is_some(),
                )
            })
            .collect();
        let mut t = [0u64; 4];
        let (mut worst, mut worst_rows, mut broken) = (0u64, 0u64, 0u64);
        for (seed, r, v) in &rows {
            for k in 0..4 {
                t[k] += r[k];
            }
            if r[2] > worst_rows {
                (worst, worst_rows) = (*seed, r[2]);
            }
            broken += u64::from(*v);
        }
        println!(
            "{name:<14} {:>9} {:>14} {:>7} {:>12} {:>11} {:>9} {:>7}",
            t[0], t[1], t[2], t[3], worst, worst_rows, broken
        );
    }
    println!(
        "\nRows, summed over every honest agent and seed: fell due counts the rows the sweep marked unpaid on a \
         seat the agent controls, a term those left unpaid a whole term after, own those on the agent's own seat \
         rather than a newcomer's it greeted; worst seed is the seed with the most rows unpaid a term (zero: \
         none), its rows how many; broken counts the seeds whose run broke an invariant. Nothing here is \
         pinned; quote a figure beside `just swarm-carry`, its seed range and its flags."
    );
    0
}

/// **What the stake fraction bounds and costs**: φ (`ParamKey::StakeFraction`)
/// set at genesis to each value `--phi` names, over the all-honest and the
/// mixed populations on the same seeds. It reads the trade, the covered
/// credit, the rows ever in default, and the largest amount one seed member's
/// first-hop stake carried in one default, in millionths of that seed
/// member's declaration (`loss::LossWatch`), which φ bounds at φ of it.
fn fraction(f: &BTreeMap<String, String>) -> i32 {
    use edet_state::types::ContractStatus;
    use edet_swarm::loss::LossWatch;
    use edet_swarm::run::run_population_watched;
    let seeds = num(f, "seeds", 16);
    let from = num(f, "from", 1);
    let ticks = num(f, "ticks", 365);
    let phis: Vec<f64> = text(f, "phi", "1,0.5,0.25")
        .split(',')
        .filter_map(|w| w.trim().parse().ok())
        .collect();
    let names = text(f, "populations", "honest,everything");
    use rayon::prelude::*;
    println!("\nfraction: phi at {phis:?}, {ticks} ticks, seeds {from}..={}\n", from + seeds - 1);
    println!(
        "{:<22} {:>13} {:>13} {:>16} {:>16} {:>7}",
        "", "traded", "covered", "in default ever", "largest arc ppm", "broken"
    );
    for name in names.split(',').map(str::trim) {
        let Some(mut base) = Population::named(name) else {
            eprintln!("no population named {name}");
            return 2;
        };
        if let Some(n) = members(f) {
            base.resize(n);
        }
        for &phi in &phis {
            let mut pop = base.clone();
            pop.params.stake_fraction = Some(phi);
            let rows: Vec<[u64; 5]> = (from..from + seeds)
                .into_par_iter()
                .map(|seed| {
                    let cfg = Run {
                        seed,
                        population: name.into(),
                        members: members(f),
                        ticks,
                        audit: Audit::EveryTick,
                        metrics_every: ticks,
                        measure_ceiling: false,
                    };
                    let mut watch = LossWatch::default();
                    let ended = run_population_watched(&cfg, &pop, ticks, &mut |st| watch.observe(st));
                    if let Some(v) = &ended.report.violation {
                        eprintln!("VIOLATION, {name} at phi {phi}, seed {seed}: {v}");
                    }
                    let ever = ended
                        .state
                        .contracts
                        .values()
                        .filter(|c| matches!(c.status, ContractStatus::Expired | ContractStatus::Cured))
                        .count() as u64;
                    [
                        ended.report.ticks.iter().map(|m| m.traded_minor).sum(),
                        ended.report.summary.covered_minor,
                        ever,
                        watch.max_arc_ppm,
                        u64::from(ended.report.violation.is_some()),
                    ]
                })
                .collect();
            let t = rows.iter().fold([0u64; 5], |mut a, r| {
                for k in [0, 1, 2, 4] {
                    a[k] += r[k];
                }
                a[3] = a[3].max(r[3]);
                a
            });
            println!(
                "{:<22} {:>13} {:>13} {:>16} {:>16} {:>7}",
                format!("{name}, phi={phi}"),
                t[0],
                t[1],
                t[2],
                t[3],
                t[4]
            );
        }
    }
    println!(
        "\nMinor units and rows, summed over seeds: in default ever counts the rows the sweep marked, cured since \
         or not; largest arc ppm is the most one seed member's first-hop stake carried in one default, in \
         millionths of that seed member's declaration, the largest over seeds; broken counts the seeds whose run \
         broke an invariant. Nothing here is pinned; quote a figure beside `just swarm-fraction`, its seed range \
         and its flags."
    );
    0
}
