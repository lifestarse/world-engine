//! `EngineConfig`: every tunable of the facade in one typed, immutable struct (ARCHITECTURE.md 10.1).
//!
//! The lower crates keep their own params structs; this file aggregates the ones the world layer
//! hands down (`SimConfig`, `LinkConfig`, `TechConfig`) and adds the pacing knobs of the scene
//! loop (w3 8.11 `SceneConfig`) and of the master loop (ARCHITECTURE.md 7.2).
use serde::{Deserialize, Serialize};
use we_contracts::config::BarePlace;
use we_contracts::control::ObservationDetail;
use we_contracts::genesis::{GenesisSpec, TechConfig};
use we_contracts::laws::LawSet;
use we_contracts::validate::Record;
use we_sim::{SimConfig, WeatherSample};

/// How genesis builds the world.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GenesisMode {
    /// The whole chain: cosmos -> planet model -> biosphere -> society home (w1 3.2).
    #[default]
    Full,
    /// \[NEW\] No planet model: one settlement at a fixed point with `GenesisSpec.persons` residents.
    /// Every planet-dependent read is a gap. For tests, tools and fast headless runs.
    Bare,
}

/// What happens to speech beyond the syllable budget (w3 3.11 `talk.say_over_mode`).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SayOverMode {
    /// Words are kept while the cumulative syllables fit (Rust default).
    #[default]
    World,
    /// The utterance is dropped.
    Reject,
    /// Cut at a phrase boundary (comma, semicolon, full stop).
    Phrase,
}

/// Pacing knobs of scenes (w3 8.11). All are owner-proposed in the source, not physics \[unverified\].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SceneConfig {
    /// Still moments that end a scene by the `idle` rule (w3 3.17).
    pub idle_moments: u32,
    /// Moments before any rule but the cap may fire (w3 3.17).
    pub min_moments: u32,
    /// Second-tier cast members per scene.
    pub max_second: u32,
    /// Default step of a day-plan scene, minutes.
    pub default_step_min: u32,
    /// Default moment cap of a day-plan scene.
    pub default_max: u32,
    pub step_road_min: u32,
    pub step_sleep_min: u32,
    pub max_sleep: u32,
    pub max_road: u32,
    /// Inserted meal and rest lengths and the least road remainder, minutes.
    pub meal_min: u32,
    pub rest_min: u32,
    pub road_min: u32,
    /// Hunger level 0..1 that inserts a meal; tiredness that inserts a rest.
    pub hunger_at: f64,
    pub tired_at: f64,
    /// Moments a visitor waits at the door (w3 8.8).
    pub guest_wait: u32,
    /// Menu cap of a controller view (w3 3.10).
    pub can_min: usize,
    pub can_max: usize,
    /// Moment cap of an automatically opened scene \[NEW\].
    pub auto_max_moments: u32,
    /// Speech mode beyond the budget.
    pub say_over: SayOverMode,
    /// Default wait of a daily-mode `Wait` intent, minutes (s07 3.10: 30-minute minimum slot).
    pub wait_min: u32,
    /// \[NEW\] The master loop opens the day-plan scene (w3 3.17 `plan_day`) of every controlled,
    /// free person on the hour grid. Off by default: daily life stays coarse unless asked (w3 8.10).
    pub day_scenes: bool,
    /// \[NEW\] World arrivals at a scene place become visitors (w3 3.14, 8.8).
    pub visitors: bool,
    /// \[NEW\] Non-lead cast members leave a non-fight scene when their shift is due (w3 3.14).
    pub leave_by_schedule: bool,
}

impl Default for SceneConfig {
    fn default() -> Self {
        SceneConfig {
            idle_moments: 4,
            min_moments: 3,
            max_second: 2,
            default_step_min: 1,
            default_max: 10,
            step_road_min: 10,
            step_sleep_min: 30,
            max_sleep: 2,
            max_road: 6,
            meal_min: 30,
            rest_min: 40,
            road_min: 20,
            hunger_at: 0.6,
            tired_at: 0.7,
            guest_wait: 2,
            can_min: we_contracts::scene::CAN_MIN,
            can_max: we_contracts::scene::CAN_MAX,
            auto_max_moments: 200,
            say_over: SayOverMode::World,
            wait_min: 30,
            day_scenes: false,
            visitors: true,
            leave_by_schedule: true,
        }
    }
}

/// \[NEW\] Default weights of the speech urge (w3 8.3).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct UrgeWeights {
    pub threat: f64,
    pub goal: f64,
    pub rank: f64,
    pub relation: f64,
    pub talkative: f64,
    pub breath_pain: f64,
    pub exposure: f64,
    pub ping_pong: f64,
}

impl Default for UrgeWeights {
    fn default() -> Self {
        UrgeWeights {
            threat: 0.25,
            goal: 0.25,
            rank: 0.10,
            relation: 0.10,
            talkative: 0.15,
            breath_pain: -0.20,
            exposure: -0.30,
            ping_pong: -0.05,
        }
    }
}

fn is_default_place(p: &BarePlace) -> bool {
    *p == BarePlace::default()
}

/// The engine configuration (ARCHITECTURE.md 10.1 "Tunables"). Stored in the manifest of a save.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EngineConfig {
    pub genesis: GenesisMode,
    /// Icosphere subdivision of the generated planet (2..=7; 5 = 10 242 cells).
    pub cosmos_subdiv: u8,
    /// Source of the tech tier (ARCHITECTURE.md C2).
    pub tech: TechConfig,
    /// World-layer tunables of we-sim.
    pub sim: SimConfig,
    /// Improved rules (owner decision 11) or the Python-parity rules of we-checks.
    pub python_parity: bool,
    pub scene: SceneConfig,
    pub urge: UrgeWeights,
    /// `advance` over more than this many standard days closes scenes and demotes every site to
    /// Background for the skip (ARCHITECTURE.md 7.2).
    pub skip_threshold_days: i64,
    /// Over more than this many standard years every site is Statistical for the skip, and already over more than
    /// `sim.max_catchup_days` when that is above 0 and shorter. A local day counts as half a standard one at least,
    /// so at most twice as many local days are lived one by one.
    pub far_threshold_years: i64,
    /// A snapshot is written every this many committed rows (ARCHITECTURE.md 10.2).
    pub snapshot_every_rows: u64,
    /// Scenes open on their own when fine resolution matters (w3 8.10).
    pub auto_scenes: bool,
    /// Remembered facts shown in an observation.
    pub knowledge_limit: usize,
    /// Coarse observations (default) or with the numeric debugging detail.
    pub detail: ObservationDetail,
    /// \[NEW\] Weather of a `Bare` world; None = unknown (gaps), never a guessed clear sky.
    pub bare_weather: Option<WeatherSample>,
    /// \[NEW\] Constant outdoor light of a `Bare` world (it has no sky), lx; None = unknown (no
    /// scene light, nobody is seen). `bare()` sets 10 000 lx, overcast daylight (CIE overcast
    /// sky 5 000-20 000 lx) [unverified].
    #[serde(default)]
    pub bare_lux: Option<f64>,
    /// \[NEW\] The place of a `Bare` world (gravity, air, sunlight, radius, coordinates, day, year): the only
    /// source of these values there (DECISIONS.md 79). A world with a planet never reads it. The default
    /// leaves no byte in a save.
    #[serde(skip_serializing_if = "is_default_place")]
    pub bare_place: BarePlace,
    /// \[NEW\] Population of the settlement of a `Bare` world.
    pub bare_population: u64,
    /// Genesis year search (w1 3.2): years into a block, block length, attempts.
    pub first_block_year: i64,
    pub block_years: i64,
    pub first_tries: u32,
    /// The resident roster of the home settlement (genesis household included) is capped at this
    /// many persons; only the roster households near observed agents are materialised.
    pub max_genesis_persons: u32,
    /// \[NEW\] The numbers of the physical laws that differ from the ordinary ones (DECISIONS.md 70). Empty
    /// = an ordinary world, which leaves no byte in a save. Any entry is refused by this build (`errors`).
    #[serde(skip_serializing_if = "LawSet::is_ordinary")]
    pub world_laws: LawSet,
}

impl Default for EngineConfig {
    fn default() -> Self {
        EngineConfig {
            genesis: GenesisMode::Full,
            cosmos_subdiv: 5,
            tech: TechConfig::of_history(),
            sim: SimConfig::default(),
            python_parity: false,
            scene: SceneConfig::default(),
            urge: UrgeWeights::default(),
            skip_threshold_days: 30,
            far_threshold_years: 5,
            snapshot_every_rows: 50_000,
            auto_scenes: true,
            knowledge_limit: 12,
            detail: ObservationDetail::Coarse,
            bare_weather: None,
            bare_lux: None,
            bare_place: BarePlace::default(),
            bare_population: 900,
            first_block_year: 1400,
            block_years: 2000,
            first_tries: 8,
            max_genesis_persons: 2000,
            world_laws: LawSet::default(),
        }
    }
}

impl EngineConfig {
    /// Keys of the configuration that define the world itself (genesis mode, planet, population,
    /// tech, genesis year search, the numbers of its laws). A saved world cannot change them: they would
    /// silently replace its planet and weather (`Engine::open` refuses such an override). `sim` is deliberately not
    /// listed, although genesis reads it to test whether a home is livable: `Engine::open` refuses a
    /// `sim` override only when it moves the derived home or genesis year (`persist::same_home`).
    pub const WORLD_KEYS: &'static [&'static str] = &[
        "genesis",
        "cosmos_subdiv",
        "tech",
        "bare_weather",
        "bare_lux",
        "bare_place",
        "bare_population",
        "first_block_year",
        "block_years",
        "first_tries",
        "max_genesis_persons",
        "world_laws",
    ];

    /// The genesis-defining keys whose values differ between `self` and `other`, in key order.
    pub fn world_key_changes(&self, other: &EngineConfig) -> Vec<&'static str> {
        let (a, b) = (
            serde_json::to_value(self).unwrap_or(serde_json::Value::Null),
            serde_json::to_value(other).unwrap_or(serde_json::Value::Null),
        );
        Self::WORLD_KEYS
            .iter()
            .copied()
            .filter(|k| a.get(*k) != b.get(*k))
            .collect()
    }

    /// A fast configuration without a planet (see `GenesisMode::Bare`) and mild constant weather.
    pub fn bare() -> EngineConfig {
        /// Overcast daylight, lx (EngineConfig::bare_lux).
        const BARE_LUX: f64 = 10_000.0;
        EngineConfig {
            genesis: GenesisMode::Bare,
            bare_weather: Some(WeatherSample {
                air_c: 16.0,
                rh: 0.6,
                wind_m_s: 2.0,
                cloud: 0.4,
                precip_mm_h: 0.0,
                snow_mm_h: 0.0,
                fog: false,
            }),
            bare_lux: Some(BARE_LUX),
            // Nobody has a history there: the spec says the level.
            tech: TechConfig::default(),
            ..EngineConfig::default()
        }
    }

    /// \[NEW\] The configuration of a world made by this spec: a level it names is an order, and the world has it whatever its
    /// people would have come to.
    #[must_use]
    pub fn asked_by(mut self, spec: &GenesisSpec) -> EngineConfig {
        if let Some(tier) = spec.tech.filter(|_| self.tech.is_of_history()) {
            self.tech = TechConfig::Fixed(tier);
        }
        self
    }

    /// Problems of the configuration; empty = valid.
    pub fn errors(&self) -> Vec<String> {
        let mut e = Vec::new();
        if !(2..=7).contains(&self.cosmos_subdiv) {
            e.push("cosmos_subdiv: 2..=7".to_string());
        }
        if self.skip_threshold_days <= 0 || self.far_threshold_years <= 0 {
            e.push("skip thresholds: > 0".to_string());
        }
        if self.block_years <= 0 || self.first_tries == 0 {
            e.push("genesis year search: block_years > 0, first_tries >= 1".to_string());
        }
        if self.scene.can_min == 0 || self.scene.can_max < self.scene.can_min {
            e.push("scene.can_min..can_max".to_string());
        }
        if self.scene.idle_moments == 0 {
            e.push("scene.idle_moments: >= 1".to_string());
        }
        if self
            .sim
            .mud_rain_mm
            .is_some_and(|x| !(x.is_finite() && x > 0.0))
        {
            e.push("sim.mud_rain_mm: a finite number > 0".to_string());
        }
        if self.bare_lux.is_some_and(|x| !(x.is_finite() && x >= 0.0)) {
            e.push("bare_lux: a finite number >= 0".to_string());
        }
        if let Some(w) = &self.bare_weather {
            if !w.air_c.is_finite() {
                e.push("bare_weather.air_c: a finite number".to_string());
            }
            for (key, x) in [("rh", w.rh), ("cloud", w.cloud)] {
                if !(0.0..=1.0).contains(&x) {
                    e.push(format!("bare_weather.{key}: 0..=1"));
                }
            }
            for (key, x) in [("wind_m_s", w.wind_m_s), ("precip_mm_h", w.precip_mm_h)] {
                if !(x.is_finite() && x >= 0.0) {
                    e.push(format!("bare_weather.{key}: a finite number >= 0"));
                }
            }
            // Snow is a part of the precipitation: more of it than falls in all is a mistake of the
            // owner, not a dry day.
            if !(w.snow_mm_h.is_finite() && w.snow_mm_h >= 0.0) {
                e.push("bare_weather.snow_mm_h: a finite number >= 0".to_string());
            } else if w.precip_mm_h >= 0.0 && w.snow_mm_h > w.precip_mm_h {
                e.push(
                    "bare_weather.snow_mm_h: at most precip_mm_h, which includes the snow"
                        .to_string(),
                );
            }
        }
        for x in self.bare_place.errors() {
            e.push(format!("bare_place: {x}"));
        }
        for t in self.tech.errors() {
            e.push(format!("tech: {t}"));
        }
        if let Err(x) = we_hazards::local::HazardParams::from_config(&self.sim.hazards) {
            e.push(format!("sim.hazards: {x}"));
        }
        e.extend(
            self.world_laws
                .refusals()
                .into_iter()
                .map(|x| format!("world_laws.{x}")),
        );
        e
    }

    /// Keys an owner has not decided (`we config --pending`). They produce gaps, never guesses, but for
    /// `sim.hazards.grain_demand_elasticity`: unset, it takes the default of s10 3.10 and reports no gap,
    /// so this list is where the owner sees that the choice is still open (DECISIONS 29).
    pub fn pending(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        if self.sim.fine_permille.is_none() {
            out.push("sim.fine_permille");
        }
        if self.sim.death_penalty.is_none() {
            out.push("sim.death_penalty");
        }
        if self.sim.mud_rain_mm.is_none() {
            out.push("sim.mud_rain_mm");
        }
        if self.sim.hazards.grain_demand_elasticity.is_none() {
            out.push("sim.hazards.grain_demand_elasticity");
        }
        if self.genesis == GenesisMode::Bare && self.bare_weather.is_none() {
            out.push("bare_weather");
        }
        if self.genesis == GenesisMode::Bare && self.bare_lux.is_none() {
            out.push("bare_lux");
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_valid_and_match_the_spec_tables() {
        let c = EngineConfig::default();
        assert!(c.errors().is_empty(), "{:?}", c.errors());
        assert_eq!(
            (
                c.skip_threshold_days,
                c.far_threshold_years,
                c.snapshot_every_rows
            ),
            (30, 5, 50_000)
        );
        assert_eq!(
            (c.first_block_year, c.block_years, c.first_tries),
            (1400, 2000, 8)
        );
        let s = &c.scene;
        assert_eq!(
            (
                s.idle_moments,
                s.min_moments,
                s.max_second,
                s.default_step_min,
                s.default_max,
                s.guest_wait
            ),
            (4, 3, 2, 1, 10, 2)
        );
        assert_eq!(
            (s.step_road_min, s.step_sleep_min, s.max_sleep, s.max_road),
            (10, 30, 2, 6)
        );
        assert_eq!((s.meal_min, s.rest_min, s.road_min), (30, 40, 20));
        assert_eq!((s.can_min, s.can_max), (4, 8));
        let u = &c.urge;
        let sum = u.threat + u.goal + u.rank + u.relation + u.talkative;
        assert!((sum - 0.85).abs() < 1e-12);
        assert_eq!(
            (u.breath_pain, u.exposure, u.ping_pong),
            (-0.20, -0.30, -0.05)
        );
    }

    #[test]
    fn bad_values_are_reported() {
        let mut c = EngineConfig::bare();
        assert!(c.errors().is_empty());
        // The owner decisions still open in a bare world: the two law knobs, the rain that makes mud
        // and the grain price response; its weather and light are set.
        let elasticity = "sim.hazards.grain_demand_elasticity";
        assert_eq!(
            c.pending(),
            vec![
                "sim.fine_permille",
                "sim.death_penalty",
                "sim.mud_rain_mm",
                elasticity
            ]
        );
        c.bare_weather = None;
        c.bare_lux = None;
        assert_eq!(
            c.pending(),
            vec![
                "sim.fine_permille",
                "sim.death_penalty",
                "sim.mud_rain_mm",
                elasticity,
                "bare_weather",
                "bare_lux"
            ]
        );
        c.sim.fine_permille = Some(100);
        c.sim.death_penalty = Some(false);
        c.sim.mud_rain_mm = Some(5.0);
        assert_eq!(c.pending(), vec![elasticity, "bare_weather", "bare_lux"]);
        c.sim.hazards.grain_demand_elasticity = Some(-0.3);
        assert_eq!(c.pending(), vec!["bare_weather", "bare_lux"]);
        assert!(c.errors().is_empty(), "{:?}", c.errors());
        for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            c.sim.mud_rain_mm = Some(bad);
            assert_eq!(
                c.errors(),
                vec!["sim.mud_rain_mm: a finite number > 0"],
                "{bad}"
            );
        }
        c.sim.mud_rain_mm = None;
        for bad in [-1.0, f64::NAN, f64::INFINITY] {
            c.bare_lux = Some(bad);
            assert_eq!(c.errors(), vec!["bare_lux: a finite number >= 0"], "{bad}");
        }
        // Darkness is a decided value: neither an error nor pending.
        c.bare_lux = Some(0.0);
        assert!(c.errors().is_empty(), "{:?}", c.errors());
        assert!(!c.pending().contains(&"bare_lux"));
        c.bare_lux = None;
        // so close to zero that the price of a drought would overflow
        c.sim.hazards.grain_demand_elasticity = Some(-0.001);
        let errs = c.errors();
        assert!(
            errs.len() == 1 && errs[0].starts_with("sim.hazards:"),
            "{errs:?}"
        );
        c.cosmos_subdiv = 1;
        c.skip_threshold_days = 0;
        c.first_tries = 0;
        c.scene.can_max = 2;
        c.scene.idle_moments = 0;
        c.sim.hazards.grain_demand_elasticity = Some(0.3);
        assert_eq!(c.errors().len(), 6, "{:?}", c.errors());
    }

    #[test]
    fn an_impossible_bare_weather_is_reported() {
        let errors = |set: &dyn Fn(&mut WeatherSample)| {
            let mut c = EngineConfig::bare();
            set(c.bare_weather.as_mut().unwrap());
            c.errors()
        };
        let not_finite = [f64::NAN, f64::INFINITY, f64::NEG_INFINITY];
        for bad in not_finite {
            assert_eq!(
                errors(&|w| w.air_c = bad),
                vec!["bare_weather.air_c: a finite number"],
                "{bad}"
            );
        }
        for bad in not_finite.into_iter().chain([-0.1, 1.1]) {
            assert_eq!(
                errors(&|w| w.rh = bad),
                vec!["bare_weather.rh: 0..=1"],
                "{bad}"
            );
            assert_eq!(
                errors(&|w| w.cloud = bad),
                vec!["bare_weather.cloud: 0..=1"],
                "{bad}"
            );
        }
        for bad in not_finite.into_iter().chain([-2.0]) {
            assert_eq!(
                errors(&|w| w.wind_m_s = bad),
                vec!["bare_weather.wind_m_s: a finite number >= 0"],
                "{bad}"
            );
            assert_eq!(
                errors(&|w| w.precip_mm_h = bad),
                vec!["bare_weather.precip_mm_h: a finite number >= 0"],
                "{bad}"
            );
            assert_eq!(
                errors(&|w| w.snow_mm_h = bad),
                vec!["bare_weather.snow_mm_h: a finite number >= 0"],
                "{bad}"
            );
        }
        // Snow set over the dry preset, whose total stays 0: refused, not a dry day.
        assert_eq!(
            errors(&|w| (w.air_c, w.snow_mm_h) = (-5.0, 2.0)),
            vec!["bare_weather.snow_mm_h: at most precip_mm_h, which includes the snow"]
        );
        // The limits themselves are valid: all of it snow, saturated air, a closed sky, no wind.
        let limits = errors(&|w| {
            *w = WeatherSample {
                air_c: -5.0,
                rh: 1.0,
                wind_m_s: 0.0,
                cloud: 1.0,
                precip_mm_h: 2.0,
                snow_mm_h: 2.0,
                fog: false,
            };
        });
        assert!(limits.is_empty(), "{limits:?}");
    }

    #[test]
    fn config_round_trips_and_rejects_unknown_keys() {
        let c = EngineConfig::bare();
        let text = serde_json::to_string(&c).unwrap();
        assert_eq!(serde_json::from_str::<EngineConfig>(&text).unwrap(), c);
        assert_eq!(
            serde_json::from_str::<EngineConfig>("{}").unwrap(),
            EngineConfig::default()
        );
        assert!(serde_json::from_str::<EngineConfig>(r#"{"no_such_key":1}"#).is_err());
        assert!(serde_json::from_str::<SceneConfig>(r#"{"idle_moments":7}"#)
            .is_ok_and(|s| s.idle_moments == 7 && s.min_moments == 3));
    }

    /// The place of a bare world is a world key; the default one leaves no byte, an impossible one is refused.
    #[test]
    fn the_bare_place_is_one_record_of_the_configuration() {
        let c = EngineConfig::bare();
        assert!(serde_json::to_value(&c)
            .unwrap()
            .get("bare_place")
            .is_none());
        let mut low = c.clone();
        low.bare_place.physics.gravity_ms2 = 3.71;
        low.bare_place.day_min = 1480;
        assert!(low.errors().is_empty(), "{:?}", low.errors());
        assert_eq!(c.world_key_changes(&low), vec!["bare_place"]);
        let text = serde_json::to_string(&low).unwrap();
        assert_eq!(serde_json::from_str::<EngineConfig>(&text).unwrap(), low);
        assert!(serde_json::from_str::<EngineConfig>(r#"{"bare_place":{"moons":1}}"#).is_err());
        low.bare_place.physics.gravity_ms2 = 0.0;
        low.bare_place.lat = 95.0;
        let e = low.errors();
        assert!(
            e.len() == 2 && e.iter().all(|x| x.starts_with("bare_place: ")),
            "{e:?}"
        );
    }

    /// The ordinary laws leave no byte, and any other set is refused with the reason, not ignored.
    #[test]
    fn only_the_ordinary_laws_are_accepted_and_they_leave_no_byte() {
        for c in [EngineConfig::default(), EngineConfig::bare()] {
            assert!(serde_json::to_value(&c)
                .unwrap()
                .get("world_laws")
                .is_none());
        }
        let ordinary = EngineConfig::bare();
        let c: EngineConfig =
            serde_json::from_str(r#"{"world_laws":{"numbers":{"point_load":1.2}}}"#).unwrap();
        assert_eq!(
            c.errors(),
            vec!["world_laws.numbers.point_load: not read by this build yet"]
        );
        let text = serde_json::to_string(&c).unwrap();
        assert_eq!(serde_json::from_str::<EngineConfig>(&text).unwrap(), c);
        let other = EngineConfig {
            world_laws: c.world_laws,
            ..ordinary.clone()
        };
        assert_eq!(ordinary.world_key_changes(&other), vec!["world_laws"]);
    }
}
