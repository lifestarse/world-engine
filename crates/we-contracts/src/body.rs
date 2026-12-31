//! Body contracts: effort and speech (s01 3.6), body and environment (3.7), harm and wound tiers (3.8).
//! The body subsystem owns the state; these are the values exchanged with it.

use crate::error::ContractError;
use crate::keys::*;
use crate::scales::*;
use crate::simple::SimpleValue;
use crate::validate::{is_default, is_false, Errs, Record};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_core::error::InvalidReason;
use we_core::time::Instant;
use we_core::units::Compass;

/// Engine-only numbers about one body; NEVER given to a controller as numbers. Canonical units
/// (s01 7 B4): pain 0..1, arousal -1..1, blood alcohol g/L.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct BodyView {
    /// None = physics median by age.
    pub mass_kg: Option<f64>,
    /// Height, cm; None = median by age.
    pub cm: Option<f64>,
    pub age: f64,
    pub sex: Option<Sex>,
    /// -1..1.
    pub fitness: f64,
    /// None = derived from effort.
    pub breath: Option<Breath>,
    /// W' share 0..1 (1 = fresh).
    pub w_bal: f64,
    pub wounds: Vec<Wound>,
    pub blood_lost_l: f64,
    /// Blood alcohol, g/L (= permille).
    pub bac_g_l: f64,
    /// 0..1.
    pub pain: f64,
    /// -1..1.
    pub arousal: f64,
    /// Core temperature, C, on the human scale (the real core minus the heat shift of the species).
    pub core_c: f64,
    /// 0 none, 1 light, 2 strong, 3 uncontrolled.
    pub shiver: u8,
    pub hand_c: Option<f64>,
    /// 0..1 grip and fine-motor multiplier from cold and shiver.
    pub hand_function: Option<f64>,
    pub wet: bool,
    pub posture: Posture,
    pub head_under: bool,
    /// Carried load / body mass.
    pub load_frac: f64,
}

impl Default for BodyView {
    fn default() -> BodyView {
        BodyView {
            mass_kg: None,
            cm: None,
            age: 30.0,
            sex: None,
            fitness: 0.0,
            breath: None,
            w_bal: 1.0,
            wounds: Vec::new(),
            blood_lost_l: 0.0,
            bac_g_l: 0.0,
            pain: 0.0,
            arousal: 0.0,
            core_c: 37.0,
            shiver: 0,
            hand_c: None,
            hand_function: None,
            wet: false,
            posture: Posture::Stand,
            head_under: false,
            load_frac: 0.0,
        }
    }
}

impl BodyView {
    /// Blood alcohol in percent (perception scale; BAC_PERMILLE_PER_PERCENT = 10).
    pub fn bac_pct(&self) -> f64 {
        self.bac_g_l / 10.0
    }
    /// Pain on the 0..100 scale of the Python body view.
    pub fn pain_100(&self) -> f64 {
        self.pain * 100.0
    }
    /// Arousal in permille -1000..1000 of the Python body view.
    pub fn arousal_permille(&self) -> f64 {
        self.arousal * 1000.0
    }
}

impl Record for BodyView {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.opt_positive("body.mass_kg", self.mass_kg);
        e.opt_positive("body.cm", self.cm);
        e.nonneg("body.age", self.age);
        e.range("body.fitness", self.fitness, -1.0, 1.0);
        e.share("body.w_bal", self.w_bal);
        e.nonneg("body.blood_lost_l", self.blood_lost_l);
        e.nonneg("body.bac_g_l", self.bac_g_l);
        e.share("body.pain", self.pain);
        e.range("body.arousal", self.arousal, -1.0, 1.0);
        e.range("body.core_c", self.core_c, 10.0, 46.0);
        e.rule(self.shiver > 3, "body.shiver", "0..3");
        e.opt_finite("body.hand_c", self.hand_c);
        e.opt_share("body.hand_function", self.hand_function);
        e.nonneg("body.load_frac", self.load_frac);
        e.unique("body.wounds", &self.wounds, |w| w.id);
        for w in &self.wounds {
            e.nested(w);
        }
        e.finish()
    }
}

/// Skiba 2012 W'bal model state.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EffortState {
    pub w_bal_j: f64,
    pub w0_j: f64,
    /// ml/kg/min.
    pub vo2max: f64,
    /// Ventilatory threshold as share of VO2max.
    pub vt_frac: f64,
    pub mass_kg: f64,
    /// MET of the last step.
    pub met: f64,
    /// Current O2 uptake ml/kg/min (lags load).
    pub vo2: f64,
}

impl EffortState {
    pub fn new(w0_j: f64, vo2max: f64, vt_frac: f64, mass_kg: f64) -> EffortState {
        EffortState {
            w_bal_j: w0_j,
            w0_j,
            vo2max,
            vt_frac,
            mass_kg,
            met: 1.0,
            vo2: 3.5,
        }
    }
    /// clamp(w_bal / w0, 0, 1); 0 when w0 <= 0.
    pub fn frac(&self) -> f64 {
        if self.w0_j <= 0.0 {
            0.0
        } else {
            (self.w_bal_j / self.w0_j).clamp(0.0, 1.0)
        }
    }
}

impl Record for EffortState {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.finite("effort.w_bal_j", self.w_bal_j);
        e.nonneg("effort.w0_j", self.w0_j);
        e.positive("effort.vo2max", self.vo2max);
        e.share("effort.vt_frac", self.vt_frac);
        e.positive("effort.mass_kg", self.mass_kg);
        e.nonneg("effort.met", self.met);
        e.nonneg("effort.vo2", self.vo2);
        e.finish()
    }
}

/// Grip endurance (Rohmert 1960).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GripState {
    /// 1.0 fresh .. 0 released.
    pub left: f64,
    pub held_s: f64,
}

impl Default for GripState {
    fn default() -> GripState {
        GripState {
            left: 1.0,
            held_s: 0.0,
        }
    }
}

/// What a body can say this moment.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpeechBudget {
    pub syllables: u32,
    /// None = no voice at all.
    pub max_volume: Option<Volume>,
    pub db_at_1m: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<crate::actions::CodeKey>,
    pub band: SpeechBand,
    pub phrase_syllables: u32,
    pub seconds: f64,
}

impl Record for SpeechBudget {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.finite("speech.db_at_1m", self.db_at_1m);
        e.nonneg("speech.seconds", self.seconds);
        e.rule(
            self.phrase_syllables > self.syllables,
            "speech.phrase_syllables",
            "phrase longer than the budget",
        );
        e.finish()
    }
}

/// A plan to drag a load.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DragPlan {
    pub possible: bool,
    pub speed_ms: f64,
    pub seconds: Option<f64>,
    pub met: f64,
    /// Indices of carriers that add nothing.
    pub redundant: Vec<u32>,
    pub need_n: f64,
    pub force_n: f64,
    pub frac_of_max: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<crate::actions::CodeKey>,
}

impl Record for DragPlan {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.nonneg("drag.speed_ms", self.speed_ms);
        e.opt_nonneg("drag.seconds", self.seconds);
        e.nonneg("drag.need_n", self.need_n);
        e.nonneg("drag.force_n", self.force_n);
        e.rule(
            !self.possible && self.speed_ms > 0.0,
            "drag.speed_ms",
            "impossible drag has no speed",
        );
        e.finish()
    }
}

/// Environment of one body step (Python StepEnv). Missing temperature, humidity or depth is never
/// invented: the dependent sub-model is skipped and a gap is reported.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct BodyEnv {
    pub air_c: Option<f64>,
    /// Required in water.
    pub water_c: Option<f64>,
    /// Missing = calm.
    pub wind_m_s: Option<f64>,
    /// 0..1; missing on land = no drying, no sweat, no warm-core branch.
    pub rh: Option<f64>,
    /// 0 = no water at the point; missing = unknown.
    pub depth_m: Option<f64>,
    /// Trough to crest.
    pub wave_m: Option<f64>,
    /// Missing = still water.
    pub flow_ms: Option<f64>,
    /// Where the water flows TO. Missing with a positive `flow_ms` = unknown, never assumed: who needs the
    /// direction reports a gap.
    pub flow_to: Option<Compass>,
    /// Absorbed radiant heat per m2 of body surface.
    pub heat_w_m2: Option<f64>,
    /// kg/m3 (fresh 1000, sea 1025).
    pub water_density: Option<f64>,
    /// The water is clean (s06 3.26 step 2: wounds in water get dirty_water unless it is). Missing =
    /// not known to be clean, so immersed wounds count as dirty.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub water_clean: Option<bool>,
    /// \[NEW\] Illuminance at the body, lux (requests/we-body.md 2: locomotion and sight read it). Missing =
    /// unknown, never assumed daylight.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lux: Option<f64>,
    /// \[NEW\] Inclination of the ground under the body, degrees 0..90 (unsigned, as `GroundAt.slope_deg`).
    /// A mover's signed rise/run along its heading is the locomotion model's business.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slope_deg: Option<f64>,
    /// \[NEW\] Ground surface under the body (as `GroundAt.surface`). Missing = unknown.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub surface: Option<Surface>,
    /// \[NEW\] Gravity of the place, m/s2. Missing = unknown: the reference value is used with a gap.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gravity_ms2: Option<f64>,
    /// \[NEW\] Air pressure at the place, hPa. Missing = unknown: the reference value is used with a gap.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pressure_hpa: Option<f64>,
    /// \[NEW\] Partial pressure of the oxygen in the air breathed, hPa. Missing = not known: no effect and no gap.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub o2_hpa: Option<f64>,
    /// \[NEW\] What falls on the body out of doors, mm/h of water (rain and the water of the snow together). Missing =
    /// nothing is known to fall: no wetting and no gap. Under a roof it is 0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub precip_mm_h: Option<f64>,
    /// \[NEW\] The snow part of `precip_mm_h`, mm/h of water. Missing = none of it is snow.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snow_mm_h: Option<f64>,
}

/// Python name of the same record.
pub type StepEnv = BodyEnv;

impl BodyEnv {
    pub fn in_water(&self) -> bool {
        self.depth_m.is_some_and(|d| d > 0.0)
    }
    /// The gap names of inputs a body step in this environment would need but does not have.
    pub fn gaps(&self, in_water: bool) -> Vec<&'static str> {
        let mut g = Vec::new();
        if self.air_c.is_none() && !in_water {
            g.push("body_env.air_c");
        }
        if in_water && self.water_c.is_none() {
            g.push("body_env.water_c");
        }
        if !in_water && self.rh.is_none() {
            g.push("body_env.rh");
        }
        if in_water && self.depth_m.is_none() {
            g.push("body_env.depth_m");
        }
        if self.gravity_ms2.is_none() {
            g.push("body_env.gravity");
        }
        if self.pressure_hpa.is_none() {
            g.push("body_env.pressure");
        }
        g
    }
}

impl Record for BodyEnv {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.opt_range("env.air_c", self.air_c, -100.0, 100.0);
        e.opt_range("env.water_c", self.water_c, -3.0, 100.0);
        e.opt_nonneg("env.wind_m_s", self.wind_m_s);
        e.opt_share("env.rh", self.rh);
        e.opt_nonneg("env.depth_m", self.depth_m);
        e.opt_nonneg("env.wave_m", self.wave_m);
        e.opt_nonneg("env.flow_ms", self.flow_ms);
        e.opt_finite("env.heat_w_m2", self.heat_w_m2);
        e.opt_nonneg("env.precip_mm_h", self.precip_mm_h);
        e.opt_nonneg("env.snow_mm_h", self.snow_mm_h);
        e.opt_positive("env.water_density", self.water_density);
        e.opt_nonneg("env.lux", self.lux);
        e.opt_range("env.slope_deg", self.slope_deg, 0.0, 90.0);
        e.opt_positive("env.gravity_ms2", self.gravity_ms2);
        e.opt_nonneg("env.pressure_hpa", self.pressure_hpa);
        e.opt_nonneg("env.o2_hpa", self.o2_hpa);
        e.finish()
    }
}

/// A submerged mass of gear.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubmergedMass {
    pub kg: f64,
    pub density_kg_m3: f64,
}

/// A float aid shared by some people.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FloatAid {
    /// Lift, N.
    pub lift_n: f64,
    pub people: u32,
}

/// Clothing as supplied by items, never invented by the body.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Clothing {
    /// ISO 9920.
    pub clo: f64,
    /// 0 = bare hands.
    pub hand_clo: f64,
    /// Water held when soaked.
    pub hold_kg: f64,
    pub water_kg: f64,
    pub dry_kg: f64,
    pub armor: Vec<SubmergedMass>,
    pub floats: Vec<FloatAid>,
    /// Default from body and clo (ISO 9920 fcl).
    pub area_m2: Option<f64>,
    pub worn: bool,
}

impl Record for Clothing {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.nonneg("clothing.clo", self.clo);
        e.nonneg("clothing.hand_clo", self.hand_clo);
        e.nonneg("clothing.hold_kg", self.hold_kg);
        e.nonneg("clothing.water_kg", self.water_kg);
        e.nonneg("clothing.dry_kg", self.dry_kg);
        e.rule(
            self.water_kg > self.hold_kg + 1e-9,
            "clothing.water_kg",
            "more water than the clothes hold",
        );
        for a in &self.armor {
            e.nonneg("clothing.armor.kg", a.kg);
            e.positive("clothing.armor.density", a.density_kg_m3);
        }
        for f in &self.floats {
            e.finite("clothing.floats.lift_n", f.lift_n);
            e.rule(f.people == 0, "clothing.floats.people", "shared by nobody");
        }
        e.opt_positive("clothing.area_m2", self.area_m2);
        e.finish()
    }
}

/// What the body does in one step.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StepAction {
    pub verb: VerbKey,
    /// 1 = rest.
    pub met: f64,
    /// 0..1 of max grip.
    pub hold_frac: f64,
    /// 0..1; shouting costs breath.
    pub volume: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub posture: Option<Posture>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub swim_mode: Option<SwimMode>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub out_of_water: bool,
    #[serde(default, skip_serializing_if = "is_default")]
    pub heat_w: f64,
}

impl StepAction {
    pub fn rest(verb: VerbKey) -> StepAction {
        StepAction {
            verb,
            met: 1.0,
            hold_frac: 0.0,
            volume: 0.0,
            posture: None,
            swim_mode: None,
            out_of_water: false,
            heat_w: 0.0,
        }
    }
}

impl Record for StepAction {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.positive("action.met", self.met);
        e.share("action.hold_frac", self.hold_frac);
        e.share("action.volume", self.volume);
        e.finite("action.heat_w", self.heat_w);
        e.finish()
    }
}

/// An event of one body-environment step.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BodyEnvEvent {
    pub kind: BodyEnvEventKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause: Option<crate::actions::CodeKey>,
    /// Second within the step.
    pub at_s: f64,
}

/// When a body event happened: a second within a scene step or a world instant.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BodyEventAt {
    Second(f64),
    Instant(Instant),
}

/// A body event (s01 3.8).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BodyEvent {
    pub kind: BodyEventKind,
    pub at: BodyEventAt,
    /// LimbThreat, LimbLost, Frostbite.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part: Option<BodyPart>,
    /// Healed, Infected, InfectionCleared, Fever, Sepsis.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wound: Option<WoundId>,
    /// \[NEW\] ReleasedHold: the actor let go of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub other: Option<ActorId>,
    /// \[NEW\] The level a kind carries: Shock = haemorrhage class 0..=4, Dehydration = percent of body
    /// water lost, Fever / Sepsis = core temperature added in tenths of a degree C.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<u8>,
}

impl Record for BodyEvent {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        if let BodyEventAt::Second(s) = self.at {
            e.nonneg("body_event.at_s", s);
        }
        e.rule(
            self.kind == BodyEventKind::ReleasedHold && self.other.is_none(),
            "body_event.other",
            "released_hold names the actor let go of",
        );
        e.rule(
            self.kind == BodyEventKind::Shock && self.level.is_some_and(|l| l > 4),
            "body_event.level",
            "shock class 0..=4",
        );
        e.rule(
            self.kind == BodyEventKind::Dehydration && self.level.is_some_and(|l| l > 100),
            "body_event.level",
            "percent 0..=100",
        );
        e.finish()
    }
}

scale!(
    /// The fixed peer order of a body step (s01 3.7): effort, hold, thermal, water, bleeding, pharma, arousal, pain.
    BodyPeerKind { Effort => "effort", Hold => "hold", Thermal => "thermal", Water => "water", Bleeding => "bleeding", Pharma => "pharma", Arousal => "arousal", Pain => "pain" });

/// One wound. Open schema: unknown keys are kept in 'extra' and written back (s01 3.8).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Wound {
    pub id: WoundId,
    /// None only for legacy records.
    pub part: Option<BodyPart>,
    pub kind: WoundKind,
    /// 0..=5, same scale as the physics combat SEVERITY_LIMITS.
    pub severity: u8,
    /// Current bleeding before clotting, >= 0.
    pub bleed_ml_min: f64,
    /// >= 0, drives clotting.
    pub age_s: f64,
    pub treated: Treatment,
    /// Ischaemia counter, >= 0.
    pub tourniquet_s: Option<f64>,
    pub infected: bool,
    /// World instant received.
    pub since: Instant,
    /// 0..1 healing progress.
    #[serde(default, skip_serializing_if = "is_default")]
    pub healed: f64,
    /// Infection risk multiplier input.
    #[serde(default, skip_serializing_if = "is_false")]
    pub dirty_water: bool,
    #[serde(flatten)]
    pub extra: BTreeMap<String, SimpleValue>,
}

impl Wound {
    pub fn new(
        id: WoundId,
        part: Option<BodyPart>,
        kind: WoundKind,
        severity: u8,
        since: Instant,
    ) -> Wound {
        Wound {
            id,
            part,
            kind,
            severity,
            bleed_ml_min: 0.0,
            age_s: 0.0,
            treated: Treatment::None,
            tourniquet_s: None,
            infected: false,
            since,
            healed: 0.0,
            dirty_water: false,
            extra: BTreeMap::new(),
        }
    }
    pub fn is_bleeding(&self) -> bool {
        self.bleed_ml_min > 0.0
    }
}

impl Record for Wound {
    /// 'wound_errors' of s01 3.8: every violation, never panics.
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        if self.severity > SEVERITY_MAX {
            e.bad(
                "wound.severity",
                InvalidReason::OutOfRange {
                    lo: 0.0,
                    hi: f64::from(SEVERITY_MAX),
                    got: f64::from(self.severity),
                },
            );
        }
        e.nonneg("wound.bleed_ml_min", self.bleed_ml_min);
        e.nonneg("wound.age_s", self.age_s);
        e.opt_nonneg("wound.tourniquet_s", self.tourniquet_s);
        e.share("wound.healed", self.healed);
        e.rule(
            self.extra.values().any(|v| !v.is_simple()),
            "wound.extra",
            "simple data only",
        );
        e.finish()
    }
}

/// Severity scale top: physics combat SEVERITY_LIMITS has 5 thresholds.
pub const SEVERITY_MAX: u8 = 5;
/// ATLS haemorrhage classes 0..4 (physics/checks/body.shock_class).
pub const SHOCK_MAX: u8 = 4;
/// Physics names severity 3 "heavy wound"; leg/head severity >= 3 knocks down.
pub const HEAVY_SEVERITY: u8 = 3;
/// = 0.3: ATLS class II (15 % blood) / DEATH_SHARE (0.5, body/bleeding).
pub const HEAVY_LETHALITY: f64 = 0.15 / 0.5;
pub const MORTAL_LETHALITY: f64 = 1.0;
/// ATLS class II (>= 15 %).
pub const HEAVY_SHOCK: u8 = 2;
/// ATLS class IV (>= 40 %, = faint threshold FAINT_SHARE).
pub const MORTAL_SHOCK: u8 = 4;

/// The single wound tier from severity 0..=5, lethality in [0, 1] and shock class 0..=4 (s01 3.8).
pub fn tier_from(
    severity: u8,
    lethality: f64,
    shock: u8,
) -> Result<Option<WoundTier>, ContractError> {
    if severity > SEVERITY_MAX {
        return Err(ContractError::invalid(
            "severity",
            InvalidReason::OutOfRange {
                lo: 0.0,
                hi: 5.0,
                got: f64::from(severity),
            },
        ));
    }
    if shock > SHOCK_MAX {
        return Err(ContractError::invalid(
            "shock",
            InvalidReason::OutOfRange {
                lo: 0.0,
                hi: 4.0,
                got: f64::from(shock),
            },
        ));
    }
    if !(lethality.is_finite() && (0.0..=1.0).contains(&lethality)) {
        return Err(ContractError::invalid(
            "lethality",
            InvalidReason::OutOfRange {
                lo: 0.0,
                hi: 1.0,
                got: lethality,
            },
        ));
    }
    if lethality >= MORTAL_LETHALITY || shock >= MORTAL_SHOCK {
        return Ok(Some(WoundTier::Mortal));
    }
    if severity >= HEAVY_SEVERITY || lethality >= HEAVY_LETHALITY || shock >= HEAVY_SHOCK {
        return Ok(Some(WoundTier::Heavy));
    }
    if severity > 0 || lethality > 0.0 || shock > 0 {
        return Ok(Some(WoundTier::Light));
    }
    Ok(None)
}

/// Signs of one's own body a controller may receive instead of numbers.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OwnSign {
    BreathHeavy,
    OutOfBreath,
    BreathHeld,
    Cold,
    VeryCold,
    Shivering,
    HandsNumb,
    Wet,
    Hot,
    Overheated,
    Scorched,
    Wound(BodyPart),
    Bleeding,
    Weak,
    Dizzy,
    Drunk,
    UnderWater,
    Choking,
    Coughing,
    Panic,
    Afraid,
    Pain,
    SeverePain,
    Sleepy,
    CannotSpeak,
    HeartPounding,
    Trembling,
    Nauseous,
}

/// Signs others can see on a body, gated by how close the observer perceives it.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VisibleSign {
    Posture(ArenaPosture),
    Still,
    FaceDownInWater,
    HeadUnder,
    StrugglingInWater,
    InWater,
    Asleep,
    BreathHeavy,
    Shivering,
    Wet,
    Limp,
    Blood,
    BloodOn(BodyPart),
    Pale,
    Coughing,
    Sweating,
    Clutching(BodyPart),
    /// Of dead flesh, by its state: colder than who touches it, frozen, stiff, dried out, rotting, down to the bones.
    Cold,
    Frozen,
    Stiff,
    DriedOut,
    Rotting,
    Bones,
    /// Of anything that burnt; and of a fire: flames, glowing coals, a stack that nobody lit.
    Charred,
    Burning,
    Embers,
    Unlit,
}

scale!(
    /// Perception range of visible signs (PERCEPT_LEVELS = {none:0, far:1, mid:2, near:3}).
    ViewRange { None => "none", Far => "far", Mid => "mid", Near => "near" });

impl ViewRange {
    /// Range from a sight level: Motion/Silhouette far, Figure mid, Face/Detail near.
    pub fn of_sight(l: SightLevel) -> ViewRange {
        match l {
            SightLevel::None => ViewRange::None,
            SightLevel::Motion | SightLevel::Silhouette => ViewRange::Far,
            SightLevel::Figure => ViewRange::Mid,
            SightLevel::Face | SightLevel::Detail => ViewRange::Near,
        }
    }
}

impl VisibleSign {
    /// \[NEW\] Minimum range at which the sign is visible (big body states far, small cues near).
    pub fn min_range(self) -> ViewRange {
        match self {
            VisibleSign::Posture(_)
            | VisibleSign::Still
            | VisibleSign::InWater
            | VisibleSign::StrugglingInWater
            | VisibleSign::Bones
            | VisibleSign::Burning
            | VisibleSign::Limp => ViewRange::Far,
            VisibleSign::FaceDownInWater
            | VisibleSign::HeadUnder
            | VisibleSign::Asleep
            | VisibleSign::Blood
            | VisibleSign::Wet
            | VisibleSign::BreathHeavy
            | VisibleSign::DriedOut
            | VisibleSign::Rotting
            | VisibleSign::Charred
            | VisibleSign::Embers
            | VisibleSign::Unlit
            | VisibleSign::Shivering => ViewRange::Mid,
            VisibleSign::BloodOn(_)
            | VisibleSign::Pale
            | VisibleSign::Coughing
            | VisibleSign::Sweating
            | VisibleSign::Cold
            | VisibleSign::Frozen
            | VisibleSign::Stiff
            | VisibleSign::Clutching(_) => ViewRange::Near,
        }
    }
}

/// Signs visible at a range (sorted, deduplicated).
pub fn visible_at(signs: &[VisibleSign], range: ViewRange) -> Vec<VisibleSign> {
    let mut v: Vec<VisibleSign> = signs
        .iter()
        .copied()
        .filter(|s| range != ViewRange::None && s.min_range() <= range)
        .collect();
    v.sort();
    v.dedup();
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::validate::{parse, to_json};

    #[test]
    fn tier_table() {
        let t = |s, l, k| tier_from(s, l, k).unwrap();
        assert_eq!(t(0, 0.0, 0), None);
        assert_eq!(t(1, 0.0, 0), Some(WoundTier::Light));
        assert_eq!(t(2, 0.0, 0), Some(WoundTier::Light));
        assert_eq!(t(3, 0.0, 0), Some(WoundTier::Heavy));
        assert_eq!(t(1, 0.3, 0), Some(WoundTier::Heavy));
        assert_eq!(t(1, 0.3 - 1e-9, 0), Some(WoundTier::Light));
        assert_eq!(t(0, 0.0, 1), Some(WoundTier::Light));
        assert_eq!(t(0, 0.0, 2), Some(WoundTier::Heavy));
        assert_eq!(t(5, 1.0, 0), Some(WoundTier::Mortal));
        assert_eq!(t(0, 0.0, 4), Some(WoundTier::Mortal));
        assert_eq!(t(5, 0.99, 0), Some(WoundTier::Heavy));
        assert!(tier_from(6, 0.0, 0).is_err());
        assert!(tier_from(0, -0.1, 0).is_err());
        assert!(tier_from(0, 1.1, 0).is_err());
        assert!(tier_from(0, 0.0, 5).is_err());
        assert!(tier_from(0, f64::NAN, 0).is_err());
    }

    #[test]
    fn wound_open_schema() {
        let mut w = Wound::new(
            WoundId(1),
            Some(BodyPart::LeftArm),
            WoundKind::Cut,
            2,
            Instant::at_minute(10),
        );
        w.bleed_ml_min = 3.0;
        w.extra.insert("note_key".into(), SimpleValue::text("x"));
        let j = to_json(&w).unwrap();
        assert!(j.contains("\"note_key\":\"x\""));
        let back: Wound = parse(&j).unwrap();
        assert_eq!(back, w);
        let mut bad = w.clone();
        bad.severity = 6;
        bad.bleed_ml_min = -1.0;
        bad.healed = 2.0;
        assert_eq!(bad.errors().len(), 3, "every violation listed");
        assert!(
            parse::<Wound>(&j.replace("\"treated\":\"none\"", "\"treated\":true")).is_err(),
            "bool treated rejected (B7)"
        );
    }

    #[test]
    fn body_view_defaults() {
        let v = BodyView::default();
        assert_eq!(v.age, 30.0);
        assert_eq!(v.core_c, 37.0);
        assert!(v.check().is_ok());
        assert_eq!(parse::<BodyView>("{}").unwrap(), v);
        assert!(parse::<BodyView>(r#"{"typo":1}"#).is_err(), "typo guard");
        let mut b = v.clone();
        b.bac_g_l = 0.8;
        assert!((b.bac_pct() - 0.08).abs() < 1e-12);
    }

    #[test]
    fn signs_gate_by_range() {
        let s = [
            VisibleSign::Posture(ArenaPosture::Lie),
            VisibleSign::BloodOn(BodyPart::Chest),
            VisibleSign::Blood,
        ];
        assert_eq!(visible_at(&s, ViewRange::None), vec![]);
        assert_eq!(
            visible_at(&s, ViewRange::Far),
            vec![VisibleSign::Posture(ArenaPosture::Lie)]
        );
        assert_eq!(visible_at(&s, ViewRange::Near).len(), 3);
        assert_eq!(ViewRange::of_sight(SightLevel::Figure), ViewRange::Mid);
        assert_eq!(
            serde_json::to_string(&OwnSign::Wound(BodyPart::Head)).unwrap(),
            "{\"wound\":\"head\"}"
        );
    }

    #[test]
    fn env_gaps() {
        let e = BodyEnv {
            depth_m: Some(1.0),
            ..BodyEnv::default()
        };
        assert!(e.in_water());
        assert_eq!(
            e.gaps(true),
            vec!["body_env.water_c", "body_env.gravity", "body_env.pressure"]
        );
        let placed = BodyEnv {
            gravity_ms2: Some(3.71),
            pressure_hpa: Some(6.0),
            ..e.clone()
        };
        assert_eq!(placed.gaps(true), vec!["body_env.water_c"]);
        assert_eq!(
            parse::<BodyEnv>(&to_json(&placed).unwrap()).unwrap(),
            placed
        );
        assert!(
            BodyEnv {
                pressure_hpa: Some(0.0),
                ..BodyEnv::default()
            }
            .check()
            .is_ok(),
            "no air is a known pressure"
        );
        for bad in [
            BodyEnv {
                gravity_ms2: Some(0.0),
                ..BodyEnv::default()
            },
            BodyEnv {
                pressure_hpa: Some(-1.0),
                ..BodyEnv::default()
            },
        ] {
            assert!(bad.check().is_err(), "{bad:?}");
        }
        assert!(BodyEnv {
            rh: Some(1.5),
            ..BodyEnv::default()
        }
        .check()
        .is_err());
        assert_eq!(EffortState::new(0.0, 40.0, 0.6, 70.0).frac(), 0.0);
        assert_eq!(
            EffortState {
                w_bal_j: 2.0,
                ..EffortState::new(1.0, 40.0, 0.6, 70.0)
            }
            .frac(),
            1.0
        );
    }

    #[test]
    fn env_ground_and_light() {
        // Unset new fields are not written, so an old environment serialises as before.
        let old = serde_json::to_string(&BodyEnv::default()).unwrap();
        assert!(
            !old.contains("lux")
                && !old.contains("slope_deg")
                && !old.contains("surface")
                && !old.contains("gravity")
                && !old.contains("pressure"),
            "{old}"
        );
        assert_eq!(parse::<BodyEnv>(&old).unwrap(), BodyEnv::default());
        let e = BodyEnv {
            lux: Some(12.5),
            slope_deg: Some(8.0),
            surface: Some(Surface::Mud),
            ..BodyEnv::default()
        };
        let j = serde_json::to_string(&e).unwrap();
        assert!(
            j.contains(r#""lux":12.5"#)
                && j.contains(r#""slope_deg":8.0"#)
                && j.contains(r#""surface":"mud""#),
            "{j}"
        );
        assert_eq!(parse::<BodyEnv>(&j).unwrap(), e);
        assert!(BodyEnv {
            lux: Some(-1.0),
            ..BodyEnv::default()
        }
        .check()
        .is_err());
        assert!(BodyEnv {
            slope_deg: Some(91.0),
            ..BodyEnv::default()
        }
        .check()
        .is_err());
        assert!(BodyEnv {
            slope_deg: Some(f64::NAN),
            ..BodyEnv::default()
        }
        .check()
        .is_err());
    }

    #[test]
    fn body_event_payloads() {
        let ev = |kind| BodyEvent {
            kind,
            at: BodyEventAt::Second(1.0),
            part: None,
            wound: None,
            other: None,
            level: None,
        };
        assert!(ev(BodyEventKind::Faint).check().is_ok());
        assert!(
            ev(BodyEventKind::ReleasedHold).check().is_err(),
            "released_hold needs the other actor"
        );
        let rel = BodyEvent {
            other: Some(ActorId::Person(PersonId(3))),
            ..ev(BodyEventKind::ReleasedHold)
        };
        assert!(rel.check().is_ok());
        let j = to_json(&rel).unwrap();
        assert_eq!(
            j,
            r#"{"at":{"second":1.0},"kind":"released_hold","other":{"person":3}}"#
        );
        assert_eq!(parse::<BodyEvent>(&j).unwrap(), rel);
        assert!(BodyEvent {
            level: Some(5),
            ..ev(BodyEventKind::Shock)
        }
        .check()
        .is_err());
        assert!(BodyEvent {
            level: Some(4),
            ..ev(BodyEventKind::Shock)
        }
        .check()
        .is_ok());
        assert!(BodyEvent {
            level: Some(101),
            ..ev(BodyEventKind::Dehydration)
        }
        .check()
        .is_err());
        // Scale indices of the kinds that existed before integration v2 are unchanged (RNG keys).
        assert_eq!(BodyEventKind::Faint.index(), 0);
        assert_eq!(BodyEventKind::Hangover.index(), 22);
        assert_eq!(BodyEventKind::ALL.len(), 40);
        for k in [
            "heat_exhaustion",
            "infection_cleared",
            "frostbite",
            "released_hold",
            "woke",
            "drowned",
            "hypothermia",
            "heatstroke",
            "hands_numb",
            "cold_shock",
            "gasp",
            "aspirate",
            "out_of_water",
            "released_grip",
            "fell_asleep",
            "dehydration",
            "fat_low",
        ] {
            assert!(BodyEventKind::from_key(k).is_some(), "{k}");
        }
    }
}
