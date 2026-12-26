//! 'WorldConfig' (s01 3.19): one immutable, serde-loadable config passed by reference to every subsystem.
//! Rules: a Python *proposed* value is the 'Default' (provenance Proposed); a key with no value is an
//! 'Option' = None and the mechanic that needs it returns a 'Gap'; dotted Python keys map to field paths
//! through 'KEY_MAP'; no runtime mutation.

use crate::genesis::TechConfig;
use crate::scales::*;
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
impl Default for ActionSeconds {
    fn default() -> Self {
        ActionSeconds { take: 1.0, hand_over: 1.5, dive: 2.0, pressure_bandage: 60.0, tourniquet: 30.0 }
    }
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

impl Default for BodyConfig {
    fn default() -> Self {
        use Breath as B;
        use FearState as F;
        BodyConfig {
            action_s: ActionSeconds::default(),
            arousal_fear_level: [(F::Steady, 0.0), (F::Shaken, 0.7), (F::Panic, 0.9)].into_iter().collect(),
            arousal_fear_mods: [
                (F::Steady, FearMods { modifier: 0, disadvantage: 0, flee: false, speech: 1.0 }),
                (F::Shaken, FearMods { modifier: -10, disadvantage: 0, flee: false, speech: 0.8 }),
                (F::Panic, FearMods { modifier: -25, disadvantage: 1, flee: true, speech: 0.4 }),
            ]
            .into_iter()
            .collect(),
            arousal_fear_seconds: [(F::Steady, 0.0), (F::Shaken, 30.0), (F::Panic, 120.0)].into_iter().collect(),
            arousal_fine_at: (0.6, 0.3),
            arousal_hr_peak: 185.0,
            arousal_hr_rest: 70.0,
            arousal_pain_suppress_max: 0.5,
            arousal_rise_tau_s: 5.0,
            arousal_sense_at_tunnel: 0.3,
            arousal_speech_drop: 0.5,
            arousal_speech_from: 0.5,
            arousal_tremor_from: 0.6,
            arousal_vent_add_max: 15.0,
            arousal_yd_opt: 0.4,
            arousal_yd_k: 1.0,
            backward_of_walk: 0.6,
            breath_easy_of_vt: 0.75,
            breath_group_s: [(B::Even, 4.0), (B::Quickened, 2.0), (B::Heavy, 0.8), (B::Gasping, 0.3), (B::None, 0.0)].into_iter().collect(),
            breath_w_fracs: (0.2, 0.02),
            carry_max_of_force: 2.0,
            cda_tow_m2: 0.06,
            cold_hand_grip: vec![(25.0, 1.0), (15.0, 0.85), (10.0, 0.7), (5.0, 0.5), (0.0, 0.3)],
            conserve_from_pct: 1.0,
            crush_loc_s: 30.0,
            crush_death_s: 360.0,
            dark_speed: vec![(1.0, 0.45), (10.0, 0.75), (50.0, 1.0)],
            dehyd_mods: DehydMods { endurance: (1.0, 0.06), cognition: (2.0, 0.04), strength: (3.0, 0.03), speed: (2.0, 0.03), floor: 0.2 },
            density: 1000.0,
            depriv: Depriv { from_h: 16.0, reaction_per_h: 0.025, cognition_per_h: 0.015, cognition_floor: 0.4, inertia_cognition: 0.3 },
            diarrhea_ml: 250.0,
            vomit_ml: 300.0,
            drag_mu: smap(&[
                ("asphalt", 0.6),
                ("road", 0.6),
                ("floor", 0.4),
                ("soil", 0.55),
                ("grass", 0.45),
                ("wet_grass", 0.35),
                ("mud", 0.4),
                ("snow", 0.15),
                ("ice", 0.05),
                ("wet_ice", 0.03),
                ("sand", 0.65),
                ("stones", 0.6),
                ("riverbed", 0.5),
                ("bog", 0.5),
            ]),
            draw_s: smap(&[("hand", 0.0), ("belt", 1.0), ("sheath", 1.5), ("holster", 1.5), ("back", 3.0), ("bag", 8.0)]),
            drowsy_sign: 0.5,
            eta_snow_mud: smap(&[("mud", 1.8), ("snow", 1.6), ("deep_snow", 2.5), ("stones", 1.3), ("riverbed", 1.5)]),
            exhaust_w_steps: [0.75, 0.5, 0.3, 0.15, 0.05],
            fever_c: FeverC { infected: 1.5, sepsis: 2.5 },
            fit_from_met: (2.5, 4.0, 0.25),
            frost_grades: (1.0, 2.0, 4.0),
            gear_density: 2500.0,
            grip_recover_tau_s: 120.0,
            heal_care_factor: [(CareLevel::None, 1.3), (CareLevel::Basic, 1.0), (CareLevel::Good, 0.85)].into_iter().collect(),
            heal_infected_slow: 0.3,
            hot_core_c: 38.5,
            ice_speed: Gaits { walk: 0.65, run: 0.5, sprint: 0.4 },
            inertia_min: [(SleepStage::N1, 5.0), (SleepStage::N2, 15.0), (SleepStage::N3, 30.0), (SleepStage::Rem, 10.0)].into_iter().collect(),
            infection: Infection { burn_mult: 2.0, cap: 0.95, dirty_water_mult: 3.0, sev_ref: 2.0, untreated_mult: 3.0, window_days: 5.0 },
            involuntary: Involuntary { from: 800.0, span: 400.0, lying: 1.0, sitting: 0.6, standing: 0.2, moving: 0.05 },
            load_floor: 0.15,
            manual_floor: 0.05,
            max_pullers: 4,
            max_volume_by_breath: Breath::ALL.iter().map(|b| (*b, b.max_volume())).collect(),
            old_wound_rate: OldWoundRate { normal: 0.1, risk: 0.35 },
            rcp_share: 0.55,
            reaction_cog_floor: 0.05,
            recovery_breath_frac: 0.7,
            required_cof: Gaits { walk: 0.2, run: 0.35, sprint: 0.5 },
            rise_load: 1.0,
            run_of_sprint: 0.42,
            rush_m: 5.0,
            sepsis_after_days: 5.0,
            sepsis_death_day: 0.05,
            shallow_lying_m: 0.25,
            shiver_grades: (0.0, 1.0 / 3.0, 2.0 / 3.0),
            sleep_quality: SleepQuality { ground: 0.85, cold_per_c: 0.25, pain_per_100: 0.6, noise_from_db: 45.0, noise_per_db: 0.02, floor: 0.1 },
            slip_k: 0.2,
            slip_share: vec![(-1, 0.1), (-2, 0.3), (-3, 0.6)],
            speech_by_lang: BTreeMap::new(),
            speak_duty: [(B::Even, 0.9), (B::Quickened, 0.6), (B::Heavy, 0.3), (B::Gasping, 0.1), (B::None, 0.0)].into_iter().collect(),
            speech_mults: SpeechMults {
                chest_wound: [0.85, 0.6, 0.3, 0.1],
                neck: [0.8, 0.5, 0.15, 0.0],
                head: [0.9, 0.7, 0.4, 0.0],
                shock: [1.0, 0.95, 0.8, 0.5, 0.2],
                fear_from: 600.0,
                fear_floor: 0.5,
                shiver: [1.0, 0.9, 0.7, 0.4],
                bac_per_permille: 0.15,
                bac_floor: 0.3,
                pain_from: 40.0,
                pain_floor: 0.6,
            },
            starve_mods: StarveMods { strength: 1.2, endurance: 2.0, speed: 1.0, cognition: 0.3, floor: 0.1 },
            substance_event_at: 0.5,
            substances: None,
            swim_depth_frac: crate::env::SWIM_DEPTH_FRAC,
            swim_head_out_share: 0.5,
            swim_ms: [0.0, 0.3, 0.8, 1.2],
            swim_odds: SwimOdds { near_water: 0.8, far: 0.15, fisher: 0.95, sailor: 0.95 },
            swim_speed_anchors: vec![(0.0, 0.0), (10.0, 0.2), (30.0, 0.6), (60.0, 1.0), (100.0, 1.6)],
            syl_per_s: 5.0,
            threat_kinds: None,
            tow_swim_skill: 45,
            volume_air: [(Volume::Whisper, 0.7), (Volume::Undertone, 1.0), (Volume::Normal, 1.0), (Volume::Loud, 0.8), (Volume::Shout, 0.6)].into_iter().collect(),
            w_mods_floor: 0.6,
            w_mods_knee: 0.3,
            wake_adj: WakeAdj { child_db: 15.0, child_age: 15.0, debt_db: 3.0, bac_db: 8.0, meaningful_db: -10.0, slope_db: 5.0, ambient_mask: 10.0 },
            wake_db: [(SleepStage::N1, 40.0), (SleepStage::N2, 55.0), (SleepStage::N3, 75.0), (SleepStage::Rem, 60.0)].into_iter().collect(),
            width_of_height: 0.2,
            word_syl: 2.4,
        }
    }
}

fn monotone(xs: &[(f64, f64)], ascending: bool) -> bool {
    xs.windows(2).all(|w| if ascending { w[0].0 < w[1].0 } else { w[0].0 > w[1].0 })
}

impl BodyConfig {
    /// The default speech rate (s01 8.7 default entry).
    pub fn speech_rate(&self) -> crate::perception::SpeechRate {
        crate::perception::SpeechRate { syl_per_s: self.syl_per_s, word_syl: self.word_syl }
    }
    /// Speech rates per language with the default entry.
    pub fn speech_rates(&self) -> crate::perception::SpeechRates {
        crate::perception::SpeechRates { default: self.speech_rate(), by_lang: self.speech_by_lang.clone() }
    }
    /// Skill 0..100 that gives `speed_ms` in still water at full effort: inverse of swim_speed_anchors
    /// (Python swim.skill_of_speed), rounded to 0.1.
    pub fn skill_of_speed(&self, speed_ms: f64) -> f64 {
        let pts = &self.swim_speed_anchors;
        let Some(first) = pts.first() else { return 0.0 };
        if speed_ms <= first.1 {
            return first.0;
        }
        for w in pts.windows(2) {
            let ((x0, y0), (x1, y1)) = (w[0], w[1]);
            if speed_ms <= y1 {
                if y1 <= y0 {
                    return x0;
                }
                return ((x0 + (x1 - x0) * (speed_ms - y0) / (y1 - y0)) * 10.0).round() / 10.0;
            }
        }
        pts[pts.len() - 1].0
    }
    /// Swim level 0..=3 (swim_ms) -> unified skill 0..100 (Python swim.skill_of_level).
    pub fn skill_of_level(&self, level: usize) -> u8 {
        let v = self.swim_ms[level.min(self.swim_ms.len() - 1)];
        self.skill_of_speed(v).round().clamp(0.0, 100.0) as u8
    }
}

impl Validate for BodyConfig {
    fn validate(&self) -> Vec<ConfigError> {
        let mut e = Vec::new();
        for r in std::iter::once(self.speech_rate()).chain(self.speech_by_lang.values().copied()) {
            rules::range(&mut e, "body.syl_per_s", r.syl_per_s, crate::perception::SPEECH_RATE_MIN, crate::perception::SPEECH_RATE_MAX);
            rules::range(&mut e, "body.word_syl", r.word_syl, 1.0, 10.0);
        }
        let a = &self.action_s;
        for x in [a.take, a.hand_over, a.dive, a.pressure_bandage, a.tourniquet] {
            rules::range(&mut e, "body.action_s", x, 0.0, 86_400.0);
        }
        for x in self.arousal_fear_level.values() {
            rules::share(&mut e, "body.arousal_fear_level", *x);
        }
        let lv: Vec<f64> = FearState::ALL.iter().filter_map(|f| self.arousal_fear_level.get(f).copied()).collect();
        if lv.windows(2).any(|w| w[0] > w[1]) {
            e.push(ConfigError::new("body.arousal_fear_level", InvalidReason::Other("not ascending")));
        }
        // [NEW] A state without a level has no arousal floor; without the panic one a mostly
        // survivable hazard never reaches the flee threshold (a threat that reaches it by itself needs no panic).
        if lv.len() < FearState::ALL.len() {
            e.push(ConfigError::new("body.arousal_fear_level", InvalidReason::Other("a fear state has no level")));
        }
        for m in self.arousal_fear_mods.values() {
            rules::share(&mut e, "body.arousal_fear_mods.speech", m.speech);
        }
        for x in [self.arousal_fine_at.0, self.arousal_fine_at.1, self.arousal_pain_suppress_max, self.arousal_sense_at_tunnel, self.arousal_speech_drop, self.arousal_speech_from, self.arousal_tremor_from, self.arousal_yd_opt] {
            rules::share(&mut e, "body.arousal", x);
        }
        if !(self.arousal_hr_rest > 0.0 && self.arousal_hr_peak > self.arousal_hr_rest && self.arousal_hr_peak.is_finite()) {
            e.push(ConfigError::new("body.arousal_hr_peak", InvalidReason::Other("peak > rest > 0")));
        }
        for x in [self.arousal_rise_tau_s, self.carry_max_of_force, self.cda_tow_m2, self.density, self.gear_density, self.grip_recover_tau_s, self.syl_per_s, self.word_syl, self.rush_m] {
            rules::positive(&mut e, "body.positive", x);
        }
        for x in [self.backward_of_walk, self.breath_easy_of_vt, self.drowsy_sign, self.heal_infected_slow, self.load_floor, self.manual_floor, self.rcp_share, self.reaction_cog_floor, self.recovery_breath_frac, self.run_of_sprint, self.substance_event_at, self.swim_depth_frac, self.swim_head_out_share, self.w_mods_floor, self.w_mods_knee, self.width_of_height, self.slip_k, self.sepsis_death_day] {
            rules::share(&mut e, "body.share", x);
        }
        // [NEW] A swim threshold at or below hip height would make people swim in waist-deep water.
        if !(self.swim_depth_frac > crate::env::BODY_FRACTIONS.hip && self.swim_depth_frac <= 1.0) {
            e.push(ConfigError::new("body.swim_depth_frac", InvalidReason::Other("must be in (hip 0.53, 1]")));
        }
        for (_, v) in &self.cold_hand_grip {
            rules::share(&mut e, "body.cold_hand_grip", *v);
        }
        if !monotone(&self.cold_hand_grip, false) {
            e.push(ConfigError::new("body.cold_hand_grip", InvalidReason::Other("temperatures not descending")));
        }
        if !monotone(&self.dark_speed, true) {
            e.push(ConfigError::new("body.dark_speed", InvalidReason::Other("lux not ascending")));
        }
        if !monotone(&self.swim_speed_anchors, true) || self.swim_speed_anchors.windows(2).any(|w| w[0].1 > w[1].1) {
            e.push(ConfigError::new("body.swim_speed_anchors", InvalidReason::Other("not monotone")));
        }
        if self.exhaust_w_steps.windows(2).any(|w| w[0] <= w[1]) {
            e.push(ConfigError::new("body.exhaust_w_steps", InvalidReason::Other("not descending")));
        }
        if self.swim_ms.windows(2).any(|w| w[0] > w[1]) {
            e.push(ConfigError::new("body.swim_ms", InvalidReason::Other("not ascending")));
        }
        for v in self.drag_mu.values().chain(self.draw_s.values()).chain(self.eta_snow_mud.values()) {
            rules::range(&mut e, "body.tables", *v, 0.0, 100.0);
        }
        for v in self.breath_group_s.values().chain(self.heal_care_factor.values()).chain(self.inertia_min.values()).chain(self.wake_db.values()) {
            rules::range(&mut e, "body.tables", *v, 0.0, 1e4);
        }
        for v in self.speak_duty.values().chain(self.volume_air.values()) {
            rules::range(&mut e, "body.tables", *v, 0.0, 2.0);
        }
        for (_, v) in &self.slip_share {
            rules::share(&mut e, "body.slip_share", *v);
        }
        let s = &self.speech_mults;
        for v in s.chest_wound.iter().chain(&s.neck).chain(&s.head).chain(&s.shock).chain(&s.shiver) {
            rules::share(&mut e, "body.speech_mults", *v);
        }
        rules::share(&mut e, "body.speech_mults.fear_floor", s.fear_floor);
        rules::share(&mut e, "body.speech_mults.bac_floor", s.bac_floor);
        rules::share(&mut e, "body.speech_mults.pain_floor", s.pain_floor);
        rules::share(&mut e, "body.infection.cap", self.infection.cap);
        if let Some(t) = &self.substances {
            use crate::validate::Record;
            if !t.errors().is_empty() {
                e.push(ConfigError::new("body.substances", InvalidReason::Other("invalid substance table")));
            }
        }
        if let Some(t) = &self.threat_kinds {
            for (k, v) in t {
                if k.trim().is_empty() {
                    e.push(ConfigError::new("body.threat_kinds", InvalidReason::Empty));
                }
                if *v > 100 {
                    e.push(ConfigError::new("body.threat_kinds", InvalidReason::OutOfRange { lo: 0.0, hi: 100.0, got: f64::from(*v) }));
                }
            }
        }
        if self.tow_swim_skill > crate::fight::SWIM_SKILL_MAX {
            e.push(ConfigError::new("body.tow_swim_skill", InvalidReason::OutOfRange { lo: 0.0, hi: 100.0, got: f64::from(self.tow_swim_skill) }));
        }
        e
    }
    fn pending(&self) -> Vec<PendingKey> {
        let mut p = Vec::new();
        if self.substances.is_none() {
            p.push(PendingKey { key: "body.substances", why: "drinks, drugs, herbs and poisons: load from a world data file" });
        }
        if self.threat_kinds.is_none() {
            p.push(PendingKey { key: "body.threat_kinds", why: "threat 0..100 by kind (weapon aimed, ...) for arousal" });
        }
        p
    }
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
impl Default for PerceptionConfig {
    fn default() -> Self {
        PerceptionConfig {
            attention_carry_bonus: 0.5,
            attention_class: [("threat", 6u8), ("focus", 5), ("moving", 4), ("addressed", 3), ("named", 3), ("familiar", 2), ("new", 1)].iter().map(|(k, v)| ((*k).to_string(), *v)).collect(),
            meets_by_relation: 10,
            recog_close_div: 200.0,
        }
    }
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
impl Default for FightConfig {
    fn default() -> Self {
        let dv = [
            ("strike", "strike"),
            ("shove", "strike"),
            ("guard", "guard"),
            ("step", "rush"),
            ("run", "rush"),
            ("drag", "drag_1m"),
            ("bandage", "bandage"),
            ("tourniquet", "tourniquet"),
            ("stand", "stand"),
            ("grab", "take"),
            ("signal", "syllable"),
            ("swim", "whole_step"),
            ("draw_weapon", "draw_weapon"),
            ("stow_weapon", "stow_weapon"),
        ];
        FightConfig {
            defense_dis_ranged_as_advantage: 1,
            duration_verbs: dv.iter().map(|(a, b)| ((*a).to_string(), (*b).to_string())).collect(),
            self_wound_lethality: [0.0, 0.05, 0.15, 0.35, 0.6, 0.9],
            round_s: crate::fight::ROUND_S,
        }
    }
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
impl Default for LayoutConfig {
    fn default() -> Self {
        LayoutConfig { floors_town: Some(5), floors_big_city: Some(9) }
    }
}

/// Residents of buildings. s09 2.10 \[NEW\] defaults (DECISIONS.md 22), None = unset and pending.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ResidentsConfig {
    pub flats_per_floor: Option<u32>,
    /// Mean household size (sampled by society).
    pub per_flat_mean: Option<f64>,
}
impl Default for ResidentsConfig {
    fn default() -> Self {
        ResidentsConfig { flats_per_floor: Some(4), per_flat_mean: Some(2.5) }
    }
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
impl Default for PlacesConfig {
    fn default() -> Self {
        use PlaceKind::*;
        // s09 [NEW] defaults list (§8.4 proposals). Field and Forest are absent on purpose: their cover comes from
        // the biome canopy and hide = floor(area/1e4 * STEMS_PER_HA * cover) (s09 3.1.9), computed by we-space.
        let table: [(PlaceKind, u32, f64); 13] = [
            (Room, 2, 0.2),
            (Hall, 1, 0.1),
            (Stairs, 1, 0.1),
            (Yard, 4, 0.3),
            (Street, 10, 0.1),
            (Shop, 4, 0.2),
            (Cafe, 6, 0.3),
            (Market, 30, 0.4),
            (Station, 10, 0.2),
            (Pier, 6, 0.2),
            (Clinic, 4, 0.2),
            (Work, 6, 0.3),
            (Water, 0, 0.0),
        ];
        PlacesConfig {
            hide_spots: table.iter().map(|(k, h, _)| (*k, *h)).collect(),
            cover: table.iter().map(|(k, _, c)| (*k, *c)).collect(),
            hours: [(PlaceKind::Station, (5, 24)), (PlaceKind::Market, (6, 14)), (PlaceKind::Clinic, (8, 18))].into_iter().collect(),
        }
    }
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
impl Default for TransportConfig {
    fn default() -> Self {
        let m = |kmh: Option<f64>, cap: u32, sched: Option<(u32, u32, u32)>, fare: Option<u32>| TransportMode {
            kmh,
            capacity: Some(cap),
            interval_min: sched.map(|s| s.0),
            first_min: sched.map(|s| s.1),
            last_min: sched.map(|s| s.2),
            fare_permille: fare,
        };
        TransportConfig {
            modes: [
                ("bus", m(Some(20.0), 60, Some((15, 330, 1380)), Some(1))),
                ("train", m(None, 600, Some((60, 300, 1380)), Some(5))),
                ("ferry", m(Some(15.0), 100, Some((60, 360, 1260)), Some(3))),
                ("boat", m(Some(5.0), 4, None, None)),
                ("cart", m(None, 4, None, None)),
            ]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
        }
    }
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
impl Default for EnvConfig {
    fn default() -> Self {
        EnvConfig { mud_rain_mm: None }
    }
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

/// The only copy of the hazard key rules: `WorldConfig` and the hazard engine's own parameters both call it.
impl Validate for HazardsConfig {
    fn validate(&self) -> Vec<ConfigError> {
        let mut e = Vec::new();
        if let Some(x) = self.grain_demand_elasticity {
            if !(x.is_finite() && x < 0.0) {
                e.push(ConfigError::new("hazards.grain_demand_elasticity", InvalidReason::Other("finite and negative")));
            } else if x > -MIN_GRAIN_ELASTICITY {
                e.push(ConfigError::new("hazards.grain_demand_elasticity", InvalidReason::Other("at most -0.01")));
            }
        }
        e
    }
    fn pending(&self) -> Vec<PendingKey> {
        let mut p = Vec::new();
        if self.grain_demand_elasticity.is_none() {
            p.push(PendingKey { key: "hazards.grain_demand_elasticity", why: "grain price response to famine" });
        }
        p
    }
}

/// Offscreen daily life.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct OffscreenConfig {
    pub care: CareLevel,
    pub nutrition: f64,
    pub offscreen_fed: bool,
}
impl Default for OffscreenConfig {
    fn default() -> Self {
        OffscreenConfig { care: CareLevel::Basic, nutrition: 1.0, offscreen_fed: true }
    }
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
impl Default for SceneConfig {
    fn default() -> Self {
        SceneConfig { day_phase_bounds: [0.2, 0.3, 0.7, 0.8], step_s: crate::scene::DEFAULT_STEP_S, calm_step_s: crate::scene::DEFAULT_CALM_STEP_S, can_min: crate::scene::CAN_MIN, can_max: crate::scene::CAN_MAX }
    }
}

impl SceneConfig {
    /// Day part of a share of the local day [0, 1).
    pub fn day_part(&self, share: f64) -> DayPart {
        let b = self.day_phase_bounds;
        if share < b[0] || share >= b[3] {
            DayPart::Night
        } else if share < b[1] {
            DayPart::Morning
        } else if share < b[2] {
            DayPart::Day
        } else {
            DayPart::Evening
        }
    }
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

impl Validate for WorldConfig {
    fn validate(&self) -> Vec<ConfigError> {
        let mut e = self.body.validate();
        rules::range(&mut e, "perception.attention_carry_bonus", self.perception.attention_carry_bonus, 0.0, 10.0);
        rules::positive(&mut e, "perception.recog_close_div", self.perception.recog_close_div);
        for x in self.fight.self_wound_lethality {
            rules::share(&mut e, "fight.self_wound_lethality", x);
        }
        if self.fight.self_wound_lethality.windows(2).any(|w| w[0] > w[1]) {
            e.push(ConfigError::new("fight.self_wound_lethality", InvalidReason::Other("not ascending")));
        }
        rules::positive(&mut e, "fight.round_s", self.fight.round_s);
        if let Some(x) = self.space.residents.per_flat_mean {
            rules::positive(&mut e, "space.residents.per_flat_mean", x);
        }
        for v in self.space.places.cover.values() {
            rules::share(&mut e, "space.places.cover", *v);
        }
        for (a, b) in self.space.places.hours.values() {
            if a >= b || *b > 24 {
                e.push(ConfigError::new("space.places.hours", InvalidReason::Other("0 <= from < to <= 24")));
            }
        }
        for m in self.space.transport.modes.values() {
            if let Some(k) = m.kmh {
                rules::positive(&mut e, "space.transport.kmh", k);
            }
            if let (Some(f), Some(l)) = (m.first_min, m.last_min) {
                if f > l || l > 1440 {
                    e.push(ConfigError::new("space.transport.last_min", InvalidReason::Other("first <= last <= 1440")));
                }
            }
            if m.interval_min == Some(0) {
                e.push(ConfigError::new("space.transport.interval_min", InvalidReason::Negative));
            }
        }
        if let Some(x) = self.env.mud_rain_mm {
            rules::positive(&mut e, "env.mud_rain_mm", x);
        }
        if let Some(x) = self.fire.crackle_db_1m {
            rules::range(&mut e, "fire.crackle_db_1m", x, 0.0, 200.0);
        }
        e.extend(self.hazards.validate());
        rules::range(&mut e, "daily.nutrition", self.daily.nutrition, 0.0, 2.0);
        if let Some(x) = self.law.fine_share {
            rules::share(&mut e, "law.fine_share", x);
        }
        let b = self.scene.day_phase_bounds;
        for x in b {
            rules::share(&mut e, "scene.day_phase_bounds", x);
        }
        if b.windows(2).any(|w| w[0] >= w[1]) {
            e.push(ConfigError::new("scene.day_phase_bounds", InvalidReason::Other("strictly ascending")));
        }
        rules::positive(&mut e, "scene.step_s", self.scene.step_s);
        rules::positive(&mut e, "scene.calm_step_s", self.scene.calm_step_s);
        if self.scene.can_min == 0 || self.scene.can_min > self.scene.can_max {
            e.push(ConfigError::new("scene.can_min", InvalidReason::Other("1 <= can_min <= can_max")));
        }
        if !self.tech.errors().is_empty() {
            e.push(ConfigError::new("tech", InvalidReason::Other("invalid tech config")));
        }
        e
    }
    fn pending(&self) -> Vec<PendingKey> {
        let mut p = self.body.pending();
        p.extend(self.hazards.pending());
        let mut add = |none: bool, key: &'static str, why: &'static str| {
            if none {
                p.push(PendingKey { key, why });
            }
        };
        add(self.space.layout.floors_town.is_none(), "space.layout.floors_town", "storeys of town buildings");
        add(self.space.layout.floors_big_city.is_none(), "space.layout.floors_big_city", "storeys of big-city buildings");
        add(self.space.residents.flats_per_floor.is_none(), "space.residents.flats_per_floor", "flats per storey");
        add(self.space.residents.per_flat_mean.is_none(), "space.residents.per_flat_mean", "household size");
        add(self.space.places.hide_spots.is_empty(), "space.places.hide_spots", "hiding spots per place kind (s09 table 8.4)");
        add(self.space.places.cover.is_empty(), "space.places.cover", "cover share per place kind (s09 table 8.4)");
        add(self.space.places.hours.is_empty(), "space.places.hours", "opening hours of public places");
        add(self.space.transport.modes.is_empty(), "space.transport.modes", "transport speeds, seats, schedules and fares");
        add(self.env.mud_rain_mm.is_none(), "env.mud_rain_mm", "rain that turns earth to mud");
        add(self.fire.crackle_db_1m.is_none(), "fire.crackle_db_1m", "sound level of a fire at 1 m");
        add(self.law.death_penalty.is_none(), "law.death_penalty", "world default for capital punishment");
        add(self.law.fine_share.is_none(), "law.fine_share", "share of property taken as a fine");
        p.sort_by(|a, b| a.key.cmp(b.key));
        p
    }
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

/// Map an old dotted key; 'body.*' and 'perception.*' keep their path with dots after the section joined by '_'.
pub fn map_key(old: &str) -> Option<String> {
    if let Some((_, new)) = KEY_MAP.iter().find(|(o, _)| *o == old) {
        return Some((*new).to_string());
    }
    for sec in ["body.", "perception.", "fight."] {
        if let Some(rest) = old.strip_prefix(sec) {
            return Some(format!("{sec}{}", rest.replace('.', "_")));
        }
    }
    None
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
mod tests {
    use super::*;

    #[test]
    fn defaults_valid_and_pending() {
        let c = WorldConfig::default();
        assert_eq!(c.validate(), vec![]);
        let keys: Vec<&str> = c.pending().iter().map(|p| p.key).collect();
        for k in ["body.substances", "fire.crackle_db_1m", "hazards.grain_demand_elasticity", "law.death_penalty", "law.fine_share"] {
            assert!(keys.contains(&k), "{k}");
        }
        // s01 3.9 owner decision: no mud-from-rain threshold until a world sets one.
        assert_eq!(c.env.mud_rain_mm, None);
        assert!(keys.contains(&"env.mud_rain_mm"), "env.mud_rain_mm is an unset owner value");
        let set = WorldConfig { env: EnvConfig { mud_rain_mm: Some(5.0) }, ..WorldConfig::default() };
        assert!(set.validate().is_empty() && !set.pending().iter().any(|p| p.key == "env.mud_rain_mm"));
        let bad = WorldConfig { env: EnvConfig { mud_rain_mm: Some(-1.0) }, ..WorldConfig::default() };
        assert!(!bad.validate().is_empty());
        for k in ["space.places.cover", "space.places.hide_spots"] {
            assert!(!keys.contains(&k), "{k} has a default");
        }
        assert_eq!(c.space.places.hide_spots[&PlaceKind::Market], 30);
        assert_eq!(c.space.places.cover[&PlaceKind::Yard], 0.3);
        assert!(!c.space.places.cover.contains_key(&PlaceKind::Forest));
        assert_eq!(c.body.tow_swim_skill, c.body.skill_of_level(2));
        assert_eq!(c.body.skill_of_level(2), 45);
        assert_eq!(c.body.skill_of_speed(0.0), 0.0);
        assert_eq!(c.body.skill_of_speed(9.0), 100.0);
        assert!(keys.windows(2).all(|w| w[0] <= w[1]));
        assert_eq!(c.scene.step_s, 3.0);
        assert_eq!(c.scene.calm_step_s, 60.0);
        assert_eq!(c.body.max_volume_by_breath[&Breath::Heavy], Some(Volume::Loud));
    }

    /// Review fix (spec-mind-perc:F4): every fear state needs its arousal level.
    #[test]
    fn a_fear_state_without_a_level_is_refused() {
        for f in FearState::ALL {
            let mut c = WorldConfig::default();
            assert!(c.body.arousal_fear_level.remove(f).is_some(), "{f:?} has a default");
            assert_eq!(c.validate(), vec![ConfigError::new("body.arousal_fear_level", InvalidReason::Other("a fear state has no level"))], "{f:?}");
        }
    }

    /// DECISIONS.md 22 (spec-society:CON-1): space.layout.*, space.residents.*, space.places.* and space.transport.*
    /// default to the s09 2.10 / 8.4 [NEW] proposals, not to the unset values of the s01 3.19 sketch; unsetting one makes it pending.
    #[test]
    fn space_defaults_follow_s09() {
        use PlaceKind::*;
        let c = WorldConfig::default();
        assert_eq!(c.space.layout, LayoutConfig { floors_town: Some(5), floors_big_city: Some(9) });
        assert_eq!(c.space.residents, ResidentsConfig { flats_per_floor: Some(4), per_flat_mean: Some(2.5) });
        let s09: [(PlaceKind, u32, f64); 13] = [
            (Room, 2, 0.2),
            (Hall, 1, 0.1),
            (Stairs, 1, 0.1),
            (Yard, 4, 0.3),
            (Street, 10, 0.1),
            (Shop, 4, 0.2),
            (Cafe, 6, 0.3),
            (Market, 30, 0.4),
            (Station, 10, 0.2),
            (Pier, 6, 0.2),
            (Clinic, 4, 0.2),
            (Work, 6, 0.3),
            (Water, 0, 0.0),
        ];
        assert_eq!(c.space.places.hide_spots, s09.iter().map(|(k, h, _)| (*k, *h)).collect::<BTreeMap<_, _>>());
        assert_eq!(c.space.places.cover, s09.iter().map(|(k, _, v)| (*k, *v)).collect::<BTreeMap<_, _>>());
        assert_eq!(c.space.places.hours, [(Station, (5, 24)), (Market, (6, 14)), (Clinic, (8, 18))].into_iter().collect::<BTreeMap<_, _>>());
        let line = |kmh, capacity, times: Option<(u32, u32, u32)>, fare_permille| TransportMode {
            kmh,
            capacity,
            interval_min: times.map(|t| t.0),
            first_min: times.map(|t| t.1),
            last_min: times.map(|t| t.2),
            fare_permille,
        };
        let modes = [
            ("bus", line(Some(20.0), Some(60), Some((15, 330, 1380)), Some(1))),
            ("train", line(None, Some(600), Some((60, 300, 1380)), Some(5))),
            ("ferry", line(Some(15.0), Some(100), Some((60, 360, 1260)), Some(3))),
            ("boat", line(Some(5.0), Some(4), None, None)),
            ("cart", line(None, Some(4), None, None)),
        ];
        assert_eq!(c.space.transport.modes, modes.into_iter().map(|(k, m)| (k.to_string(), m)).collect::<BTreeMap<_, _>>());
        let space_keys = [
            "space.layout.floors_town",
            "space.layout.floors_big_city",
            "space.residents.flats_per_floor",
            "space.residents.per_flat_mean",
            "space.places.hide_spots",
            "space.places.cover",
            "space.places.hours",
            "space.transport.modes",
        ];
        let pending: Vec<&str> = c.pending().iter().map(|p| p.key).collect();
        for k in space_keys {
            assert!(!pending.contains(&k), "{k} has an s09 default");
        }
        let mut unset = WorldConfig::default();
        unset.space.layout = LayoutConfig { floors_town: None, floors_big_city: None };
        unset.space.residents = ResidentsConfig { flats_per_floor: None, per_flat_mean: None };
        unset.space.places = PlacesConfig { hide_spots: BTreeMap::new(), cover: BTreeMap::new(), hours: BTreeMap::new() };
        unset.space.transport = TransportConfig { modes: BTreeMap::new() };
        assert_eq!(unset.validate(), vec![]);
        let pending: Vec<&str> = unset.pending().iter().map(|p| p.key).collect();
        for k in space_keys {
            assert!(pending.contains(&k), "{k} unset is pending");
        }
        let back: WorldConfig = serde_json::from_str(&we_core::canon::to_canon_string(&unset).unwrap()).unwrap();
        assert_eq!(back, unset, "an unset space key survives a save");
    }

    #[test]
    fn speech_rates_per_language() {
        use crate::keys::LangId;
        use crate::perception::SpeechRate;
        let mut c = WorldConfig::default();
        assert_eq!(c.body.speech_rate(), SpeechRate::DEFAULT);
        c.body.speech_by_lang.insert(LangId(2), SpeechRate { syl_per_s: 6.5, word_syl: 2.0 });
        assert_eq!(c.validate(), vec![]);
        assert_eq!(c.body.speech_rates().rate(Some(LangId(2))).syl_per_s, 6.5);
        let j = we_core::canon::to_canon_string(&c).unwrap();
        assert_eq!(serde_json::from_str::<WorldConfig>(&j).unwrap(), c);
        c.body.speech_by_lang.insert(LangId(3), SpeechRate { syl_per_s: 40.0, word_syl: 2.0 });
        assert!(c.validate().iter().any(|e| e.key == "body.syl_per_s"));
    }

    #[test]
    fn serde_round_trip_and_unknown_keys() {
        let c = WorldConfig::default();
        let j = we_core::canon::to_canon_string(&c).unwrap();
        let back: WorldConfig = serde_json::from_str(&j).unwrap();
        assert_eq!(back, c);
        let part: WorldConfig = serde_json::from_str(r#"{"law":{"fine_share":0.2}}"#).unwrap();
        assert_eq!(part.law.fine_share, Some(0.2));
        assert_eq!(part.body, BodyConfig::default());
        assert!(serde_json::from_str::<WorldConfig>(r#"{"lawz":{}}"#).is_err());
        assert!(serde_json::from_str::<WorldConfig>(r#"{"law":{"fine":1}}"#).is_err());
    }

    #[test]
    fn validation_catches() {
        let mut c = WorldConfig::default();
        c.hazards.grain_demand_elasticity = Some(0.3);
        c.law.fine_share = Some(1.5);
        c.scene.day_phase_bounds = [0.3, 0.2, 0.7, 0.8];
        c.body.cold_hand_grip.reverse();
        let keys: Vec<&str> = c.validate().iter().map(|e| e.key).collect();
        for k in ["hazards.grain_demand_elasticity", "law.fine_share", "scene.day_phase_bounds", "body.cold_hand_grip"] {
            assert!(keys.contains(&k), "{k}");
        }
    }

    /// The hazard section carries its own rule, and the world config reports exactly what the section reports.
    #[test]
    fn the_hazard_section_validates_itself() {
        let key = "hazards.grain_demand_elasticity";
        let unset = HazardsConfig::default();
        assert_eq!(unset.validate(), vec![]);
        assert_eq!(unset.pending().iter().map(|p| p.key).collect::<Vec<_>>(), [key]);
        for good in [-0.6, -MIN_GRAIN_ELASTICITY] {
            let set = HazardsConfig { grain_demand_elasticity: Some(good) };
            assert!(set.validate().is_empty() && set.pending().is_empty(), "{good}");
        }
        let sign = "finite and negative";
        let size = "at most -0.01";
        for (bad, why) in [(0.0, sign), (0.3, sign), (f64::NAN, sign), (f64::NEG_INFINITY, sign), (-0.001, size), (-1e-300, size)] {
            let hazards = HazardsConfig { grain_demand_elasticity: Some(bad) };
            let errs = hazards.validate();
            assert_eq!(errs, vec![ConfigError::new(key, InvalidReason::Other(why))], "{bad}");
            assert_eq!(WorldConfig { hazards, ..WorldConfig::default() }.validate(), errs, "{bad}");
        }
    }

    #[test]
    fn day_parts_and_keys() {
        let s = SceneConfig::default();
        assert_eq!(s.day_part(0.1), DayPart::Night);
        assert_eq!(s.day_part(0.25), DayPart::Morning);
        assert_eq!(s.day_part(0.5), DayPart::Day);
        assert_eq!(s.day_part(0.75), DayPart::Evening);
        assert_eq!(s.day_part(0.9), DayPart::Night);
        assert_eq!(map_key("law.death").as_deref(), Some("law.death_penalty"));
        assert_eq!(map_key("body.arousal.hr_peak").as_deref(), Some("body.arousal_hr_peak"));
        assert_eq!(map_key("tube.x"), None);
    }
}
