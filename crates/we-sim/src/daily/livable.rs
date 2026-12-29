//! \[NEW\] Where people of a species can settle: `lived_days`, the livability test of genesis, asked of the worst spells
//! of a point and not of one year of its weather. The map asks it of every cell, so an answer holds for all points with
//! the same spell, rounded to the harsh side.
use super::lived_days;
use crate::life::PersonKind;
use crate::oracles::{SimConfig, WeatherOracle, WeatherSample, WorldOracles};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use we_contracts::env::PlacePhysics;
use we_contracts::keys::SpeciesId;
use we_core::math;
use we_core::time::{Instant, Span};
use we_sky::weather::engine::{Spell, SpellEnd, WeatherEngine, WeatherPoint};
use we_society::geo::ClimateTest;

/// Days of a spell \[unverified\]: long enough for a house to take its warmth and for a body to run out of water.
const SPELL_DAYS: u32 = 7;
/// Widths of the classes of spells: K of the mean, K of the swing, humidity, m/s of wind, share of the pressure.
const MEAN_K: f64 = 1.0;
const SWING_K: f64 = 2.0;
const RH: f64 = 0.05;
const WIND_M_S: f64 = 1.0;
const PRESSURE: f64 = 0.1;

/// A spell in classes: mean, swing, humidity, wind, logarithm of the pressure.
type Class = [i32; 5];

/// The livability test of the map.
pub struct Livable {
    weather: Arc<WeatherEngine>,
    /// Gravity and air of the planet at the sea.
    air: PlacePhysics,
    cfg: SimConfig,
    day: Span,
    /// The bodies of each species and the years its children take to grow up.
    kinds: BTreeMap<SpeciesId, (PersonKind, f64)>,
    known: Mutex<BTreeMap<(SpeciesId, Class), bool>>,
}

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
    ) -> Livable {
        Livable {
            weather,
            air,
            cfg,
            day,
            kinds,
            known: Mutex::default(),
        }
    }

    /// Do an adult and a child of the species, housed and fed, live through a spell of this class?
    fn bears(&self, species: SpeciesId, kind: &PersonKind, class: Class) -> Option<bool> {
        let key = (species, class);
        let known = || self.known.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(v) = known().get(&key) {
            return Some(*v);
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
        let days = lived_days(&or, kind, 0.0, 0.0, self.day, Instant::ZERO, SPELL_DAYS)?;
        let bears = days >= SPELL_DAYS;
        known().insert(key, bears);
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
            (s.rh / RH).floor(),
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
        // A child born there has to live to have children.
        let bears = |end| {
            let at = WeatherPoint::new(lat, lon);
            let s = self
                .weather
                .spell(at, end, f64::from(SPELL_DAYS), *grown_y)
                .ok()?;
            self.bears(species, kind, class_of(&s, end))
        };
        // A hearth keeps the cold off, given wood; whether there is wood is no question of the climate.
        Some(bears(SpellEnd::Hot)? && (kind.fire || bears(SpellEnd::Cold)?))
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
