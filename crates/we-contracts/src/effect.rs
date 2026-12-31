//! The typed effects (ARCHITECTURE.md 8.3, s01 3.17): a closed enum, one variant per store operation.
//! Action families, the fight resolver and scene systems return 'Vec<Effect>'; the world routes each
//! variant to the crate that owns the store, in order, inside one transaction per action or moment.
//! Money and goods are double-entry: every transfer has a from and a to party, so the sum of all
//! flows is zero by construction ('net_flows').

use crate::actions::EntityId;
use crate::error::ContractError;
use crate::keys::*;
use crate::lump::Sink;
use crate::makeup;
use crate::scales::*;
use crate::simple::SimpleValue;
use crate::validate::{Errs, Record};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_core::error::InvalidReason;
use we_core::geo::Xy;
use we_core::time::{Instant, Span};
use we_core::units::{Money, Permille};

/// A party of a transfer.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Party {
    Person(PersonId),
    /// A household or other group purse.
    Group(GroupId),
    /// A state treasury.
    Polity(PolityId),
    /// Goods lying at a place (store room, field, market stall).
    Place(PlaceId),
    /// Outside the modelled economy: nature (foraging, rain), consumption, spoilage.
    World,
}

/// \[NEW\] Where food is.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FoodAt {
    /// In the larder of this party; the world has none.
    Of(Party),
    /// On the stall of this site.
    Market(SiteId),
    /// Out of the lots: `Grown` is only a source, every other sink only an end.
    Out(Sink),
}

/// Where somebody moves to.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Location {
    pub place: PlaceId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pos: Option<Xy>,
}

/// A fact learned.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FactRef {
    pub fact: FactId,
    pub value: SimpleValue,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<MemoryTopic>,
}

/// How a fact was learned.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KnowSource {
    pub kind: MemorySource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<ActorId>,
}

/// A new thing to make.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThingSpec {
    pub spec: SpecKey,
    pub kind: ItemKind,
    pub mass_kg: f64,
    /// Items consumed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub from: Vec<ItemId>,
    #[serde(default, skip_serializing_if = "crate::validate::is_default")]
    pub state: ItemState,
}

/// A wound to inflict.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WoundSpec {
    /// The id the wound already has at its source (a fight: the id on the fighter's sheet), so that a later
    /// effect of the same batch, such as `Effect::Aid`, names the same wound. None = the world's body gives
    /// it a free one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<WoundId>,
    pub part: Option<BodyPart>,
    pub kind: WoundKind,
    pub severity: u8,
    pub bleed_ml_min: f64,
    #[serde(default, skip_serializing_if = "crate::validate::is_false")]
    pub dirty_water: bool,
}

scale!(
    /// Kinds of traces left at places (s11).
    TraceKind { Footprint => "footprint", Stain => "stain", Ash => "ash", Shavings => "shavings", Debris => "debris", Dug => "dug", Hole => "hole", Planted => "planted", Smell => "smell", Blood => "blood", Other => "other" });
scale!(
    /// Offence kinds produced by social qualification (law OFFENCES; families add more).
    OffenceKind { Stole => "stole", Arson => "arson", Struck => "struck", Insulted => "insulted", Damaged => "damaged", Tortured => "tortured", Confined => "confined", Killed => "killed", Trespassed => "trespassed", Lied => "lied", Wounded => "wounded", Abducted => "abducted", Robbed => "robbed", Disobeyed => "disobeyed" });
scale!(
    /// Text operations.
    TextOp { Read => "read", Write => "write" });
scale!(
    /// \[NEW\] The crate that applies an effect (routing of 'we_sim::apply_effects').
    StoreOwner { Body => "body", Mind => "mind", Perception => "perception", Space => "space", Society => "society", Acts => "acts", Clock => "clock" });

/// A long action operation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProcessOp {
    Start {
        id: ProcessId,
        actor: ActorId,
        class: ClassId,
        until: Instant,
    },
    Progress {
        id: ProcessId,
        done: Permille,
    },
    Interrupt {
        id: ProcessId,
        why: crate::actions::CodeKey,
    },
    Finish {
        id: ProcessId,
    },
}

impl ProcessOp {
    pub fn id(&self) -> ProcessId {
        match self {
            ProcessOp::Start { id, .. }
            | ProcessOp::Progress { id, .. }
            | ProcessOp::Interrupt { id, .. }
            | ProcessOp::Finish { id } => *id,
        }
    }
}

/// What a signal shows.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Signature {
    pub gesture: GestureKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<ActorId>,
}

/// An obligation operation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObligationOp {
    Create {
        id: ObligationId,
        debtor: Party,
        creditor: Party,
        amount: Money,
        due: Option<Instant>,
    },
    Close {
        id: ObligationId,
    },
}

/// \[NEW\] What a theft or a robbery took.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Taken {
    Item(ItemId),
    Good { good: GoodId, count: i32 },
    /// So many grams of food out of a larder.
    Food { spec: SpecKey, grams: u32 },
    Money(Money),
}

/// One store operation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Effect {
    /// A need served (requests/we-mind.md 2). Units of `delta` by need: Hunger = kcal eaten,
    /// Thirst = ml drunk (the least taken: a thirsty body drinks to satiety, we-body
    /// `Reserves::drink_to_satiety_ml`), Sleep = minutes slept, Fatigue = MET-minutes x 10 of the
    /// act (`met10 * minutes`); Hygiene and Social only mark the time (delta unused); Warmth and
    /// Bladder are routed to the body unchanged.
    Need {
        who: PersonId,
        need: NeedKey,
        delta: i32,
    },
    Mood {
        who: PersonId,
        axis: MoodAxis,
        delta: i16,
    },
    /// Mark a skill as used (growth happens in the mind crate).
    Skill {
        who: PersonId,
        skill: SkillId,
        mark: bool,
    },
    Money {
        from: Party,
        to: Party,
        amount: Money,
    },
    Thing {
        from: Party,
        to: Party,
        good: GoodId,
        count: i32,
    },
    /// \[NEW\] Food goes by weight from one place to another; `Thing` never carries food.
    Food {
        from: FoodAt,
        to: FoodAt,
        spec: SpecKey,
        grams: u32,
    },
    /// \[NEW\] Heats food of a larder, that of `by`, in a medium of makeup.json for so many seconds. What becomes of it
    /// is worked out by the laws.
    Cook {
        who: PersonId,
        by: Party,
        spec: SpecKey,
        grams: u32,
        way: String,
        seconds: u32,
    },
    Tie {
        a: PersonId,
        b: PersonId,
        scale: TieScale,
        delta: i8,
    },
    Wound {
        who: ActorId,
        wound: WoundSpec,
    },
    /// First aid to a wound. `degree` = the degree of the helper's check (`Success` for an aid without a
    /// check), so that the world body applies the same factor as the fight sheet.
    Aid {
        who: ActorId,
        wound: WoundId,
        kind: AidKind,
        degree: Degree,
    },
    Learn {
        who: PersonId,
        fact: FactRef,
        source: KnowSource,
    },
    /// Acquaintance.
    Known {
        who: PersonId,
        whom: PersonId,
    },
    ItemState {
        item: ItemId,
        from: Option<ItemState>,
        to: ItemState,
    },
    ItemMoved {
        item: ItemId,
        to: crate::items::ItemAt,
    },
    /// Sets `Item.hidden` (an item tucked away where it lies; requests/we-sim.md 24).
    ItemHidden {
        item: ItemId,
        hidden: bool,
    },
    /// \[NEW\] Sets `Item.owner` (None = nobody's): a gift, a sale, a claim, an abandonment
    /// (requests/we-acts-social.md 3 "Owner"). The goods side of a trade stays `Thing`/`Money`.
    ItemOwner {
        item: ItemId,
        to: Option<ActorId>,
    },
    ItemMade {
        spec: ThingSpec,
        by: ActorId,
        at: PlaceId,
    },
    /// With a `Time` effect of the same person in the batch it is a walk: he sets out when the act began and
    /// arrives at the instant of the batch. Without it, a change of place at that one instant.
    Move {
        who: ActorId,
        to: Location,
    },
    Transit {
        who: ActorId,
        transit: crate::space::Transit,
    },
    Posture {
        who: ActorId,
        to: Posture,
    },
    Door {
        door: DoorId,
        to: DoorState,
    },
    Grab {
        who: ActorId,
        target: ActorId,
        on: bool,
    },
    /// Hidden from one observer, or from everyone (None).
    Hidden {
        who: ActorId,
        from: Option<ActorId>,
        hidden: bool,
    },
    /// `claim` = what the listener was told; the speaker remembers another value.
    Lie {
        speaker: ActorId,
        listener: ActorId,
        believed: bool,
        claim: FactRef,
    },
    Intox {
        who: ActorId,
        ethanol_g: f64,
    },
    /// Pharmacological dose into the body (`Body::dose`), in mg of `substance` of the substance table.
    Dose {
        who: ActorId,
        substance: String,
        mg: f64,
    },
    /// Antidote block share for a substance already taken (`Body::antidote`), 0..=1.
    Antidote {
        who: ActorId,
        substance: String,
        block: f64,
    },
    /// Use up an item (or `kg` kg of it): a whole item is removed, a part lowers its mass and the item
    /// is removed when nothing meaningful remains. Stock-tracked gear counters of its holder go down too.
    ConsumeItem {
        item: ItemId,
        kg: Option<f64>,
    },
    Signal {
        from: ActorId,
        signature: Signature,
    },
    Text {
        who: ActorId,
        item: ItemId,
        op: TextOp,
    },
    Obligation {
        op: ObligationOp,
    },
    Surrender {
        who: ActorId,
        to: ActorId,
    },
    Forced {
        who: ActorId,
        cause: ForcedCause,
    },
    PlaceState {
        place: PlaceId,
        from: Option<StateKey>,
        to: StateKey,
    },
    /// \[NEW\] An open state key of any entity the act pipeline sees (`EntityFacts.state`):
    /// "tied", "lit", "dug", ... (requests/we-acts.md 2). `from` = the state the act expects (checked in
    /// batch order like `PlaceState`); an item's closed `ItemState` scale stays `ItemState`, and a
    /// place's state stays `PlaceState`. How an item is joined holds next to its state and is not kept as
    /// one: "worn" / "off" move it into and out of the `Worn` slot of its holder, "attached" / "detached"
    /// set and clear `WorldState::attached` (we-sim), "locked" / "unlocked" on an item set and clear
    /// `WorldState::locked`. "dull" = the edge is lost, until the thing is whetted again.
    EntityState {
        entity: EntityId,
        from: Option<StateKey>,
        to: StateKey,
    },
    /// `kind` is the coarse class; `key` the exact family trace key perception renders (a core trace:
    /// `TraceKey::from(kind)`); `channel` the sense that finds it, from the row of the family's own trace
    /// table (s12 `TraceDef.sense`). The coarse kind does not tell the channel: the blood of a kill is
    /// smelled (s12 land), blood in the kitchen is seen (s12 food).
    Trace {
        place: PlaceId,
        kind: TraceKind,
        key: TraceKey,
        channel: Channel,
        by: ActorId,
        life: Span,
    },
    /// An offence comes BEFORE the other effects of the same act, in the same batch or in an earlier one at
    /// the same instant: at that moment the thing still belongs to the victim, and a wound that follows finds
    /// its offence. `taken` is empty where nothing was taken.
    Offence {
        kind: OffenceKind,
        actor: PersonId,
        victim: Option<PersonId>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        taken: Vec<Taken>,
    },
    Process {
        op: ProcessOp,
    },
    /// Time spent by an actor.
    Time {
        who: ActorId,
        spent: Span,
    },
}

impl Effect {
    /// The crate whose store this effect changes.
    pub fn owner(&self) -> StoreOwner {
        match self {
            Effect::Need { .. }
            | Effect::Wound { .. }
            | Effect::Aid { .. }
            | Effect::Intox { .. }
            | Effect::Dose { .. }
            | Effect::Antidote { .. }
            | Effect::Posture { .. }
            | Effect::Forced { .. } => StoreOwner::Body,
            Effect::Mood { .. }
            | Effect::Skill { .. }
            | Effect::Money { .. }
            | Effect::Thing { .. }
            | Effect::Food { .. }
            | Effect::Cook { .. }
            | Effect::Tie { .. }
            | Effect::Obligation { .. } => StoreOwner::Mind,
            Effect::Learn { .. }
            | Effect::Known { .. }
            | Effect::Lie { .. }
            | Effect::Hidden { .. }
            | Effect::Signal { .. }
            | Effect::Text { .. } => StoreOwner::Perception,
            Effect::ItemState { .. }
            | Effect::ItemMoved { .. }
            | Effect::ItemHidden { .. }
            | Effect::ItemOwner { .. }
            | Effect::ItemMade { .. }
            | Effect::ConsumeItem { .. }
            | Effect::Move { .. }
            | Effect::Transit { .. }
            | Effect::Door { .. }
            | Effect::Grab { .. } => StoreOwner::Space,
            Effect::Surrender { .. } | Effect::Offence { .. } => StoreOwner::Society,
            Effect::PlaceState { .. }
            | Effect::EntityState { .. }
            | Effect::Trace { .. }
            | Effect::Process { .. } => StoreOwner::Acts,
            Effect::Time { .. } => StoreOwner::Clock,
        }
    }
    /// Variant name (stable, snake_case).
    pub fn kind(&self) -> &'static str {
        match self {
            Effect::Need { .. } => "need",
            Effect::Mood { .. } => "mood",
            Effect::Skill { .. } => "skill",
            Effect::Money { .. } => "money",
            Effect::Thing { .. } => "thing",
            Effect::Food { .. } => "food",
            Effect::Cook { .. } => "cook",
            Effect::Tie { .. } => "tie",
            Effect::Wound { .. } => "wound",
            Effect::Aid { .. } => "aid",
            Effect::Learn { .. } => "learn",
            Effect::Known { .. } => "known",
            Effect::ItemState { .. } => "item_state",
            Effect::ItemMoved { .. } => "item_moved",
            Effect::ItemHidden { .. } => "item_hidden",
            Effect::ItemOwner { .. } => "item_owner",
            Effect::ItemMade { .. } => "item_made",
            Effect::Move { .. } => "move",
            Effect::Transit { .. } => "transit",
            Effect::Posture { .. } => "posture",
            Effect::Door { .. } => "door",
            Effect::Grab { .. } => "grab",
            Effect::Hidden { .. } => "hidden",
            Effect::Lie { .. } => "lie",
            Effect::Intox { .. } => "intox",
            Effect::Dose { .. } => "dose",
            Effect::Antidote { .. } => "antidote",
            Effect::ConsumeItem { .. } => "consume_item",
            Effect::Signal { .. } => "signal",
            Effect::Text { .. } => "text",
            Effect::Obligation { .. } => "obligation",
            Effect::Surrender { .. } => "surrender",
            Effect::Forced { .. } => "forced",
            Effect::PlaceState { .. } => "place_state",
            Effect::EntityState { .. } => "entity_state",
            Effect::Trace { .. } => "trace",
            Effect::Offence { .. } => "offence",
            Effect::Process { .. } => "process",
            Effect::Time { .. } => "time",
        }
    }
}

impl Record for Effect {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        match self {
            Effect::Money { from, to, amount } => {
                e.rule(from == to, "effect.money.to", "a transfer to oneself");
                if amount.0 <= 0 {
                    e.bad("effect.money.amount", InvalidReason::Negative);
                }
            }
            Effect::Thing {
                from,
                to,
                good,
                count,
            } => {
                e.rule(from == to, "effect.thing.to", "a transfer to oneself");
                if *count <= 0 {
                    e.bad("effect.thing.count", InvalidReason::Negative);
                }
                e.rule(
                    makeup::is_food(good.as_str()),
                    "effect.thing.good",
                    "food goes by weight",
                );
            }
            Effect::Food {
                from, to, grams, ..
            } => {
                e.rule(from == to, "effect.food.to", "a transfer to oneself");
                e.rule(
                    match from {
                        FoodAt::Of(party) => *party == Party::World,
                        FoodAt::Market(_) => false,
                        FoodAt::Out(sink) => *sink != Sink::Grown,
                    },
                    "effect.food.from",
                    "food comes from a larder, a market or the fields",
                );
                e.rule(
                    match to {
                        FoodAt::Of(party) => *party == Party::World,
                        FoodAt::Market(_) => false,
                        FoodAt::Out(sink) => *sink == Sink::Grown,
                    },
                    "effect.food.to",
                    "food goes to a larder, a market or out of the world of lots",
                );
                e.rule(*grams == 0, "effect.food.grams", "no food");
            }
            Effect::Cook { by, grams, way, .. } => {
                e.rule(
                    *by == Party::World,
                    "effect.cook.by",
                    "the world has no larder",
                );
                e.rule(*grams == 0, "effect.cook.grams", "no food");
                e.non_empty("effect.cook.way", way);
            }
            Effect::Tie { a, b, .. } => e.rule(a == b, "effect.tie.b", "a tie to oneself"),
            Effect::Known { who, whom } => {
                e.rule(who == whom, "effect.known.whom", "knows oneself")
            }
            Effect::Grab { who, target, .. } => {
                e.rule(who == target, "effect.grab.target", "grabs oneself")
            }
            Effect::Lie {
                speaker,
                listener,
                claim,
                ..
            } => {
                e.rule(
                    speaker == listener,
                    "effect.lie.listener",
                    "lies to oneself",
                );
                e.rule(
                    !claim.value.is_simple(),
                    "effect.lie.claim",
                    "simple data only",
                );
            }
            Effect::Surrender { who, to } => {
                e.rule(who == to, "effect.surrender.to", "surrenders to oneself")
            }
            Effect::Offence {
                actor,
                victim,
                taken,
                ..
            } => {
                e.rule(
                    *victim == Some(*actor),
                    "effect.offence.victim",
                    "an offence against oneself",
                );
                let nothing = |t: &Taken| match t {
                    Taken::Item(_) => false,
                    Taken::Good { count, .. } => *count <= 0,
                    Taken::Food { grams, .. } => *grams == 0,
                    Taken::Money(m) => m.0 <= 0,
                };
                e.rule(
                    taken.iter().any(nothing),
                    "effect.offence.taken",
                    "a taken amount is positive",
                );
            }
            Effect::Wound { wound, .. } => {
                e.rule(
                    wound.severity > crate::body::SEVERITY_MAX,
                    "effect.wound.severity",
                    "0..=5",
                );
                e.nonneg("effect.wound.bleed_ml_min", wound.bleed_ml_min);
            }
            Effect::Intox { ethanol_g, .. } => e.nonneg("effect.intox.ethanol_g", *ethanol_g),
            Effect::Dose { substance, mg, .. } => {
                e.nonneg("effect.dose.mg", *mg);
                e.rule(
                    substance.trim().is_empty(),
                    "effect.dose.substance",
                    "empty substance",
                );
            }
            Effect::Antidote { block, .. } => e.rule(
                !(0.0..=1.0).contains(block),
                "effect.antidote.block",
                "0..=1",
            ),
            Effect::ConsumeItem { kg, .. } => {
                if let Some(kg) = kg {
                    e.nonneg("effect.consume_item.kg", *kg);
                }
            }
            Effect::ItemMade { spec, .. } => e.positive("effect.item_made.mass_kg", spec.mass_kg),
            Effect::Learn { fact, source, who } => {
                e.rule(
                    !fact.value.is_simple(),
                    "effect.learn.value",
                    "simple data only",
                );
                e.rule(
                    matches!(source.kind, MemorySource::Heard | MemorySource::Lie)
                        && source.from.is_none(),
                    "effect.learn.source",
                    "heard needs a teller",
                );
                e.rule(
                    source.from == Some(ActorId::Person(*who)),
                    "effect.learn.source",
                    "told by oneself",
                );
            }
            Effect::Trace { life, .. } => {
                e.rule(life.is_negative(), "effect.trace.life", "negative life")
            }
            Effect::Time { spent, .. } => {
                e.rule(spent.is_negative(), "effect.time.spent", "negative time")
            }
            Effect::Obligation {
                op:
                    ObligationOp::Create {
                        debtor,
                        creditor,
                        amount,
                        ..
                    },
            } => {
                e.rule(
                    debtor == creditor,
                    "effect.obligation.creditor",
                    "owes oneself",
                );
                if amount.0 <= 0 {
                    e.bad("effect.obligation.amount", InvalidReason::Negative);
                }
            }
            Effect::Process {
                op: ProcessOp::Progress { done, .. },
            } => e.rule(
                !(0..=1000).contains(&done.0),
                "effect.process.done",
                "0..=1000",
            ),
            Effect::EntityState { entity, .. } => e.rule(
                matches!(entity, EntityId::Place(_)),
                "effect.entity_state.entity",
                "a place state is PlaceState",
            ),
            _ => {}
        }
        e.finish()
    }
}

/// \[NEW\] Allocator of store ids handed to an effect lowering that creates obligations or processes
/// (requests/we-acts-social.md 3). `SeqIds` is the only implementer: the world has none yet, and
/// `we_acts::lower` allocates no ids. A world that calls such a lowering must first implement this over the
/// counters its stores already use; the ids of a separate `SeqIds` could collide with theirs.
pub trait IdSource {
    fn obligation(&mut self) -> ObligationId;
    fn process(&mut self) -> ProcessId;
    /// The open obligation a settlement closes (None = unknown; the caller keeps the settle row).
    fn open_obligation(&self, _debtor: Party, _creditor: Party) -> Option<ObligationId> {
        None
    }
}

/// \[NEW\] Deterministic sequential ids from a caller-chosen base (no hashing, no time).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeqIds {
    pub next_obligation: u64,
    pub next_process: u64,
    /// Open obligations known to the allocator: (debtor, creditor) -> ids, oldest first. Written as
    /// pairs: a tuple is not a JSON map key.
    #[serde(
        default,
        with = "crate::validate::pairs",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub open: BTreeMap<(Party, Party), Vec<ObligationId>>,
}

impl SeqIds {
    pub fn starting_at(obligation: u64, process: u64) -> SeqIds {
        SeqIds {
            next_obligation: obligation,
            next_process: process,
            open: BTreeMap::new(),
        }
    }
}

impl IdSource for SeqIds {
    fn obligation(&mut self) -> ObligationId {
        let id = ObligationId(self.next_obligation);
        self.next_obligation += 1;
        id
    }
    fn process(&mut self) -> ProcessId {
        let id = ProcessId(self.next_process);
        self.next_process += 1;
        id
    }
    fn open_obligation(&self, debtor: Party, creditor: Party) -> Option<ObligationId> {
        self.open
            .get(&(debtor, creditor))
            .and_then(|v| v.first().copied())
    }
}

/// Net money flow per party over a list of effects (double entry: the values sum to zero).
pub fn net_flows(effects: &[Effect]) -> BTreeMap<Party, Money> {
    let mut m: BTreeMap<Party, Money> = BTreeMap::new();
    for fx in effects {
        if let Effect::Money { from, to, amount } = fx {
            let f = m.entry(*from).or_default();
            *f = *f - *amount;
            let t = m.entry(*to).or_default();
            *t = *t + *amount;
        }
    }
    m
}

/// Net goods flow per (party, good).
pub fn net_goods(effects: &[Effect]) -> BTreeMap<(Party, GoodId), i64> {
    let mut m: BTreeMap<(Party, GoodId), i64> = BTreeMap::new();
    for fx in effects {
        if let Effect::Thing {
            from,
            to,
            good,
            count,
        } = fx
        {
            *m.entry((*from, good.clone())).or_default() -= i64::from(*count);
            *m.entry((*to, good.clone())).or_default() += i64::from(*count);
        }
    }
    m
}

/// Every invalid effect of a list, plus a conservation check of money and goods.
pub fn effects_errors(effects: &[Effect]) -> Vec<ContractError> {
    let mut out: Vec<ContractError> = effects.iter().flat_map(|e| e.errors()).collect();
    let total: i128 = net_flows(effects).values().map(|m| i128::from(m.0)).sum();
    if total != 0 {
        out.push(ContractError::rule("effects.money", "money not conserved"));
    }
    let mut by_good: BTreeMap<GoodId, i64> = BTreeMap::new();
    for ((_, g), n) in net_goods(effects) {
        *by_good.entry(g).or_default() += n;
    }
    if by_good.values().any(|n| *n != 0) {
        out.push(ContractError::rule("effects.things", "goods not conserved"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn double_entry() {
        let a = Party::Person(PersonId(1));
        let b = Party::Person(PersonId(2));
        let fx = vec![
            Effect::Money {
                from: a,
                to: b,
                amount: Money(30),
            },
            Effect::Money {
                from: b,
                to: Party::World,
                amount: Money(5),
            },
            Effect::Thing {
                from: b,
                to: a,
                good: GoodId::new("soap").unwrap(),
                count: 2,
            },
        ];
        assert!(effects_errors(&fx).is_empty());
        // Food is matter and goes by weight (`Effect::Food`), never by the piece.
        assert!(Effect::Thing {
            from: b,
            to: a,
            good: GoodId::new("bread").unwrap(),
            count: 2,
        }
        .check()
        .is_err());
        let f = net_flows(&fx);
        assert_eq!(f[&a], Money(-30));
        assert_eq!(f[&b], Money(25));
        assert_eq!(f[&Party::World], Money(5));
        assert!(Effect::Money {
            from: a,
            to: a,
            amount: Money(1)
        }
        .check()
        .is_err());
        assert!(Effect::Money {
            from: a,
            to: b,
            amount: Money(0)
        }
        .check()
        .is_err());
    }

    #[test]
    fn routing_and_serde() {
        let fx = Effect::Need {
            who: PersonId(1),
            need: NeedKey::Hunger,
            delta: -300,
        };
        assert_eq!(fx.owner(), StoreOwner::Body);
        assert_eq!(fx.kind(), "need");
        let j = serde_json::to_string(&fx).unwrap();
        assert_eq!(j, r#"{"need":{"who":1,"need":"hunger","delta":-300}}"#);
        assert_eq!(serde_json::from_str::<Effect>(&j).unwrap(), fx);
        let learn = Effect::Learn {
            who: PersonId(1),
            fact: FactRef {
                fact: FactId::new("x.y").unwrap(),
                value: SimpleValue::int(1),
                topic: None,
            },
            source: KnowSource {
                kind: MemorySource::Heard,
                from: None,
            },
        };
        assert!(learn.check().is_err());
        assert_eq!(learn.owner(), StoreOwner::Perception);
    }

    #[test]
    fn a_wound_carries_the_id_its_source_gave() {
        let cut = |id: Option<WoundId>| Effect::Wound {
            who: ActorId::Person(PersonId(2)),
            wound: WoundSpec {
                id,
                part: Some(BodyPart::Chest),
                kind: WoundKind::Cut,
                severity: 2,
                bleed_ml_min: 5.0,
                dirty_water: false,
            },
        };
        // without an id the row is the old one, both ways
        let old = r#"{"wound":{"who":{"person":2},"wound":{"part":"chest","kind":"cut","severity":2,"bleed_ml_min":5.0}}}"#;
        assert_eq!(serde_json::to_string(&cut(None)).unwrap(), old);
        assert_eq!(serde_json::from_str::<Effect>(old).unwrap(), cut(None));
        let j = serde_json::to_string(&cut(Some(WoundId(7)))).unwrap();
        assert!(j.contains(r#""wound":{"id":7,"part""#), "{j}");
        assert_eq!(
            serde_json::from_str::<Effect>(&j).unwrap(),
            cut(Some(WoundId(7)))
        );
    }

    #[test]
    fn aid_carries_the_degree_of_the_check() {
        let aid = Effect::Aid {
            who: ActorId::Person(PersonId(2)),
            wound: WoundId(7),
            kind: AidKind::Bandage,
            degree: Degree::Great,
        };
        assert_eq!((aid.owner(), aid.kind()), (StoreOwner::Body, "aid"));
        assert!(aid.check().is_ok());
        let j = serde_json::to_string(&aid).unwrap();
        assert_eq!(
            j,
            r#"{"aid":{"who":{"person":2},"wound":7,"kind":"bandage","degree":"great"}}"#
        );
        assert_eq!(serde_json::from_str::<Effect>(&j).unwrap(), aid);
        // The old form has no degree: it is refused, never read as a guessed degree.
        let old = r#"{"aid":{"who":{"person":2},"wound":7,"kind":"bandage","ok":true}}"#;
        let err = serde_json::from_str::<Effect>(old).unwrap_err().to_string();
        assert!(err.contains("missing field `degree`"), "{err}");
        // `Effect` does not deny unknown fields: next to a degree a stray `ok` is ignored, it decides nothing.
        let both = r#"{"aid":{"who":{"person":2},"wound":7,"kind":"bandage","degree":"great","ok":false}}"#;
        assert_eq!(serde_json::from_str::<Effect>(both).unwrap(), aid);
    }

    #[test]
    fn entity_state_and_item_owner() {
        let tied = StateKey::new("tied").unwrap();
        let rope = Effect::EntityState {
            entity: EntityId::Item(ItemId(7)),
            from: None,
            to: tied.clone(),
        };
        assert_eq!(
            (rope.owner(), rope.kind()),
            (StoreOwner::Acts, "entity_state")
        );
        assert!(rope.check().is_ok());
        let j = serde_json::to_string(&rope).unwrap();
        assert_eq!(
            j,
            r#"{"entity_state":{"entity":{"item":7},"from":null,"to":"tied"}}"#
        );
        assert_eq!(serde_json::from_str::<Effect>(&j).unwrap(), rope);
        // A place keeps its own effect.
        assert!(Effect::EntityState {
            entity: EntityId::Place(PlaceId(1)),
            from: None,
            to: tied
        }
        .check()
        .is_err());
        let gift = Effect::ItemOwner {
            item: ItemId(7),
            to: Some(ActorId::Person(PersonId(2))),
        };
        assert_eq!(
            (gift.owner(), gift.kind()),
            (StoreOwner::Space, "item_owner")
        );
        let j = serde_json::to_string(&gift).unwrap();
        assert_eq!(j, r#"{"item_owner":{"item":7,"to":{"person":2}}}"#);
        assert_eq!(serde_json::from_str::<Effect>(&j).unwrap(), gift);
    }

    #[test]
    fn an_offence_says_what_was_taken() {
        let theft = |taken: Vec<Taken>| Effect::Offence {
            kind: OffenceKind::Stole,
            actor: PersonId(1),
            victim: Some(PersonId(2)),
            taken,
        };
        // where nothing was taken the row is the old one, both ways
        let old = r#"{"offence":{"kind":"stole","actor":1,"victim":2}}"#;
        assert_eq!(serde_json::to_string(&theft(vec![])).unwrap(), old);
        assert_eq!(serde_json::from_str::<Effect>(old).unwrap(), theft(vec![]));
        let bread = |count| Taken::Good {
            good: GoodId::new("bread").unwrap(),
            count,
        };
        let full = theft(vec![
            Taken::Item(ItemId(7)),
            bread(2),
            Taken::Money(Money(30)),
        ]);
        assert!(full.check().is_ok());
        assert_eq!(
            (full.owner(), full.kind()),
            (StoreOwner::Society, "offence")
        );
        let j = serde_json::to_string(&full).unwrap();
        assert!(
            j.contains(r#""taken":[{"item":7},{"good":{"good":"bread","count":2}},{"money":30}]"#),
            "{j}"
        );
        assert_eq!(serde_json::from_str::<Effect>(&j).unwrap(), full);
        assert!(theft(vec![bread(0)]).check().is_err());
        assert!(theft(vec![Taken::Item(ItemId(7)), Taken::Money(Money(-1))])
            .check()
            .is_err());
        assert!(Effect::Offence {
            kind: OffenceKind::Stole,
            actor: PersonId(1),
            victim: Some(PersonId(1)),
            taken: vec![]
        }
        .check()
        .is_err());
    }

    #[test]
    fn a_lie_carries_what_was_told() {
        let (a, b) = (ActorId::Person(PersonId(1)), ActorId::Person(PersonId(2)));
        let claim = FactRef {
            fact: FactId::new("home:address").unwrap(),
            value: SimpleValue::text("by the mill"),
            topic: Some(MemoryTopic::Home),
        };
        let lie = |listener| Effect::Lie {
            speaker: a,
            listener,
            believed: true,
            claim: claim.clone(),
        };
        assert!(lie(b).check().is_ok());
        assert!(lie(a).check().is_err());
        let mut j = serde_json::to_value(lie(b)).unwrap();
        assert_eq!(serde_json::from_value::<Effect>(j.clone()).unwrap(), lie(b));
        // a lie that does not say what was told is refused, not guessed
        assert!(j["lie"].as_object_mut().unwrap().remove("claim").is_some());
        assert!(serde_json::from_value::<Effect>(j).is_err());
    }

    /// The channel travels with the trace: the same coarse kind is smelled or seen, by the family's table,
    /// and a trace that does not say which is refused instead of guessed.
    #[test]
    fn a_trace_carries_its_own_channel() {
        let trace = |key: &str, kind: TraceKind, channel: Channel| Effect::Trace {
            place: PlaceId(2),
            kind,
            key: TraceKey::new(key).unwrap(),
            channel,
            by: ActorId::Person(PersonId(1)),
            life: Span::ms(1000),
        };
        let blood = trace("blood", TraceKind::Blood, Channel::Smell);
        assert_eq!((blood.owner(), blood.kind()), (StoreOwner::Acts, "trace"));
        assert!(blood.check().is_ok());
        let j = serde_json::to_value(&blood).unwrap();
        assert_eq!(j["trace"]["channel"], "smell");
        assert_eq!(serde_json::from_value::<Effect>(j.clone()).unwrap(), blood);
        assert_ne!(blood, trace("blood", TraceKind::Blood, Channel::Sight));
        let mut silent = j;
        assert!(silent["trace"]
            .as_object_mut()
            .unwrap()
            .remove("channel")
            .is_some());
        assert!(serde_json::from_value::<Effect>(silent).is_err());
    }

    #[test]
    fn seq_ids_are_sequential_and_round_trip() {
        let a = Party::Person(PersonId(1));
        let b = Party::Group(GroupId(4));
        let mut ids = SeqIds::starting_at(10, 3);
        assert_eq!(
            (ids.obligation(), ids.obligation(), ids.process()),
            (ObligationId(10), ObligationId(11), ProcessId(3))
        );
        assert_eq!(ids.open_obligation(a, b), None);
        ids.open
            .insert((a, b), vec![ObligationId(5), ObligationId(9)]);
        assert_eq!(ids.open_obligation(a, b), Some(ObligationId(5)));
        assert_eq!(ids.open_obligation(b, a), None);
        // Plain serde_json and canon both take the tuple-keyed map.
        let j = serde_json::to_string(&ids).unwrap();
        assert_eq!(serde_json::from_str::<SeqIds>(&j).unwrap(), ids);
        assert!(we_core::canon::to_canon_string(&ids).is_ok());
        let fresh = serde_json::to_string(&SeqIds::default()).unwrap();
        assert_eq!(fresh, r#"{"next_obligation":0,"next_process":0}"#);
        assert_eq!(
            serde_json::from_str::<SeqIds>(&fresh).unwrap(),
            SeqIds::default()
        );
    }
}
