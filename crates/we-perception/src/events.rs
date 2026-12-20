//! Event payloads of this crate for the world event log (s08 4, \[NEW\]). Percepts are per-moment data
//! and are not logged by default.

use crate::knowledge::evidence::EvidenceId;
use crate::knowledge::ledger::RecordId;
use serde::{Deserialize, Serialize};
use we_contracts::keys::FactId;
use we_contracts::perception::PerceptSource;
use we_contracts::scales::MemorySource;
use we_core::event::{Audience, EventPayload};
use we_core::id::{ActorId, PlaceId};
use we_core::time::Instant;
use crate::error::KResult;
use crate::knowledge::experiment::{ExperimentResult, Oracle, Query};
use crate::knowledge::ledger::{Learn, Ledger};
use crate::knowledge::rumor::{pass_facts, Meeting};
use crate::config::RumorConfig;
use crate::senses::recognize::Recognition;
use we_contracts::perception::Percept;
use we_core::rng::Stream;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FactLearned {
    pub agent: ActorId,
    pub fact: FactId,
    pub source: MemorySource,
    pub record: RecordId,
}
impl EventPayload for FactLearned {
    const KIND: &'static str = "perception.fact_learned";
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FactForgotten {
    pub agent: ActorId,
    pub fact: FactId,
}
impl EventPayload for FactForgotten {
    const KIND: &'static str = "perception.fact_forgotten";
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RumorPassed {
    pub from: ActorId,
    pub to: ActorId,
    pub facts: Vec<FactId>,
}
impl EventPayload for RumorPassed {
    const KIND: &'static str = "perception.rumor_passed";
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EvidenceNoticed {
    pub agent: ActorId,
    pub evidence: EvidenceId,
}
impl EventPayload for EvidenceNoticed {
    const KIND: &'static str = "perception.evidence_noticed";
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExperimentRun {
    pub agent: ActorId,
    pub theory: Option<FactId>,
    pub matched: Option<bool>,
}
impl EventPayload for ExperimentRun {
    const KIND: &'static str = "perception.experiment_run";
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Woke {
    pub agent: ActorId,
    pub by: PerceptSource,
}
impl EventPayload for Woke {
    const KIND: &'static str = "perception.woke";
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recognized {
    pub observer: ActorId,
    pub src: ActorId,
}
impl EventPayload for Recognized {
    const KIND: &'static str = "perception.recognized";
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Misidentified {
    pub observer: ActorId,
    pub src: ActorId,
    pub as_: ActorId,
}
impl EventPayload for Misidentified {
    const KIND: &'static str = "perception.misidentified";
}

/// Event kinds of this crate and their audience.
pub const KIND_AUDIENCES: &[(&str, Audience)] = &[
    (FactLearned::KIND, Audience::Engine),
    (FactForgotten::KIND, Audience::Engine),
    (RumorPassed::KIND, Audience::Engine),
    (EvidenceNoticed::KIND, Audience::Engine),
    (ExperimentRun::KIND, Audience::Engine),
    (Woke::KIND, Audience::Engine),
    (Recognized::KIND, Audience::Engine),
    (Misidentified::KIND, Audience::Engine),
];

/// \[NEW\] One event of this crate, in emission order (s08 4).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PerceptionEvent {
    FactLearned(FactLearned),
    FactForgotten(FactForgotten),
    RumorPassed(RumorPassed),
    EvidenceNoticed(EvidenceNoticed),
    ExperimentRun(ExperimentRun),
    Woke(Woke),
    Recognized(Recognized),
    Misidentified(Misidentified),
}

impl PerceptionEvent {
    /// The event kind (`EventPayload::KIND` of the payload).
    pub fn kind(&self) -> &'static str {
        match self {
            PerceptionEvent::FactLearned(_) => FactLearned::KIND,
            PerceptionEvent::FactForgotten(_) => FactForgotten::KIND,
            PerceptionEvent::RumorPassed(_) => RumorPassed::KIND,
            PerceptionEvent::EvidenceNoticed(_) => EvidenceNoticed::KIND,
            PerceptionEvent::ExperimentRun(_) => ExperimentRun::KIND,
            PerceptionEvent::Woke(_) => Woke::KIND,
            PerceptionEvent::Recognized(_) => Recognized::KIND,
            PerceptionEvent::Misidentified(_) => Misidentified::KIND,
        }
    }
}

/// Event-emitting wrappers of the ledger writers. Each does exactly what the plain call does and
/// appends the events of what it changed to `ev` (nothing on error).
impl Ledger {
    /// `learn` + `FactLearned` (also for a repeat folded into a rehearsal: the record id is the merged one).
    pub fn learn_logged(&mut self, a: ActorId, l: Learn, ev: &mut Vec<PerceptionEvent>) -> KResult<RecordId> {
        let (fact, source) = (l.fact.clone(), l.source);
        let id = self.learn(a, l)?;
        ev.push(PerceptionEvent::FactLearned(FactLearned { agent: a, fact, source, record: id.clone() }));
        Ok(id)
    }
    /// `forget_tick` + one `FactForgotten` per fact whose memory emptied.
    pub fn forget_tick_logged(&mut self, t: Instant, only: Option<ActorId>, ev: &mut Vec<PerceptionEvent>) -> Vec<(ActorId, FactId)> {
        let gone = self.forget_tick(t, only);
        ev.extend(gone.iter().map(|(a, f)| PerceptionEvent::FactForgotten(FactForgotten { agent: *a, fact: f.clone() })));
        gone
    }
    /// `perceive_evidence` + one `EvidenceNoticed` per noticed evidence.
    pub fn perceive_evidence_logged(&mut self, a: ActorId, t: Instant, place: PlaceId, attention: f64, ev: &mut Vec<PerceptionEvent>) -> KResult<Vec<FactId>> {
        let got = self.perceive_evidence_detailed(a, t, place, attention)?;
        let mut out = Vec::new();
        for (id, facts) in got {
            ev.push(PerceptionEvent::EvidenceNoticed(EvidenceNoticed { agent: a, evidence: id }));
            out.extend(facts);
        }
        Ok(out)
    }
    /// `experiment` + `ExperimentRun`.
    pub fn experiment_logged(&mut self, a: ActorId, q: &Query, oracle: &dyn Oracle, t: Instant, ev: &mut Vec<PerceptionEvent>) -> KResult<ExperimentResult> {
        let r = self.experiment(a, q, oracle, t)?;
        ev.push(PerceptionEvent::ExperimentRun(ExperimentRun { agent: a, theory: q.theory.clone(), matched: r.matched }));
        Ok(r)
    }
    /// `rumor::pass_facts` + `RumorPassed` when anything passed.
    pub fn pass_facts_logged(&mut self, m: &Meeting<'_>, now: Instant, rng: Stream, cfg: &RumorConfig, ev: &mut Vec<PerceptionEvent>) -> KResult<Vec<FactId>> {
        let facts = pass_facts(self, m, now, rng, cfg)?;
        if !facts.is_empty() {
            ev.push(PerceptionEvent::RumorPassed(RumorPassed { from: m.teller, to: m.hearer, facts: facts.clone() }));
        }
        Ok(facts)
    }
}

/// `Woke` events of one observer's percepts (each source that carries the Woke flag, once, in order).
pub fn woke_events(observer: ActorId, percepts: &[Percept]) -> Vec<PerceptionEvent> {
    let mut seen: Vec<PerceptSource> = Vec::new();
    for p in percepts {
        if p.flags.contains(&we_contracts::scales::PerceptFlag::Woke) && !seen.contains(&p.src) {
            seen.push(p.src);
        }
    }
    seen.into_iter().map(|by| PerceptionEvent::Woke(Woke { agent: observer, by })).collect()
}

/// `Recognized` / `Misidentified` of one recognition of `src` (nothing when neither).
pub fn recognition_events(observer: ActorId, src: ActorId, r: &Recognition) -> Vec<PerceptionEvent> {
    let mut v = Vec::new();
    if let Some(k) = r.known {
        if k == src {
            v.push(PerceptionEvent::Recognized(Recognized { observer, src }));
        } else {
            v.push(PerceptionEvent::Misidentified(Misidentified { observer, src, as_: k }));
        }
    }
    if let Some(m) = r.mistaken {
        if r.known != Some(m) {
            v.push(PerceptionEvent::Misidentified(Misidentified { observer, src, as_: m }));
        }
    }
    v
}
