//! Shared body vocabulary (s06 2): anatomy helpers, the full wound record, airway, causes, events,
//! named capability modifiers. Contract scales (Posture, HeadPos, SwimMode, WoundKind, Treatment,
//! Breath, FearState, PainBand, ...) are reused from we-contracts.

use serde::{Deserialize, Serialize};
use we_checks::actor::{Capacities, DamageKind};
use we_checks::ids::{DiseaseId, WoundId};
use we_contracts::scales::{Treatment, WoundKind};
use we_core::scale::BodyPart;
use we_core::time::Instant;

pub use we_contracts::scales::{
    Breath, FearState, HeadPos, PainBand, Posture, Sex, SwimMode, WoundTier,
};

/// An illness is identified like a disease of the checks kernel (immunity lives in the reference body).
pub type IllnessId = DiseaseId;

/// The four limbs (s06 2).
pub const LIMBS: [BodyPart; 4] = [
    BodyPart::LeftArm,
    BodyPart::RightArm,
    BodyPart::LeftLeg,
    BodyPart::RightLeg,
];

/// +1 male, -1 female, 0 unknown.
pub fn sex_k(sex: Option<Sex>) -> f64 {
    match sex {
        Some(Sex::Male) => 1.0,
        Some(Sex::Female) => -1.0,
        None => 0.0,
    }
}

/// Pick a sex-specific value (female, male, unknown).
pub fn by_sex(sex: Option<Sex>, f: f64, m: f64, u: f64) -> f64 {
    match sex {
        Some(Sex::Female) => f,
        Some(Sex::Male) => m,
        None => u,
    }
}

/// Acute airway state (water, asphyxia).
#[derive(
    Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Default,
)]
#[serde(rename_all = "snake_case")]
pub enum AirwayState {
    #[default]
    Normal,
    Held,
    Gasping,
    Choking,
    Coughing,
    None,
}

/// Why a body is unconscious (wake rules of s06 3.26 step 6).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LocCause {
    Drowning,
    BloodLoss,
    Hypothermia,
    Heatstroke,
    Alcohol,
    Shock,
    Asphyxia,
    /// \[NEW\] a substance (drowsy effect >= 0.95 or a seizure) knocked the body out.
    Substance,
    /// Carbon monoxide from smoke knocked the body out (FED >= 1); lifts when FED falls below 1.
    Co,
}

/// Cause of death (s06 2).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeathCause {
    BloodLoss,
    Wound,
    Drowning,
    Hypothermia,
    Heatstroke,
    Asphyxia,
    Alcohol,
    Poison,
    Sepsis,
    Illness(IllnessId),
    Thirst,
    Starvation,
    /// \[NEW\] a limb lost to ischaemia that was never treated is not itself fatal; old age is.
    Age,
}

/// Why something happened (the Python "cause" strings as an enum).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Cause {
    Drowning,
    BloodLoss,
    Wound,
    Hypothermia,
    Heatstroke,
    Alcohol,
    Shock,
    Asphyxia,
    Substance,
    Poison,
    Sepsis,
    Illness,
    Thirst,
    Starvation,
    ColdShock,
    BreathLimit,
    Climbed,
    Rescued,
    Breathing,
    Unconscious,
    Hands,
    Exhausted,
    Rested,
    Sound,
    Forced,
    Fight,
    Fall,
    Burn,
    Frost,
    Tourniquet,
    Infection,
    Water,
    Age,
}

/// Every body event (s06 2).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum BodyEventKind {
    Faint,
    Woke,
    Death,
    /// Cardiac arrest in water: still rescuable.
    Drowned,
    Hypothermia,
    Heatstroke,
    /// \[NEW\] 8.4 heat exhaustion stage (core >= 38.5).
    HeatExhaustion,
    HandsNumb,
    ColdShock,
    Gasp,
    Aspirate,
    OutOfWater,
    ReleasedGrip,
    ReleasedHold {
        other: we_core::id::ActorId,
    },
    Shock {
        class: u8,
    },
    LimbThreat {
        part: BodyPart,
    },
    LimbLost {
        part: BodyPart,
    },
    Healed {
        id: WoundId,
    },
    Infected {
        id: WoundId,
    },
    /// \[NEW\] 8.5 the infection cleared.
    InfectionCleared {
        id: WoundId,
    },
    Fever {
        id: WoundId,
        add_c_x10: u8,
    },
    Sepsis {
        id: WoundId,
        add_c_x10: u8,
    },
    FellIll {
        id: IllnessId,
    },
    Recovered {
        id: IllnessId,
    },
    Vomit,
    Seizure,
    FellAsleep,
    BurnShock,
    Dehydration {
        pct: u8,
    },
    FatLow,
    Hit,
    Miss,
    Prone,
    /// \[NEW\] 8.4 frostbite from wind chill on an exposed part.
    Frostbite {
        part: BodyPart,
    },
}

/// A body event, always with cause and absolute time.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BodyEvent {
    pub kind: BodyEventKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause: Option<Cause>,
    /// World instant (ms resolution).
    pub at: Instant,
    /// Body clock seconds (exact crossing time inside a step).
    pub at_s: f64,
}

/// The contract scale value of a body event kind, without its payload. The two enums share a name:
/// this one is the closed, payload-free scale of we-contracts (RNG keys, `key()`).
///
/// No catch-all arm: a new body event kind does not compile until it is named here.
impl From<&BodyEventKind> for we_contracts::scales::BodyEventKind {
    fn from(k: &BodyEventKind) -> we_contracts::scales::BodyEventKind {
        use we_contracts::scales::BodyEventKind as Scale;
        match k {
            BodyEventKind::Faint => Scale::Faint,
            BodyEventKind::Woke => Scale::Woke,
            BodyEventKind::Death => Scale::Death,
            BodyEventKind::Drowned => Scale::Drowned,
            BodyEventKind::Hypothermia => Scale::Hypothermia,
            BodyEventKind::Heatstroke => Scale::Heatstroke,
            BodyEventKind::HeatExhaustion => Scale::HeatExhaustion,
            BodyEventKind::HandsNumb => Scale::HandsNumb,
            BodyEventKind::ColdShock => Scale::ColdShock,
            BodyEventKind::Gasp => Scale::Gasp,
            BodyEventKind::Aspirate => Scale::Aspirate,
            BodyEventKind::OutOfWater => Scale::OutOfWater,
            BodyEventKind::ReleasedGrip => Scale::ReleasedGrip,
            BodyEventKind::ReleasedHold { .. } => Scale::ReleasedHold,
            BodyEventKind::Shock { .. } => Scale::Shock,
            BodyEventKind::LimbThreat { .. } => Scale::LimbThreat,
            BodyEventKind::LimbLost { .. } => Scale::LimbLost,
            BodyEventKind::Healed { .. } => Scale::Healed,
            BodyEventKind::Infected { .. } => Scale::Infected,
            BodyEventKind::InfectionCleared { .. } => Scale::InfectionCleared,
            BodyEventKind::Fever { .. } => Scale::Fever,
            BodyEventKind::Sepsis { .. } => Scale::Sepsis,
            BodyEventKind::FellIll { .. } => Scale::FellIll,
            BodyEventKind::Recovered { .. } => Scale::Recovered,
            BodyEventKind::Vomit => Scale::Vomit,
            BodyEventKind::Seizure => Scale::Seizure,
            BodyEventKind::FellAsleep => Scale::FellAsleep,
            BodyEventKind::BurnShock => Scale::BurnShock,
            BodyEventKind::Dehydration { .. } => Scale::Dehydration,
            BodyEventKind::FatLow => Scale::FatLow,
            BodyEventKind::Hit => Scale::Hit,
            BodyEventKind::Miss => Scale::Miss,
            BodyEventKind::Prone => Scale::Prone,
            BodyEventKind::Frostbite { .. } => Scale::Frostbite,
        }
    }
}

/// The contract record of a body event (s01 3.8, requests/we-body.md 5), at its world instant.
///
/// The contract record has no field for three things, so they are not in the result: the `cause`,
/// the body-clock second `at_s` (`at` keeps the instant, ms resolution), and the `IllnessId` of
/// FellIll and Recovered (a `we_checks` id, which we-contracts cannot see). A caller that needs one
/// of them reads the we-body event.
///
/// No catch-all arm: a new kind does not compile until its payload is placed here.
impl From<&BodyEvent> for we_contracts::body::BodyEvent {
    fn from(e: &BodyEvent) -> we_contracts::body::BodyEvent {
        let mut out = we_contracts::body::BodyEvent {
            kind: we_contracts::scales::BodyEventKind::from(&e.kind),
            at: we_contracts::body::BodyEventAt::Instant(e.at),
            part: None,
            wound: None,
            other: None,
            level: None,
        };
        match e.kind {
            BodyEventKind::LimbThreat { part }
            | BodyEventKind::LimbLost { part }
            | BodyEventKind::Frostbite { part } => out.part = Some(part),
            BodyEventKind::Healed { id }
            | BodyEventKind::Infected { id }
            | BodyEventKind::InfectionCleared { id } => out.wound = Some(id),
            BodyEventKind::Fever { id, add_c_x10 } | BodyEventKind::Sepsis { id, add_c_x10 } => {
                out.wound = Some(id);
                out.level = Some(add_c_x10);
            }
            BodyEventKind::Shock { class } => out.level = Some(class),
            BodyEventKind::Dehydration { pct } => out.level = Some(pct),
            BodyEventKind::ReleasedHold { other } => out.other = Some(other),
            // the illness id has no contract field (see above)
            BodyEventKind::FellIll { id: _ } | BodyEventKind::Recovered { id: _ } => {}
            BodyEventKind::Faint
            | BodyEventKind::Woke
            | BodyEventKind::Death
            | BodyEventKind::Drowned
            | BodyEventKind::Hypothermia
            | BodyEventKind::Heatstroke
            | BodyEventKind::HeatExhaustion
            | BodyEventKind::HandsNumb
            | BodyEventKind::ColdShock
            | BodyEventKind::Gasp
            | BodyEventKind::Aspirate
            | BodyEventKind::OutOfWater
            | BodyEventKind::ReleasedGrip
            | BodyEventKind::Vomit
            | BodyEventKind::Seizure
            | BodyEventKind::FellAsleep
            | BodyEventKind::BurnShock
            | BodyEventKind::FatLow
            | BodyEventKind::Hit
            | BodyEventKind::Miss
            | BodyEventKind::Prone => {}
        }
        out
    }
}

/// One wound in the full schema (s06 2; Rust: part always present, 7.2).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Wound {
    pub id: WoundId,
    pub part: BodyPart,
    pub kind: WoundKind,
    /// 0..=5 (5 = major vessel / vital organ).
    pub severity: u8,
    /// Initial rate before clotting, ml/min (a bandage lowers it).
    pub bleed_ml_min: f64,
    /// Drives clotting, s.
    pub age_s: f64,
    pub treated: Treatment,
    /// Ischaemia timer, s.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tourniquet_s: Option<f64>,
    #[serde(default)]
    pub infected: bool,
    /// Wound-day on which the infection began.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub infected_day: Option<u32>,
    #[serde(default)]
    pub sepsis: bool,
    /// World instant received.
    pub since: Instant,
    /// 0..1 healing progress.
    #[serde(default)]
    pub healed: f64,
    #[serde(default)]
    pub dirty_water: bool,
    /// \[NEW\] 8.5 cleaned (dressed) after the infection began: doubles the daily clearing chance.
    #[serde(default)]
    pub cleaned: bool,
    /// \[NEW\] Share of the bleeding the dressing on it lets through (`bandage_bleed_factor` of who laid it); None:
    /// none, or one of unknown quality.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dressed: Option<f64>,
    /// LimbThreat / LimbLost already told.
    #[serde(default)]
    pub limb_told: u8,
}

impl Wound {
    /// A fresh wound (untreated, no tourniquet, not infected, healed 0).
    pub fn new(
        id: WoundId,
        part: BodyPart,
        kind: WoundKind,
        severity: u8,
        bleed_ml_min: f64,
        since: Instant,
    ) -> Wound {
        Wound {
            id,
            part,
            kind,
            severity: severity.min(5),
            bleed_ml_min: bleed_ml_min.max(0.0),
            age_s: 0.0,
            treated: Treatment::None,
            tourniquet_s: None,
            infected: false,
            infected_day: None,
            sepsis: false,
            since,
            healed: 0.0,
            dirty_water: false,
            cleaned: false,
            dressed: None,
            limb_told: 0,
        }
    }
    /// \[NEW\] Whether the wound fits the wound schema (w1 3.15 c, s06 2): severity 0..=5, a finite
    /// non-negative bleed rate, age and tourniquet time, and healing progress in 0..=1. The typed
    /// struct makes a wrong shape unrepresentable, but a stored row can still carry such values.
    pub fn fits_schema(&self) -> bool {
        let nonneg = |x: f64| x.is_finite() && x >= 0.0;
        self.severity <= 5
            && nonneg(self.bleed_ml_min)
            && nonneg(self.age_s)
            && self.tourniquet_s.is_none_or(nonneg)
            && self.healed.is_finite()
            && (0.0..=1.0).contains(&self.healed)
    }
    /// The physics kind of the checks kernel (burn, frost and crush count as blunt).
    pub fn damage_kind(&self) -> DamageKind {
        damage_kind(self.kind)
    }
    /// The checks-kernel wound (severity 1..=5 only).
    pub fn to_check(&self) -> Option<we_checks::actor::Wound> {
        (self.severity >= 1).then(|| we_checks::actor::Wound {
            id: self.id,
            part: self.part,
            kind: self.damage_kind(),
            severity: self.severity.min(5),
            bleed_ml_min: if self.tourniquet_s.is_some() {
                0.0
            } else {
                self.bleed_ml_min
            },
            age_s: self.age_s,
        })
    }
    /// The contract wound record.
    pub fn to_contract(&self) -> we_contracts::body::Wound {
        let mut w = we_contracts::body::Wound::new(
            self.id,
            Some(self.part),
            self.kind,
            self.severity,
            self.since,
        );
        w.bleed_ml_min = self.bleed_ml_min;
        w.age_s = self.age_s;
        w.treated = self.treated;
        w.tourniquet_s = self.tourniquet_s;
        w.infected = self.infected;
        w.healed = self.healed;
        w.dirty_water = self.dirty_water;
        w
    }
    /// The contract wound record with the body-only fields (infection day, sepsis, cleaned, limb notice) kept
    /// in `extra` under their own names, so the sheet wound can be read back without loss.
    pub fn to_contract_full(&self) -> we_contracts::body::Wound {
        use we_contracts::simple::SimpleValue;
        let mut w = self.to_contract();
        if let Some(d) = self.infected_day {
            w.extra
                .insert("infected_day".into(), SimpleValue::int(i64::from(d)));
        }
        w.extra.insert(
            "sepsis".into(),
            SimpleValue::new(serde_json::Value::Bool(self.sepsis)).unwrap_or(SimpleValue::NULL),
        );
        w.extra.insert(
            "cleaned".into(),
            SimpleValue::new(serde_json::Value::Bool(self.cleaned)).unwrap_or(SimpleValue::NULL),
        );
        w.extra.insert(
            "limb_told".into(),
            SimpleValue::int(i64::from(self.limb_told)),
        );
        if let Some(v) = self
            .dressed
            .and_then(|f| SimpleValue::new(serde_json::json!(f)).ok())
        {
            w.extra.insert("dressed".into(), v);
        }
        w
    }
    /// From a checks-kernel wound received at 'now'.
    pub fn from_check(w: &we_checks::actor::Wound, now: Instant) -> Wound {
        let kind = match w.kind {
            DamageKind::Blunt => WoundKind::Blunt,
            DamageKind::Cut => WoundKind::Cut,
            DamageKind::Pierce => WoundKind::Pierce,
        };
        let mut out = Wound::new(w.id, w.part, kind, w.severity, w.bleed_ml_min, now);
        out.age_s = w.age_s;
        out
    }
    /// Is the part a limb.
    pub fn on_limb(&self) -> bool {
        LIMBS.contains(&self.part)
    }
}

impl From<&Wound> for we_contracts::body::Wound {
    fn from(w: &Wound) -> we_contracts::body::Wound {
        w.to_contract_full()
    }
}

/// Physics kind of a wound kind.
pub fn damage_kind(k: WoundKind) -> DamageKind {
    match k {
        WoundKind::Cut => DamageKind::Cut,
        WoundKind::Pierce => DamageKind::Pierce,
        WoundKind::Blunt | WoundKind::Crush | WoundKind::Burn | WoundKind::Frost => {
            DamageKind::Blunt
        }
    }
}

/// Capacity multipliers, all 1.0 by default.
pub fn caps_one() -> Capacities {
    Capacities {
        strength: 1.0,
        speed: 1.0,
        reaction: 1.0,
        agility: 1.0,
        fine: 1.0,
        endurance: 1.0,
        speech: 1.0,
        cognition: 1.0,
        vision: 1.0,
        hearing: 1.0,
    }
}

/// Elementwise product.
pub fn caps_mul(a: &Capacities, b: &Capacities) -> Capacities {
    Capacities {
        strength: a.strength * b.strength,
        speed: a.speed * b.speed,
        reaction: a.reaction * b.reaction,
        agility: a.agility * b.agility,
        fine: a.fine * b.fine,
        endurance: a.endurance * b.endurance,
        speech: a.speech * b.speech,
        cognition: a.cognition * b.cognition,
        vision: a.vision * b.vision,
        hearing: a.hearing * b.hearing,
    }
}

/// Name of a capability modifier.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModName {
    /// After-drowning sequelae by grade (s06 3.10 AFTER_MODS).
    AfterDrowning,
    /// Starvation and dehydration (s06 3.3 hunger_mods).
    Starvation,
    /// Illness of the Sick stage (s06 3.15 ill_mods).
    Illness,
    /// \[NEW\] 8.4 heat exhaustion.
    HeatExhaustion,
    /// \[NEW\] 8.10 pregnancy / lactation hooks set by the life subsystem.
    Pregnancy,
}

/// A named multiplier set with optional expiry (body clock seconds).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mod {
    pub name: ModName,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until_s: Option<f64>,
    pub mult: Capacities,
    #[serde(default)]
    pub cough: bool,
}

/// Product of all mods (s06 3.26: mult(cap) = product over mods).
pub fn mods_product(mods: &[Mod]) -> Capacities {
    mods.iter()
        .fold(caps_one(), |acc, m| caps_mul(&acc, &m.mult))
}

/// Life and consciousness of a body: the single place that emits Faint, Woke and Death (fixes 7.5).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Vitals {
    pub alive: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub death_cause: Option<DeathCause>,
    /// The final Death event was emitted (Python extra['final']).
    #[serde(default)]
    pub death_reported: bool,
    /// Some = unconscious, with its cause.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loc_cause: Option<LocCause>,
    #[serde(default)]
    pub unconscious_s: f64,
    #[serde(default)]
    pub breathing_s: f64,
}

impl Default for Vitals {
    fn default() -> Self {
        Vitals {
            alive: true,
            death_cause: None,
            death_reported: false,
            loc_cause: None,
            unconscious_s: 0.0,
            breathing_s: 0.0,
        }
    }
}

pub fn cause_of_loc(c: LocCause) -> Cause {
    match c {
        LocCause::Drowning => Cause::Drowning,
        LocCause::BloodLoss => Cause::BloodLoss,
        LocCause::Hypothermia => Cause::Hypothermia,
        LocCause::Heatstroke => Cause::Heatstroke,
        LocCause::Alcohol => Cause::Alcohol,
        LocCause::Shock => Cause::Shock,
        LocCause::Asphyxia | LocCause::Co => Cause::Asphyxia,
        LocCause::Substance => Cause::Substance,
    }
}

/// Cause of a death cause.
pub fn cause_of_death(d: DeathCause) -> Cause {
    match d {
        DeathCause::BloodLoss => Cause::BloodLoss,
        DeathCause::Wound => Cause::Wound,
        DeathCause::Drowning => Cause::Drowning,
        DeathCause::Hypothermia => Cause::Hypothermia,
        DeathCause::Heatstroke => Cause::Heatstroke,
        DeathCause::Asphyxia => Cause::Asphyxia,
        DeathCause::Alcohol => Cause::Alcohol,
        DeathCause::Poison => Cause::Poison,
        DeathCause::Sepsis => Cause::Sepsis,
        DeathCause::Illness(_) => Cause::Illness,
        DeathCause::Thirst => Cause::Thirst,
        DeathCause::Starvation => Cause::Starvation,
        DeathCause::Age => Cause::Age,
    }
}

impl Vitals {
    pub fn conscious(&self) -> bool {
        self.alive && self.loc_cause.is_none()
    }
    pub fn unconscious(&self) -> bool {
        self.loc_cause.is_some()
    }
    /// Lose consciousness: exactly one Faint per episode.
    pub fn faint(&mut self, cause: LocCause, sink: &mut Sink<'_>, at_s: f64) {
        if self.alive && self.loc_cause.is_none() {
            self.loc_cause = Some(cause);
            self.unconscious_s = 0.0;
            self.breathing_s = 0.0;
            sink.push(BodyEventKind::Faint, Some(cause_of_loc(cause)), at_s);
        }
    }
    /// Regain consciousness.
    pub fn wake(&mut self, cause: Cause, sink: &mut Sink<'_>, at_s: f64) {
        if self.alive && self.loc_cause.is_some() {
            self.loc_cause = None;
            self.unconscious_s = 0.0;
            self.breathing_s = 0.0;
            sink.push(BodyEventKind::Woke, Some(cause), at_s);
        }
    }
    /// The cause of a faint is over: the body wakes, unless its blood loss keeps it down (`blood_down`). Then the
    /// faint goes on without an event as a blood-loss faint, which ends when the blood is back. True when it woke.
    pub fn end_faint(
        &mut self,
        blood_down: bool,
        cause: Cause,
        sink: &mut Sink<'_>,
        at_s: f64,
    ) -> bool {
        if !self.alive || self.loc_cause.is_none() {
            return false;
        }
        if blood_down {
            self.loc_cause = Some(LocCause::BloodLoss);
            return false;
        }
        self.wake(cause, sink, at_s);
        true
    }
    /// Final death: emitted exactly once.
    pub fn die(&mut self, cause: DeathCause, sink: &mut Sink<'_>, at_s: f64) {
        if !self.death_reported {
            self.alive = false;
            self.death_cause = Some(cause);
            self.death_reported = true;
            sink.push(BodyEventKind::Death, Some(cause_of_death(cause)), at_s);
        }
    }
}

/// Collects events with absolute times.
pub struct Sink<'a> {
    pub epoch: Instant,
    pub out: &'a mut Vec<BodyEvent>,
}

impl Sink<'_> {
    /// World instant of a body-clock second (ms resolution).
    pub fn instant(&self, at_s: f64) -> Instant {
        let ms = self.epoch.total_ms() + (at_s * 1000.0).round() as i128;
        Instant::from_total_ms(ms).unwrap_or(Instant::MAX)
    }
    pub fn push(&mut self, kind: BodyEventKind, cause: Option<Cause>, at_s: f64) {
        let at = self.instant(at_s);
        self.out.push(BodyEvent {
            kind,
            cause,
            at,
            at_s,
        });
    }
}

/// A data gap: the environment (or a stored body row) genuinely lacked a value (engine diagnostics
/// only, 7.17).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DataGap {
    AirTemp,
    WaterTemp,
    Humidity,
    Depth,
    HeatFlux,
    Substance,
    /// \[NEW\] Air pressure of the place: the reference pressure was used.
    Pressure,
    /// \[NEW\] Gravity of the place: the reference gravity was used.
    Gravity,
    /// \[NEW\] A wound outside the wound schema (`Wound::fits_schema`, w1 3.15 c): it neither bleeds
    /// nor heals and stays after the valid wounds.
    WoundRow,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wound_conversions() {
        let w = Wound::new(
            WoundId(3),
            BodyPart::LeftLeg,
            WoundKind::Burn,
            2,
            0.0,
            Instant::at_minute(5),
        );
        let c = w.to_check().unwrap();
        assert_eq!(c.kind, DamageKind::Blunt);
        assert_eq!(w.to_contract().part, Some(BodyPart::LeftLeg));
        // the full form equals a serde round trip into the contract record (body-only fields in extra)
        for day in [None, Some(3)] {
            let mut x = w.clone();
            x.infected_day = day;
            x.sepsis = day.is_some();
            x.limb_told = 1;
            let via_serde: we_contracts::body::Wound =
                serde_json::from_value(serde_json::to_value(&x).unwrap()).unwrap();
            assert_eq!(we_contracts::body::Wound::from(&x), via_serde);
        }
        let z = Wound::new(
            WoundId(4),
            BodyPart::Head,
            WoundKind::Cut,
            0,
            0.0,
            Instant::ZERO,
        );
        assert!(z.to_check().is_none());
        assert!(w.on_limb());
    }

    /// The payload a contract event must carry: part, wound, other, level.
    type Payload = (
        Option<BodyPart>,
        Option<WoundId>,
        Option<we_core::id::ActorId>,
        Option<u8>,
    );

    /// One event kind of every we-body kind, with the contract payload it must turn into.
    fn every_kind() -> Vec<(BodyEventKind, Payload)> {
        let id = WoundId(7);
        let ill = IllnessId::named("flu");
        let other = we_core::id::ActorId::Person(we_core::id::PersonId(3));
        let none: Payload = (None, None, None, None);
        let wound: Payload = (None, Some(id), None, None);
        vec![
            (BodyEventKind::Faint, none),
            (BodyEventKind::Woke, none),
            (BodyEventKind::Death, none),
            (BodyEventKind::Drowned, none),
            (BodyEventKind::Hypothermia, none),
            (BodyEventKind::Heatstroke, none),
            (BodyEventKind::HeatExhaustion, none),
            (BodyEventKind::HandsNumb, none),
            (BodyEventKind::ColdShock, none),
            (BodyEventKind::Gasp, none),
            (BodyEventKind::Aspirate, none),
            (BodyEventKind::OutOfWater, none),
            (BodyEventKind::ReleasedGrip, none),
            (
                BodyEventKind::ReleasedHold { other },
                (None, None, Some(other), None),
            ),
            (
                BodyEventKind::Shock { class: 3 },
                (None, None, None, Some(3)),
            ),
            (
                BodyEventKind::LimbThreat {
                    part: BodyPart::LeftArm,
                },
                (Some(BodyPart::LeftArm), None, None, None),
            ),
            (
                BodyEventKind::LimbLost {
                    part: BodyPart::RightLeg,
                },
                (Some(BodyPart::RightLeg), None, None, None),
            ),
            (BodyEventKind::Healed { id }, wound),
            (BodyEventKind::Infected { id }, wound),
            (BodyEventKind::InfectionCleared { id }, wound),
            (
                BodyEventKind::Fever { id, add_c_x10: 12 },
                (None, Some(id), None, Some(12)),
            ),
            (
                BodyEventKind::Sepsis { id, add_c_x10: 25 },
                (None, Some(id), None, Some(25)),
            ),
            (BodyEventKind::FellIll { id: ill }, none),
            (BodyEventKind::Recovered { id: ill }, none),
            (BodyEventKind::Vomit, none),
            (BodyEventKind::Seizure, none),
            (BodyEventKind::FellAsleep, none),
            (BodyEventKind::BurnShock, none),
            (
                BodyEventKind::Dehydration { pct: 8 },
                (None, None, None, Some(8)),
            ),
            (BodyEventKind::FatLow, none),
            (BodyEventKind::Hit, none),
            (BodyEventKind::Miss, none),
            (BodyEventKind::Prone, none),
            (
                BodyEventKind::Frostbite {
                    part: BodyPart::Head,
                },
                (Some(BodyPart::Head), None, None, None),
            ),
        ]
    }

    #[test]
    fn every_body_event_becomes_a_valid_contract_event() {
        use we_contracts::validate::Record;
        let rows = every_kind();
        assert_eq!(rows.len(), 34);
        for (kind, payload) in rows {
            let e = BodyEvent {
                kind,
                cause: Some(Cause::Wound),
                at: Instant::at_minute(5),
                at_s: 300.0,
            };
            let c = we_contracts::body::BodyEvent::from(&e);
            // the contract key is the serde tag of the we-body kind
            let tagged = serde_json::to_value(kind).unwrap();
            assert_eq!(tagged["kind"].as_str(), Some(c.kind.key()), "{kind:?}");
            assert_eq!(
                c.at,
                we_contracts::body::BodyEventAt::Instant(Instant::at_minute(5)),
                "{kind:?}"
            );
            assert_eq!((c.part, c.wound, c.other, c.level), payload, "{kind:?}");
            assert!(c.check().is_ok(), "{kind:?}: {:?}", c.check());
        }
    }

    #[test]
    fn mapped_and_contract_only_kinds_cover_the_scale() {
        use std::collections::BTreeSet;
        use we_contracts::scales::BodyEventKind as Scale;
        let mapped: BTreeSet<Scale> = every_kind().iter().map(|(k, _)| Scale::from(k)).collect();
        assert_eq!(mapped.len(), 34, "two we-body kinds share a contract kind");
        // names of the contract scale that no we-body event produces
        let contract_only = BTreeSet::from([
            Scale::Unconscious,
            Scale::IllDeath,
            Scale::PoisonDeath,
            Scale::Panic,
            Scale::Shaken,
            Scale::Hangover,
        ]);
        assert!(mapped.is_disjoint(&contract_only));
        let all: BTreeSet<Scale> = Scale::ALL.iter().copied().collect();
        assert_eq!(all.len(), 40);
        assert_eq!(
            mapped
                .union(&contract_only)
                .copied()
                .collect::<BTreeSet<Scale>>(),
            all
        );
    }

    #[test]
    fn mods() {
        let mut m = caps_one();
        m.speech = 0.5;
        let ms = vec![
            Mod {
                name: ModName::AfterDrowning,
                until_s: None,
                mult: m,
                cough: true
            };
            2
        ];
        assert!((mods_product(&ms).speech - 0.25).abs() < 1e-12);
        assert_eq!(sex_k(Some(Sex::Female)), -1.0);
    }
}
