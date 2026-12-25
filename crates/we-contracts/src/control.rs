//! The controller port (ARCHITECTURE.md 9.2, s01 4.3): what one embodied person perceives and may do.
//! Nothing here can name a world entity: entities are per-observer 'Handle's, quantities are bands and
//! enums. No positions, dB, kcal or other engine numbers; no other agent's private state; no text of
//! unheard utterances; no names never learned.

use crate::body::{OwnSign, VisibleSign};
use crate::keys::{ClassId, ControllerId, GoodId, SpecKey, TopicKey, TraceKey, VerbKey};
use crate::perception::SpeechText;
use crate::scales::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_core::time::Span;

/// Per-observer reference: stable while the observer keeps track of the entity. Never a world id.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Handle(pub u32);

/// What an observation refers to.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntityRef {
    Me,
    /// A person whose name the observer knows.
    Known(Handle),
    /// A person or beast not known by name.
    Stranger(Handle),
    Thing(Handle),
    Place(Handle),
}

impl EntityRef {
    pub fn handle(self) -> Option<Handle> {
        match self {
            EntityRef::Me => None,
            EntityRef::Known(h) | EntityRef::Stranger(h) | EntityRef::Thing(h) | EntityRef::Place(h) => Some(h),
        }
    }
    pub fn is_person_like(self) -> bool {
        matches!(self, EntityRef::Me | EntityRef::Known(_) | EntityRef::Stranger(_))
    }
}

/// Mode of a tick.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TickMode {
    Daily,
    Scene { step: Span },
}

/// Opaque decision counter + mode.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObsTick {
    pub n: u64,
    pub mode: TickMode,
}

/// Time as far as the person can tell.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PerceivedTime {
    pub part: DayPart,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub season: Option<Season>,
    /// Calendar day of the year if the person keeps a calendar.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub day_of_year: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub year: Option<i64>,
}

/// A wound as the bearer feels it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WoundView {
    pub part: BodyPart,
    pub tier: WoundTier,
    pub bleeding: bool,
}

/// An item the person holds or carries.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeldView {
    pub thing: Handle,
    pub what: SpecKey,
    pub slot: PersonSlot,
}

/// Own signs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SelfView {
    pub needs: BTreeMap<NeedKey, Band4>,
    pub pain: PainBand,
    pub wounds: Vec<WoundView>,
    pub posture: Posture,
    pub breath: Breath,
    pub fear: FearState,
    pub signs: Vec<OwnSign>,
    pub held: Vec<HeldView>,
    /// Coins counted in the person's purse (own knowledge), minor units.
    pub coins: i64,
    /// Loudest voice allowed now (None = cannot speak).
    pub max_volume: Option<Volume>,
    /// Speech budget of this moment, syllables (None = no limit, daily mode).
    pub speech_syllables: Option<u32>,
}

/// An exit the person sees.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExitView {
    pub exit: EntityRef,
    pub kind: LinkKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub door: Option<DoorState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bearing: Option<BearingKey>,
    /// Where it leads, if the person knows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<PlaceKind>,
}

/// \[NEW\] A trace the person perceives where they are ("lock_scratches", "pyre_ash"): what it is, never
/// who left it or when.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TraceView {
    /// The exact trace key, not coarsened to a 'TraceKind'.
    pub key: TraceKey,
    /// How it is perceived: Sight, Smell or Touch (a draught).
    pub channel: Channel,
    /// How fresh it seems (s13 5.3.5): High = fresh (up to a quarter of its life), Mid = recent (up to
    /// three quarters), Low = old.
    pub fresh: Band3,
}

/// Where the person is.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WhereView {
    pub here: EntityRef,
    pub kind: PlaceKind,
    pub light: LightView,
    pub indoors: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warmth: Option<WarmthView>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wind: Option<WindView>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub precip: Option<PrecipView>,
    pub exits: Vec<ExitView>,
    /// Entities within reach / a few steps.
    pub near: Vec<EntityRef>,
    /// Entities further away.
    pub far: Vec<EntityRef>,
    /// \[NEW\] What lies, smells or is felt at the place, as the person perceives it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub traces: Vec<TraceView>,
}

/// Someone or something seen.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeenEntity {
    pub who: EntityRef,
    pub kind: EntityKind,
    pub level: SightLevel,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bearing: Option<BearingKey>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub distance: Option<DistBand>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub signs: Vec<VisibleSign>,
    /// Known name only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thing: Option<ThingClass>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub what: Option<SpecKey>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side_sign: Option<crate::keys::SignKey>,
}

/// A language as the hearer can tell it.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LangView {
    /// A language the hearer speaks (index into the hearer's own languages).
    Spoken(u8),
    Foreign,
}

/// Something heard.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeardItem {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<EntityRef>,
    pub level: HearLevel,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub act: Option<SpeechAct>,
    /// Only at Words / Gist level.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<SpeechText>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lang: Option<LangView>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sound: Option<SoundKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bearing: Option<BearingKey>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume: Option<Volume>,
    #[serde(default, skip_serializing_if = "crate::validate::is_false")]
    pub to_me: bool,
}

/// Something felt (touch, smell, vibration, fight contact).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FeltItem {
    pub kind: FeltKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<EntityRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part: Option<BodyPart>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strength: Option<Band4>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bearing: Option<BearingKey>,
}

/// The outcome of one of the person's own previous intents.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutcomeView {
    pub verb: VerbKey,
    pub feel: Feel,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub degree: Option<Degree>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refusal: Option<RefuseReason>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub issues: Vec<IntentIssue>,
}

/// A value of a remembered fact (no engine ids: entities are handles).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FactValue {
    Flag(bool),
    Count(i64),
    Text(String),
    Band(Band3),
    Entity(EntityRef),
    Place(PlaceKind),
    /// "Something, I no longer recall what": a value that decayed past recall (s08 3.3).
    Blurred,
}

/// A remembered fact.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KnownFact {
    pub topic: MemoryTopic,
    pub key: TopicKey,
    pub value: FactValue,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub about: Option<EntityRef>,
    pub source: MemorySource,
    pub confidence: Band3,
}

/// Top-ranked remembered facts.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct KnowledgeView {
    pub facts: Vec<KnownFact>,
    /// Names the person knows, by handle.
    pub names: BTreeMap<Handle, String>,
}

/// Something addressed to the person awaiting an answer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PendingItem {
    pub kind: PendingKind,
    pub from: EntityRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub what: Option<VerbKey>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub about: Option<EntityRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<SpeechText>,
}

/// Menu entry id, valid for this tick only.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MoveId(pub u16);

/// One ranked action that passes the judge now.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MenuItem {
    pub id: MoveId,
    pub verb: VerbKey,
    pub class: MoveClass,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<EntityRef>,
    pub target_kind: TargetKind,
    pub cost: CostClass,
    pub rank: u8,
    #[serde(default, skip_serializing_if = "crate::validate::is_false")]
    pub urgent: bool,
}

/// What one embodied person perceives and may do right now.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Observation {
    pub tick: ObsTick,
    pub time: PerceivedTime,
    pub me: SelfView,
    pub place: WhereView,
    pub seen: Vec<SeenEntity>,
    pub heard: Vec<HeardItem>,
    pub felt: Vec<FeltItem>,
    pub results: Vec<OutcomeView>,
    pub knowledge: KnowledgeView,
    pub pending: Vec<PendingItem>,
    pub menu: Vec<MenuItem>,
    /// \[NEW\] Act classes the person may attempt as free frames.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub classes: Vec<ClassId>,
    /// \[NEW\] s01 4.3 debug block: engine numbers, present only in 'ObservationDetail::Numeric' mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub numeric: Option<NumericDetail>,
}

scale!(
    /// \[NEW\] s01 4.3: how much an observation may say. 'Coarse' (the default and the only mode a
    /// controller sees in play) carries bands and words only; 'Numeric' adds engine numbers for debugging.
    ObservationDetail { Coarse => "coarse", Numeric => "numeric" });

#[allow(clippy::derivable_impls)]
impl Default for ObservationDetail {
    fn default() -> Self {
        ObservationDetail::Coarse
    }
}

/// \[NEW\] Engine numbers of a debug observation, keyed by a dotted name ("me.core_c", "seen[0].distance_m",
/// "heard[1].db"). Keys name fields of the observation, never entities.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NumericDetail {
    pub values: BTreeMap<String, f64>,
}

impl NumericDetail {
    pub fn with(mut self, key: impl Into<String>, x: f64) -> NumericDetail {
        self.values.insert(key.into(), x);
        self
    }
}

impl crate::validate::Record for NumericDetail {
    fn errors(&self) -> Vec<crate::error::ContractError> {
        let mut e = crate::validate::Errs::new();
        for (k, x) in &self.values {
            e.non_empty("numeric.key", k);
            e.rule(has_id_text(k), "numeric.key", "carries world-id text");
            e.finite("numeric.value", *x);
        }
        e.finish()
    }
}

/// \[NEW\] One breach of the observation boundary (s01 4.3 guard codes, 'LeakCode').
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObservationLeak {
    pub code: crate::perception::LeakCode,
    pub path: String,
}

impl Observation {
    /// The detail mode this observation is in.
    pub fn detail(&self) -> ObservationDetail {
        if self.numeric.is_some() { ObservationDetail::Numeric } else { ObservationDetail::Coarse }
    }
    /// The same observation without engine numbers (what a controller gets in play).
    pub fn coarse(mut self) -> Observation {
        self.numeric = None;
        self
    }
    /// \[NEW\] Every guard the observation breaks when shown in mode 'allowed': world-id text anywhere
    /// ('WorldId'), engine numbers in Coarse mode ('EngineNumber'), non-finite debug numbers
    /// ('NumberGap'), heard text below Words level ('TextUnheard'). Empty = safe to hand over. Checks the
    /// engine can make only with world state (other minds, future facts, unlearned names) stay with the
    /// observation builder.
    pub fn boundary_leaks(&self, allowed: ObservationDetail) -> Vec<ObservationLeak> {
        use crate::perception::LeakCode;
        let mut out: Vec<ObservationLeak> = self.id_leaks().into_iter().map(|l| ObservationLeak { code: LeakCode::WorldId, path: l.path }).collect();
        if let Some(n) = &self.numeric {
            if allowed == ObservationDetail::Coarse {
                out.push(ObservationLeak { code: LeakCode::EngineNumber, path: "numeric".into() });
            }
            for (k, x) in &n.values {
                if !x.is_finite() {
                    out.push(ObservationLeak { code: LeakCode::NumberGap, path: format!("numeric.values.{k}") });
                }
            }
        }
        for (i, h) in self.heard.iter().enumerate() {
            if h.text.is_some() && h.level < HearLevel::Words {
                out.push(ObservationLeak { code: LeakCode::TextUnheard, path: format!("heard[{i}].text") });
            }
        }
        out.sort();
        out.dedup();
        out
    }
    /// Every entity the person perceives or holds now.
    pub fn perceived(&self) -> BTreeSet<EntityRef> {
        let mut s = BTreeSet::new();
        s.insert(EntityRef::Me);
        s.insert(self.place.here);
        s.extend(self.seen.iter().map(|x| x.who));
        s.extend(self.heard.iter().filter_map(|x| x.from));
        s.extend(self.felt.iter().filter_map(|x| x.from));
        s.extend(self.place.exits.iter().map(|x| x.exit));
        s.extend(self.place.near.iter().copied());
        s.extend(self.place.far.iter().copied());
        s.extend(self.me.held.iter().map(|h| EntityRef::Thing(h.thing)));
        s.extend(self.pending.iter().map(|p| p.from));
        s.extend(self.menu.iter().filter_map(|m| m.target));
        s
    }
    pub fn menu_item(&self, id: MoveId) -> Option<&MenuItem> {
        self.menu.iter().find(|m| m.id == id)
    }
}

/// A quantity in a free frame.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Quantity {
    pub n: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub good: Option<GoodId>,
}

/// A free action frame (s11): class + thematic roles over perceived entities.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Frame {
    pub class: ClassId,
    pub roles: BTreeMap<Role, EntityRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub amount: Option<Quantity>,
}

/// Who speech is for.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpeechTo {
    One(EntityRef),
    Group(AddresseeGroup),
}

/// Typed speech act + optional opaque text payload.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Speech {
    pub act: SpeechAct,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<SpeechText>,
    pub volume: Volume,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<SpeechTo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lang: Option<LangView>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub about: Option<EntityRef>,
}

/// A gesture.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Gesture {
    pub kind: GestureKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub toward: Option<EntityRef>,
}

/// What to do.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Choice {
    Move(MoveId),
    Free(Frame),
    Wait,
    Continue,
}

/// A controller's intent for one decision point.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Intent {
    pub choice: Choice,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speech: Option<Speech>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gesture: Option<Gesture>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manner: Option<Manner>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub toward: Option<EntityRef>,
    /// \[NEW\] Tick the intent answers; a different tick is Stale.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tick: Option<u64>,
}

impl Intent {
    pub fn wait() -> Intent {
        Intent { choice: Choice::Wait, speech: None, gesture: None, manner: None, toward: None, tick: None }
    }
    pub fn pick(id: MoveId) -> Intent {
        Intent { choice: Choice::Move(id), ..Intent::wait() }
    }
}

/// A controller's answer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    Act(Intent),
    /// Let the NPC policy decide this time.
    Defer,
    Wait(Span),
}

/// Anything that decides for an embodied person.
pub trait Controller {
    fn decide(&mut self, obs: &Observation) -> Decision;
}

/// The trivial controller: always defers to the NPC policy.
#[derive(Debug, Default, Clone, Copy)]
pub struct DeferAll;

impl Controller for DeferAll {
    fn decide(&mut self, _obs: &Observation) -> Decision {
        Decision::Defer
    }
}

/// Problems found when an intent is normalised (an illegal move becomes Wait, speech is cut to the budget).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IntentIssue {
    NoMove,
    VerbNotOffered,
    TargetNotOffered,
    TargetKindWrong,
    VolumeNotAllowed,
    SpeechTooLong,
    NoBreathForShout,
    AddresseeUnknown,
    RoleNotPerceived,
    Stale,
    /// \[NEW\] Speech text carries world-id text; normalisation redacts it.
    IdText,
}

/// Check an intent against the observation it answers (w3 3.11, s11 frame validation). Sorted, unique.
pub fn check_intent(intent: &Intent, obs: &Observation) -> Vec<IntentIssue> {
    let mut out = BTreeSet::new();
    let seen = obs.perceived();
    if intent.tick.is_some_and(|t| t != obs.tick.n) {
        out.insert(IntentIssue::Stale);
    }
    match &intent.choice {
        Choice::Move(id) => {
            if obs.menu_item(*id).is_none() {
                out.insert(IntentIssue::NoMove);
            }
        }
        Choice::Free(f) => {
            if !obs.classes.contains(&f.class) {
                out.insert(IntentIssue::VerbNotOffered);
            }
            for (role, r) in &f.roles {
                if !seen.contains(r) {
                    out.insert(IntentIssue::RoleNotPerceived);
                }
                let place_role = matches!(role, Role::Place | Role::Destination);
                let wrong = (place_role && !matches!(r, EntityRef::Place(_) | EntityRef::Thing(_))) || (*role == Role::Recipient && !r.is_person_like());
                if wrong || !role.takes_entity() {
                    out.insert(IntentIssue::TargetKindWrong);
                }
            }
        }
        Choice::Wait | Choice::Continue => {}
    }
    if let Some(t) = intent.toward {
        if !seen.contains(&t) {
            out.insert(IntentIssue::TargetNotOffered);
        }
    }
    if let Some(g) = &intent.gesture {
        if g.toward.is_some_and(|t| !seen.contains(&t)) {
            out.insert(IntentIssue::TargetNotOffered);
        }
    }
    if let Some(s) = &intent.speech {
        if s.volume == Volume::Shout && obs.me.breath.max_volume().is_none_or(|v| v < Volume::Shout) {
            out.insert(IntentIssue::NoBreathForShout);
        } else if obs.me.max_volume.is_none_or(|v| s.volume > v) {
            out.insert(IntentIssue::VolumeNotAllowed);
        }
        if let (Some(budget), Some(text)) = (obs.me.speech_syllables, &s.text) {
            if text.syllables() > budget {
                out.insert(IntentIssue::SpeechTooLong);
            }
        }
        if s.text.as_ref().is_some_and(|t| has_id_text(&t.0)) {
            out.insert(IntentIssue::IdText);
        }
        if let Some(SpeechTo::One(r)) = &s.to {
            if !seen.contains(r) || *r == EntityRef::Me {
                out.insert(IntentIssue::AddresseeUnknown);
            }
        }
        if s.about.is_some_and(|a| !seen.contains(&a) && !obs.knowledge.facts.iter().any(|f| f.about == Some(a))) {
            out.insert(IntentIssue::RoleNotPerceived);
        }
    }
    out.into_iter().collect()
}

/// \[NEW\] Normalise an intent: an illegal choice becomes Wait; overlong speech is cut to the syllable
/// budget (whole words); a disallowed volume drops to the loudest allowed. Returns the issues found.
pub fn normalize_intent(intent: &Intent, obs: &Observation) -> (Intent, Vec<IntentIssue>) {
    let issues = check_intent(intent, obs);
    let mut n = intent.clone();
    if issues.iter().any(|i| matches!(i, IntentIssue::NoMove | IntentIssue::VerbNotOffered | IntentIssue::RoleNotPerceived | IntentIssue::TargetKindWrong | IntentIssue::Stale)) {
        n.choice = Choice::Wait;
    }
    if issues.contains(&IntentIssue::TargetNotOffered) {
        n.toward = None;
        if let Some(g) = &mut n.gesture {
            g.toward = None;
        }
    }
    if let Some(s) = &mut n.speech {
        if issues.contains(&IntentIssue::AddresseeUnknown) {
            s.to = None;
        }
        if issues.contains(&IntentIssue::IdText) {
            if let Some(t) = &mut s.text {
                t.0 = redact_ids(&t.0);
            }
        }
        if issues.contains(&IntentIssue::NoBreathForShout) || issues.contains(&IntentIssue::VolumeNotAllowed) {
            match obs.me.max_volume {
                Some(v) => s.volume = v,
                None => n.speech = None,
            }
        }
    }
    if let (Some(s), Some(budget)) = (&mut n.speech, obs.me.speech_syllables) {
        if let Some(t) = &s.text {
            if t.syllables() > budget {
                let mut kept: Vec<&str> = Vec::new();
                for w in t.0.split_whitespace() {
                    let mut probe = kept.clone();
                    probe.push(w);
                    if SpeechText(probe.join(" ")).syllables() > budget {
                        break;
                    }
                    kept = probe;
                }
                s.text = if kept.is_empty() { None } else { Some(SpeechText(kept.join(" "))) };
            }
        }
    }
    (n, issues)
}

/// Tags of the text form of world ids ('define_id!': "<tag>_<16 hex>"): every entity id of we-core,
/// this crate and we-perception ("ev"). Kinds (language "lg", species "sp", the named ids of
/// we-checks) are no entities of the world and are not listed.
pub const ID_TAGS: &[&str] = &["p", "c", "t", "a", "sc", "pr", "g", "w", "wd", "dr", "sd", "zn", "ex", "un", "od", "ob", "tr", "ev"];

fn is_id_token(tok: &str) -> bool {
    if let Some((tag, rest)) = tok.split_once('_') {
        if ID_TAGS.contains(&tag) && rest.len() == 16 && rest.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
            return true;
        }
        // SiteId: "s_<cell>_<nth>".
        if tag == "s" {
            if let Some((a, b)) = rest.split_once('_') {
                return !a.is_empty() && !b.is_empty() && a.bytes().all(|c| c.is_ascii_digit()) && b.bytes().all(|c| c.is_ascii_digit());
            }
        }
    }
    false
}

/// Byte ranges of world-id text inside a free string: id tokens ("p_00000000000000a1", "s_12_3") and the
/// JSON form of an actor id ('"person":7', '"creature": 3').
fn id_spans(s: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let b = s.as_bytes();
    let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    let mut i = 0;
    while i < b.len() {
        if word(b[i]) {
            let st = i;
            while i < b.len() && word(b[i]) {
                i += 1;
            }
            if is_id_token(&s[st..i]) {
                out.push((st, i));
            }
        } else {
            i += 1;
        }
    }
    for key in ["\"person\"", "\"creature\""] {
        let mut from = 0;
        while let Some(k) = s[from..].find(key) {
            let st = from + k;
            let mut j = st + key.len();
            while j < b.len() && b[j] == b' ' {
                j += 1;
            }
            if j < b.len() && b[j] == b':' {
                j += 1;
                while j < b.len() && b[j] == b' ' {
                    j += 1;
                }
                let d = j;
                while j < b.len() && b[j].is_ascii_digit() {
                    j += 1;
                }
                if j > d {
                    out.push((st, j));
                }
            }
            from = st + key.len();
        }
    }
    out.sort_unstable();
    out
}

/// \[NEW\] True if a free string carries world-id text.
pub fn has_id_text(s: &str) -> bool {
    !id_spans(s).is_empty()
}

/// \[NEW\] Replace every piece of world-id text in a free string by "?".
pub fn redact_ids(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut at = 0;
    for (st, en) in id_spans(s) {
        if st < at {
            continue;
        }
        out.push_str(&s[at..st]);
        out.push('?');
        at = en;
    }
    out.push_str(&s[at..]);
    out
}

/// One piece of world-id text found in a value bound for (or coming from) a controller.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IdLeak {
    /// JSON path of the string ("seen[2].name", "knowledge.facts[0].value.text", "$key" for an object key).
    pub path: String,
    pub text: String,
}

fn walk_leaks(v: &serde_json::Value, path: &str, out: &mut Vec<IdLeak>) {
    use serde_json::Value;
    match v {
        Value::String(s) => {
            for (st, en) in id_spans(s) {
                out.push(IdLeak { path: path.to_string(), text: s[st..en].to_string() });
            }
        }
        Value::Array(a) => {
            for (i, x) in a.iter().enumerate() {
                walk_leaks(x, &format!("{path}[{i}]"), out);
            }
        }
        Value::Object(m) => {
            for (k, x) in m {
                let p = if path.is_empty() { k.clone() } else { format!("{path}.{k}") };
                for (st, en) in id_spans(k) {
                    out.push(IdLeak { path: format!("{p}.$key"), text: k[st..en].to_string() });
                }
                walk_leaks(x, &p, out);
            }
        }
        _ => {}
    }
}

/// \[NEW\] Every piece of world-id text in the free strings and map keys of a serializable value
/// (closes the structural gap: Observation holds no id types, and this scan checks its names and texts).
/// Deterministic order: document order of serde_json's (sorted) maps.
pub fn id_leaks<T: Serialize>(x: &T) -> Vec<IdLeak> {
    let mut out = Vec::new();
    if let Ok(v) = serde_json::to_value(x) {
        walk_leaks(&v, "", &mut out);
    }
    out
}

impl Observation {
    /// \[NEW\] World-id text anywhere in this observation; must be empty before it reaches a controller.
    pub fn id_leaks(&self) -> Vec<IdLeak> {
        id_leaks(self)
    }
}

impl Intent {
    /// \[NEW\] World-id text in this intent (speech text would carry it to every listener).
    pub fn id_leaks(&self) -> Vec<IdLeak> {
        id_leaks(self)
    }
}

/// A controller session id paired with its person handle (engine side keeps the mapping).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Session {
    pub controller: ControllerId,
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn sample_obs() -> Observation {
        let h = |n| Handle(n);
        Observation {
            tick: ObsTick { n: 7, mode: TickMode::Scene { step: Span::seconds(3) } },
            time: PerceivedTime { part: DayPart::Evening, season: Some(Season::Autumn), day_of_year: None, year: None },
            me: SelfView {
                needs: [(NeedKey::Hunger, Band4::Mild)].into_iter().collect(),
                pain: PainBand::Mild,
                wounds: vec![WoundView { part: BodyPart::LeftArm, tier: WoundTier::Light, bleeding: true }],
                posture: Posture::Stand,
                breath: Breath::Heavy,
                fear: FearState::Shaken,
                signs: vec![OwnSign::Bleeding, OwnSign::Wound(BodyPart::LeftArm)],
                held: vec![HeldView { thing: h(3), what: SpecKey::new("knife").unwrap(), slot: PersonSlot::Hand }],
                coins: 12,
                max_volume: Some(Volume::Loud),
                speech_syllables: Some(6),
            },
            place: WhereView {
                here: EntityRef::Place(h(1)),
                kind: PlaceKind::Street,
                light: LightView::Dim,
                indoors: false,
                warmth: Some(WarmthView::Cool),
                wind: Some(WindView::Breeze),
                precip: None,
                exits: vec![ExitView { exit: EntityRef::Thing(h(9)), kind: LinkKind::Door, door: Some(DoorState::Closed), bearing: Some(BearingKey::Left), to: None }],
                near: vec![EntityRef::Stranger(h(2))],
                far: vec![],
                traces: vec![],
            },
            seen: vec![SeenEntity { who: EntityRef::Stranger(h(2)), kind: EntityKind::Person, level: SightLevel::Face, bearing: Some(BearingKey::Ahead), distance: Some(DistBand::TwoSteps), signs: vec![VisibleSign::Blood], name: None, thing: None, what: None, side_sign: None }],
            heard: vec![HeardItem { from: Some(EntityRef::Stranger(h(2))), level: HearLevel::Words, act: Some(SpeechAct::Threat), text: Some(SpeechText("give it".into())), lang: Some(LangView::Spoken(0)), sound: None, bearing: Some(BearingKey::Ahead), volume: Some(Volume::Loud), to_me: true }],
            felt: vec![],
            results: vec![OutcomeView { verb: VerbKey::new("strike").unwrap(), feel: Feel::Partial, degree: Some(Degree::Failure), refusal: None, issues: vec![] }],
            knowledge: KnowledgeView::default(),
            pending: vec![],
            menu: vec![
                MenuItem { id: MoveId(0), verb: VerbKey::new("press").unwrap(), class: MoveClass::Urgent, target: Some(EntityRef::Me), target_kind: TargetKind::Person, cost: CostClass::Moments, rank: 0, urgent: true },
                MenuItem { id: MoveId(1), verb: VerbKey::new("retreat").unwrap(), class: MoveClass::Retreat, target: Some(EntityRef::Stranger(h(2))), target_kind: TargetKind::Enemy, cost: CostClass::Moments, rank: 1, urgent: false },
            ],
            classes: vec![ClassId::new("cut").unwrap()],
            numeric: None,
        }
    }

    #[test]
    fn observation_detail_modes() {
        use crate::perception::LeakCode;
        let o = sample_obs();
        assert_eq!(o.detail(), ObservationDetail::Coarse);
        assert!(o.boundary_leaks(ObservationDetail::Coarse).is_empty());
        let dbg = Observation { numeric: Some(NumericDetail::default().with("me.core_c", 36.6).with("seen[0].distance_m", 1.4)), ..o.clone() };
        assert_eq!(dbg.detail(), ObservationDetail::Numeric);
        assert!(dbg.boundary_leaks(ObservationDetail::Numeric).is_empty());
        let l = dbg.boundary_leaks(ObservationDetail::Coarse);
        assert_eq!(l, vec![ObservationLeak { code: LeakCode::EngineNumber, path: "numeric".into() }]);
        assert_eq!(dbg.clone().coarse(), o);
        let bad = Observation { numeric: Some(NumericDetail::default().with("x", f64::INFINITY)), ..o.clone() };
        assert!(bad.boundary_leaks(ObservationDetail::Numeric).iter().any(|l| l.code == LeakCode::NumberGap));
        assert!(crate::validate::Record::check(bad.numeric.as_ref().unwrap()).is_err());
        let mut unheard = o.clone();
        unheard.heard[0].level = HearLevel::Voice;
        assert_eq!(unheard.boundary_leaks(ObservationDetail::Coarse)[0].code, LeakCode::TextUnheard);
        let mut named = o.clone();
        named.seen[0].name = Some(format!("{}", we_core::id::PersonId(9)));
        assert!(named.boundary_leaks(ObservationDetail::Coarse).iter().any(|l| l.code == LeakCode::WorldId));
        // round trip keeps the debug block; the coarse form serializes without it
        let j = serde_json::to_string(&dbg).unwrap();
        assert_eq!(serde_json::from_str::<Observation>(&j).unwrap(), dbg);
        assert!(!serde_json::to_string(&o).unwrap().contains("numeric"));
    }

    #[test]
    fn traces_reach_the_controller_by_exact_key() {
        use crate::perception::LeakCode;
        let mut o = sample_obs();
        o.place.traces = vec![
            TraceView { key: TraceKey::new("lock_scratches").unwrap(), channel: Channel::Sight, fresh: Band3::High },
            TraceView { key: TraceKey::new("smoke_smell").unwrap(), channel: Channel::Smell, fresh: Band3::Low },
        ];
        let j = serde_json::to_string(&o).unwrap();
        assert_eq!(serde_json::from_str::<Observation>(&j).unwrap(), o);
        assert!(o.boundary_leaks(ObservationDetail::Coarse).is_empty());
        // key, channel and a band: no engine number and no author
        let v = serde_json::to_value(&o).unwrap();
        assert_eq!(v["place"]["traces"][0], serde_json::json!({"key": "lock_scratches", "channel": "sight", "fresh": "high"}));
        assert!(serde_json::from_str::<TraceView>(r#"{"key":"lock_scratches","channel":"sight","fresh":"high","by":{"person":7}}"#).is_err());
        assert!(serde_json::from_str::<TraceView>(r#"{"key":"lock_scratches","channel":"sight","fresh":0.5}"#).is_err());
        // a world id is a well-formed key, so the boundary scan has to catch it
        let id = we_core::id::PersonId(9).to_string();
        o.place.traces[1].key = TraceKey::new(id).unwrap();
        assert_eq!(o.boundary_leaks(ObservationDetail::Coarse), vec![ObservationLeak { code: LeakCode::WorldId, path: "place.traces[1].key".into() }]);
    }

    #[test]
    fn no_traces_leave_the_json_unchanged() {
        let o = sample_obs();
        assert!(o.place.traces.is_empty());
        let v = serde_json::to_value(&o).unwrap();
        assert!(v["place"].get("traces").is_none(), "{v}");
        // JSON written before the field existed still reads
        assert_eq!(serde_json::from_value::<Observation>(v).unwrap(), o);
    }

    #[test]
    fn no_world_ids_leak() {
        let o = sample_obs();
        let j = we_core::canon::to_canon_string(&o).unwrap();
        let bytes = j.as_bytes();
        // world ids print as "<tag>_<16 hex>"; none may appear
        let leak = bytes.windows(18).any(|w| w[1] == b'_' && w[2..18].iter().all(|c| c.is_ascii_hexdigit()) && w[0].is_ascii_lowercase());
        assert!(!leak, "{j}");
        let back: Observation = serde_json::from_str(&j).unwrap();
        assert_eq!(back, o);
    }

    #[test]
    fn free_string_id_scan() {
        use we_core::id::{ActorId, PersonId, SiteId};
        let p = PersonId(0xa1).to_string();
        assert!(has_id_text(&p) && has_id_text(&format!("see {p}, now")));
        assert!(has_id_text(&SiteId { cell: we_core::id::CellId(12), nth: 3 }.to_string()));
        assert!(has_id_text(&format!("saw.lock_in.{}", crate::keys::DoorId(4))));
        let a = serde_json::to_string(&ActorId::Person(PersonId(7))).unwrap();
        assert!(has_id_text(&a), "{a}");
        assert!(has_id_text(r#"{"creature": 3}"#));
        // Ordinary words, short hex and Latin names are not ids.
        for ok in ["p_beef", "Tamsin of the ford", "cafe_0000", "s_x_1", "g_0123456789abcdeg", "person 7"] {
            assert!(!has_id_text(ok), "{ok}");
        }
        assert_eq!(redact_ids(&format!("ask {p} at s_4_1.")), "ask ? at ?.");
        let o = sample_obs();
        assert!(o.id_leaks().is_empty());
        let mut bad = o.clone();
        bad.seen[0].name = Some(format!("man {p}"));
        bad.knowledge.names.insert(Handle(9), "s_1_2".into());
        let l = bad.id_leaks();
        assert_eq!(l.len(), 2, "{l:?}");
        assert!(l.iter().any(|x| x.path == "seen[0].name" && x.text == p));
        assert_eq!(bad.id_leaks(), l);
    }

    /// Every entity id kind that this crate can name is caught and redacted in its real text form, and
    /// ID_TAGS holds exactly those tags plus "ev" (EvidenceId of we-perception, checked there).
    #[test]
    fn id_tags_cover_every_entity_id() {
        use crate::keys::*;
        let texts = [
            PersonId(0xa1).to_string(),
            CreatureId(0xa1).to_string(),
            ItemId(0xa1).to_string(),
            PlaceId(0xa1).to_string(),
            SceneId(0xa1).to_string(),
            ProcessId(0xa1).to_string(),
            GroupId(0xa1).to_string(),
            PlanetId(0xa1).to_string(),
            WoundId(0xa1).to_string(),
            DoorId(0xa1).to_string(),
            SideId(0xa1).to_string(),
            ZoneId(0xa1).to_string(),
            ExitId(0xa1).to_string(),
            UnitId(0xa1).to_string(),
            OrderId(0xa1).to_string(),
            ObligationId(0xa1).to_string(),
            TraceId(0xa1).to_string(),
        ];
        for t in &texts {
            assert!(has_id_text(t), "{t}");
            assert_eq!(redact_ids(&format!("saw.{t}, then left")), "saw.?, then left", "{t}");
        }
        let mut want: Vec<&str> = texts.iter().map(|t| t.split_once('_').unwrap().0).collect();
        want.push("ev");
        want.sort_unstable();
        let mut have = ID_TAGS.to_vec();
        have.sort_unstable();
        assert_eq!(have, want);
    }

    #[test]
    fn intent_id_text_redacted() {
        let o = sample_obs();
        let p = we_core::id::PersonId(5).to_string();
        let say = Intent { speech: Some(Speech { act: SpeechAct::Call, text: Some(SpeechText(format!("hey {p}"))), volume: Volume::Normal, to: None, lang: None, about: None }), ..Intent::wait() };
        assert_eq!(say.id_leaks().len(), 1);
        assert!(check_intent(&say, &o).contains(&IntentIssue::IdText));
        let (n, _) = normalize_intent(&say, &o);
        assert_eq!(n.speech.unwrap().text.unwrap().0, "hey ?");
    }

    #[test]
    fn intent_checks() {
        let o = sample_obs();
        assert!(check_intent(&Intent::pick(MoveId(1)), &o).is_empty());
        assert_eq!(check_intent(&Intent::pick(MoveId(5)), &o), vec![IntentIssue::NoMove]);
        let stale = Intent { tick: Some(6), ..Intent::wait() };
        assert_eq!(check_intent(&stale, &o), vec![IntentIssue::Stale]);
        let shout = Intent { speech: Some(Speech { act: SpeechAct::Call, text: None, volume: Volume::Shout, to: Some(SpeechTo::One(EntityRef::Known(Handle(44)))), lang: None, about: None }), ..Intent::wait() };
        let is = check_intent(&shout, &o);
        assert!(is.contains(&IntentIssue::NoBreathForShout) && is.contains(&IntentIssue::AddresseeUnknown), "{is:?}");
        let long = Intent { speech: Some(Speech { act: SpeechAct::Statement, text: Some(SpeechText("one two three four five six seven".into())), volume: Volume::Normal, to: None, lang: None, about: None }), ..Intent::wait() };
        assert_eq!(check_intent(&long, &o), vec![IntentIssue::SpeechTooLong]);
        let (n, _) = normalize_intent(&long, &o);
        let cut = n.speech.unwrap().text.unwrap();
        assert_eq!(cut.0, "one two three four");
        assert!(cut.syllables() <= 6);
        let mut roles = BTreeMap::new();
        roles.insert(Role::Patient, EntityRef::Thing(Handle(77)));
        let free = Intent { choice: Choice::Free(Frame { class: ClassId::new("cut").unwrap(), roles, amount: None }), ..Intent::wait() };
        assert_eq!(check_intent(&free, &o), vec![IntentIssue::RoleNotPerceived]);
        let (n, _) = normalize_intent(&free, &o);
        assert_eq!(n.choice, Choice::Wait);
        let mut d = DeferAll;
        assert_eq!(d.decide(&o), Decision::Defer);
    }
}
