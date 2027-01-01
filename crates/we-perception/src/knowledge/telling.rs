//! Telling: speech and reading become listener knowledge (s08 3.7, telling.py), with the perspective
//! shift of bug B2 and engine-side lie detection over the speaker's full memory (bug B4).

use crate::error::{KResult, KnowledgeError};
use crate::knowledge::ledger::{Learn, Ledger, Verdict};
use crate::knowledge::refs::{hash10, key_of, target_key, PersonRef, Provenance, TellerRef};
use crate::knowledge::salience::{salience, SalienceEvent, FLOOR};
use crate::knowledge::value::Value;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::keys::FactId;
use we_contracts::perception::Percept;
use we_contracts::perception::PerceptSource;
use we_contracts::scales::Channel;
use we_contracts::scales::PerceptLevel;
use we_contracts::scales::{HearLevel, MemorySource, SightLevel, Understand};
use we_core::id::ActorId;
use we_core::math;
use we_core::time::Instant;

/// Own acts and own words are remembered as Seen with this confidence.
pub const SELF_CONF: f64 = 0.95;
/// Confidence of hearsay from a fully trusted teller.
pub const HEARSAY_MAX: f64 = 0.7;

/// A directed tie as knowledge sees it (s08 2.2 `Tie`): -100..100 scales, last meeting.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Tie {
    pub close: i32,
    pub trust: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last: Option<Instant>,
}

/// (trust + 100) / 200; a missing tie is a stranger (0.5). Same formula as mind morale rally.
pub fn trust_norm(tie: Option<&Tie>) -> f64 {
    tie.map_or(0.5, |t| {
        (f64::from(t.trust.clamp(-100, 100)) + 100.0) / 200.0
    })
}

/// The same on closeness.
pub fn close_norm(tie: Option<&Tie>) -> f64 {
    tie.map_or(0.5, |t| {
        (f64::from(t.close.clamp(-100, 100)) + 100.0) / 200.0
    })
}

/// Confidence given to hearsay: round(0.7 x trust share, 6); stranger 0.35; trust -100 -> 0.
pub fn heard_confidence(tie: Option<&Tie>) -> f64 {
    heard_confidence_share(trust_norm(tie))
}

/// The same from a 0..1 trust share (clamped).
pub fn heard_confidence_share(trust01: f64) -> f64 {
    let x = if trust01.is_finite() {
        trust01.clamp(0.0, 1.0)
    } else {
        0.5
    };
    math::round_to(HEARSAY_MAX * x, 6)
}

/// An utterance as the listener received it (terms.UTTERANCE_KEYS).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeardUtterance {
    /// How the listener knows the speaker (engine actor kept for lie detection). `known_as` is `PersonRef::actor` in the
    /// engine.
    pub speaker: TellerRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    pub level: HearLevel,
    pub understood: Understand,
    /// Facts of the speaker's memory he referred to.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub about: Vec<FactId>,
    /// What he asserted about them (overrides his memory).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub claims: BTreeMap<FactId, Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gist: Option<Value>,
    #[serde(default)]
    pub addressed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub importance: Option<f64>,
}

fn skip_dead<T>(r: KResult<T>) -> KResult<Option<T>> {
    match r {
        Ok(x) => Ok(Some(x)),
        Err(KnowledgeError::Dead) => Ok(None),
        Err(e) => Err(e),
    }
}

/// s08 3.7 `from_utterance`: what a listener learns from words heard. `trust01` is the listener's
/// trust share in the speaker. Writes hitting a suspension are skipped silently.
pub fn from_utterance(
    l: &mut Ledger,
    listener: ActorId,
    u: &HeardUtterance,
    trust01: f64,
    now: Instant,
) -> KResult<Vec<FactId>> {
    if u.level != HearLevel::Words
        || !matches!(
            u.understood,
            Understand::Full | Understand::Gist | Understand::Words
        )
    {
        return Ok(Vec::new());
    }
    let conf = heard_confidence_share(trust01);
    let imp = u.importance.unwrap_or_else(|| {
        salience(
            &SalienceEvent {
                addressed_me: u.addressed,
                involves_me: true,
                ..Default::default()
            },
            None,
        )
    });
    let imp = if imp.is_finite() {
        imp.clamp(0.0, 1.0)
    } else {
        FLOOR
    };
    let spk = u.speaker.known_as.slug();
    let from = Provenance::One(u.speaker.clone());
    let mut out = Vec::new();
    if matches!(u.understood, Understand::Gist | Understand::Words) {
        let Some(g) = &u.gist else { return Ok(out) };
        let Some(key) = key_of(&["heard", &spk, &hash10(&g.canonical())]) else {
            return Ok(out);
        };
        let lr = Learn::new(key.clone(), g.clone(), now)
            .with_source(MemorySource::Heard)
            .with_from(from)
            .with_conf(conf)
            .with_imp(imp)
            .with_gist(g.clone());
        if skip_dead(l.learn(listener, lr))?.is_some() {
            out.push(key);
        }
        return Ok(out);
    }
    if let Some(text) = &u.text {
        if let Some(key) = key_of(&["heard", &spk, &hash10(text)]) {
            let lr = Learn::new(key.clone(), Value::text(text.clone()), now)
                .with_source(MemorySource::Heard)
                .with_from(from.clone())
                .with_conf(conf)
                .with_imp(imp);
            if skip_dead(l.learn(listener, lr))?.is_some() {
                out.push(key);
            }
        }
    }
    let mut claims = u.claims.clone();
    if let Some(sa) = u.speaker.actor {
        for k in &u.about {
            if !claims.contains_key(k) {
                if let Some(b) = l.belief(sa, k, now) {
                    claims.insert(k.clone(), b.value);
                }
            }
        }
    }
    for (fact, value) in &claims {
        let lie = u.speaker.actor.is_some_and(|sa| {
            matches!(
                l.can_assert(sa, fact.as_str(), Some(value), now),
                Verdict::ValueDiffers { .. }
            )
        });
        let src = if lie {
            MemorySource::Lie
        } else {
            MemorySource::Heard
        };
        let Some(key) = target_key(fact, &u.speaker.known_as) else {
            continue;
        };
        let mut lr = Learn::new(key.clone(), value.clone(), now)
            .with_source(src)
            .with_from(from.clone())
            .with_conf(conf)
            .with_imp(imp);
        // He tells since when he knows it, where it is so only for a while.
        lr.as_of = (u.speaker.actor)
            .and_then(|sa| l.belief(sa, fact, now))
            .and_then(|b| b.record.as_of);
        if let Some(seen) = lr.as_of {
            let Some(replaced) = l.replaces(listener, &key, seen, now) else {
                continue;
            };
            lr.supersedes = replaced;
        }
        if skip_dead(l.learn(listener, lr))?.is_some() {
            out.push(key);
        }
    }
    Ok(out)
}

/// The speaker remembers having told `to` these facts (`told.<to>.<key>`) and rehearses each (retelling
/// is rehearsal). Importance default `salience(involves_me)` = 0.55.
pub fn note_told(
    l: &mut Ledger,
    speaker: ActorId,
    to: &PersonRef,
    keys: &[FactId],
    now: Instant,
    imp: Option<f64>,
) -> KResult<Vec<FactId>> {
    let imp = imp.unwrap_or_else(|| {
        salience(
            &SalienceEvent {
                involves_me: true,
                ..Default::default()
            },
            None,
        )
    });
    let mut out = Vec::new();
    for k in keys {
        let Some(key) = key_of(&["told", &to.slug(), k.as_str()]) else {
            continue;
        };
        let lr = Learn::new(key.clone(), to.as_value(), now)
            .with_conf(SELF_CONF)
            .with_imp(imp);
        if skip_dead(l.learn(speaker, lr))?.is_none() {
            return Ok(out);
        }
        skip_dead(l.rehearse(speaker, k, now))?;
        out.push(key);
    }
    Ok(out)
}

/// The actor remembers who saw him do an act (`seen_by.<witness>.<act>`).
pub fn note_seen_by(
    l: &mut Ledger,
    actor: ActorId,
    witnesses: &[PersonRef],
    act_key: &FactId,
    now: Instant,
) -> KResult<Vec<FactId>> {
    let imp = salience(
        &SalienceEvent {
            involves_me: true,
            ..Default::default()
        },
        None,
    );
    let mut out = Vec::new();
    for w in witnesses {
        let Some(key) = key_of(&["seen_by", &w.slug(), act_key.as_str()]) else {
            continue;
        };
        let lr = Learn::new(key.clone(), w.as_value(), now)
            .with_conf(SELF_CONF)
            .with_imp(imp);
        if skip_dead(l.learn(actor, lr))?.is_some() {
            out.push(key);
        }
    }
    Ok(out)
}

/// Witnesses of an act among an observer's percepts: sight at Figure or finer, deduplicated, in order.
pub fn witnesses(
    percepts: &[Percept],
    name_of: &dyn Fn(&PerceptSource) -> Option<PersonRef>,
) -> Vec<PersonRef> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for p in percepts {
        if let PerceptLevel::Sight(s) = p.level {
            if p.channel() == Channel::Sight && s >= SightLevel::Figure {
                if let Some(r) = name_of(&p.src) {
                    if seen.insert(r.clone()) {
                        out.push(r);
                    }
                }
            }
        }
    }
    out
}

/// What is read.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reading {
    /// Structured facts: keys kept.
    Facts(BTreeMap<FactId, Value>),
    /// Free text: one entry per non-empty line, key `read.<author>.<hash10(line)>`.
    Text(String),
}

/// s08 3.7 `from_reading`: Heard from the author; importance default FLOOR 0.1.
pub fn from_reading(
    l: &mut Ledger,
    reader: ActorId,
    content: &Reading,
    author: &TellerRef,
    now: Instant,
    trust01: Option<f64>,
    imp: Option<f64>,
) -> KResult<Vec<FactId>> {
    let conf = heard_confidence_share(trust01.unwrap_or(0.5));
    let imp = imp.unwrap_or(FLOOR);
    let from = Provenance::One(author.clone());
    let pairs: Vec<(FactId, Value)> = match content {
        Reading::Facts(m) => m.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        Reading::Text(t) => t
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .filter_map(|line| {
                key_of(&["read", &author.known_as.slug(), &hash10(line)])
                    .map(|k| (k, Value::text(line)))
            })
            .collect(),
    };
    let mut out = Vec::new();
    for (k, v) in pairs {
        let lr = Learn::new(k.clone(), v, now)
            .with_source(MemorySource::Heard)
            .with_from(from.clone())
            .with_conf(conf)
            .with_imp(imp);
        if skip_dead(l.learn(reader, lr))?.is_some() {
            out.push(k);
        }
    }
    Ok(out)
}

/// Whether `who` would contradict this value (unknown -> false).
pub fn contradiction(l: &Ledger, who: ActorId, key: &FactId, value: &Value, now: Instant) -> bool {
    matches!(
        l.can_assert(who, key.as_str(), Some(value), now),
        Verdict::ValueDiffers { .. }
    )
}
