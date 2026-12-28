//! Scenes (s01 3.16): scene spec, the per-moment intent of an actor (engine side), moments, the scene
//! log, and menu ranking ('move_class', 'move_rank').

use crate::actions::{CodeKey, Outcome, TargetRef};
use crate::error::ContractError;
use crate::keys::*;
use crate::perception::SpeechText;
use crate::scales::*;
use crate::simple::IntOrStr;
use crate::validate::{is_default, Errs, Record};
use crate::world::ForcedRecord;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_core::canon::Hash128;
use we_core::geo::Xy;
use we_core::time::{Instant, Span};
use we_core::units::Compass;

/// Minimum menu length offered to a controller (scene subsystem) [unverified].
pub const CAN_MIN: usize = 4;
/// Maximum menu length; Retreat ranks second in fights and is never cut.
pub const CAN_MAX: usize = 8;
/// Default fight / water / chase moment, s (owner decision C5).
pub const DEFAULT_STEP_S: f64 = 3.0;
/// Default calm (daily) moment, s (owner decision C5).
pub const DEFAULT_CALM_STEP_S: f64 = 60.0;

/// A member of a scene cast.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CastRole {
    pub actor: ActorId,
    pub tier: CastTier,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side: Option<SideId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<GroupId>,
    /// Explicit start point; None = auto placement.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at_m: Option<Xy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub face_deg: Option<Compass>,
}

/// A rule that ends a scene.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EndRule {
    pub kind: EndKind,
    /// Minute, event code, actor or count.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arg: Option<IntOrStr>,
    /// Rule inactive before this many moments.
    #[serde(default, skip_serializing_if = "is_default")]
    pub min_moments: u32,
}

/// A scene to run.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SceneSpec {
    pub key: SceneKey,
    #[serde(default, skip_serializing_if = "is_default")]
    pub kind: SceneKind,
    pub place: PlaceId,
    pub start: Instant,
    /// Moment length (> 0).
    pub step: Span,
    pub cast: Vec<CastRole>,
    pub ends: Vec<EndRule>,
    /// >= 1.
    pub max_moments: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub beats: Vec<CodeKey>,
}

impl SceneSpec {
    /// Moment length in seconds.
    pub fn step_seconds(&self) -> f64 {
        self.step.as_seconds_f64()
    }
    /// Default moment for a kind (C5): fight-ordered kinds 3 s, daily 60 s.
    pub fn default_step(kind: SceneKind) -> Span {
        if kind.has_fight_order() {
            Span::seconds(3)
        } else {
            Span::seconds(60)
        }
    }
    pub fn role(&self, a: ActorId) -> Option<&CastRole> {
        self.cast.iter().find(|c| c.actor == a)
    }
    /// Start of moment i.
    pub fn moment_at(&self, i: u32) -> Instant {
        self.start.saturating_add(self.step * i64::from(i))
    }
}

impl Record for SceneSpec {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.rule(self.step.as_ms() <= 0, "scene.step", "> 0");
        e.rule(self.max_moments == 0, "scene.max_moments", ">= 1");
        e.unique("scene.cast", &self.cast, |c| c.actor);
        e.finish()
    }
}

/// Who an utterance is addressed to.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Addressee {
    Person(ActorId),
    Group(AddresseeGroup),
}

/// An actor's chosen move for one moment (engine side; holds world ids).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MomentIntent {
    pub actor: ActorId,
    pub verb: VerbKey,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<TargetRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub using: Option<TargetRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub say: Option<SpeechText>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub act: Option<SpeechAct>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<Addressee>,
    /// 0 = none.
    #[serde(default, skip_serializing_if = "is_default")]
    pub reply_to: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume: Option<Volume>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gesture: Option<GestureKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lang: Option<LangId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub about: Option<TopicKey>,
    /// Desire to speak 0..1 (ordinal).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speak: Option<f64>,
    pub source: IntentSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub toward: Option<PlaceId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manner: Option<Manner>,
}

impl MomentIntent {
    pub fn new(actor: ActorId, verb: VerbKey, source: IntentSource) -> MomentIntent {
        MomentIntent { actor, verb, target: None, using: None, say: None, act: None, to: None, reply_to: 0, volume: None, gesture: None, lang: None, about: None, speak: None, source, toward: None, manner: None }
    }
}

impl Record for MomentIntent {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.opt_share("intent.speak", self.speak);
        e.rule(self.to == Some(Addressee::Person(self.actor)), "intent.to", "speaks to oneself");
        e.rule(self.lang.is_some() && self.say.is_none(), "intent.lang", "a language without speech");
        e.finish()
    }
}

/// One moment of a scene.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Moment {
    pub scene: SceneKey,
    pub i: u32,
    pub at: Instant,
    pub intents: Vec<MomentIntent>,
    pub outcomes: Vec<Outcome>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub forced: Vec<ForcedRecord>,
    /// Per-viewer outcomes when they differ.
    #[serde(default, skip_serializing_if = "Option::is_none", with = "crate::validate::opt_pairs")]
    pub seen_outcomes: Option<BTreeMap<ActorId, Vec<Outcome>>>,
}

impl Record for Moment {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.unique("moment.intents", &self.intents, |x| x.actor);
        for x in &self.intents {
            e.nested(x);
        }
        for o in &self.outcomes {
            e.nested(o);
        }
        e.finish()
    }
}

/// How a scene ended: a rule, or a fault code.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SceneEnd {
    Kind(EndKind),
    Fault(CodeKey),
}

/// A finished scene.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SceneLog {
    pub spec: SceneSpec,
    pub moments: Vec<Moment>,
    pub end: SceneEnd,
    pub fingerprint: Hash128,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fight_reason: Option<FightEndReason>,
}

impl Record for SceneLog {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.nested(&self.spec);
        e.rule(self.moments.len() > self.spec.max_moments as usize, "scene_log.moments", "more than max_moments");
        e.rule(self.moments.iter().enumerate().any(|(i, m)| m.i as usize != i), "scene_log.moments", "numbered 0..");
        e.rule(self.moments.iter().any(|m| m.scene != self.spec.key), "scene_log.moments", "other scene");
        for m in &self.moments {
            e.nested(m);
        }
        let fight_end = matches!(self.end, SceneEnd::Kind(EndKind::Parted | EndKind::Fled | EndKind::Won | EndKind::BothOut));
        e.rule(self.fight_reason.is_some() && !fight_end, "scene_log.fight_reason", "only for fight ends");
        e.finish()
    }
}

const FIGHT_ACTION: &[&str] = &["approach", "strike", "shove", "press", "hold", "cover", "withdraw", "surrender", "stand", "grab", "wrest", "keep", "swim", "float", "dive", "bandage", "tourniquet"];
const FIGHT_LEAVE: &[&str] = &["flee", "step", "breach"];
const VERB_ACTION: &[&str] = &["take_in_hands", "stow", "approach"];
const VERB_LEAVE: &[&str] = &["go", "open_door"];
const VERB_DAILY: &[&str] = &["eat", "drink", "cook", "buy", "wash", "rest"];

/// Class of a move: Urgent if urgent, else by fight-move key, else by verb, else Other.
pub fn move_class(urgent: bool, fight_move: Option<&str>, verb: Option<&str>) -> MoveClass {
    if urgent {
        return MoveClass::Urgent;
    }
    if let Some(m) = fight_move {
        if FIGHT_ACTION.contains(&m) {
            return MoveClass::Action;
        }
        if m == "signal" {
            return MoveClass::Signs;
        }
        if m == crate::fight::RETREAT_MOVE {
            return MoveClass::Retreat;
        }
        if FIGHT_LEAVE.contains(&m) {
            return MoveClass::Leave;
        }
    }
    if let Some(v) = verb {
        if VERB_ACTION.contains(&v) {
            return MoveClass::Action;
        }
        if v == "speak" {
            return MoveClass::Speech;
        }
        if v == "gesture" {
            return MoveClass::Signs;
        }
        if VERB_LEAVE.contains(&v) {
            return MoveClass::Leave;
        }
        if VERB_DAILY.contains(&v) {
            return MoveClass::Daily;
        }
    }
    MoveClass::Other
}

/// Fight, water and chase order.
pub const FIGHT_ORDER: [MoveClass; 8] = [MoveClass::Urgent, MoveClass::Retreat, MoveClass::Action, MoveClass::Speech, MoveClass::Signs, MoveClass::Leave, MoveClass::Daily, MoveClass::Other];
/// Daily order.
pub const DAILY_ORDER: [MoveClass; 8] = [MoveClass::Urgent, MoveClass::Speech, MoveClass::Daily, MoveClass::Action, MoveClass::Other, MoveClass::Signs, MoveClass::Retreat, MoveClass::Leave];

/// Menu class order of a scene kind.
pub fn menu_order(kind: SceneKind) -> &'static [MoveClass; 8] {
    if kind.has_fight_order() {
        &FIGHT_ORDER
    } else {
        &DAILY_ORDER
    }
}

/// Rank of a class in a scene kind (index in the order).
pub fn move_rank(kind: SceneKind, class: MoveClass) -> usize {
    menu_order(kind).iter().position(|c| *c == class).unwrap_or(menu_order(kind).len())
}

/// \[NEW\] Sort a menu by rank (stable: equal ranks keep their order) and cut to CAN_MAX.
pub fn rank_menu<T>(kind: SceneKind, mut items: Vec<T>, class_of: impl Fn(&T) -> MoveClass) -> Vec<T> {
    items.sort_by_key(|x| move_rank(kind, class_of(x)));
    items.truncate(CAN_MAX);
    items
}

/// Classes present in a menu, sorted by rank.
pub fn classes_present(kind: SceneKind, classes: &[MoveClass]) -> Vec<MoveClass> {
    let set: BTreeSet<usize> = classes.iter().map(|c| move_rank(kind, *c)).collect();
    set.into_iter().filter_map(|i| menu_order(kind).get(i).copied()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::validate::{parse, to_json};
    use we_core::id::PersonId;

    #[test]
    fn classes() {
        assert_eq!(move_class(true, Some("strike"), None), MoveClass::Urgent);
        assert_eq!(move_class(false, Some("strike"), None), MoveClass::Action);
        assert_eq!(move_class(false, Some("retreat"), None), MoveClass::Retreat);
        assert_eq!(move_class(false, Some("flee"), None), MoveClass::Leave);
        assert_eq!(move_class(false, None, Some("speak")), MoveClass::Speech);
        assert_eq!(move_class(false, None, Some("eat")), MoveClass::Daily);
        assert_eq!(move_class(false, Some("dance"), Some("dance")), MoveClass::Other);
        assert_eq!(move_rank(SceneKind::Fight, MoveClass::Retreat), 1);
        assert_eq!(move_rank(SceneKind::Daily, MoveClass::Speech), 1);
        assert_eq!(move_rank(SceneKind::Water, MoveClass::Other), 7);
        assert_eq!(move_rank(SceneKind::Daily, MoveClass::Leave), 7);
    }

    #[test]
    fn retreat_never_cut() {
        let mut menu = vec![MoveClass::Action; 12];
        menu.push(MoveClass::Retreat);
        let r = rank_menu(SceneKind::Fight, menu, |c| *c);
        assert_eq!(r.len(), CAN_MAX);
        assert_eq!(r[0], MoveClass::Retreat);
    }

    #[test]
    fn spec() {
        let s = SceneSpec {
            key: SceneKey::new("brawl").unwrap(),
            kind: SceneKind::Fight,
            place: PlaceId(1),
            start: Instant::at_minute(100),
            step: SceneSpec::default_step(SceneKind::Fight),
            cast: vec![CastRole { actor: ActorId::Person(PersonId(1)), tier: CastTier::Lead, side: None, group: None, at_m: None, face_deg: None }],
            ends: vec![EndRule { kind: EndKind::Moments, arg: Some(IntOrStr::Int(20)), min_moments: 0 }],
            max_moments: 20,
            beats: vec![],
        };
        assert!(s.check().is_ok());
        assert_eq!(s.step_seconds(), 3.0);
        assert_eq!(s.moment_at(20), Instant::at_minute(101));
        assert_eq!(SceneSpec::default_step(SceneKind::Daily), Span::seconds(60));
        assert_eq!(parse::<SceneSpec>(&to_json(&s).unwrap()).unwrap(), s);
        assert!(SceneSpec { max_moments: 0, ..s.clone() }.check().is_err());
        assert!(SceneSpec { step: Span::ZERO, ..s }.check().is_err());
    }
}