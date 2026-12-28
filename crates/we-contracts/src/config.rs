//! 'WorldConfig' (s01 3.19): one immutable, serde-loadable config passed by reference to every subsystem.
//! Rules: a Python *proposed* value is the 'Default' (provenance Proposed); a key with no value is an
//! 'Option' = None and the mechanic that needs it returns a 'Gap'; dotted Python keys map to field paths
//! through 'KEY_MAP'; no runtime mutation.

use crate::env::PlacePhysics;
use crate::error::ContractError;
use crate::genesis::TechConfig;
use crate::scales::*;
use crate::validate::{Errs, Record};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_core::config::{rules, ConfigError, PendingKey, Provenance, Validate};
use we_core::error::InvalidReason;

scale!(
    /// Care level of the sick and wounded (body heal_care_factor, daily care).
    CareLevel { None => "none", Basic => "basic", Good => "good" });
scale!(
    /// Sleep stages (wake thresholds, sleep inertia).
    SleepStage { N1 => "n1", N2 => "n2", N3 => "n3", Rem => "rem" });

fn smap(rows: &[(&str, f64)]) -> BTreeMap<String, f64> {
    rows.iter().map(|(k, v)| ((*k).to_string(), *v)).collect()
}

/// Seconds of simple actions.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ActionSeconds {
    pub take: f64,
    pub hand_over: f64,
    pub dive: f64,
    pub pressure_bandage: f64,
    pub tourniquet: f64,
}

/// Modifiers of a fear state over the physics sheet.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FearMods {
    pub modifier: i32,
    pub disadvantage: u32,
    pub flee: bool,
    pub speech: f64,
}

/// Walk / run / sprint values.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Gaits {
    pub walk: f64,
    pub run: f64,
    pub sprint: f64,
}

/// (threshold % mass, loss per further %) of dehydration.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DehydMods {
    pub endurance: (f64, f64),
    pub cognition: (f64, f64),
    pub strength: (f64, f64),
    pub speed: (f64, f64),
    pub floor: f64,
}

/// Sleep deprivation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Depriv {
    pub from_h: f64,
    pub reaction_per_h: f64,
    pub cognition_per_h: f64,
    pub cognition_floor: f64,
    pub inertia_cognition: f64,
}

/// Fever, degrees C above normal.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FeverC {
    pub infected: f64,
    pub sepsis: f64,
}

/// Infection model.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Infection {
    pub burn_mult: f64,
    pub cap: f64,
    pub dirty_water_mult: f64,
    pub sev_ref: f64,
    pub untreated_mult: f64,
    pub window_days: f64,
}

/// Involuntary sleep (S-C permille) and posture weights.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Involuntary {
    pub from: f64,
    pub span: f64,
    pub lying: f64,
    pub sitting: f64,
    pub standing: f64,
    pub moving: f64,
}

/// Old wounds per 10 adult years.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OldWoundRate {
    pub normal: f64,
    pub risk: f64,
}

/// Sleep quality.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SleepQuality {
    pub ground: f64,
    /// Below 36.5 C core.
    pub cold_per_c: f64,
    pub pain_per_100: f64,
    pub noise_from_db: f64,
    pub noise_per_db: f64,
    pub floor: f64,
}

/// Speech multipliers.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpeechMults {
    /// Severity 2..5.
    pub chest_wound: [f64; 4],
    pub neck: [f64; 4],
    pub head: [f64; 4],
    /// Shock class 0..4.
    pub shock: [f64; 5],
    pub fear_from: f64,
    pub fear_floor: f64,
    pub shiver: [f64; 4],
    pub bac_per_permille: f64,
    pub bac_floor: f64,
    pub pain_from: f64,
    pub pain_floor: f64,
}

/// Starvation: ability * (1 - k * mass lost share).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StarveMods {
    /// Keys 1950.
    pub strength: f64,
    pub endurance: f64,
    pub speed: f64,
    pub cognition: f64,
    pub floor: f64,
}

/// Odds of being able to swim.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SwimOdds {
    pub near_water: f64,
    pub far: f64,
    pub fisher: f64,
    pub sailor: f64,
}

/// Wake threshold adjustments, dB.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WakeAdj {
    pub child_db: f64,
    pub child_age: f64,
    pub debt_db: f64,
    pub bac_db: f64,
    pub meaningful_db: f64,
    pub slope_db: f64,
    pub ambient_mask: f64,
}

/// Body tunables (the 94 'body.*' proposed values; SI units unless stated).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct BodyConfig {
    pub action_s: ActionSeconds,
    /// Lower arousal bounds of fear states.
    pub arousal_fear_level: BTreeMap<FearState, f64>,
    pub arousal_fear_mods: BTreeMap<FearState, FearMods>,
    /// Lifetime of the state, s.
    pub arousal_fear_seconds: BTreeMap<FearState, f64>,
    /// Fine-motor share at 145 and 175 bpm (Siddle 1995 zones only).
    pub arousal_fine_at: (f64, f64),
    pub arousal_hr_peak: f64,
    pub arousal_hr_rest: f64,
    /// Butler & Finn 2009 (effect, no number).
    pub arousal_pain_suppress_max: f64,
    pub arousal_rise_tau_s: f64,
    /// Vision/hearing cone share at 175 bpm (Grossman 2004).
    pub arousal_sense_at_tunnel: f64,
    pub arousal_speech_drop: f64,
    pub arousal_speech_from: f64,
    pub arousal_tremor_from: f64,
    /// L/min, psychogenic hyperventilation.
    pub arousal_vent_add_max: f64,
    /// Yerkes-Dodson 1908 (shape only).
    pub arousal_yd_opt: f64,
    pub arousal_yd_k: f64,
    pub backward_of_walk: f64,
    /// Talk test (Persinger 2004).
    pub breath_easy_of_vt: f64,
    /// Longest phrase per exhalation, s (Hixon 1973).
    pub breath_group_s: BTreeMap<Breath, f64>,
    /// W'bal below => breath at least heavy / gasping.
    pub breath_w_fracs: (f64, f64),
    /// Shoulder carry up to 2 * effective_force_n / g.
    pub carry_max_of_force: f64,
    /// Towed body drag area (Kjendlie 2008 order).
    pub cda_tow_m2: f64,
    /// Hand skin C -> grip share (Heus 1995), descending temperatures.
    pub cold_hand_grip: Vec<(f64, f64)>,
    pub conserve_from_pct: f64,
    /// Chest compression (Fruin 1993) [unverified].
    pub crush_loc_s: f64,
    /// [unverified]
    pub crush_death_s: f64,
    /// (lux, locomotion speed multiplier), ascending.
    pub dark_speed: Vec<(f64, f64)>,
    pub dehyd_mods: DehydMods,
    /// Unconscious body, kg/m3.
    pub density: f64,
    pub depriv: Depriv,
    pub diarrhea_ml: f64,
    pub vomit_ml: f64,
    /// Clothed-body friction by ground.
    pub drag_mu: BTreeMap<String, f64>,
    /// Draw a weapon by carry mode, s.
    pub draw_s: BTreeMap<String, f64>,
    pub drowsy_sign: f64,
    /// Terrain factor beyond Soule & Goldman.
    pub eta_snow_mud: BTreeMap<String, f64>,
    /// Exhaustion levels 1..4 from W'bal (descending).
    pub exhaust_w_steps: [f64; 5],
    pub fever_c: FeverC,
    /// fitness = (occupation MET - 2.5) / 4.0 + 0.25 * noise.
    pub fit_from_met: (f64, f64, f64),
    /// time / threshold -> severity 1, 2, 3.
    pub frost_grades: (f64, f64, f64),
    pub gear_density: f64,
    pub grip_recover_tau_s: f64,
    /// Healing duration multiplier.
    pub heal_care_factor: BTreeMap<CareLevel, f64>,
    pub heal_infected_slow: f64,
    pub hot_core_c: f64,
    pub ice_speed: Gaits,
    /// Sleep inertia, min * (1 + 0.5 * debt level).
    pub inertia_min: BTreeMap<SleepStage, f64>,
    pub infection: Infection,
    pub involuntary: Involuntary,
    pub load_floor: f64,
    pub manual_floor: f64,
    pub max_pullers: u32,
    pub max_volume_by_breath: BTreeMap<Breath, Option<Volume>>,
    pub old_wound_rate: OldWoundRate,
    /// RCP = VT + 0.55 * (1 - VT).
    pub rcp_share: f64,
    pub reaction_cog_floor: f64,
    pub recovery_breath_frac: f64,
    /// Walk 0.17-0.20 (Redfern 2001).
    pub required_cof: Gaits,
    /// Stand-up time * (1 + 1.0 * load_frac).
    pub rise_load: f64,
    pub run_of_sprint: f64,
    pub rush_m: f64,
    pub sepsis_after_days: f64,
    pub sepsis_death_day: f64,
    pub shallow_lying_m: f64,
    pub shiver_grades: (f64, f64, f64),
    pub sleep_quality: SleepQuality,
    /// P(fall per step) = 0.2 * (1 - avail/need)^2 * (2 - agility).
    pub slip_k: f64,
    /// Tool energy into the hand on a slip by failure degree (-1, -2, -3).
    pub slip_share: Vec<(i8, f64)>,
    pub speak_duty: BTreeMap<Breath, f64>,
    /// \[NEW\] s01 8.7: speech timing per language; a language without an entry uses
    /// (syl_per_s, word_syl). Filled from the names crate's generated languages.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub speech_by_lang: BTreeMap<crate::keys::LangId, crate::perception::SpeechRate>,
    pub speech_mults: SpeechMults,
    pub starve_mods: StarveMods,
    pub substance_event_at: f64,
    /// World data (drinks, drugs, herbs, poisons): None = unset, gap.
    pub substances: Option<crate::substances::SubstanceTable>,
    pub swim_depth_frac: f64,
    pub swim_head_out_share: f64,
    /// By swim level 0..3, m/s.
    pub swim_ms: [f64; 4],
    pub swim_odds: SwimOdds,
    /// Skill 0..100 -> m/s, ascending.
    pub swim_speed_anchors: Vec<(f64, f64)>,
    /// Conversational rate 4-7 across languages (Pellegrino 2011); default entry, per-language rates in
    /// 'speech_by_lang' (s01 8.7).
    pub syl_per_s: f64,
    /// Threat 0..100 by kind: None = unset, gap.
    pub threat_kinds: Option<BTreeMap<String, u8>>,
    /// Swim skill of a towing rescuer = skill_of_level(2): swim_ms\[2\] = 0.8 m/s inverted through
    /// swim_speed_anchors gives 45 (Python sim/body/carry.py SWIM_SKILL_DEFAULT; test_scene_hooks asserts 45.0).
    pub tow_swim_skill: u8,
    pub volume_air: BTreeMap<Volume, f64>,
    pub w_mods_floor: f64,
    pub w_mods_knee: f64,
    pub wake_adj: WakeAdj,
    /// Bruck 2001, Busby 1994, dB.
    pub wake_db: BTreeMap<SleepStage, f64>,
    pub width_of_height: f64,
    /// Mean word length in syllables; \[NEW\] per-language.
    pub word_syl: f64,
}

/// Perception tunables owned by contracts (the rest live in the perception crate's params).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct PerceptionConfig {
    pub attention_carry_bonus: f64,
    /// Attention class ranks: threat 6, focus 5, moving 4, addressed 3, named 3, familiar 2, new 1.
    pub attention_class: BTreeMap<String, u8>,
    pub meets_by_relation: u32,
    pub recog_close_div: f64,
}

/// Fight tunables.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct FightConfig {
    pub defense_dis_ranged_as_advantage: u32,
    /// Fight move -> duration key.
    pub duration_verbs: BTreeMap<String, String>,
    /// By severity 0..5.
    pub self_wound_lethality: [f64; 6],
    /// Round length, s [unverified].
    pub round_s: f64,
}

/// Building layout. Defaults are the s09 2.10 \[NEW\] proposals, not unset (DECISIONS.md 22: s09 wins over the
/// s01 3.19 "all Option" sketch); a world may set a key to None, which makes it pending; the mechanic then takes the
/// s09 fallback without a gap (DECISIONS.md 22).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct LayoutConfig {
    pub floors_town: Option<u32>,
    pub floors_big_city: Option<u32>,
}

/// Residents of buildings. s09 2.10 \[NEW\] defaults (DECISIONS.md 22), None = unset and pending.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ResidentsConfig {
    pub flats_per_floor: Option<u32>,
    /// Mean household size (sampled by society).
    pub per_flat_mean: Option<f64>,
}

/// Places: hiding spots, cover and opening hours per kind. s09 2.10 / 8.4 \[NEW\] defaults (DECISIONS.md 22);
/// an empty map = unset and pending, without a gap: opening hours then fall back to the shift span (s09 3.7), hiding
/// spots and cover stay None.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct PlacesConfig {
    pub hide_spots: BTreeMap<PlaceKind, u32>,
    pub cover: BTreeMap<PlaceKind, f64>,
    /// Opening (from_h, to_h) per kind.
    pub hours: BTreeMap<PlaceKind, (u32, u32)>,
}

/// A transport line kind.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TransportMode {
    pub kmh: Option<f64>,
    pub capacity: Option<u32>,
    pub interval_min: Option<u32>,
    pub first_min: Option<u32>,
    pub last_min: Option<u32>,
    /// Fare as permille of monthly income.
    pub fare_permille: Option<u32>,
}

/// Transport (s09 2.10 \[NEW\] defaults).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct TransportConfig {
    pub modes: BTreeMap<String, TransportMode>,
}

/// SpaceConfig lives in WorldConfig (C3); each crate reads its keys.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct SpaceConfig {
    pub layout: LayoutConfig,
    pub places: PlacesConfig,
    pub transport: TransportConfig,
    pub residents: ResidentsConfig,
}

/// Environment link.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct EnvConfig {
    /// Rain in the moist window that makes earth mud, mm. Unset by default: s01 3.9 records the owner
    /// decision "no value" (it needs soil texture: clay/sand share, porosity, unsaturated K), so with None
    /// `Surface::Mud` is never produced from rain and a gap is logged; s01 3.19 lists it as unset. The
    /// s09 2.10 table's 5 mm is only a proposal and may be set per world.
    pub mud_rain_mm: Option<f64>,
}

/// Fire.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct FireConfig {
    pub crackle_db_1m: Option<f64>,
}

/// \[NEW\] \[unverified\] Smallest size of the grain demand elasticity. The drought price is
/// (1 - loss)^(1/e) with a loss of up to 0.95: below about 0.0042 it overflows to infinity, and a ledger
/// with such a price cannot be saved.
pub const MIN_GRAIN_ELASTICITY: f64 = 0.01;

/// Hazards.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct HazardsConfig {
    /// Negative, at most -`MIN_GRAIN_ELASTICITY`.
    pub grain_demand_elasticity: Option<f64>,
}

/// Offscreen daily life.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct OffscreenConfig {
    pub care: CareLevel,
    pub nutrition: f64,
    pub offscreen_fed: bool,
}

/// World-level law defaults (per-society law lives in the society crate).
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct LawConfig {
    pub death_penalty: Option<bool>,
    /// 0..1.
    pub fine_share: Option<f64>,
}

/// Scene tunables.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct SceneConfig {
    /// Shares of the day: night/morning, morning/day, day/evening, evening/night.
    pub day_phase_bounds: [f64; 4],
    /// Fight, water, chase moment, s (C5).
    pub step_s: f64,
    /// Calm scene moment, s (C5).
    pub calm_step_s: f64,
    pub can_min: usize,
    pub can_max: usize,
}

/// The world config.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct WorldConfig {
    pub body: BodyConfig,
    pub perception: PerceptionConfig,
    pub fight: FightConfig,
    pub space: SpaceConfig,
    pub env: EnvConfig,
    pub fire: FireConfig,
    pub hazards: HazardsConfig,
    pub daily: OffscreenConfig,
    pub law: LawConfig,
    pub scene: SceneConfig,
    pub tech: TechConfig,
}

/// Dotted Python keys -> field paths (for importing old settings).
pub const KEY_MAP: &[(&str, &str)] = &[
    ("layout.floors.town", "space.layout.floors_town"),
    ("layout.floors.big_city", "space.layout.floors_big_city"),
    ("residents.flats_per_floor", "space.residents.flats_per_floor"),
    ("residents.per_flat", "space.residents.per_flat_mean"),
    ("places.hide_spots", "space.places.hide_spots"),
    ("places.cover", "space.places.cover"),
    ("public.hours", "space.places.hours"),
    ("transport.kmh", "space.transport.modes.*.kmh"),
    ("transport.capacity", "space.transport.modes.*.capacity"),
    ("transport.interval_min", "space.transport.modes.*.interval_min"),
    ("transport.first_min", "space.transport.modes.*.first_min"),
    ("transport.last_min", "space.transport.modes.*.last_min"),
    ("transport.fare_permille", "space.transport.modes.*.fare_permille"),
    ("envlink.mud_rain_mm", "env.mud_rain_mm"),
    ("fire.crackle_db_1m", "fire.crackle_db_1m"),
    ("hazards.grain_demand_elasticity", "hazards.grain_demand_elasticity"),
    ("law.death", "law.death_penalty"),
    ("law.fine_share", "law.fine_share"),
    ("daily.care", "daily.care"),
    ("daily.nutrition", "daily.nutrition"),
    ("daily.offscreen_fed", "daily.offscreen_fed"),
    ("scene.day_phase_bounds", "scene.day_phase_bounds"),
    ("body.substances", "body.substances"),
    ("body.threat_kinds", "body.threat_kinds"),
];

/// The place of a bare world: a world without a planet has no source for these values, so they are owner
/// settings, and the `Default` below is the only place where the engine keeps them. A world with a planet
/// never reads this record.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct BarePlace {
    /// Gravity and air of the place.
    pub physics: PlacePhysics,
    /// Sunlight above the air on a surface facing the sun, W/m2.
    pub sun_w_m2: f64,
    /// Height of the sun by day, degrees above the horizon.
    pub sun_elev_deg: f64,
    /// Radius of the ground's curvature (distance to the horizon, map distances), m.
    pub radius_m: f64,
    /// Latitude, degrees.
    pub lat: f64,
    /// Longitude, degrees.
    pub lon: f64,
    /// Length of the day, minutes.
    pub day_min: u32,
    /// Length of the year, s.
    pub year_s: f64,
    /// Day of the year (from 0) of the northern spring equinox.
    pub spring_equinox_day: f64,
}

impl Default for BarePlace {
    /// Values of the Earth, the ground a bare world stands on until its owner sets another.
    fn default() -> Self {
        BarePlace {
            physics: PlacePhysics {
                gravity_ms2: we_core::units::G0, // standard gravity
                pressure_bar: 1.01325,           // standard atmosphere at sea level
                o2_bar: 0.2095,                  // partial pressure of oxygen
                r_dry: 287.05,                   // gas constant of dry N2/O2/Ar air
                cp_j_kg_k: 1005.0,               // heat capacity of dry air
            },
            sun_w_m2: 1361.0,                          // solar constant
            sun_elev_deg: 30.0,                        // a middling daytime sun
            radius_m: we_core::units::R_EARTH_M,       // mean radius
            lat: 45.0,                                 // middle northern latitude
            lon: 10.0,                                 // no meaning: a bare world has no other places
            day_min: 1440,                             // 24 h
            year_s: 365.0 * 86_400.0,                  // 365 days of 24 h
            spring_equinox_day: 79.0,                  // 21 March counted from 1 January
        }
    }
}

impl Record for BarePlace {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.nested(&self.physics);
        e.nonneg("bare_place.sun_w_m2", self.sun_w_m2);
        e.range("bare_place.sun_elev_deg", self.sun_elev_deg, -90.0, 90.0);
        e.positive("bare_place.radius_m", self.radius_m);
        e.range("bare_place.lat", self.lat, -90.0, 90.0);
        e.range("bare_place.lon", self.lon, -180.0, 180.0);
        e.rule(self.day_min == 0, "bare_place.day_min", "a day has a length");
        e.positive("bare_place.year_s", self.year_s);
        e.nonneg("bare_place.spring_equinox_day", self.spring_equinox_day);
        e.rule(
            self.day_min > 0 && self.year_s > 0.0 && self.spring_equinox_day * f64::from(self.day_min) * 60.0 >= self.year_s,
            "bare_place.spring_equinox_day",
            "the equinox lies within the year",
        );
        e.finish()
    }
}

/// Provenance of config sections (for 'we config --pending' reports).
pub const PROVENANCE: &[(&str, Provenance)] = &[
    ("body", Provenance::Proposed),
    ("body.breath_group_s", Provenance::Sourced("Hixon 1973")),
    ("body.cold_hand_grip", Provenance::Sourced("Heus 1995")),
    ("body.wake_db", Provenance::Sourced("Bruck 2001; Busby 1994")),
    ("body.required_cof", Provenance::Sourced("Redfern 2001")),
    ("body.starve_mods.strength", Provenance::Sourced("Keys 1950")),
    ("body.swim_depth_frac", Provenance::Sourced("Drillis & Contini 1966")),
    ("perception", Provenance::Proposed),
    ("fight", Provenance::Proposed),
    ("space", Provenance::Proposed),
    ("daily", Provenance::Proposed),
    ("scene.step_s", Provenance::Decided),
    ("scene.calm_step_s", Provenance::Decided),
    ("tech", Provenance::Decided),
];

#[cfg(test)]
mod tests;

mod body_settings;

mod world_settings;
pub use world_settings::*;
