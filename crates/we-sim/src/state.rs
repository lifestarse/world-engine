//! `WorldState` (struct of tables, ARCHITECTURE.md 8.2) and the `Person` aggregate.
use crate::det::person_id;
use crate::error::{SimError, SimResult};
use crate::events::SimEvent;
use crate::law::SocietyStore;
use crate::life;
use crate::oracles::WorldOracles;
use crate::patch::PatchRun;
use crate::polity::{PolityNow, SquadMembership};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_body::body::{Body, StepCtx};
use we_contracts::effect::Party;
use we_contracts::genesis::TechTier;
use we_contracts::keys::{ControllerId, LangId, PolityId, ProvinceId, SpeciesId};
use we_contracts::scales::{LangLevel, Sex};
use we_contracts::world::PlanetRef;
use we_contracts::world_acts::{GuestSource, LevyWay};
use we_core::canon::{self, Hash128};
use we_core::gap::{Gap, GapLog};
use we_core::id::{ActorId, CreatureId, IdAlloc, PersonId, PlaceId, SceneId, SiteId, WorldSeed};
use we_core::sched::{Agenda, Lod, Phase};
use we_core::store::Table;
use we_core::time::{DayClock, Epoch, Instant, LocalDay};
use we_core::units::Money;
use we_mind::agency::queue::{Plan, WhereLabel};
use we_mind::person::money::{Accounts, Stock};
use we_mind::person::ties::Tie;
use we_mind::{Econ, MindState, ObligationStore, TieBook};

/// Save format of the we-sim snapshot (w1 2: "Rust restarts at 1"). 2: a stored trace carries its
/// exact key and its sense (`TraceRec.key`, `TraceRec.channel`) and the state has `WorldState::entity_states` and
/// `WorldState::attached`, so a format-1 state with traces cannot be read and a format-1 reader would lose the open
/// entity states and what is attached. 3: `SiteState.hazard_site` carries the required `Site.t_cold_c` and a displaced
/// person the home place it lost (`Displaced.home`), so a format-2 state with a hazard site cannot be read
/// (DECISIONS 29). 4: `PlanExt` lost the counters `ate_kcal` and `drank_ml`, which an older save would drop in
/// silence, and the checks and contests of acts roll under `we_checks::resolve::act_key`, so a world continued from
/// an older save would get other dice than the build that wrote it. 5: the deferred effects of a going act in
/// `WorldState::acts` name the doer of a wound (`ActEffect::Wound.by`) and its frame keeps the unresolved names per
/// role (`ActFrame.unbound`), so a format-4 state with such an act cannot be read.
pub const SAVE_FORMAT: u32 = 5;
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
            Relation::Mother | Relation::Sister | Relation::Grandmother | Relation::Wife | Relation::Daughter => Some(Sex::Female),
            Relation::Father | Relation::Brother | Relation::Grandfather | Relation::Husband | Relation::Son => Some(Sex::Male),
            _ => None,
        }
    }
    /// A married or cohabiting partner of the household head.
    pub fn is_partner(self) -> bool {
        matches!(self, Relation::Husband | Relation::Wife | Relation::Spouse | Relation::Partner)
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

/// Card of a guest materialised on demand (w1 3.16).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GuestCard {
    pub source: GuestSource,
    pub key: String,
    pub unit: Option<String>,
    pub rank: Option<String>,
    pub gear: Vec<String>,
    pub way: Option<LevyWay>,
    pub building: Option<String>,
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
    pub site: SiteId,
    pub relation: Option<Relation>,
    /// Head of the household this person was created for.
    pub head: Option<PersonId>,
    pub origin: Option<Origin>,
    pub occupation: Option<String>,
    /// \[NEW\] Mother and father of a person born in the simulated world (`vital::births`).
    #[serde(default)]
    pub mother: Option<PersonId>,
    #[serde(default)]
    pub father: Option<PersonId>,
}

impl PersonCore {
    /// Age in standard years at `at`.
    pub fn age_years(&self, at: Instant) -> f64 {
        (at.since(self.born).as_minutes_floor().max(0)) as f64 / we_core::time::MINUTES_PER_YEAR as f64
    }
}

/// Person state owned by we-sim next to we-mind's `Plan` (w1 2 `Plan`, bug 7.14: positions are state).
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct PlanExt {
    pub home: Option<PlaceId>,
    pub squad: Option<SquadMembership>,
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
    pub address: Option<crate::homes::Address>,
    pub displaced: Option<crate::wide::Displaced>,
    /// Where the person has lived: (site, since) rows (w1 3.26.1).
    pub trail: Vec<(SiteId, Instant)>,
    /// Counted carried gear by catalogue key after the last sync (w1 3.20).
    pub gear: BTreeMap<String, u32>,
    /// Body posture set by acts (`Effect::Posture`); None = standing, never set.
    #[serde(default)]
    pub posture: Option<we_contracts::scales::Posture>,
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
    pub card: Option<GuestCard>,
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

/// Per-settlement state (ARCHITECTURE.md 8.2 `SiteState`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SiteState {
    pub id: SiteId,
    pub name: Option<String>,
    pub lod: Lod,
    pub lat: f64,
    pub lon: f64,
    /// Local solar day in minutes (1440 if unknown or tidally locked, w1 3.1).
    pub day_min: u32,
    /// Persisted cursor of the daily pipeline (w1 7.5).
    pub daily_done: Instant,
    pub population: u64,
    pub tech: TechTier,
    pub polity: Option<PolityId>,
    pub province: Option<ProvinceId>,
    pub lang: Option<LangId>,
    /// Reference monthly income of the settlement (w1 8.9 instead of "the head's income").
    pub ref_income: Money,
    /// Multi-flat housing (town) or houses (village).
    pub urban: bool,
    pub hazards: we_hazards::local::HazardLedger,
    pub wide: crate::wide::WideState,
    pub polity_now: Option<PolityNow>,
    /// Wild patch simulation of the open country at this site, when one is active. `advance`
    /// steps it with the world clock while its focus body is alive.
    pub patch: Option<PatchRun>,
    /// Facts of the site for the local hazard stepper, read once from the planet (s10 2.1).
    #[serde(default)]
    pub hazard_site: Option<we_hazards::local::Site>,
    /// Technology level of the map lore (w1 3.26.3); None = unknown, literacy is then None.
    #[serde(default)]
    pub tech_k: Option<f64>,
    /// Law code of the settlement (we-society culture); None = the customary default.
    #[serde(default)]
    pub law_code: Option<we_society::culture::LawCode>,
    /// Cataclysm nodes acting on this site at the last daily step (p5 8.6), to report each onset once.
    #[serde(default)]
    pub cataclysm_seen: std::collections::BTreeSet<String>,
    /// \[NEW\] The last `HAZARD_EVENTS_KEPT` local hazard event ids already written to the log.
    #[serde(default)]
    pub hazard_seen: std::collections::VecDeque<String>,
    /// Grain price factor of the open cataclysm food shock (1 = none) \[NEW\].
    #[serde(default = "one_f64")]
    pub cataclysm_price: f64,
    /// Patch observations not yet reported: they are reported once per local day, at the day
    /// boundary, so the event stream does not depend on how an advance is split \[NEW\].
    #[serde(default)]
    pub patch_pending: u32,
    /// Instant the population count of this site refers to when it was last set from outside
    /// (site creation by default) \[NEW\]: growth is computed in closed form from here.
    #[serde(default)]
    pub pop_since: Option<Instant>,
    /// Closed-form population anchor (base count, instant, last value written) \[NEW\].
    #[serde(default)]
    pub pop_anchor: Option<PopAnchor>,
    /// Weather class of the last simulated local day (`vital::weather_day`) \[NEW\]: a change of
    /// class is reported as an event.
    #[serde(default)]
    pub weather_last: Option<String>,
    /// Index of the settlement's language in the names generator (map lore) \[NEW\]; None = 0.
    #[serde(default)]
    pub name_lang: Option<u32>,
}

/// Closed-form population growth anchor of a site \[NEW\]: `population(t) = round(base *
/// exp(g * std_years(t - at)))`. A population changed by another system (the written value
/// differs from `last`) re-anchors at the instant of the next update.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PopAnchor {
    pub base: u64,
    pub at: Instant,
    pub last: u64,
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
    /// A site with defaults: Background tier, medieval tech, 24 h day.
    pub fn new(id: SiteId, lat: f64, lon: f64, now: Instant) -> SiteState {
        SiteState { id, name: None, lod: Lod::Background, lat, lon, day_min: 1440, daily_done: now, population: 0, tech: TechTier::DEFAULT, polity: None, province: None, lang: None, ref_income: Money(3000), urban: false, hazards: Default::default(), wide: Default::default(), polity_now: None, patch: None, hazard_site: None, tech_k: None, law_code: None, cataclysm_seen: Default::default(), cataclysm_price: 1.0, patch_pending: 0, pop_since: Some(now), pop_anchor: None, weather_last: None, name_lang: None, hazard_seen: Default::default() }
    }
    /// Local clock of the site.
    pub fn clock(&self, epoch: Epoch) -> DayClock {
        crate::time::site_clock(epoch.origin, self.day_min, self.lon)
    }
    /// \[NEW\] (DECISIONS 29) The instant on the minute scale of the site's hazard ledger
    /// (`HazardEvent.start`, `BurningPlace.until`): local day times the day length plus the minute of
    /// that day, on the site's own clock, as the daily step stamps its events. Never the world
    /// minute: the two differ by the epoch and by the longitude of the site.
    pub fn ledger_minute(&self, epoch: Epoch, at: Instant) -> i64 {
        let l = self.clock(epoch).local(at);
        l.day.0 * i64::from(l.day_minutes) + i64::from(l.minute)
    }
}

/// Action counter and idempotency keys (w1 3.7.1).
#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ActState {
    pub n: u64,
    pub keys: BTreeMap<String, u64>,
}

/// The world state: plain serde tables, one writer per store (ARCHITECTURE.md 8.2, 8.3).
#[derive(Clone, Serialize, Deserialize)]
pub struct WorldState {
    pub format: u32,
    pub seed: WorldSeed,
    pub now: Instant,
    pub epoch: Epoch,
    pub planet: Option<PlanetRef>,
    pub ids: IdAlloc,
    pub people: Table<PersonId, Person>,
    pub creatures: Table<CreatureId, Creature>,
    pub sites: Table<SiteId, SiteState>,
    pub items: we_space::items::ItemRegistry,
    pub whereabouts: we_space::whereabouts::WhereaboutsRegistry,
    pub ties: TieBook,
    pub obligations: ObligationStore,
    /// Balances of non-person parties (shops, polities, the world sink).
    pub accounts: Accounts,
    pub knowledge: we_perception::knowledge::Ledger,
    pub polity: Option<we_society::polity::PolityState>,
    pub society: SocietyStore,
    pub names: we_names::NameRegistry,
    pub acts: we_acts::ActsStore,
    pub scenes: Table<SceneId, SceneSlot>,
    pub agenda: Agenda<Wake>,
    pub gaps: GapLog,
    pub lod: Table<PersonId, Lod>,
    pub act: ActState,
    /// Named states of places set by acts (`Effect::PlaceState`, e.g. "fire.lit") \[NEW\].
    #[serde(default)]
    pub place_states: BTreeMap<we_core::id::PlaceId, we_contracts::keys::StateKey>,
    /// Open state keys of other entities set by acts (`Effect::EntityState`, e.g. a rope "tied")
    /// \[NEW\] (requests REQ-ACTS-2). Written as pairs: an entity id is not a JSON map key.
    #[serde(default, with = "we_contracts::validate::pairs", skip_serializing_if = "BTreeMap::is_empty")]
    pub entity_states: BTreeMap<we_contracts::actions::EntityId, we_contracts::keys::StateKey>,
    /// Things an act attached to another (key "attached" of `Effect::EntityState`) until they are
    /// detached or mended \[NEW\]. Kept apart from `entity_states`: it holds next to the condition of the
    /// thing (cut, wet).
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub attached: std::collections::BTreeSet<we_core::id::ItemId>,
    /// Scene-scale marks: doors, holds, concealment, lies, signals, texts, forced states and
    /// external processes (see `marks`) \[NEW\].
    #[serde(default)]
    pub marks: crate::marks::Marks,
}

/// What `add_person` needs.
#[derive(Clone, Debug, PartialEq)]
pub struct PersonInit {
    pub natural: String,
    pub site: SiteId,
    pub relation: Option<Relation>,
    pub head: Option<PersonId>,
    pub age: Option<f64>,
    pub sex: Option<Sex>,
    pub species: Option<SpeciesId>,
    pub occupation: Option<String>,
    pub name: Option<String>,
    pub control: ControlKind,
    /// \[NEW\] Parents known at creation (a birth): recorded as the kin graph's mother and father
    /// and handed to `make_profile` for the heredity of stature and build (we-links request 11).
    pub mother: Option<PersonId>,
    pub father: Option<PersonId>,
}

impl PersonInit {
    pub fn new(natural: impl Into<String>, site: SiteId) -> PersonInit {
        PersonInit { natural: natural.into(), site, relation: None, head: None, age: None, sex: None, species: None, occupation: None, name: None, control: ControlKind::Npc, mother: None, father: None }
    }
}

/// Working age \[NEW\]: below it a person has no job and no rent.
pub const WORK_AGE_Y: f64 = 14.0;

impl WorldState {
    /// An empty world at `now`; the epoch is the creation instant (w1 3.1).
    pub fn new(seed: WorldSeed, now: Instant) -> WorldState {
        WorldState {
            format: SAVE_FORMAT,
            seed,
            now,
            epoch: Epoch::new(now),
            planet: None,
            ids: IdAlloc::default(),
            people: Table::new(),
            creatures: Table::new(),
            sites: Table::new(),
            items: Default::default(),
            whereabouts: Default::default(),
            ties: TieBook::default(),
            obligations: ObligationStore::default(),
            accounts: Accounts::default(),
            knowledge: we_perception::knowledge::Ledger::new(seed),
            polity: None,
            society: SocietyStore::default(),
            names: Default::default(),
            acts: Default::default(),
            scenes: Table::new(),
            agenda: Agenda::new(),
            gaps: GapLog::default(),
            lod: Table::new(),
            act: ActState::default(),
            place_states: BTreeMap::new(),
            entity_states: BTreeMap::new(),
            attached: Default::default(),
            marks: Default::default(),
        }
    }

    /// Takes an item out of the registry together with its open state key and its place in `attached`.
    pub fn remove_item(&mut self, id: we_core::id::ItemId) -> Option<we_contracts::items::Item> {
        self.entity_states.remove(&we_contracts::actions::EntityId::Item(id));
        self.attached.remove(&id);
        self.items.remove(id)
    }

    /// Canonical JSON bytes of the whole state: the snapshot (ARCHITECTURE.md 8.2).
    pub fn snapshot(&self) -> SimResult<Vec<u8>> {
        canon::to_canon_bytes(self).map_err(|e| SimError::Snapshot(e.to_string()))
    }

    /// Restores a snapshot; another save format is refused (w1 3.32.1). The number is read before
    /// the state is decoded: canonical JSON sorts `acts` before `format`, so a full decode would
    /// refuse an old state by the first field it lacks and not by its format.
    pub fn restore(bytes: &[u8]) -> SimResult<WorldState> {
        #[derive(Deserialize)]
        struct FormatOnly {
            format: u32,
        }
        let FormatOnly { format } = canon::from_json_bytes(bytes).map_err(|e| SimError::Snapshot(e.to_string()))?;
        if format != SAVE_FORMAT {
            return Err(SimError::Snapshot(format!("format {format} is not {SAVE_FORMAT}")));
        }
        canon::from_json_bytes(bytes).map_err(|e| SimError::Snapshot(e.to_string()))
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
        self.sites.get(id).ok_or_else(|| SimError::UnknownSite(format!("{id:?}")))
    }

    pub fn person(&self, id: PersonId) -> SimResult<&Person> {
        self.people.get(id).ok_or_else(|| SimError::UnknownPerson(format!("{id:?}")))
    }

    /// Local clock of the site a person lives in (w1 7.12: per-settlement longitude).
    pub fn clock_of(&self, id: PersonId) -> DayClock {
        match self.people.get(id).and_then(|p| self.sites.get(p.core.site)) {
            Some(s) => s.clock(self.epoch),
            None => crate::time::site_clock(self.epoch.origin, 1440, 0.0),
        }
    }

    /// Body step context of a person at `at`.
    pub fn step_ctx(&self, id: PersonId, at: Instant) -> StepCtx {
        let lt = self.clock_of(id).local(at);
        StepCtx { day_min: f64::from(lt.day_minutes), local_min: f64::from(lt.minute) }
    }

    /// Sets who drives a person (w1 4.1 `set_controlled`).
    pub fn set_control(&mut self, id: PersonId, control: ControlKind) -> SimResult<()> {
        let p = self.people.get_mut(id).ok_or_else(|| SimError::UnknownPerson(format!("{id:?}")))?;
        p.control = control;
        Ok(())
    }

    /// (Re)schedules the NPC wake-up of a person on the agenda at its `busy_until`.
    pub fn schedule_wake(&mut self, id: PersonId, old_busy: Option<i64>) {
        if let Some(old) = old_busy {
            self.agenda.cancel(Instant::at_minute(old), PHASE_WAKE, id.0);
        }
        if let Some(p) = self.people.get(id) {
            if p.core.alive {
                self.agenda.push(Instant::at_minute(p.plan.busy_until), PHASE_WAKE, id.0, Wake::Person(id));
            }
        }
    }

    /// Adds a person by natural key and runs the section starters (w1 3.9-3.13). Idempotent:
    /// the same natural key gives the same id and an existing person is returned unchanged.
    pub fn add_person(&mut self, or: &WorldOracles, init: PersonInit) -> SimResult<(PersonId, Vec<SimEvent>)> {
        let now = self.now;
        self.add_person_at(or, init, now)
    }

    /// `add_person` at an explicit instant \[NEW\]: daily systems run at a boundary instant that
    /// the clock has not reached yet (`vital::births`), so the creation instant is passed in.
    pub fn add_person_at(&mut self, or: &WorldOracles, mut init: PersonInit, now: Instant) -> SimResult<(PersonId, Vec<SimEvent>)> {
        let pid = person_id(self.seed, &init.natural);
        if self.people.contains(pid) {
            return Ok((pid, Vec::new()));
        }
        let site = self.site(init.site)?.clone();
        let mut events = Vec::new();
        let rel = init.relation.unwrap_or(Relation::Acquaintance);
        // [NEW] Everybody has a sex: the given one, else the one the relation word implies, else
        // a keyed even draw (the body, names and births need it).
        if init.sex.is_none() {
            init.sex = rel.implied_sex().or_else(|| Some(if crate::det::stream(self.seed, crate::det::D_LIFE).sub(pid).unit("sex") < 0.5 { Sex::Female } else { Sex::Male }));
        }
        let (age, span) = match init.age {
            Some(a) if a.is_finite() && a >= 0.0 => {
                let a = a.min(120.0);
                // A household head always draws the first-person span (w1 3.2 step 4, 3.4).
                (a, life::span_of(self.seed, pid, rel, a))
            }
            _ if rel == Relation::Head => {
                let (a, _) = life::contact_years(self.seed, pid, Relation::Acquaintance);
                (a, life::span_of_first(self.seed, pid, a))
            }
            _ => life::contact_years(self.seed, pid, rel),
        };
        let (born, dies) = life::born_dies(now, age, span);
        let lt = site.clock(self.epoch).local(now);
        let ctx = StepCtx { day_min: f64::from(lt.day_minutes), local_min: f64::from(lt.minute) };
        // Heredity from the recorded parents (h2 of stature and build, we-body); the population
        // parameters of the site are still the defaults (we-links request 11, population port).
        let (mother, father) = (init.mother.filter(|m| self.people.contains(*m)), init.father.filter(|f| self.people.contains(*f)));
        let parents: Vec<PersonId> = [mother, father].into_iter().flatten().collect();
        let body = match we_body::profile::make_profile(self.seed, pid, age, init.sex, None, false, &we_body::profile::PopulationParams::default(), &parents, &or.body)
            .and_then(|prof| Body::new(ActorId::Person(pid), self.seed, prof, now, &ctx, &or.body))
        {
            Ok(b) => Some(b),
            Err(e) => {
                events.extend(self.gap("sim.body.start", format!("{pid:?}:{e}")));
                None
            }
        };
        let econ = if age < WORK_AGE_Y {
            Econ { stock: Stock::start(), ..Econ::default() }
        } else {
            let s = we_mind::person::work::StartEcon { seed: self.seed, pid, day: lt.day, day_minutes: lt.day_minutes, median: site.ref_income, occupation: init.occupation.as_deref(), workplace: None, hirer: Party::World, landlord: Party::World, home: None };
            match we_mind::person::work::start_econ(&s, &or.mind.work) {
                Ok(e) => e,
                Err(e) => {
                    events.extend(self.gap("sim.econ.start", format!("{pid:?}:{e}")));
                    Econ { stock: Stock::start(), ..Econ::default() }
                }
            }
        };
        let m = now.minute().0;
        let occupation = init.occupation.clone().or_else(|| econ.job.as_ref().map(|j| j.occupation.clone()));
        let person = Person {
            core: PersonCore { id: pid, natural: init.natural.clone(), name: init.name, species: init.species, sex: init.sex, born, dies, alive: true, site: init.site, relation: init.relation, head: init.head, origin: None, occupation, mother, father },
            body,
            mind: MindState::fresh(self.seed, pid, m),
            econ,
            plan: Plan { busy_until: m, where_: WhereLabel::Home, goal: None },
            ext: PlanExt { last_meal: m, last_drink: m, woke: m, last_wash: m, last_talk: m, trail: vec![(init.site, born)], ..PlanExt::default() },
            langs: Vec::new(),
            literacy: None,
            control: init.control,
            cursor: now,
            scene_held: None,
            card: None,
        };
        self.people.insert(pid, person);
        self.lod.insert(pid, site.lod);
        if let Some(head) = init.head {
            if head != pid && self.people.contains(head) {
                let (c, t) = rel.tie_start();
                if self.ties.get(pid, head).is_none() {
                    self.ties.insert(pid, head, Tie::new(c, t, m));
                }
                if self.ties.get(head, pid).is_none() {
                    self.ties.insert(head, pid, Tie::new(c, t, m));
                }
            }
        }
        self.schedule_wake(pid, None);
        events.push(SimEvent::Materialised { who: pid, natural: init.natural, site: init.site });
        Ok((pid, events))
    }

    /// Changes the tier of a site and of everybody living there; tier changes are events (7.3).
    pub fn set_site_lod(&mut self, site: SiteId, lod: Lod) -> SimResult<Vec<SimEvent>> {
        let s = self.sites.get_mut(site).ok_or_else(|| SimError::UnknownSite(format!("{site:?}")))?;
        s.lod = lod;
        let ids: Vec<PersonId> = self.people.iter().filter(|(_, p)| p.core.site == site).map(|(id, _)| id).collect();
        let mut out = Vec::new();
        for id in ids {
            if self.lod.get(id) != Some(&lod) {
                self.lod.insert(id, lod);
                out.push(SimEvent::LodChanged { who: id, lod });
            }
        }
        Ok(out)
    }

    /// Alive persons living at a site, in id order.
    pub fn residents(&self, site: SiteId) -> Vec<PersonId> {
        self.people.iter().filter(|(_, p)| p.core.alive && p.core.site == site).map(|(id, _)| id).collect()
    }
}

#[cfg(test)]
mod save_format_tests {
    use super::*;
    use we_contracts::effect::TraceKind;
    use we_contracts::keys::TraceKey;
    use we_contracts::scales::Channel;

    /// A save of format 1, 3 (`PlanExt` with the intake counters, act dice under the old key) or 4 still
    /// decodes, so only its number can refuse it.
    #[test]
    fn an_older_save_is_refused_by_its_format() {
        let st = WorldState::new(WorldSeed(7), Instant::at_minute(0));
        let bytes = st.snapshot().expect("snapshot");
        let back = WorldState::restore(&bytes).expect("this build's own format");
        assert_eq!(back.snapshot().expect("snapshot"), bytes);
        let mut old: serde_json::Value = serde_json::from_slice(&bytes).expect("json");
        for format in [1, 3, 4] {
            old["format"] = format.into();
            let old = serde_json::to_vec(&old).expect("bytes");
            assert_eq!(WorldState::restore(&old).err(), Some(SimError::Snapshot(format!("format {format} is not {SAVE_FORMAT}"))));
        }
    }

    fn refusal(state: &serde_json::Value) -> String {
        match WorldState::restore(&serde_json::to_vec(state).expect("bytes")) {
            Ok(_) => panic!("the state was accepted"),
            Err(e) => e.to_string(),
        }
    }

    #[test]
    fn an_old_state_is_refused_by_its_format_number() {
        let now = Instant::at_minute(0);
        let mut st = WorldState::new(WorldSeed(1), now);
        let old_format = format!("format 1 is not {SAVE_FORMAT}");
        // Without traces every field of a format-1 state still decodes: only the number tells.
        let mut bare = serde_json::from_slice::<serde_json::Value>(&st.snapshot().expect("snapshot")).expect("json");
        bare["format"] = serde_json::json!(1);
        let msg = refusal(&bare);
        assert!(msg.contains(&old_format), "{msg}");
        // A format-1 trace has no key: the state no longer decodes and is still refused by number.
        st.acts.traces.add(PlaceId(77), TraceKind::Ash, TraceKey::from(TraceKind::Ash), Channel::Sight, ActorId::Person(PersonId(5)), now, we_acts::FamilyId::core(), Some(we_core::time::Span::std_days(3)), we_contracts::simple::SimpleValue::NULL);
        let bytes = st.snapshot().expect("snapshot");
        assert_eq!(WorldState::restore(&bytes).expect("this format").acts, st.acts);
        let mut keyless = serde_json::from_slice::<serde_json::Value>(&bytes).expect("json");
        let places = keyless["acts"]["traces"]["by_place"].as_object_mut().expect("places");
        for trace in places.values_mut().flat_map(|l| l.as_array_mut().expect("traces")) {
            assert!(trace.as_object_mut().expect("trace").remove("key").is_some());
        }
        let msg = refusal(&keyless);
        assert!(msg.contains("missing field `key`"), "{msg}");
        keyless["format"] = serde_json::json!(1);
        let msg = refusal(&keyless);
        assert!(msg.contains(&old_format), "{msg}");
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
        let site = SiteId { cell: CellId(7), nth: 0 };
        let mut st = WorldState::new(WorldSeed(6), now);
        st.add_site(SiteState::new(site, 45.0, 10.0, now));
        let mut init = PersonInit::new("p0", site);
        init.age = Some(30.0);
        let who = st.add_person(&or, init).expect("person").0;
        let ropes = |st: &mut WorldState, n: u32| -> Vec<ItemId> {
            st.people.get_mut(who).expect("person").ext.gear = BTreeMap::from([("rope".to_string(), n)]);
            crate::gear::materialize_items(st, who);
            st.items.on(ActorId::Person(who)).iter().map(|i| i.id).collect()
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
        assert_eq!(st.entity_states, BTreeMap::from([(EntityId::Item(left[0]), tied)]));
        assert_eq!(st.attached.into_iter().collect::<Vec<_>>(), left);
    }
}

#[cfg(test)]
mod hazard_seen_tests {
    use super::*;

    #[test]
    fn a_hazard_event_is_reported_once_and_the_memory_is_bounded() {
        let mut s = SiteState::new(SiteId { cell: we_core::id::CellId(1), nth: 0 }, 0.0, 0.0, Instant::at_minute(0));
        assert!(s.note_hazard_event("wildfire.d1.wf1"));
        assert!(!s.note_hazard_event("wildfire.d1.wf1"));
        assert!(s.note_hazard_event("wildfire.d1.wf2"));
        for i in 0..2 * HAZARD_EVENTS_KEPT {
            assert!(s.note_hazard_event(&format!("quake.d{i}")));
        }
        assert_eq!(s.hazard_seen.len(), HAZARD_EVENTS_KEPT);
    }
}
