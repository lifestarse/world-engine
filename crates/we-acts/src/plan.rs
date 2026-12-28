//! Facts, frames and plans (s11 2.4, 2.5, 3.2, 4 frame validation).

use crate::catalog::{ActsCatalog, StepBind};
use crate::prim::Prim;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::actions::EntityId;
use we_contracts::acts::{
    frame_errors, ActFacts, ActFrame, BodyCaps, EntityFacts, FrameIssue, NeedLevels, PlaceFacts,
    Refusal, RoleFill,
};
use we_contracts::keys::PropKey;
use we_contracts::scales::{CoarsePosture, EntityKind, Manner, RefuseReason, Role};

/// The facts snapshot of one actor at one instant: the contract record (s11 2.5). The fields the
/// pipeline needs beyond the first contract (manual factor, grasp slots, walking speed, consent,
/// item kinds, per-role unbound names) are part of it now (requests/we-acts.md 1).
pub type Facts = ActFacts;

/// A healthy human in a lit place with nothing around (tests, defaults).
pub fn human_facts() -> Facts {
    ActFacts {
        species: crate::catalog::human_caps(),
        body: BodyCaps {
            conscious: true,
            asleep: false,
            posture: CoarsePosture::Standing,
            tired: 0,
            free_hands: 2,
            lift_kg: None,
            tempo: 1.0,
            cold_hands: false,
            pain: 0.0,
            hurt_hands: false,
            manual: 1.0,
            mouth_free: true,
            slots: None,
            speed_m_s: None,
        },
        entities: BTreeMap::new(),
        place: PlaceFacts {
            id: None,
            props: Vec::new(),
            lux_ok: true,
            lux: None,
            indoors: false,
            rain: false,
            wind: false,
            private: false,
        },
        skills: BTreeMap::new(),
        needs: NeedLevels::default(),
        consent: BTreeSet::new(),
    }
}

/// An entity record with the given kind and props, in reach, not held, unowned.
pub fn entity(kind: EntityKind, props: &[&str]) -> EntityFacts {
    EntityFacts {
        kind,
        words: Vec::new(),
        props: props.iter().filter_map(|p| PropKey::new(*p).ok()).collect(),
        reach: true,
        held: false,
        mass_kg: None,
        owner: None,
        state: None,
        mine: false,
        item_kind: None,
    }
}

/// Whether two prop lists share a prop.
pub fn props_meet(have: &[PropKey], want: &[PropKey]) -> bool {
    want.iter().any(|w| have.contains(w))
}

/// One step of a plan.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Step {
    pub prim: Prim,
    pub roles: BTreeMap<Role, RoleFill>,
    pub work: f64,
}

impl Step {
    pub fn entity(&self, role: Role) -> Option<&EntityId> {
        match self.roles.get(&role) {
            Some(RoleFill::Entity(e)) => Some(e),
            _ => None,
        }
    }
    pub fn text(&self, role: Role) -> Option<&str> {
        match self.roles.get(&role) {
            Some(RoleFill::Text(t)) => Some(t.as_str()),
            _ => None,
        }
    }
    /// The manner symbol, when the manner text is one of the closed manners.
    pub fn manner(&self) -> Option<Manner> {
        self.text(Role::Manner).and_then(Manner::from_key)
    }
    /// The amount as a finite number.
    pub fn amount(&self) -> Option<f64> {
        self.text(Role::Amount)
            .and_then(|t| t.trim().parse::<f64>().ok())
            .filter(|x| x.is_finite())
    }
}

/// A frame decomposed into ordered steps.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    pub frame: ActFrame,
    pub steps: Vec<Step>,
}

/// Allowed entity kinds per role (roles.tsv "kinds" column).
pub fn role_kinds(role: Role) -> &'static [EntityKind] {
    use EntityKind::*;
    match role {
        Role::Patient => &[Thing, Person, Beast, Substance, Part, Myself, Text, Place],
        Role::Instrument => &[Thing, Part, Substance],
        Role::Material => &[Thing, Substance],
        Role::Source | Role::Destination => &[Thing, Place, Person, Beast],
        Role::Recipient => &[Person, Beast],
        Role::Place => &[Place, Thing],
        Role::Topic => &[Thing, Person, Beast, Place, Text, Myself],
        Role::Manner | Role::Amount => &[],
    }
}

/// A problem of a frame given by a controller.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FrameFault {
    /// A contract-level issue (unknown class, text in an entity role, unperceived entity).
    Issue(FrameIssue),
    /// The entity is of a kind the role does not take.
    Kind(Role),
    /// The amount is not a finite number >= 0.
    Amount,
}

impl FrameFault {
    /// The refusal a fault turns into: an unperceived entity is "not seen", everything else is "unclear".
    pub fn refusal(&self) -> Refusal {
        match self {
            FrameFault::Issue(FrameIssue::NotVisible(r)) => Refusal {
                reason: RefuseReason::ThingNotSeen,
                role: Some(*r),
                detail: None,
            },
            FrameFault::Kind(r) => Refusal {
                reason: RefuseReason::ThingUnfit,
                role: Some(*r),
                detail: None,
            },
            _ => Refusal {
                reason: RefuseReason::Unclear,
                role: None,
                detail: None,
            },
        }
    }
}

/// Frame validation for controllers (Python 'frame_errors'): the class is in the catalogue, text roles
/// carry text, entity roles refer to perceived entities of an allowed kind, the amount is a number.
pub fn frame_faults(cat: &ActsCatalog, frame: &ActFrame, facts: &Facts) -> Vec<FrameFault> {
    let visible = facts.visible_ids();
    let mut out: Vec<FrameFault> = frame_errors(frame, cat.class_ids(), &visible)
        .into_iter()
        .map(FrameFault::Issue)
        .collect();
    for (role, fill) in &frame.roles {
        match fill {
            RoleFill::Entity(id) if role.takes_entity() => {
                if let Some(e) = facts.entity(id) {
                    if !role_kinds(*role).contains(&e.kind) {
                        out.push(FrameFault::Kind(*role));
                    }
                }
            }
            RoleFill::Text(t)
                if *role == Role::Amount
                    && !t
                        .trim()
                        .parse::<f64>()
                        .is_ok_and(|x| x.is_finite() && x >= 0.0) =>
            {
                out.push(FrameFault::Amount);
            }
            _ => {}
        }
    }
    out
}

/// Decompose a frame into a plan (s11 3.2). An unknown class is "unclear".
pub fn decompose(cat: &ActsCatalog, frame: &ActFrame) -> Result<Plan, Refusal> {
    let class = cat.class(&frame.cls).ok_or(Refusal {
        reason: RefuseReason::Unclear,
        role: None,
        detail: None,
    })?;
    let mut steps = Vec::with_capacity(class.plan.len());
    for t in &class.plan {
        let mut roles = BTreeMap::new();
        match &t.bind {
            StepBind::AllKnown => {
                for r in &cat.prim(t.prim).roles {
                    if let Some(v) = frame.roles.get(r) {
                        roles.insert(*r, v.clone());
                    }
                }
            }
            StepBind::Explicit(list) => {
                for (mine, theirs) in list {
                    if let Some(v) = frame.roles.get(theirs) {
                        roles.insert(*mine, v.clone());
                    }
                }
            }
        }
        steps.push(Step {
            prim: t.prim,
            roles,
            work: class.work,
        });
    }
    Ok(Plan {
        frame: frame.clone(),
        steps,
    })
}
