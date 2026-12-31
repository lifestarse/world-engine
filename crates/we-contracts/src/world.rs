//! Planet, cosmos, life, society, scene-request and memory records (s01 3.4).

use crate::env::PlacePhysics;
use crate::error::ContractError;
use crate::keys::*;
use crate::scales::*;
use crate::simple::SimpleValue;
use crate::validate::{is_default, is_false, Errs, Record};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_core::canon::Hash128;
use we_core::error::InvalidReason;
use we_core::geo::{GeoPoint, Xy};
use we_core::id::WorldSeed;
use we_core::time::{Instant, Minute};
use we_core::units::Money;

/// Standard years since the start of the timeline (cosmic scale, f64; s01 2).
#[derive(Copy, Clone, Debug, PartialEq, PartialOrd, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct CosmicYear(pub f64);

impl CosmicYear {
    pub fn get(self) -> f64 {
        self.0
    }
}

/// A planet address: world seed, 5-level path (supercluster, cluster, galaxy, star, planet) and the
/// 63-bit hash id of that path (ARCHITECTURE.md 5.1).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanetRef {
    pub seed: WorldSeed,
    pub path: [i64; 5],
    pub planet_id: PlanetId,
}

impl Record for PlanetRef {}

fn as_on_earth() -> f64 {
    1.0
}

/// Summary of the ONE real planet model (no second model allowed).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanetConditions {
    #[serde(rename = "ref")]
    pub planet: PlanetRef,
    pub world_type: String,
    pub star_class: String,
    pub star_mass_sun: f64,
    pub star_age_gyr: f64,
    pub gravity_g: f64,
    pub pressure_bar: f64,
    pub o2_bar: f64,
    pub t_surface_k: f64,
    pub sea_fraction: f64,
    pub land_fraction: f64,
    pub ice_fraction: f64,
    /// Hydrothermal vents under a sea (s03 8.10: plate tectonics or strong volcanism, and a sea).
    pub hydrothermal_vents: bool,
    pub solar_day_h: f64,
    /// Length of the planet's year in standard days of 24 h.
    pub year_days: f64,
    pub has_life: bool,
    pub land_plants: bool,
    /// Carbon that life binds, kg a year: the food of all that lives there.
    pub growth_kg_yr: f64,
    /// The part of it that grows on land; the rest grows in the water.
    pub land_growth_kg_yr: f64,
    pub biosphere_from: Option<CosmicYear>,
    /// The first bodies that move by themselves: from them the kinds of the planet branch.
    pub movers_from: Option<CosmicYear>,
    /// Life covers the land from here on.
    pub green_land_from: Option<CosmicYear>,
    pub minds_from: Option<CosmicYear>,
    pub life_until: Option<CosmicYear>,
    /// \[NEW\] How often great dyings come, the Earth = 1: great stones and floods of lava.
    #[serde(default = "as_on_earth")]
    pub dyings: f64,
    pub fingerprint: Hash128,
    /// Specific gas constant of the planet's dry air, J/(kg K).
    pub air_gas_constant: f64,
    /// Heat capacity of the planet's air at constant pressure, J/(kg K).
    pub air_cp_j_kg_k: f64,
    /// Fall of the air temperature with height, K/km.
    pub lapse_k_per_km: f64,
    /// Months, equinox and tilt of the planet's year; None = no sky. The key is required: a record without
    /// it is refused, not read as a world without a sky.
    #[serde(deserialize_with = "Option::deserialize")]
    pub calendar: Option<PlanetCalendar>,
    /// Which try of a search for a world this planet is (0 = the first, and every planet nobody searched for). Another
    /// try at the same address is another planet, with a life of its own.
    pub draw: u32,
}

/// The year of a planet as its sky gives it.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanetCalendar {
    /// Months in one year of the planet.
    pub months: u32,
    /// Time of the last northern spring equinox at or before the epoch (second 0 of the sky), s, <= 0.
    pub equinox_offset_s: f64,
    /// Axial tilt, degrees 0..180.
    pub obliquity_deg: f64,
    pub tidally_locked: bool,
}

impl Record for PlanetCalendar {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.rule(
            self.months == 0,
            "calendar.months",
            "a year has at least one month",
        );
        e.finite("calendar.equinox_offset_s", self.equinox_offset_s);
        e.rule(
            self.equinox_offset_s > 0.0,
            "calendar.equinox_offset_s",
            "the equinox lies at or before the epoch",
        );
        e.range("calendar.obliquity_deg", self.obliquity_deg, 0.0, 180.0);
        e.finish()
    }
}

impl PlanetConditions {
    /// Gravity and air at the reference level of the planet (sea level). A place above it takes
    /// `PlacePhysics::at_pressure` with its own pressure.
    pub fn sea_level(&self) -> PlacePhysics {
        PlacePhysics {
            gravity_ms2: self.gravity_g * we_core::units::G0,
            pressure_bar: self.pressure_bar,
            o2_bar: self.o2_bar,
            r_dry: self.air_gas_constant,
            cp_j_kg_k: self.air_cp_j_kg_k,
        }
    }
}

impl Record for PlanetConditions {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.positive("star_mass_sun", self.star_mass_sun);
        e.nonneg("star_age_gyr", self.star_age_gyr);
        e.positive("gravity_g", self.gravity_g);
        e.nonneg("pressure_bar", self.pressure_bar);
        e.nonneg("o2_bar", self.o2_bar);
        e.rule(
            self.o2_bar > self.pressure_bar,
            "o2_bar",
            "partial pressure above total",
        );
        e.positive("t_surface_k", self.t_surface_k);
        e.share("sea_fraction", self.sea_fraction);
        e.share("land_fraction", self.land_fraction);
        e.share("ice_fraction", self.ice_fraction);
        e.positive("solar_day_h", self.solar_day_h);
        e.positive("year_days", self.year_days);
        e.nonneg("growth_kg_yr", self.growth_kg_yr);
        e.nonneg("land_growth_kg_yr", self.land_growth_kg_yr);
        e.rule(
            self.land_growth_kg_yr > self.growth_kg_yr,
            "land_growth_kg_yr",
            "more on land than in all",
        );
        e.rule(
            !self.has_life && self.growth_kg_yr > 0.0,
            "growth_kg_yr",
            "no life but growth",
        );
        e.rule(
            !self.has_life && self.biosphere_from.is_some(),
            "biosphere_from",
            "no life but a biosphere start",
        );
        e.rule(
            self.minds_from.is_some() && self.biosphere_from.is_none(),
            "minds_from",
            "minds without a biosphere",
        );
        e.rule(
            self.movers_from.is_some() && self.biosphere_from.is_none(),
            "movers_from",
            "moving bodies without a biosphere",
        );
        if let (Some(b), Some(m)) = (self.biosphere_from, self.minds_from) {
            e.rule(m.0 < b.0, "minds_from", "minds before the biosphere");
        }
        e.nonneg("dyings", self.dyings);
        e.positive("air_gas_constant", self.air_gas_constant);
        e.positive("air_cp_j_kg_k", self.air_cp_j_kg_k);
        e.nonneg("lapse_k_per_km", self.lapse_k_per_km);
        if let Some(c) = &self.calendar {
            e.nested(c);
        }
        e.finish()
    }
}

/// \[NEW\] What the body of a kind gives its minds, read off its traits in the tree of life; the default is man's. How a mind
/// feels, learns and forgets is worked out from it by those who use it (we-mind, we-perception).
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct MindCard {
    /// The brain over that of a beast of the same mass.
    pub quotient: f64,
    /// How many live together.
    pub herd: f64,
    /// The part of its food it has to catch, 0..1.
    pub hunts: f64,
    /// What a day teaches it, over what it teaches a man.
    pub learns: f64,
    /// How much of a thought its signals carry, 0..1: speech all of it, a scent hardly any.
    pub words: f64,
    /// Every child has two parents: their genes are mixed anew in it.
    pub mixes: bool,
}

impl Default for MindCard {
    fn default() -> Self {
        MindCard {
            quotient: 6.6,
            herd: 150.0,
            hunts: 0.3,
            learns: 1.0,
            words: 1.0,
            mixes: true,
        }
    }
}

impl MindCard {
    /// \[A\] How long it keeps what it has learned, over how long a man does: the root of the brain.
    pub fn keeps(&self) -> f64 {
        we_core::math::sqrt(self.quotient / MindCard::default().quotient)
    }
    /// \[A\] How many things it holds in mind at once where a man holds `man`. Hardly depends on the brain: a chick holds three,
    /// a man four.
    pub fn at_once(&self, man: usize) -> usize {
        let k = we_core::math::sqrt(self.keeps());
        we_core::math::round(man as f64 * k).max(1.0) as usize
    }
}

/// One species of a biosphere. Society copies the fields it needs by name (we-society
/// `tech::Species::from_profile`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpeciesProfile {
    pub species_id: SpeciesId,
    pub is_human: bool,
    pub solo_mind: bool,
    pub name: String,
    pub habitat: Habitat,
    /// omnivore, herbivore, fungivore, filter, ... (society DIETS)
    pub diet: PropKey,
    pub fire: bool,
    pub density: f64,
    pub communication: Communication,
    pub lifespan_y: f64,
    pub maturity_y: f64,
    pub o2_min_bar: f64,
    pub t_min_c: f64,
    pub t_max_c: f64,
    pub p_min_bar: f64,
    pub p_max_bar: f64,
    /// Typical adult body mass, kg (s03 3.30).
    pub mass_kg: f64,
    /// \[NEW\] What its own fur or feathers keep off, clo; 0 = a bare skin.
    #[serde(default)]
    pub coat_clo: f64,
    /// The species' own sex system (s03 3.30).
    pub sex_system: SexSystem,
    /// Manipulator grade (grip, dexterity) 0..1 (s03 3.30; s04b C.3.1 step 2).
    pub manipulator: f64,
    /// Highest tech tier the body allows, 0..=16 (s03 3.30, 8.10; s04b C.3.1 step 2).
    pub tech_cap: u8,
    /// Signals the species produces, the primary one first; never empty.
    pub signals: Vec<Signal>,
    /// Senses with their reach at scene scale, m.
    pub senses: BTreeMap<Sense, f64>,
    /// Sees in the dark (a tapetum).
    pub night_eyes: bool,
    /// Own speed as a share of the template human's (1 = human).
    pub pace: f64,
    /// The grown body can run, swim, dig (s03 3.34).
    pub run: bool,
    pub swim: bool,
    pub dig: bool,
    /// \[NEW\] What its body gives its minds.
    #[serde(default)]
    pub mind: MindCard,
}

impl SpeciesProfile {
    /// The signal its words go by.
    pub fn signal(&self) -> Signal {
        self.signals[0]
    }
    /// Reach of a sense, m; 0 = none.
    pub fn reach_m(&self, s: Sense) -> f64 {
        self.senses.get(&s).copied().unwrap_or(0.0)
    }
    /// What it makes at best of words sent by `s`.
    pub fn takes_in(&self, s: Signal) -> HearLevel {
        s.best_level(self.reach_m(s.sense()) > 0.0, &self.signals)
    }
}

/// Highest tech tier of the scale (`SpeciesProfile::tech_cap` <= this).
pub const TECH_CAP_MAX: u8 = 16;

/// Lowest manipulator grade (`SpeciesProfile::manipulator`) that does fine work: s03 3.34 (`Write`,
/// `can_hold` with `fine`), the Fine tag and the top living-tech limit of the tech tree (s04b C.2,
/// C.3.1), and the species gate of an act (s11 3.4).
pub const FINE_GRIP: f64 = 0.6;

impl Record for SpeciesProfile {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.non_empty("species.name", &self.name);
        e.nonneg("species.density", self.density);
        e.positive("species.lifespan_y", self.lifespan_y);
        e.positive("species.maturity_y", self.maturity_y);
        e.rule(
            self.maturity_y >= self.lifespan_y,
            "species.maturity_y",
            "maturity at or after the lifespan",
        );
        e.nonneg("species.o2_min_bar", self.o2_min_bar);
        e.finite("species.t_min_c", self.t_min_c);
        e.finite("species.t_max_c", self.t_max_c);
        e.rule(
            self.t_min_c >= self.t_max_c,
            "species.t_min_c",
            "empty temperature window",
        );
        e.nonneg("species.p_min_bar", self.p_min_bar);
        e.nonneg("species.p_max_bar", self.p_max_bar);
        e.rule(
            self.p_min_bar > self.p_max_bar,
            "species.p_min_bar",
            "empty pressure window",
        );
        e.positive("species.mass_kg", self.mass_kg);
        e.nonneg("species.coat_clo", self.coat_clo);
        e.share("species.manipulator", self.manipulator);
        e.rule(
            self.tech_cap > TECH_CAP_MAX,
            "species.tech_cap",
            "above the highest tech tier",
        );
        e.rule(
            self.signals.is_empty(),
            "species.signals",
            "a species that signals nothing has no people",
        );
        e.rule(
            self.signals
                .iter()
                .any(|s| !self.senses.contains_key(&s.sense())),
            "species.signals",
            "a signal its own kind cannot receive",
        );
        e.rule(
            self.signals
                .first()
                .is_some_and(|s| s.class() != self.communication),
            "species.communication",
            "not the class of the primary signal",
        );
        e.rule(
            self.senses.values().any(|r| !(r.is_finite() && *r > 0.0)),
            "species.senses",
            "a reach is a positive number of metres",
        );
        e.positive("species.pace", self.pace);
        e.positive("species.mind.quotient", self.mind.quotient);
        e.positive("species.mind.herd", self.mind.herd);
        e.share("species.mind.hunts", self.mind.hunts);
        e.positive("species.mind.learns", self.mind.learns);
        e.share("species.mind.words", self.mind.words);
        e.finish()
    }
}

/// Minds of one epoch on one planet.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Biosphere {
    #[serde(rename = "ref")]
    pub planet: PlanetRef,
    pub epoch: i64,
    pub year: CosmicYear,
    pub species: Vec<SpeciesProfile>,
    /// Same order as species; sums to 1.
    pub shares: Vec<f64>,
    /// Built by genesis (Python "first_life").
    #[serde(default, skip_serializing_if = "is_false")]
    pub genesis: bool,
}

impl Biosphere {
    pub fn species(&self, id: SpeciesId) -> Option<&SpeciesProfile> {
        self.species.iter().find(|s| s.species_id == id)
    }
    pub fn has_human(&self) -> bool {
        self.species.iter().any(|s| s.is_human)
    }
}

impl Record for Biosphere {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.finite("biosphere.year", self.year.0);
        e.rule(
            self.species.len() != self.shares.len(),
            "biosphere.shares",
            "one share per species",
        );
        e.unique("biosphere.species", &self.species, |s| s.species_id);
        for s in &self.shares {
            e.share("biosphere.shares", *s);
        }
        if !self.shares.is_empty() {
            let sum = we_core::math::sum_neumaier(self.shares.iter().copied());
            e.rule(
                (sum - 1.0).abs() >= 1e-9,
                "biosphere.shares",
                "shares must sum to 1",
            );
        }
        for s in &self.species {
            e.nested(s);
        }
        e.finish()
    }
}

/// Facts about one body the life model gives (brain imprint, age).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BodyFacts {
    pub species_id: SpeciesId,
    pub is_human: bool,
    pub solo_mind: bool,
    pub imprint: f64,
    pub age_years: f64,
}

impl Record for BodyFacts {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.share("body_facts.imprint", self.imprint);
        e.nonneg("body_facts.age_years", self.age_years);
        e.finish()
    }
}

scale!(
    /// \[NEW\] Life stage of a body draft (Python free string).
    LifeStage { Infant => "infant", Child => "child", Youth => "youth", Adult => "adult", Elder => "elder" });

/// Draft of a new body (age, span, sex, stage).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BodyDraft {
    pub species_id: SpeciesId,
    pub age_years: f64,
    pub span_years: f64,
    pub sex: Sex,
    pub stage: LifeStage,
    pub phase: i32,
}

impl Record for BodyDraft {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.nonneg("draft.age_years", self.age_years);
        e.positive("draft.span_years", self.span_years);
        e.rule(
            self.age_years > self.span_years,
            "draft.age_years",
            "older than the life span",
        );
        e.finish()
    }
}

/// People of one species.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpeciesCount {
    pub species_id: SpeciesId,
    pub people: u64,
}

key_type!(
    /// Settlement tier key of the political map ("village", "town", "city", "big_city").
    TierKey,
    crate::keys::is_dotted
);
key_type!(
    /// Relation key of a known person ("mother", "friend", "employer").
    RelationKey,
    crate::keys::is_dotted
);

/// A settlement of the political map.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settlement {
    pub settlement_id: SiteId,
    pub name: String,
    pub tier: TierKey,
    pub lat: f64,
    pub lon: f64,
    pub cell: CellId,
    pub population: u64,
    pub urban: u64,
    pub rural: u64,
    pub species: Vec<SpeciesCount>,
    pub province_id: ProvinceId,
    pub country_id: Option<PolityId>,
    pub is_port: bool,
}

/// A province of the political map.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Province {
    pub province_id: ProvinceId,
    pub name: String,
    pub country_id: Option<PolityId>,
    pub population: u64,
    pub settlement_ids: Vec<SiteId>,
}

/// A country (state) of the political map.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Country {
    pub country_id: PolityId,
    pub name: String,
    pub capital_id: SiteId,
    pub population: u64,
    pub province_ids: Vec<ProvinceId>,
}

/// The political map of a planet in one year. MUST pass 'population_errors'.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PoliticalMap {
    #[serde(rename = "ref")]
    pub planet: PlanetRef,
    pub year: CosmicYear,
    pub tech: crate::genesis::TechTier,
    pub population: u64,
    /// Planet population according to the civilisation model.
    pub civ_population: u64,
    /// People in provinces without a country.
    pub unclaimed_population: u64,
    pub by_species: Vec<SpeciesCount>,
    pub countries: Vec<Country>,
    pub provinces: Vec<Province>,
    pub settlements: Vec<Settlement>,
}

impl PoliticalMap {
    pub fn settlement(&self, id: SiteId) -> Option<&Settlement> {
        self.settlements.iter().find(|s| s.settlement_id == id)
    }
    pub fn province(&self, id: ProvinceId) -> Option<&Province> {
        self.provinces.iter().find(|p| p.province_id == id)
    }
    pub fn country(&self, id: PolityId) -> Option<&Country> {
        self.countries.iter().find(|c| c.country_id == id)
    }
}

impl Record for PoliticalMap {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        for s in &self.settlements {
            e.range("settlement.lat", s.lat, -90.0, 90.0);
            e.range("settlement.lon", s.lon, -180.0, 180.0);
        }
        e.0.extend(
            crate::consistency::population_errors(self)
                .into_iter()
                .map(|i| ContractError::Inconsistent {
                    what: "political_map",
                    issue: i.to_string(),
                }),
        );
        e.finish()
    }
}

/// Deterministic pick of a spot in a settlement ('roll' in [0, 1)).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlaceQuery {
    pub settlement_id: SiteId,
    pub roll: f64,
}

impl Record for PlaceQuery {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.rule(
            !(self.roll >= 0.0 && self.roll < 1.0),
            "place_query.roll",
            "roll must be in [0, 1)",
        );
        e.finish()
    }
}

/// A point of the world where a scene may play.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScenePoint {
    #[serde(rename = "ref")]
    pub planet: PlanetRef,
    pub year: CosmicYear,
    pub lat: f64,
    pub lon: f64,
    pub cell: CellId,
    pub biome: BiomeKey,
    pub elev_m: f64,
    pub t_mean_c: f64,
    pub is_land: bool,
    pub settlement_id: SiteId,
    pub settlement_name: String,
    pub province_id: ProvinceId,
    pub province_name: String,
    pub country_id: Option<PolityId>,
    pub country_name: Option<String>,
    pub local_people: u64,
    pub tech: crate::genesis::TechTier,
}

impl ScenePoint {
    pub fn geo(&self) -> Option<GeoPoint> {
        GeoPoint::new(self.lat, self.lon).ok()
    }
}

impl Record for ScenePoint {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.range("point.lat", self.lat, -90.0, 90.0);
        e.range("point.lon", self.lon, -180.0, 180.0);
        e.finite("point.elev_m", self.elev_m);
        e.finite("point.t_mean_c", self.t_mean_c);
        e.rule(
            self.country_id.is_some() != self.country_name.is_some(),
            "point.country_name",
            "country id and name go together",
        );
        e.finish()
    }
}

/// A person known at genesis.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KnownPerson {
    pub person_id: PersonId,
    pub name: String,
    pub relation: RelationKey,
    pub settlement_id: SiteId,
    pub city: String,
    /// s04b F.5 `person_sex`; None = not given by the source (older saves, stubs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sex: Option<crate::scales::Sex>,
    /// s04b F.5 occupation of the person; None = none (a child, an elder) or not given by the source
    /// (older saves, stubs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub occupation: Option<PropKey>,
    /// Does the person live in the town part of the settlement?
    pub in_town: bool,
    /// \[NEW\] Kin of the lived generations of the settlement (we-society `village`): his age in real years, and whether he
    /// lives under the roof of the home. None = the source knows neither.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub age_years: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lives_in: Option<bool>,
    /// \[NEW\] His parents, when they are people of the same record (`HomeSetup.people` or `HomeSetup.houses`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mother: Option<PersonId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub father: Option<PersonId>,
}

/// \[NEW\] Somebody under the roof of kin of the genesis head who live apart.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KinMember {
    /// That of a `KnownPerson` when the genesis head counts him among his own kin.
    pub person_id: PersonId,
    /// What he is to the head of this house; "head" = the head himself.
    pub relation: RelationKey,
    pub sex: Sex,
    /// Real years.
    pub age_years: f64,
    /// He goes to work, in the trade of the home.
    pub works: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mother: Option<PersonId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub father: Option<PersonId>,
}

/// \[NEW\] A house of kin of the genesis head in his settlement, as the lived generations have it (we-society `village`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KinHouse {
    /// Its part of the field, and of the food laid by, 1 = that of the mean house.
    pub land: f64,
    pub store: f64,
    /// The head first.
    pub members: Vec<KinMember>,
}

/// \[NEW\] What is fixed about the head of a genesis home before the home is drawn.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeadFacts {
    pub age_years: f64,
    pub sex: Sex,
    /// From this age a person works.
    pub work_age_y: f64,
    /// From this age a person has a partner; a child at home a year later.
    pub partner_age_y: f64,
}

/// The starting household of ANY person (Python FirstHome, generalised).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HomeSetup {
    pub city_id: SiteId,
    pub city_kind: TierKey,
    pub housing: PropKey,
    pub occupation: PropKey,
    pub workplace: PropKey,
    pub address: String,
    pub currency: CurrencyKey,
    pub monthly_income: Money,
    pub monthly_rent: Money,
    pub savings: Money,
    pub people: Vec<KnownPerson>,
    pub belongings: Vec<GoodId>,
    pub point: ScenePoint,
    /// Does the household live in the town part of the settlement?
    pub in_town: bool,
    /// The parent who earns, rents and owns here when the head is below the working age or, before the industrial tier,
    /// lives unmarried in the house of a parent; None = the head himself. occupation, workplace, monthly_income, monthly_rent, savings and belongings are the holder's.
    /// The key is required: a record without it is refused.
    #[serde(deserialize_with = "Option::deserialize")]
    pub holder: Option<PersonId>,
    /// \[NEW\] The part of the field of the settlement this house has: 1 = that of the mean house. None = nobody counted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub land: Option<f64>,
    /// \[NEW\] The part of the food laid by of the last harvest this house has: 1 = that of the mean house. None = nobody counted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub store: Option<f64>,
    /// \[NEW\] The houses of the kin who live apart in the same settlement.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub houses: Vec<KinHouse>,
}

impl Record for HomeSetup {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.nested(&self.point);
        e.finish()
    }
}

/// A contact made in a scene.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContactRef {
    pub contact_id: PersonId,
    pub name: String,
    pub species_id: SpeciesId,
    pub age_years: f64,
    pub span_years: f64,
}

/// What a scene port is asked to open.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SceneRequest {
    pub seed: WorldSeed,
    pub minute: Minute,
    pub place_key: SceneKey,
    pub point: ScenePoint,
    pub body: BodyDraft,
    pub roster: Vec<SpeciesCount>,
    pub contacts: Vec<ContactRef>,
    /// Start spot; None = near the centre.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spot: Option<Xy>,
}

impl Record for SceneRequest {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.nested(&self.point);
        e.nested(&self.body);
        e.unique("scene_request.contacts", &self.contacts, |c| c.contact_id);
        e.finish()
    }
}

/// A memory row fed to the knowledge ledger. Times are instants (critic C8).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryRow {
    pub actor: ActorId,
    pub fact_id: FactId,
    pub value: SimpleValue,
    pub t: Instant,
    pub source: MemorySource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<MemoryTopic>,
    /// Required when source is Heard or Lie.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frm: Option<ActorId>,
    #[serde(default = "default_confidence")]
    pub confidence: f64,
    #[serde(default = "default_importance")]
    pub importance: f64,
}

fn default_confidence() -> f64 {
    0.9
}
fn default_importance() -> f64 {
    0.5
}

impl MemoryRow {
    pub fn new(
        actor: ActorId,
        fact_id: FactId,
        value: SimpleValue,
        t: Instant,
        source: MemorySource,
    ) -> MemoryRow {
        MemoryRow {
            actor,
            fact_id,
            value,
            t,
            source,
            topic: None,
            frm: None,
            confidence: default_confidence(),
            importance: default_importance(),
        }
    }
}

impl Record for MemoryRow {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.rule(!self.value.is_simple(), "memory.value", "simple data only");
        e.rule(
            matches!(self.source, MemorySource::Heard | MemorySource::Lie) && self.frm.is_none(),
            "memory.frm",
            "heard or lie needs a teller",
        );
        e.rule(
            self.frm == Some(self.actor),
            "memory.frm",
            "told by oneself",
        );
        e.share("memory.confidence", self.confidence);
        e.share("memory.importance", self.importance);
        e.finish()
    }
}

/// An involuntary move recorded in a moment.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ForcedRecord {
    pub actor: ActorId,
    pub verb: VerbKey,
    pub cause: ForcedCause,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until_s: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<crate::actions::TargetRef>,
}

impl Record for ForcedRecord {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.opt_nonneg("forced.until_s", self.until_s);
        e.finish()
    }
}

/// Range of tie scales (\[NEW\] validation, s01 7 B10).
pub const TIE_MIN: i32 = -100;
pub const TIE_MAX: i32 = 100;

/// A directed relation a -> b.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TieRow {
    pub a: ActorId,
    pub b: ActorId,
    pub close: i32,
    pub trust: i32,
    pub since: Instant,
    #[serde(default, skip_serializing_if = "is_default")]
    pub fear: i32,
    #[serde(default, skip_serializing_if = "is_default")]
    pub respect: i32,
    #[serde(default, skip_serializing_if = "is_default")]
    pub grudge: i32,
    #[serde(default, skip_serializing_if = "is_default")]
    pub debt: i32,
}

impl TieRow {
    pub fn scale(&self, s: TieScale) -> i32 {
        match s {
            TieScale::Fear => self.fear,
            TieScale::Respect => self.respect,
            TieScale::Grudge => self.grudge,
            TieScale::Debt => self.debt,
            TieScale::Close => self.close,
            TieScale::Trust => self.trust,
        }
    }
}

impl Record for TieRow {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.rule(self.a == self.b, "tie.b", "a tie to oneself");
        for (f, v) in [
            ("tie.close", self.close),
            ("tie.trust", self.trust),
            ("tie.fear", self.fear),
            ("tie.respect", self.respect),
            ("tie.grudge", self.grudge),
            ("tie.debt", self.debt),
        ] {
            if !(TIE_MIN..=TIE_MAX).contains(&v) {
                e.bad(
                    f,
                    InvalidReason::OutOfRange {
                        lo: TIE_MIN as f64,
                        hi: TIE_MAX as f64,
                        got: v as f64,
                    },
                );
            }
        }
        e.finish()
    }
}

// ---------------------------------------------------------------- planet handle records (s01 4.1)

/// Card of a planet surface model.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanetCard {
    pub world_type: String,
    pub radius_m: f64,
    pub gravity_g: f64,
    pub pressure_bar: f64,
    pub t_surface_k: f64,
    pub sea_fraction: f64,
    pub land_fraction: f64,
    pub ice_fraction: f64,
    pub cells: u32,
    pub solar_day_h: f64,
    pub year_days: f64,
    pub fingerprint: Hash128,
}

impl Record for PlanetCard {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.positive("card.radius_m", self.radius_m);
        e.positive("card.gravity_g", self.gravity_g);
        e.share("card.sea_fraction", self.sea_fraction);
        e.share("card.land_fraction", self.land_fraction);
        e.share("card.ice_fraction", self.ice_fraction);
        e.rule(self.cells == 0, "card.cells", "no cells");
        e.finish()
    }
}

/// One grid cell of the planet.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CellInfo {
    pub cell: CellId,
    pub center: GeoPoint,
    pub elev_m: f64,
    pub is_land: bool,
    pub biome: BiomeKey,
    pub t_mean_c: f64,
    pub precip_mm_y: f64,
    pub neighbors: Vec<CellId>,
}

scale!(
    /// Plate boundary kind of a cell (s03 plates; index order = the we-planet boundary codes 0..6).
    PlateBoundary { None => "none", Collision => "collision", Subduction => "subduction", IslandArc => "island_arc", Ridge => "ridge", Rift => "rift", Transform => "transform" });

/// The per-cell planet columns the society reads (s04 B.2: resources, rivers, lakes, ice, volcanoes,
/// plate boundaries, cell area). Every vector has one entry per cell, indexed by `CellId`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanetColumns {
    /// Share of the planet's surface area in the cell (sums to 1).
    pub area_frac: Vec<f64>,
    /// Ocean cell (lakes are not sea).
    pub sea: Vec<bool>,
    pub lake: Vec<bool>,
    pub ice: Vec<bool>,
    pub river: Vec<bool>,
    /// Mean annual discharge leaving the cell, km3 per year.
    pub flow_km3y: Vec<f64>,
    /// Downstream (flow receiver) cell, None at a sink or on the sea.
    pub next: Vec<Option<CellId>>,
    /// \[NEW\] Where people build beside the river that leaves the cell: over the floods anybody remembers. None where no river
    /// does.
    pub stand: Vec<Option<GeoPoint>>,
    pub boundary: Vec<PlateBoundary>,
    /// Hotspot intensity 0..1.
    pub volcano: Vec<f64>,
    /// Resource richness 0..1 (s03 resources).
    pub fertile_soil: Vec<f64>,
    pub fresh_water: Vec<f64>,
    pub iron: Vec<f64>,
    pub copper: Vec<f64>,
    pub tin: Vec<f64>,
    pub salt: Vec<f64>,
    pub coal: Vec<f64>,
}

impl PlanetColumns {
    /// Number of cells (length of the area column).
    pub fn cells(&self) -> usize {
        self.area_frac.len()
    }
}

impl Record for PlanetColumns {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        let n = self.cells();
        let lens = [
            self.sea.len(),
            self.lake.len(),
            self.ice.len(),
            self.river.len(),
            self.flow_km3y.len(),
            self.next.len(),
            self.stand.len(),
            self.boundary.len(),
            self.volcano.len(),
            self.fertile_soil.len(),
            self.fresh_water.len(),
            self.iron.len(),
            self.copper.len(),
            self.tin.len(),
            self.salt.len(),
            self.coal.len(),
        ];
        e.rule(n == 0, "columns.area_frac", "no cells");
        e.rule(
            lens.iter().any(|l| *l != n),
            "columns",
            "one entry per cell in every column",
        );
        e.rule(
            self.area_frac.iter().any(|a| !(a.is_finite() && *a >= 0.0)),
            "columns.area_frac",
            "finite and non-negative",
        );
        let total: f64 = self.area_frac.iter().sum();
        e.rule(
            n > 0 && (total - 1.0).abs() > 1e-6,
            "columns.area_frac",
            "sums to 1",
        );
        e.rule(
            self.flow_km3y.iter().any(|f| !(f.is_finite() && *f >= 0.0)),
            "columns.flow_km3y",
            "finite and non-negative",
        );
        e.rule(
            self.next.iter().flatten().any(|c| c.0 as usize >= n),
            "columns.next",
            "a cell of the planet",
        );
        let share = |v: &[f64]| v.iter().any(|x| !(0.0..=1.0).contains(x));
        e.rule(share(&self.volcano), "columns.volcano", "within 0..1");
        for (field, v) in [
            ("columns.fertile_soil", &self.fertile_soil),
            ("columns.fresh_water", &self.fresh_water),
            ("columns.iron", &self.iron),
            ("columns.copper", &self.copper),
            ("columns.tin", &self.tin),
            ("columns.salt", &self.salt),
            ("columns.coal", &self.coal),
        ] {
            e.rule(share(v), field, "within 0..1");
        }
        e.finish()
    }
}

/// Surface sample at a point (includes lake depth; None = unknown or not a lake, never guessed).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SurfaceSample {
    pub at: GeoPoint,
    pub cell: CellId,
    pub elev_m: f64,
    pub is_land: bool,
    pub biome: BiomeKey,
    pub t_mean_c: f64,
    pub slope_deg: f64,
    pub lake_depth_m: Option<f64>,
    /// Bankfull discharge of a river through the point, m3/s.
    pub river_q_m3s: Option<f64>,
}

scale!(
    /// Resolution of a refined patch.
    RefineLevel { Region => "region", City => "city", Street => "street" });

/// A refined square patch around a point (n x n samples, row-major from the north-west corner).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RefinedPatch {
    pub center: GeoPoint,
    pub level: RefineLevel,
    pub n: u32,
    pub spacing_m: f64,
    pub elev_m: Vec<f64>,
    pub land: Vec<bool>,
}

impl Record for RefinedPatch {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        let nn = (self.n as usize) * (self.n as usize);
        e.rule(
            self.elev_m.len() != nn || self.land.len() != nn,
            "patch",
            "n x n samples",
        );
        e.positive("patch.spacing_m", self.spacing_m);
        e.finish()
    }
}

/// Life window of a planet without surface generation.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LifeWindow {
    pub minds_from: Option<CosmicYear>,
    pub life_until: Option<CosmicYear>,
}

/// Planet cache statistics.
#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CacheInfo {
    pub planets: usize,
    pub limit: usize,
}

/// A journey between settlements.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Trip {
    pub km: f64,
    pub minutes: u32,
    pub mode: TravelMode,
}

/// No land route between two points.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("no land route to {to}")]
pub struct NoLandRoute {
    pub to: SiteId,
}

/// Why a scene became fatal for its body.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FatalInfo {
    pub cause: BodyEnvEventKind,
    pub at_s: f64,
}

/// Opaque saved state of a scene handle; 'open(request, Some(dump))' resumes exactly there.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SceneSnapshot {
    pub state: SimpleValue,
    pub fingerprint: Hash128,
}

#[cfg(test)]
mod tests;
