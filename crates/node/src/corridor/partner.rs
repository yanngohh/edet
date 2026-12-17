//! What the service does about a partner's validator set, unit and rate.

use edet_kernel::constants as k;
use edet_state::attest::set_fingerprint;
use edet_state::corridor::{
    confirm_due, height_min, rerated, unit_step_holds, vouched_by_attesters, Quorum, UNIT_PATH, VALIDATORS_PATH,
};
use edet_state::errors::{ET_COR_SET, ET_COR_STALE_SET, ET_COR_UNIT};
use edet_state::types::CorridorStatus;
use edet_state::Tx;

use super::judge::{attested_rate, served_set, served_unit};
use super::read::{ask, fresh_nonce, Asked};
use super::service::{Duty, Ledger, Service, Topic, Watch};
use super::{corridor_row_path, held};

impl Service {
    // -------------------------------------------------------------- 3. set --

    /// **The partner's set, followed and read again.** Its
    /// `/network/validators` attested by more than two thirds of the
    /// recorded set, at a partner height past the recorded one (the answers
    /// at or below it set aside first). A CHANGED set is followed by
    /// `CorridorSetUpdate` where the recorded validators who attested it hold
    /// more than a third of its power, and said where they do not, because the
    /// ledger would refuse it (`ET-COR-010`) and only a repointing follows
    /// it. **The set unchanged is read again once the record is older than
    /// half its trusting period** (`corridor::confirm_due`), by the same
    /// transition, so a record renewed in time is never stale: the `Confirm`
    /// duty.
    pub(super) async fn set(&self, led: &Ledger, w: &Watch) {
        let (update, confirm) = (Duty::SetUpdate(w.partner.clone()), Duty::Confirm(w.partner.clone()));
        if self.waiting(&update, &w.partner) || self.waiting(&confirm, &w.partner) {
            return;
        }
        let topic = Topic::Set(w.partner.clone());
        // The answer is checked against the RECORDED set at more than two
        // thirds: a partner a third or more of whose recorded power left the
        // set at once cannot be followed this way, and the reason is said. A
        // validator that only rotated its key still attests under the key the
        // record names while it holds it (`attest::PRIOR_HEADER`). An answer
        // at or below the recorded height cannot be counted and is set aside.
        let floor = Some(w.partner_height);
        let due = confirm_due(led.epoch, w.recorded_epoch);
        let Some(evidence) = self
            .evidence(w, VALIDATORS_PATH, Quorum::TwoThirds, topic.clone(), true, floor)
            .await
        else {
            if due {
                self.report(
                    topic,
                    format!(
                        "corridors: {}: the recorded set was recorded at epoch {}, and no answer of more than two \
                         thirds of its power could be gathered to read it again; it stops counting after {} epochs \
                         ({ET_COR_STALE_SET})",
                        w.partner,
                        w.recorded_epoch,
                        k::CORRIDOR_TRUST_EPOCHS
                    ),
                );
            }
            return;
        };
        let served = match served_set(&evidence.body, &w.partner) {
            Ok(set) => set,
            Err(why) => {
                self.report(topic, format!("corridors: {}: {VALIDATORS_PATH}: refused: {why}", w.partner));
                return;
            }
        };
        // The height the ledger compares: the smallest one the evidence counts.
        let height = height_min(&evidence).unwrap_or(0);
        if height <= w.partner_height {
            return;
        }
        let changed = set_fingerprint(&served) != set_fingerprint(&w.set);
        if !changed && !due {
            return;
        }
        if changed && !vouched_by_attesters(&served, &evidence) {
            self.report(
                topic,
                format!(
                    "corridors: {}: {VALIDATORS_PATH}: the partner's set changed and the recorded validators who \
                     attested it hold no more than a third of its power, so no update can follow it \
                     ({ET_COR_SET}); a repointing at two thirds of the seed re-anchors it",
                    w.partner
                ),
            );
            return;
        }
        let (partner, recorded) = (w.partner.clone(), set_fingerprint(&w.set));
        let tx = Tx::CorridorSetUpdate { partner: w.partner.clone(), evidence };
        let duty = if changed { update } else { confirm };
        let _ = self
            .submit(led, w, duty, tx, move |st| {
                st.corridors.get(&partner).is_some_and(|c| {
                    c.status == CorridorStatus::Open
                        && c.partner_height < height
                        && set_fingerprint(&c.partner_set) == recorded
                        && (changed || confirm_due(st.epoch, c.recorded_epoch))
                })
            })
            .await;
    }

    // ------------------------------------------------------------- 4. unit --

    /// **The partner's unit, followed**: its `/corridor/unit` attested by more
    /// than two thirds of the recorded set, a `v_base` other than the one
    /// recorded and within the band of it, at a partner height past the one it
    /// was read at (the smallest height counted, as the ledger compares it,
    /// the answers at or below it set aside first): the unsigned
    /// `CorridorPartnerUnit`, which divides the rate by the partner's factor.
    /// A unit the ledger would refuse, one outside the band or one the rate
    /// cannot follow (it would fall to nothing or past a `u64`), is said with
    /// the code the ledger would refuse it with.
    pub(super) async fn unit(&self, led: &Ledger, w: &Watch) {
        let duty = Duty::UnitUpdate(w.partner.clone());
        if self.waiting(&duty, &w.partner) {
            return;
        }
        let topic = Topic::Unit(w.partner.clone());
        let floor = Some(w.unit_height);
        let Some(evidence) = self.evidence(w, UNIT_PATH, Quorum::TwoThirds, topic.clone(), true, floor).await else {
            return;
        };
        let unit = match served_unit(&evidence.body, &w.partner) {
            Ok(unit) => unit,
            Err(why) => {
                self.report(topic, format!("corridors: {}: {UNIT_PATH}: refused: {why}", w.partner));
                return;
            }
        };
        let height = height_min(&evidence).unwrap_or(0);
        if unit == w.partner_unit || height <= w.unit_height {
            return;
        }
        if !unit_step_holds(w.partner_unit, unit) {
            self.report(
                topic,
                format!(
                    "corridors: {}: {UNIT_PATH}: refused: {ET_COR_UNIT} the partner's unit moved from {} to {unit} \
                     minor units, a factor outside the band a re-denomination is held to",
                    w.partner, w.partner_unit
                ),
            );
            return;
        }
        if rerated(w.rate_ppb, w.partner_unit, unit).is_none() {
            self.report(
                topic,
                format!(
                    "corridors: {}: {UNIT_PATH}: refused: {ET_COR_UNIT} the partner's unit moved from {} to {unit} \
                     minor units, and the rate of {} billionths would fall to nothing or past a u64",
                    w.partner, w.partner_unit, w.rate_ppb
                ),
            );
            return;
        }
        let (partner, recorded) = (w.partner.clone(), w.partner_unit);
        let tx = Tx::CorridorPartnerUnit { partner: w.partner.clone(), evidence };
        let _ = self
            .submit(led, w, duty, tx, move |st| {
                st.corridors.get(&partner).is_some_and(|c| {
                    c.status == CorridorStatus::Open && c.unit_height < height && c.partner_unit == recorded
                })
            })
            .await;
    }

    // ------------------------------------------------------------- 5. rate --

    /// **The partner's side of its corridor to us**, read off its row
    /// (`/corridors/<ours>`) as this validator and kept where more than a third of
    /// the recorded set attested one rate and dial (`attested_rate`), no older
    /// than the one held: what this node serves as `partner_rate_ppb` and
    /// `partner_forwarding`. A third that agreed the partner's corridor to us
    /// is not open forgets it; a partner that serves no such row is quiet; a
    /// read that clears nothing keeps the last and says why, once.
    pub(super) async fn rate(&self, led: &Ledger, w: &Watch) {
        let topic = Topic::Rate(w.partner.clone());
        let nonce = fresh_nonce();
        let path = corridor_row_path(&led.chain_id);
        let credential = self.credential(w, &path);
        let (answers, faults) = match ask(&self.client, &w.urls, &path, nonce, credential).await {
            // A partner that holds no corridor to us: nothing to keep, nothing wrong.
            Asked::Absent { .. } => return,
            Asked::Heard { answers, faults } => (answers, faults),
        };
        match attested_rate(&w.partner, &w.set, &path, &nonce, &led.chain_id, answers) {
            Ok(seen) => {
                self.recovered(&topic);
                let mut rates = held(&self.node.partner_rates);
                match seen {
                    Some(r) => {
                        if rates.get(&w.partner).is_none_or(|was| was.height <= r.height) {
                            rates.insert(w.partner.clone(), r);
                        }
                    }
                    None => {
                        rates.remove(&w.partner);
                    }
                }
            }
            Err(why) => {
                let mut line = format!("corridors: {}: {path}: the partner's rate: {why}", w.partner);
                if !faults.is_empty() {
                    line.push_str(&format!(" [{}]", faults.join("; ")));
                }
                self.report(topic, line);
            }
        }
    }
}
