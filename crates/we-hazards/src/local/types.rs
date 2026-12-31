//! Data model of the local daily hazards (s10 2.1-2.6).

use crate::physics::sky::{Fuel, TreeProfile};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};
use we_core::config::{ConfigError, Validate};
use we_core::id::PlaceId;

/// Index of a world (solar) day.
pub type WorldDay = i64;
/// Minute within a world day (may exceed the day: tsunami arrivals).
pub type DayMinute = i64;
/// Minute of the ledger grid: day * day_min + minute; only `DayClock::ledger_minute` and `ledger_instant` turn it
/// from and into an instant.
pub type AbsMinute = i64;

/// One hour of weather (p4); missing numeric fields read as 0.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct HazardHour {
    pub temp_c: f64,
    pub rh_pct: f64,
    pub wind_ms: f64,
    pub gust_ms: f64,
    /// Direction the wind blows FROM, degrees.
    pub wind_dir_deg: f64,
    pub rain_mm: f64,
    /// Water equivalent.
    pub snow_mm: f64,
    pub precip_mm: f64,
    pub thunder: bool,
    pub storm: bool,
    pub vapor_hpa: f64,
    pub pressure_hpa: f64,
    pub cloud: f64,
    pub fog: bool,
    pub sun_elevation_deg: f64,
    /// \[NEW\] Star flux at the planet in this hour, over the solar constant.
    pub flux_ratio: f64,
    /// \[NEW\] The second sun of a pair of stars; the two numbers above are those of the first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub second_sun: Option<we_sky::light::SunLight>,
}

impl HazardHour {
    /// A calm dry hour at the Earth's sea level (tests and fixtures).
    pub fn calm(temp_c: f64, rh_pct: f64) -> HazardHour {
        HazardHour {
            temp_c,
            rh_pct,
            vapor_hpa: 8.0,
            pressure_hpa: 1013.25,
            flux_ratio: 1.0,
            ..HazardHour::default()
        }
    }
    /// The row of an hour of the weather engine under the light of that hour (`flux_ratio`: star flux at the
    /// planet over the solar constant). Without its light no row can be made.
    pub fn of_hour(h: &we_sky::weather::engine::HourWeather, flux_ratio: f64) -> HazardHour {
        HazardHour {
            temp_c: h.temp_c,
            rh_pct: h.rh_pct,
            wind_ms: h.wind_ms,
            gust_ms: h.gust_ms,
            wind_dir_deg: h.wind_dir_deg,
            rain_mm: h.rain_mm,
            snow_mm: h.snow_mm,
            precip_mm: h.precip_mm,
            thunder: h.thunder,
            storm: h.storm,
            vapor_hpa: h.vapor_hpa,
            pressure_hpa: h.pressure_hpa,
            cloud: h.cloud,
            fog: h.fog,
            sun_elevation_deg: h.sun_elevation_deg,
            flux_ratio,
            second_sun: h.second_sun,
        }
    }
    /// The environment crate's row (snow melt step). The weather engine's split of rain and snow is a
    /// logistic that never reaches 0, so every rain holds a trace of snow: at the rain end of the split
    /// (`SNOW_KIND_SHARE`) it counts as rain and never lies (DECISIONS.md 57).
    pub fn to_environ(&self) -> we_environ::weather::WeatherHour {
        let fin = |x: f64| if x.is_finite() { x } else { 0.0 };
        let pos = |x: f64| if x.is_finite() && x > 0.0 { x } else { 0.0 };
        let (rain, snow) = (pos(self.rain_mm), pos(self.snow_mm));
        let trace = snow <= (1.0 - we_sky::weather::extras::SNOW_KIND_SHARE) * (rain + snow);
        let (rain_mm, snow_mm) = if trace {
            (rain + snow, 0.0)
        } else {
            (rain, snow)
        };
        we_environ::weather::WeatherHour {
            temp_c: fin(self.temp_c),
            vapor_hpa: pos(self.vapor_hpa),
            // As it is: 0 is no air, and a pressure that is no number stops the step of the hour.
            pressure_hpa: self.pressure_hpa,
            wind_ms: pos(self.wind_ms),
            wind_from_deg: fin(self.wind_dir_deg),
            gust_ms: pos(self.gust_ms),
            cloud: pos(self.cloud),
            fog: self.fog,
            rain_mm,
            snow_mm,
            sun_elev_deg: fin(self.sun_elevation_deg),
            second_sun: self.second_sun,
            rh: if self.rh_pct.is_finite() {
                Some((self.rh_pct / 100.0).clamp(0.0, 1.0))
            } else {
                None
            },
            feels_like_c: None,
        }
    }
}

/// \[NEW\] The hours that start within one local day. Row h starts at minute first_min + 60 h of the day.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DayHours {
    pub first_min: DayMinute,
    pub rows: Vec<HazardHour>,
}

impl DayHours {
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
    /// \[NEW\] Mean heat, C, and all that fell, mm; None without hours.
    pub fn heat_and_fall(&self) -> Option<(f64, f64)> {
        let n = self.rows.len();
        let heat: f64 = self.rows.iter().map(|h| h.temp_c).sum();
        let falls = self.rows.iter().map(|h| h.rain_mm + h.snow_mm).sum();
        (n > 0).then(|| (heat / n as f64, falls))
    }
    /// Minute of the day at which row h starts, within a day of `day_min` minutes.
    pub fn minute(&self, h: usize, day_min: i64) -> DayMinute {
        (self.first_min + 60 * h as i64).min(day_min.max(1) - 1)
    }
    /// Row of the minute m; a minute before the first row has the first, one after the last the last. None: no rows.
    pub fn row_at(&self, m: DayMinute) -> Option<usize> {
        let last = self.rows.len().checked_sub(1)?;
        Some((((m - self.first_min).max(0) / 60) as usize).min(last))
    }
}

/// Rows from minute 0 on (tests, and sources of weather without an hour grid of their own).
impl From<Vec<HazardHour>> for DayHours {
    fn from(rows: Vec<HazardHour>) -> DayHours {
        DayHours { first_min: 0, rows }
    }
}

/// Monthly climate state (p4).
#[derive(Clone, Copy, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct MonthClimate {
    pub precip_mm: f64,
    pub norm_precip_mm: f64,
    pub spi3: f64,
    /// Months of the planet's year (its calendar); 0 = not known.
    pub months_per_year: f64,
}

impl MonthClimate {
    /// \[NEW\] Share of the crop lost to drought in this month, 0 outside a drought (spi3 > -1). `t_mean_c` and
    /// `precip_mm_y` are the climate of the place: the month's part of what a crop can use in a year is its part of
    /// the potential evapotranspiration.
    pub fn crop_loss(&self, t_mean_c: f64, precip_mm_y: f64) -> f64 {
        if !(self.spi3 <= -1.0) {
            return 0.0;
        }
        let need = if precip_mm_y > 0.0 {
            self.norm_precip_mm * we_planet::pet_mm_y(t_mean_c) / precip_mm_y
        } else {
            0.0
        };
        crate::physics::crop_loss(self.precip_mm, self.norm_precip_mm, need)
    }
}

/// One tracked wildfire.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Wildfire {
    pub id: String,
    pub day0: WorldDay,
    pub dist_km: f64,
    pub bearing_deg: f64,
    pub fuel: Fuel,
    pub head_m: f64,
    pub area_ha: f64,
    pub ros_m_s: f64,
    pub front_m: f64,
    /// \[NEW\] Its smoke has risen above the horizon of the town: people know of it (DECISIONS 65).
    pub seen: bool,
    pub at: bool,
    pub out: bool,
}

/// A main shock still producing aftershocks.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct MainShock {
    pub mw: f64,
    pub day: WorldDay,
    pub dist_km: f64,
    pub minute: DayMinute,
}

/// Diagnostics of the last stepped day.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DaySummary {
    pub ros_max: f64,
    pub swe: f64,
    pub hn3_cm: f64,
    pub stage: f64,
    pub gust_max: f64,
    pub thunder_h: u32,
    pub fuel: BTreeMap<Fuel, f64>,
}

/// Saturated fuel moisture at start, %.
pub const M_INIT: f64 = 35.0;
/// Most fires tracked.
pub const MAX_FIRES: usize = 8;

/// Persisted per-settlement hazard state.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HazardState {
    pub version: u8,
    pub day: Option<WorldDay>,
    /// Dead fuel moisture %, per class.
    pub fuel: BTreeMap<Fuel, f64>,
    pub swe_mm: f64,
    /// Backward compatible: absent reads as false (s10 8.15).
    pub snow_melted: bool,
    /// [NEW] The most snow from before the first stepped day that may still lie under `swe_mm`, mm water
    /// equivalent (`day::step_snow`). 0 = `swe_mm` is all the snow there is. None = no bound: never
    /// stepped, or a day or an hour was missed since. Backward compatible: absent reads as None.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snow_unseen_mm: Option<f64>,
    /// New snow depth cm, one value per world day (oldest first), as many as 3 days of 24 h need, at least 3.
    pub hn: Vec<f64>,
    /// Hourly water input, last 72 hours (s10 9.18: bounded ring).
    pub rain72: VecDeque<f64>,
    /// Flow of the river over the one that fills its bed, at the end of the day and of the day before (`day::step_river`).
    pub stage: f64,
    pub stage_before: f64,
    /// \[NEW\] What lies in the land that feeds the river. None = nobody looked.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub basin: Option<we_planet::Basin>,
    pub fires: Vec<Wildfire>,
    pub mains: Vec<MainShock>,
    pub drought: bool,
    pub fire_n: u32,
    pub today: DaySummary,
    /// \[NEW\] Dry litter and grass on the ground of the open country, kg/m2, as the ground itself was last found; 0 = too
    /// little for a front. None = nobody looked: that of the fuel model of the biome.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub load_kg_m2: Option<f64>,
    /// \[NEW\] Share of the hollows of the slope whose soil has gone down and has not gathered again. None = nobody looked:
    /// what the storms of the place left (`day::step_day`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slid: Option<f64>,
    /// \[NEW\] Share of the snow paths over the settlement that let go of the snow of these days.
    pub snow_gone: f64,
    /// \[NEW\] Share of the open country that burnt since the ground was last told (`HazardLedger::take_burnt`).
    pub burnt: f64,
}

impl Default for HazardState {
    fn default() -> HazardState {
        HazardState {
            version: 1,
            day: None,
            fuel: Fuel::ALL.iter().map(|f| (*f, M_INIT)).collect(),
            swe_mm: 0.0,
            snow_melted: false,
            snow_unseen_mm: None,
            hn: vec![0.0; 3],
            rain72: VecDeque::new(),
            stage: 0.0,
            stage_before: 0.0,
            basin: None,
            fires: Vec::new(),
            mains: Vec::new(),
            drought: false,
            fire_n: 0,
            today: DaySummary::default(),
            load_kg_m2: None,
            slid: None,
            snow_gone: 0.0,
            burnt: 0.0,
        }
    }
}

/// A fresh state.
pub fn new_state() -> HazardState {
    HazardState::default()
}

impl HazardState {
    pub fn fuel_m(&self, f: Fuel) -> f64 {
        self.fuel.get(&f).copied().unwrap_or(M_INIT)
    }
    /// \[NEW\] Dry fuel on the ground, kg/m2.
    pub fn load(&self, f: Fuel) -> f64 {
        self.load_kg_m2.unwrap_or(f.load_kg_m2())
    }
}

/// Why a wildfire started.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IgnitionCause {
    Lightning,
}

/// Hazard kinds with their data.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum HazardKind {
    Quake {
        mw: f64,
        dist_km: f64,
        mmi: f64,
        collapse: f64,
        main: bool,
        level: u8,
    },
    Tsunami {
        wave_m: f64,
        death: f64,
    },
    /// \[NEW\] An explosion of the planet schedule: `death` is the share of the people it kills, those under fallen
    /// buildings among them; `collapse` is the share of light timber houses it brings down.
    Blast {
        psi: f64,
        death: f64,
        collapse: f64,
        level: u8,
    },
    Eruption {
        vei: f64,
        dist_km: f64,
        wet: bool,
        ash_m: f64,
        collapse: f64,
        pyro: bool,
        death: f64,
    },
    VolcanoSigns {
        days_left: u32,
        dist_km: f64,
    },
    Landslide {
        n: u32,
        roll: f64,
    },
    Mudflow {
        n: u32,
        roll: f64,
    },
    Avalanche {
        n: u32,
        roll: f64,
    },
    /// `gust_ms` is the gust in air of the reference density of the damage curves that presses as hard as the
    /// strongest gust of the day did (`physics::sky::equal_pressure_gust`); the raw one is `DaySummary::gust_max`.
    Storm {
        gust_ms: f64,
        level: u8,
        trees: f64,
        cover: f64,
    },
    /// `depth_m` is the depth at the lowest ground of the settlement; at another spot it is `flood_depth_at`.
    Flood {
        depth_m: f64,
        rise_m_h: f64,
        fast: bool,
        onset: bool,
        flow_ms: f64,
    },
    Thunder {
        hours: u32,
        ng: f64,
    },
    LightningFire {
        roll: f64,
    },
    Wildfire {
        fire: String,
        dist_km: f64,
        bearing: f64,
        cause: IgnitionCause,
    },
    WildfireReach {
        fire: String,
        fuel: Fuel,
        moisture: f64,
        ros: f64,
        bearing: f64,
        bldg_p: f64,
    },
    HouseFire {
        place: PlaceId,
    },
    Drought {
        loss: f64,
        spi3: f64,
    },
    DroughtEnd {
        spi3: f64,
    },
}

impl HazardKind {
    /// Stable snake_case code (event id prefix).
    pub fn code(&self) -> &'static str {
        match self {
            HazardKind::Quake { .. } => "quake",
            HazardKind::Tsunami { .. } => "tsunami",
            HazardKind::Blast { .. } => "blast",
            HazardKind::Eruption { .. } => "eruption",
            HazardKind::VolcanoSigns { .. } => "volcano_signs",
            HazardKind::Landslide { .. } => "landslide",
            HazardKind::Mudflow { .. } => "mudflow",
            HazardKind::Avalanche { .. } => "avalanche",
            HazardKind::Storm { .. } => "storm",
            HazardKind::Flood { .. } => "flood",
            HazardKind::Thunder { .. } => "thunder",
            HazardKind::LightningFire { .. } => "lightning_fire",
            HazardKind::Wildfire { .. } => "wildfire",
            HazardKind::WildfireReach { .. } => "wildfire_reach",
            HazardKind::HouseFire { .. } => "house_fire",
            HazardKind::Drought { .. } => "drought",
            HazardKind::DroughtEnd { .. } => "drought_end",
        }
    }
    pub fn cause(&self) -> HazardCause {
        match self {
            HazardKind::Quake { .. } => HazardCause::Quake,
            HazardKind::Tsunami { .. } => HazardCause::Tsunami,
            HazardKind::Blast { .. } => HazardCause::Blast,
            HazardKind::Eruption { .. } | HazardKind::VolcanoSigns { .. } => HazardCause::Eruption,
            HazardKind::Landslide { .. } => HazardCause::Landslide,
            HazardKind::Mudflow { .. } => HazardCause::Mudflow,
            HazardKind::Avalanche { .. } => HazardCause::Avalanche,
            HazardKind::Storm { .. } => HazardCause::Storm,
            HazardKind::Flood { .. } => HazardCause::Flood,
            HazardKind::Thunder { .. } | HazardKind::LightningFire { .. } => HazardCause::Lightning,
            HazardKind::Wildfire { .. } | HazardKind::WildfireReach { .. } => HazardCause::Wildfire,
            HazardKind::HouseFire { .. } => HazardCause::HouseFire,
            HazardKind::Drought { .. } | HazardKind::DroughtEnd { .. } => HazardCause::Drought,
        }
    }
}

/// A timestamped hazard event. The id is stable (s10 9.6 fix): `{kind}.d{day}.{sub}` with a per-kind
/// sub-key, so adding event types never shifts consequence rolls.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HazardEvent {
    pub id: String,
    pub day: WorldDay,
    pub minute: DayMinute,
    pub dur_min: i64,
    pub near: bool,
    /// Absolute start minute (s10 9.19).
    pub start: AbsMinute,
    pub data: HazardKind,
}

impl HazardEvent {
    pub fn end(&self) -> AbsMinute {
        self.start + self.dur_min
    }
    /// \[NEW\] The sequence an aftershock belongs to: the id of its planet event, or "as{day}" of a local main
    /// shock. None for every other event.
    pub fn sequence(&self) -> Option<String> {
        if !matches!(self.data, HazardKind::Quake { main: false, .. }) {
            return None;
        }
        let sub = self.id.splitn(3, '.').nth(2)?;
        let head = sub
            .split_once("/aftershock")
            .map(|x| x.0)
            .or_else(|| sub.split_once('.').map(|x| x.0));
        Some(head.unwrap_or(sub).to_string())
    }
}

/// Causes of hazard harm and damage.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HazardCause {
    Quake,
    Tsunami,
    Eruption,
    Landslide,
    Mudflow,
    Avalanche,
    Storm,
    Flood,
    Lightning,
    Wildfire,
    HouseFire,
    Drought,
    Blast,
}

/// Wind collapse model (s10 9.8).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WindFragility {
    /// Python {level 3: 0.5, level 4: 1.0}; the shares apply to every building class.
    Legacy,
    /// [NEW] Lognormal fragility per building class (`BuildingClass::wind_curve`; the timber median is
    /// the EF level-3 threshold).
    #[default]
    Lognormal,
}

/// Tree damage choice (s10 9.2).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TreeChoice {
    Legacy,
    /// [NEW] Softwood profile for taiga/alpine/tundra, hardwood elsewhere.
    #[default]
    ByBiome,
}

/// Tunables; defaults equal the Python behaviour except where s10 9 marks a bug (decision 11).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct HazardParams {
    /// Highest plume top, m: it sets how far fires are tracked at all [unverified].
    pub plume_top_m: f64,
    pub max_fires: usize,
    pub burial_death: f64,
    /// Grain demand elasticity, negative [NEW default -0.3].
    pub grain_elasticity: f64,
    /// Event window kept by the ledger, days.
    pub ledger_days: i64,
    /// Longest catch-up, days.
    pub catch_up_days: i64,
    pub wind: WindFragility,
    pub trees: TreeChoice,
    /// [NEW] Lightning flashes exponent (0.054 TH^e); None = linear calibration.
    pub flash_exponent: Option<f64>,
    /// Python wildfire extinction (slow fuel vs the burning fuel's Mx, s10 9.3).
    pub legacy_extinction: bool,
}

impl Default for HazardParams {
    fn default() -> HazardParams {
        HazardParams {
            plume_top_m: 1000.0,
            max_fires: MAX_FIRES,
            burial_death: crate::physics::BURIAL_DEATH,
            grain_elasticity: -0.3,
            ledger_days: 30,
            catch_up_days: 366,
            wind: WindFragility::default(),
            trees: TreeChoice::default(),
            flash_exponent: None,
            legacy_extinction: false,
        }
    }
}

impl HazardParams {
    /// Python-parity profile.
    pub fn legacy() -> HazardParams {
        HazardParams {
            wind: WindFragility::Legacy,
            trees: TreeChoice::Legacy,
            legacy_extinction: true,
            ..HazardParams::default()
        }
    }
    /// The defaults with the values the owner set in the config. An unset grain elasticity keeps the
    /// \[NEW\] default (s10 3.10); one that the rule of the section (`HazardsConfig::validate`) refuses is an
    /// error, never the default.
    pub fn from_config(
        c: &we_contracts::config::HazardsConfig,
    ) -> Result<HazardParams, ConfigError> {
        if let Some(e) = c.validate().into_iter().next() {
            return Err(e);
        }
        let mut p = HazardParams::default();
        if let Some(e) = c.grain_demand_elasticity {
            p.grain_elasticity = e;
        }
        Ok(p)
    }
    pub fn tree_profile(&self, biome: we_planet::Biome) -> TreeProfile {
        use we_planet::Biome::*;
        match self.trees {
            TreeChoice::Legacy => TreeProfile::Legacy,
            TreeChoice::ByBiome => match biome {
                Taiga | Alpine | Tundra => TreeProfile::Softwood,
                _ => TreeProfile::Hardwood,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local::{drought_price_factor, MAX_PRICE_LOSS};
    use we_contracts::config::HazardsConfig;

    #[test]
    fn an_aftershock_names_its_sequence() {
        let ev = |id: &str, main: bool| HazardEvent {
            id: id.into(),
            day: 5,
            minute: 0,
            dur_min: 1,
            near: true,
            start: 7200,
            data: HazardKind::Quake {
                mw: 5.0,
                dist_km: 10.0,
                mmi: 6.0,
                collapse: 0.0,
                main,
                level: 1,
            },
        };
        assert_eq!(
            ev("quake.d5.as3.12", false).sequence().as_deref(),
            Some("as3")
        );
        assert_eq!(
            ev("quake.d5.eq1@-2#7/aftershock14", false)
                .sequence()
                .as_deref(),
            Some("eq1@-2#7")
        );
        assert_eq!(
            ev("quake.d5.F0:earthquake/aftershock0", false)
                .sequence()
                .as_deref(),
            Some("F0:earthquake")
        );
        assert_eq!(ev("quake.d5.main", true).sequence(), None);
        let wave = HazardEvent {
            data: HazardKind::Tsunami {
                wave_m: 3.0,
                death: 0.1,
            },
            ..ev("tsunami.d5.x", true)
        };
        assert_eq!((wave.sequence(), wave.data.code()), (None, "tsunami"));
    }

    #[test]
    fn the_configured_grain_elasticity_sets_the_drought_price() {
        let params = |e: Option<f64>| {
            HazardParams::from_config(&HazardsConfig {
                grain_demand_elasticity: e,
            })
        };
        assert_eq!(params(None), Ok(HazardParams::default()));
        let set = params(Some(-0.6)).unwrap();
        assert_eq!(
            set,
            HazardParams {
                grain_elasticity: -0.6,
                ..HazardParams::default()
            }
        );
        // half the harvest lost: 0.5^(1/-0.6) = 3.17, not the 10.08 of the default -0.3
        assert!((drought_price_factor(0.5, set.grain_elasticity) - 3.1748).abs() < 1e-3);
        for bad in [0.0, 0.3, f64::NAN, f64::NEG_INFINITY, -0.001, -1e-300] {
            assert_eq!(
                params(Some(bad)).unwrap_err().key,
                "hazards.grain_demand_elasticity",
                "{bad}"
            );
        }
    }

    /// Review fix: an elasticity close to zero priced a severe drought at +inf, and a ledger with such a
    /// price cannot be saved. Whatever the config accepts has a finite price at the largest loss.
    #[test]
    fn every_accepted_grain_elasticity_gives_a_finite_drought_price() {
        let (mut e, mut accepted, mut refused) = (-1.0, 0, 0);
        while e < 0.0 {
            match HazardParams::from_config(&HazardsConfig {
                grain_demand_elasticity: Some(e),
            }) {
                Ok(p) => {
                    let price = drought_price_factor(MAX_PRICE_LOSS, p.grain_elasticity);
                    assert!(price.is_finite() && price > 1.0, "{e}: {price}");
                    accepted += 1;
                }
                Err(_) => refused += 1,
            }
            e /= 2.0;
        }
        // the six values from -1 to -1/32 stay allowed
        assert!(
            accepted >= 6 && refused > 0,
            "{accepted} accepted, {refused} refused"
        );
    }
}
