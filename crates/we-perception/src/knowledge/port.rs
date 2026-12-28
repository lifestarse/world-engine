//! The sealed agent port (s08 3.3.2-3.3.4, 8.3): an immutable, time-less, size-bounded copy of what one
//! agent remembers at one moment. It holds no ledger reference, no truth, no world id and no time
//! parameter; "forgotten" and "never known" are indistinguishable through it.

use crate::config::KnowledgeConfig;
use crate::knowledge::ledger::shown_source;
use crate::knowledge::refs::{topic_of, Fact, PortProvenance, Subject, PRIVATE_PREFIXES};
use crate::knowledge::value::Value;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_contracts::control::{EntityRef, FactValue, KnowledgeView, KnownFact};
use we_contracts::keys::{FactId, TopicKey};
use we_contracts::scales::{Band3, MemorySource};

/// \[NEW\] Opaque optional self card (s08 9: only an opaque card remains for controllers that want one).
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SelfCard(pub BTreeMap<String, Value>);

/// What an agent may read about one belief.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ViewItem {
    pub fact: FactId,
    /// Possibly distorted.
    pub value: Value,
    /// Lie is shown as Heard.
    pub source: MemorySource,
    #[serde(default, skip_serializing_if = "is_none_prov")]
    pub from: PortProvenance,
    /// Only bases still believed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub because: Vec<FactId>,
    /// Effective confidence, 3 decimals.
    pub confidence: f64,
    /// Subjective age, 2 decimals.
    pub age_years: f64,
}

fn is_none_prov(p: &PortProvenance) -> bool {
    *p == PortProvenance::None
}

/// A bounded slice of the ranked items.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card: Option<SelfCard>,
    pub items: Vec<ViewItem>,
    pub omitted: usize,
}

fn canon_len<T: Serialize>(x: &T) -> usize {
    we_core::canon::to_canon_string(x)
        .map(|s| s.chars().count())
        .unwrap_or(usize::MAX / 4)
}

/// s08 3.3.2 `_slice`: take items in order up to `limit` (clamped to `view_max`), skipping any item
/// that would push the canonical length past the char budget (smaller later items may still fit).
pub fn slice_view(
    card: Option<SelfCard>,
    items: &[ViewItem],
    limit: usize,
    cfg: &KnowledgeConfig,
) -> View {
    let limit = limit.min(cfg.view_max);
    let mut used = card.as_ref().map(canon_len).unwrap_or(0);
    let mut picked = Vec::new();
    for it in items {
        if picked.len() == limit {
            break;
        }
        let n = canon_len(it);
        if used.saturating_add(n) > cfg.view_max_chars {
            continue;
        }
        used += n;
        picked.push(it.clone());
    }
    let omitted = items.len() - picked.len();
    View {
        card,
        items: picked,
        omitted,
    }
}

/// A claim an agent wants to make.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Claim {
    pub fact: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
}

impl Claim {
    pub fn new(fact: impl Into<String>, value: Option<Value>) -> Claim {
        Claim {
            fact: fact.into(),
            value,
        }
    }
}

/// The port's verdict: no Forgotten (it is reported as Unknown with an identical shape).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PortVerdict {
    Ok,
    Unknown,
    ValueDiffers { held: Value },
    BadClaim,
}

impl PortVerdict {
    /// Stable code of the verdict (the "message shape").
    pub fn code(&self) -> &'static str {
        match self {
            PortVerdict::Ok => "ok",
            PortVerdict::Unknown => "unknown",
            PortVerdict::ValueDiffers { .. } => "value_differs",
            PortVerdict::BadClaim => "bad_claim",
        }
    }
}

/// The sealed snapshot of one agent at one moment.
#[derive(Clone, Debug, PartialEq)]
pub struct AgentPort {
    card: Option<SelfCard>,
    items: Vec<ViewItem>,
    cfg: KnowledgeConfig,
}

impl AgentPort {
    pub(crate) fn new(
        card: Option<SelfCard>,
        items: Vec<ViewItem>,
        cfg: KnowledgeConfig,
    ) -> AgentPort {
        AgentPort { card, items, cfg }
    }
    /// A bounded view (deep copy).
    pub fn view(&self, limit: usize) -> View {
        slice_view(self.card.clone(), &self.items, limit, &self.cfg)
    }
    /// The default-size view (40 items).
    pub fn default_view(&self) -> View {
        self.view(self.cfg.view_default)
    }
    /// Number of believed facts (the unbounded count; the view may omit some).
    pub fn len(&self) -> usize {
        self.items.len()
    }
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
    fn held(&self, fact: &str) -> Option<&ViewItem> {
        self.items.iter().find(|i| i.fact.as_str() == fact)
    }
    /// s08 3.3.4 `can_assert` through the port.
    pub fn can_assert(&self, fact: &str, value: Option<&Value>) -> PortVerdict {
        if !FactId::is_valid(fact) || value.is_some_and(|v| !v.is_finite()) {
            return PortVerdict::BadClaim;
        }
        match self.held(fact) {
            None => PortVerdict::Unknown,
            Some(it) => match value {
                Some(v) if !v.same(&it.value) => PortVerdict::ValueDiffers {
                    held: it.value.clone(),
                },
                _ => PortVerdict::Ok,
            },
        }
    }
    /// Failing verdicts with their index.
    pub fn check(&self, claims: &[Claim]) -> Vec<(usize, PortVerdict)> {
        claims
            .iter()
            .enumerate()
            .filter_map(|(i, c)| match self.can_assert(&c.fact, c.value.as_ref()) {
                PortVerdict::Ok => None,
                v => Some((i, v)),
            })
            .collect()
    }
    /// \[NEW\] The controller-facing knowledge block (ARCHITECTURE.md 9.2 `KnowledgeView`). `person`
    /// maps a person slug found in a fact key to the observer's entity reference (None = not tracked);
    /// names are taken from remembered `about.<p>.self.name` / `person.<p>.name` facts of tracked people.
    pub fn knowledge_view(
        &self,
        limit: usize,
        person: &mut dyn FnMut(&str) -> Option<EntityRef>,
    ) -> KnowledgeView {
        // Bookkeeping of the engine (whom he told, who saw him) is no knowledge to show, and takes no place of it.
        let items: Vec<ViewItem> = self
            .items
            .iter()
            .filter(|i| {
                !PRIVATE_PREFIXES
                    .iter()
                    .any(|p| i.fact.as_str().starts_with(p))
            })
            .cloned()
            .collect();
        let v = slice_view(self.card.clone(), &items, limit, &self.cfg);
        let mut out = KnowledgeView::default();
        for it in &v.items {
            let fact = Fact::parse(&it.fact);
            let about = match &fact.subject {
                Subject::Person(p) => person(p),
                _ => None,
            };
            if let (Some(EntityRef::Known(h)), Value::Str(name)) = (about, &it.value) {
                // Only the exact shapes about.<p>.self.name and person.<p>.name name a person:
                // relayed facts such as about.<p>.person.<q>.name or about.<p>.horse.name do not.
                let k = it.fact.as_str();
                let exact = if k.starts_with("about.") {
                    fact.predicate == "self" && fact.qualifier.as_deref() == Some("name")
                } else {
                    k.starts_with("person.") && fact.predicate == "name" && fact.qualifier.is_none()
                };
                if exact {
                    out.names.insert(h, name.clone());
                }
            }
            let Ok(key) = TopicKey::new(it.fact.as_str()) else {
                continue;
            };
            out.facts.push(KnownFact {
                topic: topic_of(&it.fact),
                key,
                value: fact_value(&it.value),
                about,
                source: shown_source(it.source),
                confidence: band3(it.confidence),
            });
        }
        out
    }
}

/// \[NEW\] Confidence band: < 0.4 low, < 0.7 mid, else high.
pub fn band3(c: f64) -> Band3 {
    if c < 0.4 {
        Band3::Low
    } else if c < 0.7 {
        Band3::Mid
    } else {
        Band3::High
    }
}

/// Map a value to the controller vocabulary. Floats and compound values are given as their canonical
/// text; a blurred memory is `FactValue::Blurred`, never an empty text.
pub fn fact_value(v: &Value) -> FactValue {
    match v {
        Value::Bool(b) => FactValue::Flag(*b),
        Value::Int(i) => FactValue::Count(*i),
        Value::Str(s) => FactValue::Text(s.clone()),
        Value::Blurred => FactValue::Blurred,
        other => FactValue::Text(other.canonical()),
    }
}
