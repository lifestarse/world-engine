//! The scene context (w2 2.2): component stores of one running scene, stepped in place.
//!
//! Replaces the Python `SceneWorld` duck typing and the scene-world copy: the world is never copied;
//! systems read and write these stores, and what belongs to the world leaves as `Effect`s.

use crate::config::LinkConfig;
use crate::ids::{ActionId, FireId, LinkId, PortFail, Target};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::body::{Clothing, Wound};
use we_contracts::effect::Effect;
use we_contracts::env::{EnvPoint, PlacePhysics};
use we_contracts::fight::{ActorSheet, FightState, SpeciesCard};
use we_contracts::keys::{GroupId, ItemId, LangId, PlaceId, SideId, SpeciesId, WeaponKey, ZoneId};
use we_contracts::perception::Percept;
use we_contracts::scales::{Breath, FearState, Feel, ItemKind, ItemState, LangLevel, Light, PersonSlot, PlaceKind, Posture, SceneKind, Volume};
use we_core::geo::Xy;
use we_core::id::{ActorId, WorldSeed};
use we_core::rng::{Domain, KeyPart, Stream};
use we_core::time::Instant;
use we_core::units::Compass;

/// RNG domain of every scene stream: `root(seed).domain(DOMAIN_SCENE).sub(scene key)`.
pub const DOMAIN_SCENE: Domain = Domain("links.scene");

/// Percepts of the moment by observer.
pub type Percepts = BTreeMap<ActorId, Vec<Percept>>;

/// What one actor did this moment (w2 3.1 `moves`).
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct MoveRec {
    /// A link action, when the move was one.
    pub action: Option<ActionId>,
    /// A fight move key ("strike", "flee", "surrender", ...).
    pub fight: Option<String>,
    /// A world or family verb ("go", "leave", "run", ...).
    pub verb: Option<String>,
    pub target: Target,
    /// The actor spoke this moment at this volume.
    pub speech: Option<Volume>,
}

/// Moves of the moment by actor.
pub type Moves = BTreeMap<ActorId, MoveRec>;

/// Hunger, thirst and sleep snapshot of a body (w2 3.10).
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct NeedsSnap {
    /// 0..1.
    pub hunger: f64,
    /// 0..1.
    pub thirst: f64,
    /// Hours of sleep debt: awake-equivalent hours over the waking part of a normal day
    /// (`population::sleep_debt_h`); a sleeper has the part not slept off yet.
    pub sleep_debt_h: f64,
}

/// What the creature reaction port and the fight need about a beast (w2 3.11).
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct BeastInfo {
    pub species: Option<SpeciesId>,
    /// What its body can do in a fight (s10 2.8 species_card); None = its species is unknown.
    #[serde(default)]
    pub card: Option<SpeciesCard>,
    pub carnivore: bool,
    /// The species of its diet (s10 2.8 eats); plants are no species of the fauna.
    #[serde(default)]
    pub prey: BTreeSet<SpeciesId>,
    pub eats_humans: bool,
    /// Minute until which the beast is fed (hungry in a fight = alive, a carnivore and full_min <= minute,
    /// `fight::beast_drive`).
    pub full_min: i64,
    pub tame: bool,
    pub restrained: bool,
    pub trapped: bool,
    /// Flight distance, m (beasts.json flee_m).
    pub flee_m: f64,
    /// Speed, m/min.
    pub speed_m_min: f64,
    pub weapons: Vec<WeaponKey>,
    /// Hide armour rows.
    pub hide: Vec<WeaponKey>,
    pub fled: bool,
}

/// One cast member present in the scene.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SceneActor {
    pub id: ActorId,
    /// The check sheet: age, mass, height, conditions, wounds (the scene's copy of the body).
    pub sheet: ActorSheet,
    /// Arena position (None = not on the arena).
    pub pos: Option<Xy>,
    pub facing: Compass,
    pub side: Option<SideId>,
    pub group: Option<GroupId>,
    pub posture: Posture,
    pub alive: bool,
    pub asleep: bool,
    pub unconscious: bool,
    pub bound: bool,
    pub breath: Breath,
    /// Holding the breath (under water or by choice).
    pub breath_held: bool,
    /// Hoarse breathing: gasping, choking or coughing.
    pub hoarse: bool,
    /// Walk speed, m/s, on the ground and in the light of the scene (None = unknown: no walk-based
    /// verb, gap). The host sets it from the body (we-body `locomotion::speed_ms`) before every moment.
    pub walk_ms: Option<f64>,
    /// Run speed, m/s, set like `walk_ms`.
    pub run_ms: Option<f64>,
    /// Hands (None = empty hand); a beast has none.
    pub hands: Vec<Option<ItemId>>,
    pub clothing: Clothing,
    /// Extra radiant heat into the body for its thermal step, W (fire link).
    pub extra_heat_w: f64,
    /// Heat pain 0..1 (API RP 521 pain-time ratio, w2 7.10).
    pub heat_pain: f64,
    pub needs: Option<NeedsSnap>,
    /// Pain 0..1.
    pub pain: f64,
    pub fear: FearState,
    /// Composure 0..100 for morale (\[NEW\]: a trait value; 50 = average).
    pub composure: f64,
    pub langs: Vec<(LangId, LangLevel)>,
    /// Language of the speaker's home (for accents).
    pub home_lang: Option<LangId>,
    /// Native language.
    pub native: Option<LangId>,
    /// Rank and command power (society); command_power > 0 can give orders.
    pub rank: u8,
    pub command_power: f64,
    pub job: Option<String>,
    pub literate: Option<bool>,
    /// Ties to others: (closeness, trust) in -100..100.
    #[serde(with = "we_contracts::validate::pairs")]
    pub ties: BTreeMap<ActorId, (i8, i8)>,
    /// Others this actor knows by face (relation ties).
    #[serde(with = "we_contracts::validate::pairs")]
    pub known: BTreeMap<ActorId, Instant>,
    pub beast: Option<BeastInfo>,
    /// Blood alcohol, g/L.
    pub bac_g_l: f64,
    /// Doses taken this scene, mg by substance.
    pub doses: BTreeMap<String, f64>,
    /// Antidotes taken.
    pub antidotes: Vec<String>,
    /// \[NEW\] Sheltered: wind and rain on the body cut by the cover share (w2 8).
    pub shelter: Option<f64>,
    /// Hearing loss, dB (0 = normal hearing; infinite = deaf): raises the hearing floor (w2 3.7
    /// chase 'hears', 3.8 speech).
    #[serde(default)]
    pub hearing_loss_db: f64,
    /// Swimming speed in still water, m/s (None = unknown: deep water stops the actor in a chase). A host
    /// that knows the body sets it from the body (we-body `locomotion::swim_speed`).
    #[serde(default)]
    pub swim_ms: Option<f64>,
    /// The body as its locomotion sees it (we-body `Body::mover_view`: speed capacity now and healthy,
    /// effort factor), read by the host together with `walk_ms`; the fight moves on it. None = no body behind
    /// the sheet (a creature): the fight reads the sheet alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mover: Option<we_body::locomotion::MoverView>,
    /// Kin terms of others to this actor (what the other is to me), from the world (w2 3.9 address).
    #[serde(default, with = "we_contracts::validate::pairs")]
    pub kin: BTreeMap<ActorId, we_society::kin::KinTerm>,
    /// Monthly income for the status rule (None = unknown).
    #[serde(default)]
    pub income: Option<f64>,
    /// \[NEW\] A simulated world body stands behind this actor: it owns his breath, his head and his
    /// drowning in water, and his blood (w3 3.15), so the fight's body port leaves them alone: it neither bleeds
    /// his sheet nor lets him die of blood loss. False = the fight has no other owner for them (a beast, a
    /// hand-built actor).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub world_body: bool,
}

impl SceneActor {
    /// A standing adult on the arena at 'pos' with an empty two-hand sheet. Age, mass, height and the
    /// speeds are those of a healthy adult on level dry ground: a caller that knows the body sets its own.
    pub fn person(id: ActorId, pos: Xy) -> SceneActor {
        SceneActor {
            id,
            sheet: ActorSheet { actor: id, age_years: 30.0, mass_kg: 70.0, height_m: crate::geom::DEFAULT_HEIGHT_M, sex: None, conditions: BTreeMap::new(), wounds: vec![], blood_lost_l: 0.0, skills: BTreeMap::new(), body: we_contracts::fight::BodyState::default() },
            pos: Some(pos),
            facing: Compass::new(0.0),
            side: None,
            group: None,
            posture: Posture::Stand,
            alive: true,
            asleep: false,
            unconscious: false,
            bound: false,
            breath: Breath::Even,
            breath_held: false,
            hoarse: false,
            walk_ms: Some(1.4),
            run_ms: Some(4.0),
            hands: vec![None, None],
            clothing: Clothing { clo: 1.0, hold_kg: 1.5, dry_kg: 1.5, worn: true, ..Clothing::default() },
            extra_heat_w: 0.0,
            heat_pain: 0.0,
            needs: None,
            pain: 0.0,
            fear: FearState::Steady,
            composure: 50.0,
            langs: vec![],
            home_lang: None,
            native: None,
            rank: 0,
            command_power: 0.0,
            job: None,
            literate: None,
            ties: BTreeMap::new(),
            known: BTreeMap::new(),
            beast: None,
            bac_g_l: 0.0,
            doses: BTreeMap::new(),
            antidotes: vec![],
            shelter: None,
            hearing_loss_db: 0.0,
            swim_ms: Some(0.8), // [unverified] leisure breaststroke of an untrained adult
            mover: None,
            kin: BTreeMap::new(),
            income: None,
            world_body: false,
        }
    }
    pub fn height_m(&self) -> f64 {
        if self.sheet.height_m > 0.0 {
            self.sheet.height_m
        } else {
            crate::geom::DEFAULT_HEIGHT_M
        }
    }
    pub fn r_body(&self) -> f64 {
        crate::geom::body_radius_m(self.height_m())
    }
    /// Alive, awake, conscious and on the arena.
    pub fn able(&self) -> bool {
        self.alive && !self.asleep && !self.unconscious && self.pos.is_some()
    }
    pub fn lying(&self) -> bool {
        matches!(self.posture, Posture::LieDown | Posture::LieUp)
    }
    pub fn free_hands(&self) -> usize {
        self.hands.iter().filter(|h| h.is_none()).count()
    }
    pub fn holds(&self, i: ItemId) -> bool {
        self.hands.contains(&Some(i))
    }
    pub fn wound_ids(&self) -> Vec<we_contracts::keys::WoundId> {
        self.sheet.wounds.iter().map(|w| w.id).collect()
    }
    pub fn wounds(&self) -> &[Wound] {
        &self.sheet.wounds
    }
}

/// A thing present in the scene (w2 2.6 items, gear registry view).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SceneItem {
    pub id: ItemId,
    /// Catalogue spec ("torch", "candle", "plank", "flask", "sword", ...).
    pub spec: String,
    pub kind: ItemKind,
    pub mass_kg: f64,
    pub holder: Option<ActorId>,
    pub slot: Option<PersonSlot>,
    /// On the ground (arena metres).
    pub at: Option<Xy>,
    pub state: ItemState,
    /// Material key ("timber", "paper", "cotton", "wool", "steel", ...).
    pub material: Option<String>,
    /// Wet without a known soak is an unknown water share (refused before rolls).
    pub wet: bool,
    /// Water soaked into the item, kg.
    pub soak_kg: Option<f64>,
    pub burn_min: Option<f64>,
    pub lumen: Option<f64>,
    pub length_m: Option<f64>,
    /// Capacity, L (containers).
    pub cap_l: Option<f64>,
    /// Water units (1 unit = 1 kg) held.
    pub water_units: u32,
    /// Hands needed to hold.
    pub grips: u8,
    pub weapon: Option<WeaponKey>,
    /// Firewood (fuel for kindle and feed).
    pub firewood: bool,
    /// Burns as a self-fuel torch.
    pub torch: bool,
    /// A closed light (lantern): light, no heat, no plume.
    pub closed_light: bool,
    pub worn: bool,
    /// Substance key of a drinkable or a remedy (looked up in config.substances).
    pub substance: Option<String>,
    /// Temperature of the content, C.
    pub temp_c: Option<f64>,
}

impl SceneItem {
    pub fn new(id: ItemId, spec: &str, kind: ItemKind, mass_kg: f64) -> SceneItem {
        SceneItem { id, spec: spec.to_string(), kind, mass_kg, holder: None, slot: None, at: None, state: ItemState::Whole, material: None, wet: false, soak_kg: None, burn_min: None, lumen: None, length_m: None, cap_l: None, water_units: 0, grips: 1, weapon: None, firewood: false, torch: false, closed_light: false, worn: false, substance: None, temp_c: None }
    }
    /// A scene item of a world item (we-world request pass 4, w3 3.13): id, spec, kind, mass,
    /// state, grips and soak of the record; the holder ('holder', else the record's person holder)
    /// and the person slot (worn when the slot is Worn); a place item lies at its position; a
    /// weapon gets the weapon key of its spec; a "torch" burns as a self-fuel torch. A wet record
    /// with a soak figure carries that water (else its water share is unknown).
    pub fn from_item(it: &we_contracts::items::Item, holder: Option<ActorId>) -> SceneItem {
        let spec = it.spec.as_str();
        let mut x = SceneItem::new(it.id, spec, it.kind, it.mass_kg);
        x.holder = holder.or_else(|| it.at.holder_actor());
        match &it.at {
            we_contracts::items::ItemAt::Person { slot, .. } => {
                x.slot = Some(*slot);
                x.worn = *slot == PersonSlot::Worn;
            }
            we_contracts::items::ItemAt::Place { pos, .. } => x.at = *pos,
        }
        x.state = it.state;
        x.wet = it.state == ItemState::Wet;
        if x.wet {
            x.soak_kg = it.soak;
        }
        x.grips = it.grips;
        if it.kind == ItemKind::Weapon {
            x.weapon = WeaponKey::new(spec).ok();
        }
        x.torch = spec == "torch";
        x
    }
    pub fn lit(&self) -> bool {
        self.state == ItemState::Lit
    }
    pub fn in_bag(&self) -> bool {
        self.slot == Some(PersonSlot::Bag)
    }
    /// Water share of the item: Some(0) dry, Some(soak/mass) wet with a soak, None wet without one.
    pub fn water_share(&self) -> Option<f64> {
        if !self.wet {
            return Some(0.0);
        }
        let s = self.soak_kg?;
        Some(if self.mass_kg > 0.0 { s / self.mass_kg } else { 0.0 })
    }
}

/// Why a fire went out.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FireOutCause {
    SourceOut,
    BurntOut,
    OutRain,
    Quenched,
}

/// Cause of a death in a scene.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeathCause {
    Rubble,
    Drowned,
    CarriedAway,
    Pyroclastic,
    Buried,
    Lightning,
    Fire,
    Wounds,
    Other(String),
}

/// One-shot fire lines (replaces Russian text, w2 3.4).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FireLine {
    FromBehindDoor,
    BehindWall,
    Flashover,
    SmokeFills,
}

/// Scene event kinds (w2 2.4).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SceneEventKind {
    FireOut { fire: FireId, cause: FireOutCause },
    FireSpread { fire: FireId },
    FireLit { fire: FireId },
    Burned { degree: u8 },
    CoDown,
    FireLine(FireLine),
    FearShaken,
    FearPanic,
    Hazard { kind: String, event: String },
    Death { cause: DeathCause },
    ChestCompression { ventilation: f64, seconds: f64 },
    KnockedDown,
    Caught,
    GotAway,
    BackExposed,
    /// A member left his rank (w2 3.7).
    RankLeft { side: SideId, rank: u32, file: u32 },
    /// A front gap was taken from behind; the filler walks there.
    GapFilled { side: SideId, rank: u32, file: u32 },
    DoorJam,
    ZonePacked { zone: ZoneId },
    ZoneContested { zone: ZoneId },
    ZoneTaken { side: SideId },
    Touch,
    Woke,
    OrderGiven,
    Addressed { kind: String },
    Captive { state: String },
    LawCase { offence: String },
    ProcessDone { kind: String },
    /// A fight row (s10 event): its code, and the fight's own data on it: forced (a forced-phase row),
    /// the weapon used, the body part struck, and the cause the fight gave (of a death, a faint, a sinking).
    Fight {
        code: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        forced: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        weapon: Option<WeaponKey>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        part: Option<we_core::scale::BodyPart>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cause: Option<String>,
    },
    Gesture,
    Drank,
}

/// An event of a scene moment.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SceneEvent {
    pub kind: SceneEventKind,
    pub actor: Option<ActorId>,
    pub target: Target,
    pub moment: u32,
    /// Public (everybody sees it) or private to the actor.
    pub public: bool,
}

impl SceneEvent {
    pub fn new(kind: SceneEventKind, actor: Option<ActorId>, moment: u32) -> SceneEvent {
        SceneEvent { kind, actor, target: Target::None, moment, public: true }
    }
    pub fn on(mut self, t: Target) -> SceneEvent {
        self.target = t;
        self
    }
    pub fn private(mut self) -> SceneEvent {
        self.public = false;
        self
    }
}

/// An offered action row (w2 2.3).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct OfferRow {
    pub action: ActionId,
    pub target: Target,
}

/// An intent to apply a link action.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Intent {
    pub action: ActionId,
    pub target: Target,
    pub volume: Option<Volume>,
    pub amount: Option<f64>,
    /// \[NEW\] Seconds of the hand work of draw and stow for the body of the actor as he is now, set by the
    /// host for these two (the links do not see the world's body, w2 3.12). None = not known.
    pub hands: Option<crate::timing::HandSeconds>,
}

impl Intent {
    pub fn new(action: ActionId, target: Target) -> Intent {
        Intent { action, target, volume: None, amount: None, hands: None }
    }
}

/// Delegation of an action to another path.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Delegate {
    Fight { move_key: String, target: Option<ActorId> },
    Go { place: PlaceId },
    Speech { volume: Volume },
}

/// Result of applying an action.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct ActionResult {
    pub done: bool,
    pub target: Target,
    pub public: Option<SceneEventKind>,
    pub feel: Option<Feel>,
    pub reason: Option<PortFail>,
    pub seconds: Option<f64>,
    pub delegate: Option<Delegate>,
}

impl ActionResult {
    pub fn done(feel: Feel) -> ActionResult {
        ActionResult { done: true, feel: Some(feel), ..Default::default() }
    }
    pub fn refused(why: PortFail) -> ActionResult {
        ActionResult { done: false, feel: Some(Feel::Refused), reason: Some(why), ..Default::default() }
    }
    pub fn going() -> ActionResult {
        ActionResult { done: false, feel: Some(Feel::Going), ..Default::default() }
    }
    pub fn on(mut self, t: Target) -> ActionResult {
        self.target = t;
        self
    }
}

/// A missing input a link met (w2 5: never agent input). The world copies every row into its permanent gap
/// ledger as `core.gap`, so a refusal the rules ask for or a mark of a link's own does not belong here.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Diag {
    pub link: LinkId,
    pub code: String,
    pub subject: String,
}

/// The raw fight facts of a moment, consumed by the body link (w2 3.10).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RawFightFact {
    pub code: String,
    pub actor: Option<ActorId>,
    /// Whom the fact threatens: the target of a strike; for `swept` and `into_water` the body in the water, who
    /// is the actor too.
    pub target: Option<ActorId>,
    pub weapon: Option<WeaponKey>,
    /// Hit probability of the strike (0..1), when known.
    pub p_hit: Option<f64>,
    /// Water depth of a swept / into-water fact; None = unknown.
    pub depth_m: Option<f64>,
    /// Speed of its current, known also when its direction is not; None = no depth, so no water told of.
    pub flow_ms: Option<f64>,
    /// Target aware of the attack (miss / parry / dodge count only then).
    pub aware: bool,
}

/// The scene: identity, clock, geometry, environment, cast, and every component store.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Scene {
    pub key: String,
    pub kind: SceneKind,
    pub place: PlaceId,
    pub place_kind: Option<PlaceKind>,
    /// Places with the same parent (fire spread, recognition of the building).
    pub siblings: Vec<(PlaceId, PlaceKind, Option<f64>, bool)>,
    pub light: Light,
    pub seed: WorldSeed,
    /// The only randomness source of the scene (keyed draws only; never stateful).
    pub rng: Stream,
    pub start: Instant,
    /// World minute at the start of the current moment.
    pub minute: i64,
    pub seconds: f64,
    pub step_s: f64,
    pub moment: u32,
    /// Square arena side, m.
    pub side_m: f64,
    pub door_xy: Option<Xy>,
    pub door_open: bool,
    pub indoors: bool,
    pub env: Option<EnvPoint>,
    pub outside: Option<EnvPoint>,
    /// O2 partial pressure at the place, bar (None = unknown: open flame allowed + gap).
    pub o2_bar: Option<f64>,
    /// Air pressure at the place, bar. None = unknown: what needs it (the boiling point of water, the
    /// oxygen share, smoke, flame height) is not computed and leaves a gap (`fire.no_air_pressure`).
    pub air_bar: Option<f64>,
    /// Gravity of the planet, m/s2.
    pub gravity: f64,
    /// Specific gas constant of the planet's dry air, J/(kg K).
    pub r_dry: f64,
    /// Heat capacity of the planet's air at constant pressure, J/(kg K).
    pub cp_j_kg_k: f64,
    /// Sunlight above the air at the planet's mean distance from its star, W/m2.
    pub sun_w_m2: f64,
    /// Local standard minute of the day (for meals and hearths).
    pub local_min: Option<f64>,
    /// Technology tier of the place (hearths and lights).
    pub tech: we_contracts::genesis::TechTier,
    /// Settlement of the scene (hazard ledger lookups).
    pub site: Option<we_core::id::SiteId>,
    /// Tags of the scene place ("kitchen", "home", ...).
    pub place_tags: std::collections::BTreeSet<String>,
    /// The dwelling of the place has a kitchen elsewhere.
    pub dwelling_kitchen: bool,
    /// The scene is on the road (a camp).
    pub in_transit: bool,
    /// Items used up during the scene (fold back to the registry).
    pub consumed: Vec<ItemId>,
    pub config: LinkConfig,
    #[serde(with = "we_contracts::validate::pairs")]
    pub actors: BTreeMap<ActorId, SceneActor>,
    pub items: BTreeMap<ItemId, SceneItem>,
    pub fight: Option<FightState>,
    pub fire: crate::fire::FireScene,
    pub water: crate::water::WaterScene,
    pub space: crate::space::SpaceState,
    pub perception: crate::perception::PerceptionState,
    pub society: crate::society::SocietyScene,
    pub hazards: crate::hazards::HazardScene,
    /// Morale inputs from the world (stress, morale config) for the fight's morale port.
    #[serde(default, skip_serializing_if = "crate::fight::MoraleScene::is_empty")]
    pub morale: crate::fight::MoraleScene,
    pub knowledge: crate::knowledge::KnowledgeScene,
    pub touch: crate::touch::TouchState,
    pub body: crate::body::BodyScene,
    pub processes: crate::process::ProcessRunner,
    /// Battle background noise sources (perception link).
    pub bg_sources: Vec<we_contracts::perception::BgSound>,
    pub fight_facts: Vec<RawFightFact>,
    /// Attack records of the fight moments not yet taken by the world (p6 8.1: the engine's attack
    /// ledger; the world layer moves them into `WorldState.attacks` after every resolved moment and
    /// when the scene closes).
    #[serde(default, skip_serializing_if = "we_checks::combat::AttackLedger::is_empty")]
    pub attacks: we_checks::combat::AttackLedger,
    /// Every event of the scene (end rule "event").
    pub events: Vec<SceneEvent>,
    /// Effects for the world, applied by the world layer at moment or scene end.
    pub effects: Vec<Effect>,
    /// The gaps of the scene (`Scene::gap`).
    pub diag: Vec<Diag>,
}

impl Scene {
    /// A scene of a kind at a place with a square arena, in the air and gravity of that place
    /// (`WorldOracles::place`) and under the sunlight of its planet (W/m2 above the air).
    #[allow(clippy::too_many_arguments)]
    pub fn new(seed: WorldSeed, key: &str, kind: SceneKind, place: PlaceId, start: Instant, step_s: f64, side_m: f64, physics: &PlacePhysics, sun_w_m2: f64) -> Scene {
        Scene {
            key: key.to_string(),
            kind,
            place,
            place_kind: None,
            siblings: vec![],
            light: Light::Outdoor,
            seed,
            rng: scene_stream(seed, key),
            start,
            minute: start.minute().0,
            seconds: 0.0,
            step_s,
            moment: 0,
            side_m,
            door_xy: Some(Xy::new(side_m, side_m / 2.0)),
            door_open: true,
            indoors: false,
            env: None,
            outside: None,
            o2_bar: Some(physics.o2_bar),
            air_bar: Some(physics.pressure_bar),
            gravity: physics.gravity_ms2,
            r_dry: physics.r_dry,
            cp_j_kg_k: physics.cp_j_kg_k,
            sun_w_m2,
            local_min: None,
            tech: we_contracts::genesis::TechTier::DEFAULT,
            site: None,
            place_tags: Default::default(),
            dwelling_kitchen: false,
            in_transit: false,
            consumed: vec![],
            config: LinkConfig::default(),
            actors: BTreeMap::new(),
            items: BTreeMap::new(),
            fight: None,
            fire: Default::default(),
            water: Default::default(),
            space: Default::default(),
            perception: Default::default(),
            society: Default::default(),
            hazards: Default::default(),
            morale: Default::default(),
            knowledge: Default::default(),
            touch: Default::default(),
            body: Default::default(),
            processes: Default::default(),
            bg_sources: vec![],
            fight_facts: vec![],
            attacks: Default::default(),
            events: vec![],
            effects: vec![],
            diag: vec![],
        }
    }

    /// The physics of the place as one value; None while its pressure or its oxygen is unknown.
    pub fn physics(&self) -> Option<PlacePhysics> {
        Some(PlacePhysics { gravity_ms2: self.gravity, pressure_bar: self.air_bar?, o2_bar: self.o2_bar?, r_dry: self.r_dry, cp_j_kg_k: self.cp_j_kg_k })
    }

    /// Keyed stream under the scene stream.
    pub fn key_stream(&self, parts: impl KeyPart) -> Stream {
        self.rng.sub(parts)
    }
    /// Keyed uniform draw in [0, 1).
    pub fn unit(&self, parts: impl KeyPart) -> f64 {
        self.rng.sub(parts).unit("u")
    }
    /// Keyed d100 (1..=100).
    pub fn d100(&self, parts: impl KeyPart) -> u32 {
        self.rng.sub(parts).die("d100", 100)
    }

    /// Records a missing input once per (link, code, subject); it reaches the world's gap ledger.
    pub fn gap(&mut self, link: LinkId, code: &str, subject: impl std::fmt::Display) {
        let d = Diag { link, code: code.to_string(), subject: subject.to_string() };
        if !self.diag.contains(&d) {
            self.diag.push(d);
        }
    }
    /// Test assertion only: the diagnostics are a log, rules never read them back.
    #[cfg(test)]
    pub(crate) fn has_gap_for(&self, code: &str, subject: impl std::fmt::Display) -> bool {
        let sub = subject.to_string();
        self.diag.iter().any(|d| d.code == code && d.subject == sub)
    }
    /// Test assertion only, see `has_gap_for`.
    #[cfg(test)]
    pub(crate) fn has_gap(&self, code: &str) -> bool {
        self.diag.iter().any(|d| d.code == code)
    }

    pub fn actor(&self, a: ActorId) -> Option<&SceneActor> {
        self.actors.get(&a)
    }
    pub fn actor_mut(&mut self, a: ActorId) -> Option<&mut SceneActor> {
        self.actors.get_mut(&a)
    }
    /// Actors on the arena (present now), id order.
    pub fn present(&self) -> Vec<ActorId> {
        self.actors.values().filter(|a| a.pos.is_some()).map(|a| a.id).collect()
    }
    pub fn pos(&self, a: ActorId) -> Option<Xy> {
        self.actors.get(&a).and_then(|x| x.pos)
    }
    pub fn dist(&self, a: ActorId, b: ActorId) -> Option<f64> {
        Some(self.pos(a)?.dist(self.pos(b)?))
    }
    /// Air temperature at the scene (env), None = unknown.
    pub fn air_c(&self) -> Option<f64> {
        self.env.as_ref().map(|e| e.air_c)
    }
    pub fn lux(&self) -> Option<f64> {
        self.env.as_ref().map(|e| e.lux)
    }
    /// Fight is live.
    pub fn fight_live(&self) -> bool {
        self.fight.as_ref().is_some_and(|f| f.active_sides().len() >= 2)
    }
    /// Advances the scene clock by one moment.
    pub fn advance_clock(&mut self) {
        self.moment += 1;
        // w3 invariant 1: t_s = moment * step_s, never accumulated (no drift for non-integer steps).
        self.seconds = f64::from(self.moment) * self.step_s;
        self.minute = self.start.minute().0 + (self.seconds / 60.0).floor() as i64;
    }
    /// Pushes an event to the scene log and returns it.
    pub fn emit(&mut self, e: SceneEvent) -> SceneEvent {
        self.events.push(e.clone());
        e
    }
    /// Sets an actor's position (clamped) and mirrors it into the fight arena.
    pub fn set_pos(&mut self, a: ActorId, p: Xy) {
        let p = crate::geom::clamp_arena(p, self.side_m);
        if let Some(x) = self.actors.get_mut(&a) {
            x.pos = Some(p);
        }
        if let Some(f) = self.fight.as_mut() {
            if f.arena.pos.contains_key(&a) {
                f.arena.pos.insert(a, p);
            }
        }
    }
    /// The nearest other present actor.
    /// Nearest other actor on the arena that passes 'keep', with its distance (ties by id).
    pub fn nearest_where(&self, a: ActorId, keep: impl Fn(&SceneActor) -> bool) -> Option<(ActorId, f64)> {
        let me = self.pos(a)?;
        let mut best: Option<(f64, ActorId)> = None;
        for o in self.actors.values() {
            if o.id == a || !keep(o) {
                continue;
            }
            if let Some(p) = o.pos {
                let d = me.dist(p);
                if best.is_none_or(|(bd, bid)| d < bd || (d == bd && o.id < bid)) {
                    best = Some((d, o.id));
                }
            }
        }
        best.map(|(d, id)| (id, d))
    }
    pub fn nearest_other(&self, a: ActorId) -> Option<ActorId> {
        let me = self.pos(a)?;
        let mut best: Option<(f64, ActorId)> = None;
        for o in self.actors.values() {
            if o.id == a {
                continue;
            }
            if let Some(p) = o.pos {
                let d = me.dist(p);
                if best.is_none_or(|(bd, bid)| d < bd || (d == bd && o.id < bid)) {
                    best = Some((d, o.id));
                }
            }
        }
        best.map(|(_, id)| id)
    }
    /// Items held in the hands of an actor.
    pub fn held_items(&self, a: ActorId) -> Vec<ItemId> {
        self.actors.get(&a).map(|x| x.hands.iter().flatten().copied().collect()).unwrap_or_default()
    }
    /// Removes an item from the scene (consumed): out of hands, recorded for fold-back.
    pub fn consume(&mut self, i: ItemId) {
        if let Some(it) = self.items.remove(&i) {
            if let Some(h) = it.holder {
                if let Some(a) = self.actors.get_mut(&h) {
                    for slot in a.hands.iter_mut() {
                        if *slot == Some(i) {
                            *slot = None;
                        }
                    }
                }
            }
            self.consumed.push(i);
        }
    }
    /// Items an actor carries (any slot), id order.
    pub fn carried_items(&self, a: ActorId) -> Vec<ItemId> {
        self.items.values().filter(|i| i.holder == Some(a)).map(|i| i.id).collect()
    }
}

/// The scene stream of (world seed, scene key) (w2 5 "Scene stream").
pub fn scene_stream(seed: WorldSeed, key: &str) -> Stream {
    Stream::root(seed).domain(DOMAIN_SCENE).sub(key)
}
