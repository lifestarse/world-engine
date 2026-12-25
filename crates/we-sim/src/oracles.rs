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
    /// \[NEW\] (goldens:G6) The country that owns a site in a timeline year. `polity::refresh` reads it on the
    /// first refresh of a site in each timeline year, at every level of detail: in the daily pipeline, on
    /// missed days and in the yearly step of a long skip. None = this oracle does not know the owners by
    /// year; the site then keeps the polity it has.
    fn site_polity(&self, _site: we_core::id::SiteId, _year: i64) -> Option<PolityId> {
        None
    }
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
    /// \[NEW\] (spec-mind-perc:F4) The place in the open on dry land with the shortest way for `who`
    /// from `from`: where a person runs whose home is lost. None = `from` is in the open already, nothing
    /// outside can be reached, or this oracle does not know which places are outdoors.
    fn nearest_outdoor(&self, _who: we_core::id::PersonId, _site: we_core::id::SiteId, _from: we_core::id::PlaceId) -> Option<we_core::id::PlaceId> {
        None
    }
    /// \[NEW\] The address (`homes::Address` Display form) of a dwelling of the graph in use. None = no
    /// such place, a place without an address, or this oracle has no addresses.
    fn address_of(&self, _site: we_core::id::SiteId, _place: we_core::id::PlaceId) -> Option<&str> {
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

    /// By the length of the way (`we_space::graph::nearest_where`: unknown lengths estimated by `opts`,
    /// of places equally far the lowest id). Not by `road_minutes`: travel time has a floor of one
    /// minute, so the street at the door would tie with the market behind it.
    fn nearest_outdoor(&self, _who: we_core::id::PersonId, site: we_core::id::SiteId, from: we_core::id::PlaceId) -> Option<we_core::id::PlaceId> {
        use we_contracts::scales::{Light, PlaceMedium};
        let g = self.graphs.get(&site)?;
        if g.place(from).ok()?.light == Light::Outdoor {
            return None;
        }
        we_space::graph::nearest_where(g, from, &self.opts, |p| p.light == Light::Outdoor && p.medium == PlaceMedium::Land)
    }

    fn address_of(&self, site: we_core::id::SiteId, place: we_core::id::PlaceId) -> Option<&str> {
        self.graphs.get(&site)?.place(place).ok()?.address.as_deref()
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
    /// Local hazards: the grain demand elasticity (negative) that turns a lost harvest into a price;
    /// None = the default of s10 3.10, -0.3. The price is stored in the hazard ledger of the site and
    /// logged; no purchase reads it yet (requests/we-sim.md 39). A value that is not finite and negative
    /// is refused by the engine configuration (we-world). Without that check no local hazard of any site
    /// is stepped, with the gap `sim.hazards.config`, reported once for the world.
    pub hazards: we_contracts::config::HazardsConfig,
}

impl Default for SimConfig {
    fn default() -> Self {
        SimConfig { offscreen_fed: true, fine_permille: None, death_penalty: None, prison_days: 30, max_catchup_days: 400, step_limit: 100_000, offscreen_kcal_per_kg: 32.0, offscreen_ml_per_kg: 35.0, war_loss_per_day: 0.0005, hazards: Default::default() }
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

#[cfg(test)]
mod tests {
    use super::*;
    use we_contracts::scales::{Light, LinkKind, PlaceKind, PlaceMedium};
    use we_contracts::space::{Link, Place, PlaceGraph};
    use we_core::id::{CellId, PersonId, PlaceId, SiteId, WorldSeed};

    /// Every key of the written config is there, the undecided ones as null: `we config` prints this form
    /// (ARCHITECTURE 10.3), and a key left out of it is one the owner cannot find.
    #[test]
    fn the_written_config_names_the_undecided_keys() {
        let v = serde_json::to_value(SimConfig::default()).unwrap();
        assert_eq!(v["hazards"], serde_json::json!({ "grain_demand_elasticity": null }));
        for key in ["fine_permille", "death_penalty"] {
            assert_eq!(v.get(key), Some(&serde_json::Value::Null), "{key}");
        }
        assert_eq!(serde_json::from_value::<SimConfig>(v).unwrap(), SimConfig::default());
        // A config written before the key existed still loads.
        assert_eq!(serde_json::from_str::<SimConfig>("{}").unwrap(), SimConfig::default());
    }

    const SITE: SiteId = SiteId { cell: CellId(1), nth: 0 };
    const WHO: PersonId = PersonId(1);

    fn place(id: PlaceId, kind: PlaceKind, light: Light) -> Place {
        Place { id, kind, name: String::new(), capacity: None, light, medium: PlaceMedium::Land, cell: None, hide_spots: None, cover: None, area_m2: None, parent: None, address: None, tags: vec![], sky_light: None, biome: None, sight_path_m: None }
    }

    fn link(a: PlaceId, b: PlaceId, kind: LinkKind, length_m: Option<f64>) -> Link {
        Link { a, b, kind, length_m, door_id: None }
    }

    fn roads(places: Vec<Place>, links: Vec<Link>) -> GraphRoads {
        let g = PlaceGraph { seed: WorldSeed(1), settlement: SITE, places, links, doors: vec![], home: None, work: None };
        GraphRoads { graphs: [(SITE, g)].into(), opts: we_space::graph::PathOpts::default() }
    }

    /// The address of a dwelling comes from the graph of its own site; what has none gives None.
    #[test]
    fn a_dwelling_gives_its_address() {
        let (home, street) = (PlaceId(3), PlaceId(1));
        let mut dwelling = place(home, PlaceKind::Room, Light::Indoor);
        dwelling.address = Some("the address".to_string());
        let r = roads(vec![dwelling, place(street, PlaceKind::Street, Light::Outdoor)], vec![]);
        assert_eq!(r.address_of(SITE, home), Some("the address"));
        assert_eq!(r.address_of(SITE, street), None, "a place without an address");
        assert_eq!(r.address_of(SITE, PlaceId(77)), None, "an unknown place");
        assert_eq!(r.address_of(SiteId { cell: CellId(2), nth: 0 }, home), None, "an unknown site");
    }

    /// spec-mind-perc:F4: on the layout of we-world `site_graph` (street 10 m from the home, market 60 m
    /// down the street) both walks take the least travel time of one minute. The street is the nearer
    /// one, also when the market has the lower id.
    #[test]
    fn f4_the_street_at_the_door_is_nearer_than_the_market() {
        for (market, street) in [(PlaceId(1), PlaceId(2)), (PlaceId(2), PlaceId(1))] {
            let home = PlaceId(3);
            let r = roads(
                vec![place(street, PlaceKind::Street, Light::Outdoor), place(market, PlaceKind::Market, Light::Outdoor), place(home, PlaceKind::Room, Light::Indoor)],
                vec![link(street, market, LinkKind::Street, Some(60.0)), link(street, home, LinkKind::Door, Some(10.0))],
            );
            assert_eq!(r.road_minutes(WHO, SITE, home, street), r.road_minutes(WHO, SITE, home, market), "the travel times tie");
            assert_eq!(r.nearest_outdoor(WHO, SITE, home), Some(street));
        }
    }

    /// The whole way counts, not the first link; an unknown length is estimated, not free; of places
    /// equally far the lowest id is taken, also behind a link of 0 m.
    #[test]
    fn f4_the_nearest_outdoor_place_is_by_the_whole_way() {
        let (home, hall) = (PlaceId(9), PlaceId(8));
        let (a, b, c) = (PlaceId(3), PlaceId(2), PlaceId(1));
        let rooms = || vec![place(home, PlaceKind::Room, Light::Indoor), place(hall, PlaceKind::Room, Light::Indoor), place(a, PlaceKind::Street, Light::Outdoor), place(b, PlaceKind::Street, Light::Outdoor), place(c, PlaceKind::Street, Light::Outdoor)];
        let near = |links: Vec<Link>| roads(rooms(), links).nearest_outdoor(WHO, SITE, home);
        let door = |x: PlaceId, y: PlaceId, m: f64| link(x, y, LinkKind::Door, Some(m));
        assert_eq!(near(vec![door(home, hall, 5.0), door(hall, a, 5.0), door(home, b, 12.0)]), Some(a), "10 m through the hall, 12 m straight");
        assert_eq!(near(vec![door(home, hall, 5.0), door(hall, a, 9.0), door(home, b, 12.0)]), Some(b), "14 m through the hall, 12 m straight");
        assert_eq!(near(vec![door(home, a, 20.0), link(home, b, LinkKind::Street, None)]), Some(a), "an unknown length is not 0 m");
        assert_eq!(near(vec![door(home, a, 10.0), door(home, b, 10.0)]), Some(b), "equally far");
        assert_eq!(near(vec![door(home, a, 10.0), door(home, b, 10.0), door(a, c, 0.0)]), Some(c), "equally far behind a link of 0 m");
        assert_eq!(near(vec![door(home, hall, 5.0)]), None, "no way out");
    }
}
