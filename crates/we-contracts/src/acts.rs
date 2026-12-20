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
    pub unbound: Vec<String>,
    pub source: FrameSource,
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
pub fn frame_errors(frame: &ActFrame, classes: &BTreeSet<ClassId>, visible: &BTreeSet<EntityId>) -> Vec<FrameIssue> {
    let mut out = Vec::new();
    if !classes.contains(&frame.cls) {
        out.push(FrameIssue::Cls);
    }
    for (role, fill) in &frame.roles {
        match (role.takes_entity(), fill) {
            (true, RoleFill::Text(_)) => out.push(FrameIssue::NotEntity(*role)),
            (false, RoleFill::Entity(_)) => out.push(FrameIssue::NotText(*role)),
            (true, RoleFill::Entity(id)) if !visible.contains(id) => out.push(FrameIssue::NotVisible(*role)),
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
}

/// Facts about the actor's place.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct PlaceFacts {
    pub id: Option<PlaceId>,
    pub props: Vec<PropKey>,
    pub lux_ok: bool,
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
}

impl ActFacts {
    pub fn visible_ids(&self) -> BTreeSet<EntityId> {
        self.entities.keys().cloned().collect()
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
        e.rule(self.body.free_hands > self.species.hands, "facts.body.free_hands", "more free hands than hands");
        for f in self.entities.values() {
            e.opt_positive("facts.entities.mass_kg", f.mass_kg);
        }
        for v in [self.needs.hunger, self.needs.thirst, self.needs.sleep, self.needs.cold] {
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

/// A refusal of the pipeline with its reason (the only reasons: physically impossible or not understood).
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
        entities.insert(TargetRef::Item(ItemId(3)), EntityFacts { kind: EntityKind::Thing, words: vec!["knife".into()], props: vec![], reach: true, held: true, mass_kg: Some(0.2), owner: None, state: None, mine: true });
        entities.insert(TargetRef::Actor(ActorId::Person(PersonId(2))), EntityFacts { kind: EntityKind::Person, words: vec![], props: vec![], reach: false, held: false, mass_kg: Some(70.0), owner: None, state: None, mine: false });
        let f = ActFacts {
            species: SpeciesCaps { hands: 2, grip: 1.0, fine: true, speech: true, swim: true, dig: false, mouth: true },
            body: BodyCaps { conscious: true, asleep: false, posture: CoarsePosture::Standing, tired: 1, free_hands: 1, lift_kg: Some(40.0), tempo: 1.0, cold_hands: false, pain: 0.1, hurt_hands: false },
            entities,
            place: PlaceFacts::default(),
            skills: [(SkillId::MELEE, 0.4)].into_iter().collect(),
            needs: NeedLevels::default(),
        };
        assert!(f.check().is_ok());
        let j = crate::validate::to_json(&f).unwrap();
        let back: ActFacts = crate::validate::parse(&j).unwrap();
        assert_eq!(back, f);
        assert_eq!(back.visible_ids().len(), 2);
        let bad = ActFacts { body: BodyCaps { free_hands: 3, ..f.body.clone() }, ..f.clone() };
        assert!(bad.check().is_err());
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
        let f = ActFrame { cls: cls.clone(), lemma: None, roles, unbound: vec![], source: FrameSource::Menu };
        let classes: BTreeSet<ClassId> = [cls].into_iter().collect();
        let both: BTreeSet<EntityId> = [knife.clone(), rope].into_iter().collect();
        assert!(frame_errors(&f, &classes, &both).is_empty());
        let only_knife: BTreeSet<EntityId> = [knife].into_iter().collect();
        assert_eq!(frame_errors(&f, &classes, &only_knife), vec![FrameIssue::NotVisible(Role::Patient)]);
        let mut g = f.clone();
        g.roles.insert(Role::Topic, RoleFill::Entity(TargetRef::Place(PlaceId(1))));
        g.cls = ClassId::new("dance").unwrap();
        let errs = frame_errors(&g, &classes, &both);
        assert!(errs.contains(&FrameIssue::Cls) && errs.contains(&FrameIssue::NotText(Role::Topic)));
    }
}
