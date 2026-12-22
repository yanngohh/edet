//! The development commands: the founders' recovery phrases and the
//! three-replica agreement demo.

use edet_node::block::{hex32, Block, SignedTx};
use edet_node::replica::Replica;
use edet_state::tx::Tx;
use edet_state::types::Party;

use super::{arg, genesis, key};

/// Print the dev founders' recovery phrases — what the launchers show so a
/// first-run user restores a founder through the ordinary onboarding flow.
pub(crate) fn dev_phrases(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let members: u8 = arg(args, "--members").unwrap_or("5").parse()?;
    for i in 0..members {
        println!("founder {i}: {}", edet_node::block::dev_phrase(i));
    }
    Ok(())
}

/// Three replicas over an identical block stream land on one state commitment.
pub(crate) fn demo() -> Result<(), Box<dyn std::error::Error>> {
    let names = ["ada", "bo", "cato", "dee", "eze"];
    let mut replicas = vec![Replica::new(genesis()?), Replica::new(genesis()?), Replica::new(genesis()?)];

    for round in 0..6u64 {
        let mut txs = Vec::new();
        // The block this round lands in closes epoch `round + 1`; a window
        // of +30 keeps every tx comfortably valid without approaching
        // MAX_TX_LIFETIME_EPOCHS.
        let not_after_epoch = round + 1 + edet_kernel::constants::MAX_TX_LIFETIME_EPOCHS;
        for w in 0..5u64 {
            let (buyer, seller) = (w, (w + 1) % 5);
            let signers = vec![key(buyer as u8 + 1), key(seller as u8 + 1)];
            let tx_seq = round * 10 + w * 2;
            txs.push(SignedTx {
                tx: Tx::Sale {
                    seller: Party::Member(seller),
                    buyer: Party::Member(buyer),
                    amount: 40.0,
                    maturity_epochs: 30,
                    arb: None,
                    offline: None,
                },
                nonce: edet_node::block::counter_nonce(tx_seq),
                not_after_epoch,
                signers: signers.clone(),
                signatures: vec![],
            });
            txs.push(SignedTx {
                tx: Tx::repayment(buyer, seller, 40.0),
                nonce: edet_node::block::counter_nonce(tx_seq + 1),
                not_after_epoch,
                signers,
                signatures: vec![],
            });
        }
        // Every replica in this demo starts from the identical genesis
        // and has applied the identical block stream so far, so any one of
        // them reports the same app_hash the others expect next.
        let app_hash = replicas[0].app_hash();
        let block =
            Block { height: round + 1, time_secs: edet_kernel::constants::epoch_start(round + 1), app_hash, txs };
        for r in &mut replicas {
            // Demo blocks are locally built and unsigned (a state-machine
            // showcase, below the signature layer) — the trusted hatch.
            r.commit_block_unchecked(&block)?;
        }
    }

    let hashes: Vec<String> = replicas.iter().map(|r| hex32(&r.app_hash())).collect();
    let agreed = hashes.windows(2).all(|w| w[0] == w[1]);
    let st = &replicas[0].state;
    println!(
        "height {}  epoch {}  covered {:.2}  utilisation {:.1}%  replicas-agree {}",
        replicas[0].height,
        st.epoch,
        st.covered_total(),
        100.0 * st.utilisation(),
        agreed
    );
    println!("state commitment: {}…", &hashes[0][..16]);
    for (i, id) in (0..5u64).enumerate() {
        if let Some(m) = st.members.get(&id) {
            println!(
                "{:5}  cap {:8.2}  confer {:8.2}  debt {:8.2}",
                names[i],
                st.capacity_of(id),
                st.conferrable(id),
                m.debt_out
            );
        }
    }
    Ok(())
}
