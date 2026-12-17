//! Tests of what a person is told.

use super::dealings::own_leg_owed;

use super::cut;

fn leg(owed: edet_state::types::Owed, outstanding: u64, lent: u64) -> edet_state::types::Contract {
    edet_state::types::Contract {
        id: 7,
        debtor: 3,
        creditor: 3,
        outstanding,
        original: outstanding,
        maturity_epoch: 20,
        status: edet_state::types::ContractStatus::Expired,
        created_epoch: 0,
        accepted_epoch: 0,
        owed,
        covered: false,
        uncovered: outstanding,
        held: Default::default(),
        pooled: 0,
        sources: Vec::new(),
        arb: None,
        arb_attestations: Default::default(),
        arb_awarded: false,
        arb_award: 0,
        guarantor: None,
        lent,
        send: None,
    }
}

/// **A leg the levy is lending reads as the wallet reads it**: what is
/// owed back to members beside what is still owed to the community,
/// never "to the community and to you"; lent whole, owed back to members;
/// nothing lent yet, owed to the community by its parts.
///
/// Mutation that bites: drop the partly lent arm; the leg reads as owed
/// to the community and to its own debtor.
#[test]
fn a_partly_lent_leg_reads_what_is_owed_back_beside_what_the_community_is_still_owed() {
    use edet_state::types::Owed;
    let partly = own_leg_owed(&leg(Owed::Community, 4_000, 1_500), Some(5)).expect("a partly lent leg");
    assert!(partly.starts_with("15.00 owed back to members, 25.00 still owed to the community"), "{partly}");
    assert!(partly.contains("a slice each day over the term after its date"), "{partly}");
    let whole = own_leg_owed(&leg(Owed::Levy, 4_000, 4_000), Some(5)).expect("a leg lent whole");
    assert!(whole.starts_with("40.00 owed back to members —"), "{whole}");
    assert_eq!(own_leg_owed(&leg(Owed::Community, 4_000, 0), None), None, "a row no default pairs");
    let mut purchase = leg(Owed::Purchase, 4_000, 0);
    purchase.creditor = 4;
    assert_eq!(own_leg_owed(&purchase, None), None);
}

/// **A share of a default nothing has lent yet names the default**: by its
/// parts it read "40.00 to the community", which a seed member could not
/// tell from any other debt.
///
/// Mutation that bites: drop the unlent arm; the leg reads by its parts
/// and the assertion finds no share.
#[test]
fn an_unlent_leg_is_named_as_the_share_of_the_default_it_answers() {
    use edet_state::types::Owed;
    let unlent = own_leg_owed(&leg(Owed::Community, 4_000, 0), Some(5)).expect("an unlent leg");
    assert!(
        unlent.starts_with("40.00 to the community — your share of contract 5's default, which you stood behind;"),
        "{unlent}"
    );
    assert!(unlent.contains("left unpaid past its date it is lent to you"), "{unlent}");
}

#[test]
fn a_cut_marks_where_it_was_made_and_leaves_a_short_text_alone() {
    assert_eq!(cut("short", 10), "short");
    assert_eq!(cut("exactly ten", 11), "exactly ten");
    assert_eq!(cut("a long sentence", 6), "a long…");
    // On a character and never inside one.
    assert_eq!(cut("città è", 5), "città…");
}
