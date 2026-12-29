//! Every closed scale of the contracts (s01 8.6: one scale registry, one enum per concept), with the
//! explicit projections between related scales (s01 7 B2, B3). The four scales shared with we-checks
//! live in we-core and are re-exported here.
// Defaults of macro-generated scales are written by hand: the 'scale!' macro has no per-variant attributes.
#![allow(clippy::derivable_impls)]

use serde::{Deserialize, Serialize};

pub use we_core::scale::{BodyPart, Degree, Difficulty, SkillId};

/// Limbs in combat-part order (s01 3.8).
pub const LIMBS: [BodyPart; 4] = [
    BodyPart::LeftArm,
    BodyPart::RightArm,
    BodyPart::LeftLeg,
    BodyPart::RightLeg,
];

// ---------------------------------------------------------------- persons and life

scale!(
    /// Biological sex of a body.
    Sex { Female => "female", Male => "male" });
scale!(
/// \[NEW\] Sex system of a species: which body sexes it has (table of sexes per system: s03 3.29).
/// The `Sex` of a body stays the two-valued contract scale; this says how many the species really has.
SexSystem {
    Two => "two", Hermaphrodite => "hermaphrodite", Unisex => "unisex", Three => "three", Four => "four",
    Sequential => "sequential", Swarm => "swarm", Colony => "colony"
});
scale!(
    /// Where a species lives (s01 3.4).
    Habitat { Land => "land", Water => "water", Underground => "underground" });
scale!(
    /// How a species communicates (s01 3.4).
    Communication { Speech => "speech", Song => "song", Sign => "sign", Chemical => "chemical", Radio => "radio" });
scale!(
    /// Senses of a species; the reach of each is in metres at scene scale (s03 2.8).
    Sense { Sight => "sight", Hearing => "hearing", Smell => "smell", Vibration => "vibration", Echolocation => "echolocation", Electroreception => "electroreception", Heat => "heat", Light => "light" });
scale!(
    /// Signal channels a species can produce (s03 2.8).
    Signal { Speech => "speech", Whistle => "whistle", Gesture => "gesture", SkinPattern => "skin_pattern", Scent => "scent", VibrationSignal => "vibration_signal", EchoSignal => "echo_signal", ElectricSignal => "electric_signal" });

/// What the template human signals with, the primary one first.
pub const HUMAN_SIGNALS: [Signal; 2] = [Signal::Speech, Signal::Gesture];

impl Sense {
    /// Reach of the template human, m; 0 = he has no such sense.
    pub const fn human_reach_m(self) -> f64 {
        match self {
            Sense::Sight => 12.0,
            Sense::Hearing => 8.0,
            Sense::Smell => 2.0,
            Sense::Vibration
            | Sense::Echolocation
            | Sense::Electroreception
            | Sense::Heat
            | Sense::Light => 0.0,
        }
    }
}

impl Signal {
    /// The sense that receives the signal.
    pub fn sense(self) -> Sense {
        match self {
            Signal::Speech | Signal::Whistle => Sense::Hearing,
            Signal::Gesture | Signal::SkinPattern => Sense::Sight,
            Signal::Scent => Sense::Smell,
            Signal::VibrationSignal => Sense::Vibration,
            Signal::EchoSignal => Sense::Echolocation,
            Signal::ElectricSignal => Sense::Electroreception,
        }
    }
    /// Society's communication class of a primary signal.
    pub fn class(self) -> Communication {
        match self {
            Signal::Speech => Communication::Speech,
            Signal::Whistle | Signal::VibrationSignal | Signal::EchoSignal => Communication::Song,
            Signal::Gesture | Signal::SkinPattern | Signal::ElectricSignal => Communication::Sign,
            Signal::Scent => Communication::Chemical,
        }
    }
    /// The best a receiver can make of words sent by this signal: nothing without the sense that
    /// receives it; that something is meant (Voice) with the sense alone; words when his own kind
    /// signals through the same sense.
    pub fn best_level(self, has_sense: bool, own: &[Signal]) -> HearLevel {
        if !has_sense {
            HearLevel::None
        } else if own.iter().any(|s| s.sense() == self.sense()) {
            HearLevel::Words
        } else {
            HearLevel::Voice
        }
    }
}

scale!(
    /// Source of a memory row ("shown" exists only for readers and is excluded, s01 3.4).
    MemorySource { Seen => "seen", Heard => "heard", Inferred => "inferred", Guess => "guess", Lie => "lie" });
scale!(
    /// Topic of a memory row; a newly spawned person must cover all six (memory_topic_errors).
    MemoryTopic { Myself => "self", People => "people", Work => "work", Home => "home", Money => "money", Things => "things" });
scale!(
    /// Tie scales of a directed relation: the four sparse ones (TIE_SCALES = person.ties.SCALES) and the
    /// two dense axes `close` and `trust` (requests/we-mind.md 1), so an effect can move any axis.
    TieScale { Fear => "fear", Respect => "respect", Grudge => "grudge", Debt => "debt", Close => "close", Trust => "trust" });
scale!(
    /// \[NEW\] Union of the needs other crates may change through effects (body reserves and mind needs).
    NeedKey { Hunger => "hunger", Thirst => "thirst", Sleep => "sleep", Fatigue => "fatigue", Warmth => "warmth", Hygiene => "hygiene", Bladder => "bladder", Social => "social" });
scale!(
    /// Mood axes (s07: pleasure p and arousal a, permille -1000..=1000) and the stress anchor
    /// (w1 3.11: a mood effect keyed `stress` goes to `mood.stress_add`; s07 3.3 weights the memory by dp, da, ds).
    MoodAxis { Pleasure => "pleasure", Arousal => "arousal", Stress => "stress" });

// ---------------------------------------------------------------- body: effort and speech (s01 3.6)

scale!(
    /// Talk-test breath state, Persinger 2004; Foster 2008. Ordered calm to none.
    Breath { Even => "even", Quickened => "quickened", Heavy => "heavy", Gasping => "gasping", None => "none" });
scale!(
    /// Voice volume, quieter to louder (VOICE_DB keys).
    Volume { Whisper => "whisper", Undertone => "undertone", Normal => "normal", Loud => "loud", Shout => "shout" });
scale!(
    /// How much can be said in one breath group.
    SpeechBand { NoWord => "no_word", OneWord => "one_word", TwoThreeWords => "two_three_words", ShortPhrase => "short_phrase", Free => "free" });
scale!(
    /// Kind of a scene: sets the moment length (timing.step_seconds) and the menu order.
    SceneKind { Fight => "fight", Water => "water", Chase => "chase", Daily => "daily" });
scale!(
    /// Gait.
    MoveMode { Walk => "walk", Run => "run", Sprint => "sprint" });
scale!(
    /// Coarse posture of the daily layer and the act pipeline (Python Russian 4-value scale).
    CoarsePosture { Standing => "standing", Sitting => "sitting", Lying => "lying", InWater => "in_water" });
scale!(
    /// Body posture of the body-environment contract (s01 3.7). The canonical posture scale.
    Posture { Stand => "stand", Kneel => "kneel", Sit => "sit", LieDown => "lie_down", LieUp => "lie_up", Swim => "swim" });
scale!(
    /// Head position relative to the water surface.
    HeadPos { Above => "above", MouthIn => "mouth_in", Under => "under" });
scale!(
    /// Mode of swimming.
    SwimMode { Tread => "tread", Swim => "swim", HoldOther => "hold_other" });
scale!(
    /// Events of one body-environment step; each carries {kind, cause, at_s}.
    BodyEnvEventKind { Faint => "faint", Death => "death", Drowned => "drowned", Hypothermia => "hypothermia", ReleasedGrip => "released_grip", Gasp => "gasp", Woke => "woke", Aspirate => "aspirate", Heatstroke => "heatstroke", ColdShock => "cold_shock", HandsNumb => "hands_numb", OutOfWater => "out_of_water", Under => "under", Surfaced => "surfaced" });
scale!(
    /// State of the airway of a fighter for one body-environment step (requests/we-fight.md item 15):
    /// open, under water (the head is Under), or compressed by a hold (a choke).
    Airway { Open => "open", Water => "water", Compressed => "compressed" });

impl Default for SceneKind {
    fn default() -> SceneKind {
        SceneKind::Daily
    }
}
impl Default for Airway {
    fn default() -> Airway {
        Airway::Open
    }
}
impl Default for Posture {
    fn default() -> Posture {
        Posture::Stand
    }
}
impl Default for CoarsePosture {
    fn default() -> CoarsePosture {
        CoarsePosture::Standing
    }
}
impl Default for Volume {
    fn default() -> Volume {
        Volume::Normal
    }
}

impl SceneKind {
    /// Fight, water and chase scenes use the combat menu order (s01 3.16).
    pub fn has_fight_order(self) -> bool {
        matches!(self, SceneKind::Fight | SceneKind::Water | SceneKind::Chase)
    }
}

impl Posture {
    /// Projection to the coarse scale.
    pub fn coarse(self) -> CoarsePosture {
        match self {
            Posture::Stand => CoarsePosture::Standing,
            Posture::Kneel | Posture::Sit => CoarsePosture::Sitting,
            Posture::LieDown | Posture::LieUp => CoarsePosture::Lying,
            Posture::Swim => CoarsePosture::InWater,
        }
    }
    /// Projection to the arena scale; 'head_under' turns a swimmer into Under.
    pub fn arena(self, head_under: bool) -> ArenaPosture {
        if head_under {
            return ArenaPosture::Under;
        }
        match self {
            Posture::Stand => ArenaPosture::Stand,
            Posture::Kneel => ArenaPosture::Kneel,
            Posture::Sit => ArenaPosture::Sit,
            Posture::LieDown | Posture::LieUp => ArenaPosture::Lie,
            Posture::Swim => ArenaPosture::Swim,
        }
    }
    pub fn is_lying(self) -> bool {
        matches!(self, Posture::LieDown | Posture::LieUp)
    }
}

impl CoarsePosture {
    /// The representative fine posture (lying = face up).
    pub fn fine(self) -> Posture {
        match self {
            CoarsePosture::Standing => Posture::Stand,
            CoarsePosture::Sitting => Posture::Sit,
            CoarsePosture::Lying => Posture::LieUp,
            CoarsePosture::InWater => Posture::Swim,
        }
    }
}

impl ArenaPosture {
    /// Projection back to the body posture (Under is a swimmer with the head under).
    pub fn body(self) -> Posture {
        match self {
            ArenaPosture::Stand => Posture::Stand,
            ArenaPosture::Sit => Posture::Sit,
            ArenaPosture::Lie => Posture::LieUp,
            ArenaPosture::Kneel => Posture::Kneel,
            ArenaPosture::Swim | ArenaPosture::Under => Posture::Swim,
        }
    }
}

impl Breath {
    /// Loudest voice a breath state allows (body.max_volume_by_breath: even/quickened Shout, heavy Loud,
    /// gasping Undertone, none: no voice).
    pub fn max_volume(self) -> Option<Volume> {
        match self {
            Breath::Even | Breath::Quickened => Some(Volume::Shout),
            Breath::Heavy => Some(Volume::Loud),
            Breath::Gasping => Some(Volume::Undertone),
            Breath::None => None,
        }
    }
}

// ---------------------------------------------------------------- body: harm (s01 3.8)

scale!(
    /// Wound mechanism.
    WoundKind { Blunt => "blunt", Cut => "cut", Pierce => "pierce", Burn => "burn", Frost => "frost", Crush => "crush" });
scale!(
    /// Body functions with shares 0..1.
    BodyFunction { ArmL => "arm_l", ArmR => "arm_r", LegL => "leg_l", LegR => "leg_r", ChestBreath => "chest_breath", MouthSpeech => "mouth_speech", Eyes => "eyes", Ears => "ears", Head => "head" });
scale!(
    /// First-aid kinds.
    AidKind { Press => "press", Bandage => "bandage", Tourniquet => "tourniquet", LegsUp => "legs_up", Clean => "clean", Debride => "debride", ReleaseTourniquet => "release_tourniquet" });
scale!(
    /// Fear state (arousal_fear_level bounds 0.0 / 0.7 / 0.9).
    FearState { Steady => "steady", Shaken => "shaken", Panic => "panic" });
scale!(
    /// Pain bands of the 0..10 scale, cut points 5 and 7 (Serlin et al. 1995, Pain 61:277-284).
    /// The rule that puts a pain in its band is `we_body::pain::band` (s06 3.16).
    PainBand { None => "none", Mild => "mild", Moderate => "moderate", Severe => "severe" });
scale!(
    /// Body events; each has a kind and either at_s (second in the step) or at_min (world minute).
    /// Payload-free names: the part, wound, other actor or level of an event go in `body::BodyEvent`
    /// fields. Every `we_body::types::BodyEventKind` variant has a name here (requests/we-body.md 5);
    /// the kinds from Woke on were appended in integration v2, so the scale index of the older kinds
    /// (RNG keys) is unchanged.
    BodyEventKind { Faint => "faint", Death => "death", LimbThreat => "limb_threat", LimbLost => "limb_lost", Healed => "healed", Infected => "infected", Fever => "fever", Sepsis => "sepsis", FellIll => "fell_ill", Recovered => "recovered", Vomit => "vomit", Unconscious => "unconscious", Seizure => "seizure", Hit => "hit", Miss => "miss", Prone => "prone", BurnShock => "burn_shock", IllDeath => "ill_death", PoisonDeath => "poison_death", Panic => "panic", Shaken => "shaken", Shock => "shock", Hangover => "hangover",
        Woke => "woke", Drowned => "drowned", Hypothermia => "hypothermia", Heatstroke => "heatstroke", HeatExhaustion => "heat_exhaustion", HandsNumb => "hands_numb", ColdShock => "cold_shock", Gasp => "gasp", Aspirate => "aspirate", OutOfWater => "out_of_water", ReleasedGrip => "released_grip", ReleasedHold => "released_hold", InfectionCleared => "infection_cleared", FellAsleep => "fell_asleep", Dehydration => "dehydration", FatLow => "fat_low", Frostbite => "frostbite" });
scale!(
    /// Treatment of a wound (0 none, 1 dressing, 2 surgical).
    Treatment { None => "none", Dressing => "dressing", Surgical => "surgical" });
scale!(
    /// The single severity scale shared by "how bad am I" and "how bad does the enemy look".
    WoundTier { Light => "light", Heavy => "heavy", Mortal => "mortal" });

impl Default for Treatment {
    fn default() -> Treatment {
        Treatment::None
    }
}

// ---------------------------------------------------------------- environment (s01 3.9)

scale!(
    /// Footing as physics checks understand it.
    Footing { Good => "good", Poor => "poor", Ice => "ice", Cramped => "cramped" });
scale!(
    /// Ground surface.
    Surface { Dry => "dry", Mud => "mud", Snow => "snow", Ice => "ice", ShallowWater => "shallow_water" });
scale!(
    /// How deep a person stands in water.
    WadeLevel { Dry => "dry", Ankle => "ankle", Knee => "knee", Waist => "waist", Chest => "chest", Swim => "swim" });

// ---------------------------------------------------------------- perception (s01 3.10, critic C7)

scale!(
    /// Perception channel. Order is the s01 order and the only sort order for outputs (C7).
    Channel { Sight => "sight", Hearing => "hearing", Smell => "smell", Touch => "touch", Vibration => "vibration" });
scale!(
    /// Sight levels, ordered; Detail (5 mm) is finer than Face.
    SightLevel { None => "none", Motion => "motion", Silhouette => "silhouette", Figure => "figure", Face => "face", Detail => "detail" });
scale!(
    /// Hearing levels, ordered.
    HearLevel { None => "none", Noise => "noise", Voice => "voice", Words => "words" });
scale!(
    /// Smell levels, ordered.
    SmellLevel { None => "none", Faint => "faint", Clear => "clear" });
scale!(
    /// Touch levels.
    TouchLevel { None => "none", Touch => "touch" });
scale!(
    /// Vibration levels.
    VibrationLevel { None => "none", Felt => "felt" });
scale!(
    /// Propagation medium of perception.
    Medium { Air => "air", Water => "water", Ground => "ground" });
scale!(
    /// Language command, best to worst.
    LangLevel { Native => "native", Fluent => "fluent", Daily => "daily", Words => "words" });
scale!(
    /// How much of an utterance is understood.
    Understand { Full => "full", Gist => "gist", Words => "words", Foreign => "foreign", None => "none" });
scale!(
    /// What stands between observer and source.
    BarrierWhere { BehindWall => "behind_wall", AtDoor => "at_door", ThroughRanks => "through_ranks", BehindTrees => "behind_trees", UnderWater => "under_water" });
scale!(
    /// Kind of a perceived source.
    SourceKind { Person => "person", Animal => "animal", Object => "object", Event => "event", Voice => "voice" });
scale!(
    /// Flags of a percept (attention classes).
    PerceptFlag { Moving => "moving", Threat => "threat", Addressed => "addressed", Named => "named", Familiar => "familiar", New => "new", Focus => "focus", Woke => "woke", Stale => "stale" });

impl Default for Medium {
    fn default() -> Medium {
        Medium::Air
    }
}

/// Hearing level from which language and accent are perceivable and a witness knows something was said.
pub const SPEECH_HEARD: HearLevel = HearLevel::Voice;

/// Aliases accepted by 'hear_level' (social.py HEAR_ALIASES).
pub const HEAR_ALIASES: &[(&str, HearLevel)] = &[("fragments", HearLevel::Voice)];

/// Parse a hearing level key, mapping aliases (s01 3.10 social overlap). None stays None.
pub fn hear_level(key: Option<&str>) -> Result<Option<HearLevel>, crate::error::ContractError> {
    let Some(k) = key else { return Ok(None) };
    if let Some((_, l)) = HEAR_ALIASES.iter().find(|(a, _)| *a == k) {
        return Ok(Some(*l));
    }
    k.parse::<HearLevel>().map(Some)
}

/// Bearing of a percept relative to the observer's facing.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BearingKey {
    Near,
    Ahead,
    Left,
    Right,
    Behind,
    AheadLeft,
    AheadRight,
    BehindLeft,
    BehindRight,
    Above,
    Below,
    Barrier(BarrierWhere),
}

impl BearingKey {
    /// \[NEW\] Eight-sector bearing of a relative compass angle (degrees clockwise from the facing):
    /// sectors of 45 degrees centred on ahead (0), ahead-right (45), right (90) ...
    pub fn from_relative_deg(rel: f64) -> BearingKey {
        let r = if rel.is_finite() {
            we_core::math::wrap_deg(rel)
        } else {
            0.0
        };
        let sector = (((r + 22.5) / 45.0).floor() as i64).rem_euclid(8);
        match sector {
            0 => BearingKey::Ahead,
            1 => BearingKey::AheadRight,
            2 => BearingKey::Right,
            3 => BearingKey::BehindRight,
            4 => BearingKey::Behind,
            5 => BearingKey::BehindLeft,
            6 => BearingKey::Left,
            _ => BearingKey::AheadLeft,
        }
    }
}

/// A level on one channel's scale.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PerceptLevel {
    Sight(SightLevel),
    Hearing(HearLevel),
    Smell(SmellLevel),
    Touch(TouchLevel),
    Vibration(VibrationLevel),
}

impl PerceptLevel {
    pub fn channel(self) -> Channel {
        match self {
            PerceptLevel::Sight(_) => Channel::Sight,
            PerceptLevel::Hearing(_) => Channel::Hearing,
            PerceptLevel::Smell(_) => Channel::Smell,
            PerceptLevel::Touch(_) => Channel::Touch,
            PerceptLevel::Vibration(_) => Channel::Vibration,
        }
    }
    /// Index in the channel's ordered scale (0 = none).
    pub fn rank(self) -> usize {
        match self {
            PerceptLevel::Sight(l) => l.index(),
            PerceptLevel::Hearing(l) => l.index(),
            PerceptLevel::Smell(l) => l.index(),
            PerceptLevel::Touch(l) => l.index(),
            PerceptLevel::Vibration(l) => l.index(),
        }
    }
    pub fn is_none(self) -> bool {
        self.rank() == 0
    }
}

/// Rank of a level on a channel (s01 3.10 'level_rank'); a level of another channel is an error.
pub fn level_rank(ch: Channel, level: PerceptLevel) -> Result<usize, crate::error::ContractError> {
    if level.channel() != ch {
        return Err(crate::error::ContractError::rule(
            "level",
            "level of another channel",
        ));
    }
    Ok(level.rank())
}

/// 'level >= need' on the same channel (false across channels).
pub fn at_least(level: PerceptLevel, need: PerceptLevel) -> bool {
    level.channel() == need.channel() && level.rank() >= need.rank()
}

/// A trace is fresh up to this share of its life (age / life, s13 5.3.5).
pub const TRACE_FRESH: f64 = 0.25;
/// A trace is recent up to this share of its life, then old (s13 5.3.5).
pub const TRACE_OLD: f64 = 0.75;

// ---------------------------------------------------------------- space (s01 3.11)

scale!(
    /// Kind of a place-graph node.
    PlaceKind { Room => "room", Hall => "hall", Stairs => "stairs", Yard => "yard", Street => "street", Shop => "shop", Cafe => "cafe", Market => "market", Station => "station", Pier => "pier", Clinic => "clinic", Work => "work", Field => "field", Water => "water", Forest => "forest" });
scale!(
    /// Light regime of a place.
    Light { Indoor => "indoor", Outdoor => "outdoor", Window => "window" });
scale!(
    /// Medium of a place (scene terrain MEDIA).
    PlaceMedium { Land => "land", Water => "water", Underground => "underground" });
scale!(
    /// Kind of a link between places.
    LinkKind { Door => "door", Opening => "opening", Stairs => "stairs", Street => "street", Water => "water", Window => "window", Road => "road" });
scale!(
    /// State of a door.
    DoorState { Open => "open", Closed => "closed", Locked => "locked" });
scale!(
    /// Kind of a door.
    DoorKind { Door => "door", Window => "window", Gate => "gate" });
scale!(
    /// Fastener of a door bar or hinge.
    FastenerKind { Nail => "nail", Screw => "screw", Spike => "spike", Peg => "peg", Strap => "strap" });
scale!(
    /// Distance bands of the place view (thresholds owned by space).
    DistBand { Close => "close", TwoSteps => "two_steps", FewSteps => "few_steps", TenSteps => "ten_steps", TwentySteps => "twenty_steps", Far => "far" });
scale!(
    /// \[NEW\] Travel modes of transits (s09 transport keys are owned by space; this is the union).
    TravelMode { Foot => "foot", Bicycle => "bicycle", Mount => "mount", Cart => "cart", Coach => "coach", Boat => "boat", Ship => "ship", Rail => "rail", Motor => "motor" });
scale!(
    /// Material properties (SI units). Extra properties are allowed as free keys in tables.
    MaterialProp { Rho => "rho", Lam => "lam", G => "g", Mor => "mor", Moe => "moe", Shear => "shear", Tens => "tens", TensPerp => "tens_perp", Comp => "comp", CompPerp => "comp_perp", Char => "char" });
scale!(
    /// Source quality marks of material values (Python "[П]", "[В]", "[OCR]", "[П-HTML]", "[расч]").
    SourceMark { Primary => "primary", Secondary => "secondary", Ocr => "ocr", PrimaryHtml => "primary_html", Computed => "computed" });
scale!(
    /// Settlement market (society polity_world).
    Market { None => "none", Weekly => "weekly", Major => "major" });
scale!(
    /// Where a service life comes from.
    LifeSource { Source => "source", Resident => "resident" });
scale!(
    /// Kind of hearth; absent = modern heating (a value, not a gap).
    HearthKind { Hearth => "hearth", Stove => "stove", Range => "range" });
scale!(
    /// Goods with relative prices in building choice (grain = 1).
    PriceGood { Grain => "grain", Salt => "salt", Cloth => "cloth", Iron => "iron", Timber => "timber" });

impl Default for TravelMode {
    fn default() -> TravelMode {
        TravelMode::Foot
    }
}

impl PlaceMedium {
    /// Projection to the perception medium.
    pub fn perception(self) -> Medium {
        match self {
            PlaceMedium::Land => Medium::Air,
            PlaceMedium::Water => Medium::Water,
            PlaceMedium::Underground => Medium::Ground,
        }
    }
}

// ---------------------------------------------------------------- arena (s01 3.12)

scale!(
    /// Posture on the arena plot.
    ArenaPosture { Stand => "stand", Sit => "sit", Lie => "lie", Kneel => "kneel", Swim => "swim", Under => "under" });
scale!(
    /// Kind of an arena zone.
    ZoneKind { Ford => "ford", Gate => "gate", House => "house", Bank => "bank", Bridge => "bridge", Wall => "wall", Hill => "hill", Field => "field", Room => "room" });

impl Default for ArenaPosture {
    fn default() -> ArenaPosture {
        ArenaPosture::Stand
    }
}

// ---------------------------------------------------------------- fight (s01 3.13)

scale!(
    /// Target kinds: the union of fight, stage and world-act kinds (s01 7 B2).
    TargetKind { Enemy => "enemy", AllyUp => "ally_up", AllyDown => "ally_down", Place => "place", Item => "item", Door => "door", None => "none", Free => "free", Person => "person", House => "house", Grass => "grass", Fire => "fire" });
scale!(
    /// Side of attack relative to the defender's facing (FlankL/FlankR normalised to Flank).
    RelSide { Front => "front", Flank => "flank", Rear => "rear" });
scale!(
    /// Phases of one fight moment. All moves see the state at the START of the moment.
    FightPhase { Forced => "forced", Guard => "guard", Strike => "strike", Wounds => "wounds", Shock => "shock", Drag => "drag", BodyEnv => "body_env", Fear => "fear", Displace => "displace", Breach => "breach", Step => "step" });
scale!(
    /// Why a fight ended.
    FightEndReason { Parted => "parted", Fled => "fled", Won => "won", BothOut => "both_out" });
scale!(
    /// Active defence against a strike.
    Defense { Parry => "parry", Dodge => "dodge" });
scale!(
    /// Fight status flags of a combatant.
    FightStatus { Fled => "fled", Captive => "captive", Surrendered => "surrendered", Panic => "panic", Out => "out", Afloat => "afloat", Under => "under", Frozen => "frozen", Holding => "holding", Drowned => "drowned", Fainted => "fainted", Dead => "dead", Grabbed => "grabbed" });
scale!(
    /// Causes of an involuntary move (FORCED_CAUSES).
    ForcedCause { Panic => "panic", Shock => "shock", Pushed => "pushed", Swept => "swept", Grabbed => "grabbed", Fell => "fell", Unconscious => "unconscious" });
scale!(
    /// Kind of a combatant.
    CombatantKind { Person => "person", Beast => "beast" });
scale!(
    /// Kind of a named place of a fight arena.
    FightPlaceKind { Ground => "ground", Water => "water", Edge => "edge", Door => "door", Gap => "gap", Exit => "exit" });
scale!(
    /// Kind of a fight item.
    FightItemKind { Weapon => "weapon", Shield => "shield", Bandage => "bandage", Tourniquet => "tourniquet", Thing => "thing" });
scale!(
    /// What a grab holds.
    GrabWhat { Body => "body", Item => "item" });
scale!(
    /// Vital status of a physics sheet.
    VitalStatus { Ok => "ok", Wounded => "wounded", Shock => "shock", Unconscious => "unconscious", Dead => "dead" });
scale!(
    /// Effect of a shock save.
    ShockEffect { None => "none", Holds => "holds", Faint => "faint", Collapse => "collapse", Dead => "dead" });

impl FightPhase {
    /// The fixed phase order (s01 3.13 PHASES).
    pub const ORDER: [FightPhase; 11] = [
        FightPhase::Forced,
        FightPhase::Guard,
        FightPhase::Strike,
        FightPhase::Wounds,
        FightPhase::Shock,
        FightPhase::Drag,
        FightPhase::BodyEnv,
        FightPhase::Fear,
        FightPhase::Displace,
        FightPhase::Breach,
        FightPhase::Step,
    ];
}

impl TargetKind {
    /// Person kinds are perception-gated in menus (w3 3.10).
    pub fn is_person_kind(self) -> bool {
        matches!(
            self,
            TargetKind::Enemy | TargetKind::AllyUp | TargetKind::AllyDown | TargetKind::Person
        )
    }
}

// ---------------------------------------------------------------- social (s01 3.14)

scale!(
    /// Kind of a side sign.
    SignKind { Dress => "dress", Mark => "mark", Banner => "banner", Weapon => "weapon", Speech => "speech", Hair => "hair" });
scale!(
    /// Relation between two sides (symmetric).
    SideRelationKind { Enemy => "enemy", Ally => "ally", Neutral => "neutral" });
scale!(
    /// Who an order is addressed to.
    OrderTarget { Person => "person", Unit => "unit", All => "all", Side => "side" });
scale!(
    /// State of a leader.
    LeaderState { Present => "present", Absent => "absent", Fallen => "fallen", Fled => "fled" });
scale!(
    /// State of a captive.
    CaptiveState { Asked => "asked", Held => "held", Free => "free" });

impl Default for CaptiveState {
    fn default() -> CaptiveState {
        CaptiveState::Held
    }
}

// ---------------------------------------------------------------- items (s01 3.15)

scale!(
    /// Slots on a person.
    PersonSlot { Hand => "hand", Belt => "belt", Sheath => "sheath", Bag => "bag", Worn => "worn", Back => "back" });
scale!(
    /// Slots at a place.
    PlaceSlot { Place => "place", Transport => "transport" });
scale!(
    /// State of an item.
    ItemState { Whole => "whole", Broken => "broken", Wet => "wet", Loaded => "loaded", Lit => "lit" });
scale!(
    /// Size class by the largest dimension: Tiny < 5 cm, Small < 30 cm, Medium < 1 m, Large < 2 m, Huge >= 2 m.
    ItemSize { Tiny => "tiny", Small => "small", Medium => "medium", Large => "large", Huge => "huge" });
scale!(
    /// Kind of an item.
    ItemKind { Weapon => "weapon", Armor => "armor", Shield => "shield", Light => "light", Rope => "rope", Float => "float", Clothing => "clothing", Text => "text", Tool => "tool", Food => "food", Container => "container", Money => "money", Misc => "misc" });

impl Default for ItemState {
    fn default() -> ItemState {
        ItemState::Whole
    }
}

impl ItemSize {
    /// Size class of an item whose largest dimension is 'm' metres (None for non-finite or negative).
    pub fn of_largest_m(m: f64) -> Option<ItemSize> {
        if !m.is_finite() || m < 0.0 {
            return None;
        }
        Some(if m < 0.05 {
            ItemSize::Tiny
        } else if m < 0.30 {
            ItemSize::Small
        } else if m < 1.0 {
            ItemSize::Medium
        } else if m < 2.0 {
            ItemSize::Large
        } else {
            ItemSize::Huge
        })
    }
}

// ---------------------------------------------------------------- scenes (s01 3.16)

scale!(
    /// Simulation priority of a cast member.
    CastTier { Lead => "lead", Second => "second", Background => "background", Crowd => "crowd" });
scale!(
    /// Scene end kinds (the LLM gate kinds are dropped).
    EndKind { Time => "time", Event => "event", Left => "left", Moments => "moments", Idle => "idle", ObjectiveDone => "objective_done", SideStopped => "side_stopped", Parted => "parted", Fled => "fled", Won => "won", BothOut => "both_out" });
scale!(
    /// Menu classes of a move.
    MoveClass { Urgent => "urgent", Retreat => "retreat", Action => "action", Speech => "speech", Signs => "signs", Other => "other", Leave => "leave", Daily => "daily" });
scale!(
    /// Who produced a moment intent (Python model|decision|voice|forced|safe).
    IntentSource { Controller => "controller", Npc => "npc", Forced => "forced", Safe => "safe" });
scale!(
    /// Manner of an act.
    Manner { Quiet => "quiet", Loud => "loud", Fast => "fast", Slow => "slow", Careful => "careful", Hard => "hard", Covert => "covert", Insult => "insult" });
scale!(
    /// Addressee groups (Python GROUP_TO).
    AddresseeGroup { All => "all", Own => "own", Unit => "unit", Others => "others" });

impl EndKind {
    /// End kind of a fight end reason.
    pub fn of_fight(r: FightEndReason) -> EndKind {
        match r {
            FightEndReason::Parted => EndKind::Parted,
            FightEndReason::Fled => EndKind::Fled,
            FightEndReason::Won => EndKind::Won,
            FightEndReason::BothOut => EndKind::BothOut,
        }
    }
}

// ---------------------------------------------------------------- acts (s01 3.18)

scale!(
    /// Kind of an entity an act refers to.
    EntityKind { Thing => "thing", Person => "person", Beast => "beast", Place => "place", Substance => "substance", Part => "part", Myself => "self", Text => "text" });
scale!(
    /// Thematic roles (VerbNet-like); the actor is implicit, never a role.
    Role { Patient => "patient", Instrument => "instrument", Material => "material", Source => "source", Destination => "destination", Recipient => "recipient", Place => "place", Manner => "manner", Amount => "amount", Topic => "topic" });
scale!(
    /// Why an act was refused or came to nothing: his body, the thing, the place, the law, the means, a contest
    /// he lost, another who did not agree, words not understood, or a class whose result the world does not
    /// have yet. `World` = the world has a reason he cannot know.
    RefuseReason { Unclear => "unclear", SpeciesCannot => "species.cannot", BodyDown => "body.down", BodyPosture => "body.posture", BodyTired => "body.tired", BodyNoHands => "body.no_hands", BodyWeak => "body.weak", BodyHurt => "body.hurt", ThingNone => "thing.none", ThingNotSeen => "thing.not_seen", ThingNoReach => "thing.no_reach", ThingNoTool => "thing.no_tool", ThingNoMaterial => "thing.no_material", ThingUnfit => "thing.unfit", ThingNotHeld => "thing.not_held", PlaceNoWater => "place.no_water", PlaceNoFire => "place.no_fire", PlaceNoGround => "place.no_ground", PlaceNoRoom => "place.no_room", PlaceDark => "place.dark", PlaceMedium => "place.medium", LawCustody => "law.custody", CostMoney => "cost.money", CostThings => "cost.things", PlaceClosed => "place.closed", PlaceNoRoad => "place.no_road", PlaceLocked => "place.locked", ExitHeld => "exit.held", ExitByLeave => "exit.by_leave", ContestLost => "contest.lost", Already => "already", SpeechNoBreath => "speech.no_breath", SpeechNoWords => "speech.no_words", BodyHeld => "body.held", LawService => "law.service", OtherRefused => "other.refused", PriceUnknown => "price.unknown", NoOutcome => "act.no_outcome", World => "world" });
scale!(
    /// \[NEW\] Where a frame came from.
    FrameSource { Menu => "menu", Free => "free", Npc => "npc", Forced => "forced" });

impl Role {
    /// Manner, Amount and Topic carry a symbol or number; every other role an entity.
    pub fn takes_entity(self) -> bool {
        !matches!(self, Role::Manner | Role::Amount | Role::Topic)
    }
}

impl RefuseReason {
    /// "unclear" costs no time.
    pub fn costs_time(self) -> bool {
        self != RefuseReason::Unclear
    }
}

// ---------------------------------------------------------------- controller view (ARCHITECTURE.md 9.2)

scale!(
    /// Coarse cost band of a menu row.
    CostClass { Instant => "instant", Moments => "moments", Minutes => "minutes", Hours => "hours", Days => "days" });
scale!(
    /// \[NEW\] Part of the day as perceived (scene.day_phase_bounds 0.2, 0.3, 0.7, 0.8 of the local day).
    DayPart { Night => "night", Morning => "morning", Day => "day", Evening => "evening" });
scale!(
    /// \[NEW\] Season as perceived (absent on worlds without seasons).
    Season { Spring => "spring", Summer => "summer", Autumn => "autumn", Winter => "winter" });
scale!(
    /// \[NEW\] Four-step band of a need, pain or stock as felt (no numbers cross the boundary).
    Band4 { None => "none", Mild => "mild", Strong => "strong", Severe => "severe" });
scale!(
    /// \[NEW\] Three-step band of a tie as known to the observer.
    Band3 { Low => "low", Mid => "mid", High => "high" });
scale!(
    /// \[NEW\] Typed speech acts.
    SpeechAct { Statement => "statement", Question => "question", Request => "request", Order => "order", Answer => "answer", Greeting => "greeting", Farewell => "farewell", Threat => "threat", Plea => "plea", Promise => "promise", Refusal => "refusal", Agreement => "agreement", Call => "call", Insult => "insult" });
scale!(
    /// \[NEW\] Gestures.
    GestureKind { Point => "point", Nod => "nod", Shake => "shake", Wave => "wave", Beckon => "beckon", Halt => "halt", Threaten => "threaten", Bow => "bow", Shrug => "shrug", Surrender => "surrender" });
scale!(
    /// \[NEW\] Kinds of non-speech sounds an observer can tell apart.
    SoundKind { Footsteps => "footsteps", Struggle => "struggle", Crash => "crash", Fire => "fire", Water => "water", Animal => "animal", Bell => "bell", Cry => "cry", Wind => "wind", Rain => "rain", Thunder => "thunder", Tool => "tool", Other => "other" });
scale!(
    /// \[NEW\] Kinds of felt contacts (touch, smell, vibration).
    FeltKind { Touch => "touch", Push => "push", Grab => "grab", Hit => "hit", Heat => "heat", Cold => "cold", Wet => "wet", Tremor => "tremor", Smoke => "smoke", Food => "food", Rot => "rot", Blood => "blood", Animal => "animal", Other => "other" });
scale!(
    /// Feeling of an own outcome (s11 Feel, refusals carried separately).
    Feel { Done => "done", DoneSlow => "done_slow", Partial => "partial", Spoiled => "spoiled", Hurt => "hurt", Going => "going", Stopped => "stopped", Refused => "refused" });
scale!(
    /// \[NEW\] A sentence as the condemned is told it.
    SentenceKind { Fine => "fine", Prison => "prison", Death => "death" });
scale!(
    /// \[NEW\] Rank in a levy as the soldier is told it.
    ServiceRank { Private => "private", Sergeant => "sergeant", Captain => "captain" });
scale!(
    /// \[NEW\] Kinds of pending items addressed to the observer.
    PendingKind { Order => "order", Proposal => "proposal", Question => "question", Request => "request", Offer => "offer", Challenge => "challenge" });
scale!(
    /// \[NEW\] Coarse kinds of things seen (not persons).
    ThingClass { Item => "item", Fire => "fire", Door => "door", Exit => "exit", Water => "water", Body => "body", Animal => "animal", Structure => "structure", Trace => "trace" });
scale!(
    /// \[NEW\] Weather as perceived.
    PrecipView { Rain => "rain", Snow => "snow", Sleet => "sleet", Hail => "hail" });
scale!(
    /// \[NEW\] Ambient light as perceived.
    LightView { Dark => "dark", Dim => "dim", HalfShade => "half_shade", Light => "light", Bright => "bright" });
scale!(
    /// \[NEW\] Temperature as felt.
    WarmthView { Freezing => "freezing", Cold => "cold", Cool => "cool", Mild => "mild", Warm => "warm", Hot => "hot" });
scale!(
    /// \[NEW\] Wind as felt.
    WindView { Calm => "calm", Breeze => "breeze", Wind => "wind", Gale => "gale" });

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_round_trip() {
        for p in PlaceKind::ALL {
            assert_eq!(p.key().parse::<PlaceKind>().unwrap(), *p);
            assert_eq!(
                serde_json::to_string(p).unwrap(),
                format!("\"{}\"", p.key())
            );
        }
        assert!("woods".parse::<PlaceKind>().is_err());
        assert_eq!("forest".parse::<PlaceKind>().unwrap(), PlaceKind::Forest);
        assert_eq!(RefuseReason::SpeciesCannot.key(), "species.cannot");
        assert_eq!(
            serde_json::from_str::<RefuseReason>("\"place.medium\"").unwrap(),
            RefuseReason::PlaceMedium
        );
        assert_eq!(MemoryTopic::Myself.key(), "self");
    }

    /// The reasons stand in the order they were added: the old ones keep their place.
    #[test]
    fn refuse_reasons_are_appended() {
        let at = |r: RefuseReason| RefuseReason::ALL.iter().position(|x| *x == r).unwrap();
        assert_eq!(
            at(RefuseReason::LawCustody),
            at(RefuseReason::PlaceMedium) + 1
        );
        let keys: Vec<&str> = RefuseReason::ALL[at(RefuseReason::LawCustody)..]
            .iter()
            .map(|r| r.key())
            .collect();
        assert_eq!(
            keys,
            [
                "law.custody",
                "cost.money",
                "cost.things",
                "place.closed",
                "place.no_road",
                "place.locked",
                "exit.held",
                "exit.by_leave",
                "contest.lost",
                "already",
                "speech.no_breath",
                "speech.no_words",
                "body.held",
                "law.service",
                "other.refused",
                "price.unknown",
                "act.no_outcome",
                "world"
            ]
        );
        for r in RefuseReason::ALL {
            assert_eq!(RefuseReason::from_key(r.key()), Some(*r));
        }
    }

    #[test]
    fn signals_reach_the_sense_that_receives_them() {
        // the same sense and a signal of his own in it: words, though the signals differ
        assert_eq!(
            Signal::Speech.best_level(true, &[Signal::Whistle]),
            HearLevel::Words
        );
        assert_eq!(
            Signal::Gesture.best_level(true, &[Signal::SkinPattern, Signal::Scent]),
            HearLevel::Words
        );
        // the sense alone: that something is meant
        assert_eq!(
            Signal::Scent.best_level(true, &HUMAN_SIGNALS),
            HearLevel::Voice
        );
        // no such sense: nothing, whatever he signals with
        assert_eq!(
            Signal::ElectricSignal.best_level(false, &[Signal::ElectricSignal]),
            HearLevel::None
        );
        assert_eq!(HUMAN_SIGNALS[0].class(), Communication::Speech);
        assert_eq!(Signal::EchoSignal.class(), Communication::Song);
        assert_eq!(Signal::ElectricSignal.class(), Communication::Sign);
        assert_eq!(Signal::Scent.class(), Communication::Chemical);
        // the template human receives what he signals with
        assert!(HUMAN_SIGNALS
            .iter()
            .all(|s| s.sense().human_reach_m() > 0.0));
        assert_eq!(
            Sense::ALL
                .iter()
                .filter(|s| s.human_reach_m() > 0.0)
                .count(),
            3
        );
        for s in Signal::ALL {
            assert!(Sense::ALL.contains(&s.sense()));
            assert_eq!(
                serde_json::to_string(s).unwrap(),
                format!("\"{}\"", s.key())
            );
        }
    }

    #[test]
    fn ordering_is_declaration_order() {
        assert!(SightLevel::Face < SightLevel::Detail);
        assert!(Volume::Whisper < Volume::Shout);
        assert!(Channel::Sight < Channel::Hearing && Channel::Touch < Channel::Vibration);
        assert!(WoundTier::Light < WoundTier::Mortal);
        assert_eq!(FightPhase::ORDER.to_vec(), FightPhase::ALL.to_vec());
    }

    #[test]
    fn levels() {
        let face = PerceptLevel::Sight(SightLevel::Face);
        assert!(at_least(face, PerceptLevel::Sight(SightLevel::Figure)));
        assert!(!at_least(face, PerceptLevel::Sight(SightLevel::Detail)));
        assert!(!at_least(face, PerceptLevel::Hearing(HearLevel::None)));
        assert_eq!(level_rank(Channel::Sight, face).unwrap(), 4);
        assert!(level_rank(Channel::Hearing, face).is_err());
        assert_eq!(
            hear_level(Some("fragments")).unwrap(),
            Some(HearLevel::Voice)
        );
        assert_eq!(hear_level(None).unwrap(), None);
        assert!(hear_level(Some("x")).is_err());
    }

    #[test]
    fn projections() {
        for p in Posture::ALL {
            assert_eq!(p.coarse().fine().coarse(), p.coarse());
            assert_eq!(p.arena(false).body().coarse(), p.coarse());
        }
        assert_eq!(Posture::Swim.arena(true), ArenaPosture::Under);
        assert_eq!(Breath::Gasping.max_volume(), Some(Volume::Undertone));
        assert_eq!(Breath::None.max_volume(), None);
        assert_eq!(ItemSize::of_largest_m(0.02), Some(ItemSize::Tiny));
        assert_eq!(ItemSize::of_largest_m(2.0), Some(ItemSize::Huge));
        assert_eq!(BearingKey::from_relative_deg(0.0), BearingKey::Ahead);
        assert_eq!(BearingKey::from_relative_deg(-90.0), BearingKey::Left);
        assert_eq!(BearingKey::from_relative_deg(180.0), BearingKey::Behind);
        assert_eq!(BearingKey::from_relative_deg(30.0), BearingKey::AheadRight);
    }
}
