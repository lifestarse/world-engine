//! `WorldOracles`: the read-only bundle systems receive (ARCHITECTURE.md 8.4). Nothing here is serialized.
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::sync::Arc;
use we_contracts::keys::PolityId;
use we_contracts::world_acts::LevyWay;
use we_core::time::Instant;

/// What daily life needs to know about a country in one year (w1 3.22.1). The future is never exposed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PolityFacts {
    pub polity: PolityId,
    pub population: u64,
    pub army: u64,
    pub wars: BTreeSet<PolityId>,
    pub allies: BTreeSet<PolityId>,
    pub conscription: LevyWay,
    /// Guards per settlement record (0 = no guard: the guard step of a law case cannot detain).
    pub guard: u32,
    /// Law code of the country (sentences of its courts); None = unknown, the customary default applies.
    #[serde(default)]
    pub law: Option<we_society::culture::LawCode>,
    /// Food stock of the country in months (we-society `StateCard.food`); None = unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub food_months: Option<f64>,
}

/// Bridge to the polity model of we-society (implemented in we-world).
pub trait PolityOracle {
    /// State of a country in a timeline year; None = unavailable (a gap is recorded by the caller).
    fn facts(&self, polity: PolityId, year: i64) -> Option<PolityFacts>;
}

/// One weather sample at a point (w1 3.27).
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WeatherSample {
    pub air_c: f64,
    /// Relative humidity 0..=1.
    pub rh: f64,
    pub wind_m_s: f64,
    /// Cloud cover 0..=1.
    pub cloud: f64,
    /// All precipitation, water equivalent mm/h.
    pub precip_mm_h: f64,
    /// The snow part of `precip_mm_h`, water equivalent mm/h (0 = all rain).
    #[serde(default)]
    pub snow_mm_h: f64,
}

/// Bridge to the weather engine (the adapter lives in we-cosmos / we-world).
pub trait WeatherOracle {
    /// Weather at a point and instant; None = unknown (never substituted by a clear sky).
    fn at(&self, lat: f64, lon: f64, at: Instant) -> Option<WeatherSample>;
    /// `hours` full hourly rows from the hour containing `start`, for the local hazard stepper
    /// (s10 2.1-2.6). None = this oracle has no hourly detail (the hazards day is a gap).
    fn hazard_hours(&self, _lat: f64, _lon: f64, _start: Instant, _hours: u32) -> Option<Vec<we_hazards::local::HazardHour>> {
        None
    }
    /// Monthly precipitation against its normal and SPI-3 of the month containing `at` (drought, s10 2.4).
    /// None = unknown (the hazards day is a gap).
    fn month_climate(&self, _lat: f64, _lon: f64, _at: Instant) -> Option<we_hazards::local::MonthClimate> {
        None
    }
}

/// Settlement roads for the commute lead (w1 3.14 `road_lead`, 3.21 `road_minutes`).
pub trait RoadOracle {
    /// Minutes from `from` to `to` inside a site for the person `who`; None = unknown or no route
    /// (the lead is then 0, w1 3.14).
    fn road_minutes(&self, who: we_core::id::PersonId, site: we_core::id::SiteId, from: we_core::id::PlaceId, to: we_core::id::PlaceId) -> Option<f64>;
    /// \[NEW\] (spec-mind-perc:F4) The place in the open on dry land that `who` reaches soonest from
    /// `from`: where a person runs whose home is lost. None = `from` is in the open already, nothing
    /// outside can be reached, or this oracle does not know which places are outdoors.
    fn nearest_outdoor(&self, _who: we_core::id::PersonId, _site: we_core::id::SiteId, _from: we_core::id::PlaceId) -> Option<we_core::id::PlaceId> {
        None
    }
}

/// \[NEW\] Roads from the we-space place graphs of the sites, walked at `WALK_KMH` (s09 3.5).
#[derive(Clone, Debug, Default)]
pub struct GraphRoads {
    pub graphs: std::collections::BTreeMap<we_core::id::SiteId, we_contracts::space::PlaceGraph>,
    pub opts: we_space::graph::PathOpts,
}

impl RoadOracle for GraphRoads {
    fn road_minutes(&self, _who: we_core::id::PersonId, site: we_core::id::SiteId, from: we_core::id::PlaceId, to: we_core::id::PlaceId) -> Option<f64> {
        if from == to {
            return Some(0.0);
        }
        let g = self.graphs.get(&site)?;
        let r = we_space::route::route(g, from, to, &self.opts);
        if !r.ok {
            return None;
        }
        let walk = |_k: we_contracts::scales::LinkKind, _m: we_contracts::scales::PlaceMedium, _p: &we_contracts::space::Place| Some(we_space::transport::WALK_KMH / 3.6);
        let t = we_space::route::route_minutes(g, &r, &walk, None, None, &self.opts).ok()?;
        (t.minutes.is_finite() && t.minutes >= 0.0).then_some(t.minutes)
    }

    fn nearest_outdoor(&self, who: we_core::id::PersonId, site: we_core::id::SiteId, from: we_core::id::PlaceId) -> Option<we_core::id::PlaceId> {
        use we_contracts::scales::{Light, PlaceMedium};
        let g = self.graphs.get(&site)?;
        if g.place(from).ok()?.light == Light::Outdoor {
            return None;
        }
        g.places
            .iter()
            .filter(|p| p.light == Light::Outdoor && p.medium == PlaceMedium::Land)
            .filter_map(|p| Some((self.road_minutes(who, site, from, p.id)?, p.id)))
            .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
            .map(|(_, p)| p)
    }
}

/// Tunables of the world layer (w1 5.2 "owner decisions").
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SimConfig {
    /// `world.daily.offscreen_fed` (w1 3.15): a day without a single action counts as lived off screen.
    pub offscreen_fed: bool,
    /// `world.law.fine_share`: fraction of cash taken by a fine, permille. None = undecided (gap).
    pub fine_permille: Option<u16>,
    /// `world.law.death`: executions are carried out. None = undecided (gap).
    pub death_penalty: Option<bool>,
    /// Custody length of a prison sentence in local days \[NEW\] (w1 8.10) \[unverified\].
    pub prison_days: i64,
    /// Days of one site simulated in detail per catch-up; older days are folded into a Rollup.
    pub max_catchup_days: u32,
    /// NPC turns per scheduler call inside `advance` (w1 3.9 STEP_LIMIT is the explicit-step default).
    pub step_limit: usize,
    /// Off-screen daily ration, kcal per kg of body mass \[NEW\] \[unverified\].
    pub offscreen_kcal_per_kg: f64,
    /// Off-screen daily water, ml per kg of body mass \[NEW\] \[unverified\].
    pub offscreen_ml_per_kg: f64,
    /// Share of drafted soldiers lost per day of an open war \[NEW\] (w1 8.10) \[unverified\].
    pub war_loss_per_day: f64,
}

impl Default for SimConfig {
    fn default() -> Self {
        SimConfig { offscreen_fed: true, fine_permille: None, death_penalty: None, prison_days: 30, max_catchup_days: 400, step_limit: 100_000, offscreen_kcal_per_kg: 32.0, offscreen_ml_per_kg: 35.0, war_loss_per_day: 0.0005 }
    }
}

/// Everything derived that systems may read.
pub struct WorldOracles {
    /// Star, orbit, planet, sky and weather of the world's planet (we-cosmos).
    pub model: Option<Arc<we_cosmos::assembly::PlanetModel>>,
    /// The cataclysm schedule (we-hazards).
    pub cataclysm: Option<Arc<we_hazards::cataclysm::CataclysmWorld>>,
    pub polity: Option<Arc<dyn PolityOracle>>,
    pub weather: Option<Arc<dyn WeatherOracle>>,
    /// Settlement roads (commute lead); None = unknown, no lead.
    pub roads: Option<Arc<dyn RoadOracle>>,
    /// The names generator (person names of the newborn and of materialised residents) \[NEW\].
    pub names: Arc<we_names::NameService>,
    pub judge: we_checks::Judge,
    pub mind: we_mind::MindConfig,
    pub body: we_body::params::BodyParams,
    pub cfg: SimConfig,
}

impl WorldOracles {
    /// No planet model, no polity, no weather: every dependent read yields a gap.
    pub fn bare() -> WorldOracles {
        WorldOracles { model: None, cataclysm: None, polity: None, weather: None, roads: None, names: Arc::new(we_names::NameService::default_service()), judge: we_checks::Judge::standard(), mind: we_mind::MindConfig::default(), body: we_body::params::BodyParams::default(), cfg: SimConfig::default() }
    }
}
