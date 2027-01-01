//! `WorldOracles`: the read-only bundle systems receive (ARCHITECTURE.md 8.4). Nothing here is serialized.
use crate::state::{Way, WorldState};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use we_body::locomotion::{speed_ms, Gait, MoveEnv, MoverView};
use we_contracts::body::BodyEnv;
use we_contracts::config::BarePlace;
use we_contracts::env::PlacePhysics;
use we_contracts::genesis::TechTier;
use we_contracts::keys::{PolityId, SpeciesId};
use we_contracts::larder::Lot;
use we_contracts::laws::{LawSet, Laws};
use we_contracts::lump::{Lump, Stuff};
use we_contracts::polity::{NearSite, SiteReason, SocietyFault, SpaceLore};
use we_contracts::scales::{DoorState, LinkKind, PlaceKind, PlaceMedium, Sex};
use we_contracts::space::{Address, Place, PlaceGraph};
use we_contracts::world::SpeciesCount;
use we_contracts::world_acts::LevyWay;
use we_core::id::{ActorId, PersonId, PlaceId, SiteId};
use we_core::time::{Instant, Span};
use we_hazards::local::DayHours;
use we_society::civ::crafts::Lore;

/// Hectopascals in a bar (a unit).
pub(crate) const HPA_PER_BAR: f64 = 1000.0;

/// What daily life needs to know about a country in one year (w1 3.22.1). The future is never exposed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PolityFacts {
    pub polity: PolityId,
    pub population: u64,
    pub army: u64,
    pub wars: BTreeSet<PolityId>,
    pub allies: BTreeSet<PolityId>,
    pub conscription: LevyWay,
    /// Law code of the country (sentences of its courts); None = unknown, the customary default applies.
    #[serde(default)]
    pub law: Option<we_society::culture::LawCode>,
    /// Land law of the country (estates exist only under a feudal one, s04b D.1); None = unknown.
    #[serde(default)]
    pub land: Option<we_society::culture::LandLaw>,
    /// Food stock of the country in months (we-society `StateCard.food`); None = unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub food_months: Option<f64>,
    /// \[NEW\] Its ruler, faith and finances; None = this oracle does not know them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<StateFacts>,
}

/// \[NEW\] Who rules a country in a year.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RulerFacts {
    pub figure: u32,
    /// Timeline year the reign began.
    pub since: i64,
    pub sex: Sex,
    /// None = the name service refused it.
    pub name: Option<String>,
    pub house: u32,
    pub house_name: Option<String>,
}

/// \[NEW\] What the society model knows of a state in a year.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StateFacts {
    /// Names of the country, its enemies and its allies, as on the map.
    pub names: BTreeMap<PolityId, String>,
    pub ruler: RulerFacts,
    pub faith: u32,
    pub faith_kind: String,
    /// Share of the output taken as tax. Collected from nobody yet (requests/we-sim.md 38).
    pub tax: f64,
    /// Person-years of output.
    pub treasury: f64,
    pub stability: f64,
}

/// \[NEW\] The province of a site in a year.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SiteSociety {
    pub year: i64,
    pub iron_price: f64,
    pub goods: [f64; 4],
    pub faith: u32,
    pub faith_kind: String,
}

/// \[NEW\] A settlement on the map of a year.
#[derive(Clone, Debug, PartialEq)]
pub struct SiteSeat {
    pub people: u64,
    pub urban: u64,
    pub species: Vec<SpeciesCount>,
    pub reasons: Vec<SiteReason>,
}

/// \[NEW\] What the map of a year says of a site.
#[derive(Clone, Debug, PartialEq)]
pub struct SiteYear {
    pub tech: TechTier,
    /// What the land around the settlement knows (`we_society::civ::crafts`). None = nobody can say.
    pub lore: Option<Lore>,
    /// None = the map of the year has no settlement here.
    pub seat: Option<SiteSeat>,
}

/// \[NEW\] Why a polity question has no answer. The text is the subject of a gap, and gaps are told apart
/// by their subject, so it names no year.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum PolityUnavailable {
    #[error("the world has no polity oracle")]
    NoOracle,
    #[error("nothing is recorded for the year")]
    NotRecorded,
    #[error("the year is before the home year")]
    BeforeHome,
    #[error("the planet has no biosphere")]
    NoBiosphere,
    #[error("the country is not on the map of the year")]
    NotOnMap,
    #[error("no living state owns the capital of the country")]
    NoState,
    #[error("the weather of the land is unknown")]
    NoWeather,
    #[error("the cataclysm schedule has no answer: {0}")]
    Cataclysm(String),
    /// The society model refused the question.
    #[error(transparent)]
    Society(#[from] SocietyFault),
}

/// Bridge to the polity model of we-society (implemented in we-world).
pub trait PolityOracle {
    /// State of a country in a timeline year, or why there is none (the caller records a gap).
    fn facts(&self, polity: PolityId, year: i64) -> Result<PolityFacts, PolityUnavailable>;
    /// \[NEW\] The guards of one settlement in a timeline year (s04 B.5, w1 3.24 `settlement_ctx`). 0 = the
    /// place keeps none: the guard step of a law case cannot detain.
    fn site_guard(&self, site: SiteId, year: i64) -> Result<u64, PolityUnavailable>;
    /// \[NEW\] (goldens:G6) The country that owns a site in a timeline year. `polity::refresh` reads it on the
    /// first refresh of a site in each timeline year, at every level of detail: in the daily pipeline, on
    /// missed days and in the yearly step of a long skip. Ok(None) = no owner is known in that year (the
    /// default: an oracle that does not know the owners by year); the site then keeps the polity it has.
    fn site_polity(
        &self,
        _site: SiteId,
        _year: i64,
    ) -> Result<Option<PolityId>, PolityUnavailable> {
        Ok(None)
    }
    /// \[NEW\] (DECISIONS 66) The people of a site in a timeline year, from the same history as the people of
    /// the countries (`daily::grow_population`). Ok(None) = they are not known by year (the default); the site
    /// then grows on at the closed rate.
    fn site_people(&self, _site: SiteId, _year: i64) -> Result<Option<u64>, PolityUnavailable> {
        Ok(None)
    }
    /// \[NEW\] The price of grain at a site in a timeline year against a normal year (s04 B.5, the settlement card).
    /// Ok(None) = this oracle knows no prices (the default); every year is then a normal one.
    fn site_grain(&self, _site: SiteId, _year: i64) -> Result<Option<f64>, PolityUnavailable> {
        Ok(None)
    }
    /// \[NEW\] The market and the faith of the province of a site in a timeline year. Ok(None) = not known (the default).
    fn site_society(
        &self,
        _site: SiteId,
        _year: i64,
    ) -> Result<Option<SiteSociety>, PolityUnavailable> {
        Ok(None)
    }
    /// \[NEW\] The battles and fines of the running world so far. An oracle that has already stepped a year whose row is
    /// another now goes back before it. The default ignores them: a recorded history does not change.
    fn hear(&self, _outside: &BTreeMap<i64, crate::polity::OutsideYear>) {}
    /// \[NEW\] The tier, the people and the place of a site in a timeline year. Ok(None) = no map by year (the default).
    fn site_year(&self, _site: SiteId, _year: i64) -> Result<Option<SiteYear>, PolityUnavailable> {
        Ok(None)
    }
    /// \[NEW\] A site and the settlements nearest to it on the roads in a timeline year, within so many days of way, the
    /// nearest first (`crate::trade`). Empty = nobody knows the roads (the default).
    fn near(
        &self,
        _site: SiteId,
        _year: i64,
        _days: f64,
    ) -> Result<Vec<NearSite>, PolityUnavailable> {
        Ok(Vec::new())
    }
    /// \[NEW\] What the people of a timeline year know and do of space. Ok(None) = not known (the default).
    fn space(&self, _year: i64) -> Result<Option<SpaceLore>, PolityUnavailable> {
        Ok(None)
    }
}

/// \[NEW\] Why nobody can say how to get from one settlement to another.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum TripUnavailable {
    /// Sea or other water lies between them.
    #[error("no land route")]
    NoRoute,
    #[error("{0}")]
    Unknown(String),
}

/// \[NEW\] Journeys between settlements (implemented in we-world on `Society::trip`).
pub trait TripOracle {
    fn trip(
        &self,
        from: SiteId,
        to: SiteId,
        year: i64,
    ) -> Result<we_contracts::world::Trip, TripUnavailable>;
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
    /// Fog in this hour: counts as full cloud cover for the light (p6 3.17). Written only when true, so
    /// a saved configuration without fog keeps its bytes.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fog: bool,
}

/// \[NEW\] The air of one row of the weather with its own beginning and end. The rows are the hours of the
/// source, which need not begin at full hours of the world.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct AirRow {
    /// Air temperature through the whole row, C, always finite.
    pub air_c: f64,
    /// The first instant of the row.
    pub from: Instant,
    /// The first instant after the row; None = the row has no end.
    pub until: Option<Instant>,
}

/// Bridge to the weather engine (the adapter lives in we-cosmos / we-world).
pub trait WeatherOracle {
    /// Weather at a point and instant; None = unknown (never substituted by a clear sky).
    fn at(&self, lat: f64, lon: f64, at: Instant) -> Option<WeatherSample>;
    /// `hours` full hourly rows from the hour containing `start`, for the local hazard stepper
    /// (s10 2.1-2.6). None = this oracle has no hourly detail (the hazards day is a gap). The start of a stretch
    /// comes from `hours_in`: call `hours_between`.
    fn hazard_hours(
        &self,
        _lat: f64,
        _lon: f64,
        _start: Instant,
        _hours: u32,
    ) -> Option<Vec<we_hazards::local::HazardHour>> {
        None
    }
    /// \[NEW\] The hours that begin in [from, to): the start of the first and their number. An oracle with an hour
    /// grid of its own answers by it, so that each hour is in one stretch only. This one has none: its hours begin
    /// where they are asked for. None = unknown.
    fn hours_in(&self, from: Instant, to: Instant) -> Option<(Instant, u32)> {
        let ms = to.since(from).as_ms().max(0);
        Some((
            from,
            u32::try_from(ms.saturating_add(3_599_999) / 3_600_000).ok()?,
        ))
    }
    /// Monthly precipitation against its normal and SPI-3 of the month containing `at` (drought, s10 2.4).
    /// None = unknown (the hazards day is a gap).
    fn month_climate(
        &self,
        _lat: f64,
        _lon: f64,
        _at: Instant,
    ) -> Option<we_hazards::local::MonthClimate> {
        None
    }
    /// \[NEW\] Air pressure at the ground of a point, hPa. None = this oracle does not know it.
    fn pressure_hpa(&self, _lat: f64, _lon: f64, _at: Instant) -> Option<f64> {
        None
    }
    /// \[NEW\] The row of the weather that holds at an instant: `from <= at < until`, with the `air_c` that
    /// `at` gives. None = the weather is unknown, or this oracle does not know its hours (the default).
    fn air_row(&self, _lat: f64, _lon: f64, _at: Instant) -> Option<AirRow> {
        None
    }
}

/// \[NEW\] The one way to read the hours of a stretch: those that begin in [from, to). `first_min` counts from
/// `from`. None = unknown; no rows = no hour begins in the stretch.
pub fn hours_between(
    wx: &dyn WeatherOracle,
    lat: f64,
    lon: f64,
    from: Instant,
    to: Instant,
) -> Option<DayHours> {
    let (first, n) = wx.hours_in(from, to)?;
    if n == 0 {
        return Some(DayHours::default());
    }
    let rows = wx
        .hazard_hours(lat, lon, first, n)
        .filter(|r| r.len() == n as usize)?;
    Some(DayHours {
        first_min: first.since(from).as_minutes_floor(),
        rows,
    })
}

/// \[NEW\] The body of `who` as a mover at `at`, with his gear; None = no such person, or one without a body.
pub(crate) fn mover_of(
    st: &WorldState,
    or: &WorldOracles,
    who: PersonId,
    at: Instant,
) -> Option<MoverView> {
    Some(st.people.get(who)?.body.as_ref()?.mover_view(
        crate::gear::gear_kg(st, who),
        &st.step_ctx(who, at),
        &or.body,
    ))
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
    /// slope, the surface and in the light outside at his site. Without weather the surface is
    /// unknown, while the slope and the constant light of a bare world still count; an undecided mud or snow cover is walked as an
    /// unknown surface (`WorldOracles::road_ground_gaps` tells). None = no such person, or one without a
    /// body: his speed is unknown.
    pub fn of(st: &WorldState, or: &WorldOracles, who: PersonId, at: Instant) -> Option<WalkPace> {
        let site = st.people.get(who)?.core.site;
        WalkPace::in_env(
            st,
            or,
            who,
            at,
            &crate::sky::outside_body_env(st, or, site, at),
        )
    }

    /// `of` with the environment `outside` at his site at `at` already read (`sky::outside_body_env`).
    fn in_env(
        st: &WorldState,
        or: &WorldOracles,
        who: PersonId,
        at: Instant,
        outside: &BodyEnv,
    ) -> Option<WalkPace> {
        Some(WalkPace::on(mover_of(st, or, who, at)?, outside, &or.body))
    }

    /// The pace of a mover on the ground and in the light of `outside`. He sets out on his feet, also
    /// when he lies now. The light inside is unknown and slows nobody.
    fn on(mover: MoverView, outside: &BodyEnv, p: &we_body::params::BodyParams) -> WalkPace {
        let mover = MoverView {
            lying: false,
            ..mover
        };
        // The carried gear is in the mover (`load_frac`), so it counts once.
        let walk = |ground: &MoveEnv| speed_ms(&mover, Gait::Walk, ground, p);
        let floor = MoveEnv::default().on_floor();
        WalkPace {
            outdoors_ms: walk(&MoveEnv::from_body_env(outside)),
            indoors_ms: walk(&floor),
        }
    }
}

/// Settlement roads for the commute lead (w1 3.14 `road_lead`, 3.21 `road_minutes`). Callers ask
/// `WorldOracles::road_minutes`, which knows the pace of the person.
pub trait RoadOracle {
    /// Minutes from `from` to `to` inside a site at `pace`; None = unknown, no route, or a pace that
    /// does not get there (the lead is then 0, w1 3.14). An oracle that knows there is no way may
    /// answer infinity: "go to place" is then refused (`place.no_road`) instead of walked in 0 minutes.
    fn road_minutes(
        &self,
        site: SiteId,
        from: PlaceId,
        to: PlaceId,
        pace: &WalkPace,
    ) -> Option<f64>;
    /// \[NEW\] `road_minutes` while water stands in the site: `wade` is his speed at each flooded place, m/s, 0 = closed
    /// to him; a dry place has no entry. Roads without a graph know only the two ends.
    fn road_minutes_wet(
        &self,
        site: SiteId,
        from: PlaceId,
        to: PlaceId,
        pace: &WalkPace,
        wade: &BTreeMap<PlaceId, f64>,
    ) -> Option<f64> {
        let ms = [from, to]
            .iter()
            .filter_map(|p| wade.get(p).copied())
            .fold(f64::INFINITY, f64::min);
        self.road_minutes(
            site,
            from,
            to,
            &WalkPace {
                outdoors_ms: pace.outdoors_ms.min(ms),
                indoors_ms: pace.indoors_ms.min(ms),
            },
        )
    }
    /// \[NEW\] The place of a kind on dry land with the shortest way from `from` (`from` itself when it is one).
    /// None = none can be reached, or these roads know no graph.
    fn nearest_kind(&self, _site: SiteId, _from: PlaceId, _kind: PlaceKind) -> Option<PlaceId> {
        None
    }
    /// \[NEW\] The place graph of a site that these roads run over. None = no graph of that site is known;
    /// the default is for roads whose minutes come from no graph.
    fn place_graph(&self, _site: SiteId) -> Option<&PlaceGraph> {
        None
    }
    /// \[NEW\] (spec-mind-perc:F4) The place in the open on dry land with the shortest way for `who`
    /// from `from`: where a person runs whose home is lost. None = `from` is in the open already, nothing
    /// outside can be reached, or this oracle does not know which places are outdoors.
    fn nearest_outdoor(&self, _who: PersonId, _site: SiteId, _from: PlaceId) -> Option<PlaceId> {
        None
    }
    /// \[NEW\] The address of a dwelling of the graph in use. None = no such place, a place without an
    /// address, or these roads know no graph.
    fn address_of(&self, site: SiteId, place: PlaceId) -> Option<Address> {
        self.place_graph(site)?.place(place).ok()?.address
    }
}

/// \[NEW\] Metres climbed on stairs, up or down, while the same person walks one metre of level floor
/// \[unverified\]: 1.43 m/s on a floor is 0.29 m/s of height, a 3 m storey in about 10 s.
pub const STAIR_RISE_PER_PACE: f64 = 0.2;

/// \[NEW\] Minutes from `from` to `to` over a place graph at `pace` (s09 3.5): the one rule for the roads of
/// a settlement (`GraphRoads`) and the world hooks of we-links (`travel_minutes`). A link is walked at the
/// indoor pace when both its ends are inside and it is no street, road or water link; the way from the
/// street to a door lies outside in both directions. The metres of a stairs link are vertical and take
/// `STAIR_RISE_PER_PACE` of that pace. A water link between land and a water place is as long as the dry
/// way to the shore (we-space `cell_path` over land) and is walked; one that crosses water, between two
/// places of land or two of water, has no walking speed (w1 3.21.4 "only on land"). A link of 0 m (a shop and
/// the street before it) takes no time, but only who can walk gets over it. 0 to where he is;
/// None = no route, a crossing of water, or a pace that does not get there. A flooded end of a link is waded at the
/// speed of `wade`, m/s; 0 there closes the way.
pub fn walk_minutes(
    g: &PlaceGraph,
    from: PlaceId,
    to: PlaceId,
    pace: &WalkPace,
    wade: &BTreeMap<PlaceId, f64>,
    opts: &we_space::graph::PathOpts,
) -> Option<f64> {
    if from == to {
        return Some(0.0);
    }
    let r = we_space::route::route(g, from, to, opts);
    if !r.ok {
        return None;
    }
    // A shortest route visits a place once, so the place before the end of a link is its start.
    let before = |p: &Place| {
        let k = r.places.iter().position(|x| *x == p.id)?.checked_sub(1)?;
        g.places.iter().find(|x| x.id == r.places[k])
    };
    let walk = |k: LinkKind, _: PlaceMedium, p: &Place| {
        let start = before(p)?;
        let crosses_water = match [start, p]
            .iter()
            .filter(|x| x.medium == PlaceMedium::Water)
            .count()
        {
            0 => k == LinkKind::Water,
            1 => false,
            _ => true,
        };
        if crosses_water {
            return None;
        }
        let open_way = matches!(k, LinkKind::Street | LinkKind::Road | LinkKind::Water);
        let dry = if !open_way && p.is_indoors() && start.is_indoors() {
            pace.indoors_ms
        } else {
            pace.outdoors_ms
        };
        // A link with water at either end is waded.
        let level = [start.id, p.id]
            .iter()
            .filter_map(|x| wade.get(x).copied())
            .fold(dry, f64::min);
        Some(if k == LinkKind::Stairs {
            level * STAIR_RISE_PER_PACE
        } else {
            level
        })
    };
    let t = we_space::route::route_minutes(g, &r, &walk, None, None, opts).ok()?;
    (t.minutes.is_finite() && t.minutes >= 0.0).then_some(t.minutes)
}

/// \[NEW\] Roads from the we-space place graphs of the sites, walked at the pace of the person
/// (`walk_minutes`).
#[derive(Clone, Debug, Default)]
pub struct GraphRoads {
    pub graphs: std::collections::BTreeMap<SiteId, PlaceGraph>,
    pub opts: we_space::graph::PathOpts,
}

impl RoadOracle for GraphRoads {
    fn road_minutes(
        &self,
        site: SiteId,
        from: PlaceId,
        to: PlaceId,
        pace: &WalkPace,
    ) -> Option<f64> {
        self.road_minutes_wet(site, from, to, pace, &BTreeMap::new())
    }

    fn road_minutes_wet(
        &self,
        site: SiteId,
        from: PlaceId,
        to: PlaceId,
        pace: &WalkPace,
        wade: &BTreeMap<PlaceId, f64>,
    ) -> Option<f64> {
        if from == to {
            return Some(0.0);
        }
        walk_minutes(self.graphs.get(&site)?, from, to, pace, wade, &self.opts)
    }

    fn nearest_kind(&self, site: SiteId, from: PlaceId, kind: PlaceKind) -> Option<PlaceId> {
        we_space::graph::nearest_where(self.graphs.get(&site)?, from, &self.opts, |p| {
            p.kind == kind && p.medium == PlaceMedium::Land
        })
    }

    fn place_graph(&self, site: SiteId) -> Option<&PlaceGraph> {
        self.graphs.get(&site)
    }

    /// By the length of the way (`we_space::graph::nearest_where`: unknown lengths estimated by `opts`,
    /// of places equally far the lowest id). Not by `road_minutes`: travel time has a floor of one
    /// minute, so the street at the door would tie with the market behind it.
    fn nearest_outdoor(&self, _who: PersonId, site: SiteId, from: PlaceId) -> Option<PlaceId> {
        use we_contracts::scales::Light;
        let g = self.graphs.get(&site)?;
        if g.place(from).ok()?.light == Light::Outdoor {
            return None;
        }
        we_space::graph::nearest_where(g, from, &self.opts, |p| {
            p.light == Light::Outdoor && p.medium == PlaceMedium::Land
        })
    }
}

/// Tunables of the world layer (w1 5.2 "owner decisions").
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SimConfig {
    /// `world.law.fine_share`: fraction of cash taken by a fine, permille. None = undecided (gap).
    pub fine_permille: Option<u16>,
    /// `world.law.death`: executions are carried out. None = undecided (gap).
    pub death_penalty: Option<bool>,
    /// Custody length of a prison sentence in standard days of 24 h, as in we-society \[NEW\] (w1 8.10) \[unverified\].
    pub prison_days: i64,
    /// Days of one site simulated in detail per catch-up; older days are folded into a Rollup.
    pub max_catchup_days: u32,
    /// NPC turns per scheduler call inside `advance` (w1 3.9 STEP_LIMIT is the explicit-step default).
    pub step_limit: usize,
    /// Off-screen daily ration, kcal per kg of body mass \[NEW\] \[unverified\].
    pub offscreen_kcal_per_kg: f64,
    /// Off-screen daily water, ml per kg of body mass \[NEW\] \[unverified\].
    pub offscreen_ml_per_kg: f64,
    /// Share of drafted soldiers lost per standard day (24 h) of an open war \[NEW\] (w1 8.10)
    /// \[unverified\]; a longer or shorter local day takes its share (`polity::loss_over`).
    pub war_loss_per_day: f64,
    /// `env.mud_rain_mm` (s01 3.9): rain over the last `MOIST_H` hours that makes earth mud, mm.
    /// None = no owner value (DECISIONS.md 22): rain never makes mud, and the gap `sky::MUD_GAP` says so.
    pub mud_rain_mm: Option<f64>,
    /// Local hazards: the grain demand elasticity (negative) that turns a lost harvest into a price;
    /// None = the default of s10 3.10, -0.3. The price is stored in the hazard ledger of the site and
    /// logged, and what people pay for food follows it (`prices`). A value that is not finite and negative
    /// is refused by the engine configuration (we-world). Without that check no local hazard of any site
    /// is stepped, with the gap `sim.hazards.config`, reported once for the world.
    pub hazards: we_contracts::config::HazardsConfig,
    /// \[NEW\] Rumour numbers of every meeting, the daily talk and the end of a scene (s08 8.6). Left out of a save
    /// when default.
    #[serde(skip_serializing_if = "we_contracts::validate::is_default")]
    pub rumor: we_perception::RumorConfig,
}

impl Default for SimConfig {
    fn default() -> Self {
        SimConfig {
            fine_permille: None,
            death_penalty: None,
            prison_days: 30,
            max_catchup_days: 400,
            step_limit: 100_000,
            offscreen_kcal_per_kg: 32.0,
            offscreen_ml_per_kg: 35.0,
            war_loss_per_day: 0.0005,
            mud_rain_mm: None,
            hazards: Default::default(),
            rumor: Default::default(),
        }
    }
}

/// Subject of the gap `sky::MUD_GAP` of the roads: one for the world, so it is reported once.
pub const ROAD_MUD_ABOUT: &str = "rain on the ground of a road";
/// Subject of the gap `sky::SNOW_GAP` of the roads: one for the world, so it is reported once.
pub const ROAD_SNOW_ABOUT: &str = "older snow on the ground of a road";

/// \[NEW\] The gaps (code, subject) of the open ground `ground` of a road: mud while `env.mud_rain_mm` has no
/// value (s01 3.9) and older snow where the snowpack of the site is unknown (s09 3.16). Both can be.
/// Empty without weather: no ground was read at all.
pub(crate) fn road_gaps(
    ground: Option<&crate::sky::OutsideGround>,
) -> Vec<(&'static str, &'static str)> {
    let Some(g) = ground else { return Vec::new() };
    let mud = g
        .mud_unknown
        .then_some((crate::sky::MUD_GAP, ROAD_MUD_ABOUT));
    let snow = g
        .snow_unknown
        .then_some((crate::sky::SNOW_GAP, ROAD_SNOW_ABOUT));
    mud.into_iter().chain(snow).collect()
}

/// \[NEW\] What is known of one person's road at one moment (`WorldOracles::road_time`).
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum RoadTime {
    /// He is there after so many minutes.
    Minutes(f64),
    /// The road is known and a sound walker arrives; his own pace does not get there (s09 3.5).
    CannotWalk,
    /// No roads known, no route, or a person whose speed is unknown.
    Unknown,
}

/// \[NEW\] The air of a room or of an open place, as far as it decides what becomes of matter in it (`sky::room_air`).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct RoomAir {
    pub kelvin: f64,
    pub vapour_kpa: f64,
    /// m/s.
    pub wind: f64,
    pub place: PlacePhysics,
    /// Whether there is life in the air that settles on matter.
    pub life: bool,
}

/// \[NEW\] What became of a lot. Its lump, the old lump and `gained` close to the grain.
#[derive(Clone, Debug, PartialEq)]
pub struct Fate {
    pub lump: Lump,
    pub along_h: Option<f64>,
    /// What went to the air; negative came from it.
    pub gained: Stuff,
}

/// \[NEW\] The laws of matter for the food of households and stalls. This crate does not know the kernel of the laws:
/// who has it stands behind this trait, with the same book that rules every single thing. Err: the laws gave no answer,
/// and the lot stays as it is.
pub trait MatterOracle: Send + Sync {
    /// By curves worked out once: coarse, and fast enough for a century.
    fn keep(&self, lot: &Lot, air: &RoomAir, long: Span) -> Result<Fate, String>;
    /// By the kernel itself, cell after cell.
    fn keep_exactly(&self, lot: &Lot, cells: &[(RoomAir, Span)]) -> Result<Fate, String>;
    /// So long over a fire in this way ("boil", "roast").
    fn heat(&self, lot: &Lot, way: &str, air: &RoomAir, seconds: f64) -> Result<Fate, String>;
    /// How long until its inside is so hot; None: it never gets there.
    fn seconds_to(&self, lot: &Lot, way: &str, air: &RoomAir, kelvin: f64) -> Option<f64>;
    /// It lay in a burning room (makeup.json fire) so long. What is no gas is left in the lump.
    fn burnt(&self, lot: &Lot, place: &PlacePhysics, long: Span) -> Result<Fate, String>;
    /// The laws it answers for while they are not to be waited for; None: it is the laws themselves.
    fn stands_for(&self) -> Option<&Arc<dyn MatterOracle>> {
        None
    }
}

/// \[NEW\] The ground of a settlement as who buries finds it.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct GroundNow {
    /// How deep it is frozen, m.
    pub frost_m: f64,
    pub mud: bool,
    pub stones: bool,
    pub wood: bool,
    pub water: bool,
    /// Open ground on land.
    pub open: bool,
    /// The way to it from the middle of the settlement, m: so far the body and the wood are brought.
    pub field_m: f64,
}

/// \[NEW\] The work and the matter a rite needs.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct RiteNeed {
    /// Person-hours.
    pub hours: f64,
    pub met: f64,
    pub earth_m3: f64,
    pub stones_kg: f64,
    pub wood_kg: f64,
}

/// \[NEW\] What people do with their dead and what it takes. Custom gives the order of the ways and nothing else.
pub trait RiteOracle: Send + Sync {
    /// Ways in the order of custom of the faith of a site. Empty = no custom known.
    fn ways(&self, st: &WorldState, or: &WorldOracles, site: SiteId) -> Vec<Way>;
    /// Work and matter that a way needs here for this body. Err = what lacks ("stones", "water", "wood", "earth").
    fn need(
        &self,
        way: Way,
        body: &Lump,
        ground: &GroundNow,
        tool: &str,
        hands: u32,
    ) -> Result<RiteNeed, &'static str>;
}

/// Everything derived that systems may read.
pub struct WorldOracles {
    /// Star, orbit, planet, sky and weather of the world's planet (we-cosmos).
    pub model: Option<Arc<we_cosmos::assembly::PlanetModel>>,
    /// The cataclysm schedule (we-hazards). The planet weather holds the same one (`EngineWeather::under`): who
    /// replaces it here rebuilds `weather`.
    pub cataclysm: Option<Arc<we_hazards::cataclysm::CataclysmWorld>>,
    pub polity: Option<Arc<dyn PolityOracle>>,
    pub weather: Option<Arc<dyn WeatherOracle>>,
    /// \[NEW\] Constant outdoor light of a world without a planet model, lx (`EngineConfig::bare_lux`).
    /// None = no owner value: the light is unknown. Not read when `model` is set (`sky::lux_at`).
    pub bare_lux: Option<f64>,
    /// \[NEW\] The species that settled the home: the people of a site are of it where nobody is counted.
    pub species: Option<SpeciesId>,
    /// \[NEW\] The ways between settlements; None = nobody can set out for another one.
    pub trips: Option<Arc<dyn TripOracle>>,
    /// \[NEW\] The place of a world without a planet model (gravity, air, sun, radius, day and year): the one
    /// source of these values there. Not read when `model` is set (`place`).
    pub bare: BarePlace,
    /// Settlement roads (commute lead); None = unknown, no lead.
    pub roads: Option<Arc<dyn RoadOracle>>,
    /// The names generator (person names of the newborn and of materialised residents) \[NEW\].
    pub names: Arc<we_names::NameService>,
    /// \[NEW\] What the people of the map speak and tell; empty = nobody knows how it came to be.
    pub told: Arc<we_contracts::polity::Tellings>,
    /// \[NEW\] The languages of `told` as the names are made of them (`with_told`).
    pub speech: Arc<we_names::LanguageTree>,
    pub judge: we_checks::Judge,
    pub mind: we_mind::MindConfig,
    pub body: we_body::params::BodyParams,
    pub cfg: SimConfig,
    /// \[NEW\] The numbers of the laws of this world (`EngineConfig::world_laws`); read through `laws()`.
    pub laws: Arc<LawSet>,
    /// \[NEW\] What becomes of food in larders and stalls; None = it stands still (gap `sim.larder.no_matter`).
    pub matter: Option<Arc<dyn MatterOracle>>,
    /// \[NEW\] The customs of burial; None = nobody buries (gap `sim.burial.no_custom`).
    pub rites: Option<Arc<dyn RiteOracle>>,
}

impl WorldOracles {
    /// No planet model, no polity, no weather: every dependent read yields a gap.
    pub fn bare() -> WorldOracles {
        WorldOracles {
            model: None,
            cataclysm: None,
            polity: None,
            weather: None,
            bare_lux: None,
            species: None,
            trips: None,
            bare: BarePlace::default(),
            roads: None,
            names: Arc::new(we_names::NameService::default_service()),
            told: Arc::default(),
            speech: Arc::default(),
            judge: we_checks::Judge::standard(),
            mind: we_mind::MindConfig::default(),
            body: we_body::params::BodyParams::default(),
            cfg: SimConfig::default(),
            laws: Arc::new(LawSet::default()),
            matter: None,
            rites: None,
        }
    }

    /// \[NEW\] Gravity and air at a point of the world at `at`. With a planet model: its sea-level air at the
    /// local pressure of the hour; None when no weather tells that pressure (a gap of whoever needs it, never
    /// a standard air). Without a model: the place of the bare world (`bare`).
    pub fn place(&self, _st: &WorldState, lat: f64, lon: f64, at: Instant) -> Option<PlacePhysics> {
        self.place_at(lat, lon, at)
    }

    /// \[NEW\] Gravity at the surface of the world, m/s2: of the planet, or of the bare place.
    pub fn gravity_ms2(&self) -> f64 {
        self.model
            .as_ref()
            .map_or(self.bare.physics.gravity_ms2, |m| {
                m.conditions.gravity_g * we_core::units::G0
            })
    }

    /// `place`, which needs nothing of the state.
    pub(crate) fn place_at(&self, lat: f64, lon: f64, at: Instant) -> Option<PlacePhysics> {
        let Some(m) = self.model.as_ref() else {
            return Some(self.bare.physics);
        };
        let hpa = self
            .weather
            .as_ref()?
            .pressure_hpa(lat, lon, at)
            .filter(|p| p.is_finite() && *p >= 0.0)?;
        Some(m.conditions.sea_level().at_pressure(hpa / HPA_PER_BAR))
    }

    /// \[NEW\] What a physical law reads in this world: its numbers and the material table (DECISIONS.md 70).
    pub fn laws(&self) -> Laws<'_> {
        Laws::new(&self.laws, we_environ::materials::table())
    }

    /// \[NEW\] The facts of a country in a timeline year, or why there are none.
    pub fn polity_facts(
        &self,
        polity: PolityId,
        year: i64,
    ) -> Result<PolityFacts, PolityUnavailable> {
        self.polity
            .as_ref()
            .ok_or(PolityUnavailable::NoOracle)?
            .facts(polity, year)
    }

    /// \[NEW\] The place graph of a site (requests/we-world.md 5): the graph is owned by we-world, which
    /// derives it and hands it over with the roads. It is the graph of the last hand-over (at a standard
    /// midnight, a change of the watch, an attach, the end of a long skip): a dwelling assigned since may be
    /// missing in it, and the house of somebody who died since is still there. we-world saves the
    /// graphs in use in its snapshot when the state would give other ones, so a reopened or rolled-back
    /// world reads the same graph as the world that ran on.
    /// None = nobody gave one for that site.
    pub fn place_graph(&self, site: SiteId) -> Option<&PlaceGraph> {
        self.roads.as_ref()?.place_graph(site)
    }

    /// Minutes the person `who` walks from `from` to `to` inside his site when he sets out at `at`
    /// (w1 3.21.4 `road_minutes`): 0 to where he is; None = no roads known, no route, or a person whose
    /// speed is unknown or who cannot walk there.
    pub fn road_minutes(
        &self,
        st: &WorldState,
        who: PersonId,
        from: PlaceId,
        to: PlaceId,
        at: Instant,
    ) -> Option<f64> {
        if from == to {
            return Some(0.0);
        }
        // Without roads nothing outside is read.
        self.roads.as_ref()?;
        let site = st.people.get(who)?.core.site;
        self.road_minutes_in(
            st,
            who,
            from,
            to,
            at,
            &crate::sky::outside_body_env(st, self, site, at),
        )
    }

    /// `road_minutes` between two different places with the environment `outside` at his site at `at`
    /// already read, for a caller that asks for many roads of one minute.
    pub(crate) fn road_minutes_in(
        &self,
        st: &WorldState,
        who: PersonId,
        from: PlaceId,
        to: PlaceId,
        at: Instant,
        outside: &BodyEnv,
    ) -> Option<f64> {
        let roads = self.roads.as_ref()?;
        let site = st.people.get(who)?.core.site;
        let pace = WalkPace::in_env(st, self, who, at, outside)?;
        let wade = crate::flood::wading(st, self, who, at, outside)?;
        if wade.is_empty() {
            roads.road_minutes(site, from, to, &pace)
        } else {
            roads.road_minutes_wet(site, from, to, &pace, &wade)
        }
    }

    /// \[NEW\] Does a locked door on the way from `from` to `to` keep `who` out? Going out of a place its bolt is opened
    /// from inside; going in needs a key. A closed door that is not locked is opened and shut again on the way (seconds,
    /// below the whole minutes of a road) and keeps its state.
    pub fn barred(&self, st: &WorldState, who: PersonId, from: PlaceId, to: PlaceId) -> bool {
        let Some(g) = st
            .people
            .get(who)
            .and_then(|p| self.place_graph(p.core.site))
        else {
            return false;
        };
        let r = we_space::route::route(g, from, to, &Default::default());
        // `r.places[k]` is where link k starts.
        r.ok && r.links.iter().zip(&r.places).any(|(i, here)| {
            let Some(d) = g.links[*i].door_id else {
                return false;
            };
            st.marks.door_now(d) == DoorState::Locked
                && crate::marks::door_of(*here) != d
                && !crate::ports::holds_key(st, self, ActorId::Person(who), d)
        })
    }

    /// \[NEW\] `road_minutes` that tells a person who cannot walk the road from a road nobody knows: the
    /// first stays where he is, the second costs no known time (w1 3.14).
    pub fn road_time(
        &self,
        st: &WorldState,
        who: PersonId,
        from: PlaceId,
        to: PlaceId,
        at: Instant,
    ) -> RoadTime {
        if let Some(m) = self
            .road_minutes(st, who, from, to, at)
            .filter(|m| m.is_finite())
        {
            return RoadTime::Minutes(m);
        }
        // Any pace above 0 gets to the end of a known road.
        let sound = WalkPace {
            outdoors_ms: 1.0,
            indoors_ms: 1.0,
        };
        let known = || {
            let p = st.people.get(who).filter(|p| p.body.is_some())?;
            self.roads
                .as_ref()?
                .road_minutes(p.core.site, from, to, &sound)
                .filter(|m| m.is_finite())
        };
        if known().is_some() {
            RoadTime::CannotWalk
        } else {
            RoadTime::Unknown
        }
    }

    /// \[NEW\] The gaps (`road_gaps`) of the open ground of a road that `who` sets out on at `at`.
    /// `road_minutes` then takes the pace of an unknown surface, and whoever makes the person walk records
    /// them (`WorldState::gap`).
    pub fn road_ground_gaps(
        &self,
        st: &WorldState,
        who: PersonId,
        at: Instant,
    ) -> Vec<(&'static str, &'static str)> {
        let ground = st
            .people
            .get(who)
            .and_then(|p| crate::sky::outside_ground(st, self, p.core.site, at));
        road_gaps(ground.as_ref())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{oracles, site_a, site_b, spot, world};
    use we_contracts::effect::{Effect, Location};
    use we_contracts::scales::{Light, PlaceKind, Posture, Surface};
    use we_contracts::space::Link;
    use we_core::id::WorldSeed;
    use we_mind::agency::schedule::Role;

    const HOME: PlaceId = PlaceId(1);
    const STREET: PlaceId = PlaceId(2);
    const MARKET: PlaceId = PlaceId(3);
    const ROOM: PlaceId = PlaceId(4);
    const FAR: PlaceId = PlaceId(5);

    /// room - home - street - market, 600 m each, and a place without a road.
    fn roads() -> GraphRoads {
        let link = |a: PlaceId, b: PlaceId, kind: LinkKind| Link {
            a,
            b,
            kind,
            length_m: Some(600.0),
            door_id: None,
        };
        let graph = PlaceGraph {
            seed: WorldSeed(1),
            settlement: site_a(),
            places: vec![
                spot(HOME, PlaceKind::Room, Light::Indoor),
                spot(STREET, PlaceKind::Street, Light::Outdoor),
                spot(MARKET, PlaceKind::Market, Light::Outdoor),
                spot(ROOM, PlaceKind::Room, Light::Indoor),
                spot(FAR, PlaceKind::Room, Light::Indoor),
            ],
            links: vec![
                link(ROOM, HOME, LinkKind::Door),
                link(STREET, HOME, LinkKind::Door),
                link(STREET, MARKET, LinkKind::Street),
            ],
            doors: Vec::new(),
            home: None,
            work: None,
        };
        GraphRoads {
            graphs: [(site_a(), graph)].into_iter().collect(),
            opts: Default::default(),
        }
    }

    struct Still(WeatherSample);
    impl WeatherOracle for Still {
        fn at(&self, _lat: f64, _lon: f64, _at: Instant) -> Option<WeatherSample> {
            Some(self.0)
        }
    }

    fn weather(air_c: f64, snow_mm_h: f64) -> Option<Arc<dyn WeatherOracle>> {
        Some(Arc::new(Still(WeatherSample {
            air_c,
            rh: 0.6,
            wind_m_s: 1.0,
            cloud: 0.4,
            precip_mm_h: snow_mm_h,
            snow_mm_h,
            fog: false,
        })))
    }

    /// Who knows the weather of an instant alone does not know when it changes.
    #[test]
    fn an_oracle_without_hours_gives_no_row_of_air() {
        let w = weather(3.0, 0.0).expect("weather");
        assert_eq!(w.at(45.0, 10.0, Instant::ZERO).map(|s| s.air_c), Some(3.0));
        assert_eq!(w.air_row(45.0, 10.0, Instant::ZERO), None);
    }

    fn close(got: Option<f64>, want: f64) {
        assert!(
            got.is_some_and(|m| (m - want).abs() < 1e-9),
            "{got:?} vs {want}"
        );
    }

    /// REQ-WORLD-5: the graph the roads run over is readable, for the sites that have one.
    #[test]
    fn the_place_graph_of_a_site_comes_with_its_roads() {
        let mut or = WorldOracles::bare();
        assert!(or.place_graph(site_a()).is_none());
        let mut r = roads();
        let a = r.graphs[&site_a()].clone();
        or.roads = Some(Arc::new(r.clone()));
        assert_eq!(or.place_graph(site_a()), Some(&a));
        assert!(or.place_graph(site_b()).is_none(), "another site has none");
        let b = PlaceGraph {
            settlement: site_b(),
            places: vec![spot(FAR, PlaceKind::Room, Light::Indoor)],
            links: Vec::new(),
            ..a.clone()
        };
        r.graphs.insert(site_b(), b.clone());
        or.roads = Some(Arc::new(r));
        assert_eq!(or.place_graph(site_a()), Some(&a));
        assert_eq!(or.place_graph(site_b()), Some(&b), "each site has its own");
    }

    #[test]
    fn a_road_takes_its_metres_at_the_pace_inside_and_outside() {
        let r = roads();
        let pace = WalkPace {
            outdoors_ms: 1.0,
            indoors_ms: 2.0,
        };
        let go = |a: PlaceId, b: PlaceId| r.road_minutes(site_a(), a, b, &pace);
        for (a, b, want) in [
            (STREET, MARKET, 10.0),
            (ROOM, HOME, 5.0),
            (HOME, STREET, 10.0),
            (ROOM, MARKET, 25.0),
        ] {
            close(go(a, b), want);
            close(go(b, a), want);
        }
        assert_eq!(go(HOME, HOME), Some(0.0));
        assert_eq!(go(HOME, FAR), None, "no road");
        let stuck = WalkPace {
            outdoors_ms: 0.0,
            ..pace
        };
        assert_eq!(
            r.road_minutes(site_a(), STREET, MARKET, &stuck),
            None,
            "nobody arrives without a speed"
        );
        close(r.road_minutes(site_a(), ROOM, HOME, &stuck), 5.0);
    }

    /// Water at a place slows every link that ends there, and closes it to who cannot stand in it.
    #[test]
    fn a_flooded_link_is_waded() {
        let r = roads();
        let pace = WalkPace {
            outdoors_ms: 1.0,
            indoors_ms: 1.0,
        };
        let go = |a: PlaceId, b: PlaceId, ms: f64| {
            r.road_minutes_wet(site_a(), a, b, &pace, &BTreeMap::from([(MARKET, ms)]))
        };
        close(go(STREET, MARKET, 0.5), 20.0);
        close(go(HOME, MARKET, 0.5), 30.0);
        close(go(ROOM, HOME, 0.5), 10.0);
        assert_eq!(go(STREET, MARKET, 0.0), None, "closed to him");
        close(go(ROOM, HOME, 0.0), 10.0);
        close(r.road_minutes(site_a(), STREET, MARKET, &pace), 10.0);
    }

    #[test]
    fn the_nearest_place_of_a_kind_is_by_the_way() {
        let r = roads();
        assert_eq!(
            r.nearest_kind(site_a(), ROOM, PlaceKind::Market),
            Some(MARKET)
        );
        assert_eq!(
            r.nearest_kind(site_a(), FAR, PlaceKind::Market),
            None,
            "no road"
        );
        assert_eq!(
            r.nearest_kind(site_a(), ROOM, PlaceKind::Shop),
            None,
            "none in the town"
        );
        assert_eq!(
            r.nearest_kind(site_b(), ROOM, PlaceKind::Market),
            None,
            "no graph"
        );
    }

    /// A locked door stops who comes from outside without a key, and nobody who goes out.
    #[test]
    fn a_locked_door_bars_the_way_in() {
        let mut or = oracles(false);
        let mut r = roads();
        let door = crate::marks::door_of(HOME);
        r.graphs.get_mut(&site_a()).expect("graph").links[1].door_id = Some(door);
        or.roads = Some(Arc::new(r));
        let (mut st, ids) = world(79, &or);
        let me = ids[2];
        for (state, inward) in [
            (DoorState::Open, false),
            (DoorState::Closed, false),
            (DoorState::Locked, true),
        ] {
            let now = st.now;
            crate::effects::apply_effects(
                &mut st,
                &or,
                &[Effect::Door { door, to: state }],
                None,
                now,
            )
            .expect("door");
            assert_eq!(or.barred(&st, me, STREET, HOME), inward, "{state:?}: in");
            assert!(!or.barred(&st, me, HOME, STREET), "{state:?}: out");
            assert!(!or.barred(&st, me, STREET, MARKET), "{state:?}: past it");
        }
    }

    /// s09 3.5: the metres of a stairs link are vertical, so they take longer than a corridor.
    #[test]
    fn stairs_are_climbed_slower_than_a_floor_is_walked() {
        let mut r = roads();
        let g = r.graphs.get_mut(&site_a()).expect("graph");
        // The flight of stairs in the house, and one from the market to a room.
        g.links[0].kind = LinkKind::Stairs;
        g.links.push(Link {
            a: MARKET,
            b: FAR,
            kind: LinkKind::Stairs,
            length_m: Some(600.0),
            door_id: None,
        });
        let pace = WalkPace {
            outdoors_ms: 1.0,
            indoors_ms: 2.0,
        };
        for (a, b, floor) in [(ROOM, HOME, 5.0), (MARKET, FAR, 10.0)] {
            close(
                r.road_minutes(site_a(), a, b, &pace),
                floor / STAIR_RISE_PER_PACE,
            );
            close(
                r.road_minutes(site_a(), b, a, &pace),
                floor / STAIR_RISE_PER_PACE,
            );
        }
        let stuck = WalkPace {
            indoors_ms: 0.0,
            ..pace
        };
        assert_eq!(
            r.road_minutes(site_a(), ROOM, HOME, &stuck),
            None,
            "a leg that carries nothing climbs nothing"
        );
    }

    /// w1 3.21.4: the walking speed is "only on land". The dry way to the shore is land, a crossing is not.
    #[test]
    fn the_way_to_the_shore_is_walked_and_water_is_not() {
        let (pond, lake) = (PlaceId(6), PlaceId(7));
        let water = |id: PlaceId| Place {
            medium: PlaceMedium::Water,
            ..spot(id, PlaceKind::Water, Light::Outdoor)
        };
        let link = |a: PlaceId, b: PlaceId| Link {
            a,
            b,
            kind: LinkKind::Water,
            length_m: Some(600.0),
            door_id: None,
        };
        let mut r = roads();
        let g = r.graphs.get_mut(&site_a()).expect("graph");
        g.places.extend([water(pond), water(lake)]);
        g.links
            .extend([link(STREET, pond), link(pond, lake), link(MARKET, FAR)]);
        let pace = WalkPace {
            outdoors_ms: 1.0,
            indoors_ms: 2.0,
        };
        let go = |a: PlaceId, b: PlaceId| r.road_minutes(site_a(), a, b, &pace);
        close(go(STREET, pond), 10.0);
        close(go(pond, STREET), 10.0);
        for (a, b, why) in [
            (pond, lake, "from water to water"),
            (STREET, lake, "on through the water"),
            (MARKET, FAR, "a ford between two banks"),
        ] {
            assert_eq!(go(a, b), None, "{why}");
            assert_eq!(go(b, a), None, "{why}, back");
        }
    }

    #[test]
    fn slope_surface_and_darkness_slow_the_pace_outside_and_a_floor_is_easier_than_earth() {
        let p = we_body::params::BodyParams::default();
        let pace = |env: BodyEnv| WalkPace::on(MoverView::light(30.0, 1.75, 70.0), &env, &p);
        let level = BodyEnv {
            slope_deg: Some(0.0),
            surface: Some(Surface::Dry),
            lux: Some(10_000.0),
            ..BodyEnv::default()
        };
        let base = pace(level.clone());
        assert!(base.outdoors_ms > 0.5, "{base:?}");
        // s06 3.6: 1.43 m/s at 30 years; the dry earth (eta 1.1) takes 1 / sqrt(1.1) of it, a floor (1.0) all.
        assert!((base.indoors_ms - 1.43).abs() < 1e-9, "{base:?}");
        assert!(
            (base.outdoors_ms - 1.43 / 1.1f64.sqrt()).abs() < 1e-6,
            "{base:?}"
        );
        for env in [
            BodyEnv {
                slope_deg: Some(15.0),
                ..level.clone()
            },
            BodyEnv {
                surface: Some(Surface::Snow),
                ..level.clone()
            },
            BodyEnv {
                surface: Some(Surface::Ice),
                ..level.clone()
            },
            BodyEnv {
                lux: Some(0.1),
                ..level.clone()
            },
        ] {
            let got = pace(env.clone());
            assert!(
                got.outdoors_ms > 0.0 && got.outdoors_ms < base.outdoors_ms,
                "{env:?}: {got:?} vs {base:?}"
            );
            assert_eq!(got.indoors_ms, base.indoors_ms, "{env:?}");
        }
    }

    /// requests:REQ-BODY-2: the ground outside and the body of the walker set the minutes of a road.
    #[test]
    fn the_same_road_takes_longer_in_snow_and_for_a_worse_walker() {
        let mut or = oracles(false);
        let (mut st, ids) = world(71, &or);
        let (me, old, now) = (ids[2], ids[3], st.now);
        assert_eq!(
            or.road_minutes(&st, me, STREET, MARKET, now),
            None,
            "no roads known"
        );
        or.roads = Some(Arc::new(roads()));
        let dry = or
            .road_minutes(&st, me, STREET, MARKET, now)
            .expect("a road without weather");
        or.weather = weather(10.0, 0.0);
        close(or.road_minutes(&st, me, STREET, MARKET, now), dry);
        let slower = or.road_minutes(&st, old, STREET, MARKET, now).expect("old");
        assert!(slower > dry, "66 years {slower} vs 27 years {dry}");
        let inside = or.road_minutes(&st, me, ROOM, HOME, now).expect("inside");
        or.weather = weather(-10.0, 2.0);
        let snow = or.road_minutes(&st, me, STREET, MARKET, now).expect("snow");
        assert!(snow > dry, "snow {snow} vs dry {dry}");
        close(or.road_minutes(&st, me, ROOM, HOME, now), inside);
        // The carried gear slows him under the sky and in the house.
        let mail = we_contracts::keys::GoodId::new("mail").expect("good");
        st.people
            .get_mut(me)
            .expect("me")
            .econ
            .stock
            .0
            .insert(mail.clone(), 3);
        crate::gear::materialize_items(&mut st, me);
        for (a, b, light) in [(STREET, MARKET, snow), (ROOM, HOME, inside)] {
            let loaded = or.road_minutes(&st, me, a, b, now).expect("loaded");
            assert!(loaded > light, "27 kg of mail: {loaded} vs {light}");
        }
        st.people
            .get_mut(me)
            .expect("me")
            .econ
            .stock
            .0
            .remove(&mail);
        crate::gear::materialize_items(&mut st, me);
        // A sleeper gets up first: the road is walked, not crawled.
        st.people
            .get_mut(me)
            .and_then(|p| p.body.as_mut())
            .expect("body")
            .posture = Posture::LieDown;
        close(or.road_minutes(&st, me, STREET, MARKET, now), snow);
        assert_eq!(or.road_minutes(&st, me, MARKET, MARKET, now), Some(0.0));
        st.people.get_mut(me).expect("me").body = None;
        assert_eq!(
            or.road_minutes(&st, me, STREET, MARKET, now),
            None,
            "no body, no known speed"
        );
    }

    /// Without weather the slope of the site still slows the road outside, and only that one.
    #[test]
    fn a_hillside_road_takes_longer_without_weather_too() {
        let cosmos = we_cosmos::PlanetCosmosService::new(we_cosmos::CosmosConfig {
            subdiv: 2,
            planet_cache: 2,
            card_cache: 256,
            ..we_cosmos::CosmosConfig::default()
        })
        .expect("cosmos");
        let genesis = cosmos
            .try_genesis_world(WorldSeed(1), &we_contracts::genesis::GenesisSpec::default())
            .expect("a genesis planet");
        let model = Arc::new(we_cosmos::assemble(&cosmos, &genesis).expect("model"));
        let planet = &model.planet;
        let slope =
            |lat: f64, lon: f64| planet.gradient(lat, lon, 1.0).map_or(0.0, |g| g.slope_deg);
        let land = (0..planet.n_cells() as u32)
            .filter_map(|i| planet.cell(i).ok())
            .filter(|c| c.land);
        let (lat, lon) = land
            .map(|c| (c.lat, c.lon))
            .find(|&(lat, lon)| slope(lat, lon) > 0.0)
            .expect("sloping land");

        let mut or = oracles(false);
        or.roads = Some(Arc::new(roads()));
        let (mut st, ids) = world(73, &or);
        let site = st.sites.get_mut(site_a()).expect("site");
        (site.lat, site.lon) = (lat, lon);
        let go = |or: &WorldOracles, a: PlaceId, b: PlaceId| {
            or.road_minutes(&st, ids[2], a, b, st.now).expect("a road")
        };
        let (level, inside) = (go(&or, STREET, MARKET), go(&or, ROOM, HOME));
        or.model = Some(model.clone());
        let hill = go(&or, STREET, MARKET);
        assert!(hill > level, "hillside {hill} vs level {level}");
        assert_eq!(go(&or, ROOM, HOME), inside, "a floor is level");
    }

    /// s01 3.9: rain without the owner's threshold makes no mud, and the road can tell that it is undecided.
    #[test]
    fn a_road_in_the_rain_knows_that_its_mud_is_undecided() {
        let mut or = oracles(false);
        or.roads = Some(Arc::new(roads()));
        let (st, ids) = world(74, &or);
        let (me, now) = (ids[2], st.now);
        let minutes = |or: &WorldOracles| {
            or.road_minutes(&st, me, STREET, MARKET, now)
                .expect("a road")
        };
        assert!(
            or.road_ground_gaps(&st, me, now).is_empty(),
            "no weather, no rain"
        );
        or.weather = weather(10.0, 0.0);
        assert!(
            or.road_ground_gaps(&st, me, now).is_empty(),
            "no rain, nothing undecided"
        );
        let dry = minutes(&or);
        or.weather = Some(Arc::new(Still(WeatherSample {
            air_c: 10.0,
            rh: 0.9,
            wind_m_s: 1.0,
            cloud: 1.0,
            precip_mm_h: 4.0,
            snow_mm_h: 0.0,
            fog: false,
        })));
        assert_eq!(
            or.road_ground_gaps(&st, me, now),
            [(crate::sky::MUD_GAP, ROAD_MUD_ABOUT)]
        );
        close(Some(minutes(&or)), dry);
        or.cfg.mud_rain_mm = Some(5.0);
        assert!(
            or.road_ground_gaps(&st, me, now).is_empty(),
            "12 mm in the window: decided"
        );
        assert!(minutes(&or) > dry, "mud is slower than dry earth");
    }

    /// Dry frost before the instant, warm rain from it on.
    struct ThawFrom(Instant);
    impl WeatherOracle for ThawFrom {
        fn at(&self, _lat: f64, _lon: f64, at: Instant) -> Option<WeatherSample> {
            let (air_c, precip_mm_h) = if at >= self.0 {
                (10.0, 4.0)
            } else {
                (-10.0, 0.0)
            };
            Some(WeatherSample {
                air_c,
                rh: 0.9,
                wind_m_s: 1.0,
                cloud: 1.0,
                precip_mm_h,
                snow_mm_h: 0.0,
                fog: false,
            })
        }
    }

    /// s09 3.16: dry frost does not melt the snow that fell before the weather window. The road takes
    /// the minutes of dry earth and can tell that its snow is undecided, whatever the mud threshold.
    #[test]
    fn a_road_in_dry_frost_knows_that_its_snow_is_undecided() {
        let mut or = oracles(false);
        or.roads = Some(Arc::new(roads()));
        let (st, ids) = world(77, &or);
        let (me, now) = (ids[2], st.now);
        let minutes = |or: &WorldOracles| {
            or.road_minutes(&st, me, STREET, MARKET, now)
                .expect("a road")
        };
        let (mud, snow) = (
            (crate::sky::MUD_GAP, ROAD_MUD_ABOUT),
            (crate::sky::SNOW_GAP, ROAD_SNOW_ABOUT),
        );
        or.weather = weather(10.0, 0.0);
        let dry = minutes(&or);
        assert!(
            or.road_ground_gaps(&st, me, now).is_empty(),
            "a warm window without snow"
        );
        for threshold in [None, Some(5.0)] {
            or.cfg.mud_rain_mm = threshold;
            or.weather = weather(-10.0, 0.0);
            assert_eq!(
                or.road_ground_gaps(&st, me, now),
                [snow],
                "threshold {threshold:?}"
            );
            close(Some(minutes(&or)), dry);
            or.weather = weather(-10.0, 2.0);
            assert!(
                or.road_ground_gaps(&st, me, now).is_empty(),
                "the window shows the snow"
            );
        }
        or.cfg.mud_rain_mm = None;
        or.weather = Some(Arc::new(ThawFrom(now)));
        assert_eq!(
            or.road_ground_gaps(&st, me, now),
            [mud, snow],
            "rain after frost leaves both undecided"
        );
    }

    /// Dry frost before the instant, snowfall from it on.
    struct SnowFrom(Instant);
    impl WeatherOracle for SnowFrom {
        fn at(&self, _lat: f64, _lon: f64, at: Instant) -> Option<WeatherSample> {
            let snow = if at >= self.0 { 2.0 } else { 0.0 };
            Some(WeatherSample {
                air_c: -10.0,
                rh: 0.6,
                wind_m_s: 1.0,
                cloud: 0.4,
                precip_mm_h: snow,
                snow_mm_h: snow,
                fog: false,
            })
        }
    }

    /// A flight takes the road of the minute it starts, not of the world clock.
    #[test]
    fn a_flight_reads_the_weather_of_its_own_minute() {
        let mut or = oracles(false);
        let (mut st, ids) = world(75, &or);
        let (me, now) = (ids[2], st.now);
        let later = |min: i64| now.saturating_add(we_core::time::Span::minutes(min));
        or.roads = Some(Arc::new(roads()));
        or.weather = Some(Arc::new(SnowFrom(later(300))));
        st.people.get_mut(me).expect("me").ext.home = Some(ROOM);
        let to = Effect::Move {
            who: ActorId::Person(me),
            to: Location {
                place: MARKET,
                pos: None,
            },
        };
        crate::effects::apply_effects(&mut st, &or, &[to], None, now).expect("move");
        let [dry, snow] =
            [now, later(600)].map(|at| crate::agents::road_between(&st, &or, me, MARKET, ROOM, at));
        assert!(dry > 0 && snow > dry, "snow {snow} vs dry {dry}");
        let flee = crate::tests::req(me, crate::action::FLEE);
        let (out, _) = crate::action::run(
            &mut st,
            &or,
            &mut crate::action::NoExecutor,
            &flee,
            Some(later(600)),
        );
        assert!(out.done, "{out:?}");
        assert_eq!(out.cost.minutes, snow);
    }

    /// A lame leg and a road nobody knows are two answers.
    #[test]
    fn a_road_time_tells_the_lame_from_the_unknown_road() {
        let mut or = oracles(false);
        let (mut st, ids) = world(76, &or);
        let (me, now) = (ids[2], st.now);
        assert_eq!(
            or.road_time(&st, me, STREET, MARKET, now),
            RoadTime::Unknown,
            "no roads known"
        );
        or.roads = Some(Arc::new(roads()));
        let minutes = or
            .road_minutes(&st, me, STREET, MARKET, now)
            .expect("a road");
        assert_eq!(
            or.road_time(&st, me, STREET, MARKET, now),
            RoadTime::Minutes(minutes)
        );
        assert_eq!(
            or.road_time(&st, me, STREET, FAR, now),
            RoadTime::Unknown,
            "no route"
        );
        let leg = we_body::types::Wound::new(
            we_core::id::WoundId(1),
            we_core::scale::BodyPart::LeftLeg,
            we_contracts::scales::WoundKind::Cut,
            5,
            0.0,
            now,
        );
        st.people
            .get_mut(me)
            .and_then(|p| p.body.as_mut())
            .expect("body")
            .wounds
            .push(leg);
        assert_eq!(
            or.road_time(&st, me, STREET, MARKET, now),
            RoadTime::CannotWalk
        );
        assert_eq!(
            or.road_time(&st, me, STREET, FAR, now),
            RoadTime::Unknown,
            "no route for anybody"
        );
        st.people.get_mut(me).expect("me").body = None;
        assert_eq!(
            or.road_time(&st, me, STREET, MARKET, now),
            RoadTime::Unknown,
            "no body, no known speed"
        );
    }

    /// The generated towns link a shop, and the stairs of a house, to the street before it by 0 m
    /// (we-space `build_places`): a step takes a minute, and who cannot walk does not make it.
    #[test]
    fn a_step_over_a_threshold_of_no_length_needs_a_walker_too() {
        const SHOP: PlaceId = PlaceId(6);
        let mut r = roads();
        let g = r.graphs.get_mut(&site_a()).expect("graph");
        g.places.push(spot(SHOP, PlaceKind::Shop, Light::Indoor));
        g.links.push(Link {
            a: STREET,
            b: SHOP,
            kind: LinkKind::Door,
            length_m: Some(0.0),
            door_id: None,
        });
        let go = |a: PlaceId, b: PlaceId, outdoors_ms: f64, indoors_ms: f64| {
            r.road_minutes(
                site_a(),
                a,
                b,
                &WalkPace {
                    outdoors_ms,
                    indoors_ms,
                },
            )
        };
        for (a, b) in [(STREET, SHOP), (SHOP, STREET)] {
            assert_eq!(go(a, b, 1.0, 1.0), Some(1.0));
            assert_eq!(go(a, b, 0.0, 0.0), None, "{a:?} -> {b:?}");
            assert_eq!(
                go(a, b, 0.0, 1.0),
                None,
                "{a:?} -> {b:?}: the threshold lies outside"
            );
        }

        let mut or = oracles(false);
        let (mut st, ids) = world(78, &or);
        let (me, now) = (ids[2], st.now);
        or.roads = Some(Arc::new(r));
        assert_eq!(
            or.road_time(&st, me, STREET, SHOP, now),
            RoadTime::Minutes(1.0)
        );
        assert!(
            crate::agents::road_outside(&st, &or, me, STREET, SHOP),
            "the street is open ground"
        );
        let leg = we_body::types::Wound::new(
            we_core::id::WoundId(1),
            we_core::scale::BodyPart::LeftLeg,
            we_contracts::scales::WoundKind::Cut,
            5,
            0.0,
            now,
        );
        st.people
            .get_mut(me)
            .and_then(|p| p.body.as_mut())
            .expect("body")
            .wounds
            .push(leg);
        for (a, b) in [(STREET, SHOP), (SHOP, STREET)] {
            assert_eq!(
                or.road_time(&st, me, a, b, now),
                RoadTime::CannotWalk,
                "{a:?} -> {b:?}"
            );
        }
    }

    /// The commute is walked in the weather of the minute the person sets out, not in that of the world
    /// clock, which depends on how an advance is cut into calls.
    #[test]
    fn a_commute_reads_the_weather_of_its_own_minute() {
        let mut or = oracles(false);
        let (mut st, ids) = world(72, &or);
        let (me, now) = (ids[2], st.now);
        let later = |min: i64| now.saturating_add(we_core::time::Span::minutes(min));
        or.roads = Some(Arc::new(roads()));
        or.weather = Some(Arc::new(SnowFrom(later(300))));
        st.people
            .get_mut(me)
            .and_then(|p| p.econ.job.as_mut())
            .expect("a postman has a job")
            .place = Some(MARKET);
        let to = Effect::Move {
            who: ActorId::Person(me),
            to: Location {
                place: ROOM,
                pos: None,
            },
        };
        crate::effects::apply_effects(&mut st, &or, &[to], None, now).expect("move");
        let lead = |st: &WorldState, at: Instant| {
            crate::agents::role_road_minutes(st, &or, me, Role::Work, at)
        };
        let (dry, snow) = (lead(&st, now), lead(&st, later(600)));
        assert!(dry > 0 && snow > dry, "snow {snow} vs dry {dry}");
        st.now = later(600);
        assert_eq!(
            (lead(&st, now), lead(&st, later(600))),
            (dry, snow),
            "the world clock changes nothing"
        );
    }
}

#[cfg(test)]
mod graph_tests {
    use super::*;
    use we_contracts::scales::{Light, LinkKind, PlaceKind, PlaceMedium};
    use we_contracts::space::{Link, Place, PlaceGraph};
    use we_core::id::{CellId, PersonId, PlaceId, SiteId, WorldSeed};

    /// Every key of the written config is there, the undecided ones as null: `we config` prints this form
    /// (ARCHITECTURE 10.3), and a key left out of it is one the owner cannot find.
    #[test]
    fn the_written_config_names_the_undecided_keys() {
        let v = serde_json::to_value(SimConfig::default()).unwrap();
        assert_eq!(
            v["hazards"],
            serde_json::json!({ "grain_demand_elasticity": null })
        );
        assert!(
            v.get("rumor").is_none(),
            "the default rumour numbers are left out"
        );
        for key in ["fine_permille", "death_penalty", "mud_rain_mm"] {
            assert_eq!(v.get(key), Some(&serde_json::Value::Null), "{key}");
        }
        assert_eq!(
            serde_json::from_value::<SimConfig>(v).unwrap(),
            SimConfig::default()
        );
        // A config written before the key existed still loads.
        assert_eq!(
            serde_json::from_str::<SimConfig>("{}").unwrap(),
            SimConfig::default()
        );
    }

    const SITE: SiteId = SiteId {
        cell: CellId(1),
        nth: 0,
    };
    const WHO: PersonId = PersonId(1);

    fn place(id: PlaceId, kind: PlaceKind, light: Light) -> Place {
        Place {
            id,
            key: format!("p{}", id.0),
            kind,
            name: None,
            capacity: None,
            light,
            medium: PlaceMedium::Land,
            cell: None,
            hide_spots: None,
            cover: None,
            area_m2: None,
            parent: None,
            address: None,
            tags: vec![],
            sky_light: None,
            biome: None,
            sight_path_m: None,
        }
    }

    fn link(a: PlaceId, b: PlaceId, kind: LinkKind, length_m: Option<f64>) -> Link {
        Link {
            a,
            b,
            kind,
            length_m,
            door_id: None,
        }
    }

    fn roads(places: Vec<Place>, links: Vec<Link>) -> GraphRoads {
        let g = PlaceGraph {
            seed: WorldSeed(1),
            settlement: SITE,
            places,
            links,
            doors: vec![],
            home: None,
            work: None,
        };
        GraphRoads {
            graphs: [(SITE, g)].into(),
            opts: we_space::graph::PathOpts::default(),
        }
    }

    /// The address of a dwelling comes from the graph of its own site; what has none gives None.
    #[test]
    fn a_dwelling_gives_its_address() {
        let (home, street) = (PlaceId(3), PlaceId(1));
        let mut dwelling = place(home, PlaceKind::Room, Light::Indoor);
        let address = Address {
            street: 1,
            house: 2,
            flat: Some(3),
        };
        dwelling.address = Some(address);
        let r = roads(
            vec![dwelling, place(street, PlaceKind::Street, Light::Outdoor)],
            vec![],
        );
        assert_eq!(r.address_of(SITE, home), Some(address));
        assert_eq!(
            r.address_of(SITE, street),
            None,
            "a place without an address"
        );
        assert_eq!(r.address_of(SITE, PlaceId(77)), None, "an unknown place");
        assert_eq!(
            r.address_of(
                SiteId {
                    cell: CellId(2),
                    nth: 0
                },
                home
            ),
            None,
            "an unknown site"
        );
    }

    /// spec-mind-perc:F4: on the layout of we-world `site_graph` (street 10 m from the home, market 60 m
    /// down the street) both walks take the least travel time of one minute. The street is the nearer
    /// one, also when the market has the lower id.
    #[test]
    fn f4_the_street_at_the_door_is_nearer_than_the_market() {
        for (market, street) in [(PlaceId(1), PlaceId(2)), (PlaceId(2), PlaceId(1))] {
            let home = PlaceId(3);
            let r = roads(
                vec![
                    place(street, PlaceKind::Street, Light::Outdoor),
                    place(market, PlaceKind::Market, Light::Outdoor),
                    place(home, PlaceKind::Room, Light::Indoor),
                ],
                vec![
                    link(street, market, LinkKind::Street, Some(60.0)),
                    link(street, home, LinkKind::Door, Some(10.0)),
                ],
            );
            let pace = WalkPace {
                outdoors_ms: 1.4,
                indoors_ms: 1.4,
            };
            assert_eq!(
                r.road_minutes(SITE, home, street, &pace),
                r.road_minutes(SITE, home, market, &pace),
                "the travel times tie"
            );
            assert_eq!(r.nearest_outdoor(WHO, SITE, home), Some(street));
        }
    }

    /// The whole way counts, not the first link; an unknown length is estimated, not free; of places
    /// equally far the lowest id is taken, also behind a link of 0 m.
    #[test]
    fn f4_the_nearest_outdoor_place_is_by_the_whole_way() {
        let (home, hall) = (PlaceId(9), PlaceId(8));
        let (a, b, c) = (PlaceId(3), PlaceId(2), PlaceId(1));
        let rooms = || {
            vec![
                place(home, PlaceKind::Room, Light::Indoor),
                place(hall, PlaceKind::Room, Light::Indoor),
                place(a, PlaceKind::Street, Light::Outdoor),
                place(b, PlaceKind::Street, Light::Outdoor),
                place(c, PlaceKind::Street, Light::Outdoor),
            ]
        };
        let near = |links: Vec<Link>| roads(rooms(), links).nearest_outdoor(WHO, SITE, home);
        let door = |x: PlaceId, y: PlaceId, m: f64| link(x, y, LinkKind::Door, Some(m));
        assert_eq!(
            near(vec![
                door(home, hall, 5.0),
                door(hall, a, 5.0),
                door(home, b, 12.0)
            ]),
            Some(a),
            "10 m through the hall, 12 m straight"
        );
        assert_eq!(
            near(vec![
                door(home, hall, 5.0),
                door(hall, a, 9.0),
                door(home, b, 12.0)
            ]),
            Some(b),
            "14 m through the hall, 12 m straight"
        );
        assert_eq!(
            near(vec![
                door(home, a, 20.0),
                link(home, b, LinkKind::Street, None)
            ]),
            Some(a),
            "an unknown length is not 0 m"
        );
        assert_eq!(
            near(vec![door(home, a, 10.0), door(home, b, 10.0)]),
            Some(b),
            "equally far"
        );
        assert_eq!(
            near(vec![
                door(home, a, 10.0),
                door(home, b, 10.0),
                door(a, c, 0.0)
            ]),
            Some(c),
            "equally far behind a link of 0 m"
        );
        assert_eq!(near(vec![door(home, hall, 5.0)]), None, "no way out");
    }
}
