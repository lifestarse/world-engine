//! \[NEW\] Where people of a species can settle: `lived_days`, the livability test of genesis, asked of the worst spells
//! of a point and not of one year of its weather. The map asks it of every cell, so an answer holds for all points with
//! the same spell, rounded to the harsh side. A fire helps as far as the ground of the place grows wood for it.
use super::lived_days;
use crate::fires;
use crate::life::PersonKind;
use crate::oracles::{SimConfig, WeatherOracle, WeatherSample, WorldOracles};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use we_contracts::env::PlacePhysics;
use we_contracts::genesis::TechTier;
use we_contracts::keys::SpeciesId;
use we_core::math;
use we_core::time::{Instant, Span, MINUTES_PER_YEAR};
use we_environ::hearth_house::DRY_WOOD_J_KG;
use we_sky::weather::engine::{Spell, SpellEnd, WeatherEngine, WeatherPoint};
use we_society::geo::{ClimateTest, Verdicts};

/// Days of a spell \[unverified\]: long enough for a house to take its warmth and for a body to run out of water, and one day, the
/// worst of a storm.
const SPELL_DAYS: [u32; 2] = [7, 1];
/// \[NEW\] \[A\] Land whose wood falls to one person, m2 (33 people on a km2, a country of peasants), the part of what grows there
/// that is wood he can carry home, and the heads around one hearth.
const LAND_M2: f64 = 30_000.0;
const WOOD_PART: f64 = 0.25;
const HOME_HEADS: usize = 5;
/// Classes of the part of the warmth the wood does for.
const WOOD_CLASSES: f64 = 10.0;
/// Widths of the classes of spells: K of the mean, K of the swing, humidity, m/s of wind, share of the pressure.
const MEAN_K: f64 = 1.0;
const SWING_K: f64 = 2.0;
const RH: f64 = 0.05;
const WIND_M_S: f64 = 1.0;
const PRESSURE: f64 = 0.1;

/// A spell in classes: mean, swing, humidity, wind, logarithm of the pressure.
type Class = [i32; 5];

/// \[NEW\] What the ground of a place says of the warmth people can have there.
#[derive(Clone, Debug, PartialEq)]
pub struct Land {
    /// What grows, g of dry matter for a m2 and year.
    pub npp_g_m2_y: f64,
    /// Mean air of the twelfths of the year, C.
    pub t_month_c: [f64; 12],
    /// The country a house is built for there.
    pub climate: we_environ::dwelling::DwellingClimate,
}

/// \[NEW\] The part of the wood a house of the kind wants over the year there, after the wood for its meals, that grows on
/// the land of its people: 1 = enough, 0 for who makes no fire.
pub fn wood_share(kind: &PersonKind, air: &PlacePhysics, land: &Land) -> f64 {
    use we_environ::stock::{cook_eff, COOK_J_PERSON_DAY};
    if !kind.fire {
        return 0.0;
    }
    let keep_c = kind.warmth().keep_c;
    // The first who settle have an open hearth.
    let Some(home) = fires::heat_of_house(
        false,
        FIRST_TECH,
        &land.climate,
        HOME_HEADS,
        None,
        air,
        keep_c,
    ) else {
        return 0.0;
    };
    let year_days = MINUTES_PER_YEAR as f64 / we_body::needs::EARTH_DAY_MIN;
    let month_s = year_days * 86_400.0 / 12.0;
    let heat_j: f64 = (land.t_month_c.iter())
        .map(|t| home.loss_w_k * (keep_c - t).max(0.0) * month_s)
        .sum();
    let heads = HOME_HEADS as f64;
    let grows_kg = land.npp_g_m2_y.max(0.0) / 1000.0 * WOOD_PART * LAND_M2 * heads;
    let meals_kg = heads * year_days * COOK_J_PERSON_DAY / (cook_eff(home.hearth) * DRY_WOOD_J_KG);
    let gives_j = (grows_kg - meals_kg).max(0.0) * DRY_WOOD_J_KG * home.share;
    if heat_j > gives_j {
        gives_j / heat_j
    } else {
        1.0
    }
}
/// The tools of who comes to a new country.
const FIRST_TECH: TechTier = TechTier::Iron;

/// The livability test of the map.
pub struct Livable {
    weather: Arc<WeatherEngine>,
    /// Gravity and air of the planet at the sea.
    air: PlacePhysics,
    cfg: SimConfig,
    day: Span,
    /// The bodies of each species and the years its children take to grow up.
    kinds: BTreeMap<SpeciesId, (PersonKind, f64)>,
    land: Box<LandAt>,
    known: Mutex<BTreeMap<Known, Vec<([i32; 2], bool)>>>,
}

/// The spells whose verdicts tell of each other: the species, the days, the end (hot = true) and the swing, wind and pressure of
/// the class. Two numbers tell them apart, each harsher the greater it is: warmth and damp, or cold and want of wood.
type Known = (SpeciesId, u32, bool, [i32; 3]);

/// The land at a latitude and a longitude.
type LandAt = dyn Fn(f64, f64) -> Land + Send + Sync;

impl std::fmt::Debug for Livable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Livable")
            .field("kinds", &self.kinds)
            .finish()
    }
}

impl Livable {
    /// `air` = gravity and air at the sea; `kinds` = the bodies of each species in that air with its age of maturity, years.
    pub fn new(
        weather: Arc<WeatherEngine>,
        air: PlacePhysics,
        cfg: SimConfig,
        day: Span,
        kinds: BTreeMap<SpeciesId, (PersonKind, f64)>,
        land: Box<LandAt>,
    ) -> Livable {
        Livable {
            weather,
            air,
            cfg,
            day,
            kinds,
            land,
            known: Mutex::default(),
        }
    }

    /// Do an adult and a child of the species, housed and fed, live through so many days of this class with wood for so many
    /// tenths of the warmth they want?
    fn bears(
        &self,
        species: SpeciesId,
        kind: &PersonKind,
        end: SpellEnd,
        days: u32,
        wood: i32,
        class: Class,
    ) -> Option<bool> {
        let hot = end == SpellEnd::Hot;
        let key = (species, days, hot, [class[1], class[3], class[4]]);
        let harsh = if hot {
            [class[0], class[2]]
        } else {
            [-class[0], -wood]
        };
        let known = || self.known.lock().unwrap_or_else(|e| e.into_inner());
        let over = |a: &[i32; 2], b: &[i32; 2]| a[0] >= b[0] && a[1] >= b[1];
        // Who bears the harsher bears this; whom the milder kills, this kills.
        let told = known().get(&key).and_then(|rows| {
            let row = (rows.iter()).find(|(h, bears)| {
                if *bears {
                    over(h, &harsh)
                } else {
                    over(&harsh, h)
                }
            });
            row.map(|(_, bears)| *bears)
        });
        if told.is_some() {
            return told;
        }
        let air = SpellAir {
            mean_c: f64::from(class[0]) * MEAN_K,
            swing_k: f64::from(class[1]) * SWING_K,
            rh: (f64::from(class[2]) * RH).clamp(0.0, 1.0),
            wind_m_s: f64::from(class[3]) * WIND_M_S,
            day: self.day,
        };
        let mut or = WorldOracles::bare();
        or.bare.physics = self
            .air
            .at_pressure(math::exp(f64::from(class[4]) * PRESSURE));
        or.cfg = self.cfg.clone();
        or.weather = Some(Arc::new(air));
        let share = f64::from(wood) / WOOD_CLASSES;
        let lived = lived_days(&or, kind, 0.0, 0.0, self.day, Instant::ZERO, days, share)?;
        let bears = lived >= days;
        known().entry(key).or_default().push((harsh, bears));
        Some(bears)
    }
}

/// The class of a spell, each value rounded to its harsh side.
fn class_of(s: &Spell, end: SpellEnd) -> Class {
    let mean = s.mean_c / MEAN_K;
    let (mean, rh, wind) = match end {
        SpellEnd::Hot => (
            mean.ceil(),
            (s.rh / RH).ceil(),
            (s.wind_m_s / WIND_M_S).floor(),
        ),
        SpellEnd::Cold => (
            mean.floor(),
            // The little water of cold air is all the same to a body.
            0.0,
            (s.wind_m_s / WIND_M_S).ceil(),
        ),
    };
    let bar = (s.pressure_hpa / 1000.0).max(1e-6);
    [
        mean as i32,
        (s.swing_k / SWING_K).ceil() as i32,
        rh as i32,
        wind as i32,
        (math::ln(bar) / PRESSURE).round() as i32,
    ]
}

impl ClimateTest for Livable {
    fn lives(&self, species: SpeciesId, lat: f64, lon: f64) -> Option<bool> {
        let (kind, grown_y) = self.kinds.get(&species)?;
        let wood = || {
            let share = wood_share(kind, &self.air, &(self.land)(lat, lon));
            (share * WOOD_CLASSES).floor() as i32
        };
        // A child born there has to live to have children.
        let bears = |end, wood| {
            for days in SPELL_DAYS {
                let at = WeatherPoint::new(lat, lon);
                let spell = (self.weather.spell(at, end, f64::from(days), *grown_y)).ok()?;
                if !self.bears(species, kind, end, days, wood, class_of(&spell, end))? {
                    return Some(false);
                }
            }
            Some(true)
        };
        // The heat asks for no wood.
        Some(bears(SpellEnd::Hot, 0)? && bears(SpellEnd::Cold, wood())?)
    }

    fn told(&self) -> Verdicts {
        let known = self.known.lock().unwrap_or_else(|e| e.into_inner());
        known.iter().map(|(k, rows)| (*k, rows.clone())).collect()
    }

    /// The first row that tells of a spell counts, so the rows keep their order.
    fn recall(&self, verdicts: Verdicts) {
        let mut known = self.known.lock().unwrap_or_else(|e| e.into_inner());
        for (key, rows) in verdicts {
            let here = known.entry(key).or_default();
            for row in rows {
                if !here.contains(&row) {
                    here.push(row);
                }
            }
        }
    }
}

/// The weather of a spell: the same day over and over, the water in the air constant.
struct SpellAir {
    mean_c: f64,
    swing_k: f64,
    /// At the mean of the day.
    rh: f64,
    wind_m_s: f64,
    day: Span,
}

impl WeatherOracle for SpellAir {
    fn at(&self, _lat: f64, _lon: f64, at: Instant) -> Option<WeatherSample> {
        let day_ms = self.day.as_ms().max(1);
        let turn = at.since(Instant::ZERO).as_ms().rem_euclid(day_ms) as f64 / day_ms as f64;
        let air_c = self.mean_c + self.swing_k * math::cos(math::TAU * (turn - 0.625));
        let vapour = self.rh * we_body::thermal::p_sat_kpa(self.mean_c);
        Some(WeatherSample {
            air_c,
            rh: (vapour / we_body::thermal::p_sat_kpa(air_c).max(1e-9)).clamp(0.0, 1.0),
            wind_m_s: self.wind_m_s,
            cloud: 0.0,
            precip_mm_h: 0.0,
            snow_mm_h: 0.0,
            fog: false,
        })
    }
}
