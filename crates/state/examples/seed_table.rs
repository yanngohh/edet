//! Measure how many times a founding seed turns over in a year, per
//! settlement term, and emit the paper's §Adoption table.
//!
//! `cargo run -p edet-state --example seed_table`
//!
//! The sizing claim a founding community has to get right is that **the seed
//! is not consumed**: it is reserved for the life of an obligation, released
//! at settlement and reserved again. What it covers over a year is therefore
//! the seed multiplied by a turnover rate, and the table below is that rate
//! measured rather than asserted — at each settlement term, for obligations
//! that run to their maturity.
//!
//! **What the table is: the most one seed covers in a year when every
//! obligation runs to its date.** The fewest debtors that can hold the whole
//! seed — `1/φ` of them, since one payment stakes at most φ of what its payer
//! may confer (`ParamKey::StakeFraction`) — hold it at every moment, each its
//! share, and re-borrow it the epoch it is repaid, with the audit off: full
//! utilisation, never idle, on paths the cut does not split. A community whose
//! members borrow less than the seed, leave it idle between loans, or draw it
//! along paths that share an arc covers less at the same term.
//!
//! **It is not a ceiling on turnover.** A settlement has no maturity gate — a
//! debtor may repay the epoch after booking — so the maturity floor bounds how
//! far out a claim may be DATED, never how soon the seed comes back. Repaid
//! the epoch after booking, this same process turns one seed 365 times a year
//! at every term (measured, with the settlement loop moved one epoch after the
//! booking), and inside one epoch only the write budget bounds the cycles.
//!
//! The process is the sentence made exact. One seed member declares the seed;
//! each debtor starts with no standing, so its first trade, of its share, is
//! uncovered and its settlement is what writes the stake (`discharge_credit`,
//! capped by φ of the creditor's conferrable). From then on, every epoch, each
//! debtor books the largest price its residual capacity covers at term `T`, the
//! residual capacity itself, and settles every obligation on its maturity epoch: the
//! seed member was paid the whole cover, so it buys the whole row back from
//! what it was paid. The measured year begins one full term after that first
//! steady booking, so no term is credited with the warm-up. The covered trade
//! counted is the price.
//!
//! **The shortest row is the maturity floor, not a round number.** A term
//! below `params.min_maturity_epochs` is refused at acceptance
//! (`ET-CTR-MATURITY-TOO-SHORT`) and no `ParamKey` reaches that field, so 30
//! epochs is the shortest TERM any chain admits — and `365 / 30` the most a
//! seed turns over while every claim runs to its date.
//!
//! What the measurement shows past the arithmetic is that decay costs the
//! turnover nothing: `flow::decay` floors every edge at its live reservation,
//! so the stake behind an outstanding obligation cannot fade under it, and the
//! settlement that releases the reservation re-stakes the edge in the same
//! epoch.

use edet_state::state::State;
use edet_state::tx::Tx;
use edet_state::types::{ContractId, ContractStatus, MemberId, Party};
use edet_swarm::driver::{Audit, Driver};
use edet_swarm::keys::member_key as key;

/// The seed one seed member declares, in denomination units. A round figure so
/// the multiple column reads as a multiple.
const SEED: f64 = 10_000.0;
/// The measured year, in epochs. `EPOCH_SECS` is a day, so this is a year.
const YEAR: u64 = 365;
/// The settlement terms, in epochs. The first is the floor `min_maturity_epochs`
/// imposes; the last is a claim held for the whole year.
const TERMS: [u64; 5] = [30, 60, 90, 180, 365];

/// The measurement's own two moves over the tree's one driver: book at the
/// residual capacity, and settle in full on the maturity epoch.
///
/// `Audit::Off`, and deliberately: this emits a table the paper prints, the
/// process names only transitions the ledger admits, and every property the
/// audit would check is checked after every transition in the state suite. The
/// ids differ from the suite's and do not touch economics, which is what
/// `just seed-table-check` holds the output to.
fn accept(d: &mut Driver, creditor: MemberId, debtor: MemberId, amount: f64, term: u64) -> ContractId {
    let id = d.st.next_contract;
    d.ok(
        Tx::Sale {
            seller: Party::Member(creditor),
            buyer: Party::Member(debtor),
            amount,
            maturity_epochs: term,
            arb: None,
            offline: None,
        },
        &[key(creditor as usize), key(debtor as usize)],
    );
    id
}

/// The debtor repays the whole row by selling to the creditor.
fn repay(d: &mut Driver, contract: ContractId) {
    let c = d.st.contracts[&contract].clone();
    let amount = State::from_minor(c.outstanding);
    d.ok(Tx::repayment(c.debtor, c.creditor, amount), &[key(c.debtor as usize), key(c.creditor as usize)]);
}

/// One row: the covered trade a seed of `SEED` carries through a year at
/// settlement term `term`, and that trade as a multiple of the seed.
fn measure(term: u64) -> (f64, f64) {
    // Claims held to term and repaid by their debtor's sale, as the table
    // states: nobody here spends what it is paid, so the lapse — negative debt
    // unspent a term pays the ledger's earliest debts down — would settle
    // every row on its thirtieth epoch and measure itself instead.
    let mut st = State::default();
    st.params.lapse = false;
    let mut r = Driver::new(st).audit_mode(Audit::Off);
    let seed_member = r.st.add_seed_member(vec![key(0)], SEED).expect("founding seed member");
    // The fewest debtors one seed member's stakes can carry the whole seed to.
    let n = (1.0 / r.st.params.stake_fraction_bounded()).ceil() as usize;
    let debtors: Vec<MemberId> = (1..=n).map(|i| r.st.new_account(vec![key(i)])).collect();

    // The first trades are uncovered — nobody has staked on the debtors yet —
    // and their settlement is the only thing that can write the stakes this
    // whole process runs on.
    let share = SEED / n as f64;
    let firsts: Vec<ContractId> = debtors.iter().map(|&d| accept(&mut r, seed_member, d, share, term)).collect();
    r.goto(term);
    for (&first, &d) in firsts.iter().zip(&debtors) {
        repay(&mut r, first);
        assert_eq!(r.st.contracts[&first].status, ContractStatus::Settled);
        assert!(r.st.capacity_of(d) > 0.0, "a settled trade must confer standing");
    }

    // The first steady booking, outside the measured year: a term has to have
    // run once before the process is in the state the year measures.
    let mut open: Vec<ContractId> = Vec::new();
    let book = |r: &mut Driver, open: &mut Vec<ContractId>| -> f64 {
        let mut booked = 0.0;
        for &debtor in &debtors {
            let price = r.st.capacity_of_minor(debtor);
            if price <= r.st.params.dust_minor() {
                continue;
            }
            let id = accept(r, seed_member, debtor, State::from_minor(price), term);
            let row = &r.st.contracts[&id];
            assert!(row.covered && row.uncovered == 0, "a booking at the residual capacity is covered");
            open.push(id);
            booked += State::from_minor(price);
        }
        booked
    };
    book(&mut r, &mut open);

    let start = r.st.epoch;
    let mut covered = 0.0;
    for e in start + 1..=start + YEAR {
        r.goto(e);
        let due: Vec<ContractId> = open.iter().copied().filter(|c| r.st.contracts[c].maturity_epoch == e).collect();
        for c in due {
            repay(&mut r, c);
            assert_eq!(r.st.contracts[&c].status, ContractStatus::Settled, "the cover paid on the day");
            open.retain(|&o| o != c);
        }
        covered += book(&mut r, &mut open);
    }
    (covered, covered / SEED)
}

fn main() {
    println!("\\begin{{center}}");
    println!("\\begin{{tabular}}{{rrr}}");
    println!("\\toprule");
    println!("settlement term & covered trade per year & $\\times$ the seed \\\\");
    println!("\\midrule");
    for term in TERMS {
        let (trade, multiple) = measure(term);
        println!("${term}$ days & ${}$ & ${multiple:.1}\\times$ \\\\", grouped(trade));
    }
    println!("\\bottomrule");
    println!("\\end{{tabular}}");
    println!("\\end{{center}}");
}

/// A whole amount with LaTeX thin-space thousands separators, the way every
/// other figure in the paper is set.
fn grouped(x: f64) -> String {
    let digits = format!("{:.0}", x);
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push_str("{,}");
        }
        out.push(c);
    }
    out
}
