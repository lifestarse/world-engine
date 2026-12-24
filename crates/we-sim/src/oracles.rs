//! `WorldOracles`: the read-only bundle systems receive (ARCHITECTURE.md 8.4). Nothing here is serialized.
use crate::state::WorldState;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::sync::Arc;
use we_body::locomotion::{speed_ms, Gait, MoveEnv, MoverView};
use we_contracts::body::BodyEnv;
use we_contracts::keys::PolityId;
use we_contracts::scales::{Light, LinkKind, PlaceMedium, Surface};
use we_contracts::space::Place;
use we_contracts::world_acts::LevyWay;
use we_core::id::{PersonId, PlaceId, SiteId};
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
    /// The snow part of `precip_mm_h`, water equivalent mm/h. 0 = no split given: then all of it is snow
    /// at or below 0 C and rain above (`sky::rain_and_snow`).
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

/// \[NEW\] How fast one person walks at one moment, m/s (w1 3.21.4 `speed_fn`): under the open sky and on
/// the level dry floor of a building. 0 = he cannot walk there.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct WalkPace {
    pub outdoors_ms: f64,
    pub indoors_ms: f64,
}

impl WalkPace {
    /// The pace of `who` at `at`: the walk of his own body (age, wounds, effort, carried gear) on the
    /// slope, the surface and in the light outside at his site. Without weather the surface and the
    /// light are unknown and only the slope counts. None = no such person, or one without a body: his
    /// speed is unknown.
    pub fn of(st: &WorldState, or: &WorldOracles, who: PersonId, at: Instant) -> Option<WalkPace> {
        let p = st.people.get(who)?;
        let mover = p.body.as_ref()?.mover_view(crate::gear::gear_kg(st, who), &st.step_ctx(who, at), &or.body);
        let outside = match crate::sky::outside_env(st, or, p.core.site, at) {
            Some((_, env)) => env,
            None => BodyEnv { slope_deg: st.sites.get(p.core.site).and_then(|s| crate::sky::slope_deg(or, s.lat, s.lon)), ..BodyEnv::default() },
        };
        Some(WalkPace::on(mover, &outside, &or.body))
    }

    /// The pace of a mover on the ground and in the light of `outside`. He sets out on his feet, also
    /// when he lies now. The light inside is unknown and slows nobody.
    fn on(mover: MoverView, outside: &BodyEnv, p: &we_body::params::BodyParams) -> WalkPace {
        let mover = MoverView { lying: false, ..mover };
        // The carried gear is in the mover (`load_frac`), so it counts once.
        let walk = |env: &BodyEnv| speed_ms(&mover, Gait::Walk, &MoveEnv::from_body_env(env, 0.0), p);
        let floor = BodyEnv { slope_deg: Some(0.0), surface: Some(Surface::Dry), ..BodyEnv::default() };
        WalkPace { outdoors_ms: walk(outside), indoors_ms: walk(&floor) }
    }
}

/// Settlement roads for the commute lead (w1 3.14 `road_lead`, 3.21 `road_minutes`). Callers ask
/// `WorldOracles::road_minutes`, which knows the pace of the person.
pub trait RoadOracle {
    /// Minutes from `from` to `to` inside a site at `pace`; None = unknown, no route, or a pace that
    /// does not get there (the lead is then 0, w1 3.14).
    fn road_minutes(&self, site: SiteId, from: PlaceId, to: PlaceId, pace: &WalkPace) -> Option<f64>;
}

/// Is a place inside a building (w3 3.2): light class not outdoor and not a water medium.
fn inside(p: &Place) -> bool {
    p.light != Light::Outdoor && p.medium != PlaceMedium::Water
}

/// \[NEW\] Roads from the we-space place graphs of the sites, walked at the pace of the person (s09 3.5).
/// A link is walked at the indoor pace when both its ends are inside and it is no street, road or
/// water link; the way from the street to a door lies outside in both directions.
#[derive(Clone, Debug, Default)]
pub struct GraphRoads {
    pub graphs: std::collections::BTreeMap<we_core::id::SiteId, we_contracts::space::PlaceGraph>,
    pub opts: we_space::graph::PathOpts,
}

impl RoadOracle for GraphRoads {
    fn road_minutes(&self, site: SiteId, from: PlaceId, to: PlaceId, pace: &WalkPace) -> Option<f64> {
        if from == to {
            return Some(0.0);
        }
        let g = self.graphs.get(&site)?;
        let r = we_space::route::route(g, from, to, &self.opts);
        if !r.ok {
            return None;
        }
        // A shortest route visits a place once, so the place before the end of a link is its start.
        let before = |p: &Place| {
            let k = r.places.iter().position(|x| *x == p.id)?.checked_sub(1)?;
            g.places.iter().find(|x| x.id == r.places[k])
        };
        let walk = |k: LinkKind, _m: PlaceMedium, p: &Place| {
            let open_way = matches!(k, LinkKind::Street | LinkKind::Road | LinkKind::Water);
            let indoors = !open_way && inside(p) && before(p).is_some_and(inside);
            Some(if indoors { pace.indoors_ms } else { pace.outdoors_ms })
        };
        let t = we_space::route::route_minutes(g, &r, &walk, None, None, &self.opts).ok()?;
        (t.minutes.is_finite() && t.minutes >= 0.0).then_some(t.minutes)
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
    /// `env.mud_rain_mm` (s01 3.9): rain over the last `MOIST_H` hours that makes earth mud, mm.
    /// None = no owner value (DECISIONS.md 22): rain never makes mud, and the gap `sky::MUD_GAP` says so.
    pub mud_rain_mm: Option<f64>,
}

impl Default for SimConfig {
    fn default() -> Self {
        SimConfig { offscreen_fed: true, fine_permille: None, death_penalty: None, prison_days: 30, max_catchup_days: 400, step_limit: 100_000, offscreen_kcal_per_kg: 32.0, offscreen_ml_per_kg: 35.0, war_loss_per_day: 0.0005, mud_rain_mm: None }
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

    /// Minutes the person `who` walks from `from` to `to` inside his site when he sets out at `at`
    /// (w1 3.21.4 `road_minutes`): 0 to where he is; None = no roads known, no route, or a person whose
    /// speed is unknown or who cannot walk there.
    pub fn road_minutes(&self, st: &WorldState, who: PersonId, from: PlaceId, to: PlaceId, at: Instant) -> Option<f64> {
        if from == to {
            return Some(0.0);
        }
        let roads = self.roads.as_ref()?;
        let site = st.people.get(who)?.core.site;
        roads.road_minutes(site, from, to, &WalkPace::of(st, self, who, at)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{oracles, site_a, world};
    use we_contracts::effect::{Effect, Location};
    use we_contracts::scales::{PlaceKind, Posture};
    use we_contracts::space::{Link, PlaceGraph};
    use we_core::id::{ActorId, WorldSeed};
    use we_mind::agency::schedule::Role;

    const HOME: PlaceId = PlaceId(1);
    const STREET: PlaceId = PlaceId(2);
    const MARKET: PlaceId = PlaceId(3);
    const ROOM: PlaceId = PlaceId(4);
    const FAR: PlaceId = PlaceId(5);

    fn spot(id: PlaceId, kind: PlaceKind, light: Light) -> Place {
        Place { id, kind, name: String::new(), capacity: None, light, medium: PlaceMedium::Land, cell: None, hide_spots: None, cover: None, area_m2: None, parent: None, address: None, tags: Vec::new(), sky_light: None, biome: None, sight_path_m: None }
    }

    /// room - home - street - market, 600 m each, and a place without a road.
    fn roads() -> GraphRoads {
        let link = |a: PlaceId, b: PlaceId, kind: LinkKind| Link { a, b, kind, length_m: Some(600.0), door_id: None };
        let graph = PlaceGraph {
            seed: WorldSeed(1),
            settlement: site_a(),
            places: vec![spot(HOME, PlaceKind::Room, Light::Indoor), spot(STREET, PlaceKind::Street, Light::Outdoor), spot(MARKET, PlaceKind::Market, Light::Outdoor), spot(ROOM, PlaceKind::Room, Light::Indoor), spot(FAR, PlaceKind::Room, Light::Indoor)],
            links: vec![link(ROOM, HOME, LinkKind::Door), link(STREET, HOME, LinkKind::Door), link(STREET, MARKET, LinkKind::Street)],
            doors: Vec::new(),
            home: None,
            work: None,
        };
        GraphRoads { graphs: [(site_a(), graph)].into_iter().collect(), opts: Default::default() }
    }

    struct Still(WeatherSample);
    impl WeatherOracle for Still {
        fn at(&self, _lat: f64, _lon: f64, _at: Instant) -> Option<WeatherSample> {
            Some(self.0)
        }
    }

    fn weather(air_c: f64, snow_mm_h: f64) -> Option<Arc<dyn WeatherOracle>> {
        Some(Arc::new(Still(WeatherSample { air_c, rh: 0.6, wind_m_s: 1.0, cloud: 0.4, precip_mm_h: snow_mm_h, snow_mm_h })))
    }

    fn close(got: Option<f64>, want: f64) {
        assert!(got.is_some_and(|m| (m - want).abs() < 1e-9), "{got:?} vs {want}");
    }

    #[test]
    fn a_road_takes_its_metres_at_the_pace_inside_and_outside() {
        let r = roads();
        let pace = WalkPace { outdoors_ms: 1.0, indoors_ms: 2.0 };
        let go = |a: PlaceId, b: PlaceId| r.road_minutes(site_a(), a, b, &pace);
        for (a, b, want) in [(STREET, MARKET, 10.0), (ROOM, HOME, 5.0), (HOME, STREET, 10.0), (ROOM, MARKET, 25.0)] {
            close(go(a, b), want);
            close(go(b, a), want);
        }
        assert_eq!(go(HOME, HOME), Some(0.0));
        assert_eq!(go(HOME, FAR), None, "no road");
        let stuck = WalkPace { outdoors_ms: 0.0, ..pace };
        assert_eq!(r.road_minutes(site_a(), STREET, MARKET, &stuck), None, "nobody arrives without a speed");
        close(r.road_minutes(site_a(), ROOM, HOME, &stuck), 5.0);
    }

    #[test]
    fn slope_surface_and_darkness_slow_the_pace_outside_only() {
        let p = we_body::params::BodyParams::default();
        let pace = |env: BodyEnv| WalkPace::on(MoverView::light(30.0, 1.75, 70.0), &env, &p);
        let level = BodyEnv { slope_deg: Some(0.0), surface: Some(Surface::Dry), lux: Some(10_000.0), ..BodyEnv::default() };
        let base = pace(level.clone());
        assert!(base.outdoors_ms > 0.5, "{base:?}");
        assert_eq!(base.outdoors_ms, base.indoors_ms);
        for env in [BodyEnv { slope_deg: Some(15.0), ..level.clone() }, BodyEnv { surface: Some(Surface::Snow), ..level.clone() }, BodyEnv { surface: Some(Surface::Ice), ..level.clone() }, BodyEnv { lux: Some(0.1), ..level.clone() }] {
            let got = pace(env.clone());
            assert!(got.outdoors_ms > 0.0 && got.outdoors_ms < base.outdoors_ms, "{env:?}: {got:?} vs {base:?}");
            assert_eq!(got.indoors_ms, base.indoors_ms, "{env:?}");
        }
    }

    /// requests:REQ-BODY-2: the ground outside and the body of the walker set the minutes of a road.
    #[test]
    fn the_same_road_takes_longer_in_snow_and_for_a_worse_walker() {
        let mut or = oracles(false);
        let (mut st, ids) = world(71, &or);
        let (me, old, now) = (ids[2], ids[3], st.now);
        assert_eq!(or.road_minutes(&st, me, STREET, MARKET, now), None, "no roads known");
        or.roads = Some(Arc::new(roads()));
        let dry = or.road_minutes(&st, me, STREET, MARKET, now).expect("a road without weather");
        or.weather = weather(10.0, 0.0);
        close(or.road_minutes(&st, me, STREET, MARKET, now), dry);
        let slower = or.road_minutes(&st, old, STREET, MARKET, now).expect("old");
        assert!(slower > dry, "66 years {slower} vs 27 years {dry}");
        let inside = or.road_minutes(&st, me, ROOM, HOME, now).expect("inside");
        or.weather = weather(-10.0, 2.0);
        let snow = or.road_minutes(&st, me, STREET, MARKET, now).expect("snow");
        assert!(snow > dry, "snow {snow} vs dry {dry}");
        close(or.road_minutes(&st, me, ROOM, HOME, now), inside);
        // A sleeper gets up first: the road is walked, not crawled.
        st.people.get_mut(me).and_then(|p| p.body.as_mut()).expect("body").posture = Posture::LieDown;
        close(or.road_minutes(&st, me, STREET, MARKET, now), snow);
        assert_eq!(or.road_minutes(&st, me, MARKET, MARKET, now), Some(0.0));
        st.people.get_mut(me).expect("me").body = None;
        assert_eq!(or.road_minutes(&st, me, STREET, MARKET, now), None, "no body, no known speed");
    }

    /// The commute is walked in the weather of the minute the person sets out, not in that of the world
    /// clock, which depends on how an advance is cut into calls.
    #[test]
    fn a_commute_reads_the_weather_of_its_own_minute() {
        struct SnowFrom(Instant);
        impl WeatherOracle for SnowFrom {
            fn at(&self, _lat: f64, _lon: f64, at: Instant) -> Option<WeatherSample> {
                let snow = if at >= self.0 { 2.0 } else { 0.0 };
                Some(WeatherSample { air_c: -10.0, rh: 0.6, wind_m_s: 1.0, cloud: 0.4, precip_mm_h: snow, snow_mm_h: snow })
            }
        }
        let mut or = oracles(false);
        let (mut st, ids) = world(72, &or);
        let (me, now) = (ids[2], st.now);
        let later = |min: i64| now.saturating_add(we_core::time::Span::minutes(min));
        or.roads = Some(Arc::new(roads()));
        or.weather = Some(Arc::new(SnowFrom(later(300))));
        st.people.get_mut(me).and_then(|p| p.econ.job.as_mut()).expect("a postman has a job").place = Some(MARKET);
        let to = Effect::Move { who: ActorId::Person(me), to: Location { place: ROOM, pos: None } };
        crate::effects::apply_effects(&mut st, &or, &[to], None, now).expect("move");
        let lead = |st: &WorldState, at: Instant| crate::agents::role_road_minutes(st, &or, me, Role::Work, at);
        let (dry, snow) = (lead(&st, now), lead(&st, later(600)));
        assert!(dry > 0 && snow > dry, "snow {snow} vs dry {dry}");
        st.now = later(600);
        assert_eq!((lead(&st, now), lead(&st, later(600))), (dry, snow), "the world clock changes nothing");
    }
}
