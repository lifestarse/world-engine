//! Shared vocabulary of the six material families (s12 2): grades, check specs, refusals, social
//! qualifications, sensory signs, keyed dice and the typed effect list every family returns.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_contracts::actions::{CodeKey, EntityId};
use we_contracts::acts::Refusal;
use we_contracts::effect::OffenceKind;
use we_contracts::scales::RefuseReason;
use we_core::id::ActorId;
use we_core::rng::{Domain, Stream};
use we_core::scale::{Degree, Difficulty, SkillId};

/// RNG domain of the material families: every family roll is keyed under it.
pub const DOMAIN: Domain = Domain("acts_material.roll");
/// RNG domain of the land store's daily tick (traps).
pub const DAY_DOMAIN: Domain = Domain("acts_material.day");

/// Family ids (also the class id prefixes).
pub const FOOD: &str = "food";
pub const BODY_CARE: &str = "body_care";
pub const CRAFT: &str = "craft";
pub const TRADES: &str = "trades";
pub const ELEMENTS: &str = "elements";
pub const LAND: &str = "land_animals";

/// \[NEW\] s12 8: one grade enum for every family; each family maps degrees through its own table.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Grade {
    /// Full success (food full, body care full, craft great/done, elements full, land good).
    Good,
    /// Partial success (body care part, land poor, elements partial).
    Poor,
    Fail,
    Spoil,
    Harm,
    /// Degree -4: the attempt could not be made.
    Impossible,
}

impl Grade {
    /// The act reached its goal at least in part.
    pub fn done(self) -> bool {
        matches!(self, Grade::Good | Grade::Poor)
    }
}

/// The difficulty ladder (s12 2): shift = clamp(idx + steps, 0, 5).
pub fn shift_difficulty(base: Difficulty, steps: i32) -> Difficulty {
    let i = (base.index() as i32 + steps).clamp(0, 5) as usize;
    Difficulty::ALL[i]
}

/// Difficulty by key ("routine", "easy", "average", "hard", "very_hard", "extreme").
pub fn difficulty_of(s: &str) -> Option<Difficulty> {
    Some(match s {
        "routine" => Difficulty::Routine,
        "easy" => Difficulty::Easy,
        "average" => Difficulty::Average,
        "hard" => Difficulty::Hard,
        "very_hard" => Difficulty::VeryHard,
        "extreme" => Difficulty::Extreme,
        _ => return None,
    })
}

/// Built-in skill by its snake_case name.
pub fn skill_of(s: &str) -> Option<SkillId> {
    SkillId::BUILTIN_NAMES
        .iter()
        .position(|n| *n == s)
        .map(|i| SkillId(i as u16))
}

/// Name of a built-in skill ("?" for others).
pub fn skill_name(s: SkillId) -> &'static str {
    SkillId::BUILTIN_NAMES
        .get(s.0 as usize)
        .copied()
        .unwrap_or("?")
}

/// Tool bonus of a check (s12 2 CheckSpec.tool): quality -25..25 for the listed skills.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolBonus {
    pub for_skills: Vec<SkillId>,
    pub quality: i8,
}

/// What the caller must roll (s12 2). s12 7.5: a class without a skill has no CheckSpec at all.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CheckSpec {
    pub skill: SkillId,
    pub difficulty: Difficulty,
    /// -60..60.
    pub modifier: i16,
    pub advantage: u8,
    pub disadvantage: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<ToolBonus>,
}

impl CheckSpec {
    pub fn new(skill: SkillId, difficulty: Difficulty) -> CheckSpec {
        CheckSpec {
            skill,
            difficulty,
            modifier: 0,
            advantage: 0,
            disadvantage: 0,
            tool: None,
        }
    }
}

/// A family refusal: a namespaced code ("food.no_pot"), whether the attempt happened (time spent,
/// visible to witnesses) and the seconds it cost.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FamRefusal {
    pub family: String,
    pub code: String,
    pub attempted: bool,
    pub seconds: f64,
}

impl FamRefusal {
    pub fn new(family: &str, code: &str) -> FamRefusal {
        FamRefusal {
            family: family.to_string(),
            code: code.to_string(),
            attempted: false,
            seconds: 0.0,
        }
    }
    #[must_use]
    pub fn tried(mut self, seconds: f64) -> FamRefusal {
        self.attempted = true;
        self.seconds = seconds.max(0.0);
        self
    }
    /// The full code key "<family>.<code>".
    pub fn key(&self) -> String {
        format!("{}.{}", self.family, self.code.replace([':', ' '], "."))
    }
    /// The closed contract reason nearest to the code (the code itself travels as the detail).
    pub fn reason(&self) -> RefuseReason {
        reason_of(&self.code)
    }
    /// The contract refusal (reason plus the code as detail).
    pub fn refusal(&self) -> Refusal {
        Refusal {
            reason: self.reason(),
            role: None,
            detail: CodeKey::new(sanitize(&self.key())).ok(),
        }
    }
}

fn sanitize(s: &str) -> String {
    let mut out: String = s
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    while out.contains("..") {
        out = out.replace("..", ".");
    }
    out.trim_matches('.').to_string()
}

/// Map a family refusal code to the closed contract reason.
pub fn reason_of(code: &str) -> RefuseReason {
    let c = code.rsplit('.').next().unwrap_or(code);
    let head = c.split(':').next().unwrap_or(c);
    match head {
        "unknown" | "unclear" | "not_understood" | "unknown_product" | "unknown_thing" => {
            RefuseReason::Unclear
        }
        "species" | "species_cannot" | "no_manip" | "no_fine" | "not_lactating" | "unable"
        | "no_breath" | "draft_beast" => RefuseReason::SpeciesCannot,
        "dead" | "asleep" | "awake" | "conscious" | "alive" => RefuseReason::BodyDown,
        "not_standing" | "standing" | "underwater" | "in_water" => RefuseReason::BodyPosture,
        "too_tired" | "tired" => RefuseReason::BodyTired,
        "no_hands" | "hands_busy" | "hands1" | "hands2" => RefuseReason::BodyNoHands,
        "too_heavy" | "weak_grip" | "can_lift" => RefuseReason::BodyWeak,
        "no_patient" | "no_recipient" | "no_beast" | "no_game" | "no_fish" | "nothing_to_spit"
        | "no_second" | "frame.no_patient" => RefuseReason::ThingNone,
        "patient_unseen" | "recipient_unseen" => RefuseReason::ThingNotSeen,
        "out_of_reach" => RefuseReason::ThingNoReach,
        "no_water" | "no_water_source" | "no_water_in_hand" | "no_flow" => {
            RefuseReason::PlaceNoWater
        }
        "no_heat" | "heat_wrong" | "heat_low" | "too_low" | "no_fire" | "no_fire_lit"
        | "no_flame" | "no_air" => RefuseReason::PlaceNoFire,
        "no_ground" | "not_diggable" | "no_soil" | "frozen_ground" | "bad_surface"
        | "no_surface" => RefuseReason::PlaceNoGround,
        "no_room" | "indoors" => RefuseReason::PlaceNoRoom,
        "too_dark" | "light" => RefuseReason::PlaceDark,
        "wrong_medium" | "no_medium" | "no_place" | "no_cold" | "no_frost" | "no_trees"
        | "no_grass" | "no_forage" | "too_cold" | "raining" => RefuseReason::PlaceMedium,
        "no_material" | "no_salt" | "no_seed" | "no_feed" | "no_thread" | "no_substance"
        | "no_fuel" | "no_snow" | "no_ice" => RefuseReason::ThingNoMaterial,
        "no_light" | "not_held" => RefuseReason::ThingNotHeld,
        c if c.starts_with("no_")
            || c.starts_with("tool")
            || c == "nothing_to_break"
            || c == "nothing_to_bail"
            || c == "needs_draft" =>
        {
            RefuseReason::ThingNoTool
        }
        _ => RefuseReason::ThingUnfit,
    }
}

/// Kinds of social qualification (s12 2 SocialQual): emitted, never blocking.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QualKind {
    /// Property act on someone's thing (consume, use, take produce).
    Property,
    /// An act on a person (force feed, touch unasked...).
    Person,
    /// A custom (hospitality).
    Custom,
    /// A law key of the law subsystem (stole, damaged, trespass, arson, water_take...).
    Law,
}

/// One social qualification of an act.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SocialQual {
    pub kind: QualKind,
    /// act or law key ("consume", "use", "take_produce", "force_feed", "hospitality", "stole", "trespass"...).
    pub key: String,
    pub actor: ActorId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub victim: Option<EntityId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thing: Option<EntityId>,
    /// The offence kind of the law subsystem this maps to, when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offence: Option<OffenceKind>,
}

impl SocialQual {
    pub fn new(kind: QualKind, key: &str, actor: ActorId) -> SocialQual {
        SocialQual {
            kind,
            key: key.to_string(),
            actor,
            victim: None,
            thing: None,
            offence: offence_of(key),
        }
    }
    #[must_use]
    pub fn victim(mut self, v: Option<EntityId>) -> SocialQual {
        self.victim = v;
        self
    }
    #[must_use]
    pub fn thing(mut self, t: Option<EntityId>) -> SocialQual {
        self.thing = t;
        self
    }
}

/// Offence kind of a law key (None for keys the law subsystem judges itself).
pub fn offence_of(key: &str) -> Option<OffenceKind> {
    Some(match key {
        "robbed" => OffenceKind::Robbed,
        "stole"
        | "consume"
        | "take_produce"
        | "wood_take"
        | "water_take"
        | "issue_without_right"
        | "extortion" => OffenceKind::Stole,
        "damaged" | "property_damage" | "use" => OffenceKind::Damaged,
        "arson" => OffenceKind::Arson,
        "trespass" | "land_use" | "water_rights" | "dig_without_right" | "let_not_own"
        | "trespass_if_owned" => OffenceKind::Trespassed,
        "insulted"
        | "insult"
        | "touch_unasked"
        | "force_feed"
        | "public_indecency"
        | "public_nudity"
        | "order_without_right"
        | "overreach"
        | "insult_if_person" => OffenceKind::Insulted,
        "wounded" | "medical_harm" => OffenceKind::Wounded,
        "abducted" => OffenceKind::Abducted,
        _ => return None,
    })
}

/// Sense channel of a trace or sign.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sense {
    Sight,
    Sound,
    Smell,
    Touch,
}

impl Sense {
    pub fn key(self) -> &'static str {
        match self {
            Sense::Sight => "sight",
            Sense::Sound => "sound",
            Sense::Smell => "smell",
            Sense::Touch => "touch",
        }
    }
    pub fn of(s: &str) -> Option<Sense> {
        Some(match s {
            "sight" | "see" => Sense::Sight,
            "sound" | "hear" => Sense::Sound,
            "smell" => Sense::Smell,
            "touch" => Sense::Touch,
            _ => return None,
        })
    }
}

/// What witnesses may notice (typed tags, no prose).
#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Sign {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sight: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sound: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub smell: Option<String>,
    /// 0..3.
    #[serde(default)]
    pub loud: u8,
}

impl Sign {
    /// A sign that shows the class itself when the data gives no tag.
    pub fn of_class(class: &str) -> Sign {
        Sign {
            sight: Some(class.to_string()),
            sound: None,
            smell: None,
            loud: 0,
        }
    }
}

/// Keyed dice (s12 2 determinism contract): key = (world stream, actor, act sequence number, tag).
pub trait Dice {
    /// d(sides) in 1..=sides; None when no dice source is attached (then callers use the "never" value).
    fn die(&self, tag: &str, sides: u32) -> Option<u32>;
    /// Uniform [0, 1); None without a dice source.
    fn unit(&self, tag: &str) -> Option<f64>;
}

/// Dice over a we-core stream: (DOMAIN, actor, seq) then the tag.
#[derive(Copy, Clone, Debug)]
pub struct KeyedDice {
    stream: Stream,
}

impl KeyedDice {
    pub fn new(root: Stream, actor: ActorId, seq: u64) -> KeyedDice {
        KeyedDice {
            stream: root.domain(DOMAIN).sub((actor, seq)),
        }
    }
    pub fn from_stream(stream: Stream) -> KeyedDice {
        KeyedDice { stream }
    }
}

impl Dice for KeyedDice {
    fn die(&self, tag: &str, sides: u32) -> Option<u32> {
        Some(self.stream.die(tag, sides.max(1)))
    }
    fn unit(&self, tag: &str) -> Option<f64> {
        Some(self.stream.unit(tag))
    }
}

/// No dice: every roll is absent (deterministic "never" defaults, s12 3.1.5).
#[derive(Copy, Clone, Debug, Default)]
pub struct NoDice;

impl Dice for NoDice {
    fn die(&self, _tag: &str, _sides: u32) -> Option<u32> {
        None
    }
    fn unit(&self, _tag: &str) -> Option<f64> {
        None
    }
}

/// Fixed answers by tag (tests); the log records every tag asked, in order.
#[derive(Debug, Default)]
pub struct FixedDice {
    pub dies: BTreeMap<String, u32>,
    pub units: BTreeMap<String, f64>,
    pub asked: std::cell::RefCell<Vec<String>>,
}

impl FixedDice {
    pub fn new() -> FixedDice {
        FixedDice::default()
    }
    #[must_use]
    pub fn with_die(mut self, tag: &str, v: u32) -> FixedDice {
        self.dies.insert(tag.to_string(), v);
        self
    }
    #[must_use]
    pub fn with_unit(mut self, tag: &str, v: f64) -> FixedDice {
        self.units.insert(tag.to_string(), v);
        self
    }
}

impl Dice for FixedDice {
    fn die(&self, tag: &str, _sides: u32) -> Option<u32> {
        self.asked.borrow_mut().push(tag.to_string());
        self.dies.get(tag).copied()
    }
    fn unit(&self, tag: &str) -> Option<f64> {
        self.asked.borrow_mut().push(tag.to_string());
        self.units.get(tag).copied()
    }
}

/// Body need served by an effect.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NeedKind {
    Kcal,
    /// Water of a place, drunk to satiety.
    Ml,
    /// Sea water drunk (same volume, salt load).
    SeaMl,
    /// \[NEW\] Exact water of a thing that was drunk.
    ItemMl,
    /// \[NEW\] Exact water in solid food; it is no drink.
    FoodMl,
}

/// A food poisoning (s12 3.1.2 poison()).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FoodPoison {
    pub agent: PoisonAgent,
    pub severity: PoisonSeverity,
    pub onset_min: i64,
    pub duration_min: i64,
    pub fluid_ml: f64,
    /// World minute of the meal.
    pub from_min: i64,
    pub food: String,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PoisonAgent {
    Spoiled,
    Raw,
    /// \[NEW\] The food itself is toxic.
    Toxic,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PoisonSeverity {
    Mild,
    Severe,
}

/// A made thing (ItemMade): spec key, mass, tags, where it lands. What it is made of comes from its make-up row when it
/// is born; a tag "mark:x" becomes a mark of its matter.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MadeThing {
    pub spec: String,
    pub kg: f64,
    #[serde(default)]
    pub count: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// Container, place or holder the thing appears in (None = the actor's hands or feet).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<EntityId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub from: Vec<EntityId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<ActorId>,
    /// Numeric notes (grain_kg of sheaves, diameter of logs).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub notes: BTreeMap<String, f64>,
}

impl MadeThing {
    pub fn new(spec: &str, kg: f64) -> MadeThing {
        MadeThing {
            spec: spec.to_string(),
            kg,
            count: 1,
            tags: Vec::new(),
            at: None,
            from: Vec::new(),
            owner: None,
            notes: BTreeMap::new(),
        }
    }
}

/// \[NEW\] What an act does to the matter of a thing. It works on the matter as it is when the row lands, so no act
/// plans a state ahead.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MatterOp {
    /// Notes for people; no law of matter reads them.
    Mark {
        add: Vec<String>,
        remove: Vec<String>,
    },
    /// The thing lies in the medium (key of 'media' in makeup.json) for this long, ending when the row lands. With
    /// 'done_k' reached it gets the mark "cooked", 'marks' and the spec 'into'; not reached, the mark "under".
    Heat {
        medium: String,
        seconds: f64,
        done_k: Option<f64>,
        into: Option<String>,
        marks: Vec<String>,
    },
    /// All pieces are cut from the matter as it is before the first. 'left': what remains becomes this spec (None: it
    /// stays what it is).
    Cut {
        pieces: Vec<Piece>,
        left: Option<String>,
    },
    /// Another name for the same matter (flour to dough).
    Become { spec: String, marks: Vec<String> },
    /// So many kg of another thing, or with None of the water of the place, go into it.
    Pour { from: Option<EntityId>, kg: f64 },
    /// Eaten or drunk: the matter goes to the eater.
    Swallow { kg: f64 },
}

/// \[NEW\] One piece of a cut: a share of every substance, and other shares for the named kinds.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Piece {
    pub spec: String,
    pub share: f64,
    #[serde(default)]
    pub kinds: BTreeMap<String, f64>,
    #[serde(default)]
    pub marks: Vec<String>,
    /// Where it lands (None = where the thing was).
    #[serde(default)]
    pub at: Option<EntityId>,
    #[serde(default)]
    pub owner: Option<ActorId>,
}

/// A port call of the elements family (s12 3.5.2) as an effect.
pub type PortCallBox = Box<crate::elements::PortCall>;

/// Typed effect of the material families (s12 4 "Events emitted"). The world routes each to the store
/// that owns it; 'lower' gives the act-pipeline effects for the variants it has.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MatEffect {
    Time {
        who: ActorId,
        seconds: f64,
    },
    Consumed {
        thing: EntityId,
        kg: Option<f64>,
        count: Option<i32>,
    },
    Made(MadeThing),
    /// Symbolic state patch of an entity (labels, states, marks).
    State {
        entity: EntityId,
        key: String,
        value: String,
    },
    /// \[NEW\] A thing is laid down at a place, in another thing or in the hands of somebody.
    Put {
        thing: EntityId,
        to: EntityId,
    },
    /// Numeric patch of an entity (mass_kg of a thing without a lump, tame progress...).
    Num {
        entity: EntityId,
        key: String,
        value: f64,
    },
    Need {
        who: EntityId,
        need: NeedKind,
        delta: f64,
    },
    Intox {
        who: EntityId,
        ethanol_g: f64,
    },
    Poison {
        who: EntityId,
        poison: FoodPoison,
    },
    /// The poison of an earlier meal is cut by a share (spit, vomit).
    PoisonCut {
        who: EntityId,
        share: f64,
    },
    /// \[NEW\] Foul water was drunk; the body rolls what comes of it, not the food engine.
    FoulWater {
        who: EntityId,
    },
    Wound {
        who: EntityId,
        kind: String,
        part: String,
        sev: u8,
        cause: String,
    },
    Mood {
        who: EntityId,
        axis: we_contracts::scales::MoodAxis,
        delta: i16,
    },
    Trace {
        place: Option<EntityId>,
        kind: String,
        sense: Sense,
        fade_h: f64,
        by: ActorId,
    },
    /// Deferred effects that land when the passive phase ends.
    Process {
        left_s: f64,
        attend: bool,
        then: Vec<MatEffect>,
    },
    Creature {
        id: EntityId,
        key: String,
        value: String,
    },
    Event {
        kind: String,
        actor: ActorId,
        other: Option<EntityId>,
        loud: u8,
    },
    Qual(SocialQual),
    /// Body-care / trades symbolic delta (restore, improve, set:x...) resolved by the receiving crate.
    /// 'who' is the bound entity of 'role' (None when the role is a literal or unbound).
    Symbolic {
        who: Option<EntityId>,
        role: String,
        what: String,
        key: String,
        delta: String,
    },
    /// \[NEW\] One operation on the matter of a thing.
    Matter {
        thing: EntityId,
        op: MatterOp,
    },
    /// \[NEW\] Animals that died by an act: 'count' bodies of 'kg' each. The world lays them down as matter. 'from' is
    /// the thing or the beast they came of (a trap, a head of a herd).
    Fallen {
        species: String,
        kg: f64,
        count: u32,
        place: EntityId,
        owner: Option<ActorId>,
        died_min: i64,
        from: Option<EntityId>,
    },
    /// Perceived result (taste, smell, examine) for the actor's knowledge; 'thing' is what it was perceived of.
    Perceived {
        who: ActorId,
        channel: Sense,
        tag: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thing: Option<EntityId>,
    },
    /// \[NEW\] How the act came out in the end, when what decided it is not the roll it began with (game that fled hurt after
    /// a good stalk). It takes the place of the degree in what is told; the roll and the gain of skill stay.
    Ended {
        /// A value of 'Degree'.
        degree: i8,
        tag: String,
    },
    Port(PortCallBox),
}

/// Serde helper: a BTreeMap whose keys are not strings (entity ids, tuples) serialized as a list
/// of [key, value] pairs, so stores survive JSON (which only has string map keys).
pub mod pairs {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use std::collections::BTreeMap;

    pub fn serialize<K: Serialize, V: Serialize, S: Serializer>(
        m: &BTreeMap<K, V>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        s.collect_seq(m.iter())
    }
    pub fn deserialize<
        'de,
        K: Deserialize<'de> + Ord,
        V: Deserialize<'de>,
        D: Deserializer<'de>,
    >(
        d: D,
    ) -> Result<BTreeMap<K, V>, D::Error> {
        let v: Vec<(K, V)> = Vec::deserialize(d)?;
        Ok(v.into_iter().collect())
    }
}

/// Stable text key of an entity id ("p1", "c3", "t7", "a2"...), used in symbolic deltas.
pub fn ent_key(e: &EntityId) -> String {
    use we_contracts::actions::TargetRef as T;
    match e {
        T::Actor(ActorId::Person(p)) => format!("p{}", p.0),
        T::Actor(ActorId::Creature(c)) => format!("c{}", c.0),
        T::Item(i) => format!("t{}", i.0),
        T::Place(p) => format!("a{}", p.0),
        other => format!("{other:?}").to_ascii_lowercase(),
    }
}

/// A roll's degree as the i8 the specs use.
pub fn deg(d: Option<Degree>) -> Option<i8> {
    d.map(Degree::value)
}

/// Piecewise linear interpolation through sorted points; clamps outside.
pub fn piecewise(points: &[(f64, f64)], x: f64) -> f64 {
    let Some(first) = points.first() else {
        return 1.0;
    };
    if !x.is_finite() || x <= first.0 {
        return first.1;
    }
    for w in points.windows(2) {
        let (a, b) = (w[0], w[1]);
        if x <= b.0 {
            let t = if b.0 > a.0 {
                (x - a.0) / (b.0 - a.0)
            } else {
                0.0
            };
            return a.1 + (b.1 - a.1) * t;
        }
    }
    points.last().map_or(1.0, |p| p.1)
}

/// Round to one decimal (times in s12 3.1.4 are rounded to 0.1 s).
pub fn r1(x: f64) -> f64 {
    we_core::math::round_half_even(x * 10.0) / 10.0
}

/// MET values by the families' MET keys (Compendium of Physical Activities 2011, Ainsworth et al.;
/// 1 MET = 1 kcal/kg/h). Nearest rows; [unverified] where marked.
pub const MET_TABLE: &[(&str, f64)] = &[
    ("hand_work", 2.3),      // [unverified] manual work standing
    ("sit_work", 1.5),       // [unverified] sedentary work
    ("stand", 1.3),          // 07040 standing light
    ("sleep", 1.0),          // 07030
    ("rest", 1.0),           // 07010
    ("cook", 2.0),           // 05050 cooking [unverified]
    ("swim_leisure", 6.0),   // 18310 swimming leisurely
    ("walk", 3.5),           // 17190 walking 2.8-3.2 mph
    ("walk_3_2", 2.8),       // 17170 walking 2.0 mph
    ("walk_4_0", 3.0),       // 17180 walking 2.5 mph
    ("walk_4_8", 3.5),       // 17190 walking 3.0 mph
    ("walk_6_4", 5.0),       // 17220 walking 4.0 mph
    ("carry", 5.0),          // 17020 carrying 1-15 lb
    ("carry_7", 5.0),        // 17020
    ("lift", 6.5),           // 11610 [unverified]
    ("lift_light", 3.0),     // [unverified]
    ("drag", 6.0),           // [unverified]
    ("row", 3.5),            // 18070 canoeing leisurely [unverified]
    ("chop_wood", 4.5),      // 08070 [unverified]
    ("chop_wood_hard", 8.0), // 08080 chopping wood fast [unverified]
    ("dig", 5.0),            // 08050 digging [unverified]
];

/// MET of a key.
pub fn met_of(key: &str) -> Option<f64> {
    MET_TABLE.iter().find(|(k, _)| *k == key).map(|(_, v)| *v)
}

/// The we-acts MET key nearest to a family MET key (for the catalogue).
pub fn acts_met(key: &str) -> we_acts::MetKey {
    use we_acts::MetKey as M;
    match key {
        "sit_work" => M::Sit,
        "stand" => M::Stand,
        "sleep" => M::Sleep,
        "rest" => M::Rest,
        "cook" => M::Cook,
        k if k.starts_with("walk") || k == "swim_leisure" || k == "row" => M::Walk,
        "carry" | "carry_7" | "drag" => M::Carry,
        "lift" | "lift_light" => M::Lift,
        "dig" | "chop_wood" | "chop_wood_hard" => M::Dig,
        _ => M::Hands,
    }
}
