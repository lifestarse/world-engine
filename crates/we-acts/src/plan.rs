//! Facts, frames and plans (s11 2.4, 2.5, 3.2, 4 frame validation).

use crate::catalog::{ActsCatalog, StepBind};
use crate::prim::Prim;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::actions::EntityId;
use we_contracts::acts::{frame_errors, ActFacts, ActFrame, BodyCaps, EntityFacts, FrameIssue, NeedLevels, PlaceFacts, Refusal, RoleFill, SpeciesCaps};
use we_contracts::keys::{ActorId, PropKey};
use we_contracts::scales::{BodyPart, CoarsePosture, EntityKind, ItemKind, Manner, RefuseReason, Role};

/// The facts snapshot of one actor at one instant: the contract record plus what the pipeline needs
/// beyond it (requested upstream, see requests/we-acts.md).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Facts {
    pub act: ActFacts,
    /// Manual-work time multiplier (bigger = slower); not finite or <= 0 reads as 1.
    #[serde(default = "one")]
    pub manual: f64,
    /// Actors who asked for or permitted the act.
    #[serde(default)]
    pub consent: BTreeSet<ActorId>,
    /// \[NEW\] s11 8.4: the mouth is free to grasp (a handless animal carries one thing in it).
    #[serde(default = "yes")]
    pub mouth_free: bool,
    /// Item kind of perceived things (offer keys "kind:<k>"); the contract entity record has no kind yet.
    #[serde(default, with = "we_contracts::validate::pairs")]
    pub item_kinds: BTreeMap<EntityId, ItemKind>,
    /// \[NEW\] s11 8.4: explicit grasp slots (left hand, right hand, mouth). None = derived from
    /// 'body.free_hands' and 'mouth_free' (see 'Facts::grasp_slots').
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slots: Option<GraspSlots>,
    /// \[NEW\] s11 8.10: walking speed of the actor, m/s (None = the flat walking MET).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed_m_s: Option<f64>,
}

/// \[NEW\] s11 8.4: kind of a grasp slot.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SlotKind {
    LeftHand,
    RightHand,
    Mouth,
}

impl SlotKind {
    pub fn is_hand(self) -> bool {
        matches!(self, SlotKind::LeftHand | SlotKind::RightHand)
    }
    /// The limb a wound of this hand lands on (the mouth has none).
    pub fn arm(self) -> Option<BodyPart> {
        match self {
            SlotKind::LeftHand => Some(BodyPart::LeftArm),
            SlotKind::RightHand => Some(BodyPart::RightArm),
            SlotKind::Mouth => None,
        }
    }
}

/// \[NEW\] s11 8.4: what a grasp slot is doing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SlotUse {
    /// Empty and usable.
    Free,
    /// Holds a perceived thing.
    Holds(EntityId),
    /// Busy with something the facts do not name (or bound, splinted...).
    Busy,
    /// Unusable (a lost or crippled limb).
    Lost,
}

/// \[NEW\] s11 8.4: one grasp slot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraspSlot {
    pub kind: SlotKind,
    #[serde(rename = "use")]
    pub state: SlotUse,
}

impl GraspSlot {
    pub fn new(kind: SlotKind, state: SlotUse) -> GraspSlot {
        GraspSlot { kind, state }
    }
    /// Free, or holding one of 'own' (a thing the step itself acts on does not block its slot).
    pub fn usable_for(&self, own: &[&EntityId]) -> bool {
        match &self.state {
            SlotUse::Free => true,
            SlotUse::Holds(e) => own.contains(&e),
            SlotUse::Busy | SlotUse::Lost => false,
        }
    }
}

/// \[NEW\] s11 8.4: the grasp slots of a body (at most left hand, right hand, mouth).
pub type GraspSlots = smallvec::SmallVec<[GraspSlot; 3]>;

fn one() -> f64 {
    1.0
}
fn yes() -> bool {
    true
}

impl Facts {
    /// \[NEW\] The actor of the frame's Myself entity (the world adds one when a role names the actor).
    pub fn myself(&self) -> Option<ActorId> {
        self.act.entities.iter().find_map(|(id, e)| match id {
            we_contracts::actions::TargetRef::Actor(a) if e.kind == we_contracts::scales::EntityKind::Myself => Some(*a),
            _ => None,
        })
    }
    pub fn new(act: ActFacts) -> Facts {
        Facts { act, manual: 1.0, consent: BTreeSet::new(), mouth_free: true, item_kinds: BTreeMap::new(), slots: None, speed_m_s: None }
    }
    /// A healthy human in a lit place with nothing around (tests, defaults).
    pub fn human() -> Facts {
        Facts::new(ActFacts {
            species: crate::catalog::human_caps(),
            body: BodyCaps { conscious: true, asleep: false, posture: CoarsePosture::Standing, tired: 0, free_hands: 2, lift_kg: None, tempo: 1.0, cold_hands: false, pain: 0.0, hurt_hands: false },
            entities: BTreeMap::new(),
            place: PlaceFacts { id: None, props: Vec::new(), lux_ok: true, indoors: false, rain: false, wind: false, private: false },
            skills: BTreeMap::new(),
            needs: NeedLevels::default(),
        })
    }
    pub fn species(&self) -> &SpeciesCaps {
        &self.act.species
    }
    pub fn body(&self) -> &BodyCaps {
        &self.act.body
    }
    pub fn place(&self) -> &PlaceFacts {
        &self.act.place
    }
    pub fn entity(&self, id: &EntityId) -> Option<&EntityFacts> {
        self.act.entities.get(id)
    }
    /// Add or replace an entity (builder for tests and adapters).
    #[must_use]
    pub fn with_entity(mut self, id: EntityId, e: EntityFacts) -> Facts {
        self.act.entities.insert(id, e);
        self
    }
    /// Tempo, 1 when not finite or not positive.
    pub fn tempo(&self) -> f64 {
        let t = self.act.body.tempo;
        if t.is_finite() && t > 0.0 {
            t
        } else {
            1.0
        }
    }
    /// \[NEW\] s11 8.4: the grasp slots. Explicit slots when given; otherwise two hand slots for a
    /// species with hands (right first: 'free_hands' of them free, the rest busy), lost for a handless
    /// one, and a mouth slot for a species with a grasping mouth (free when 'mouth_free').
    pub fn grasp_slots(&self) -> GraspSlots {
        if let Some(s) = &self.slots {
            return s.clone();
        }
        let mut out = GraspSlots::new();
        let free = self.body().free_hands;
        // Held perceived things fill the busy slots in id order (s11 8.4: a held thing the step acts
        // on must not block its own slot, so the derived slots name what they hold).
        let mut held = self.act.entities.iter().filter(|(_, e)| e.held).map(|(id, _)| id.clone());
        let n = if crate::catalog::has_hands(self.species()) { self.species().hands.max(free) } else { 0 };
        for i in 0..n {
            let kind = if i % 2 == 0 { SlotKind::RightHand } else { SlotKind::LeftHand };
            let state = if i < free {
                SlotUse::Free
            } else {
                held.next().map_or(SlotUse::Busy, SlotUse::Holds)
            };
            out.push(GraspSlot::new(kind, state));
        }
        if self.species().mouth {
            let state = if self.mouth_free { SlotUse::Free } else { held.next().map_or(SlotUse::Busy, SlotUse::Holds) };
            out.push(GraspSlot::new(SlotKind::Mouth, state));
        }
        out
    }
    /// Hand slots usable by a step acting on 'own' (s11 8.4: Hands(n) consumes n hand slots).
    pub fn hands_for(&self, own: &[&EntityId]) -> u32 {
        self.grasp_slots().iter().filter(|s| s.kind.is_hand() && s.usable_for(own)).count() as u32
    }
    /// Whether the mouth slot is usable by a step acting on 'own' (MOUTH_OK primitives).
    pub fn mouth_for(&self, own: &[&EntityId]) -> bool {
        self.grasp_slots().iter().any(|s| s.kind == SlotKind::Mouth && s.usable_for(own))
    }
    /// \[NEW\] The arm that does the work: the hand holding the instrument, else a hand holding
    /// something, else a usable hand (right first in each case), else the right arm (Python's choice).
    pub fn working_arm(&self, instrument: Option<&EntityId>) -> BodyPart {
        let slots = self.grasp_slots();
        if let Some(i) = instrument {
            if let Some(s) = slots.iter().find(|s| s.kind.is_hand() && s.state == SlotUse::Holds(i.clone())) {
                return s.kind.arm().unwrap_or(BodyPart::RightArm);
            }
        }
        let mut hands: Vec<&GraspSlot> = slots.iter().filter(|s| s.kind.is_hand() && s.state != SlotUse::Lost).collect();
        hands.sort_by_key(|s| (!matches!(s.state, SlotUse::Holds(_)), s.kind != SlotKind::RightHand));
        hands.first().and_then(|s| s.kind.arm()).unwrap_or(BodyPart::RightArm)
    }
    /// Walking speed when finite and positive.
    pub fn speed(&self) -> Option<f64> {
        self.speed_m_s.filter(|v| v.is_finite() && *v > 0.0)
    }
    /// Manual factor, 1 when not finite or not positive.
    pub fn manual_factor(&self) -> f64 {
        if self.manual.is_finite() && self.manual > 0.0 {
            self.manual
        } else {
            1.0
        }
    }
}

/// An entity record with the given kind and props, in reach, not held, unowned.
pub fn entity(kind: EntityKind, props: &[&str]) -> EntityFacts {
    EntityFacts { kind, words: Vec::new(), props: props.iter().filter_map(|p| PropKey::new(*p).ok()).collect(), reach: true, held: false, mass_kg: None, owner: None, state: None, mine: false }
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
        self.text(Role::Amount).and_then(|t| t.trim().parse::<f64>().ok()).filter(|x| x.is_finite())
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
            FrameFault::Issue(FrameIssue::NotVisible(r)) => Refusal { reason: RefuseReason::ThingNotSeen, role: Some(*r), detail: None },
            FrameFault::Kind(r) => Refusal { reason: RefuseReason::ThingUnfit, role: Some(*r), detail: None },
            _ => Refusal { reason: RefuseReason::Unclear, role: None, detail: None },
        }
    }
}

/// Frame validation for controllers (Python 'frame_errors'): the class is in the catalogue, text roles
/// carry text, entity roles refer to perceived entities of an allowed kind, the amount is a number.
pub fn frame_faults(cat: &ActsCatalog, frame: &ActFrame, facts: &Facts) -> Vec<FrameFault> {
    let visible = facts.act.visible_ids();
    let mut out: Vec<FrameFault> = frame_errors(frame, cat.class_ids(), &visible).into_iter().map(FrameFault::Issue).collect();
    for (role, fill) in &frame.roles {
        match fill {
            RoleFill::Entity(id) if role.takes_entity() => {
                if let Some(e) = facts.entity(id) {
                    if !role_kinds(*role).contains(&e.kind) {
                        out.push(FrameFault::Kind(*role));
                    }
                }
            }
            RoleFill::Text(t) if *role == Role::Amount && !t.trim().parse::<f64>().is_ok_and(|x| x.is_finite() && x >= 0.0) => {
                out.push(FrameFault::Amount);
            }
            _ => {}
        }
    }
    out
}

/// Decompose a frame into a plan (s11 3.2). An unknown class is "unclear".
pub fn decompose(cat: &ActsCatalog, frame: &ActFrame) -> Result<Plan, Refusal> {
    let class = cat.class(&frame.cls).ok_or(Refusal { reason: RefuseReason::Unclear, role: None, detail: None })?;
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
        steps.push(Step { prim: t.prim, roles, work: class.work });
    }
    Ok(Plan { frame: frame.clone(), steps })
}
