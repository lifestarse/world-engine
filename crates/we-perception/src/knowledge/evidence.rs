//! Evidence at places (s08 3.4, Python Director.plant / Ledger.perceive) and the engine-only god view.

use crate::error::{KResult, KnowledgeError};
use crate::knowledge::ledger::{Learn, Ledger};
use crate::knowledge::value::Value;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_contracts::keys::FactId;
use we_core::id::{ActorId, PlaceId};
use we_core::rng::Domain;
use we_core::time::Instant;

/// Keyed notice roll (s08 3.4 tag "notice").
pub const D_NOTICE: Domain = Domain("perception.notice");

we_core::define_id!(
    /// A clue or trace planted at a place.
    EvidenceId, "ev");

/// A clue lying at a place (Python plant "event").
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorldEvidence {
    pub id: EvidenceId,
    pub t: Instant,
    pub place: PlaceId,
    /// What a noticer learns (may be a false trail).
    pub observable: BTreeMap<FactId, Value>,
    /// >= 0.
    pub salience: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<Instant>,
    /// 0..1.
    pub importance: f64,
    /// Engine-only; never reaches a knower.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hidden_cause: Option<Value>,
}

impl WorldEvidence {
    /// Defaults: salience 1.0, importance 0.6, no end, no hidden cause.
    pub fn new(id: EvidenceId, t: Instant, place: PlaceId) -> WorldEvidence {
        WorldEvidence { id, t, place, observable: BTreeMap::new(), salience: 1.0, until: None, importance: 0.6, hidden_cause: None }
    }
    pub fn with(mut self, fact: FactId, value: Value) -> WorldEvidence {
        self.observable.insert(fact, value);
        self
    }
}

/// Engine / debug access to truth and planted evidence (s08 4 `GodView`).
pub struct GodView<'a>(pub(crate) &'a mut Ledger);

impl Ledger {
    /// The god view of this ledger.
    pub fn god(&mut self) -> GodView<'_> {
        GodView(self)
    }

    /// s08 3.4 `perceive_evidence`. Improvements: a fresh roll per visit (bug B7: `P(found) = 1 -
    /// prod(1 - p_i)` over visits) and rehearsal instead of re-learning (bug B8).
    pub fn perceive_evidence(&mut self, a: ActorId, t: Instant, place: PlaceId, attention: f64) -> KResult<Vec<FactId>> {
        Ok(self.perceive_evidence_detailed(a, t, place, attention)?.into_iter().flat_map(|(_, f)| f).collect())
    }

    /// `perceive_evidence` with the noticed evidence ids (for `EvidenceNoticed` events), in
    /// evidence-id order.
    pub fn perceive_evidence_detailed(&mut self, a: ActorId, t: Instant, place: PlaceId, attention: f64) -> KResult<Vec<(EvidenceId, Vec<FactId>)>> {
        self.check_alive(a, t)?;
        if !(attention.is_finite() && attention >= 0.0) {
            return Err(KnowledgeError::Range("attention"));
        }
        let eligible: Vec<WorldEvidence> = self.evidence.values().filter(|e| e.place == place && e.t <= t && e.until.is_none_or(|u| t <= u)).cloned().collect();
        let notice = self.stream(D_NOTICE);
        let mut out = Vec::new();
        for ev in eligible {
            let key = ev.id.to_string();
            let visit = if self.cfg.evidence_roll_per_visit {
                let v = self.minds.entry(a).or_default().visits.entry(key).or_insert(0);
                let now = *v;
                *v += 1;
                now
            } else {
                0
            };
            let p = (ev.salience * attention).min(1.0);
            if notice.unit((a, ev.id, u64::from(visit))) >= p {
                continue;
            }
            let mut facts = Vec::new();
            for (fact, value) in &ev.observable {
                let known = self.cfg.evidence_rehearse_known && self.belief(a, fact, t).is_some_and(|b| b.value.same(value));
                if known {
                    self.rehearse(a, fact, t)?;
                } else {
                    self.learn(a, Learn::new(fact.clone(), value.clone(), t).with_conf(0.9).with_imp(ev.importance))?;
                }
                facts.push(fact.clone());
            }
            out.push((ev.id, facts));
        }
        Ok(out)
    }
}

impl GodView<'_> {
    /// Plant evidence and set the truth it implies (s08 3.4 `plant`). Duplicate ids are refused.
    pub fn plant(&mut self, ev: WorldEvidence, truth: Vec<(FactId, Value)>) -> KResult<()> {
        if self.0.evidence.contains_key(&ev.id) {
            return Err(KnowledgeError::Event("duplicate evidence id"));
        }
        if !(ev.salience.is_finite() && ev.salience >= 0.0) {
            return Err(KnowledgeError::Range("salience"));
        }
        if !(ev.importance.is_finite() && (0.0..=1.0).contains(&ev.importance)) {
            return Err(KnowledgeError::Range("importance"));
        }
        for v in ev.observable.values() {
            v.validate()?;
        }
        let t = ev.t;
        self.0.evidence.insert(ev.id, ev);
        for (f, v) in truth {
            self.0.set_truth(f, v, t)?;
        }
        Ok(())
    }
    /// Value of the last truth point at or before t.
    pub fn peek(&self, fact: &FactId, t: Instant) -> Option<Value> {
        self.0.truth.get(fact)?.iter().rev().find(|(x, _)| *x <= t).map(|(_, v)| v.clone())
    }
    /// Facts the actor believes with a value that differs from the truth at t, sorted.
    pub fn false_beliefs(&self, a: ActorId, t: Instant) -> Vec<FactId> {
        self.0
            .beliefs(a, t)
            .into_iter()
            .filter(|(f, b)| self.peek(f, t).is_some_and(|truth| !truth.same(&b.value)))
            .map(|(f, _)| f)
            .collect()
    }
    pub fn evidence(&self, id: EvidenceId) -> Option<&WorldEvidence> {
        self.0.evidence.get(&id)
    }
    /// Engine-side truth setter.
    pub fn set_truth(&mut self, fact: FactId, value: Value, t: Instant) -> KResult<()> {
        self.0.set_truth(fact, value, t)
    }
}
