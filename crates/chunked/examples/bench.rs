//! **`ChunkMap` against `BTreeMap`, as the ledger uses its maps**: a stake
//! graph of `(creditor, debtor) -> u64` over `ACCOUNTS` accounts with
//! `PER` stakes each, a member directory of `u64 -> Arc<row>`, and a key index
//! of `[u8; 32] -> u64`. Each figure is the least of `ROUNDS` runs, both maps
//! timed in the same round, so what the box is doing at the moment weighs on
//! both; read the ratio, not the milliseconds.
//!
//! `cargo run --release -p edet-chunked --example bench [ACCOUNTS] [PER]`

use std::collections::BTreeMap;
use std::hint::black_box;
use std::sync::Arc;
use std::time::{Duration, Instant};

use edet_chunked::ChunkMap;

const ROUNDS: usize = 7;

/// A deterministic draw.
struct Draw(u64);
impl Draw {
    fn next(&mut self, n: u64) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (self.0 >> 33) % n
    }
}

fn time(mut f: impl FnMut()) -> Duration {
    let t = Instant::now();
    f();
    t.elapsed()
}

/// The least of `ROUNDS` runs of `a` and of `b`, alternated.
fn ab(mut a: impl FnMut(), mut b: impl FnMut()) -> (Duration, Duration) {
    let (mut ta, mut tb) = (Duration::MAX, Duration::MAX);
    for _ in 0..ROUNDS {
        ta = ta.min(time(&mut a));
        tb = tb.min(time(&mut b));
    }
    (ta, tb)
}

fn line(what: &str, (bt, ch): (Duration, Duration)) {
    println!(
        "{what:<44} btree {:>10.3} ms   chunked {:>10.3} ms   ratio {:>6.2}",
        bt.as_secs_f64() * 1e3,
        ch.as_secs_f64() * 1e3,
        ch.as_secs_f64() / bt.as_secs_f64()
    );
}

fn main() {
    let args: Vec<u64> = std::env::args().skip(1).filter_map(|a| a.parse().ok()).collect();
    let accounts = args.first().copied().unwrap_or(500_000);
    let per = args.get(1).copied().unwrap_or(8);
    let mut d = Draw(5);

    // --- the stake graph ----------------------------------------------------
    let mut entries: Vec<((usize, usize), u64)> = Vec::new();
    for c in 0..accounts {
        for _ in 0..per {
            entries.push(((c as usize, d.next(accounts) as usize), 1 + d.next(1_000_000)));
        }
    }
    entries.sort_by_key(|e| e.0);
    entries.dedup_by_key(|e| e.0);
    println!("stakes: {} entries over {accounts} accounts", entries.len());

    let (mut bt, mut ch) = (BTreeMap::new(), ChunkMap::<(usize, usize), u64>::new());
    line(
        "build from sorted entries",
        ab(
            || bt = entries.iter().copied().collect::<BTreeMap<_, _>>(),
            || ch = entries.iter().copied().collect::<ChunkMap<_, _>>(),
        ),
    );
    println!("chunks: {}", ch.chunk_count());
    line("copy", ab(|| drop(black_box(bt.clone())), || drop(black_box(ch.clone()))));

    let probes: Vec<(usize, usize)> = (0..200_000).map(|_| entries[d.next(entries.len() as u64) as usize].0).collect();
    line(
        "200k lookups of held keys",
        ab(
            || {
                black_box(probes.iter().map(|k| bt.get(k).copied().unwrap_or(0)).sum::<u64>());
            },
            || {
                black_box(probes.iter().map(|k| ch.get(k).copied().unwrap_or(0)).sum::<u64>());
            },
        ),
    );
    let creditors: Vec<usize> = (0..50_000).map(|_| d.next(accounts) as usize).collect();
    line(
        "50k per-account ranges, summed",
        ab(
            || {
                black_box(
                    creditors
                        .iter()
                        .map(|&c| bt.range((c, 0)..(c + 1, 0)).map(|(_, v)| *v).sum::<u64>())
                        .sum::<u64>(),
                );
            },
            || {
                black_box(
                    creditors
                        .iter()
                        .map(|&c| ch.range((c, 0)..(c + 1, 0)).map(|(_, v)| *v).sum::<u64>())
                        .sum::<u64>(),
                );
            },
        ),
    );
    line(
        "200k updates, no copy alive",
        ab(
            || {
                for k in &probes {
                    *bt.get_mut(k).unwrap() += 1;
                }
            },
            || {
                for k in &probes {
                    *ch.get_mut(k).unwrap() += 1;
                }
            },
        ),
    );
    // A block's worth of writes with the published copy alive: the copy, then
    // the writes, as the commit and the next block take them.
    let block: Vec<(usize, usize)> = probes[..2_000].to_vec();
    line(
        "copy + 2k updates with the copy alive",
        ab(
            || {
                let keep = bt.clone();
                for k in &block {
                    *bt.get_mut(k).unwrap() += 1;
                }
                drop(black_box(keep));
            },
            || {
                let keep = ch.clone();
                for k in &block {
                    *ch.get_mut(k).unwrap() += 1;
                }
                drop(black_box(keep));
            },
        ),
    );
    let fresh: Vec<(usize, usize)> = (0..100_000)
        .map(|_| (d.next(accounts) as usize, accounts as usize + d.next(1_000) as usize))
        .collect();
    line(
        "100k inserts then removes of new keys",
        ab(
            || {
                for &k in &fresh {
                    bt.insert(k, 1);
                }
                for k in &fresh {
                    bt.remove(k);
                }
            },
            || {
                for &k in &fresh {
                    ch.insert(k, 1);
                }
                for k in &fresh {
                    ch.remove(k);
                }
            },
        ),
    );
    line(
        "whole iteration, summed",
        ab(
            || {
                black_box(bt.values().sum::<u64>());
            },
            || {
                black_box(ch.values().sum::<u64>());
            },
        ),
    );
    line(
        "encode (bincode)",
        ab(|| drop(black_box(bincode::serialize(&bt).unwrap())), || drop(black_box(bincode::serialize(&ch).unwrap()))),
    );
    let bytes = bincode::serialize(&bt).unwrap();
    assert_eq!(bytes, bincode::serialize(&ch).unwrap(), "the same bytes");
    line(
        "decode (bincode)",
        ab(
            || drop(black_box(bincode::deserialize::<BTreeMap<(usize, usize), u64>>(&bytes).unwrap())),
            || drop(black_box(bincode::deserialize::<ChunkMap<(usize, usize), u64>>(&bytes).unwrap())),
        ),
    );

    // --- the member directory and the key index ----------------------------
    #[derive(Clone)]
    #[allow(dead_code)]
    struct Row([u64; 24]);
    let rows: Vec<(u64, Arc<Row>)> = (0..accounts).map(|i| (i, Arc::new(Row([i; 24])))).collect();
    let (bm, cm): (BTreeMap<u64, Arc<Row>>, ChunkMap<u64, Arc<Row>>) =
        (rows.iter().cloned().collect(), rows.iter().cloned().collect());
    println!("members: {accounts} rows");
    line("copy", ab(|| drop(black_box(bm.clone())), || drop(black_box(cm.clone()))));
    let keys: Vec<([u8; 32], u64)> = (0..accounts)
        .map(|i| {
            let mut k = [0u8; 32];
            for (j, b) in k.iter_mut().enumerate() {
                *b = (d.next(256) as u8) ^ (j as u8);
            }
            (k, i)
        })
        .collect();
    let (bk, ck): (BTreeMap<[u8; 32], u64>, ChunkMap<[u8; 32], u64>) =
        (keys.iter().copied().collect(), keys.iter().copied().collect());
    println!("key index: {} keys", bk.len());
    line("copy", ab(|| drop(black_box(bk.clone())), || drop(black_box(ck.clone()))));
    let kprobe: Vec<[u8; 32]> = (0..200_000).map(|_| keys[d.next(keys.len() as u64) as usize].0).collect();
    line(
        "200k lookups",
        ab(
            || {
                black_box(kprobe.iter().filter_map(|k| bk.get(k)).sum::<u64>());
            },
            || {
                black_box(kprobe.iter().filter_map(|k| ck.get(k)).sum::<u64>());
            },
        ),
    );
}
