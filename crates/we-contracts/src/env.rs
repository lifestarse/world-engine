//! Environment at a point (s01 3.9). Engine-only numbers; agents receive bands and keys, never these.

use crate::error::ContractError;
use crate::keys::*;
use crate::scales::*;
use crate::validate::{Errs, Record};
use serde::{Deserialize, Serialize};
use we_core::units::{Compass, R_GAS, ZERO_CELSIUS_K};

/// Molar mass of O2, kg/mol (a material constant).
const O2_KG_MOL: f64 = 0.031_998_8;
/// Pa in one bar.
const PA_PER_BAR: f64 = 1.0e5;

/// The air and the gravity of one place: what every formula of motion, heat and fire takes from the planet.
/// It has no default: a world with a planet reads it from the planet, a bare one from `config::BarePlace`.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlacePhysics {
    /// Gravity, m/s2.
    pub gravity_ms2: f64,
    /// Air pressure at the place, bar (0 = no air).
    pub pressure_bar: f64,
    /// Partial pressure of oxygen at the place, bar.
    pub o2_bar: f64,
    /// Specific gas constant of the dry air, J/(kg K).
    pub r_dry: f64,
    /// Heat capacity of the air at constant pressure, J/(kg K).
    pub cp_j_kg_k: f64,
}

impl PlacePhysics {
    /// Air density p / (r_dry T), kg/m3.
    pub fn density(&self, air_c: f64) -> f64 {
        self.pressure_bar * PA_PER_BAR / (self.r_dry * (air_c + ZERO_CELSIUS_K))
    }
    /// Volumetric heat capacity of the air, J/(m3 K).
    pub fn rho_cp(&self, air_c: f64) -> f64 {
        self.density(air_c) * self.cp_j_kg_k
    }
    /// Mass share of oxygen in the air: the mole share times M(O2) / M(air), M(air) = R / r_dry. 0 without air.
    pub fn o2_mass_fraction(&self) -> f64 {
        if self.pressure_bar > 0.0 {
            (self.o2_bar / self.pressure_bar * O2_KG_MOL * self.r_dry / R_GAS).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }
    /// Volume percent of oxygen; None without air.
    pub fn o2_pct(&self) -> Option<f64> {
        (self.pressure_bar > 0.0).then(|| 100.0 * self.o2_bar / self.pressure_bar)
    }
    /// The same air at another pressure (another height or weather): the oxygen keeps its share.
    pub fn at_pressure(&self, pressure_bar: f64) -> PlacePhysics {
        let share = if self.pressure_bar > 0.0 {
            self.o2_bar / self.pressure_bar
        } else {
            0.0
        };
        PlacePhysics {
            pressure_bar,
            o2_bar: share * pressure_bar,
            ..*self
        }
    }
}

impl Record for PlacePhysics {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.positive("place.gravity_ms2", self.gravity_ms2);
        e.nonneg("place.pressure_bar", self.pressure_bar);
        e.nonneg("place.o2_bar", self.o2_bar);
        e.rule(
            self.o2_bar > self.pressure_bar,
            "place.o2_bar",
            "partial pressure above total",
        );
        e.positive("place.r_dry", self.r_dry);
        e.positive("place.cp_j_kg_k", self.cp_j_kg_k);
        e.finish()
    }
}

/// Heights of body landmarks as a share of standing height. Source: Drillis R., Contini R. (1966) Body
/// segment parameters, NYU TR 1166.03 (used by Winter, Biomechanics of Human Movement).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct BodyFractions {
    pub ankle: f64,
    pub knee: f64,
    pub hip: f64,
    pub chest: f64,
    pub shoulder: f64,
}

/// Drillis and Contini 1966.
pub const BODY_FRACTIONS: BodyFractions = BodyFractions {
    ankle: 0.039,
    knee: 0.285,
    hip: 0.530,
    chest: 0.720,
    shoulder: 0.818,
};

/// Default share of standing height from which a person swims (config body.swim_depth_frac).
pub const SWIM_DEPTH_FRAC: f64 = 0.75;

/// What a hazard does to open ground once, at the minute it strikes.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GroundHarm {
    /// A fire front (or a pyroclastic flow) went over it.
    Burnt,
    /// Water stands on it for one flood day.
    Flooded { depth_m: f64 },
    /// A slide or an avalanche lies on it.
    Buried,
}

/// Depth (m) x speed (m/s) of water, for a body of SWEPT_REF_MASS_KG, above which it takes the feet away (s13 ford hv_swept).
pub const HV_SWEPT: f64 = 1.2;
/// The mass `HV_SWEPT` holds for, kg.
pub const SWEPT_REF_MASS_KG: f64 = 70.0;
/// The feet hold: below the swim depth, and the current does not sweep him away.
pub fn feet_hold(depth_m: f64, flow_ms: f64, height_m: f64, mass_kg: f64, swim_frac: f64) -> bool {
    depth_m < swim_frac * height_m
        && mass_kg > 0.0
        && depth_m * flow_ms * (SWEPT_REF_MASS_KG / mass_kg) <= HV_SWEPT
}

/// \[NEW\] Wade level of a person of standing height 'height_m' in water of depth 'depth_m'
/// (s01 3.9, s01 8.12): depth <= 0 Dry; >= swim_frac*h Swim (tested first, so a configured
/// swim_frac below a landmark is honoured); else < knee Ankle; < hip Knee; < chest Waist; else Chest.
/// None for non-finite or non-positive height. [unverified against the space spec]
pub fn wade_level(depth_m: f64, height_m: f64, swim_frac: f64) -> Option<WadeLevel> {
    if !(height_m.is_finite() && height_m > 0.0 && depth_m.is_finite() && swim_frac.is_finite()) {
        return None;
    }
    let f = BODY_FRACTIONS;
    let h = height_m;
    Some(if depth_m <= 0.0 {
        WadeLevel::Dry
    } else if depth_m >= swim_frac * h {
        WadeLevel::Swim
    } else if depth_m < f.knee * h {
        WadeLevel::Ankle
    } else if depth_m < f.hip * h {
        WadeLevel::Knee
    } else if depth_m < f.chest * h {
        WadeLevel::Waist
    } else {
        WadeLevel::Chest
    })
}

/// Water at a point.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WaterAt {
    pub depth_m: f64,
    pub flow_ms: f64,
    /// Where the water flows TO. None with a positive `flow_ms` = unknown, never assumed: who needs the
    /// direction reports a gap.
    pub flow_to: Option<Compass>,
    pub temp_c: Option<f64>,
    /// Why temp_c is missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temp_gap: Option<crate::actions::CodeKey>,
    /// Hours of weather history a window gap needs in all (s09 3.16: ceil(3 rho c h / (K_min 3600)));
    /// None when there is no window gap.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temp_hours_needed: Option<u32>,
    pub bottom: PropKey,
    pub kind: PropKey,
    pub wade: WadeLevel,
    /// Area-weighted mean lake depth > 0; None = unknown or not a lake (never guessed).
    pub lake_depth_m: Option<f64>,
    /// Weather history covers >= 3 tau of the water body.
    pub temp_window_full: bool,
}

/// Ground at a point.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroundAt {
    pub footing: Footing,
    pub slope_deg: f64,
    pub surface: Surface,
    /// Snow water equivalent, mm.
    pub snow_we_mm: f64,
}

/// A cover object near a point (wall, tree, cart).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoverObj {
    pub kind: PropKey,
    pub height_m: f64,
    pub dist_m: f64,
    pub bearing: Compass,
}

/// A heat source near a point (fire, stove).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeatSource {
    pub kind: PropKey,
    pub power_w: f64,
    pub dist_m: f64,
    /// Absorbed by a body here.
    pub heat_w: f64,
    pub lux: f64,
}

/// Smoke at a point.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SmokeAt {
    /// Mass concentration, g/m3.
    pub g_m3: f64,
    /// Carbon monoxide, ppm (None = unknown).
    pub co_ppm: Option<f64>,
}

/// Environment at a point.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnvPoint {
    pub air_c: f64,
    pub wind_ms: f64,
    /// Where the wind blows FROM.
    pub wind_from: Compass,
    pub rain_mm: f64,
    pub snow_mm: f64,
    pub lux: f64,
    pub is_day: bool,
    pub water: Option<WaterAt>,
    pub ground: GroundAt,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cover: Vec<CoverObj>,
    pub indoors: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub heat_sources: Vec<HeatSource>,
    pub gust_ms: f64,
    /// 0..1.
    pub cloud: f64,
    pub fog: bool,
    /// Relative humidity 0..1 (a share, not percent); None = unknown.
    pub humidity: Option<f64>,
    pub feels_like_c: Option<f64>,
    pub sun_elev_deg: Option<f64>,
    pub smoke: Option<SmokeAt>,
}

/// The only part of the environment physics checks understand.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CheckEnv {
    pub lux: f64,
    pub footing: Footing,
}

impl EnvPoint {
    pub fn check_env(&self) -> CheckEnv {
        CheckEnv {
            lux: self.lux,
            footing: self.ground.footing,
        }
    }
    /// \[NEW\] The body-step environment of this point: humidity, water and radiant heat carried over,
    /// nothing invented. 'skin_area_m2' is the body's surface area (Clothing.area_m2, or the body
    /// model's own estimate): HeatSource.heat_w is total watts absorbed by a body, BodyEnv.heat_w_m2
    /// is per m2 of body surface (s01 3.7), so the summed watts are divided by it. With heat sources
    /// present but no valid area, heat_w_m2 stays None (a gap) rather than a guessed figure. Light,
    /// ground slope and surface are carried over too (requests/we-body.md 2). Under a roof nothing falls on the body
    /// and nothing is said of it. The point does not know its
    /// gravity and air pressure: both stay None until the caller fills them from its `PlacePhysics`.
    pub fn body_env(&self, skin_area_m2: Option<f64>) -> crate::body::BodyEnv {
        let heat: f64 = we_core::math::sum_neumaier(self.heat_sources.iter().map(|h| h.heat_w));
        let area = skin_area_m2.filter(|a| a.is_finite() && *a > 0.0);
        crate::body::BodyEnv {
            air_c: Some(self.air_c),
            water_c: self.water.as_ref().and_then(|w| w.temp_c),
            wind_m_s: Some(self.wind_ms),
            rh: self.humidity,
            depth_m: Some(self.water.as_ref().map_or(0.0, |w| w.depth_m)),
            wave_m: None,
            flow_ms: self.water.as_ref().map(|w| w.flow_ms),
            flow_to: self.water.as_ref().and_then(|w| w.flow_to),
            heat_w_m2: if self.heat_sources.is_empty() {
                None
            } else {
                area.map(|a| heat / a)
            },
            water_density: None,
            water_clean: None,
            lux: Some(self.lux),
            slope_deg: Some(self.ground.slope_deg),
            surface: Some(self.ground.surface),
            gravity_ms2: None,
            pressure_hpa: None,
            o2_hpa: None,
            precip_mm_h: (!self.indoors).then(|| self.rain_mm.max(0.0) + self.snow_mm.max(0.0)),
            snow_mm_h: (!self.indoors).then(|| self.snow_mm.max(0.0)),
        }
    }
}

impl Record for EnvPoint {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.range("env.air_c", self.air_c, -100.0, 100.0);
        e.nonneg("env.wind_ms", self.wind_ms);
        e.nonneg("env.rain_mm", self.rain_mm);
        e.nonneg("env.snow_mm", self.snow_mm);
        e.nonneg("env.lux", self.lux);
        e.nonneg("env.gust_ms", self.gust_ms);
        e.share("env.cloud", self.cloud);
        e.opt_share("env.humidity", self.humidity);
        e.opt_finite("env.feels_like_c", self.feels_like_c);
        e.opt_range("env.sun_elev_deg", self.sun_elev_deg, -90.0, 90.0);
        e.range("env.ground.slope_deg", self.ground.slope_deg, 0.0, 90.0);
        e.nonneg("env.ground.snow_we_mm", self.ground.snow_we_mm);
        if let Some(w) = &self.water {
            e.nonneg("env.water.depth_m", w.depth_m);
            e.nonneg("env.water.flow_ms", w.flow_ms);
            e.opt_positive("env.water.lake_depth_m", w.lake_depth_m);
            e.rule(
                w.temp_c.is_some() && w.temp_gap.is_some(),
                "env.water.temp_gap",
                "a gap reason with a known temperature",
            );
        }
        for h in &self.heat_sources {
            e.nonneg("env.heat.dist_m", h.dist_m);
            e.nonneg("env.heat.power_w", h.power_w);
        }
        if let Some(s) = &self.smoke {
            e.nonneg("env.smoke.g_m3", s.g_m3);
            e.opt_nonneg("env.smoke.co_ppm", s.co_ppm);
        }
        e.finish()
    }
}

/// One hourly weather vapour row: 0 <= vapor_hpa <= pressure_hpa. NOT relative humidity.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WeatherVaporRow {
    pub vapor_hpa: f64,
    pub pressure_hpa: f64,
}

impl Record for WeatherVaporRow {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.nonneg("vapor_hpa", self.vapor_hpa);
        e.positive("pressure_hpa", self.pressure_hpa);
        e.rule(
            self.vapor_hpa > self.pressure_hpa,
            "vapor_hpa",
            "vapour above total pressure",
        );
        e.finish()
    }
}

/// River channel geometry from a bankfull discharge (q >= 0, bankfull, not mean annual).
pub trait ChannelGeometry {
    /// (depth_m, width_m).
    fn channel_geometry(&self, q_bankfull_m3s: f64) -> (f64, f64);
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_core::config::Validate;

    #[test]
    fn place_physics_follows_the_planet() {
        // Named reference: the sea level of the Earth at 15 C (ISA density 1.225 kg/m3); 0.2095 bar of oxygen is 22.8 % of the mass.
        let earth = crate::config::BarePlace::default().physics;
        assert!(
            (earth.density(15.0) - 1.225).abs() < 1e-3,
            "{}",
            earth.density(15.0)
        );
        assert!(
            (earth.o2_mass_fraction() - 0.2284).abs() < 1e-3,
            "{}",
            earth.o2_mass_fraction()
        );
        assert!((earth.o2_pct().unwrap() - 20.68).abs() < 0.01);
        // A thin cold CO2 air: density and heat capacity are those of that air.
        let mars = PlacePhysics {
            gravity_ms2: 3.71,
            pressure_bar: 0.006,
            o2_bar: 0.0,
            r_dry: 188.9,
            cp_j_kg_k: 770.0,
        };
        assert!((mars.density(-63.0) - 600.0 / (188.9 * 210.15)).abs() < 1e-12);
        assert!((mars.rho_cp(-63.0) - 770.0 * mars.density(-63.0)).abs() < 1e-12);
        assert_eq!((mars.o2_mass_fraction(), mars.o2_pct()), (0.0, Some(0.0)));
        // At half the pressure there is half the oxygen in the same share.
        let high = earth.at_pressure(earth.pressure_bar / 2.0);
        assert!((high.o2_bar - earth.o2_bar / 2.0).abs() < 1e-12);
        assert!((high.o2_pct().unwrap() - earth.o2_pct().unwrap()).abs() < 1e-9);
        assert_eq!(
            (high.gravity_ms2, high.r_dry, high.cp_j_kg_k),
            (earth.gravity_ms2, earth.r_dry, earth.cp_j_kg_k)
        );
        // No air.
        let moon = PlacePhysics {
            gravity_ms2: 1.62,
            pressure_bar: 0.0,
            o2_bar: 0.0,
            ..earth
        };
        assert_eq!(
            (moon.density(0.0), moon.o2_mass_fraction(), moon.o2_pct()),
            (0.0, 0.0, None)
        );
        assert_eq!(moon.at_pressure(1.0).o2_bar, 0.0);
        for p in [earth, mars, high, moon] {
            assert_eq!(
                crate::validate::parse::<PlacePhysics>(&crate::validate::to_json(&p).unwrap())
                    .unwrap(),
                p
            );
        }
        for bad in [
            PlacePhysics {
                gravity_ms2: 0.0,
                ..earth
            },
            PlacePhysics {
                pressure_bar: -1.0,
                o2_bar: -1.0,
                ..earth
            },
            PlacePhysics {
                o2_bar: 2.0,
                ..earth
            },
            PlacePhysics {
                r_dry: f64::NAN,
                ..earth
            },
            PlacePhysics {
                cp_j_kg_k: 0.0,
                ..earth
            },
        ] {
            assert!(bad.check().is_err(), "{bad:?}");
        }
        assert!(
            crate::validate::parse::<PlacePhysics>("{}").is_err(),
            "no default place"
        );
    }

    #[test]
    fn the_current_takes_the_feet() {
        let holds =
            |depth: f64, flow: f64, mass: f64| feet_hold(depth, flow, 1.7, mass, SWIM_DEPTH_FRAC);
        assert!(holds(0.0, 9.0, 70.0), "dry ground");
        assert!(
            holds(0.5, 2.4, 70.0) && !holds(0.5, 2.5, 70.0),
            "depth x speed up to HV_SWEPT"
        );
        // the light one is swept where the heavy one stands
        assert!(!holds(0.5, 1.5, 35.0) && holds(0.5, 1.5, 70.0));
        assert!(
            !holds(0.75 * 1.7, 0.0, 70.0),
            "still water of the swim depth"
        );
        assert!(!holds(0.1, 0.1, 0.0) && !holds(f64::NAN, 0.0, 70.0));
    }

    #[test]
    fn ground_harm_round_trips() {
        for (h, j) in [
            (GroundHarm::Burnt, r#""burnt""#),
            (
                GroundHarm::Flooded { depth_m: 0.5 },
                r#"{"flooded":{"depth_m":0.5}}"#,
            ),
            (GroundHarm::Buried, r#""buried""#),
        ] {
            assert_eq!(serde_json::to_string(&h).unwrap(), j);
            assert_eq!(serde_json::from_str::<GroundHarm>(j).unwrap(), h);
        }
    }

    #[test]
    fn wade_levels() {
        let h = 1.7;
        assert_eq!(wade_level(0.0, h, SWIM_DEPTH_FRAC), Some(WadeLevel::Dry));
        assert_eq!(wade_level(0.1, h, SWIM_DEPTH_FRAC), Some(WadeLevel::Ankle));
        assert_eq!(
            wade_level(0.285 * h, h, SWIM_DEPTH_FRAC),
            Some(WadeLevel::Knee)
        );
        assert_eq!(
            wade_level(0.6 * h, h, SWIM_DEPTH_FRAC),
            Some(WadeLevel::Waist)
        );
        assert_eq!(
            wade_level(0.73 * h, h, SWIM_DEPTH_FRAC),
            Some(WadeLevel::Chest)
        );
        assert_eq!(
            wade_level(0.75 * h, h, SWIM_DEPTH_FRAC),
            Some(WadeLevel::Swim)
        );
        assert_eq!(wade_level(1.0, 0.0, SWIM_DEPTH_FRAC), None);
        let mut last = WadeLevel::Dry;
        for i in 0..200 {
            let w = wade_level(i as f64 * 0.01, h, SWIM_DEPTH_FRAC).unwrap();
            assert!(w >= last, "monotone in depth");
            last = w;
        }
    }

    #[test]
    fn wade_level_honours_low_swim_frac() {
        let h = 1.7;
        // a configured swim threshold below the chest landmark is applied, not shadowed
        assert_eq!(wade_level(0.62 * h, h, 0.6), Some(WadeLevel::Swim));
        assert_eq!(wade_level(0.59 * h, h, 0.6), Some(WadeLevel::Waist));
        let mut c = crate::config::BodyConfig {
            swim_depth_frac: 0.0,
            ..Default::default()
        };
        assert!(c
            .validate()
            .iter()
            .any(|e| format!("{e:?}").contains("swim_depth_frac")));
        c.swim_depth_frac = 0.6;
        assert!(!c
            .validate()
            .iter()
            .any(|e| format!("{e:?}").contains("swim_depth_frac")));
    }

    fn point(heat: &[f64]) -> EnvPoint {
        EnvPoint {
            air_c: 10.0,
            wind_ms: 0.0,
            wind_from: Compass::new(0.0),
            rain_mm: 0.0,
            snow_mm: 0.0,
            lux: 100.0,
            is_day: true,
            water: None,
            ground: GroundAt {
                footing: Footing::Good,
                slope_deg: 0.0,
                surface: Surface::Dry,
                snow_we_mm: 0.0,
            },
            cover: vec![],
            indoors: false,
            heat_sources: heat
                .iter()
                .map(|w| HeatSource {
                    kind: PropKey::new("fire").unwrap(),
                    power_w: 5000.0,
                    dist_m: 1.0,
                    heat_w: *w,
                    lux: 50.0,
                })
                .collect(),
            gust_ms: 0.0,
            cloud: 0.0,
            fog: false,
            humidity: Some(0.5),
            feels_like_c: None,
            sun_elev_deg: None,
            smoke: None,
        }
    }

    #[test]
    fn body_env_heat_is_per_m2() {
        let p = point(&[200.0, 160.0]);
        let e = p.body_env(Some(1.8));
        assert!(
            (e.heat_w_m2.unwrap() - 200.0).abs() < 1e-9,
            "360 W over 1.8 m2 = 200 W/m2"
        );
        assert_eq!(p.body_env(None).heat_w_m2, None, "no area: gap, not watts");
        assert_eq!(p.body_env(Some(0.0)).heat_w_m2, None);
        assert_eq!(point(&[]).body_env(Some(1.8)).heat_w_m2, None);
    }

    #[test]
    fn body_env_carries_light_and_ground() {
        let mut p = point(&[]);
        p.ground.slope_deg = 12.0;
        p.ground.surface = Surface::Snow;
        let e = p.body_env(Some(1.8));
        assert_eq!(
            (e.lux, e.slope_deg, e.surface),
            (Some(100.0), Some(12.0), Some(Surface::Snow))
        );
        assert_eq!(
            (e.gravity_ms2, e.pressure_hpa),
            (None, None),
            "a point does not know its planet"
        );
        assert!(e.check().is_ok());
    }

    #[test]
    fn body_env_carries_an_unknown_current_direction_as_unknown() {
        let mut p = point(&[]);
        for flow_to in [None, Some(Compass::new(90.0))] {
            p.water = Some(WaterAt {
                depth_m: 1.0,
                flow_ms: 1.0,
                flow_to,
                temp_c: Some(15.0),
                temp_gap: None,
                temp_hours_needed: None,
                bottom: PropKey::new("sand").unwrap(),
                kind: PropKey::new("river").unwrap(),
                wade: WadeLevel::Waist,
                lake_depth_m: None,
                temp_window_full: true,
            });
            let e = p.body_env(None);
            assert_eq!((e.flow_ms, e.flow_to), (Some(1.0), flow_to));
        }
    }

    #[test]
    fn vapor_rows() {
        assert!(WeatherVaporRow {
            vapor_hpa: 10.0,
            pressure_hpa: 1000.0
        }
        .check()
        .is_ok());
        assert!(WeatherVaporRow {
            vapor_hpa: 1001.0,
            pressure_hpa: 1000.0
        }
        .check()
        .is_err());
    }
}
