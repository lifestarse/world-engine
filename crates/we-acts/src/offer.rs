//! Offer (s11 3.13, 8.8): the ranked affordance menu of feasible (class, target) pairs.

use crate::catalog::ActsCatalog;
use crate::judge::{judge_with, JudgeRules};
use crate::plan::{decompose, Facts};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::actions::EntityId;
use we_contracts::acts::{ActFrame, EntityFacts, RoleFill};
use we_contracts::keys::ClassId;
use we_contracts::scales::{EntityKind, FrameSource, Role};

/// Default number of rows.
pub const OFFER_LIMIT: usize = 3;
/// Weight of a held thing, of a thing within reach, and of each need point (s11 3.13).
pub const W_HELD: f64 = 3.0;
pub const W_REACH: f64 = 1.0;
pub const W_NEED: f64 = 3.0;

/// One row of the menu.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OfferRow {
    pub class: ClassId,
    /// None for acts on oneself (rest, sleep).
    pub target: Option<EntityId>,
    pub label: String,
    pub kind: EntityKind,
    pub weight: f64,
}

impl OfferRow {
    /// The frame a controller submits to take this row.
    pub fn frame(&self) -> ActFrame {
        let mut roles = BTreeMap::new();
        if let Some(t) = &self.target {
            roles.insert(Role::Patient, RoleFill::Entity(t.clone()));
        }
        ActFrame { cls: self.class.clone(), lemma: None, roles, unbound: Vec::new(), source: FrameSource::Menu }
    }
}

/// \[NEW\] s11 8.8: scoring hook for NPC brains. 'base' is the Python weight.
pub trait OfferUtility {
    fn score(&self, class: &ClassId, target: Option<&EntityId>, facts: &Facts, base: f64) -> f64;
}

/// The Python weight unchanged.
#[derive(Copy, Clone, Debug, Default)]
pub struct PlainUtility;

impl OfferUtility for PlainUtility {
    fn score(&self, _class: &ClassId, _target: Option<&EntityId>, _facts: &Facts, base: f64) -> f64 {
        base
    }
}

/// Need points a class serves (NEED_CLS): hunger {ingest, cook}, thirst {ingest}, sleep {sleep, rest},
/// cold {heat}.
pub fn need_bonus(class: &ClassId, facts: &Facts) -> f64 {
    let n = &facts.act.needs;
    let c = class.as_str();
    let mut w = 0.0;
    if matches!(c, "ingest" | "cook") {
        w += W_NEED * n.hunger;
    }
    if c == "ingest" {
        w += W_NEED * n.thirst;
    }
    if matches!(c, "sleep" | "rest") {
        w += W_NEED * n.sleep;
    }
    if c == "heat" {
        w += W_NEED * n.cold;
    }
    w
}

fn label_of(id: &EntityId, e: &EntityFacts) -> String {
    e.words.first().cloned().unwrap_or_else(|| match id {
        EntityId::Actor(_) | EntityId::Part(..) => e.kind.key().to_string(),
        EntityId::Good(g) => g.to_string(),
        _ => e.kind.key().to_string(),
    })
}

struct Cand {
    weight: f64,
    class: ClassId,
    label: String,
    id: Option<EntityId>,
    kind: EntityKind,
}

/// The menu with the default limit, rules and utility.
pub fn offer_default(cat: &ActsCatalog, facts: &Facts) -> Vec<OfferRow> {
    offer(cat, facts, OFFER_LIMIT, &PlainUtility, &JudgeRules::default())
}

/// The ranked menu: for every perceived entity the classes its labels, kind and state offer, weighted
/// by closeness and needs, kept when the judge allows the whole plan (PY-BUG-12 fixed), sorted by
/// (weight descending, class, label, id), one row per (class, label), at most 'limit' rows.
pub fn offer(cat: &ActsCatalog, facts: &Facts, limit: usize, utility: &dyn OfferUtility, rules: &JudgeRules) -> Vec<OfferRow> {
    let mut cands: Vec<Cand> = Vec::new();
    for (id, e) in &facts.act.entities {
        let base = if e.held {
            W_HELD
        } else if e.reach {
            W_REACH
        } else {
            0.0
        };
        let living = matches!(e.kind, EntityKind::Person | EntityKind::Beast);
        if base == 0.0 && !living {
            continue;
        }
        let mut keys: Vec<String> = e.words.iter().map(|w| format!("word:{w}")).collect();
        match e.kind {
            EntityKind::Person => keys.push("person:*".into()),
            EntityKind::Beast => {
                keys.push("beast:*".into());
                if e.props.iter().any(|p| p.as_str() == "tame") {
                    keys.push("species:tame".into());
                }
            }
            _ => {}
        }
        if let Some(s) = &e.state {
            keys.push(format!("state:{s}"));
        }
        // How a thing is joined holds next to its state (a wet cloak is worn): the prop tells it.
        for joined in ["worn", "attached"] {
            if e.props.iter().any(|p| p.as_str() == joined) && e.state.as_ref().is_none_or(|s| s.as_str() != joined) {
                keys.push(format!("state:{joined}"));
            }
        }
        if let Some(k) = facts.item_kinds.get(id) {
            keys.push(format!("kind:{}", k.key()));
        }
        let label = label_of(id, e);
        for key in &keys {
            for class in cat.offers_of(key) {
                let w = base + need_bonus(class, facts);
                cands.push(Cand { weight: utility.score(class, Some(id), facts, w), class: class.clone(), label: label.clone(), id: Some(id.clone()), kind: e.kind });
            }
        }
    }
    // [NEW] acts on oneself, offered when a need asks for them.
    for class in cat.offers_of("self:*") {
        let w = need_bonus(class, facts);
        if w > 0.0 {
            cands.push(Cand { weight: utility.score(class, None, facts, w), class: class.clone(), label: "self".into(), id: None, kind: EntityKind::Myself });
        }
    }
    cands.sort_by(|a, b| b.weight.total_cmp(&a.weight).then_with(|| a.class.cmp(&b.class)).then_with(|| a.label.cmp(&b.label)).then_with(|| a.id.cmp(&b.id)));
    let mut seen: BTreeSet<(ClassId, String)> = BTreeSet::new();
    let mut out = Vec::new();
    for c in cands {
        if out.len() >= limit {
            break;
        }
        if seen.contains(&(c.class.clone(), c.label.clone())) {
            continue;
        }
        let row = OfferRow { class: c.class.clone(), target: c.id, label: c.label.clone(), kind: c.kind, weight: c.weight };
        let ok = decompose(cat, &row.frame()).is_ok_and(|plan| judge_with(cat, &plan, facts, rules).ok);
        if ok {
            seen.insert((c.class, c.label));
            out.push(row);
        }
    }
    out
}
