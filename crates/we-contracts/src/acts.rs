//! Generic act pipeline contract (s01 3.18): frame, role fills, read-only act facts, frame validation.
//! You cannot act on what you do not perceive.

use crate::actions::{CodeKey, EntityId};
use crate::error::ContractError;
use crate::keys::*;
use crate::scales::*;
use crate::validate::{Errs, Record};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// A role filler: an entity for Patient..Place, free text for Manner, Amount and Topic.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoleFill {
    Entity(EntityId),
    Text(String),
}

/// A frame of the act pipeline (engine side: holds world ids).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActFrame {
    pub cls: ClassId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lemma: Option<VerbKey>,
    pub roles: BTreeMap<Role, RoleFill>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unbound: Vec<Unbound>,
    pub source: FrameSource,
}

/// A name the controller mentioned that resolves to nothing perceived (s11 2.4, PY-BUG-10 decided
/// per role). `role` None: the controller could not say which role the name was for, so it counts
/// for every role.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Unbound {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<Role>,
    pub name: String,
}

impl Unbound {
    /// A name left unresolved for one role.
    pub fn role(role: Role, name: impl Into<String>) -> Unbound {
        Unbound {
            role: Some(role),
            name: name.into(),
        }
    }
    /// A name not attached to any role (it speaks for every role).
    pub fn any(name: impl Into<String>) -> Unbound {
        Unbound {
            role: None,
            name: name.into(),
        }
    }
    /// Whether this name speaks for `role`.
    pub fn for_role(&self, role: Role) -> bool {
        self.role.is_none_or(|r| r == role)
    }
}

/// Frame problems.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FrameIssue {
    /// cls not in the class table.
    Cls,
    /// Manner / Amount / Topic given an entity.
    NotText(Role),
    /// An entity role given text.
    NotEntity(Role),
    /// An entity the actor does not perceive.
    NotVisible(Role),
}

/// frame_errors(frame, classes, visible_ids).
pub fn frame_errors(
    frame: &ActFrame,
    classes: &BTreeSet<ClassId>,
    visible: &BTreeSet<EntityId>,
) -> Vec<FrameIssue> {
    let mut out = Vec::new();
    if !classes.contains(&frame.cls) {
        out.push(FrameIssue::Cls);
    }
    for (role, fill) in &frame.roles {
        match (role.takes_entity(), fill) {
            (true, RoleFill::Text(_)) => out.push(FrameIssue::NotEntity(*role)),
            (false, RoleFill::Entity(_)) => out.push(FrameIssue::NotText(*role)),
            (true, RoleFill::Entity(id)) if !visible.contains(id) => {
                out.push(FrameIssue::NotVisible(*role))
            }
            _ => {}
        }
    }
    out
}

/// What a species can do.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpeciesCaps {
    pub hands: u8,
    pub grip: f64,
    pub fine: bool,
    pub speech: bool,
    pub swim: bool,
    pub dig: bool,
    pub mouth: bool,
    /// The species can make and keep a fire.
    pub fire: bool,
    /// Its words are sound (a voice). 'speech' = it has words at all, by whatever channel.
    pub voice: bool,
}

impl SpeciesCaps {
    /// Least grip strength (0..1) that counts as a grasping hand.
    pub const GRIP_MIN: f64 = 0.25;
    /// The species has at least one hand with a usable grip.
    pub fn has_hands(&self) -> bool {
        self.hands >= 1 && self.grip >= Self::GRIP_MIN
    }
}

/// s11 8.4: kind of a grasp slot.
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

/// s11 8.4: what a grasp slot is doing.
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

/// s11 8.4: one grasp slot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GraspSlot {
    pub kind: SlotKind,
    #[serde(rename = "use")]
    pub state: SlotUse,
}

impl GraspSlot {
    pub fn new(kind: SlotKind, state: SlotUse) -> GraspSlot {
        GraspSlot { kind, state }
    }
    /// Free, or holding one of `own` (a thing the step itself acts on does not block its slot).
    pub fn usable_for(&self, own: &[&EntityId]) -> bool {
        match &self.state {
            SlotUse::Free => true,
            SlotUse::Holds(e) => own.contains(&e),
            SlotUse::Busy | SlotUse::Lost => false,
        }
    }
}

fn one() -> f64 {
    1.0
}
fn yes() -> bool {
    true
}

/// What a body can do now.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BodyCaps {
    pub conscious: bool,
    pub asleep: bool,
    pub posture: CoarsePosture,
    /// 0..4.
    pub tired: u8,
    pub free_hands: u8,
    pub lift_kg: Option<f64>,
    /// > 0, 1 = reference adult.
    pub tempo: f64,
    pub cold_hands: bool,
    /// 0..1.
    pub pain: f64,
    pub hurt_hands: bool,
    /// Manual-work time multiplier (bigger = slower; it multiplies the door primitives); 1 = the
    /// reference adult.
    #[serde(default = "one")]
    pub manual: f64,
    /// s11 8.4: the mouth is free to grasp (a handless animal carries one thing in it).
    #[serde(default = "yes")]
    pub mouth_free: bool,
    /// s11 8.4: the grasp slots (left hand, right hand, mouth), at most one of each kind. None =
    /// derived from `free_hands` and `mouth_free` (see `ActFacts::grasp_slots`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slots: Option<Vec<GraspSlot>>,
    /// s11 8.10: walking speed of the body now, m/s (None = unknown: the flat walking MET).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed_m_s: Option<f64>,
}

/// Facts about one entity the actor perceives.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EntityFacts {
    pub kind: EntityKind,
    #[serde(default)]
    pub words: Vec<String>,
    #[serde(default)]
    pub props: Vec<PropKey>,
    pub reach: bool,
    pub held: bool,
    pub mass_kg: Option<f64>,
    pub owner: Option<ActorId>,
    pub state: Option<StateKey>,
    pub mine: bool,
    /// The item kind of a world thing (offer keys "kind:<k>"); None for what is not an item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_kind: Option<ItemKind>,
}

/// Facts about the actor's place.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct PlaceFacts {
    pub id: Option<PlaceId>,
    pub props: Vec<PropKey>,
    pub lux_ok: bool,
    /// Light where the actor is, lx; None = unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lux: Option<f64>,
    pub indoors: bool,
    pub rain: bool,
    pub wind: bool,
    pub private: bool,
}

/// Need levels 0..1 used to rank the menu.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct NeedLevels {
    pub hunger: f64,
    pub thirst: f64,
    pub sleep: f64,
    pub cold: f64,
}

/// Read-only world facts for one actor (the act pipeline's only input).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActFacts {
    pub species: SpeciesCaps,
    pub body: BodyCaps,
    #[serde(with = "crate::validate::pairs")]
    pub entities: BTreeMap<EntityId, EntityFacts>,
    pub place: PlaceFacts,
    pub skills: BTreeMap<SkillId, f64>,
    pub needs: NeedLevels,
    /// Actors who asked for or permitted the act (social qualification, s11 3.5).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub consent: BTreeSet<ActorId>,
}

impl ActFacts {
    pub fn visible_ids(&self) -> BTreeSet<EntityId> {
        self.entities.keys().cloned().collect()
    }
    pub fn entity(&self, id: &EntityId) -> Option<&EntityFacts> {
        self.entities.get(id)
    }
    /// \[NEW\] The actor of the facts' `Myself` entity (the world adds one when a role names the actor).
    pub fn myself(&self) -> Option<ActorId> {
        self.entities.iter().find_map(|(id, e)| match id {
            EntityId::Actor(a) if e.kind == EntityKind::Myself => Some(*a),
            _ => None,
        })
    }
    /// Add or replace an entity (builder for tests and adapters).
    #[must_use]
    pub fn with_entity(mut self, id: EntityId, e: EntityFacts) -> ActFacts {
        self.entities.insert(id, e);
        self
    }
    /// Tempo, 1 when not finite or not positive.
    pub fn tempo(&self) -> f64 {
        let t = self.body.tempo;
        if t.is_finite() && t > 0.0 {
            t
        } else {
            1.0
        }
    }
    /// Manual factor, 1 when not finite or not positive.
    pub fn manual_factor(&self) -> f64 {
        let m = self.body.manual;
        if m.is_finite() && m > 0.0 {
            m
        } else {
            1.0
        }
    }
    /// Walking speed when finite and positive.
    pub fn speed(&self) -> Option<f64> {
        self.body.speed_m_s.filter(|v| v.is_finite() && *v > 0.0)
    }
    /// s11 8.4: the grasp slots. Explicit slots when given; otherwise two hand slots for a species
    /// with hands (right first: `free_hands` of them free, the rest holding the held perceived
    /// things in id order, else busy), none for a handless one, and a mouth slot for a species
    /// with a grasping mouth (free when `mouth_free`).
    pub fn grasp_slots(&self) -> Vec<GraspSlot> {
        if let Some(s) = &self.body.slots {
            return s.clone();
        }
        let mut out = Vec::with_capacity(3);
        let free = self.body.free_hands;
        // Held perceived things fill the busy slots in id order (s11 8.4: a held thing the step acts
        // on must not block its own slot, so the derived slots name what they hold).
        let mut held = self
            .entities
            .iter()
            .filter(|(_, e)| e.held)
            .map(|(id, _)| id.clone());
        let n = if self.species.has_hands() {
            self.species.hands.max(free)
        } else {
            0
        };
        for i in 0..n {
            let kind = if i % 2 == 0 {
                SlotKind::RightHand
            } else {
                SlotKind::LeftHand
            };
            let state = if i < free {
                SlotUse::Free
            } else {
                held.next().map_or(SlotUse::Busy, SlotUse::Holds)
            };
            out.push(GraspSlot::new(kind, state));
        }
        if self.species.mouth {
            let state = if self.body.mouth_free {
                SlotUse::Free
            } else {
                held.next().map_or(SlotUse::Busy, SlotUse::Holds)
            };
            out.push(GraspSlot::new(SlotKind::Mouth, state));
        }
        out
    }
    /// Hand slots usable by a step acting on `own` (s11 8.4: Hands(n) consumes n hand slots).
    pub fn hands_for(&self, own: &[&EntityId]) -> u32 {
        self.grasp_slots()
            .iter()
            .filter(|s| s.kind.is_hand() && s.usable_for(own))
            .count() as u32
    }
    /// Whether the mouth slot is usable by a step acting on `own` (MOUTH_OK primitives).
    pub fn mouth_for(&self, own: &[&EntityId]) -> bool {
        self.grasp_slots()
            .iter()
            .any(|s| s.kind == SlotKind::Mouth && s.usable_for(own))
    }
    /// \[NEW\] The arm that does the work: the hand holding the instrument, else a hand holding
    /// something, else a usable hand (right first in each case), else the right arm (Python's choice).
    pub fn working_arm(&self, instrument: Option<&EntityId>) -> BodyPart {
        let slots = self.grasp_slots();
        if let Some(i) = instrument {
            if let Some(s) = slots
                .iter()
                .find(|s| s.kind.is_hand() && s.state == SlotUse::Holds(i.clone()))
            {
                return s.kind.arm().unwrap_or(BodyPart::RightArm);
            }
        }
        let mut hands: Vec<&GraspSlot> = slots
            .iter()
            .filter(|s| s.kind.is_hand() && s.state != SlotUse::Lost)
            .collect();
        hands.sort_by_key(|s| {
            (
                !matches!(s.state, SlotUse::Holds(_)),
                s.kind != SlotKind::RightHand,
            )
        });
        hands
            .first()
            .and_then(|s| s.kind.arm())
            .unwrap_or(BodyPart::RightArm)
    }
}

impl Record for ActFacts {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.nonneg("facts.species.grip", self.species.grip);
        e.rule(self.body.tired > 4, "facts.body.tired", "0..4");
        e.positive("facts.body.tempo", self.body.tempo);
        e.share("facts.body.pain", self.body.pain);
        e.opt_nonneg("facts.body.lift_kg", self.body.lift_kg);
        e.rule(
            self.body.free_hands > self.species.hands,
            "facts.body.free_hands",
            "more free hands than hands",
        );
        e.positive("facts.body.manual", self.body.manual);
        e.opt_positive("facts.body.speed_m_s", self.body.speed_m_s);
        if let Some(slots) = &self.body.slots {
            let mut kinds = BTreeSet::new();
            for s in slots {
                e.rule(
                    !kinds.insert(s.kind),
                    "facts.body.slots",
                    "one slot of each kind",
                );
                if let SlotUse::Holds(id) = &s.state {
                    e.rule(
                        !self.entities.contains_key(id),
                        "facts.body.slots",
                        "a slot holds a perceived entity",
                    );
                }
            }
            let hands = slots.iter().filter(|s| s.kind.is_hand()).count();
            e.rule(
                hands > usize::from(self.species.hands),
                "facts.body.slots",
                "more hand slots than hands",
            );
        }
        for f in self.entities.values() {
            e.opt_positive("facts.entities.mass_kg", f.mass_kg);
        }
        for v in [
            self.needs.hunger,
            self.needs.thirst,
            self.needs.sleep,
            self.needs.cold,
        ] {
            e.share("facts.needs", v);
        }
        e.finish()
    }
}

/// An entity visible to an actor.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VisibleEntity {
    pub id: EntityId,
    pub kind: EntityKind,
    pub words: Vec<String>,
}

/// Port: the world as the act pipeline sees it.
pub trait ActWorld {
    fn facts(&self, actor: ActorId) -> ActFacts;
    fn visible(&self, actor: ActorId) -> Vec<VisibleEntity>;
}

/// A refusal of the pipeline with its reason (`RefuseReason`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Refusal {
    pub reason: RefuseReason,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<Role>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<CodeKey>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actions::TargetRef;
    use crate::validate::Record;
    use we_core::id::PersonId;

    #[test]
    fn facts_canonical_round_trip() {
        let mut entities = BTreeMap::new();
        entities.insert(
            TargetRef::Item(ItemId(3)),
            EntityFacts {
                kind: EntityKind::Thing,
                words: vec!["knife".into()],
                props: vec![],
                reach: true,
                held: true,
                mass_kg: Some(0.2),
                owner: None,
                state: None,
                mine: true,
                item_kind: Some(ItemKind::Tool),
            },
        );
        entities.insert(
            TargetRef::Actor(ActorId::Person(PersonId(2))),
            EntityFacts {
                kind: EntityKind::Person,
                words: vec![],
                props: vec![],
                reach: false,
                held: false,
                mass_kg: Some(70.0),
                owner: None,
                state: None,
                mine: false,
                item_kind: None,
            },
        );
        let f = ActFacts {
            species: SpeciesCaps {
                hands: 2,
                grip: 1.0,
                fine: true,
                speech: true,
                swim: true,
                dig: false,
                mouth: true,
                fire: true,
                voice: true,
            },
            body: BodyCaps {
                conscious: true,
                asleep: false,
                posture: CoarsePosture::Standing,
                tired: 1,
                free_hands: 1,
                lift_kg: Some(40.0),
                tempo: 1.0,
                cold_hands: false,
                pain: 0.1,
                hurt_hands: false,
                manual: 1.0,
                mouth_free: true,
                slots: None,
                speed_m_s: None,
            },
            entities,
            place: PlaceFacts::default(),
            skills: [(SkillId::MELEE, 0.4)].into_iter().collect(),
            needs: NeedLevels::default(),
            consent: BTreeSet::new(),
        };
        assert!(f.check().is_ok());
        let j = crate::validate::to_json(&f).unwrap();
        let back: ActFacts = crate::validate::parse(&j).unwrap();
        assert_eq!(back, f);
        assert_eq!(back.visible_ids().len(), 2);
        let bad = ActFacts {
            body: BodyCaps {
                free_hands: 3,
                ..f.body.clone()
            },
            ..f.clone()
        };
        assert!(bad.check().is_err());
    }

    fn facts() -> ActFacts {
        ActFacts {
            species: SpeciesCaps {
                hands: 2,
                grip: 1.0,
                fine: true,
                speech: true,
                swim: true,
                dig: false,
                mouth: true,
                fire: true,
                voice: true,
            },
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
            place: PlaceFacts::default(),
            skills: BTreeMap::new(),
            needs: NeedLevels::default(),
            consent: BTreeSet::new(),
        }
    }

    #[test]
    fn act_fields_round_trip_and_old_records_read_with_defaults() {
        let knife = TargetRef::Item(ItemId(3));
        let ally = ActorId::Person(PersonId(4));
        let mut f = facts();
        f.entities.insert(
            knife.clone(),
            EntityFacts {
                kind: EntityKind::Thing,
                words: vec![],
                props: vec![],
                reach: true,
                held: true,
                mass_kg: Some(0.2),
                owner: None,
                state: None,
                mine: true,
                item_kind: Some(ItemKind::Tool),
            },
        );
        f.body.manual = 1.5;
        f.body.mouth_free = false;
        f.body.speed_m_s = Some(1.3);
        f.body.slots = Some(vec![
            GraspSlot::new(SlotKind::RightHand, SlotUse::Holds(knife.clone())),
            GraspSlot::new(SlotKind::LeftHand, SlotUse::Lost),
        ]);
        f.consent.insert(ally);
        assert!(f.check().is_ok(), "{:?}", f.check());
        let j = crate::validate::to_json(&f).unwrap();
        let back: ActFacts = crate::validate::parse(&j).unwrap();
        assert_eq!(back, f);
        // A record written before the fields existed reads with the reference values.
        let old = crate::validate::to_json(&facts()).unwrap();
        assert!(
            !old.contains("slots")
                && !old.contains("consent")
                && !old.contains("item_kind")
                && !old.contains("speed_m_s"),
            "{old}"
        );
        let mut v: serde_json::Value = serde_json::from_str(&old).unwrap();
        let body = v.get_mut("body").and_then(|b| b.as_object_mut()).unwrap();
        assert!(body.remove("manual").is_some() && body.remove("mouth_free").is_some());
        let read: ActFacts = crate::validate::from_value(v).unwrap();
        assert_eq!(read, facts());
    }

    #[test]
    fn act_fields_are_validated() {
        let knife = TargetRef::Item(ItemId(3));
        let base = facts();
        assert!(base.check().is_ok());
        let bad = |edit: &dyn Fn(&mut ActFacts)| {
            let mut f = base.clone();
            edit(&mut f);
            f.check().is_err()
        };
        assert!(bad(&|f| f.body.manual = 0.0));
        assert!(bad(&|f| f.body.manual = f64::NAN));
        assert!(bad(&|f| f.body.speed_m_s = Some(-1.0)));
        // Two right hands, an unperceived held thing, three hands on a two-handed species.
        assert!(bad(&|f| f.body.slots = Some(vec![
            GraspSlot::new(SlotKind::RightHand, SlotUse::Free),
            GraspSlot::new(SlotKind::RightHand, SlotUse::Free)
        ])));
        assert!(bad(&|f| f.body.slots = Some(vec![GraspSlot::new(
            SlotKind::RightHand,
            SlotUse::Holds(knife.clone())
        )])));
        assert!(bad(&|f| {
            f.species.hands = 1;
            f.body.free_hands = 1;
            f.body.slots = Some(vec![
                GraspSlot::new(SlotKind::RightHand, SlotUse::Free),
                GraspSlot::new(SlotKind::LeftHand, SlotUse::Free),
            ]);
        }));
    }

    #[test]
    fn grasp_slots_are_explicit_or_derived() {
        let knife = TargetRef::Item(ItemId(3));
        let mut f = facts();
        f.entities.insert(
            knife.clone(),
            EntityFacts {
                kind: EntityKind::Thing,
                words: vec![],
                props: vec![],
                reach: true,
                held: true,
                mass_kg: None,
                owner: None,
                state: None,
                mine: true,
                item_kind: None,
            },
        );
        f.body.free_hands = 1;
        // Derived: right hand free, left hand holds the knife, mouth free.
        assert_eq!(
            f.grasp_slots(),
            vec![
                GraspSlot::new(SlotKind::RightHand, SlotUse::Free),
                GraspSlot::new(SlotKind::LeftHand, SlotUse::Holds(knife.clone())),
                GraspSlot::new(SlotKind::Mouth, SlotUse::Free)
            ]
        );
        assert_eq!(f.hands_for(&[]), 1);
        assert_eq!(f.hands_for(&[&knife]), 2);
        assert_eq!(f.working_arm(Some(&knife)), BodyPart::LeftArm);
        // Explicit slots win over the count.
        f.body.slots = Some(vec![
            GraspSlot::new(SlotKind::RightHand, SlotUse::Holds(knife.clone())),
            GraspSlot::new(SlotKind::LeftHand, SlotUse::Lost),
        ]);
        assert_eq!(f.hands_for(&[]), 0);
        assert!(!f.mouth_for(&[]));
        assert_eq!(f.working_arm(Some(&knife)), BodyPart::RightArm);
        assert_eq!(f.working_arm(None), BodyPart::RightArm);
    }

    #[test]
    fn unbound_names_speak_for_their_role() {
        let named = Unbound::role(Role::Instrument, "ghost");
        assert!(named.for_role(Role::Instrument) && !named.for_role(Role::Patient));
        let bare = Unbound::any("ghost");
        assert!(bare.for_role(Role::Instrument) && bare.for_role(Role::Patient));
        let f = ActFrame {
            cls: ClassId::new("cut").unwrap(),
            lemma: None,
            roles: BTreeMap::new(),
            unbound: vec![named.clone(), bare],
            source: FrameSource::Free,
        };
        let j = serde_json::to_string(&f).unwrap();
        let back: ActFrame = serde_json::from_str(&j).unwrap();
        assert_eq!(back, f);
        // A frame with no unresolved name writes no "unbound" field (records written before stay equal).
        let none = ActFrame {
            unbound: vec![],
            ..f
        };
        assert!(!serde_json::to_string(&none).unwrap().contains("unbound"));
    }

    #[test]
    fn frames() {
        let cls = ClassId::new("cut").unwrap();
        let knife = TargetRef::Item(ItemId(3));
        let rope = TargetRef::Item(ItemId(4));
        let mut roles = BTreeMap::new();
        roles.insert(Role::Patient, RoleFill::Entity(rope.clone()));
        roles.insert(Role::Instrument, RoleFill::Entity(knife.clone()));
        roles.insert(Role::Manner, RoleFill::Text("slowly".into()));
        let f = ActFrame {
            cls: cls.clone(),
            lemma: None,
            roles,
            unbound: vec![],
            source: FrameSource::Menu,
        };
        let classes: BTreeSet<ClassId> = [cls].into_iter().collect();
        let both: BTreeSet<EntityId> = [knife.clone(), rope].into_iter().collect();
        assert!(frame_errors(&f, &classes, &both).is_empty());
        let only_knife: BTreeSet<EntityId> = [knife].into_iter().collect();
        assert_eq!(
            frame_errors(&f, &classes, &only_knife),
            vec![FrameIssue::NotVisible(Role::Patient)]
        );
        let mut g = f.clone();
        g.roles
            .insert(Role::Topic, RoleFill::Entity(TargetRef::Place(PlaceId(1))));
        g.cls = ClassId::new("dance").unwrap();
        let errs = frame_errors(&g, &classes, &both);
        assert!(
            errs.contains(&FrameIssue::Cls) && errs.contains(&FrameIssue::NotText(Role::Topic))
        );
    }
}
