//! The polity side of the `Society` port (s04 B.5, s04 8.9, s04b F.2): the map lore that comes with a
//! political map, the polity query facade (state cards, events by place, ledgers) and the multi-species
//! coexistence view, plus the port's error type. The record types were defined in we-society and moved
//! here unchanged (same serde form), so the society crate re-exports them and a consumer can read them
//! through the port without depending on we-society.

use crate::genesis::{TechConfig, TechTier};
use crate::keys::SpeciesId;
use crate::ports::PlanetHandle;
use crate::world::{Biosphere, PlanetConditions, PoliticalMap};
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
    #[error("roll must lie in [0, 1)")]
    BadRoll,
    #[error("no home could be placed on this map")]
    NoHome,
    #[error("gift: {0}")]
    Gift(String),
    #[error("history unavailable: {0}")]
    HistoryUnavailable(String),
    #[error("household: {0}")]
    Household(String),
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

/// What the map knows beyond the population record (Python lore_of): province language, faith and
/// kinship kind, state level / law / house, site reasons.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct MapLore {
    pub prov_lang: Vec<u32>,
    pub prov_faith: Vec<i64>,
    pub prov_kin: Vec<i64>,
    pub states: BTreeMap<PolityId, StateLore>,
    pub site_reasons: BTreeMap<SiteId, Vec<SiteReason>>,
    pub history: String,
    /// Where (and why) the history behind this map starts.
    pub origin: Option<HistoryOrigin>,
    /// The genesis species the home was placed for; None for a map without a home.
    pub species: Option<SpeciesId>,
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

/// \[NEW\] The people and the borders of a map without a single name (`Society::genesis_counts`): its
/// countries in the map's order, the country of every settlement (none on a map without people) and the
/// people of every settlement that has any.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct GenesisCounts {
    pub countries: Vec<CountryCount>,
    pub owners: BTreeMap<SiteId, PolityId>,
    pub people: BTreeMap<SiteId, u64>,
}

impl GenesisCounts {
    /// The counts a map holds. `m` passes population_errors: every capital is a settlement of the map.
    pub fn of(m: &PoliticalMap) -> GenesisCounts {
        GenesisCounts {
            countries: m.countries.iter().filter_map(|k| Some(CountryCount { country_id: k.country_id, capital: m.settlement(k.capital_id)?.cell, population: k.population })).collect(),
            owners: m.settlements.iter().filter_map(|s| Some((s.settlement_id, s.country_id?))).collect(),
            people: m.settlements.iter().filter(|s| s.population > 0).map(|s| (s.settlement_id, s.population)).collect(),
        }
    }
}

// ------------------------------------------------------------------ polity facade (s04 B.5)

/// Law code of a polity (laws.code).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum LawCode {
    #[default]
    Custom,
    Written,
    Codified,
}

/// Land law of a polity (laws.land).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Default)]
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

/// The state card of s04 B.5 as the port shows it: the numbers and links other systems read (daily
/// life, law, levies, knowledge). What the full card has besides (government, factions, treaties, figures,
/// cells, area) stays in the society crate.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PolityCard {
    /// The simulator's own state number (not a map country id).
    pub id: u32,
    /// The simulator's own generated name. It is not the name of the country on the map: do not show or
    /// store it (ARCHITECTURE.md 10.2).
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
    /// Events of a place in \[t0, t1), never beyond now, sorted by (t, kind, state, place). An empty list
    /// means that nothing happened there: a place this world does not have is an error whatever the window,
    /// UnknownSettlement for a settlement and Polity for a state or a province.
    fn events_for(&self, place: PolityPlace, t0: f64, t1: f64) -> Result<Vec<PEvent>, SocietyFault>;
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
        let small = cells.get(a).copied().unwrap_or(0).min(cells.get(b).copied().unwrap_or(0)).max(1);
        (f64::from(touch) / f64::from(small)).clamp(0.0, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn laws_keep_their_snake_case_form() {
        for (law, text) in [(LandLaw::Communal, "\"communal\""), (LandLaw::Feudal, "\"feudal\""), (LandLaw::Private, "\"private\"")] {
            assert_eq!(serde_json::to_string(&law).unwrap(), text);
            assert_eq!(serde_json::from_str::<LandLaw>(text).unwrap(), law);
        }
        for (code, text) in [(LawCode::Custom, "\"custom\""), (LawCode::Written, "\"written\""), (LawCode::Codified, "\"codified\"")] {
            assert_eq!(serde_json::to_string(&code).unwrap(), text);
            assert_eq!(serde_json::from_str::<LawCode>(text).unwrap(), code);
        }
        assert_eq!((LandLaw::default(), LawCode::default()), (LandLaw::Communal, LawCode::Custom));
    }

    #[test]
    fn an_event_is_stamped_with_a_share_of_the_year() {
        let e = PEvent { id: 1, year: 12, frac: 0.25, kind: PKind::Famine, scope: Scope::State, state: Some(2), other: None, prov: None, settlement: None, causes: vec![] };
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
        };
        let json = serde_json::to_value(&card).unwrap();
        assert_eq!(json["law"], "written");
        assert_eq!(json["land"], "feudal");
        assert_eq!(json["conscription"], "feudal");
        assert_eq!(serde_json::from_value::<PolityCard>(json).unwrap(), card);
    }
}
