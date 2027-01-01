//! `WorldState` (struct of tables, ARCHITECTURE.md 8.2) and the `Person` aggregate.
use crate::det::person_id;
use crate::error::{bad, SimError, SimResult};
use crate::events::SimEvent;
use crate::law::SocietyStore;
use crate::life;
use crate::oracles::WorldOracles;
use crate::polity::{PolityNow, SquadMembership};
use crate::time::SiteDay;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_body::body::{Body, StepCtx};
use we_contracts::env::GroundHarm;
use we_contracts::genesis::TechTier;
use we_contracts::items::Item;
use we_contracts::keys::{ControllerId, GoodId, LangId, PolityId, ProvinceId, SpeciesId};
use we_contracts::larder::Market;
use we_contracts::lump::{Lump, MatterBook, Sink};
use we_contracts::polity::SiteReason;
use we_contracts::scales::{LangLevel, Sex};
use we_contracts::world::{PlanetRef, SpeciesCount};
use we_core::canon::{self, Hash128};
use we_core::gap::{Gap, GapLog};
use we_core::id::{
    ActorId, CreatureId, IdAlloc, ItemId, PersonId, PlaceId, SceneId, SiteId, WorldSeed,
};
use we_core::sched::{Agenda, Lod, Phase};
use we_core::store::Table;
use we_core::time::{DayClock, Epoch, Instant, LocalDay, Span};
use we_core::units::Money;
use we_mind::agency::queue::{Plan, WhereLabel};
use we_mind::person::money::Accounts;
use we_mind::person::ties::Tie;
use we_mind::{Econ, MindState, ObligationStore, TieBook};
use we_society::civ::crafts::Held;

/// Phase of NPC wake-ups on the agenda.
pub const PHASE_WAKE: Phase = Phase(10);

/// Relation to the household head (w1 2 `Relation`); kinship proper is a graph in we-society.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Relation {
    Head,
    Mother,
    Father,
    Brother,
    Sister,
    Grandmother,
    Grandfather,
    Husband,
    /// \[NEW\] Symmetric of `Husband` (requests/we-world.md pass 5).
    Wife,
    /// \[NEW\] A spouse whose sex is not implied by the word.
    Spouse,
    Partner,
    Son,
    Daughter,
    /// \[NEW\] The child of a child of the head.
    Grandson,
    Granddaughter,
    Cousin,
    Acquaintance,
    Neighbor,
    Landlord,
    Courier,
    Colleague,
    Soldier,
}

impl Relation {
    /// Starting closeness and trust towards the head (w1 3.13 `ties.START`) \[unverified\].
    pub fn tie_start(self) -> (i8, i8) {
        match self {
            Relation::Head => (0, 0),
            Relation::Mother | Relation::Father => (70, 80),
            Relation::Son | Relation::Daughter => (80, 70),
            Relation::Grandson | Relation::Granddaughter => (75, 70),
            Relation::Husband | Relation::Wife | Relation::Spouse | Relation::Partner => (75, 75),
            Relation::Brother | Relation::Sister => (55, 60),
            Relation::Grandmother | Relation::Grandfather => (50, 65),
            Relation::Cousin => (30, 40),
            Relation::Colleague => (15, 25),
            Relation::Neighbor => (10, 20),
            Relation::Landlord => (0, 15),
            Relation::Acquaintance => (5, 10),
            Relation::Courier | Relation::Soldier => (0, 0),
        }
    }
    /// The sex a relation word implies \[NEW\]; None when the word does not say.
    pub fn implied_sex(self) -> Option<Sex> {
        match self {
            Relation::Mother
            | Relation::Sister
            | Relation::Grandmother
            | Relation::Wife
            | Relation::Daughter
            | Relation::Granddaughter => Some(Sex::Female),
            Relation::Father
            | Relation::Brother
            | Relation::Grandfather
            | Relation::Husband
            | Relation::Son
            | Relation::Grandson => Some(Sex::Male),
            _ => None,
        }
    }
    /// A married or cohabiting partner of the household head.
    pub fn is_partner(self) -> bool {
        matches!(
            self,
            Relation::Husband | Relation::Wife | Relation::Spouse | Relation::Partner
        )
    }
}

/// Who drives a person (ARCHITECTURE.md 9).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ControlKind {
    #[default]
    Npc,
    External(ControllerId),
}

/// Stored origin of a person (w1 3.17, 8.5: derived once at creation and stored).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Origin {
    /// Natural keys of mother and father (real persons or virtual ancestors "anc:<key>:m|f").
    pub parents: [String; 2],
    pub born_province: Option<ProvinceId>,
    pub born_site: Option<SiteId>,
    pub native: Vec<LangId>,
}

/// Command of one language (w1 3.26.2).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LangSkill {
    pub lang: LangId,
    pub level: LangLevel,
    pub accent: bool,
}

/// Identity and life dates (w1 2 `PersonCore`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PersonCore {
    pub id: PersonId,
    /// Natural key the id was derived from.
    pub natural: String,
    pub name: Option<String>,
    pub species: Option<SpeciesId>,
    pub sex: Option<Sex>,
    pub born: Instant,
    /// Scheduled natural death; overwritten with the actual time on a violent death. Never observable.
    pub dies: Instant,
    pub alive: bool,
    /// Where he is; while `ext.journey` is set, the settlement he left. Ask `Person::is_at` for presence,
    /// `Person::home_site` for belonging.
    pub site: SiteId,
    pub relation: Option<Relation>,
    /// Head of the household this person was created for.
    pub head: Option<PersonId>,
    pub origin: Option<Origin>,
    pub occupation: Option<String>,
    /// \[NEW\] Mother and father, by id. Kept when that person is not in the world (died before anybody saw him,
    /// or a virtual ancestor).
    #[serde(default)]
    pub mother: Option<PersonId>,
    #[serde(default)]
    pub father: Option<PersonId>,
    /// \[NEW\] Variant of the names request the given name came from (`vital::name_person`).
    #[serde(default)]
    pub name_variant: u16,
    /// \[NEW\] The given name alone; None = not named by the name service.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub given: Option<String>,
    /// \[NEW\] The head this person followed as head of the household (a house keeps the name of its first head).
    #[serde(default)]
    pub succeeded: Option<PersonId>,
    /// \[NEW\] Lives in the town part of the settlement, not in the country around it.
    pub in_town: bool,
    /// \[NEW\] Lives under the roof of the head although the relation alone does not say so.
    #[serde(default)]
    pub lives_in: bool,
}

impl PersonCore {
    /// Age in standard years at `at`.
    pub fn age_years(&self, at: Instant) -> f64 {
        (at.since(self.born).as_minutes_floor().max(0)) as f64
            / we_core::time::MINUTES_PER_YEAR as f64
    }
    /// \[NEW\] Years lived up to `now`: the age of the living, the age at death of the dead (`dies` is the actual
    /// instant once `alive` is false).
    pub fn lived_years(&self, now: Instant) -> f64 {
        self.age_years(if self.alive { now } else { self.dies })
    }
}

/// \[NEW\] Bearing a child (`vital`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Maternity {
    Pregnant {
        father: PersonId,
        conceived: Instant,
        due: Instant,
    },
    /// The pains have begun; the child comes at `due`.
    Labour { father: PersonId, due: Instant },
    /// After a birth: no new conception before `until`.
    Nursing { child: PersonId, until: Instant },
}

/// \[NEW\] What the hours without a decision still owe to the daily pass and to the body.
#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct OffHours {
    /// World minutes \[from, to) that passed without a decision (`daily::pass_off_screen`), ascending, not settled yet.
    pub spans: Vec<(i64, i64)>,
    /// What the body eats at its next step: the energy that left the larders for this eater, kcal.
    pub kcal: u32,
    /// The water of that food, ml.
    pub water_ml: u32,
    /// Its dry matter, mg.
    #[serde(default)]
    pub dry_mg: u32,
    /// Off-screen meals of the running local day.
    pub had: u32,
    /// Off-screen meals of the running local day nobody could pay.
    pub missed: u32,
    /// Meals a dear month lacks that the body has not gone without yet (`daily::go_short`).
    pub short: u32,
}

impl OffHours {
    /// The minutes \[from, to) went by off screen.
    pub fn add(&mut self, from: i64, to: i64) {
        if from >= to {
            return;
        }
        match self.spans.last_mut() {
            Some(l) if from <= l.1 => l.1 = l.1.max(to),
            _ => self.spans.push((from, to)),
        }
    }
    pub fn holds(&self, m: i64) -> bool {
        self.spans.iter().any(|(a, b)| *a <= m && m < *b)
    }
    /// How many of the minutes \[from, to) went by off screen.
    pub fn within(&self, from: i64, to: i64) -> i64 {
        self.spans
            .iter()
            .map(|(a, b)| ((*b).min(to) - (*a).max(from)).max(0))
            .sum()
    }
    /// The end of the span that holds `m`.
    pub fn end_of(&self, m: i64) -> Option<i64> {
        self.spans
            .iter()
            .find(|(a, b)| *a <= m && m < *b)
            .map(|(_, b)| *b)
    }
    /// Nothing went by after `to`: he had died.
    pub fn cut(&mut self, to: i64) {
        self.spans.retain(|(a, _)| *a < to);
        if let Some(l) = self.spans.last_mut() {
            l.1 = l.1.min(to);
        }
    }
    /// The local day that ends at `to` is settled.
    pub fn settle(&mut self, to: i64) {
        self.spans.retain(|(_, b)| *b > to);
        if let Some(f) = self.spans.first_mut() {
            f.0 = f.0.max(to);
        }
        (self.had, self.missed) = (0, 0);
    }
}

/// \[NEW\] A journey between two settlements, under way until `arrive`. Who dies on it leaves it (`Stray.road_to`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Journey {
    pub from: SiteId,
    pub to: SiteId,
    pub depart: Instant,
    /// A whole minute.
    pub arrive: Instant,
    pub km: f64,
    pub mode: we_contracts::scales::TravelMode,
    /// His pace while he walks, m/s; None = he is carried.
    pub walk_ms: Option<f64>,
    /// Up to where the road has been lived (`daily::road::settle`).
    pub lived: Instant,
}

/// \[NEW\] What stays at the settlement a person belongs to while he is away from it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LeftHome {
    pub site: SiteId,
    /// Local day of `site` on which he left.
    pub since: LocalDay,
    pub address: Option<we_contracts::space::Address>,
    pub home: Option<PlaceId>,
    pub displaced: Option<crate::wide::Displaced>,
    pub job: Option<we_mind::person::work::Job>,
    pub lease: Option<we_mind::person::money::Home>,
}

/// Person state owned by we-sim next to we-mind's `Plan` (w1 2 `Plan`, bug 7.14: positions are state).
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct PlanExt {
    pub home: Option<PlaceId>,
    /// \[NEW\] He keeps the purse of a new household whose home has no things yet (`home_goods::furnish_new`).
    #[serde(default)]
    pub furnish: bool,
    pub squad: Option<SquadMembership>,
    /// \[NEW\] The kit of the country this person holds (`polity::issue_kit`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issued: Option<crate::polity::IssuedKit>,
    /// \[NEW\] Pregnant or nursing; None = neither.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maternity: Option<Maternity>,
    /// \[NEW\] Off screen: who sees to his wounds next, and when (`care::live_cared`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aid: Option<crate::care::Aid>,
    /// \[NEW\] When he warmed himself at a fire since his body was last stepped, and the heat he took, W/m2.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub by_fire: Vec<(Instant, Instant, f64)>,
    /// Minutes of the last meal, drink, wake-up, wash and talk (inputs of the NPC view, w1 3.14).
    pub last_meal: i64,
    pub last_drink: i64,
    pub woke: i64,
    /// End, in minutes of the body's clock, of the last sleep the off-screen day gave this person
    /// (`daily::live_until`). Only that sleep is broken off when a controller is asked (DECISIONS.md 35).
    #[serde(default)]
    pub night_until: Option<f64>,
    pub last_wash: i64,
    pub last_talk: i64,
    /// End of the last action this person performed (w1 3.15 `onscreen_m`).
    pub onscreen: Option<Instant>,
    /// \[NEW\] (DECISIONS 66) From when on this person has decided for itself: since it came into the world,
    /// or since the end of the last hours that went by without a decision (`daily::pass_off_screen`). A shift that
    /// began before is not judged (`work::judge_day`). Custody does not move it: `law::Captive` keeps its hours.
    pub acts_from: Instant,
    /// \[NEW\] What the hours without a decision still owe to the daily pass and to the body.
    pub off: OffHours,
    /// \[NEW\] What kept this person from the work of a local day (`work::withhold`); None = nothing did.
    pub no_work: Option<(LocalDay, crate::work::NoWork)>,
    /// MET x 10 x minutes accumulated since the last body step (w1 3.10 `met_min`).
    pub met_min: i64,
    /// Minutes of the day covered by actions that reported MET-minutes (`met_min`), so the
    /// body step can fill the rest of the span with the resting baseline (1 MET) instead of
    /// counting the baseline twice.
    #[serde(default)]
    pub met_cover_min: i64,
    /// First arrival at the workplace per local day (w1 7.14: attendance reads this field).
    pub arrived_work: Option<(LocalDay, u32)>,
    /// Address of the dwelling (see `homes`).
    pub address: Option<we_contracts::space::Address>,
    pub displaced: Option<crate::wide::Displaced>,
    /// Where the person has lived: (site, since) rows (w1 3.26.1).
    pub trail: Vec<(SiteId, Instant)>,
    /// \[NEW\] The journey between two settlements he is on; None = he is at `core.site`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub journey: Option<Journey>,
    /// \[NEW\] What waits for him at the settlement he belongs to while he is away; None = he is not away.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left: Option<LeftHome>,
    /// \[NEW\] The thing his body became when he died (`remains::lay`). None on a dead person: it lies at no known place
    /// (`WorldState::strays`), or nothing is left of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remains: Option<ItemId>,
    /// \[NEW\] What he died of by his own body, which is matter now, and the wound it was: who made the wound may be told
    /// later (`law::died_of`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub died_of: Option<(we_body::types::DeathCause, Option<we_core::id::WoundId>)>,
}

/// One person across all tiers (ARCHITECTURE.md 8.2).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Person {
    pub core: PersonCore,
    /// None = the body could not be built (a gap was recorded): no sheet, no actions.
    pub body: Option<Body>,
    pub mind: MindState,
    pub econ: Econ,
    pub plan: Plan,
    pub ext: PlanExt,
    pub langs: Vec<LangSkill>,
    pub literacy: Option<u8>,
    pub control: ControlKind,
    /// Up to where the body of this person has been simulated.
    pub cursor: Instant,
    pub scene_held: Option<SceneId>,
    /// \[NEW\] Since when that scene holds him; Some exactly while `scene_held` is Some.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held_since: Option<Instant>,
}

impl Person {
    /// \[NEW\] The world instant `at` in minutes of the body's own clock, the one its sleep, wounds and
    /// illnesses are dated by. A fold moves `cursor` and leaves that clock behind (`daily::rest_bodies`), so
    /// the two are the same instant and a world minute must not be compared with a body minute. None without
    /// a body.
    pub fn body_min(&self, at: Instant) -> Option<f64> {
        let b = self.body.as_ref()?;
        Some(b.now_min() + at.since(self.cursor).as_seconds_f64() / 60.0)
    }
    /// The world instant `at` in seconds of the body's own clock, which began with the body (`Body::t_s`): what hands and
    /// raised legs are dated by. None without a body.
    pub fn body_s(&self, at: Instant) -> Option<f64> {
        let b = self.body.as_ref()?;
        Some(b.t_s + at.since(self.cursor).as_seconds_f64())
    }
    /// \[NEW\] Under way between two settlements: in no place and nobody's resident.
    pub fn on_road(&self) -> bool {
        self.ext.journey.is_some()
    }
    /// \[NEW\] Present in `site`. The one test of presence: never compare `core.site` for it.
    pub fn is_at(&self, site: SiteId) -> bool {
        self.core.site == site && !self.on_road()
    }
    /// \[NEW\] The settlement he belongs to, wherever he is.
    pub fn home_site(&self) -> SiteId {
        self.ext.left.as_ref().map_or(self.core.site, |l| l.site)
    }
}

/// A non-person organism known to the world layer (details live in we-body / we-links).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Creature {
    pub id: CreatureId,
    pub species: Option<SpeciesId>,
    pub site: SiteId,
    pub alive: bool,
    pub body: Option<Body>,
    /// Instant the body was last stepped to; None = not yet (the first daily tick only sets it).
    #[serde(default)]
    pub cursor: Option<Instant>,
    /// \[NEW\] Name of its row in the ecology; empty = not from the wild.
    #[serde(default)]
    pub name: String,
}

/// Opaque scene slot: the Scene struct lives in we-links.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SceneSlot {
    pub site: SiteId,
    pub cast: Vec<ActorId>,
    pub data: serde_json::Value,
}

/// Agenda items (ARCHITECTURE.md 7.2 step 2).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Wake {
    /// An NPC may act again.
    Person(PersonId),
    /// A scheduled engine event (opaque key for the upper layers).
    Custom(String),
}

/// \[NEW\] Gap: a day of a site the world does not know. Its length is unknown, so nothing is lived there.
pub const UNKNOWN_SITE_GAP: &str = "sim.site.unknown";

/// Per-settlement state (ARCHITECTURE.md 8.2 `SiteState`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SiteState {
    pub id: SiteId,
    pub name: Option<String>,
    pub lod: Lod,
    pub lat: f64,
    pub lon: f64,
    /// \[NEW\] The local solar day and its shift by longitude, exact to the ms (`time::SiteDay`).
    pub local_day: SiteDay,
    /// Persisted cursor of the daily pipeline (w1 7.5).
    pub daily_done: Instant,
    /// \[NEW\] The last local midnight whose vital day was lived (`vital::vital_day`).
    pub vital_done: Instant,
    pub population: u64,
    /// Written with `tech_k` by `set_tech`.
    pub tech: TechTier,
    pub polity: Option<PolityId>,
    pub province: Option<ProvinceId>,
    pub lang: Option<LangId>,
    /// Reference monthly income of the settlement (w1 8.9 instead of "the head's income").
    pub ref_income: Money,
    /// \[NEW\] Share of the people who live in the town part, 0..=1; the others live in the country around.
    pub urban_share: f64,
    /// \[NEW\] Ground the trades need within a daily walk of the site (`we_society::geo::ground_at`), read once.
    pub ground: BTreeSet<we_society::geo::Ground>,
    /// \[NEW\] People by species in the year last read; empty = not counted (bare world).
    pub species: Vec<SpeciesCount>,
    /// \[NEW\] Why the settlement stands here (map of the year last read).
    pub reasons: Vec<SiteReason>,
    /// \[NEW\] The province of the site in the year last read; None = nobody knows it.
    pub society: Option<crate::oracles::SiteSociety>,
    pub hazards: we_hazards::local::HazardLedger,
    pub wide: crate::wide::WideState,
    pub polity_now: Option<PolityNow>,
    /// Facts of the site for the local hazard stepper, read once from the planet (s10 2.1).
    #[serde(default)]
    pub hazard_site: Option<we_hazards::local::Site>,
    /// Technology level (w1 3.26.3): the index of `tech`, written with it by `set_tech`; None = never set (tests),
    /// literacy is then None.
    #[serde(default)]
    pub tech_k: Option<f64>,
    /// Law code of the settlement (we-society culture); None = the customary default.
    #[serde(default)]
    pub law_code: Option<we_society::culture::LawCode>,
    /// Land law of the settlement's state (we-society culture); None = not known yet.
    #[serde(default)]
    pub land_law: Option<we_society::culture::LandLaw>,
    /// Cataclysm nodes acting on this site at the last daily step (p5 8.6), to report each onset once.
    #[serde(default)]
    pub cataclysm_seen: std::collections::BTreeSet<String>,
    /// \[NEW\] The last `HAZARD_EVENTS_KEPT` local hazard event ids already written to the log.
    #[serde(default)]
    pub hazard_seen: std::collections::VecDeque<String>,
    /// Grain price factor of the open cataclysm food shock (1 = none) \[NEW\].
    #[serde(default = "one_f64")]
    pub cataclysm_price: f64,
    /// \[NEW\] What the cataclysm nodes took of the people of the site, by node id.
    pub losses: BTreeMap<String, NodeLoss>,
    /// Instant the population count of this site refers to when it was last set from outside
    /// (site creation by default) \[NEW\]: growth is computed in closed form from here.
    #[serde(default)]
    pub pop_since: Option<Instant>,
    /// Closed-form population anchor (base count, instant) \[NEW\].
    #[serde(default)]
    pub pop_anchor: Option<PopAnchor>,
    /// Weather class of the last simulated local day (`vital::weather_day`) \[NEW\]: a change of
    /// class is reported as an event.
    #[serde(default)]
    pub weather_last: Option<String>,
    /// Index of the settlement's language in the names generator (map lore) \[NEW\]; None = 0.
    #[serde(default)]
    pub name_lang: Option<u32>,
    /// \[NEW\] The life of the open country around, read once from the planet (`wild::wild_site`); None = not read.
    #[serde(default)]
    pub wild: Option<crate::wild::WildSite>,
    /// \[NEW\] The wood of the country around (`woods`); None = nobody knows it.
    #[serde(default)]
    pub woods: Option<crate::woods::Woods>,
    /// \[NEW\] The stall of the settlement: the food the followed households may buy (`larder::fill`).
    #[serde(default)]
    pub market: Market,
    /// \[NEW\] The store of the settlement: what its trades make and its shop sells.
    #[serde(default)]
    pub wares: crate::wares::Wares,
    /// \[NEW\] The books of the nameless people around: those of the settlement and those on its roads.
    #[serde(default)]
    pub around: crate::trade::Around,
    /// \[NEW\] The light of its day and what its grounds are asked for (`lacks::set_day`).
    #[serde(default)]
    pub round: crate::lacks::Round,
    /// \[NEW\] Dwellings that were somebody's home and hold something or somebody, by place: the id of a place does not
    /// say which house it is.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub houses: BTreeMap<PlaceId, House>,
    /// \[NEW\] Residents who died of what the life table does not hold (hunger, heat, a fire, a wound), and the nameless an
    /// outbreak took (`illness`).
    #[serde(default)]
    pub struck: u64,
    /// \[NEW\] The germs of its nameless people and of the land around, and its foul water (`illness`).
    #[serde(default, skip_serializing_if = "crate::illness::Sickness::is_empty")]
    pub sick: crate::illness::Sickness,
    /// \[NEW\] Living named residents when the site was first lived; None = not lived yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub named0: Option<u32>,
    /// \[NEW\] The crafts its people hold with those around (`polity::refresh_place`); None = nobody can say, and the tier
    /// alone tells which trades are open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crafts: Option<Held>,
}

/// \[NEW\] A dwelling by the words its place is found by.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct House {
    /// The key its place id was made of.
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<we_contracts::space::Address>,
}

/// \[NEW\] What one cataclysm node took of the people of a site.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NodeLoss {
    /// Arrival at the site, Julian years since the epoch (`Exposure.start`, not below 0).
    pub start: f64,
    /// Integrated hazard met behind the shelter of a home, summed over the windows settled so far.
    pub toll: f64,
}

/// \[NEW\] Growth per year of a population that makes up a loss \[unverified\].
pub const LOSS_RECOVERY_PER_Y: f64 = 0.02;

/// Closed-form population growth anchor of a site \[NEW\]: `population(t) = round(base * exp(g * years) *
/// kept_share(t))`, with `years` the standard years since `at`; `base` is the count without the losses. In a year whose
/// people the polity oracle knows the anchor is that count at the start of the year (DECISIONS 66).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PopAnchor {
    pub base: u64,
    pub at: Instant,
}

fn one_f64() -> f64 {
    1.0
}

/// Local hazard event ids a site remembers as reported \[NEW\].
pub const HAZARD_EVENTS_KEPT: usize = 256;

impl SiteState {
    /// \[NEW\] Marks a local hazard event as reported; false if it already was.
    pub fn note_hazard_event(&mut self, id: &str) -> bool {
        if self.hazard_seen.iter().any(|x| x == id) {
            return false;
        }
        while self.hazard_seen.len() >= HAZARD_EVENTS_KEPT {
            self.hazard_seen.pop_front();
        }
        self.hazard_seen.push_back(id.to_string());
        true
    }
    /// A site with defaults and a day of whole minutes: a world without a planet.
    pub fn new(id: SiteId, lat: f64, lon: f64, now: Instant, day_min: u32) -> SiteState {
        SiteState::on_day(id, lat, lon, now, SiteDay::unit(day_min, lon))
    }
    /// \[NEW\] A site with defaults: Background tier, medieval tech. `local_day` is the local day of the planet.
    pub fn on_day(id: SiteId, lat: f64, lon: f64, now: Instant, local_day: SiteDay) -> SiteState {
        SiteState {
            id,
            name: None,
            lod: Lod::Background,
            lat,
            lon,
            local_day,
            daily_done: now,
            vital_done: now,
            population: 0,
            tech: TechTier::DEFAULT,
            polity: None,
            province: None,
            lang: None,
            ref_income: we_contracts::larder::market().month_pay(),
            urban_share: 0.0,
            ground: BTreeSet::new(),
            species: Vec::new(),
            reasons: Vec::new(),
            society: None,
            hazards: Default::default(),
            wide: Default::default(),
            polity_now: None,
            hazard_site: None,
            tech_k: None,
            law_code: None,
            land_law: None,
            cataclysm_seen: Default::default(),
            cataclysm_price: 1.0,
            losses: BTreeMap::new(),
            pop_since: Some(now),
            pop_anchor: None,
            weather_last: None,
            name_lang: None,
            hazard_seen: Default::default(),
            wild: None,
            woods: None,
            market: Market::default(),
            wares: Default::default(),
            around: Default::default(),
            round: Default::default(),
            houses: BTreeMap::new(),
            struck: 0,
            sick: Default::default(),
            named0: None,
            crafts: None,
        }
    }
    /// \[NEW\] The local day in whole minutes, rounded. A SCALE only (rates per day, share of the day, the grid of the
    /// hazard ledger): never added to or taken from an instant. One day before `at` is `at + (-local_day.len)`.
    pub fn day_min(&self) -> u32 {
        self.local_day.minutes()
    }
    /// \[NEW\] More people live in the town part than in the country around it.
    pub fn town(&self) -> bool {
        self.urban_share > 0.5
    }
    /// \[NEW\] Townspeople.
    pub fn urban_people(&self) -> u64 {
        (self.population as f64 * self.urban_share).round() as u64
    }
    /// \[NEW\] The only writer of `tech` and `tech_k` outside tests.
    pub fn set_tech(&mut self, tier: TechTier) {
        self.tech = tier;
        self.tech_k = Some(tier.index() as f64);
    }
    /// \[NEW\] What the site still misses at `t_years` (Julian years since the epoch) of the people the cataclysm nodes
    /// took, as -ln of the kept share. The whole toll of a node counts from its arrival, so the result does not depend
    /// on how a stretch was cut; for a node that kills for years the recovery starts early.
    pub fn lost_ln(&self, t_years: f64) -> f64 {
        let mut rows: Vec<NodeLoss> = self
            .losses
            .values()
            .copied()
            .filter(|l| l.start <= t_years)
            .collect();
        rows.sort_by(|a, b| a.start.total_cmp(&b.start)); // stable: equal starts keep the order of the ids
        let (mut left, mut prev) = (0.0f64, 0.0f64);
        for l in rows {
            left = (left - LOSS_RECOVERY_PER_Y * (l.start - prev)).max(0.0) + l.toll;
            prev = l.start;
        }
        (left - LOSS_RECOVERY_PER_Y * (t_years - prev)).max(0.0)
    }
    /// \[NEW\] The share of the people the nodes left, 0..=1.
    pub fn kept_share(&self, t_years: f64) -> f64 {
        we_core::math::exp(-self.lost_ln(t_years))
    }
    /// Local clock of the site.
    pub fn clock(&self, epoch: Epoch) -> DayClock {
        self.local_day.clock(epoch)
    }
    /// \[NEW\] (DECISIONS 29) The instant on the minute scale of the site's hazard ledger
    /// (`HazardEvent.start`, `BurningPlace.until`): local day times the day length plus the minute of
    /// that day, on the site's own clock, as the daily step stamps its events. Never the world
    /// minute: the two differ by the epoch and by the longitude of the site.
    pub fn ledger_minute(&self, epoch: Epoch, at: Instant) -> i64 {
        self.clock(epoch).ledger_minute(at)
    }
}

/// \[NEW\] Open ground a hazard struck.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GroundStrike {
    pub place: PlaceId,
    pub at: Instant,
    pub harm: GroundHarm,
    /// The part of the place it struck.
    #[serde(default = "whole")]
    pub share: f64,
}

fn whole() -> f64 {
    1.0
}

/// Action counter and idempotency keys (w1 3.7.1).
#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ActState {
    pub n: u64,
    pub keys: BTreeMap<String, u64>,
}

/// \[NEW\] Remains that lie at no known place: on a road, in the open country of a settlement.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stray {
    pub site: SiteId,
    /// The settlement the road leads to; None = not on a road.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub road_to: Option<SiteId>,
    pub lump: Lump,
}

/// \[NEW\] What people do with their dead. Which of them, custom says; what becomes of the matter, the laws alone.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Way {
    Inhume,
    Cairn,
    Cremate,
    Water,
    Expose,
}

/// \[NEW\] A dead person who waits for his rite.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Burial {
    pub site: SiteId,
    /// When it is looked at again.
    pub next: Instant,
    /// None = nobody has taken it on yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<BurialPlan>,
    #[serde(default)]
    pub pyre: Pyre,
}

/// \[NEW\] What a pyre did for a dead person: he is laid away when it has left no flesh of him, not when it is lit.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pyre {
    /// He was on none.
    #[default]
    No,
    /// He lies on it, or nobody has looked yet at what it left.
    Lit,
    /// It went out and left flesh: he has to be laid away in another way.
    Failed,
}

/// \[NEW\] A burial that people have taken on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BurialPlan {
    pub way: Way,
    pub to: PlaceId,
    pub hands: Vec<PersonId>,
    /// How many townspeople without a name help.
    #[serde(default)]
    pub nameless: usize,
    pub begin: Instant,
    pub done: Instant,
    pub wood_kg: f64,
    pub stones_kg: f64,
    pub earth_m3: f64,
}

/// The world state: plain serde tables, one writer per store (ARCHITECTURE.md 8.2, 8.3).
///
/// It has no format number of its own: any change of the layout or meaning of a table here, also of
/// one that belongs to a lower crate, bumps `we_world::engine::SNAPSHOT_FORMAT`, the number of the
/// snapshot that holds this state (ARCHITECTURE.md 10.2, DECISIONS.md 41).
#[derive(Clone, Serialize, Deserialize)]
pub struct WorldState {
    pub seed: WorldSeed,
    pub now: Instant,
    /// \[NEW\] The instant that is worked out while the clock still stands at the start of its slice, or already past it: a
    /// midnight, a death, a birth. None = the clock itself. What falls to the ground falls at this instant, however the
    /// advance is cut (`moment`).
    #[serde(skip)]
    pub(crate) worked: Option<Instant>,
    /// Who fell senseless, began to bleed or was left alone by whom he talked with while others lived up to an instant, until
    /// the queue breaks into what he does (`agents::run_npcs`): at that instant, and not at the start of the next slice.
    #[serde(skip)]
    pub(crate) fallen: Vec<(PersonId, Instant)>,
    /// The villages the followed people live in. They follow from the seed and the planet (`homes::lay_villages`), so they are
    /// neither saved nor part of the fingerprint.
    #[serde(skip)]
    pub villages: std::sync::Arc<crate::homes::Villages>,
    pub epoch: Epoch,
    pub planet: Option<PlanetRef>,
    pub ids: IdAlloc,
    pub people: crate::people::People,
    pub creatures: Table<CreatureId, Creature>,
    pub sites: Table<SiteId, SiteState>,
    pub items: we_space::items::ItemRegistry,
    pub whereabouts: we_space::whereabouts::WhereaboutsRegistry,
    pub ties: TieBook,
    /// Who knows whom by name, and when they last met (see `acquaintance`) \[NEW\].
    #[serde(default)]
    pub acquainted: crate::acquaintance::Acquaintances,
    pub obligations: ObligationStore,
    /// Balances of non-person parties (shops, polities, the world sink).
    pub accounts: Accounts,
    pub knowledge: we_perception::knowledge::Ledger,
    pub polity: Option<we_society::polity::PolityState>,
    pub society: SocietyStore,
    pub names: we_names::NameRegistry,
    /// \[NEW\] Seed of the languages of this world (`LanguageId::base`): that of the names on the map. The seed of the
    /// world where there is no map.
    pub lang_seed: WorldSeed,
    pub acts: we_acts::ActsStore,
    pub scenes: Table<SceneId, SceneSlot>,
    pub agenda: Agenda<Wake>,
    pub gaps: GapLog,
    pub lod: Table<PersonId, Lod>,
    pub act: ActState,
    /// \[NEW\] What people are at now (`action::doing`).
    #[serde(default, skip_serializing_if = "crate::action::Doings::is_empty")]
    pub doings: crate::action::Doings,
    /// Named states of places set by acts (`Effect::PlaceState`, e.g. "fire.lit") \[NEW\].
    #[serde(default)]
    pub place_states: BTreeMap<we_core::id::PlaceId, we_contracts::keys::StateKey>,
    /// Open state keys of other entities set by acts (`Effect::EntityState`, e.g. a rope "tied")
    /// \[NEW\] (requests REQ-ACTS-2). Written as pairs: an entity id is not a JSON map key.
    #[serde(
        default,
        with = "we_contracts::validate::pairs",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub entity_states: BTreeMap<we_contracts::actions::EntityId, we_contracts::keys::StateKey>,
    /// Things an act attached to another (key "attached" of `Effect::EntityState`) until they are
    /// detached or mended \[NEW\]. Kept apart from `entity_states`: it holds next to the condition of the
    /// thing (cut, wet).
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub attached: std::collections::BTreeSet<we_core::id::ItemId>,
    /// Things whose lock is shut (keys "locked" / "unlocked" of `Effect::EntityState`) \[NEW\]. Apart from
    /// `entity_states`: a chest is locked and scratched at once.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub locked: BTreeSet<ItemId>,
    /// \[NEW\] Matter of the dead that lies at no known place.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub strays: Vec<Stray>,
    /// \[NEW\] Where the matter went that left the lumps, and where it came from (then negative). The mass of all lumps
    /// together with this book stays the same to the grain.
    #[serde(default, skip_serializing_if = "MatterBook::is_empty")]
    pub matter_out: MatterBook,
    /// \[NEW\] The dead that wait for their rite, by person (`burial`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub burials: BTreeMap<PersonId, Burial>,
    /// \[NEW\] Deaths whose consequences are not all done yet (`estate`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub open_deaths: BTreeMap<PersonId, crate::estate::OpenDeath>,
    /// Scene-scale marks: doors, holds, concealment, lies, signals, texts, forced states and
    /// external processes (see `marks`) \[NEW\].
    #[serde(default)]
    pub marks: crate::marks::Marks,
    /// The engine's attack ledger (p6 8.1): every attack the fights resolved, kept so that a saved and
    /// reopened world holds the same records (loading checks each record's digest and id).
    #[serde(
        default,
        skip_serializing_if = "we_checks::combat::AttackLedger::is_empty"
    )]
    pub attacks: we_checks::combat::AttackLedger,
    /// \[NEW\] The pile of firewood of each home (`home_goods`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub piles: BTreeMap<PlaceId, ItemId>,
    /// \[NEW\] The one store of fires, by place (`fires`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub fires: crate::fires::Fires,
    /// \[NEW\] What the hearth of each home gave of the warmth people want in it (`fires::keep_hearths`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub hearths: BTreeMap<PlaceId, crate::fires::Hearth>,
    /// \[NEW\] Open ground the hazards struck and the land store has not been told of yet; the facade takes it after
    /// every move of the clock.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ground_struck: Vec<GroundStrike>,
    /// \[NEW\] What fell on the ground of the places and the land store does not have yet (`soil`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub laid: crate::soil::LaidBook,
    /// \[NEW\] The homes as matter, by place (`fabric`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub fabrics: BTreeMap<PlaceId, crate::fabric::Fabric>,
    /// \[NEW\] Earth and stone dug around the settlements that the land store does not know of yet (`fabric`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub dug: BTreeMap<SiteId, crate::fabric::Dug>,
    /// \[NEW\] Who holds the field and the herd of each settlement (`holdings`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub holdings: crate::holdings::Holdings,
}

/// \[NEW\] How a new person comes to what he has.
#[derive(Clone, Debug, PartialEq, Default)]
pub enum Means {
    /// Drawn from his trade and the income of the settlement.
    #[default]
    Drawn,
    /// Nothing of his own.
    Newborn,
    /// The means the home was drawn with.
    Home(we_mind::person::work::GivenHome),
}

/// \[NEW\] Which food stock of the country a body is made with.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum FoodStock {
    /// That of the instant he comes into the world.
    Now,
    /// This one, months of food; None = unknown.
    Of(Option<f64>),
}

/// What `add_person` needs.
#[derive(Clone, Debug, PartialEq)]
pub struct PersonInit {
    pub natural: String,
    pub site: SiteId,
    pub relation: Option<Relation>,
    pub head: Option<PersonId>,
    pub age: Option<f64>,
    /// \[NEW\] The age at which his body is made, below `age`: it then grows to `age`, so that he has the same body whenever
    /// he is first seen. None = `age`.
    pub body_age: Option<f64>,
    pub sex: Option<Sex>,
    pub species: Option<SpeciesId>,
    pub occupation: Option<String>,
    pub name: Option<String>,
    pub control: ControlKind,
    /// \[NEW\] Parents known at creation (a birth): recorded as the kin graph's mother and father
    /// and handed to `make_profile` for the heredity of stature and build (we-links request 11).
    pub mother: Option<PersonId>,
    pub father: Option<PersonId>,
    /// \[NEW\] Lives in the town part; None = as the head of his household, else drawn by the share of the townspeople.
    pub in_town: Option<bool>,
    /// \[NEW\] Things he owns from the start, by catalogue or counter name.
    pub belongings: Vec<String>,
    pub means: Means,
    /// \[NEW\] Length of his life in years; None = drawn. Needs an `age` below it.
    pub span: Option<f64>,
    /// \[NEW\] Lives under the roof of the head although the relation alone does not say so.
    pub lives_in: bool,
    pub food: FoodStock,
}

impl PersonInit {
    pub fn new(natural: impl Into<String>, site: SiteId) -> PersonInit {
        PersonInit {
            natural: natural.into(),
            site,
            relation: None,
            head: None,
            age: None,
            body_age: None,
            sex: None,
            species: None,
            occupation: None,
            name: None,
            control: ControlKind::Npc,
            mother: None,
            father: None,
            in_town: None,
            belongings: Vec::new(),
            means: Means::Drawn,
            span: None,
            lives_in: false,
            food: FoodStock::Now,
        }
    }
}

impl WorldState {
    /// The instant at which things happen now (`worked`).
    pub(crate) fn moment(&self) -> Instant {
        self.worked.unwrap_or(self.now)
    }

    /// Works out what happens at `at`.
    pub(crate) fn at_moment<T>(
        &mut self,
        at: Instant,
        work: impl FnOnce(&mut WorldState) -> T,
    ) -> T {
        let was = self.worked.replace(at);
        let done = work(self);
        self.worked = was;
        done
    }

    /// An empty world at `now`; the epoch is the creation instant (w1 3.1).
    pub fn new(seed: WorldSeed, now: Instant) -> WorldState {
        WorldState {
            seed,
            now,
            worked: None,
            fallen: Vec::new(),
            villages: Default::default(),
            epoch: Epoch::new(now),
            planet: None,
            ids: IdAlloc::default(),
            people: Default::default(),
            creatures: Table::new(),
            sites: Table::new(),
            items: Default::default(),
            whereabouts: Default::default(),
            ties: TieBook::default(),
            acquainted: Default::default(),
            obligations: ObligationStore::default(),
            accounts: Accounts::default(),
            knowledge: we_perception::knowledge::Ledger::new(seed),
            polity: None,
            society: SocietyStore::default(),
            names: Default::default(),
            lang_seed: seed,
            acts: Default::default(),
            scenes: Table::new(),
            agenda: Agenda::new(),
            gaps: GapLog::default(),
            lod: Table::new(),
            act: ActState::default(),
            doings: Default::default(),
            place_states: BTreeMap::new(),
            entity_states: BTreeMap::new(),
            attached: Default::default(),
            locked: BTreeSet::new(),
            strays: Vec::new(),
            matter_out: MatterBook::default(),
            burials: BTreeMap::new(),
            open_deaths: BTreeMap::new(),
            marks: Default::default(),
            attacks: Default::default(),
            piles: BTreeMap::new(),
            fires: BTreeMap::new(),
            hearths: BTreeMap::new(),
            ground_struck: Vec::new(),
            laid: BTreeMap::new(),
            fabrics: BTreeMap::new(),
            dug: BTreeMap::new(),
            holdings: BTreeMap::new(),
        }
    }

    /// \[NEW\] The one way to use up `kg` of a thing, None = all of it: its stuff is booked under `to`, and the thing goes when
    /// nothing worth keeping is left. False when there is no such thing.
    pub fn use_up(&mut self, item: ItemId, kg: Option<f64>, to: Sink) -> bool {
        let place = self.place_of_item(item);
        if let Some(kg) = kg.filter(|kg| !crate::effects::used_up(self.items.get(item), *kg)) {
            if let Some(it) = self.items.get_mut(item) {
                let stuff = crate::effects::take_off(it, kg.max(0.0));
                self.gone(to, place, &stuff);
            }
            return true;
        }
        let gone = self.lift_item(item);
        self.book_gone(gone.as_ref(), to, place);
        gone.is_some()
    }

    /// Takes an item out as `lift_item` does; the matter that is still in it is booked as used.
    pub fn remove_item(&mut self, id: ItemId) -> Option<Item> {
        let place = self.place_of_item(id);
        let gone = self.lift_item(id);
        self.book_gone(gone.as_ref(), Sink::Used, place);
        gone
    }

    /// \[NEW\] Books the matter of a thing that has left the registry. The fuel of a fire it lay in, which nobody has
    /// worked out yet, stays on the ground.
    pub(crate) fn book_gone(&mut self, gone: Option<&Item>, to: Sink, place: Option<PlaceId>) {
        if let Some(lump) = gone.and_then(|it| it.lump.as_ref()) {
            self.gone(to, place, &lump.stuff);
            for fuel in lump.fuel_in_stays() {
                self.to_ground(place, &fuel.stuff);
            }
        }
    }

    /// \[NEW\] Takes an item out of the registry together with all that is kept beside it (open state, lock, place in
    /// `attached`). What it held falls to where it was, and the counters of its holder follow. Its matter is not booked:
    /// this is for who carries the matter on.
    pub fn lift_item(&mut self, id: ItemId) -> Option<Item> {
        let keys = crate::gear::keys_in(self, id);
        let holder = self.items.holder_of(id);
        let gone = self.take_record(id);
        if let Some(ActorId::Person(pid)) = holder {
            crate::gear::recount(self, pid, &keys);
        }
        gone
    }

    /// \[NEW\] `lift_item` without the recount of the holder.
    pub(crate) fn take_record(&mut self, id: ItemId) -> Option<Item> {
        // Water without its vessel runs into the ground.
        let (water, inside): (Vec<&Item>, Vec<&Item>) = self
            .items
            .inside(id)
            .into_iter()
            .partition(|i| i.spec.as_str() == crate::vessel::WATER);
        let ids = |v: Vec<&Item>| -> Vec<ItemId> { v.into_iter().map(|i| i.id).collect() };
        let (water, inside) = (ids(water), ids(inside));
        let place = self.place_of_item(id);
        for w in water {
            let gone = self.items.remove(w);
            self.book_gone(gone.as_ref(), Sink::Ground, place);
        }
        if let Some(at) = self.items.get(id).map(|i| i.at.clone()) {
            for held in inside {
                if let Some(it) = self.items.get_mut(held) {
                    it.at = at.clone();
                }
            }
        }
        self.entity_states
            .remove(&we_contracts::actions::EntityId::Item(id));
        self.attached.remove(&id);
        self.locked.remove(&id);
        self.items.remove(id)
    }

    /// \[NEW\] Whether `observer` does not know where `who` hides. Hiding ends by moving away and by being found
    /// (a lost contest, or being heard).
    pub fn hidden_from(&self, who: ActorId, observer: ActorId) -> bool {
        self.marks.hidden_from(who, observer) && self.still_hides(who)
    }

    /// He is where he hid. A rebuilt place graph is no movement (`rehome`). `moves_between` leaves out both ends: the
    /// walk to the hiding place, at the instant of hiding, does not end it; a move at `now` does.
    fn still_hides(&self, who: ActorId) -> bool {
        let Some(since) = self.marks.hidden_since.get(&who) else {
            return false;
        };
        let next = self.moment().saturating_add(Span::ms(1));
        // He may have hidden at the end of a road, after this moment.
        self.whereabouts
            .place_at(who, self.moment().max(*since))
            .is_some()
            && self.whereabouts.moves_between(who, *since, next).is_empty()
    }

    /// \[NEW\] He began `verb` at `at` and is at it for `seconds`: hands that work let go of whom they held and of the wounds
    /// they pressed, his own and those of others, and who does something is seen. The one consequence of any act, daily
    /// or free, for the hands.
    pub fn acted(&mut self, who: ActorId, verb: &str, at: Instant, seconds: f64) {
        self.marks.acted(who, verb);
        if crate::marks::HANDS_FREE.contains(&verb) {
            return;
        }
        self.hands_off(who, at);
        if let Some(p) = who.person() {
            self.lets_go(p, at);
        }
        let p = who.person().and_then(|p| self.people.get_mut(p));
        let Some(p) = p else { return };
        if let Some(from) = p.body_s(at) {
            if let Some(b) = p.body.as_mut() {
                b.hands_at_work(from + seconds.max(0.0));
            }
        }
    }

    /// \[NEW\] He went elsewhere at `at`, or the scene let him go: nobody holds him, he holds nobody and presses nobody's
    /// wound, and hiding was hiding at that place.
    pub fn end_contacts(&mut self, who: ActorId, at: Instant) {
        if let Some(p) = who.person() {
            self.left_alone(p, at);
        }
        self.marks.end_contacts(who);
        self.hands_off(who, at);
        let by: Vec<ActorId> = self
            .marks
            .pressing
            .iter()
            .filter(|(_, on)| who.person() == Some(**on))
            .map(|(h, _)| *h)
            .collect();
        for h in by {
            self.hands_off(h, at);
        }
    }

    /// \[NEW\] The hands of `helper` leave the wounds of whom he pressed at `at`.
    pub fn hands_off(&mut self, helper: ActorId, at: Instant) {
        let on = self.marks.pressing.remove(&helper);
        let Some(p) = on.and_then(|p| self.people.get_mut(p)) else {
            return;
        };
        if let (Some(till), Some(b)) = (p.body_s(at), p.body.as_mut()) {
            b.hands_off(helper, till);
        }
    }

    /// \[NEW\] Drops the marks of those who have moved since they hid.
    pub fn end_hiding(&mut self) {
        let gone: Vec<ActorId> = self
            .marks
            .hidden
            .iter()
            .map(|(w, _)| *w)
            .filter(|w| !self.still_hides(*w))
            .collect();
        for w in gone {
            self.marks.set_hidden(w, None, false);
        }
    }

    /// Canonical JSON bytes of the whole state: the snapshot (ARCHITECTURE.md 8.2).
    pub fn snapshot(&self) -> SimResult<Vec<u8>> {
        canon::to_canon_bytes(self).map_err(|e| SimError::Snapshot(e.to_string()))
    }

    /// BLAKE2b-128 of the canonical snapshot (w1 3.32.1).
    pub fn fingerprint(&self) -> SimResult<Hash128> {
        Ok(canon::hash128(&self.snapshot()?))
    }

    /// Records a gap once; returns the event the first time.
    pub fn gap(&mut self, code: &'static str, about: impl core::fmt::Display) -> Option<SimEvent> {
        self.report_gap(Gap::new(code).about(about))
    }

    /// \[NEW\] Records a gap whose code is only known at run time (a missing input noted by a scene
    /// link) once; returns the event the first time. Only for missing inputs (`we_core::gap`): the
    /// log is saved with the world and drops repeats, so it is no record of what people did.
    pub fn report_gap(&mut self, gap: Gap) -> Option<SimEvent> {
        let code = match &gap.subject {
            Some(about) => format!("{}:{about}", gap.code),
            None => gap.code.to_string(),
        };
        self.gaps.report(gap).then_some(SimEvent::Gap { code })
    }

    /// Adds a site (idempotent by id: an existing site is kept).
    pub fn add_site(&mut self, site: SiteState) {
        if !self.sites.contains(site.id) {
            self.sites.insert(site.id, site);
        }
    }

    pub fn site(&self, id: SiteId) -> SimResult<&SiteState> {
        self.sites
            .get(id)
            .ok_or_else(|| SimError::UnknownSite(format!("{id:?}")))
    }

    pub fn person(&self, id: PersonId) -> SimResult<&Person> {
        self.people
            .get(id)
            .ok_or_else(|| SimError::UnknownPerson(format!("{id:?}")))
    }

    /// Local clock of the site a person lives in (w1 7.12: per-settlement longitude). A person without a
    /// known site has no local day: his clock counts the standard day (a unit) at longitude 0.
    pub fn clock_of(&self, id: PersonId) -> DayClock {
        match self
            .people
            .get(id)
            .and_then(|p| self.sites.get(p.core.site))
        {
            Some(s) => s.clock(self.epoch),
            None => SiteDay::unit(we_core::time::STD_DAY_MINUTES as u32, 0.0).clock(self.epoch),
        }
    }

    /// Body step context of a person at `at`.
    pub fn step_ctx(&self, id: PersonId, at: Instant) -> StepCtx {
        let lt = self.clock_of(id).local(at);
        StepCtx {
            day_min: f64::from(lt.day_minutes),
            local_min: f64::from(lt.minute),
        }
    }

    /// Sets who drives a person (w1 4.1 `set_controlled`).
    pub fn set_control(&mut self, id: PersonId, control: ControlKind) -> SimResult<()> {
        let p = self
            .people
            .get_mut(id)
            .ok_or_else(|| SimError::UnknownPerson(format!("{id:?}")))?;
        p.control = control;
        Ok(())
    }

    /// \[NEW\] Who is woken at `at` ends what he is at and decides anew from then on. Hours that went by without a decision of
    /// his (`PlanExt::acts_from`), and those the clock has left, are over: he does not get them back.
    pub(crate) fn free_from(&mut self, who: PersonId, at: Instant) {
        let clock = self.now;
        let Some(p) = self.people.get_mut(who) else {
            return;
        };
        let now = at.max(clock).max(p.ext.acts_from).minute().0;
        let old = p.plan.busy_until;
        p.plan.busy_until = old.min(now);
        p.ext.woke = p.ext.woke.min(now);
        self.break_off(who, Instant::at_minute(now));
        self.schedule_wake(who, Some(old));
    }

    /// (Re)schedules the NPC wake-up of a person on the agenda at its `busy_until`.
    pub fn schedule_wake(&mut self, id: PersonId, old_busy: Option<i64>) {
        if let Some(old) = old_busy {
            self.agenda
                .cancel(Instant::at_minute(old), PHASE_WAKE, id.0);
        }
        if let Some(p) = self.people.get(id) {
            if p.core.alive {
                self.agenda.push(
                    Instant::at_minute(p.plan.busy_until),
                    PHASE_WAKE,
                    id.0,
                    Wake::Person(id),
                );
            }
        }
    }

    /// Adds a person by natural key and runs the section starters (w1 3.9-3.13). Idempotent:
    /// the same natural key gives the same id and an existing person is returned unchanged.
    pub fn add_person(
        &mut self,
        or: &WorldOracles,
        init: PersonInit,
    ) -> SimResult<(PersonId, Vec<SimEvent>)> {
        let now = self.now;
        self.add_person_at(or, init, now)
    }

    /// `add_person` at an explicit instant \[NEW\]: daily systems run at a boundary instant that
    /// the clock has not reached yet (`vital::births`), so the creation instant is passed in.
    pub fn add_person_at(
        &mut self,
        or: &WorldOracles,
        mut init: PersonInit,
        now: Instant,
    ) -> SimResult<(PersonId, Vec<SimEvent>)> {
        let pid = person_id(self.seed, &init.natural);
        if self.people.contains(pid) {
            return Ok((pid, Vec::new()));
        }
        let site = self.site(init.site)?.clone();
        let mut events = Vec::new();
        // One look at the species: its years and bodies, and the pace it moves at. A species the planet does not list is
        // a gap and lives and moves like a human.
        let (kind, pace) = match life::species_profile(or, init.species) {
            Ok(p) => (
                p.map_or_else(life::PersonKind::human, life::PersonKind::of),
                p.map_or(1.0, |p| p.pace),
            ),
            Err(gap) => {
                events.extend(self.report_gap(gap));
                (life::PersonKind::human(), 1.0)
            }
        };
        init.relation = init.relation.map(|r| kind.relation(r));
        let rel = init.relation.unwrap_or(Relation::Acquaintance);
        // [NEW] Everybody has a sex: the given one, else the one the relation word implies, else
        // a keyed even draw (the body, names and births need it).
        let sex = init
            .sex
            .or_else(|| rel.implied_sex())
            .unwrap_or_else(|| life::drawn_sex(self.seed, pid));
        init.sex = Some(kind.body_sex(sex));
        if let Some(a) = init.age {
            if !(a.is_finite() && (0.0..=kind.max_age_y()).contains(&a)) {
                return Err(bad(
                    "age",
                    format!("{a} years, the species lives at most {}", kind.max_age_y()),
                ));
            }
        }
        if let Some(s) = init.span {
            if !(s.is_finite() && init.age.is_some_and(|a| s > a)) {
                return Err(bad("span", format!("{s} years at age {:?}", init.age)));
            }
        }
        // The age of a head is that of any grown-up of the place; the length of every life is of one table.
        let age = init.age.unwrap_or_else(|| {
            life::contact_years(
                &kind,
                self.seed,
                pid,
                if rel == Relation::Head {
                    Relation::Acquaintance
                } else {
                    rel
                },
                site.tech,
            )
            .0
        });
        let span = init
            .span
            .unwrap_or_else(|| life::span_of(&kind, self.seed, pid, site.tech, age));
        let (born, dies) = life::born_dies(now, age, span);
        let lt = site.clock(self.epoch).local(now);
        let ctx = StepCtx {
            day_min: f64::from(lt.day_minutes),
            local_min: f64::from(lt.minute),
        };
        let food = match init.food {
            FoodStock::Now => life::food_stock(self, or, init.site, now),
            FoodStock::Of(f) => f,
        };
        // A world without a polity oracle has that gap already.
        if let (None, Some(country), true) = (food, site.polity, or.polity.is_some()) {
            events.extend(self.gap("sim.population.food", format!("{country:?}")));
        }
        let population = life::population_of(self.seed, &site, &kind, food);
        // Heredity from the recorded parents (h2 of stature and build, we-body) needs only their ids: a parent who is not
        // in the world counts too. One recorded parent alone stands at the mother's place, the other counts 0.
        let parents: Vec<PersonId> = [init.mother, init.father].into_iter().flatten().collect();
        let first = init.body_age.filter(|a| *a < age).unwrap_or(age);
        let body = match we_body::profile::make_profile(
            self.seed,
            pid,
            kind.human_years(first),
            init.sex,
            None,
            false,
            &population,
            &parents,
            &or.body,
        )
        .and_then(|mut prof| {
            if first < age {
                prof = prof.grow(kind.human_years(age))?;
            }
            prof.pace = pace;
            Body::new(ActorId::Person(pid), self.seed, prof, now, &ctx, &or.body)
        }) {
            Ok(b) => Some(b),
            Err(e) => {
                events.extend(self.gap("sim.body.start", format!("{pid:?}:{e}")));
                None
            }
        };
        let in_town = init
            .in_town
            .or_else(|| {
                init.head
                    .and_then(|h| self.people.get(h))
                    .filter(|h| h.core.site == init.site)
                    .map(|h| h.core.in_town)
            })
            .unwrap_or_else(|| {
                crate::det::stream(self.seed, crate::det::D_HOME)
                    .sub(pid)
                    .unit("in_town")
                    < site.urban_share
            });
        let till = crate::prices::till(self, init.site);
        let mut econ =
            if init.means == Means::Newborn || age < kind.years(life::work_age_y(site.tech)) {
                Econ::default()
            } else {
                let given = match &init.means {
                    Means::Home(g) => Some(g),
                    Means::Drawn | Means::Newborn => None,
                };
                let trade = init.occupation.as_deref();
                let s = we_mind::person::work::StartEcon {
                    seed: self.seed,
                    pid,
                    day: lt.day,
                    day_minutes: lt.day_minutes,
                    median: crate::work::pay_of((self.seed, pid), &site, trade, &or.mind.work),
                    occupation: trade,
                    workplace: None,
                    hirer: till,
                    landlord: till,
                    home: None,
                    money: site.tech >= TechTier::Bronze,
                    given,
                };
                match we_mind::person::work::start_econ(&s, &or.mind.work) {
                    Ok(e) => e,
                    Err(e) => {
                        events.extend(self.gap("sim.econ.start", format!("{pid:?}:{e}")));
                        Econ::default()
                    }
                }
            };
        if init.means != Means::Newborn {
            for thing in &init.belongings {
                match GoodId::new(crate::gear::alias(thing)) {
                    Ok(good) => *econ.stock.0.entry(good).or_insert(0) += 1,
                    Err(_) => events.extend(self.gap("sim.gear.bad_key", thing)),
                }
            }
        }
        let grown = kind.body_of_kind();
        let shell = body.as_ref().map_or_else(
            || we_body::needs::Reserves::grown_shell(&grown),
            Body::shell,
        );
        for spec in crate::clothes::outfit(&site, &grown, &shell, &econ.stock) {
            match GoodId::new(spec) {
                Ok(good) => *econ.stock.0.entry(good).or_insert(0) += 1,
                Err(_) => events.extend(self.gap("sim.gear.bad_key", spec)),
            }
        }
        // The masters of the settlement made it, and a ware nobody there can make he has not. That of a newborn is paid now.
        let paid = init.means == Means::Newborn;
        crate::trade::outfit(self, or, init.site, &mut econ.stock, paid, now);
        // What he starts with came from outside the modelled economy, and with it what he has spent of the pay of his
        // last month: it lies in the till he was paid from and will be paid from.
        self.accounts.issue(econ.wallet.cash, &econ.stock);
        if let Some(job) = econ.job.as_ref().filter(|j| j.hirer == till) {
            let saved = match &init.means {
                Means::Home(g) => g.savings.0,
                Means::Drawn | Means::Newborn => 0,
            };
            let spent = Money((job.wage.0 + saved - econ.wallet.cash.0).max(0));
            self.accounts
                .issue(spent, &we_mind::person::money::Stock::default());
            self.accounts.cash.entry(till).or_default().0 += spent.0;
        }
        let m = now.minute().0;
        let occupation = econ.job.as_ref().map(|j| j.occupation.clone());
        // A species nobody knows was reported with the kind.
        let profile = life::species_profile(or, init.species).ok().flatten();
        let of = |id: Option<PersonId>| Some(&self.people.get(id?)?.mind.nature);
        let nature = we_mind::Nature::born(
            self.seed,
            pid,
            profile,
            born.minute().0,
            [of(init.mother), of(init.father)],
        );
        let mut mind = MindState::of(nature, m);
        if let Some(job) = &econ.job {
            // Who has no years written down has been at it since he could work.
            let years = job
                .years
                .unwrap_or_else(|| (age - kind.years(life::work_age_y(site.tech))).max(0.0));
            let day_h = f64::from(lt.day_minutes) / 60.0;
            let shift_h = job
                .shift
                .map_or(day_h / 3.0, |s| f64::from(s.len(lt.day_minutes)) / 60.0);
            let hours_y = shift_h * 365.25 * 24.0 / day_h;
            if let Err(e) = mind.worked_before(
                we_mind::OccupationTable::builtin(),
                &job.occupation,
                years,
                hours_y,
                m,
            ) {
                events.extend(self.gap("sim.mind.start", format!("{pid:?}:{e}")));
            }
            // Where nobody writes yet the keeper of the count has no letters either.
            if site.tech < TechTier::Bronze {
                mind.letters = Default::default();
            }
        }
        self.knowledge.set_keeps(ActorId::Person(pid), &nature.card);
        let person = Person {
            core: PersonCore {
                id: pid,
                natural: init.natural.clone(),
                name: init.name,
                species: init.species,
                sex: init.sex,
                born,
                dies,
                alive: true,
                site: init.site,
                relation: init.relation,
                head: init.head,
                origin: None,
                occupation,
                mother: init.mother,
                father: init.father,
                name_variant: 0,
                given: None,
                succeeded: None,
                in_town,
                lives_in: init.lives_in,
            },
            body,
            mind,
            econ,
            plan: Plan {
                busy_until: m,
                where_: WhereLabel::Home,
                goal: None,
            },
            ext: PlanExt {
                last_meal: m,
                last_drink: m,
                woke: m,
                last_wash: m,
                last_talk: m,
                acts_from: now,
                trail: vec![(init.site, born)],
                ..PlanExt::default()
            },
            langs: Vec::new(),
            literacy: None,
            control: init.control,
            cursor: now,
            scene_held: None,
            held_since: None,
        };
        self.people.insert(pid, person);
        self.lod.insert(pid, site.lod);
        // Nobody is naked until the goods are looked through.
        crate::gear::materialize_items(self, pid);
        let mut kin: Vec<(PersonId, (i8, i8))> = Vec::new();
        if let Some(head) = init.head {
            kin.push((head, rel.tie_start()));
        }
        // A recorded parent has the tie of a parent, whoever is the head.
        kin.extend(parents.into_iter().map(|p| (p, Relation::Son.tie_start())));
        for (other, (c, t)) in kin {
            if other == pid || !self.people.contains(other) {
                continue;
            }
            for (a, b) in [(pid, other), (other, pid)] {
                if self.ties.get(a, b).is_none() {
                    self.ties.insert(a, b, Tie::new(c, t, m));
                }
                // Who later leaves the household is still known to it.
                self.acquainted.acquaint(a, b, m);
            }
        }
        // The larder belongs to who keeps the purse of a household. A newborn brings no food into the world.
        let keeps_purse = init.head.is_none_or(|h| h == pid)
            || !self
                .people
                .get(pid)
                .is_some_and(|p| crate::household::of_the_house(&p.core));
        if init.means != Means::Newborn && keeps_purse {
            crate::larder::start(self, or, pid, now);
        }
        self.schedule_wake(pid, None);
        events.push(SimEvent::Materialised {
            who: pid,
            natural: init.natural,
            site: init.site,
        });
        Ok((pid, events))
    }

    /// Changes the tier of a site and of everybody living there; tier changes are events (7.3).
    pub fn set_site_lod(&mut self, site: SiteId, lod: Lod) -> SimResult<Vec<SimEvent>> {
        let s = self
            .sites
            .get_mut(site)
            .ok_or_else(|| SimError::UnknownSite(format!("{site:?}")))?;
        s.lod = lod;
        let ids: Vec<PersonId> = self
            .people
            .iter()
            .filter(|(_, p)| p.is_at(site))
            .map(|(id, _)| id)
            .collect();
        let mut out = Vec::new();
        for id in ids {
            if self.lod.get(id) != Some(&lod) {
                self.lod.insert(id, lod);
                out.push(SimEvent::LodChanged { who: id, lod });
            }
        }
        Ok(out)
    }

    /// Alive persons present at a site, in id order.
    pub fn residents(&self, site: SiteId) -> Vec<PersonId> {
        self.people
            .living()
            .filter(|(_, p)| p.core.alive && p.is_at(site))
            .map(|(id, _)| id)
            .collect()
    }
}

#[cfg(test)]
mod snapshot_layout_tests {
    use super::*;
    use we_contracts::effect::TraceKind;
    use we_contracts::keys::TraceKey;
    use we_contracts::scales::Channel;

    /// The state has no format number of its own (DECISIONS.md 41): the number of the engine snapshot
    /// refuses an older layout, and a state that lacks a field of this layout does not decode either.
    #[test]
    fn a_state_with_traces_round_trips_and_a_trace_without_its_key_is_refused() {
        let now = Instant::at_minute(0);
        let mut st = WorldState::new(WorldSeed(1), now);
        st.acts.traces.add(
            PlaceId(77),
            TraceKind::Ash,
            TraceKey::from(TraceKind::Ash),
            Channel::Sight,
            ActorId::Person(PersonId(5)),
            now,
            we_acts::FamilyId::core(),
            Some(we_core::time::Span::std_days(3)),
            we_contracts::simple::SimpleValue::NULL,
        );
        let bytes = st.snapshot().expect("snapshot");
        let back: WorldState = canon::from_json_bytes(&bytes).expect("this layout");
        assert_eq!(back.acts, st.acts);
        assert_eq!(back.snapshot().expect("snapshot"), bytes);
        let mut keyless = serde_json::from_slice::<serde_json::Value>(&bytes).expect("json");
        assert!(
            keyless.get("format").is_none(),
            "one number for the whole snapshot"
        );
        let places = keyless["acts"]["traces"]["by_place"]
            .as_object_mut()
            .expect("places");
        for trace in places
            .values_mut()
            .flat_map(|l| l.as_array_mut().expect("traces"))
        {
            assert!(trace
                .as_object_mut()
                .expect("trace")
                .remove("key")
                .is_some());
        }
        let refused =
            canon::from_json_bytes::<WorldState>(&serde_json::to_vec(&keyless).expect("bytes"))
                .err()
                .expect("the state was accepted");
        assert!(
            refused.to_string().contains("missing field `key`"),
            "{refused}"
        );
    }
}

#[cfg(test)]
mod remove_item_tests {
    use super::*;
    use we_contracts::actions::EntityId;
    use we_contracts::keys::StateKey;
    use we_core::id::{CellId, ItemId};

    /// The gear bridge drops extra items through `remove_item`: no open state outlives its item.
    #[test]
    fn dropped_extra_gear_leaves_no_open_state() {
        let or = WorldOracles::bare();
        let now = Instant::at_minute(10_000);
        let site = SiteId {
            cell: CellId(7),
            nth: 0,
        };
        let mut st = WorldState::new(WorldSeed(6), now);
        st.add_site(SiteState::new(site, 45.0, 10.0, now, 1440));
        let mut init = PersonInit::new("p0", site);
        init.age = Some(30.0);
        let who = st.add_person(&or, init).expect("person").0;
        crate::tests::empty_handed(&mut st, who);
        let ropes = |st: &mut WorldState, n: u32| -> Vec<ItemId> {
            st.people
                .get_mut(who)
                .expect("person")
                .econ
                .stock
                .0
                .insert(GoodId::new("rope").expect("good"), n);
            crate::gear::materialize_items(st, who);
            st.items
                .on(ActorId::Person(who))
                .iter()
                .map(|i| i.id)
                .collect()
        };
        let two = ropes(&mut st, 2);
        assert_eq!(two.len(), 2);
        let tied = StateKey::new("tied").expect("key");
        for id in &two {
            st.entity_states.insert(EntityId::Item(*id), tied.clone());
            st.attached.insert(*id);
        }
        let left = ropes(&mut st, 1);
        assert_eq!(left.len(), 1);
        // Only the rope still carried keeps its state and stays attached.
        assert_eq!(
            st.entity_states,
            BTreeMap::from([(EntityId::Item(left[0]), tied)])
        );
        assert_eq!(st.attached.into_iter().collect::<Vec<_>>(), left);
    }
}

#[cfg(test)]
mod hazard_seen_tests {
    use super::*;

    #[test]
    fn a_hazard_event_is_reported_once_and_the_memory_is_bounded() {
        let mut s = SiteState::new(
            SiteId {
                cell: we_core::id::CellId(1),
                nth: 0,
            },
            0.0,
            0.0,
            Instant::at_minute(0),
            1440,
        );
        assert!(s.note_hazard_event("wildfire.d1.wf1"));
        assert!(!s.note_hazard_event("wildfire.d1.wf1"));
        assert!(s.note_hazard_event("wildfire.d1.wf2"));
        for i in 0..2 * HAZARD_EVENTS_KEPT {
            assert!(s.note_hazard_event(&format!("quake.d{i}")));
        }
        assert_eq!(s.hazard_seen.len(), HAZARD_EVENTS_KEPT);
    }
}

#[cfg(test)]
mod site_and_hours_tests {
    use super::*;

    fn site() -> SiteState {
        SiteState::new(
            SiteId {
                cell: we_core::id::CellId(1),
                nth: 0,
            },
            0.0,
            30.0,
            Instant::at_minute(0),
            1440,
        )
    }

    /// The minutes that went by off screen join where they touch, and settling a day leaves only what comes after it.
    #[test]
    fn off_screen_minutes_join_and_are_settled_by_the_day() {
        let mut o = OffHours::default();
        o.add(100, 200);
        o.add(200, 260);
        o.add(300, 300);
        o.add(400, 500);
        assert_eq!(o.spans, [(100, 260), (400, 500)]);
        assert!(o.holds(100) && !o.holds(260) && o.holds(499));
        assert_eq!((o.within(0, 1000), o.within(250, 410)), (260, 20));
        assert_eq!((o.end_of(150), o.end_of(300)), (Some(260), None));
        (o.had, o.missed, o.short) = (2, 1, 3);
        o.settle(450);
        assert_eq!(o.spans, [(450, 500)]);
        assert_eq!(
            (o.had, o.missed, o.short),
            (0, 0, 3),
            "the debt of the body outlives the day"
        );
    }

    /// Two nodes: the second meets what is left of the first, and the people come back in time.
    #[test]
    fn the_losses_of_the_nodes_add_up_and_heal() {
        let mut s = site();
        assert_eq!(s.kept_share(5.0), 1.0);
        s.losses.insert(
            "b".to_string(),
            NodeLoss {
                start: 10.0,
                toll: 0.3,
            },
        );
        s.losses.insert(
            "a".to_string(),
            NodeLoss {
                start: 0.0,
                toll: 0.5,
            },
        );
        assert!((s.lost_ln(0.0) - 0.5).abs() < 1e-12);
        assert!(
            (s.lost_ln(9.0) - 0.32).abs() < 1e-12,
            "nine years at two in a hundred"
        );
        assert!((s.lost_ln(10.0) - 0.6).abs() < 1e-12);
        assert_eq!(s.lost_ln(40.0), 0.0);
        assert_eq!(s.kept_share(40.0), 1.0);
    }

    #[test]
    fn a_town_has_more_people_inside_than_around_it() {
        let mut s = site();
        s.population = 1000;
        assert!(!s.town() && s.urban_people() == 0);
        s.urban_share = 0.6;
        assert!(s.town());
        assert_eq!(s.urban_people(), 600);
        s.set_tech(TechTier::Industrial);
        assert_eq!(
            (s.tech, s.tech_k),
            (
                TechTier::Industrial,
                Some(TechTier::Industrial.index() as f64)
            )
        );
    }

    /// The dead keep the age they died at; the scheduled death of the living is not shown.
    #[test]
    fn years_lived_stop_at_death() {
        let or = WorldOracles::bare();
        let now = Instant::at_minute(we_core::time::MINUTES_PER_YEAR * 100);
        let mut st = WorldState::new(WorldSeed(3), now);
        st.add_site(site());
        let mut init = PersonInit::new("p", site().id);
        init.age = Some(30.0);
        let pid = st.add_person(&or, init).expect("person").0;
        let core = &mut st.people.get_mut(pid).expect("p").core;
        let later = Instant::at_minute(we_core::time::MINUTES_PER_YEAR * 110);
        assert!((core.lived_years(later) - 40.0).abs() < 1e-6);
        (core.alive, core.dies) = (false, now);
        assert!((core.lived_years(later) - 30.0).abs() < 1e-6);
    }

    /// An age or a span the species cannot have is refused aloud, and nobody is written.
    #[test]
    fn an_impossible_age_or_span_is_refused() {
        let or = WorldOracles::bare();
        let mut st = WorldState::new(WorldSeed(3), Instant::at_minute(0));
        st.add_site(site());
        for (age, span) in [
            (Some(121.0), None),
            (Some(-1.0), None),
            (Some(f64::NAN), None),
            (Some(40.0), Some(39.0)),
            (None, Some(70.0)),
        ] {
            let mut init = PersonInit::new("p", site().id);
            (init.age, init.span) = (age, span);
            assert!(st.add_person(&or, init).is_err(), "{age:?} {span:?}");
        }
        assert!(st.people.is_empty());
    }
}
