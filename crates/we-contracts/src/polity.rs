//! The polity side of the `Society` port (s04 B.5, s04 8.9, s04b F.2): the map lore that comes with a
//! political map, the polity query facade (state cards, events by place, ledgers) and the multi-species
//! coexistence view, plus the port's error type. The record types were defined in we-society and moved
//! here unchanged (same serde form), so the society crate re-exports them and a consumer can read them
//! through the port without depending on we-society.

use crate::genesis::{TechConfig, TechTier};
use crate::keys::{PlanetId, SpeciesId};
use crate::ports::PlanetHandle;
use crate::scales::Sex;
use crate::world::{Biosphere, PlanetConditions, PoliticalMap, SpeciesCount, SpeciesProfile};
use crate::world_acts::LevyWay;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_core::id::{CellId, PolityId, ProvinceId, SiteId};

/// Calendar year of the polity models.
pub type Year = i64;

// ------------------------------------------------------------------ inputs and errors

/// The world a society query is about: the planet behind the port, its conditions, the biosphere and
/// `WorldConfig.tech` (where the tech tier of every species and year comes from, C2).
#[derive(Clone, Copy)]
pub struct SocietyWorld<'a> {
    pub planet: &'a dyn PlanetHandle,
    pub conditions: &'a PlanetConditions,
    pub biosphere: &'a Biosphere,
    pub tech: &'a TechConfig,
}

/// Why a species cannot leave the Neolithic on a planet (it has no fire).
#[derive(Copy, Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum FireLimit {
    #[error("it lives in water")]
    WaterHabitat,
    #[error("its body cannot handle fire")]
    NoFire,
    #[error("the air holds too little oxygen for a fire")]
    ThinOxygen,
}

/// The caller's knowledge of places: weather, bodies and water. The society knows a cell by its yearly mean only.
#[derive(Clone, Copy)]
pub struct HomeTest<'a> {
    /// Local days a place must be lived through to pass.
    pub days: u32,
    /// Whole local days, at most `days`, that the reference bodies of the species live at (lat, lon). None =
    /// unknown: the place is not taken.
    pub lived: &'a dyn Fn(&SpeciesProfile, f64, f64) -> Option<u32>,
    /// Whether open water lies at (lat, lon): the trades of the water need it.
    pub water: &'a dyn Fn(f64, f64) -> bool,
}

/// Why a society query has no answer (s04b F.2-F.4 error cases, s04 A.3.10 history unavailable, B.5
/// polity errors).
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum SocietyFault {
    #[error("the year is not a finite non-negative number")]
    BadYear,
    #[error("the biosphere has no species")]
    NoSpecies,
    #[error("a genesis biosphere has its own map: use genesis_map")]
    GenesisBiosphere,
    #[error("the planet cannot hold the requested tech: no settlement sites")]
    NoSites,
    #[error("the genesis species is not in the biosphere")]
    SpeciesMissing,
    #[error("unknown settlement")]
    UnknownSettlement,
    /// The map has no settlement at all (point_at has nothing to be near).
    #[error("the map has no settlement")]
    NoSettlement,
    /// s04b C.5 rule 6: the genesis year must have the requested tier.
    #[error("the tech schedule gives {have:?} at the genesis year, not the requested {want:?}")]
    TechMismatch { want: TechTier, have: TechTier },
    /// No year mends this: the species has no fire.
    #[error("species {species} stays {have:?} in every year, {want:?} was asked for: {why}")]
    TechByFire {
        species: SpeciesId,
        want: TechTier,
        have: TechTier,
        why: FireLimit,
    },
    #[error("roll must lie in [0, 1)")]
    BadRoll,
    /// No settlement of the species stands on land (persons live on land).
    #[error("species {species} has no settlement on land (it lives in water: {water})")]
    NoLandHome { species: SpeciesId, water: bool },
    /// There are land settlements, but none of the tried ones has a dry spot.
    #[error("no home could be placed on this map")]
    NoHome,
    #[error("gift: {0}")]
    Gift(String),
    #[error("history unavailable: {0}")]
    HistoryUnavailable(String),
    #[error("household: {0}")]
    Household(String),
    /// The caller cannot make a head of this species.
    #[error("head: {0}")]
    Head(String),
    /// The planet columns behind the handle are inconsistent (PlanetColumns::errors).
    #[error("planet columns: {0}")]
    Planet(String),
    /// The targets of the chronicle's space branch could not be listed (s04b C.3.4).
    #[error("space targets: {0}")]
    Targets(String),
    /// The space branch is on but the society was built without a target provider.
    #[error("the chronicle's space branch needs a target provider")]
    NoTargetProvider,
    /// A polity query failed (time ran backwards, unknown state or province).
    #[error("polity: {0}")]
    Polity(String),
}

// ------------------------------------------------------------------ map lore (s04b F.2)

/// Why a settlement stands where it stands. Order = the "first reason" order of s04b F.5.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SiteReason {
    Harbor,
    Estuary,
    Coast,
    Lake,
    Confluence,
    River,
    Pass,
    Ore,
    Salt,
    Crossing,
    Trade,
    CoastShelf,
    Vent,
    Reef,
    Aquifer,
    Cavern,
    Farmland,
    Habitat,
}

/// Why the history behind a map starts where it does (s04 7.2: no silent turnover).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RestartCause {
    /// No earlier forcing input: the segment starts at cosmic year 0.
    CosmicStart,
    /// The planet's minds appear (CivWorld.minds_from).
    MindsArrive,
    /// A new chronicle epoch (Chronicle mode).
    Epoch,
    /// The lead species changed tech tier, so the province grid (PolityGeo) changed.
    TechTier,
    /// \[NEW\] The HORIZON_YEARS cost cap inside one long segment.
    Horizon,
}

/// Where the run behind a map starts: 'start' (the first simulated year, WINDOW years of warm-up before
/// the segment when the run is the segment's first), the forced 'segment' start and its cause.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryOrigin {
    pub start: Year,
    pub segment: Year,
    pub cause: RestartCause,
}

/// A colony of the civilisation that lives in the year of the map.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ColonyLore {
    pub planet: PlanetId,
    pub ly: f64,
    pub since: Year,
    pub free: bool,
    pub people: u64,
}

/// A planet with minds of its own that a ship of the civilisation has reached.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContactLore {
    pub planet: PlanetId,
    pub since: Year,
}

/// What the space branch of the chronicle holds in one year; empty without the branch.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct SpaceLore {
    pub colonies: Vec<ColonyLore>,
    pub contacts: Vec<ContactLore>,
    pub empire: bool,
}

/// \[NEW\] A language in the tree of those it came from.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tongue {
    /// Languages of one family are known to have been one.
    pub family: u32,
    /// The row of the language it parted from; None = nobody knows of one.
    pub parent: Option<u32>,
    /// The part of the words of its parent it still has.
    pub kept: f64,
    /// The language of another family it has taken most words from, and the part of its words that are of it.
    pub lent: Option<(u32, f64)>,
}

/// \[NEW\] The languages of a map: the living ones first, under their numbers, then the dead ones they came from. Empty = nobody
/// knows how they came to be.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Tongues(pub Vec<Tongue>);

impl Tongues {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    /// A language and those it came from, each with the part of its words that is left.
    fn line(&self, tongue: u32) -> Vec<(u32, f64)> {
        let (mut out, mut at, mut left) = (Vec::new(), Some(tongue), 1.0);
        while let Some((n, t)) = at.and_then(|n| Some((n, self.0.get(n as usize)?))) {
            out.push((n, left));
            left *= t.kept;
            // A parent stands after its children, so the way up ends.
            at = t.parent.filter(|p| *p > n);
        }
        out
    }
    /// The part of the everyday words that two languages have in common, 1 = one language.
    pub fn shared(&self, a: u32, b: u32) -> f64 {
        if a == b {
            return 1.0;
        }
        let (a, b) = (self.line(a), self.line(b));
        let both = a
            .iter()
            .find_map(|x| Some((x.1, b.iter().find(|y| y.0 == x.0)?.1)));
        both.map_or(0.0, |(x, y)| x * y)
    }
}

/// \[NEW\] One faith: what its people tell of the things nobody can explain.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Creed {
    /// What people elsewhere would call it.
    pub kind: String,
    /// Whom they turn to, and the part of the unexplained that lies at his door. What goes by itself is left out.
    pub powers: BTreeMap<String, f64>,
    /// To whom the dead go; empty = nowhere.
    pub dead: String,
}

/// \[NEW\] What the people of a map speak and tell. Empty = nobody knows how it came to be.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tellings {
    pub tongues: Tongues,
    /// By the number of the faith.
    pub creeds: Vec<Creed>,
    /// Per province: how much each thing nobody can explain is on their minds; together 1.
    pub met: Vec<BTreeMap<String, f64>>,
}

/// What the map knows beyond the population record (Python lore_of): province language, faith and
/// kinship kind, state level / law / house, site reasons.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct MapLore {
    pub prov_lang: Vec<u32>,
    /// \[NEW\] How the languages of `prov_lang` and the faiths of `prov_faith` came to be.
    pub told: Tellings,
    pub prov_faith: Vec<i64>,
    pub prov_kin: Vec<i64>,
    pub states: BTreeMap<PolityId, StateLore>,
    pub site_reasons: BTreeMap<SiteId, Vec<SiteReason>>,
    pub history: String,
    /// Where (and why) the history behind this map starts.
    pub origin: Option<HistoryOrigin>,
    /// The genesis species the home was placed for; None for a map without a home.
    pub species: Option<SpeciesId>,
    /// Days the reference bodies live at the home (`HomeTest::lived`); None = no home or no test.
    pub home_days: Option<u32>,
    pub space: SpaceLore,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StateLore {
    pub level: i64,
    pub law: i64,
    pub house: i64,
    pub faith: i64,
    pub founded: Year,
    pub capital_province: ProvinceId,
    pub at_war_with: Option<PolityId>,
    pub army_share: f64,
}

/// \[NEW\] One country of a map without its name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CountryCount {
    pub country_id: PolityId,
    /// The cell of the capital settlement.
    pub capital: CellId,
    pub population: u64,
}

/// \[NEW\] The people and the borders of a map without a single name (`Society::genesis_counts`): its tier, its
/// countries in the map's order, the country of every settlement (none on a map without people), the people,
/// townspeople and species of every settlement that has any, why the settlements stand where they stand, and
/// the space branch.
#[derive(Clone, Debug, PartialEq)]
pub struct GenesisCounts {
    pub countries: Vec<CountryCount>,
    pub owners: BTreeMap<SiteId, PolityId>,
    pub people: BTreeMap<SiteId, u64>,
    pub tech: TechTier,
    /// Townspeople of every settlement that has any.
    pub urban: BTreeMap<SiteId, u64>,
    /// People by species of every settlement that has any people; only species with people there, map order.
    pub species: BTreeMap<SiteId, Vec<SpeciesCount>>,
    /// Every settlement of the grid of the year.
    pub reasons: BTreeMap<SiteId, Vec<SiteReason>>,
    pub space: SpaceLore,
    /// \[NEW\] What its people speak and tell.
    pub told: Tellings,
}

impl GenesisCounts {
    /// The counts a map holds, with its lore. `m` passes population_errors: every capital is a settlement of the map.
    pub fn of(m: &PoliticalMap, lore: &MapLore) -> GenesisCounts {
        GenesisCounts {
            countries: m
                .countries
                .iter()
                .filter_map(|k| {
                    Some(CountryCount {
                        country_id: k.country_id,
                        capital: m.settlement(k.capital_id)?.cell,
                        population: k.population,
                    })
                })
                .collect(),
            owners: m
                .settlements
                .iter()
                .filter_map(|s| Some((s.settlement_id, s.country_id?)))
                .collect(),
            people: m
                .settlements
                .iter()
                .filter(|s| s.population > 0)
                .map(|s| (s.settlement_id, s.population))
                .collect(),
            tech: m.tech,
            urban: m
                .settlements
                .iter()
                .filter(|s| s.urban > 0)
                .map(|s| (s.settlement_id, s.urban))
                .collect(),
            species: m
                .settlements
                .iter()
                .filter(|s| s.population > 0)
                .map(|s| {
                    (
                        s.settlement_id,
                        s.species.iter().filter(|c| c.people > 0).cloned().collect(),
                    )
                })
                .collect(),
            reasons: lore.site_reasons.clone(),
            space: lore.space.clone(),
            told: lore.told.clone(),
        }
    }
}

// ------------------------------------------------------------------ polity facade (s04 B.5)

/// Law code of a polity (laws.code).
#[derive(
    Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Default,
)]
#[serde(rename_all = "snake_case")]
pub enum LawCode {
    #[default]
    Custom,
    Written,
    Codified,
}

/// Land law of a polity (laws.land).
#[derive(
    Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Default,
)]
#[serde(rename_all = "snake_case")]
pub enum LandLaw {
    #[default]
    Communal,
    Feudal,
    Private,
}

/// A place for 'events_for'. A settlement number is the index in `PoliticalMap.settlements` of the genesis
/// map of the same world, a province number its `ProvinceId` there; a state number is the simulator's own
/// (`PolityCard.id`), not a `CountryId` of the map.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PolityPlace {
    World,
    State(u32),
    Province(u32),
    Settlement(u32),
}

/// Event kinds of B.1 (era_turnover dropped with the blocks, s04 7.2) plus the \[NEW\] ones.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PKind {
    StateFounded,
    TaxChange,
    Conscription,
    Famine,
    Siege,
    Epidemic,
    RegimeChange,
    Succession,
    SuccessionCrisis,
    WarDeclared,
    Peace,
    ProvinceLost,
    StateFell,
    Secession,
    Collapse,
    Unification,
    Alliance,
    TradeTreaty,
    Vassalage,
    Annexation,
    /// \[NEW\] the ruling house changed.
    HouseChange,
    /// \[NEW\] people moved between provinces (8.7).
    Migration,
    /// \[NEW\] the ruler of a state became the ruler's chosen heir by decree.
    HeirNamed,
}

/// Scope of an event (B.5 events_for, s04 4).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    World,
    State,
    Place,
}

/// Typed cause of an event (s04 8.4: enum payloads and event-id links instead of cause strings).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PCause {
    Event(u32),
    Value(f64),
    NoFront,
    CapitalLost,
    NoHeir,
    Heir(u32),
    Decision,
    Tribal,
    Exclave,
}

/// One polity event (s04 B.1 / B.5 events_for).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PEvent {
    pub id: u32,
    pub year: Year,
    /// When in the polity year it happened, 0..1: a share, so it does not depend on the length of a day.
    pub frac: f64,
    pub kind: PKind,
    pub scope: Scope,
    pub state: Option<u32>,
    /// The other party (war, treaty, parent state, absorbing state).
    pub other: Option<u32>,
    pub prov: Option<u32>,
    pub settlement: Option<u32>,
    pub causes: Vec<PCause>,
}

impl PEvent {
    /// Time as a year fraction.
    pub fn t(&self) -> f64 {
        self.year as f64 + self.frac
    }
}

/// One yearly ledger row (B.5 ledger).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct LedgerRow {
    pub p0: f64,
    pub p1: f64,
    pub tax: f64,
    pub army: f64,
    pub food: f64,
}

/// \[NEW\] Who rules a state. The numbers are the simulator's own.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RulerCard {
    pub figure: u32,
    pub since: Year,
    pub sex: Sex,
    pub house: u32,
}

/// The state card of s04 B.5 as the port shows it: the numbers and links other systems read (daily
/// life, law, levies, knowledge). What the full card has besides (government, factions, treaties, figures,
/// cells, area) stays in the society crate.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PolityCard {
    /// The simulator's own state number (not a map country id).
    pub id: u32,
    /// The simulator's own generated name. It is not the name of the country on the map: do not show or
    /// store it (ARCHITECTURE.md 10.2). The port's reader names a state by its map country and the name service.
    pub name: String,
    pub alive: bool,
    pub population: u64,
    pub urban: u64,
    /// Soldiers (may be fractional in the model).
    pub army: f64,
    /// Sum of the state's settlement card guards (s04 B.5).
    pub guard: u64,
    pub tax: f64,
    pub treasury: f64,
    pub stability: f64,
    pub legitimacy: f64,
    /// Food stock in months.
    pub food: f64,
    pub conscription: LevyWay,
    pub law: LawCode,
    /// Land law (estates exist only under a feudal one, s04b D.1).
    pub land: LandLaw,
    /// Capital settlement number (the index in the settlements of the genesis map, see `PolityPlace`).
    pub capital: u32,
    pub founded: Year,
    pub died: Option<Year>,
    pub overlord: Option<u32>,
    /// Province numbers (`ProvinceId` of the genesis map).
    pub provinces: Vec<u32>,
    pub vassals: Vec<u32>,
    pub wars: Vec<u32>,
    pub allies: Vec<u32>,
    pub neighbours: Vec<u32>,
    pub ruler: RulerCard,
    /// Language number of the state.
    pub language: u32,
    pub faith: u32,
    /// Kind of the faith ("sky_cult", ...).
    pub faith_kind: String,
}

/// \[NEW\] What the province gives to a settlement, besides the price of grain (settlement_grain).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SettlementFacts {
    /// Price of a kg of iron on the settlement card, in the unit of the kit budgets.
    pub iron_price: f64,
    /// Price index of salt, iron, cloth, timber in the province (1 = normal).
    pub goods: [f64; 4],
    pub faith: u32,
    pub faith_kind: String,
}

/// \[NEW\] A province as the world outside the simulator has to know it: where its main settlement lies.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProvinceSpot {
    pub id: u32,
    pub cell: CellId,
}

/// \[NEW\] How far the people of a settlement are from the count of the map history (1 = as counted).
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PeopleFactor {
    /// Refugees gone and come, and famine after a bad year of the weather.
    pub moved: f64,
    /// The dead of cataclysm nodes and of the famine after them.
    pub lost: f64,
}

/// \[NEW\] The one count of the people of a settlement.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SitePeople {
    pub people: u64,
    /// Those of them who live in its town.
    pub urban: u64,
    /// The share its land has kept after the dead of cataclysm nodes, who are missing in `people`.
    pub kept: f64,
}

/// \[NEW\] A settlement that another reaches on the roads, and what its land gives its people.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NearSite {
    pub site: SiteId,
    /// Days of the way there for a traveller of the tier, and the part of them on water.
    pub days: f64,
    pub by_water: f64,
    pub people: u64,
    /// What a head gets of its need in a usual year out of the land of the settlement, and the last harvest against the
    /// usual one.
    pub fed: f64,
    pub harvest: f64,
    /// Salt, iron, coal and copper in its ground, 0..1.
    pub ores: [f64; 4],
    /// Land for each head, km2.
    pub land_km2: f64,
    /// \[NEW\] What the holder of the land takes of its harvest for each head, needs a year, and the settlement where his
    /// barns lie; None = nobody holds it, or an age of machines, whose taxes are money.
    #[serde(default)]
    pub dues: f64,
    #[serde(default)]
    pub seat: Option<SiteId>,
}

/// \[NEW\] What one polity year brings to a province from outside the simulator.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProvinceInput {
    /// Harvest against the usual one (1 = usual), all causes.
    pub harvest: f64,
    /// The same without cataclysms.
    pub harvest_weather: f64,
    /// Share of the people killed.
    pub deaths: f64,
    /// Share of the survivors driven out.
    pub displaced: f64,
    /// A state seated here breaks down.
    pub collapse: bool,
}

/// A usual year: the full harvest and no losses.
impl Default for ProvinceInput {
    fn default() -> ProvinceInput {
        ProvinceInput {
            harvest: 1.0,
            harvest_weather: 1.0,
            deaths: 0.0,
            displaced: 0.0,
            collapse: false,
        }
    }
}

/// \[NEW\] Soldiers fallen or taken, and fines in person-years of output.
#[derive(Copy, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StateInput {
    pub army_lost: f64,
    pub fines: f64,
}

/// \[NEW\] Battle score in favour of a, in the unit of the war score.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WarInput {
    pub a: u32,
    pub b: u32,
    pub score: f64,
}

/// \[NEW\] Everything one polity year takes from outside. Missing rows: nothing happened there.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PolityYearInput {
    pub provinces: BTreeMap<u32, ProvinceInput>,
    pub states: BTreeMap<u32, StateInput>,
    pub wars: Vec<WarInput>,
}

/// The running polity world of s04 B.5 behind the port: time only runs forward; every query reads the
/// present (or finished years) and never the future.
pub trait PolityQuery: Send {
    /// Current time in years.
    fn now(&self) -> f64;
    /// Current calendar year.
    fn year(&self) -> Year;
    /// advance(years >= 0), only forward.
    fn advance(&mut self, years: f64) -> Result<(), SocietyFault>;
    /// The state that owns a cell now (None = no living state).
    fn state_of(&self, cell: CellId) -> Option<u32>;
    /// State numbers, ascending.
    fn states(&self, alive_only: bool) -> Vec<u32>;
    fn state_card(&self, id: u32) -> Result<PolityCard, SocietyFault>;
    /// \[NEW\] The guards of one settlement of the map (s04 B.5 settlement card); `PolityCard.guard` is
    /// their sum over the state. UnknownSettlement for a site this world does not have.
    fn settlement_guard(&self, site: SiteId) -> Result<u64, SocietyFault>;
    /// \[NEW\] The price of grain at one settlement of the map against a normal year (s04 B.5 settlement card,
    /// `prices.grain`; 1 = normal). UnknownSettlement for a site this world does not have.
    fn settlement_grain(&self, site: SiteId) -> Result<f64, SocietyFault>;
    /// \[NEW\] What else the province gives to one settlement of the map. UnknownSettlement for a site this
    /// world does not have.
    fn settlement_facts(&self, site: SiteId) -> Result<SettlementFacts, SocietyFault>;
    /// \[NEW\] How far the people of one settlement are now from the count of the map history.
    /// UnknownSettlement for a site this world does not have.
    fn people_factor(&self, site: SiteId) -> Result<PeopleFactor, SocietyFault>;
    /// \[NEW\] Who lives in one settlement now. UnknownSettlement for a site this world does not have.
    fn settlement_people(&self, site: SiteId) -> Result<SitePeople, SocietyFault>;
    /// \[NEW\] The settlement itself and those that lie nearest to it on the roads, within so many days, the nearest first.
    /// Empty = nobody knows the roads.
    fn near(&self, _site: SiteId, _days: f64) -> Result<Vec<NearSite>, SocietyFault> {
        Ok(Vec::new())
    }
    /// \[NEW\] The input of the year that the next step simulates. Replaces one fed before.
    fn feed(&mut self, input: PolityYearInput);
    /// \[NEW\] All provinces with a settlement, ascending.
    fn provinces(&self) -> Vec<ProvinceSpot>;
    /// \[NEW\] Language number of the province of a cell; None = no province.
    fn language_of(&self, cell: CellId) -> Option<u32>;
    /// Events of a place in \[t0, t1), never beyond now, sorted by (t, kind, state, place). An empty list
    /// means that nothing happened there: a place this world does not have is an error whatever the window,
    /// UnknownSettlement for a settlement and Polity for a state or a province.
    fn events_for(&self, place: PolityPlace, t0: f64, t1: f64)
        -> Result<Vec<PEvent>, SocietyFault>;
    /// The yearly row of a finished year.
    fn ledger(&self, id: u32, year: Year) -> Option<LedgerRow>;
}

// ------------------------------------------------------------------ coexistence (s04 8.9)

/// A contact edge between a province of one species and a province of another.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Contact {
    /// Indices into Coexistence.species, a < b.
    pub a: usize,
    pub b: usize,
    pub prov_a: u32,
    pub prov_b: u32,
    /// Cells of province a that touch province b (shared or adjacent).
    pub cells: u32,
    /// Both provinces lie in the same cells somewhere (e.g. land dwellers over a lake people).
    pub overlap: bool,
}

/// One species' own polity layer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SpeciesPolity {
    pub species_id: SpeciesId,
    pub tier: TechTier,
    pub provinces: u32,
    pub sites: u32,
    /// Living states of its history at the year (0 without a history: no sites).
    pub states: u32,
    /// People of its history at the year.
    pub people: f64,
    /// History fingerprint (hex), empty without a history.
    pub history: String,
}

/// \[NEW\] s04 8.9 multi-species coexistence: the per-species polity layers and their contact edges.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Coexistence {
    pub year: i64,
    /// Lead order (share-descending, then id).
    pub species: Vec<SpeciesPolity>,
    /// Sorted by (a, b, prov_a, prov_b).
    pub contacts: Vec<Contact>,
}

impl Coexistence {
    /// Contact edges of one species pair.
    pub fn between(&self, a: usize, b: usize) -> impl Iterator<Item = &Contact> + '_ {
        let (a, b) = (a.min(b), a.max(b));
        self.contacts.iter().filter(move |c| c.a == a && c.b == b)
    }

    /// \[NEW\] contact pressure of a species pair: touching cells over the smaller species' cell count,
    /// in [0, 1]. A consumer (diplomacy, war between species, trade) can scale its rates by it.
    pub fn pressure(&self, a: usize, b: usize, cells: &[u32]) -> f64 {
        let touch: u32 = self.between(a, b).map(|c| c.cells).sum();
        let small = cells
            .get(a)
            .copied()
            .unwrap_or(0)
            .min(cells.get(b).copied().unwrap_or(0))
            .max(1);
        (f64::from(touch) / f64::from(small)).clamp(0.0, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn laws_keep_their_snake_case_form() {
        for (law, text) in [
            (LandLaw::Communal, "\"communal\""),
            (LandLaw::Feudal, "\"feudal\""),
            (LandLaw::Private, "\"private\""),
        ] {
            assert_eq!(serde_json::to_string(&law).unwrap(), text);
            assert_eq!(serde_json::from_str::<LandLaw>(text).unwrap(), law);
        }
        for (code, text) in [
            (LawCode::Custom, "\"custom\""),
            (LawCode::Written, "\"written\""),
            (LawCode::Codified, "\"codified\""),
        ] {
            assert_eq!(serde_json::to_string(&code).unwrap(), text);
            assert_eq!(serde_json::from_str::<LawCode>(text).unwrap(), code);
        }
        assert_eq!(
            (LandLaw::default(), LawCode::default()),
            (LandLaw::Communal, LawCode::Custom)
        );
    }

    #[test]
    fn an_event_is_stamped_with_a_share_of_the_year() {
        let e = PEvent {
            id: 1,
            year: 12,
            frac: 0.25,
            kind: PKind::Famine,
            scope: Scope::State,
            state: Some(2),
            other: None,
            prov: None,
            settlement: None,
            causes: vec![],
        };
        assert_eq!(e.t(), 12.25);
        let json = serde_json::to_value(&e).unwrap();
        assert_eq!(json["frac"], 0.25);
        assert_eq!(serde_json::from_value::<PEvent>(json).unwrap(), e);
    }

    #[test]
    fn a_polity_card_round_trips_through_json() {
        let card = PolityCard {
            id: 3,
            name: "Realm".into(),
            alive: false,
            population: 1500,
            urban: 400,
            army: 12.5,
            guard: 7,
            tax: 0.125,
            treasury: -30.25,
            stability: 0.5,
            legitimacy: 0.75,
            food: 6.5,
            conscription: LevyWay::Feudal,
            law: LawCode::Written,
            land: LandLaw::Feudal,
            capital: 11,
            founded: -40,
            died: Some(210),
            overlord: Some(1),
            provinces: vec![4, 5],
            vassals: vec![6],
            wars: vec![2],
            allies: vec![8, 9],
            neighbours: vec![1, 2, 8],
            ruler: RulerCard {
                figure: 9,
                since: 100,
                sex: Sex::Female,
                house: 4,
            },
            language: 2,
            faith: 1,
            faith_kind: "sky_cult".into(),
        };
        let json = serde_json::to_value(&card).unwrap();
        assert_eq!(json["law"], "written");
        assert_eq!(json["land"], "feudal");
        assert_eq!(json["conscription"], "feudal");
        assert_eq!(
            json["ruler"],
            serde_json::json!({"figure": 9, "since": 100, "sex": "female", "house": 4})
        );
        assert_eq!(serde_json::from_value::<PolityCard>(json).unwrap(), card);
    }

    #[test]
    fn the_input_of_a_year_round_trips_and_is_a_usual_year_by_default() {
        let usual = ProvinceInput::default();
        assert_eq!(
            (
                usual.harvest,
                usual.harvest_weather,
                usual.deaths,
                usual.displaced,
                usual.collapse
            ),
            (1.0, 1.0, 0.0, 0.0, false)
        );
        assert_eq!(
            StateInput::default(),
            StateInput {
                army_lost: 0.0,
                fines: 0.0
            }
        );
        let input = PolityYearInput {
            provinces: BTreeMap::from([(
                4,
                ProvinceInput {
                    harvest: 0.5,
                    harvest_weather: 0.75,
                    deaths: 0.125,
                    ..usual
                },
            )]),
            states: BTreeMap::from([(
                2,
                StateInput {
                    army_lost: 30.0,
                    fines: 1.5,
                },
            )]),
            wars: vec![WarInput {
                a: 2,
                b: 3,
                score: -0.25,
            }],
        };
        let text = serde_json::to_string(&input).unwrap();
        assert_eq!(
            serde_json::from_str::<PolityYearInput>(&text).unwrap(),
            input
        );
        let none = PolityYearInput::default();
        assert!(none.provinces.is_empty() && none.states.is_empty() && none.wars.is_empty());
    }

    #[test]
    fn the_counts_hold_what_the_map_and_its_lore_hold() {
        let mut m = crate::consistency::tests::good_map();
        // a settlement without people keeps its reasons and has no other row
        m.settlements[3].population = 0;
        m.settlements[3].urban = 0;
        m.settlements[3].rural = 0;
        m.settlements[0].species.push(SpeciesCount {
            species_id: SpeciesId(2),
            people: 0,
        });
        let site = |i: usize| m.settlements[i].settlement_id;
        let space = SpaceLore {
            colonies: vec![ColonyLore {
                planet: PlanetId(5),
                ly: 4.5,
                since: 2100,
                free: false,
                people: 900,
            }],
            contacts: vec![ContactLore {
                planet: PlanetId(6),
                since: 2150,
            }],
            empire: true,
        };
        let lore = MapLore {
            site_reasons: m
                .settlements
                .iter()
                .map(|s| (s.settlement_id, vec![SiteReason::River]))
                .collect(),
            space: space.clone(),
            ..MapLore::default()
        };
        let c = GenesisCounts::of(&m, &lore);
        assert_eq!(c.tech, m.tech);
        assert_eq!(
            (
                c.people.len(),
                c.urban.len(),
                c.species.len(),
                c.reasons.len()
            ),
            (3, 3, 3, 4)
        );
        assert_eq!((c.people[&site(0)], c.urban[&site(0)]), (100, 50));
        assert_eq!(
            c.species[&site(0)],
            vec![SpeciesCount {
                species_id: SpeciesId(1),
                people: 100
            }]
        );
        assert!(!c.people.contains_key(&site(3)) && !c.species.contains_key(&site(3)));
        assert_eq!(c.space, space);
        assert_eq!(
            serde_json::from_str::<SpaceLore>(&serde_json::to_string(&space).unwrap()).unwrap(),
            space
        );
    }

    #[test]
    fn faults_say_what_is_wrong() {
        let f = SocietyFault::TechByFire {
            species: SpeciesId(1),
            want: TechTier::Iron,
            have: TechTier::Neolithic,
            why: FireLimit::ThinOxygen,
        };
        let text = f.to_string();
        assert!(
            text.contains("Neolithic")
                && text.contains("Iron")
                && text.ends_with("too little oxygen for a fire"),
            "{text}"
        );
        assert_eq!(
            SocietyFault::Head("too young".into()).to_string(),
            "head: too young"
        );
        assert!(SocietyFault::NoLandHome {
            species: SpeciesId(1),
            water: true
        }
        .to_string()
        .contains("no settlement on land"));
    }
}
