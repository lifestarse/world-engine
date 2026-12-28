//! \[NEW\] (s08 8.2) The perception -> knowledge bridge: noticed percepts become Seen / Heard records
//! about the perceived, with confidence by level and importance by salience.

use crate::error::KResult;
use crate::knowledge::ledger::{Learn, Ledger};
use crate::knowledge::refs::key_of;
use crate::knowledge::salience::{salience, SalienceEvent};
use crate::knowledge::value::Value;
use crate::senses::attention::Noticed;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_contracts::keys::FactId;
use we_contracts::perception::{Percept, PerceptSource};
use we_contracts::scales::*;
use we_core::id::ActorId;
use we_core::time::Instant;

/// Confidence of a percept-derived record by level (s08 8.2).
pub fn level_confidence(level: PerceptLevel) -> f64 {
    match level {
        PerceptLevel::Sight(s) => match s {
            SightLevel::Detail => 0.95,
            SightLevel::Face => 0.9,
            SightLevel::Figure => 0.7,
            SightLevel::Silhouette => 0.4,
            SightLevel::Motion => 0.2,
            SightLevel::None => 0.0,
        },
        PerceptLevel::Hearing(h) => match h {
            HearLevel::Words => 0.9,
            HearLevel::Voice => 0.6,
            HearLevel::Noise => 0.3,
            HearLevel::None => 0.0,
        },
        PerceptLevel::Smell(SmellLevel::Clear) => 0.6,
        PerceptLevel::Smell(SmellLevel::Faint) => 0.3,
        PerceptLevel::Touch(TouchLevel::Touch) => 0.9,
        PerceptLevel::Vibration(VibrationLevel::Felt) => 0.3,
        _ => 0.0,
    }
}

/// Importance of a percept: salience of its flags.
pub fn percept_importance(p: &Percept) -> f64 {
    let ev = SalienceEvent {
        threat: p.flags.contains(&PerceptFlag::Threat),
        addressed_me: p.flags.contains(&PerceptFlag::Addressed)
            || p.flags.contains(&PerceptFlag::Named),
        involves_me: p.channel() == Channel::Touch,
        ..Default::default()
    };
    salience(&ev, None)
}

/// A carried percept of a source no longer perceived (s08 3.14, B12): marked either on the
/// `Noticed` wrapper or by `PerceptFlag::Stale` on the percept itself.
fn is_stale(n: &Noticed) -> bool {
    n.stale || n.percept.flags.contains(&PerceptFlag::Stale)
}

/// Write noticed, non-stale percepts into the observer's memory. `subject` gives the slug the
/// observer uses for a source (a known name, a label "n3", a thing handle); None = skip.
/// Facts: `about.<s>.seen` / `heard` / `smelled` / `touched` / `felt` = level key,
/// `about.<s>.where` = bearing, `about.<s>.what.<k>` = true for each descriptor and
/// `about.<s>.trait.<k>` = value for each visible trait.
pub fn learn_percepts(
    l: &mut Ledger,
    observer: ActorId,
    noticed: &[Noticed],
    subject: &mut dyn FnMut(&PerceptSource) -> Option<String>,
    t: Instant,
) -> KResult<Vec<FactId>> {
    let mut out = Vec::new();
    for n in noticed.iter().filter(|n| !is_stale(n)) {
        let p = &n.percept;
        let Some(s) = subject(&p.src) else { continue };
        let conf = level_confidence(p.level);
        if conf <= 0.0 {
            continue;
        }
        let imp = percept_importance(p);
        let (verb, level_key, source) = match p.level {
            PerceptLevel::Sight(x) => ("seen", x.key(), MemorySource::Seen),
            PerceptLevel::Hearing(x) => ("heard_as", x.key(), MemorySource::Seen),
            PerceptLevel::Smell(x) => ("smelled", x.key(), MemorySource::Seen),
            PerceptLevel::Touch(x) => ("touched", x.key(), MemorySource::Seen),
            PerceptLevel::Vibration(x) => ("felt", x.key(), MemorySource::Seen),
        };
        let mut facts: Vec<(FactId, Value)> = Vec::new();
        facts.extend(key_of(&["about", &s, verb]).map(|k| (k, Value::text(level_key))));
        let bearing = serde_json::to_value(p.bearing).ok().map(|j| match j {
            serde_json::Value::String(x) => x,
            other => we_core::canon::to_canon_string(&other).unwrap_or_default(),
        });
        if let Some(b) = bearing {
            facts.extend(key_of(&["about", &s, "where"]).map(|k| (k, Value::text(b))));
        }
        for w in &p.what {
            facts
                .extend(key_of(&["about", &s, "what", w.as_str()]).map(|k| (k, Value::Bool(true))));
        }
        for (k, v) in &p.traits {
            facts.extend(
                key_of(&["about", &s, "trait", k.as_str()])
                    .map(|key| (key, Value::text(v.as_str()))),
            );
        }
        for (k, v) in facts {
            l.learn(
                observer,
                Learn::new(k.clone(), v, t)
                    .with_source(source)
                    .with_conf(conf)
                    .with_imp(imp),
            )?;
            out.push(k);
        }
    }
    Ok(out)
}

/// `learn_percepts` over the plain percepts attention returns (stale ones carry `PerceptFlag::Stale`).
pub fn learn_noticed(
    l: &mut Ledger,
    observer: ActorId,
    percepts: &[Percept],
    subject: &mut dyn FnMut(&PerceptSource) -> Option<String>,
    t: Instant,
) -> KResult<Vec<FactId>> {
    let noticed: Vec<Noticed> = percepts
        .iter()
        .map(|p| Noticed {
            percept: p.clone(),
            stale: p.flags.contains(&PerceptFlag::Stale),
        })
        .collect();
    learn_percepts(l, observer, &noticed, subject, t)
}

/// \[NEW\] (s08 8.2) The noticed percepts of a scene, gathered moment by moment for one bridge pass
/// at scene end: per observer, per (source, channel) the highest-level non-stale percept and the
/// moment it was noticed (a later moment wins a tie, so `where` is the latest bearing). It is saved with the open
/// scene: one flat key, written as pairs.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct SceneNoticed {
    /// (observer, source, channel) -> the best percept and the moment it was noticed.
    #[serde(with = "we_contracts::validate::pairs")]
    pub by: BTreeMap<(ActorId, PerceptSource, Channel), (Percept, Instant)>,
}

impl SceneNoticed {
    /// Add what `observer` noticed at `t`.
    pub fn note(&mut self, observer: ActorId, noticed: &[Percept], t: Instant) {
        for p in noticed
            .iter()
            .filter(|p| !p.flags.contains(&PerceptFlag::Stale) && level_confidence(p.level) > 0.0)
        {
            let k = (observer, p.src, p.channel());
            let better = self.by.get(&k).is_none_or(|(q, tq)| {
                p.level.rank() > q.level.rank() || (p.level.rank() == q.level.rank() && t >= *tq)
            });
            if better {
                self.by.insert(k, (p.clone(), t));
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.by.is_empty()
    }

    /// \[NEW\] Takes out what 'only' noticed (None = everybody).
    #[must_use]
    pub fn take(&mut self, only: Option<ActorId>) -> SceneNoticed {
        let all = std::mem::take(&mut self.by);
        let (out, rest) = all
            .into_iter()
            .partition(|((o, _, _), _)| only.is_none_or(|a| a == *o));
        self.by = rest;
        SceneNoticed { by: out }
    }

    /// Write everything gathered into the ledger, observers in id order, each percept at its own
    /// moment; `subject(observer, source)` names the source as that observer knows it (None = skip).
    /// Observers who died stop only their own records. Empties the gathering.
    pub fn learn_into(
        &mut self,
        l: &mut Ledger,
        subject: &mut dyn FnMut(ActorId, &PerceptSource) -> Option<String>,
    ) -> KResult<BTreeMap<ActorId, Vec<FactId>>> {
        let mut per: BTreeMap<ActorId, Vec<(Percept, Instant)>> = BTreeMap::new();
        for ((obs, _, _), x) in std::mem::take(&mut self.by) {
            per.entry(obs).or_default().push(x);
        }
        let mut out = BTreeMap::new();
        for (obs, mut items) in per {
            let mut facts = Vec::new();
            items.sort_by_key(|x| x.1);
            for (p, t) in items {
                match learn_percepts(
                    l,
                    obs,
                    &[Noticed {
                        percept: p,
                        stale: false,
                    }],
                    &mut |s| subject(obs, s),
                    t,
                ) {
                    Ok(f) => facts.extend(f),
                    Err(crate::error::KnowledgeError::Dead) => break,
                    Err(e) => return Err(e),
                }
            }
            if !facts.is_empty() {
                out.insert(obs, facts);
            }
        }
        Ok(out)
    }
}
