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
use we_core::units::Money;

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
            EntityRef::Known(h)
            | EntityRef::Stranger(h)
            | EntityRef::Thing(h)
            | EntityRef::Place(h) => Some(h),
        }
    }
    pub fn is_person_like(self) -> bool {
        matches!(
            self,
            EntityRef::Me | EntityRef::Known(_) | EntityRef::Stranger(_)
        )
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
    /// Calendar day of the planet's year if the person keeps a calendar (a long year can pass 65535 days).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub day_of_year: Option<u32>,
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
    /// \[NEW\] What he sees and feels of its matter.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub signs: Vec<VisibleSign>,
    /// \[NEW\] How strongly it smells to him.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub smell: Option<Band4>,
}

/// \[NEW\] Whose store of food a person looks into.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StoreOf {
    /// That of his own household.
    Home,
    /// The stall of the market.
    Market,
}

/// \[NEW\] Food of one spec in a store that the person can take from or buy from. Weight and price are what a scale and
/// a seller tell him.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoreView {
    pub thing: Handle,
    pub whose: StoreOf,
    pub spec: SpecKey,
    pub grams: u32,
    /// Of one kg.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price: Option<Money>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub signs: Vec<VisibleSign>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub smell: Option<Band4>,
}

/// \[NEW\] What a person is told about himself or his country (never an id).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NewsKind {
    WorkLate {
        minutes: u32,
    },
    WorkAbsent {
        minutes: u32,
    },
    /// The whole fine, minor units; the part he could not pay follows as WorkOwed.
    WorkFined {
        amount: i64,
    },
    WorkOwed {
        amount: i64,
    },
    WorkWarned {
        strikes: u16,
    },
    WorkFired,
    Arrested {
        offence: crate::effect::OffenceKind,
    },
    Sentenced {
        sentence: SentenceKind,
    },
    Released,
    WarDeclared,
    WarEnded,
    Drafted,
    Enlisted {
        rank: ServiceRank,
    },
    /// \[NEW\] A hazard he saw or heard of. `key` = "hazard.<kind>", as in his knowledge.
    Hazard {
        key: TopicKey,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        strength: Option<Band3>,
        /// true = by his own senses, false = he was told.
        seen: bool,
    },
    /// \[NEW\] He got out of a burning building into the open.
    OutOfFire,
    /// \[NEW\] His home is lost. `cause` = "hazard.<cause>".
    HomeLost {
        cause: TopicKey,
    },
    /// \[NEW\] He was senseless for so long.
    Fainted {
        minutes: u32,
    },
    /// \[NEW\] Somebody he noticed came to where he is.
    Came {
        who: EntityRef,
    },
    /// \[NEW\] Somebody he had noticed went from where he is.
    Left {
        who: EntityRef,
    },
}

/// \[NEW\] One piece of news and how old it is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewsItem {
    /// Whole local days between the event and this look; 0 = today.
    pub days_ago: u32,
    pub what: NewsKind,
}

/// \[NEW\] The custody that holds the person, as he knows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CustodyView {
    /// Of the open cases that hold him; empty = he is held without a case (he gave himself up).
    pub offences: Vec<crate::effect::OffenceKind>,
    /// Gravest sentence passed; None = the court has not sat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sentence: Option<SentenceKind>,
    /// Local days to the release; None = no day is set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub days_left: Option<u32>,
}

/// \[NEW\] The levy the person serves in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceView {
    /// None = drafted, not in a squad yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rank: Option<ServiceRank>,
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
    /// \[NEW\] He is held by the law or gave himself up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custody: Option<CustodyView>,
    /// \[NEW\] He is drafted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service: Option<ServiceView>,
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
    /// \[NEW\] The gesture he is seen to make.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gesture: Option<GestureKind>,
}

/// A language as the hearer can tell it.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LangView {
    /// A language the hearer speaks (index into the hearer's own languages).
    Spoken(u8),
    Foreign,
}

/// Something heard, or words taken in by another sense (`channel`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeardItem {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<EntityRef>,
    pub level: HearLevel,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub act: Option<SpeechAct>,
    /// Only at Words level.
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
    /// Whole minutes since it sounded; None = within this minute.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ago_min: Option<u32>,
    /// The sense the words came by, when it was not hearing; None = sound.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<crate::scales::Channel>,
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

/// \[NEW\] What the person did, how often, while he lived by habit.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LivedAct {
    pub verb: VerbKey,
    pub times: u32,
}

/// \[NEW\] Short account of time the person lived without a decision of his controller: by habit (a deferral, the
/// autopilot) or asleep.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LivedView {
    /// How long, up to now.
    pub took: CostClass,
    /// How much of it he slept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slept: Option<CostClass>,
    /// Change of the coins in his purse over that time.
    pub coins: i64,
    /// What he did by habit, by verb.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub acts: Vec<LivedAct>,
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
    /// \[NEW\] The state he lives in is at war.
    #[serde(default, skip_serializing_if = "crate::validate::is_false")]
    pub at_war: bool,
    /// \[NEW\] What he was told about himself or his country and has not been shown yet.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub news: Vec<NewsItem>,
    /// \[NEW\] What he lived without a decision of his controller.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lived: Option<LivedView>,
    /// \[NEW\] The food he can take or buy where he is.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stores: Vec<StoreView>,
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
        if self.numeric.is_some() {
            ObservationDetail::Numeric
        } else {
            ObservationDetail::Coarse
        }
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
        let mut out: Vec<ObservationLeak> = self
            .id_leaks()
            .into_iter()
            .map(|l| ObservationLeak {
                code: LeakCode::WorldId,
                path: l.path,
            })
            .collect();
        if let Some(n) = &self.numeric {
            if allowed == ObservationDetail::Coarse {
                out.push(ObservationLeak {
                    code: LeakCode::EngineNumber,
                    path: "numeric".into(),
                });
            }
            for (k, x) in &n.values {
                if !x.is_finite() {
                    out.push(ObservationLeak {
                        code: LeakCode::NumberGap,
                        path: format!("numeric.values.{k}"),
                    });
                }
            }
        }
        for (i, h) in self.heard.iter().enumerate() {
            if h.text.is_some() && h.level < HearLevel::Words {
                out.push(ObservationLeak {
                    code: LeakCode::TextUnheard,
                    path: format!("heard[{i}].text"),
                });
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
        s.extend(self.stores.iter().map(|x| EntityRef::Thing(x.thing)));
        s.extend(self.pending.iter().map(|p| p.from));
        s.extend(self.menu.iter().filter_map(|m| m.target));
        s
    }
    pub fn menu_item(&self, id: MoveId) -> Option<&MenuItem> {
        self.menu.iter().find(|m| m.id == id)
    }
}

/// The unit of a quantity.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AmountUnit {
    Gram,
    Millilitre,
    Permille,
    Count,
}

/// A quantity in a free frame: 0.2 kg is `{n: 200, unit: gram}`, half is `{n: 500, unit: permille}`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Quantity {
    pub n: u32,
    pub unit: AmountUnit,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub good: Option<GoodId>,
}

impl Quantity {
    /// Mass, kg; water-like: 1 ml = 1 g. None = the unit is no mass.
    pub fn kg(&self) -> Option<f64> {
        matches!(self.unit, AmountUnit::Gram | AmountUnit::Millilitre)
            .then(|| f64::from(self.n) / 1000.0)
    }
    /// 0..=1. None = another unit, or more than 1000.
    pub fn share(&self) -> Option<f64> {
        (self.unit == AmountUnit::Permille && self.n <= 1000).then(|| f64::from(self.n) / 1000.0)
    }
    /// None = another unit, or 0.
    pub fn count(&self) -> Option<u32> {
        (self.unit == AmountUnit::Count && self.n > 0).then_some(self.n)
    }
}

/// A free action frame (s11): class + thematic roles over perceived entities.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Frame {
    pub class: ClassId,
    pub roles: BTreeMap<Role, EntityRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub amount: Option<Quantity>,
    /// \[NEW\] What it is about: the name of a skill (teach, learn, practice), the class id of the promised deed,
    /// else free words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    /// \[NEW\] Term in local days from now, >= 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due_days: Option<u32>,
}

/// Who speech is for.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpeechTo {
    One(EntityRef),
    Group(AddresseeGroup),
}

/// What words mean beyond their act. The text is opaque: without this nobody can act on it or doubt it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum SpeechContent {
    /// What an order, a request or a plea asks the hearer to do. 'Me' as target is the speaker.
    Ask {
        verb: VerbKey,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<EntityRef>,
    },
    /// A fact the speaker remembers (by the key his observation shows), told with this value.
    Claim { key: TopicKey, value: FactValue },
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
    /// \[NEW\] What the words mean beyond their act.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<SpeechContent>,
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
        Intent {
            choice: Choice::Wait,
            speech: None,
            gesture: None,
            manner: None,
            toward: None,
            tick: None,
        }
    }
    pub fn pick(id: MoveId) -> Intent {
        Intent {
            choice: Choice::Move(id),
            ..Intent::wait()
        }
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
    /// \[NEW\] A manner with a choice that takes none; normalisation drops it.
    MannerUnused,
    /// \[NEW\] A facing outside a scene, or toward no person; normalisation drops it.
    TowardUnused,
    /// \[NEW\] A language of the words that nothing reads; normalisation drops it.
    LangUnused,
    /// \[NEW\] A subject of the words that nothing reads; normalisation drops it.
    AboutUnused,
    /// \[NEW\] A content that does not fit its words; normalisation drops it, the words are still said.
    ContentUnused,
}

impl IntentIssue {
    /// \[NEW\] The issue turns the choice into Wait.
    pub fn blocks(self) -> bool {
        matches!(
            self,
            IntentIssue::NoMove
                | IntentIssue::VerbNotOffered
                | IntentIssue::RoleNotPerceived
                | IntentIssue::TargetKindWrong
                | IntentIssue::Stale
        )
    }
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
                let wrong = (place_role && !matches!(r, EntityRef::Place(_) | EntityRef::Thing(_)))
                    || (*role == Role::Recipient && !r.is_person_like());
                if wrong || !role.takes_entity() {
                    out.insert(IntentIssue::TargetKindWrong);
                }
            }
        }
        Choice::Wait | Choice::Continue => {}
    }
    if intent.manner.is_some() && !matches!(intent.choice, Choice::Free(_)) {
        out.insert(IntentIssue::MannerUnused);
    }
    if let Some(t) = intent.toward {
        if !seen.contains(&t) {
            out.insert(IntentIssue::TargetNotOffered);
        } else if obs.tick.mode == TickMode::Daily
            || !matches!(t, EntityRef::Known(_) | EntityRef::Stranger(_))
        {
            // outside a scene nobody has a facing
            out.insert(IntentIssue::TowardUnused);
        }
    }
    if let Some(g) = &intent.gesture {
        if g.toward.is_some_and(|t| !seen.contains(&t)) {
            out.insert(IntentIssue::TargetNotOffered);
        }
    }
    if let Some(s) = &intent.speech {
        if s.volume == Volume::Shout && obs.me.breath.max_volume().is_none_or(|v| v < Volume::Shout)
        {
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
        if s.lang.is_some() {
            out.insert(IntentIssue::LangUnused);
        }
        if s.about.is_some() {
            out.insert(IntentIssue::AboutUnused);
        }
        let fits = match &s.content {
            None => true,
            Some(SpeechContent::Ask { target, .. }) => {
                matches!(
                    s.act,
                    SpeechAct::Order | SpeechAct::Request | SpeechAct::Plea
                ) && target.is_none_or(|t| t == EntityRef::Me || seen.contains(&t))
            }
            Some(SpeechContent::Claim { key, value }) => {
                matches!(
                    value,
                    FactValue::Flag(_) | FactValue::Count(_) | FactValue::Text(_)
                ) && obs.knowledge.facts.iter().any(|f| f.key == *key)
            }
        };
        if !fits {
            out.insert(IntentIssue::ContentUnused);
        }
    }
    out.into_iter().collect()
}

/// \[NEW\] Normalise an intent: an illegal choice becomes Wait; overlong speech is cut to the syllable
/// budget (whole words); a disallowed volume drops to the loudest allowed; what nothing reads is taken out.
/// Returns the issues found.
pub fn normalize_intent(intent: &Intent, obs: &Observation) -> (Intent, Vec<IntentIssue>) {
    let issues = check_intent(intent, obs);
    let mut n = intent.clone();
    if issues.iter().any(|i| i.blocks()) {
        n.choice = Choice::Wait;
    }
    if issues.contains(&IntentIssue::MannerUnused) {
        n.manner = None;
    }
    if issues.contains(&IntentIssue::TowardUnused) {
        n.toward = None;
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
        if issues.contains(&IntentIssue::LangUnused) {
            s.lang = None;
        }
        if issues.contains(&IntentIssue::AboutUnused) {
            s.about = None;
        }
        if issues.contains(&IntentIssue::ContentUnused) {
            s.content = None;
        }
        if issues.contains(&IntentIssue::IdText) {
            if let Some(t) = &mut s.text {
                t.0 = redact_ids(&t.0);
            }
        }
        if issues.contains(&IntentIssue::NoBreathForShout)
            || issues.contains(&IntentIssue::VolumeNotAllowed)
        {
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
                s.text = if kept.is_empty() {
                    None
                } else {
                    Some(SpeechText(kept.join(" ")))
                };
            }
        }
    }
    (n, issues)
}

/// Tags of the text form of world ids ('define_id!': "<tag>_<16 hex>"): every entity id of we-core,
/// this crate and we-perception ("ev"). Kinds (language "lg", species "sp", the named ids of
/// we-checks) are no entities of the world and are not listed.
pub const ID_TAGS: &[&str] = &[
    "p", "c", "t", "a", "sc", "pr", "g", "w", "wd", "dr", "sd", "zn", "ex", "un", "od", "ob", "tr",
    "ev",
];

fn is_id_token(tok: &str) -> bool {
    if let Some((tag, rest)) = tok.split_once('_') {
        if ID_TAGS.contains(&tag)
            && rest.len() == 16
            && rest
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return true;
        }
        // SiteId: "s_<cell>_<nth>".
        if tag == "s" {
            if let Some((a, b)) = rest.split_once('_') {
                return !a.is_empty()
                    && !b.is_empty()
                    && a.bytes().all(|c| c.is_ascii_digit())
                    && b.bytes().all(|c| c.is_ascii_digit());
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
                out.push(IdLeak {
                    path: path.to_string(),
                    text: s[st..en].to_string(),
                });
            }
        }
        Value::Array(a) => {
            for (i, x) in a.iter().enumerate() {
                walk_leaks(x, &format!("{path}[{i}]"), out);
            }
        }
        Value::Object(m) => {
            for (k, x) in m {
                let p = if path.is_empty() {
                    k.clone()
                } else {
                    format!("{path}.{k}")
                };
                for (st, en) in id_spans(k) {
                    out.push(IdLeak {
                        path: format!("{p}.$key"),
                        text: k[st..en].to_string(),
                    });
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
pub(crate) mod tests;
