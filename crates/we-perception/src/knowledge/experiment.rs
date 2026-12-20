//! Experiments: testing a theory against an oracle (s08 3.5). The result never says whether the theory
//! is true, only what was observed and how the knower's confidence moved.

use crate::error::{KResult, KnowledgeError};
use crate::knowledge::ledger::{Learn, Ledger};
use crate::knowledge::value::Value;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::keys::FactId;
use we_contracts::scales::MemorySource;
use we_core::id::ActorId;
use we_core::math;
use we_core::time::Instant;

/// Confidence of an observation written by an experiment.
pub const OBSERVATION_CONF: f64 = 0.95;
/// Default importance of an experiment.
pub const DEFAULT_IMPORTANCE: f64 = 0.6;
/// Odds factor of a matched (x3) or failed (x1/3) prediction.
pub const ODDS_FACTOR: f64 = 3.0;
/// Bounds of an updated theory confidence.
pub const CONF_FLOOR: f64 = 0.02;
pub const CONF_CEIL: f64 = 0.95;

/// What the knower tests.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Query {
    /// The fact holding the theory (must be believed when predictions are given).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub theory: Option<FactId>,
    /// Predicted observations.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub predicts: BTreeMap<FactId, Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub importance: Option<f64>,
    /// Free description of the set-up (what is done), opaque to the ledger.
    pub setup: Value,
}

/// The oracle: answers a query with raw JSON that must be exactly
/// `{"observations": [{"fact": .., "value": ..}, ..]}`.
pub trait Oracle {
    fn observe(&self, q: &Query) -> serde_json::Value;
}

impl<F: Fn(&Query) -> serde_json::Value> Oracle for F {
    fn observe(&self, q: &Query) -> serde_json::Value {
        self(q)
    }
}

/// Result of one experiment; keys are exactly {observed, matched, theory_confidence}.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExperimentResult {
    pub observed: Vec<FactId>,
    pub matched: Option<bool>,
    pub theory_confidence: Option<f64>,
}

impl Ledger {
    /// Allow string values of an oracle observation of this fact.
    pub fn declare_observable(&mut self, fact: FactId, values: impl IntoIterator<Item = String>) {
        self.observables.entry(fact).or_default().extend(values);
    }

    fn parse_oracle(&self, raw: &serde_json::Value) -> KResult<Vec<(FactId, Value)>> {
        use serde_json::Value as J;
        let leak = |s: &str| KnowledgeError::OracleLeak(s.to_string());
        let J::Object(top) = raw else { return Err(leak("not an object")) };
        if top.len() != 1 {
            return Err(leak("extra top-level keys"));
        }
        let Some(J::Array(obs)) = top.get("observations") else { return Err(leak("no observation list")) };
        let mut out = Vec::new();
        for o in obs {
            let J::Object(m) = o else { return Err(leak("observation not an object")) };
            if m.len() != 2 || !m.contains_key("fact") || !m.contains_key("value") {
                return Err(leak("observation keys"));
            }
            let Some(J::String(f)) = m.get("fact") else { return Err(leak("fact not a string")) };
            let fact = FactId::new(f.as_str()).map_err(|_| leak("bad fact id"))?;
            let value = match m.get("value") {
                Some(J::Bool(b)) => Value::Bool(*b),
                Some(J::Number(n)) => match n.as_i64() {
                    Some(i) => Value::Int(i),
                    None => Value::float(n.as_f64().unwrap_or(f64::NAN)).map_err(|_| leak("non-finite value"))?,
                },
                Some(J::String(s)) => {
                    if self.observables.get(&fact).is_some_and(|set| set.contains(s)) {
                        Value::Str(s.clone())
                    } else {
                        return Err(leak("undeclared string value"));
                    }
                }
                _ => return Err(leak("value not a scalar")),
            };
            out.push((fact, value));
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        // [NEW] one observation per fact: duplicates (even agreeing ones) are a malformed answer
        if out.windows(2).any(|w| w[0].0 == w[1].0) {
            return Err(leak("duplicate observation fact"));
        }
        Ok(out)
    }

    /// s08 3.5 `experiment`. Cached per (actor, query, t): the oracle is called once.
    pub fn experiment(&mut self, a: ActorId, q: &Query, oracle: &dyn Oracle, t: Instant) -> KResult<ExperimentResult> {
        self.check_alive(a, t)?;
        let key = we_core::canon::hash128(&we_core::canon::to_canon_bytes(&(a, q, t)).map_err(|_| KnowledgeError::ValueType("query"))?).hex();
        if let Some(r) = self.experiments.get(&key) {
            return Ok(r.clone());
        }
        let raw = oracle.observe(&q.clone());
        let obs = self.parse_oracle(&raw)?;
        let imp = q.importance.unwrap_or(DEFAULT_IMPORTANCE);
        if !(imp.is_finite() && (0.0..=1.0).contains(&imp)) {
            return Err(KnowledgeError::Range("importance"));
        }
        let held = match (&q.theory, q.predicts.is_empty()) {
            (Some(th), false) => Some((th.clone(), self.belief(a, th, t).ok_or_else(|| KnowledgeError::Unknown(th.to_string()))?)),
            _ => None,
        };
        for (f, v) in &obs {
            self.learn(a, Learn::new(f.clone(), v.clone(), t).with_conf(OBSERVATION_CONF).with_imp(imp))?;
        }
        let observed: Vec<FactId> = obs.iter().map(|(f, _)| f.clone()).collect::<BTreeSet<_>>().into_iter().collect();
        let mut result = ExperimentResult { observed: observed.clone(), matched: None, theory_confidence: None };
        if let Some((theory, b)) = held {
            let all_seen = q.predicts.keys().all(|f| observed.contains(f));
            if all_seen {
                let matched = q.predicts.iter().all(|(f, pv)| obs.iter().any(|(of, ov)| of == f && ov.same(pv)));
                let c = if self.cfg.experiment_uses_stated { b.stated } else { b.eff };
                let odds = c / (1.0 - c).max(1e-9) * if matched { ODDS_FACTOR } else { 1.0 / ODDS_FACTOR };
                let updated = math::round_to((odds / (1.0 + odds)).clamp(CONF_FLOOR, CONF_CEIL), 6);
                self.learn(
                    a,
                    Learn::new(theory, b.value.clone(), t).with_source(MemorySource::Inferred).with_because(observed.clone()).with_conf(updated).with_imp(b.record.imp).with_supersedes(b.record.id.clone()),
                )?;
                result.matched = Some(matched);
                result.theory_confidence = Some(updated);
            }
        }
        self.experiments.insert(key, result.clone());
        Ok(result)
    }
}
