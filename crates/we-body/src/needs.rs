//! Slow needs (s06 3.2, 3.3, 8.2): two-process sleep pressure, the unified energy and water ledger,
//! multi-day reserves (fat, lean mass, total body water), starvation, dehydration and their levels.
//! Sleep pressure is in closed form. The energy and water ledger is integrated in pieces of at most
//! `LEDGER_CHUNK_MIN` (kidney conservation depends on the deficit, and a surplus above a full water
//! store is urine, so the deficit floors at 0 in every piece). Food and water put in the gut between
//! two steps (`Reserves::eat`, `Reserves::drink`) count as intake that arrives evenly over the next
//! step: the callers record intake between body steps, so its minute within the step is unknown. One
//! long step with a day's drinks then gives the same balance as the same drinks spread over short steps.

use crate::book::{
    tissue, Book, Brood, Due, Meal, STOOL_SHARE, STOOL_WATER, VAPOUR_SHARE, WORK_SHARE,
};
use crate::params::BodyParams;
use crate::types::{by_sex, caps_one, BodyEventKind, Cause, DeathCause, Sex};
use crate::util::{clamp, clamp01};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use we_checks::actor::Capacities;
use we_checks::cold::{Shell, BASAL_W_M2, SHIVER_RESERVE_J_M2, TISSUE_R};
use we_core::math;

/// 24 h in minutes, the unit of the measured physiological rates (s06 3.0): a reference of the human body, not the
/// planet's day.
pub const EARTH_DAY_MIN: f64 = 1440.0;

// ---------------------------------------------------------------- two-process sleep model

/// Borbely 1982; time constants Daan, Beersma, Borbely 1984.
pub const TAU_WAKE_MIN: f64 = 18.2 * 60.0;
pub const TAU_SLEEP_MIN: f64 = 4.2 * 60.0;
pub const NORM_WAKE: f64 = 16.0 * 60.0;
pub const NORM_SLEEP: f64 = 8.0 * 60.0;
/// Circadian amplitude, permille (order from Daan 1984). // [unverified]
pub const C_AMP_PM: f64 = 120.0;
/// Phase of the circadian peak (owner).
pub const C_PEAK_FRACTION: f64 = 17.0 / 24.0;
/// Start state: woke at 07:00 local (owner).
pub const START_WAKE_FRACTION: f64 = 7.0 / 24.0;
/// Sleep level thresholds, hours awake-equivalent (owner).
pub const SLEEP_LEVEL_H: [f64; 5] = [20.0, 28.0, 40.0, 52.0, 72.0];
/// Food level thresholds, days of BMR owed (owner; orientation Keys 1950).
pub const FOOD_LEVEL_DAYS: [f64; 5] = [1.0, 2.0, 4.0, 7.0, 14.0];
/// Days of BMR the short-term food store holds.
pub const FOOD_STORE_DAYS: f64 = 1.0;
/// Days of the water norm the water store holds.
pub const WATER_STORE_DAYS: f64 = 0.5;

/// wake(s, m) = 1 - (1 - s) exp(-m / TAU_WAKE).
pub fn s_wake(s: f64, m: f64) -> f64 {
    1.0 - (1.0 - s) * math::exp(-m.max(0.0) / TAU_WAKE_MIN)
}
/// sleep(s, m) = s exp(-m / TAU_SLEEP).
pub fn s_sleep(s: f64, m: f64) -> f64 {
    s * math::exp(-m.max(0.0) / TAU_SLEEP_MIN)
}
/// Morning S of a normal day: b(1-a)/(1-ab).
pub fn s_norm() -> f64 {
    let a = math::exp(-NORM_WAKE / TAU_WAKE_MIN);
    let b = math::exp(-NORM_SLEEP / TAU_SLEEP_MIN);
    b * (1.0 - a) / (1.0 - a * b)
}
/// Minutes awake (from s_norm) equivalent to a pressure s.
pub fn awake_equiv_min(s: f64) -> f64 {
    let n = s_norm();
    if s <= n {
        0.0
    } else if s >= 1.0 {
        1e9
    } else {
        (-TAU_WAKE_MIN * math::ln((1.0 - s) / (1.0 - n))).round()
    }
}
/// Circadian process C, permille: 120 cos(2 pi (local/day - 17/24)).
pub fn circadian_pm(local_min: f64, day_min: f64) -> f64 {
    (C_AMP_PM * math::cos(2.0 * core::f64::consts::PI * (local_min / day_min - C_PEAK_FRACTION)))
        .round()
}

/// Sleep anchor (Rust: f64 minutes, no rounding, 7.21). Times are absolute world minutes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SleepAnchor {
    pub asleep: bool,
    /// Start of this sleep, or of this waking span.
    pub since: f64,
    /// Process S at 'since', 0..1.
    pub s0: f64,
    /// End of sleep (== since when awake).
    pub until: f64,
    /// Sleep quality 0..1 (None = 1).
    pub q: Option<f64>,
}

impl SleepAnchor {
    pub fn awake(since: f64, s0: f64) -> SleepAnchor {
        SleepAnchor {
            asleep: false,
            since,
            s0,
            until: since,
            q: None,
        }
    }
    /// s_at(anchor, t).
    pub fn s_at(&self, t: f64) -> f64 {
        if !self.asleep {
            return s_wake(self.s0, t - self.since);
        }
        let q = self.q.unwrap_or(1.0);
        let slept = (t.min(self.until) - self.since) * q;
        let s = s_sleep(self.s0, slept);
        if t > self.until {
            s_wake(s, t - self.until)
        } else {
            s
        }
    }
    /// asleep_at(t) = asleep && since <= t < until.
    pub fn asleep_at(&self, t: f64) -> bool {
        self.asleep && self.since <= t && t < self.until
    }
    /// apply_sleep(start, minutes, q): a new sleep anchor. minutes <= 0: no-op.
    pub fn apply_sleep(&self, start: f64, minutes: f64, q: Option<f64>) -> SleepAnchor {
        if minutes <= 0.0 {
            return self.clone();
        }
        let begin = start.max(self.since);
        let s = self.s_at(begin);
        SleepAnchor {
            asleep: true,
            since: begin,
            s0: s,
            until: begin + minutes,
            q,
        }
    }
    /// Wake at t: truncate the sleep (the awake anchor carries the pressure reached).
    pub fn wake_at(&self, t: f64) -> SleepAnchor {
        let s = self.s_at(t);
        SleepAnchor::awake(t, s)
    }
}

// ---------------------------------------------------------------- energy and water

/// BMR, kcal/day (Mifflin-St Jeor 1990); if <= 0 Kleiber 70 kg^0.75 (NOT the max of the two). // [unverified] constants
pub fn bmr_kcal_day(kg: f64, cm: f64, age: f64, sex: Option<Sex>) -> f64 {
    let m = 10.0 * kg + 6.25 * cm - 5.0 * age + by_sex(sex, -161.0, 5.0, -78.0);
    let m = if age < INFANT_BELOW_Y {
        m.min(infant_bmr_kcal_day(kg, sex))
    } else {
        m
    };
    if m <= 0.0 {
        kleiber_kcal_day(kg)
    } else {
        m
    }
}
/// Kleiber 1932: 70 M^0.75 kcal/day.
pub fn kleiber_kcal_day(kg: f64) -> f64 {
    70.0 * math::powf(kg.max(0.0), 0.75)
}
/// Adult water norm, ml/day (EFSA 2010). // [unverified]
pub fn water_norm_ml_day(sex: Option<Sex>) -> f64 {
    by_sex(sex, 2000.0, 2500.0, 2250.0)
}
/// \[NEW\] Age from which the adult water norm applies, years (EFSA 2010 sets adolescents from 14
/// years at the adult values).
pub const ADULT_WATER_AGE_Y: f64 = 14.0;
/// \[NEW\] Maintenance water, ml/day (Holliday & Segar 1957, Pediatrics 19:823): 100 ml/kg for the
/// first 10 kg, 50 ml/kg for the next 10 kg, 20 ml/kg above 20 kg.
pub fn holliday_segar_ml_day(kg: f64) -> f64 {
    let kg = kg.max(0.0);
    100.0 * kg.min(10.0) + 50.0 * (kg - 10.0).clamp(0.0, 10.0) + 20.0 * (kg - 20.0).max(0.0)
}
/// \[NEW\] Water norm of a person, ml/day: the adult norm (`water_norm_ml_day`) from
/// `ADULT_WATER_AGE_Y`; below it the maintenance water of the body mass (`holliday_segar_ml_day`),
/// never more than the adult norm of the sex. A child's water turnover per kg is two to three times
/// an adult's, so the adult norm would leave a toddler drinking twice its need and still 4 % dry.
pub fn water_norm_for(kg: f64, age: f64, sex: Option<Sex>) -> f64 {
    let adult = water_norm_ml_day(sex);
    if age >= ADULT_WATER_AGE_Y {
        adult
    } else {
        holliday_segar_ml_day(kg).min(adult)
    }
}
/// effort_kcal(met_min, kg) = round(max(0, met_min) kg / 600), met_min = MET*10*minutes.
pub fn effort_kcal(met_min: f64, kg: f64) -> f64 {
    (met_min.max(0.0) * kg / 600.0).round()
}
/// Forbes 1987, 2000: dL/dF = 10.4/F, kg, of women with so much lean tissue \[A\]; a body of another size loses the same shares
/// (`Reserves::forbes`).
pub const FORBES_C: f64 = 10.4;
pub const FORBES_LEAN_KG: f64 = 45.0;
/// BMR of the first years, kcal/day (Schofield 1985, under 3 years): 59.5 kg - 30.4 (boys), 58.3 kg - 31.1 (girls). The
/// formula of the adults gives a newborn twice what it burns.
const INFANT_BELOW_Y: f64 = 3.0;
fn infant_bmr_kcal_day(kg: f64, sex: Option<Sex>) -> f64 {
    let of = |k: f64, c: f64| k * kg - c;
    by_sex(sex, of(58.317, 31.1), of(59.512, 30.4), of(58.9, 30.8))
}
/// Lethal lean loss (Cahill 2006; Leiter & Marliss 1982). // [unverified]
pub const LETHAL_LEAN_FRAC: f64 = 0.30;
/// Minimum urine: 600 mosm/day at 1200 mosm/kg -> 500 ml per Earth day. // [unverified]
pub const MIN_URINE_ML_DAY: f64 = 600.0 / 1200.0 * 1000.0;
/// Urine per ml of sea water (chloride limit, Schmidt-Nielsen). // [unverified]
pub const SEA_URINE_PER_ML: f64 = 1.4;
/// Salt of the water, g/kg, from which it takes more out of a body than it brings: that of the sea, 35, over what goes with it.
pub const KIDNEYS_BEAR_SALT: f64 = 35.0 / SEA_URINE_PER_ML;
/// Dehydration event edges, % of mass (Cheuvront & Kenefick 2014; ACSM 2007).
pub const EVENT_PCT: [f64; 3] = [2.0, 5.0, 10.0];
/// Lethal water loss share of TBW (Adolph 1947, lower bound chosen).
pub const LETHAL_TBW_FRAC: f64 = 0.20;

/// Essential fat share of initial mass (ACE): M 0.03, F 0.12, unknown 0.075.
pub fn essential_fat_frac(sex: Option<Sex>) -> f64 {
    by_sex(sex, 0.12, 0.03, 0.075)
}

/// From this age on the adult formula of body water holds alone \[unverified\].
const TBW_ADULT_Y: f64 = 16.0;
/// Over so many years before it the formula of a child passes into it, so nobody's water jumps on a birthday
/// \[unverified\].
const TBW_MIX_Y: f64 = 2.0;
/// Least and most share of the mass that is water \[unverified\].
const TBW_SHARE: (f64, f64) = (0.3, 0.8);

/// Total body water, L: of an adult by Watson 1980 (Am J Clin Nutr 33:27), of a child by Mellits and Cheek 1970
/// \[unverified\]. The adult formula would give a baby more water than it weighs.
pub fn tbw_l(kg: f64, cm: f64, age: f64, sex: Option<Sex>) -> f64 {
    let grown = {
        let m = 2.447 - 0.09516 * age + 0.1074 * cm + 0.3362 * kg;
        let f = -2.097 + 0.1069 * cm + 0.2466 * kg;
        by_sex(sex, f, m, (m + f) / 2.0)
    };
    let child = {
        let m = if cm <= 132.7 {
            -1.927 + 0.465 * kg + 0.045 * cm
        } else {
            -21.993 + 0.406 * kg + 0.209 * cm
        };
        let f = if cm <= 110.8 {
            0.076 + 0.507 * kg + 0.013 * cm
        } else {
            -10.313 + 0.252 * kg + 0.154 * cm
        };
        by_sex(sex, f, m, (m + f) / 2.0)
    };
    let adult = clamp01((age - (TBW_ADULT_Y - TBW_MIX_Y)) / TBW_MIX_Y);
    let l = child + (grown - child) * adult;
    l.clamp(TBW_SHARE.0 * kg, TBW_SHARE.1 * kg)
}

/// Remembered once-only reserve events.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReserveFlag {
    Dehyd2,
    Dehyd5,
    Dehyd10,
    FatLow,
}

/// Death from the reserves.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReserveDeath {
    Water,
    Starvation,
}

/// The unified energy and water ledger (s06 3.3 + 8.2).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reserves {
    pub kg0: f64,
    pub kg: f64,
    pub cm: f64,
    pub age: f64,
    pub sex: Option<Sex>,
    pub fat_kg: f64,
    pub lean0_kg: f64,
    pub lean_kg: f64,
    pub tbw0_l: f64,
    /// Deficit to a full water store, ml (>= 0).
    pub water_def_ml: f64,
    /// Short-term food store, kcal; negative = BMR owed (hunger).
    pub store_kcal: f64,
    /// \[NEW\] 8.2 eaten, not yet absorbed.
    pub gut_kcal: f64,
    /// \[NEW\] 8.2 drunk (and food water), not yet absorbed, ml.
    pub gut_ml: f64,
    /// \[NEW\] 8.2 animals use Kleiber BMR and a water need scaled by BMR.
    #[serde(default)]
    pub kleiber: bool,
    /// \[NEW\] Mass of an adult of the species over a human's (1 = human): the human formulas are read at the size of a
    /// human of the same build and scaled by Kleiber's law. Animals (`kleiber`) keep 1.
    #[serde(default = "one")]
    pub mass_k: f64,
    /// Water norm, ml/day (`water_norm_for` the mass, age and sex; renewed by `Body::grow_to`).
    pub water_norm_ml_day: f64,
    pub dead: Option<ReserveDeath>,
    pub flags: BTreeSet<ReserveFlag>,
    /// \[NEW\] Dry matter of the short-term store and of the gut, kg.
    #[serde(default)]
    pub fuel_kg: f64,
    #[serde(default)]
    pub gut_dry_kg: f64,
    /// \[NEW\] Heat made against the cold beyond that of rest and effort, the mean of the last day, kcal per Earth day.
    #[serde(default)]
    pub cold_kcal_day: f64,
    /// \[NEW\] Tissue the healing wounds have asked for and nothing has built yet, kg.
    #[serde(default)]
    pub mend_kg: f64,
    /// \[NEW\] Growth to come, the child and the milk, and the book of all that went in and out (`crate::book`).
    #[serde(default)]
    pub due: Due,
    #[serde(default)]
    pub brood: Brood,
    #[serde(default)]
    pub book: Book,
}

fn one() -> f64 {
    1.0
}

/// \[NEW\] Most of its rest a hungry body saves, and the days of rest it has to owe until it saves two thirds of that \[A\]:
/// who fasts burns a seventh less after ten days (Benedict 1915), who starves for months a fifth less than his tissues
/// ask for (Keys 1950). He pays for it with warmth (`heat_kcal_min`), with the healing of his wounds and with endurance
/// (`hunger_mods`); what is not needed to live, growth, has stopped with the empty store.
pub const THRIFT_MOST: f64 = 0.2;
const THRIFT_DAYS: f64 = 7.0;
/// \[NEW\] Most a gut takes in, in units of the rest of its body: over weeks nobody absorbs more (Thurber et al. 2019), and
/// a stomach passes on some 2 to 3 kcal a minute.
pub const GUT_MOST: f64 = 2.5;
/// \[NEW\] What the stomach holds when it is full, ml for a kg of lean tissue to the power 3/4 \[A\]: a litre in a man, a
/// quarter of one in a child of two years, a tenth in a newborn. It is made for the body it feeds, not for its fat.
const STOMACH_ML: f64 = 47.5;
/// \[NEW\] The share of it food fills when he is sated \[A\]; the rest is drink, air and room. Who is hungry goes on eating.
const SATED: f64 = 0.4;
/// \[NEW\] Grams in a ml of cooked food \[A\]: that of water.
const FOOD_G_ML: f64 = 1.0;

/// \[NEW\] What a grown human eats at a meal until he is sated, kcal: the plate the market and the pot count by.
pub fn plate_kcal() -> f64 {
    static P: std::sync::OnceLock<f64> = std::sync::OnceLock::new();
    *P.get_or_init(|| Reserves::new(70.0, 175.0, 30.0, None, 0.17).sated_kcal())
}
/// \[NEW\] Meals of a grown human in so many minutes, as his rest at the work of a common day fills him.
pub fn plates_in(minutes: f64) -> f64 {
    let r = Reserves::new(70.0, 175.0, 30.0, None, 0.17);
    f64::from(r.meals_for(r.bmr() * COMMON_PAL * minutes / EARTH_DAY_MIN))
}
/// \[NEW\] What a common day burns over its rest \[A\].
const COMMON_PAL: f64 = 1.25;

/// \[NEW\] The share of the fat that lies under the skin \[A\], its density, kg/m3, and its conductivity, W/(m K).
const SKIN_FAT: f64 = 0.8;
const FAT_KG_M3: f64 = 900.0;
const FAT_K_W_MK: f64 = 0.21;

/// Fat a starved body keeps, share of its lean tissue.
const LEAST_FAT: f64 = 2e-5;
/// Longest piece of the water/energy ledger, min (conservation feedback). // [NEW]
pub const LEDGER_CHUNK_MIN: f64 = 10.0;

/// Losses of one step that flow in from other peers (sweat, alcohol diuresis, vomiting...).
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct StepLosses {
    /// Average MET of the step (1 = rest).
    pub met: f64,
    pub sweat_ml: f64,
    pub vomit: u32,
    pub diuresis_ml: f64,
    /// Insensible loss of the step from the thermal model, ml (None = use the norm).
    pub insensible_ml: Option<f64>,
    /// \[NEW\] 8.10 extra energy demand, kcal/day.
    pub extra_kcal_day: f64,
    /// \[NEW\] Water a human adult loses over the step by the bowel, ml (an illness, a food poisoning); a smaller body
    /// loses less.
    pub purge_ml: f64,
    /// \[NEW\] Heat the body made against the cold beyond that of rest and effort, kcal.
    pub cold_kcal: f64,
}

impl Reserves {
    /// new_reserves(kg, cm, age, sex, fat_frac).
    pub fn new(kg: f64, cm: f64, age: f64, sex: Option<Sex>, fat_frac: f64) -> Reserves {
        Reserves::of_kind(kg, cm, age, sex, fat_frac, 1.0)
    }
    /// \[NEW\] The reserves of a body of a species whose adult has `mass_k` times the mass of a human one.
    pub fn of_kind(
        kg: f64,
        cm: f64,
        age: f64,
        sex: Option<Sex>,
        fat_frac: f64,
        mass_k: f64,
    ) -> Reserves {
        let fat = kg * fat_frac;
        let mut r = Reserves {
            kg0: kg,
            kg,
            cm,
            age,
            sex,
            fat_kg: fat,
            lean0_kg: kg - fat,
            lean_kg: kg - fat,
            tbw0_l: 0.0,
            water_def_ml: 0.0,
            store_kcal: 0.0,
            gut_kcal: 0.0,
            gut_ml: 0.0,
            kleiber: false,
            mass_k,
            water_norm_ml_day: 0.0,
            dead: None,
            flags: BTreeSet::new(),
            fuel_kg: 0.0,
            gut_dry_kg: 0.0,
            cold_kcal_day: 0.0,
            mend_kg: 0.0,
            due: Due::default(),
            brood: Brood::default(),
            book: Book::default(),
        };
        r.tbw0_l = r.tbw_of();
        r.water_norm_ml_day = r.norm_of();
        r
    }
    /// Total body water of the starting mass at this age and height, L: that of a human of the same build (`tbw_l`), by
    /// the mass.
    pub(crate) fn tbw_of(&self) -> f64 {
        let k = self.mass_k;
        k * tbw_l(self.kg0 / k, self.cm / math::cbrt(k), self.age, self.sex)
    }
    /// The water of this body over that of the human adult the losses in a sickness are told for: a child, or a body of
    /// a small species, loses the same share of its water as he does. At most what the adult of its species has.
    fn loss_share(&self) -> f64 {
        (self.tbw0_l / tbw_l(70.0, 175.0, 30.0, self.sex)).min(self.mass_k.max(1.0))
    }
    /// Water norm of the mass now, ml/day: that of a human of the same build (`water_norm_for`), by Kleiber's law.
    pub(crate) fn norm_of(&self) -> f64 {
        let k = self.mass_k;
        math::powf(k, 0.75) * water_norm_for(self.kg / k, self.age, self.sex)
    }
    /// BMR now, kcal/day.
    pub fn bmr(&self) -> f64 {
        if self.kleiber {
            kleiber_kcal_day(self.kg)
        } else {
            let k = self.mass_k;
            math::powf(k, 0.75)
                * bmr_kcal_day(self.kg / k, self.cm / math::cbrt(k), self.age, self.sex)
        }
    }
    /// \[NEW\] The part of its rest the body saves in this hunger, 0 to `THRIFT_MOST`, by the days of rest it owes.
    pub fn thrift(&self) -> f64 {
        let owed_days = self.owed_min() / EARTH_DAY_MIN;
        THRIFT_MOST * (1.0 - math::exp(-owed_days / THRIFT_DAYS))
    }
    /// \[NEW\] What it burns at rest now, kcal a minute: its rest less what it saves.
    fn rest_kcal_min(&self) -> f64 {
        self.kcal_per_min() * (1.0 - self.thrift())
    }
    /// \[NEW\] What this body has against the cold for each m2 of its `area_m2` of skin, by the measure of a grown human: the
    /// heat of its rest as hunger leaves it, its flesh and the fat under its skin, the food of its muscles, its fur. Fur grows
    /// with the body: `coat_clo` is that of a grown one, and a hair is as much shorter as the body is.
    pub fn shell(&self, area_m2: f64, coat_clo: f64) -> Shell {
        static MAN: std::sync::OnceLock<[f64; 3]> = std::sync::OnceLock::new();
        let man = MAN.get_or_init(|| Reserves::new(70.0, 175.0, 30.0, None, 0.17).per_m2(1.85));
        let own = self.per_m2(area_m2);
        let flesh = own[1] / man[1];
        Shell {
            basal_w_m2: BASAL_W_M2 * own[0] / man[0],
            tissue_r: (TISSUE_R - man[2]) * flesh + own[2],
            shiver_j_m2: SHIVER_RESERVE_J_M2 * flesh,
            coat_clo: coat_clo * self.cm / (175.0 * math::cbrt(self.mass_k)),
        }
    }
    /// \[NEW\] `shell` of a grown body of a population.
    pub fn grown_shell(pop: &crate::profile::PopulationParams) -> Shell {
        let k = pop.mass_k;
        let cm = 175.0 * math::cbrt(k);
        let r = Reserves::of_kind(70.0 * k, cm, 30.0, None, 0.17, k);
        r.shell(1.85 * math::powf(k, 2.0 / 3.0), pop.coat_clo)
    }
    /// Heat of rest, W, lean tissue, kg, and resistance of the fat under the skin, m2 K/W, all for a m2 of skin.
    fn per_m2(&self, area_m2: f64) -> [f64; 3] {
        let a = area_m2.max(1e-9);
        [
            self.rest_kcal_min() * crate::book::KCAL_J / 60.0 / a,
            self.lean_kg / a,
            SKIN_FAT * self.fat_kg / (FAT_KG_M3 * a) / FAT_K_W_MK,
        ]
    }
    /// \[NEW\] What is left for healing, 1 down to 0 where the body saves all it can (`healing::heal_days`).
    pub fn heals(&self) -> f64 {
        1.0 - self.thrift() / THRIFT_MOST
    }
    /// \[NEW\] What a full stomach of the common cooked food holds, kcal.
    pub fn full_kcal(&self) -> f64 {
        let kg = STOMACH_ML * math::powf(self.lean0_kg.max(0.0), 0.75) * FOOD_G_ML / 1000.0;
        kg * we_contracts::makeup::kcal_per_kg(we_contracts::larder::market().cookshop.as_str())
    }
    /// \[NEW\] What he eats of it until he is sated when nothing is owed, kcal.
    pub fn sated_kcal(&self) -> f64 {
        SATED * self.full_kcal()
    }
    /// \[NEW\] What he eats at a meal now, kcal: until he is sated, and the more of a full stomach the nearer the food he
    /// owes comes to a day of rest.
    pub fn meal_kcal(&self) -> f64 {
        let hunger = clamp01(self.owed_kcal() / self.bmr().max(1e-9));
        self.full_kcal() * (SATED + (1.0 - SATED) * hunger)
    }
    /// \[NEW\] Meals that bring so many kcal, each until he is sated; at least one.
    pub fn meals_for(&self, kcal: f64) -> u32 {
        (kcal / self.sated_kcal().max(1e-9)).ceil().max(1.0) as u32
    }
    /// \[NEW\] The most the gut takes in over so many minutes, kcal.
    pub fn gut_kcal_in(&self, minutes: f64) -> f64 {
        GUT_MOST * self.kcal_per_min() * minutes
    }
    /// \[NEW\] How many times that of a human the gut takes of water: as the water a body needs, by
    /// Kleiber's law (`norm_of`). A gut of one size for all starves the large species.
    pub fn meal_x(&self) -> f64 {
        math::powf(self.mass_k, 0.75)
    }
    pub fn kcal_per_min(&self) -> f64 {
        self.bmr() / EARTH_DAY_MIN
    }
    pub fn ml_per_min(&self) -> f64 {
        self.water_norm_ml_day / EARTH_DAY_MIN
    }
    /// Capacity of the short-term food store (a world day of BMR, floored at 7.18's hours).
    pub fn food_cap(&self, day_min: f64, p: &BodyParams) -> f64 {
        self.kcal_per_min() * (day_min * FOOD_STORE_DAYS).max(p.food_store_floor_h * 60.0)
    }
    /// Water store capacity, ml.
    pub fn water_cap(&self, day_min: f64, p: &BodyParams) -> f64 {
        self.ml_per_min()
            * (day_min * WATER_STORE_DAYS).max(p.food_store_floor_h * 60.0 * WATER_STORE_DAYS)
    }
    /// dehydration_pct = deficit / 1000 / kg0 * 100.
    pub fn dehydration_pct(&self) -> f64 {
        if self.kg0 <= 0.0 {
            return 0.0;
        }
        self.water_def_ml / 1000.0 / self.kg0 * 100.0
    }
    /// \[NEW\] Food still owed, kcal: the store deficit less the food already in the gut
    /// (requests/we-sim.md 12: the daily intake a ration must still supply).
    pub fn owed_kcal(&self) -> f64 {
        (-self.store_kcal - self.gut_kcal).max(0.0)
    }
    /// \[NEW\] Dehydration as the person feels it: the deficit less the water already in the gut.
    /// Drinking quenches thirst before the water is absorbed (pre-absorptive satiation: oral and
    /// gastric signals stop drinking within minutes; Rolls et al. 1980, Physiol. Behav. 25),
    /// so a felt deficit ignores water still on its way.
    pub fn felt_dehydration_pct(&self) -> f64 {
        if self.kg0 <= 0.0 {
            return 0.0;
        }
        (self.water_def_ml - self.gut_ml).max(0.0) / 1000.0 / self.kg0 * 100.0
    }
    /// \[NEW\] Water a drink to satiety takes, ml: the felt deficit, at least `min_ml` and at
    /// most `DRINK_BOUT_MAX_ML` (requests/we-sim.md 9: a thirsty person drinks more than a glass).
    pub fn drink_to_satiety_ml(&self, min_ml: f64) -> f64 {
        let felt = (self.water_def_ml - self.gut_ml).max(0.0);
        felt.min(DRINK_BOUT_MAX_ML * self.meal_x())
            .max(min_ml.max(0.0))
    }
    /// \[NEW\] Most water the gut takes in over so many minutes, ml.
    pub fn gut_ml_in(&self, minutes: f64, p: &BodyParams) -> f64 {
        p.gut_absorb_ml_min * self.meal_x() * minutes
    }
    /// \[NEW\] What a body beside a full jug drinks in so many minutes, ml: as much as it misses, one drink after the other as
    /// fast as the gut takes them. Thirst wakes a sleeper.
    pub fn drink_over_ml(&self, minutes: f64, asleep: bool, p: &BodyParams) -> f64 {
        if asleep && self.felt_dehydration_pct() < THIRST_WAKES_PCT {
            return 0.0;
        }
        (self.water_def_ml - self.gut_ml).clamp(0.0, self.gut_ml_in(minutes, p))
    }
    /// \[NEW\] How far hunger has eaten into the lean tissue, 0..=5: fifths of the loss that kills a body without fat, so 5
    /// comes with death, as with water. Who has only lived on his fat is hungry (`NeedsView::food_level`), not worn out.
    /// \[unverified\]: the even steps.
    pub fn wasting_level(&self) -> u8 {
        if !(self.lean0_kg > 0.0) {
            return 0;
        }
        let part = (1.0 - self.lean_kg / self.lean0_kg) / LETHAL_LEAN_FRAC;
        level_of(part, &[0.2, 0.4, 0.6, 0.8, 1.0])
    }
    /// The lethal dehydration, % mass.
    pub fn lethal_pct(&self) -> f64 {
        LETHAL_TBW_FRAC * self.tbw0_l / self.kg0 * 100.0
    }
    /// \[NEW\] Least urine per Earth day, ml: `MIN_URINE_ML_DAY` (an adult's solute load) scaled by
    /// the water norm against the adult norm of the sex. The solute load follows the energy turnover,
    /// and so does the maintenance water (Holliday & Segar: about 1 ml per kcal), so a child's least
    /// urine is the same share of its norm as an adult's. Adults keep 500 ml exactly; another species has both by its
    /// mass to the power 0.75.
    pub fn min_urine_ml_day(&self) -> f64 {
        let f = math::powf(self.mass_k, 0.75);
        let adult = f * water_norm_ml_day(self.sex);
        let least = f * MIN_URINE_ML_DAY;
        if self.water_norm_ml_day >= adult || adult <= 0.0 {
            least
        } else {
            least * (self.water_norm_ml_day / adult).max(0.0)
        }
    }
    /// \[NEW\] Energy the ledger spends over `minutes` world minutes at a mean MET `met` (a value
    /// <= 0 counts as rest, 1) with an extra demand of `extra_kcal_day`, kcal: BMR per Earth day plus
    /// the work above rest, exactly the debit of `step` (s06 3.3). Physiological rates run per Earth
    /// minute whatever the local day length, so a ration sized by this keeps the mass, while a ration
    /// per local day overfeeds on a short day and starves on a long one (integration v2, T1). The work of a small
    /// species costs more per kg, so that a MET stays the same multiple of its rest.
    pub fn spend_kcal(&self, minutes: f64, met: f64, extra_kcal_day: f64) -> f64 {
        let minutes = minutes.max(0.0);
        self.rest_kcal_min() * minutes
            + self.effort_kcal(minutes, met)
            + extra_kcal_day / EARTH_DAY_MIN * minutes
    }
    /// The part of `spend_kcal` above rest, kcal.
    fn effort_kcal(&self, minutes: f64, met: f64) -> f64 {
        (met - 1.0).max(0.0) * self.kg * math::powf(self.mass_k, -0.25) * minutes / 60.0
    }
    /// \[NEW\] The heat of rest and effort, kcal a minute: what the ledger spends less the work that leaves the body. The
    /// heat balance has it from here.
    pub fn heat_kcal_min(&self, met: f64) -> f64 {
        self.rest_kcal_min() + self.effort_kcal(1.0, met) * (1.0 - WORK_SHARE)
    }
    /// BMR minutes owed.
    pub fn owed_min(&self) -> f64 {
        (-self.store_kcal).max(0.0) / self.kcal_per_min().max(1e-9)
    }
    /// Eat: food energy goes to the gut (absorbed over time), food water too.
    pub fn eat(&mut self, kcal: f64, water_ml: f64) {
        self.eat_meal(Meal {
            water_ml,
            ..Meal::cooked(kcal)
        });
    }
    /// \[NEW\] `eat` of a meal whose dry matter is known.
    pub fn eat_meal(&mut self, m: Meal) {
        let (kcal, ml, dry) = (m.kcal.max(0.0), m.water_ml.max(0.0), m.dry_kg.max(0.0));
        self.gut_kcal += kcal;
        self.gut_ml += ml;
        self.gut_dry_kg += dry;
        self.book.food_kcal += kcal;
        self.book.food_kg += dry;
        self.book.food_water_kg += ml / 1000.0;
    }
    /// Drink fresh (to the gut) or sea water (net loss 0.4 of the volume, immediately: 1.4 ml urine per ml).
    pub fn drink(&mut self, ml: f64, sea: bool) {
        let ml = ml.max(0.0);
        self.book.drunk_kg += ml / 1000.0;
        if sea {
            self.book.urine_kg += SEA_URINE_PER_ML * ml / 1000.0;
            self.water_def_ml = (self.water_def_ml + (SEA_URINE_PER_ML - 1.0) * ml).max(0.0);
        } else {
            self.gut_ml += ml;
        }
    }

    /// \[NEW\] dL/dF * F of this body, kg.
    fn forbes(&self) -> f64 {
        FORBES_C * self.lean0_kg.max(1e-6) / FORBES_LEAN_KG
    }

    /// Burn 'kcal' of tissue (closed form of the Forbes partition, exact for any chunking), with c = `forbes` and the
    /// worth of fat and lean of `book::tissue`: E = c lean ln(F0/F1) + fat (F0 - F1); L1 = L0 - c ln(F0/F1).
    /// Below a hundred-thousandth of the lean mass as fat the remainder burns lean only.
    pub fn burn(&mut self, kcal: f64) {
        if kcal <= 0.0 {
            return;
        }
        let (c, t) = (self.forbes(), tissue());
        let f_min = LEAST_FAT * self.lean0_kg;
        let a = c * t.lean_kcal_kg;
        let f0 = self.fat_kg.max(0.0);
        let mut left = kcal;
        if f0 > f_min {
            let e_to_min = a * math::ln(f0 / f_min) + t.fat_kcal_kg * (f0 - f_min);
            if left >= e_to_min {
                self.lean_kg -= c * math::ln(f0 / f_min);
                self.fat_kg = f_min;
                left -= e_to_min;
            } else {
                // Newton on g(F1) = a ln(f0/F1) + 7700 (f0 - F1) - left, decreasing in F1.
                let mut f1 = (f0 - left / (t.fat_kcal_kg + a / f0)).max(f_min);
                for _ in 0..60 {
                    let g = a * math::ln(f0 / f1) + t.fat_kcal_kg * (f0 - f1) - left;
                    let dg = -a / f1 - t.fat_kcal_kg;
                    let next = (f1 - g / dg).clamp(f_min, f0);
                    if (next - f1).abs() <= 1e-13 * f0.max(1.0) {
                        f1 = next;
                        break;
                    }
                    f1 = next;
                }
                self.lean_kg -= c * math::ln(f0 / f1);
                self.fat_kg = f1;
                left = 0.0;
            }
        }
        if left > 0.0 {
            self.lean_kg -= left / t.lean_kcal_kg;
        }
        self.fat_kg = self.fat_kg.max(0.0);
        self.lean_kg = self.lean_kg.max(0.0);
        self.kg = self.fat_kg + self.lean_kg;
    }

    /// Store 'kcal' as fat.
    pub fn store_fat(&mut self, kcal: f64) {
        if kcal > 0.0 {
            self.fat_kg += kcal / tissue().fat_kcal_kg;
            self.kg = self.fat_kg + self.lean_kg;
        }
    }

    /// Builds tissue out of 'kcal': the way of `burn` back, by the same partition, until the lean tissue is what this
    /// body has when nothing is missing; the rest becomes fat. So a hunger and the meal that ends it leave the
    /// body as it was.
    pub fn rebuild(&mut self, kcal: f64) {
        if !(kcal > 0.0) {
            return;
        }
        let missing = (self.lean0_kg - self.lean_kg).max(0.0);
        if missing <= 0.0 {
            self.store_fat(kcal);
            return;
        }
        let (c, t) = (self.forbes(), tissue());
        let a = c * t.lean_kcal_kg;
        // Below the floor of `burn` lean tissue was burnt alone, and is built alone up to what the curve begins at.
        let f0 = self.fat_kg.max(LEAST_FAT * self.lean0_kg);
        // The most the fat can be over f0 before the lean tissue is whole; the energy it takes to come there.
        let full = missing / c;
        let spent = |x: f64| a * x + t.fat_kcal_kg * f0 * (math::exp(x) - 1.0);
        let x = if kcal >= spent(full) {
            full
        } else {
            // Newton on spent(x) = kcal, x = ln(F1/F0): convex and increasing, so from above it comes down to the root.
            let mut x = full.min(kcal / a);
            for _ in 0..60 {
                let next = x - (spent(x) - kcal) / (a + t.fat_kcal_kg * f0 * math::exp(x));
                let next = next.clamp(0.0, full);
                let done = (next - x).abs() <= 1e-13;
                x = next;
                if done {
                    break;
                }
            }
            x
        };
        let rest = (kcal - spent(x)).max(0.0);
        self.lean_kg = if x >= full {
            self.lean0_kg
        } else {
            self.lean_kg + c * x
        };
        self.fat_kg += f0 * (math::exp(x) - 1.0);
        self.kg = self.fat_kg + self.lean_kg;
        if x >= full {
            self.store_fat(rest);
        }
    }

    /// Add energy to the short-term store: debts are repaid first, and with them the tissue they burnt; overflow above
    /// the cap rebuilds what is still missing and goes to fat.
    pub(crate) fn credit(&mut self, kcal: f64, cap: f64) {
        let owed_before = (-self.store_kcal).max(0.0);
        self.store_kcal += kcal;
        let owed_after = (-self.store_kcal).max(0.0);
        self.rebuild(owed_before - owed_after);
        if self.store_kcal > cap {
            let over = self.store_kcal - cap;
            self.store_kcal = cap;
            self.rebuild(over);
        }
    }
    /// Draw energy from the short-term store; a growing debt burns tissue.
    pub(crate) fn debit(&mut self, kcal: f64) {
        let owed_before = (-self.store_kcal).max(0.0);
        self.store_kcal -= kcal;
        let owed_after = (-self.store_kcal).max(0.0);
        self.burn(owed_after - owed_before);
    }

    /// step_reserves (s06 3.3 + 8.2) over 'minutes' world minutes. Returns once-only events and a death.
    /// What is in the gut at the start is intake of this step: it arrives evenly over the step (see the
    /// module header) and is absorbed as it arrives, at most at the gut rates of `BodyParams`.
    pub fn step(
        &mut self,
        minutes: f64,
        loss: &StepLosses,
        day_min: f64,
        p: &BodyParams,
    ) -> (Vec<BodyEventKind>, Option<DeathCause>) {
        // The conservation rule depends on the deficit, so long steps are cut into LEDGER_CHUNK_MIN
        // pieces, and all the losses are spread evenly over them.
        let n = (minutes / LEDGER_CHUNK_MIN).ceil().max(1.0);
        if self.dead.is_none() && minutes > 0.0 {
            let c = loss.cold_kcal / minutes * EARTH_DAY_MIN;
            self.cold_kcal_day += (c - self.cold_kcal_day) * (minutes / EARTH_DAY_MIN).min(1.0);
        }
        // What is thrown up is first what the gut holds.
        let share = self.loss_share();
        let vomit = self.throw_up(share * p.cfg.vomit_ml * f64::from(loss.vomit));
        let loss = &StepLosses {
            vomit: 0,
            purge_ml: loss.purge_ml + vomit / share.max(1e-9),
            ..loss.clone()
        };
        if n <= 1.0 {
            let (kcal, ml) = (self.gut_kcal, self.gut_ml);
            return self.step_once(minutes, loss, day_min, p, kcal, ml);
        }
        let k = 1.0 / n;
        let (gut_kcal0, gut_ml0) = (self.gut_kcal, self.gut_ml);
        let mut ev = Vec::new();
        let last = n as u64 - 1;
        for i in 0..(n as u64) {
            // Intake arrived by the end of this piece and not yet absorbed (a backlog the gut rate
            // left behind is absorbed in later pieces); the last piece may take the whole rest.
            let (kcal, ml) = if i == last {
                (self.gut_kcal, self.gut_ml)
            } else {
                let arrived = (i + 1) as f64 * k;
                (
                    (gut_kcal0 * arrived - (gut_kcal0 - self.gut_kcal)).clamp(0.0, self.gut_kcal),
                    (gut_ml0 * arrived - (gut_ml0 - self.gut_ml)).clamp(0.0, self.gut_ml),
                )
            };
            let part = StepLosses {
                met: loss.met,
                sweat_ml: loss.sweat_ml * k,
                vomit: 0,
                diuresis_ml: loss.diuresis_ml * k,
                insensible_ml: loss.insensible_ml.map(|x| x * k),
                extra_kcal_day: loss.extra_kcal_day,
                purge_ml: loss.purge_ml * k,
                cold_kcal: loss.cold_kcal * k,
            };
            let (e, d) = self.step_once(minutes * k, &part, day_min, p, kcal, ml);
            ev.extend(e);
            if d.is_some() {
                return (ev, d);
            }
        }
        (ev, None)
    }

    /// One ledger piece; `kcal_in` and `ml_in` are the gut contents this piece may absorb (arrived).
    fn step_once(
        &mut self,
        minutes: f64,
        loss: &StepLosses,
        day_min: f64,
        p: &BodyParams,
        kcal_in: f64,
        ml_in: f64,
    ) -> (Vec<BodyEventKind>, Option<DeathCause>) {
        let mut ev = Vec::new();
        if self.dead.is_some() || minutes <= 0.0 {
            return (ev, None);
        }
        let cap = self.food_cap(day_min, p);
        // gut absorption of what has arrived, linear in time up to the gut rates
        let k_abs = kcal_in
            .min(self.gut_kcal)
            .min(self.gut_kcal_in(minutes))
            .max(0.0);
        // The dry matter goes with its energy.
        let dry_abs = if self.gut_kcal > k_abs {
            self.gut_dry_kg * k_abs / self.gut_kcal
        } else {
            self.gut_dry_kg
        };
        self.gut_dry_kg -= dry_abs;
        self.gut_kcal -= k_abs;
        let ml_abs = ml_in
            .min(self.gut_ml)
            .min(self.gut_ml_in(minutes, p))
            .max(0.0);
        self.gut_ml -= ml_abs;
        let need = self.spend_kcal(minutes, loss.met, loss.extra_kcal_day) + loss.cold_kcal;
        let work = WORK_SHARE * self.effort_kcal(minutes, loss.met);
        let was = self.was();
        self.credit(k_abs, cap);
        self.debit(need);
        let heat = need - work + self.build(minutes, day_min);
        let stool = dry_abs * STOOL_SHARE;
        self.book.stool_dry_kg += stool;
        let tissue_ml = self.close(&was, k_abs, dry_abs - stool, heat, work);
        // water: the norm is what must be drunk; what burning makes leaves besides
        let made = crate::book::MADE_WATER_KG_KCAL * (heat + work) * 1000.0;
        let stool_ml = stool * STOOL_WATER * 1000.0;
        let norm = self.ml_per_min() * minutes;
        let vapour = loss.insensible_ml.unwrap_or(VAPOUR_SHARE * norm);
        let mut water = (norm + made).max(vapour + stool_ml);
        let pct = self.dehydration_pct();
        if loss.insensible_ml.is_some() {
            let low = vapour + stool_ml + self.min_urine_ml_day() / EARTH_DAY_MIN * minutes;
            water = water.max(low);
            if pct >= p.cfg.conserve_from_pct {
                water -= (water - low) * (pct / 3.0).min(1.0);
            }
        }
        let sick = self.loss_share() * loss.purge_ml;
        let urine = water - vapour - stool_ml + loss.diuresis_ml;
        let b = &mut self.book;
        b.vapour_kg += vapour / 1000.0;
        b.sweat_kg += loss.sweat_ml / 1000.0;
        b.stool_kg += stool_ml / 1000.0;
        b.sick_kg += sick / 1000.0;
        b.urine_kg += urine / 1000.0;
        // What the burnt tissue sets free counts against the losses, and what is built takes its water.
        let out = water + loss.sweat_ml + loss.diuresis_ml + sick + tissue_ml;
        self.dry_out(out - ml_abs);
        // events
        let pct = self.dehydration_pct();
        for (edge, flag) in EVENT_PCT.iter().zip([
            ReserveFlag::Dehyd2,
            ReserveFlag::Dehyd5,
            ReserveFlag::Dehyd10,
        ]) {
            if pct >= *edge && self.flags.insert(flag) {
                ev.push(BodyEventKind::Dehydration { pct: *edge as u8 });
            }
        }
        let ess = essential_fat_frac(self.sex) * self.kg0;
        if self.fat_kg <= 1.5 * ess && self.flags.insert(ReserveFlag::FatLow) {
            ev.push(BodyEventKind::FatLow);
        }
        let death = if self.water_def_ml / 1000.0 >= LETHAL_TBW_FRAC * self.tbw0_l {
            self.dead = Some(ReserveDeath::Water);
            Some(DeathCause::Thirst)
        } else if (self.fat_kg <= ess && self.lean_kg <= (1.0 - LETHAL_LEAN_FRAC) * self.lean0_kg)
            || self.lean_kg <= 0.55 * self.lean0_kg
        {
            self.dead = Some(ReserveDeath::Starvation);
            Some(DeathCause::Starvation)
        } else {
            None
        };
        (ev, death)
    }

    /// hunger_mods (s06 3.3; owner body.dehyd_mods, body.starve_mods; strength k from Keys 1950).
    /// None when all four multipliers are exactly 1.
    pub fn hunger_mods(&self, p: &BodyParams) -> Option<Capacities> {
        let pct = self.dehydration_pct();
        let loss = (1.0 - self.kg / self.kg0).max(0.0);
        let d = &p.cfg.dehyd_mods;
        let s = &p.cfg.starve_mods;
        let f = |(start, per): (f64, f64)| (1.0 - per * (pct - start).max(0.0)).max(d.floor);
        let g = |k: f64| (1.0 - k * loss).max(s.floor);
        let mut m = caps_one();
        // What the body saves it lacks at work.
        m.endurance = f(d.endurance) * g(s.endurance) * (1.0 - self.thrift());
        m.cognition = f(d.cognition) * g(s.cognition);
        m.strength = f(d.strength) * g(s.strength);
        m.speed = f(d.speed) * g(s.speed);
        if m.endurance == 1.0 && m.cognition == 1.0 && m.strength == 1.0 && m.speed == 1.0 {
            None
        } else {
            Some(m)
        }
    }
}

/// Count of thresholds reached (inclusive).
fn level_of(x: f64, thresholds: &[f64]) -> u8 {
    thresholds.iter().filter(|&&t| x >= t).count() as u8
}

/// Sleep level 0..5 of an awake-equivalent of `awake_min` minutes on a world day of `day_min` minutes
/// (s06 3.2: `SLEEP_LEVEL_H` hours of a 24 h day, stretched with the day; an edge belongs to the higher
/// level). It is the level of the sleep pressure, asleep or not; `NeedsView::sleep_level` is 0 in sleep.
pub fn sleep_level_of(awake_min: f64, day_min: f64) -> u8 {
    level_of(
        awake_min,
        &SLEEP_LEVEL_H.map(|h| h * 60.0 * day_min / EARTH_DAY_MIN),
    )
}

/// Slow needs of one organism.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Needs {
    pub sleep: SleepAnchor,
    pub reserves: Reserves,
}

/// \[NEW\] \[unverified\] Most water one drinking bout takes, ml. Rehydrating adults drink about
/// 0.5-1 l in the first minutes after access to water (Greenleaf 1992, "voluntary
/// dehydration"); 1 l here.
pub const DRINK_BOUT_MAX_ML: f64 = 1000.0;
/// \[NEW\] The thirst that wakes a sleeper, % of the body \[A\]: the first at which a body does worse.
const THIRST_WAKES_PCT: f64 = 2.0;

/// Levels 0..5 and per-mille read-outs (needs.view of s06 3.2).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NeedsView {
    pub asleep: bool,
    pub awake_min: f64,
    /// S - C, permille.
    pub sleepy_pm: f64,
    /// 0..1000+ (1000 = store and gut empty): a meal stills hunger when it is eaten and not when it is absorbed, as a
    /// drink stills thirst (`Reserves::felt_dehydration_pct`).
    pub hunger_pm: f64,
    pub thirst_pm: f64,
    pub food_kcal: f64,
    pub water_ml: f64,
    pub dehydration_pct: f64,
    pub sleep_level: u8,
    pub food_level: u8,
    pub water_level: u8,
    /// min(5, max(sleep, wasting, water)): hunger alone takes no strength, the tissue it burnt does.
    pub exhausted: u8,
    /// \[NEW\] Thirst level as felt (same thresholds as `water_level`, on
    /// `Reserves::felt_dehydration_pct`): what an observation reports and what thirst pain uses
    /// (s06 3.16, 3.26). `water_level` stays the physiological level that drives harm and death.
    #[serde(default)]
    pub felt_water_level: u8,
}

impl Needs {
    /// Start state (owner): woke at 07:00 local, not more than 16 h ago; S at wake = s_norm; food
    /// store 1/3 day of BMR; water 1/4 of the daily norm (as a deficit). On a longer day than ours both are those of
    /// ours: a body does not come into the world thirsty because its planet turns slowly.
    pub fn start(
        reserves: Reserves,
        now_min: f64,
        local_min: f64,
        day_min: f64,
        p: &BodyParams,
    ) -> Needs {
        let wake_local = START_WAKE_FRACTION * day_min;
        let ago = (local_min - wake_local).rem_euclid(day_min).min(NORM_WAKE);
        let mut r = reserves;
        let part = day_min.min(EARTH_DAY_MIN);
        r.store_kcal = r.kcal_per_min() * part / 3.0;
        r.fuel_kg = Meal::cooked(r.store_kcal).dry_kg * (1.0 - STOOL_SHARE);
        let cap = r.water_cap(part, p);
        r.water_def_ml = (cap - 0.25 * r.water_norm_ml_day * part / EARTH_DAY_MIN).max(0.0);
        Needs {
            sleep: SleepAnchor::awake(now_min - ago, s_norm()),
            reserves: r,
        }
    }

    /// Levels and read-outs at world minute t.
    pub fn view(&self, t: f64, local_min: f64, day_min: f64, p: &BodyParams) -> NeedsView {
        let r = &self.reserves;
        let k = day_min / EARTH_DAY_MIN;
        let s = self.sleep.s_at(t);
        let asleep = self.sleep.asleep_at(t);
        let awake_min = awake_equiv_min(s);
        let sleep_level = if asleep {
            0
        } else {
            sleep_level_of(awake_min, day_min)
        };
        let food_th: Vec<f64> = FOOD_LEVEL_DAYS
            .iter()
            .map(|d| d * EARTH_DAY_MIN * k)
            .collect();
        let food_level = level_of(r.owed_min(), &food_th);
        let lethal = r.lethal_pct();
        let mut water_th: Vec<f64> = [1.0, 2.0, 5.0, 10.0]
            .iter()
            .map(|x: &f64| x.min(lethal))
            .collect();
        water_th.push(lethal);
        let pct = r.dehydration_pct();
        let water_level = level_of(pct, &water_th);
        let felt_water_level = level_of(r.felt_dehydration_pct(), &water_th);
        let cap_food = r.food_cap(day_min, p);
        let water_cap = r.water_cap(day_min, p);
        let water_left = water_cap - r.water_def_ml;
        NeedsView {
            asleep,
            awake_min,
            sleepy_pm: (s * 1000.0).round() - circadian_pm(local_min, day_min),
            hunger_pm: (1000.0 * (1.0 - (r.store_kcal + r.gut_kcal) / cap_food)).round(),
            thirst_pm: (1000.0 * (1.0 - water_left / water_cap)).round(),
            food_kcal: r.store_kcal,
            water_ml: water_left,
            dehydration_pct: pct,
            sleep_level,
            food_level,
            water_level,
            exhausted: sleep_level.max(r.wasting_level()).max(water_level).min(5),
            felt_water_level,
        }
    }
}

/// Map a reserve death to its cause (helper for the stepper).
pub fn death_cause_of(d: ReserveDeath) -> Cause {
    match d {
        ReserveDeath::Water => Cause::Thirst,
        ReserveDeath::Starvation => Cause::Starvation,
    }
}

/// Clamp helper used by views.
pub fn share(x: f64) -> f64 {
    clamp01(x)
}

/// A generous clamp for per-mille values.
pub fn pm(x: f64) -> f64 {
    clamp(x, -2000.0, 100_000.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn s_process() {
        let a = SleepAnchor::awake(100.0, 0.2);
        assert!((a.s_at(100.0) - 0.2).abs() < 1e-15);
        assert!((a.s_at(100.0 + TAU_WAKE_MIN) - (1.0 - 0.8 / core::f64::consts::E)).abs() < 1e-12);
        let s = SleepAnchor {
            asleep: true,
            since: 0.0,
            s0: 0.6,
            until: 1e6,
            q: None,
        };
        assert!((s.s_at(TAU_SLEEP_MIN) - 0.6 / core::f64::consts::E).abs() < 1e-12);
        let s2 = SleepAnchor {
            asleep: true,
            since: 0.0,
            s0: 0.6,
            until: 100.0,
            q: None,
        };
        assert!(s2.asleep_at(99.0));
        assert!(!s2.asleep_at(100.0));
        // quality scales only sleep minutes
        let q = SleepAnchor {
            q: Some(0.5),
            ..s2.clone()
        };
        assert!((q.s_at(100.0) - s_sleep(0.6, 50.0)).abs() < 1e-15);
        assert!((q.s_at(150.0) - s_wake(s_sleep(0.6, 50.0), 50.0)).abs() < 1e-15);
    }

    #[test]
    fn normal_day_cycle() {
        let n = s_norm();
        let evening = s_wake(n, NORM_WAKE);
        assert!((s_sleep(evening, NORM_SLEEP) - n).abs() < 1e-12);
    }

    #[test]
    fn circadian() {
        assert_eq!(circadian_pm(17.0 * 60.0, 1440.0), 120.0);
        assert_eq!(circadian_pm(5.0 * 60.0, 1440.0), -120.0);
        assert_eq!(circadian_pm(5.0 * 60.0 + 1440.0, 1440.0), -120.0);
    }

    #[test]
    fn bmr_values() {
        assert!((bmr_kcal_day(60.0, 165.0, 25.0, Some(Sex::Female)) - 1345.25).abs() < 1e-9);
        assert!((bmr_kcal_day(80.0, 180.0, 30.0, Some(Sex::Male)) - 1780.0).abs() < 1e-9);
        assert!((bmr_kcal_day(70.0, 170.0, 40.0, None) - 1484.5).abs() < 1e-9);
        assert!((bmr_kcal_day(1.0, 10.0, 90.0, None) - kleiber_kcal_day(1.0)).abs() < 1e-12);
        assert_eq!(water_norm_ml_day(Some(Sex::Female)), 2000.0);
        assert_eq!(water_norm_ml_day(Some(Sex::Male)), 2500.0);
        assert_eq!(water_norm_ml_day(None), 2250.0);
        assert_eq!(effort_kcal(35.0 * 60.0, 60.0), 210.0);
        assert_eq!(effort_kcal(-5.0, 60.0), 0.0);
        assert!(
            (tbw_l(70.0, 175.0, 30.0, Some(Sex::Male))
                - (2.447 - 0.09516 * 30.0 + 0.1074 * 175.0 + 0.3362 * 70.0))
                .abs()
                < 1e-12
        );
    }

    fn res() -> Reserves {
        Reserves::new(70.0, 175.0, 30.0, Some(Sex::Male), 0.2)
    }

    #[test]
    fn a_small_species_burns_and_drinks_by_its_mass() {
        let sex = Some(Sex::Male);
        let k = 5.0 / 70.0;
        let small = Reserves::of_kind(5.0, 175.0 * math::cbrt(k), 30.0, sex, 0.2, k);
        let man = Reserves::of_kind(70.0, 175.0, 30.0, sex, 0.2, 1.0);
        assert_eq!(man, res(), "a human as before");
        assert_eq!(man.bmr(), bmr_kcal_day(70.0, 175.0, 30.0, sex));
        assert_eq!(
            (man.tbw0_l, man.water_norm_ml_day, man.min_urine_ml_day()),
            (tbw_l(70.0, 175.0, 30.0, sex), 2500.0, MIN_URINE_ML_DAY)
        );
        assert_eq!(
            man.spend_kcal(60.0, 3.0, 0.0),
            man.bmr() / EARTH_DAY_MIN * 60.0 + 2.0 * 70.0 * 60.0 / 60.0
        );
        let f = math::powf(k, 0.75);
        assert!(
            (small.bmr() - 227.8).abs() < 0.1 && (small.bmr() / man.bmr() - f).abs() < 1e-9,
            "{}",
            small.bmr()
        );
        assert!(
            (small.water_norm_ml_day - 345.4).abs() < 0.1,
            "{}",
            small.water_norm_ml_day
        );
        assert!((small.tbw0_l - 2.994).abs() < 0.01, "{}", small.tbw0_l);
        assert!(
            (small.min_urine_ml_day() - 69.1).abs() < 0.1,
            "{}",
            small.min_urine_ml_day()
        );
        // work is the same multiple of rest for both
        let share = |r: &Reserves| r.spend_kcal(60.0, 3.0, 0.0) / r.spend_kcal(60.0, 1.0, 0.0);
        assert!((share(&small) - share(&man)).abs() < 1e-9);
        // a save without the field is a human
        let mut j = serde_json::to_value(&man).unwrap();
        j.as_object_mut().unwrap().remove("mass_k");
        assert_eq!(serde_json::from_value::<Reserves>(j).unwrap(), man);
    }

    #[test]
    fn a_purge_leaves_the_ledger_whatever_the_step() {
        let p = BodyParams::default();
        let run = |n: usize| {
            let mut r = res();
            for _ in 0..n {
                r.step(
                    600.0 / n as f64,
                    &StepLosses {
                        met: 1.0,
                        purge_ml: 300.0 / n as f64,
                        ..StepLosses::default()
                    },
                    1440.0,
                    &p,
                );
            }
            r.water_def_ml
        };
        let dry = {
            let mut r = res();
            r.step(
                600.0,
                &StepLosses {
                    met: 1.0,
                    ..StepLosses::default()
                },
                1440.0,
                &p,
            );
            r.water_def_ml
        };
        assert!((run(1) - dry - 300.0).abs() < 1e-9 && (run(1) - run(60)).abs() < 1e-6);
    }

    #[test]
    fn a_drink_quenches_felt_thirst_before_absorption() {
        let mut r = res();
        r.water_def_ml = 2100.0;
        // Thirsty: drinks a full bout, more than a glass.
        assert_eq!(r.drink_to_satiety_ml(250.0), DRINK_BOUT_MAX_ML);
        r.drink(1000.0, false);
        assert_eq!(r.water_def_ml, 2100.0, "the gut has not absorbed it yet");
        assert!((r.felt_dehydration_pct() - 1100.0 / 1000.0 / r.kg0 * 100.0).abs() < 1e-9);
        assert!(r.felt_dehydration_pct() < r.dehydration_pct());
        // Not thirsty: the verb's own sip.
        r.water_def_ml = 0.0;
        r.gut_ml = 0.0;
        assert_eq!(r.drink_to_satiety_ml(250.0), 250.0);
    }

    #[test]
    fn burn_is_chunk_invariant() {
        let mut a = res();
        a.burn(30_000.0);
        let mut b = res();
        for _ in 0..300 {
            b.burn(100.0);
        }
        assert!((a.fat_kg - b.fat_kg).abs() < 1e-9 && (a.lean_kg - b.lean_kg).abs() < 1e-9);
        // energy conservation of the partition
        let r = res();
        let e = (r.fat_kg - a.fat_kg) * 0.0
            + r.forbes() * tissue().lean_kcal_kg * math::ln(r.fat_kg / a.fat_kg)
            + tissue().fat_kcal_kg * (r.fat_kg - a.fat_kg);
        assert!((e - 30_000.0).abs() < 1e-6);
        assert!(a.lean_kg < r.lean_kg);
    }

    #[test]
    fn insensible_conserve() {
        let p = BodyParams::default();
        // A full store: the water of burnt tissue is not in play.
        let res = || Reserves {
            store_kcal: 1000.0,
            ..res()
        };
        let mut r = res();
        r.water_def_ml = 0.03 * 70.0 * 1000.0; // 3 %
        let before = r.water_def_ml;
        let l = StepLosses {
            met: 1.0,
            insensible_ml: Some(10.0),
            ..StepLosses::default()
        };
        r.step(60.0, &l, 1440.0, &p);
        let got = r.water_def_ml - before;
        // Burning makes water, which counts against what is lost.
        let made =
            |r: &Reserves| crate::book::MADE_WATER_KG_KCAL * r.spend_kcal(60.0, 1.0, 0.0) * 1000.0;
        let low = 10.0 + 500.0 / 1440.0 * 60.0 - made(&res());
        assert!((got - low).abs() < 1e-9, "{got} vs {low}");
        let mut r0 = res();
        r0.step(
            60.0,
            &StepLosses {
                met: 1.0,
                insensible_ml: Some(10.0),
                ..StepLosses::default()
            },
            1440.0,
            &p,
        );
        assert!((r0.water_def_ml - 2500.0 / 24.0).abs() < 1e-9);
        let mut r1 = res();
        r1.step(
            60.0,
            &StepLosses {
                met: 1.0,
                sweat_ml: 123.0,
                ..StepLosses::default()
            },
            1440.0,
            &p,
        );
        assert!((r1.water_def_ml - 2500.0 / 24.0 - 123.0).abs() < 1e-9);
    }

    #[test]
    fn thirst_death_and_levels() {
        let p = BodyParams::default();
        let mut n = Needs::start(res(), 0.0, 8.0 * 60.0, 1440.0, &p);
        let mut died = None;
        let mut t = 0.0;
        while died.is_none() && t < 30.0 * 1440.0 {
            let (_, d) = n.reserves.step(
                60.0,
                &StepLosses {
                    met: 1.0,
                    ..StepLosses::default()
                },
                1440.0,
                &p,
            );
            died = d;
            t += 60.0;
        }
        assert_eq!(died, Some(DeathCause::Thirst));
        let v = n.view(t, 0.0, 1440.0, &p);
        assert_eq!(v.water_level, 5, "level 5 coincides with death by thirst");
    }

    #[test]
    fn sleep_level_edges() {
        let p = BodyParams::default();
        let n = Needs {
            sleep: SleepAnchor::awake(0.0, s_norm()),
            reserves: res(),
        };
        // awake_equiv rounds; find the minute where the level turns
        let t20 = 20.0 * 60.0;
        assert_eq!(n.view(t20 - 1.0, 0.0, 1440.0, &p).sleep_level, 0);
        assert_eq!(n.view(t20, 0.0, 1440.0, &p).sleep_level, 1);
        // Every edge belongs to the higher level, and stretches with the world day.
        for (i, h) in [20.0, 28.0, 40.0, 52.0, 72.0].into_iter().enumerate() {
            for (day_min, m) in [(1440.0, h * 60.0), (2880.0, h * 120.0)] {
                assert_eq!(
                    sleep_level_of(m - 1.0, day_min) as usize,
                    i,
                    "{h} h, day {day_min}"
                );
                assert_eq!(
                    sleep_level_of(m, day_min) as usize,
                    i + 1,
                    "{h} h, day {day_min}"
                );
            }
        }
    }

    #[test]
    fn food_level_edges() {
        let p = BodyParams::default();
        let mut r = res();
        let kpm = r.kcal_per_min();
        for (i, d) in FOOD_LEVEL_DAYS.iter().enumerate() {
            r.store_kcal = -kpm * d * 1440.0;
            let n = Needs {
                sleep: SleepAnchor::awake(0.0, s_norm()),
                reserves: r.clone(),
            };
            assert_eq!(n.view(0.0, 0.0, 1440.0, &p).food_level as usize, i + 1);
            r.store_kcal = -kpm * (d * 1440.0 - 1.0);
            let n = Needs {
                sleep: SleepAnchor::awake(0.0, s_norm()),
                reserves: r.clone(),
            };
            assert_eq!(n.view(0.0, 0.0, 1440.0, &p).food_level as usize, i);
        }
    }

    #[test]
    fn a_meal_stills_hunger_before_it_is_absorbed() {
        let p = BodyParams::default();
        let mut n = Needs::start(res(), 0.0, 8.0 * 60.0, 1440.0, &p);
        n.reserves.store_kcal = 0.0;
        let hungry = n.view(0.0, 480.0, 1440.0, &p).hunger_pm;
        n.reserves.eat(n.reserves.food_cap(1440.0, &p), 0.0);
        let full = n.view(0.0, 480.0, 1440.0, &p).hunger_pm;
        assert_eq!((hungry, full), (1000.0, 0.0));
    }

    /// \[NEW\] A grown body has the whole fur of its kind, whatever its size, a child as much less as it is shorter.
    #[test]
    fn fur_grows_with_the_body() {
        for mass_k in [0.37, 1.0, 2.76] {
            let cm = 175.0 * math::cbrt(mass_k);
            let coat = |cm: f64, kg: f64, age: f64| {
                let r = Reserves::of_kind(kg, cm, age, None, 0.17, mass_k);
                r.shell(1.85 * math::powf(kg / 70.0, 2.0 / 3.0), 10.0)
                    .coat_clo
            };
            assert!((coat(cm, 70.0 * mass_k, 30.0) - 10.0).abs() < 1e-9);
            assert!((coat(0.4 * cm, 10.0 * mass_k, 1.0) - 4.0).abs() < 1e-9);
        }
    }

    /// \[NEW\] People of every size stand the same day alike: the gut takes in what the body needs.
    #[test]
    fn a_large_body_lives_on_its_food() {
        let p = BodyParams::default();
        for mass_k in [0.083, 1.0, 2.76] {
            let cm = 175.0 * math::cbrt(mass_k);
            let mut r = Reserves::of_kind(70.0 * mass_k, cm, 30.0, Some(Sex::Male), 0.2, mass_k);
            let (kcal, ml) = (r.bmr() * 1.6, r.water_norm_ml_day * 1.6);
            let one = |met: f64| StepLosses {
                met,
                ..StepLosses::default()
            };
            // Three meals and drinks, eight hours apart.
            let store = r.store_kcal;
            for _ in 0..3 {
                r.eat(kcal / 3.0, ml / 3.0);
                r.step(480.0, &one(1.0), 1440.0, &p);
            }
            assert_eq!(r.gut_kcal, 0.0, "{mass_k}: all of it was taken in");
            assert!(r.store_kcal >= store - 1.0, "{mass_k}: {}", r.store_kcal);
            assert!(r.drink_to_satiety_ml(0.0) <= 1000.0 * r.meal_x());
        }
    }

    #[test]
    fn hunger_mods_neutral() {
        let p = BodyParams::default();
        assert!(res().hunger_mods(&p).is_none());
        let mut r = res();
        r.water_def_ml = 0.05 * 70.0 * 1000.0;
        let m = r.hunger_mods(&p).unwrap();
        assert!((m.endurance - (1.0 - 0.06 * 4.0)).abs() < 1e-12);
    }

    #[test]
    fn eating_repays_debt_into_fat() {
        let p = BodyParams::default();
        let mut r = res();
        r.store_kcal = -1000.0;
        let fat0 = r.fat_kg;
        r.eat(1500.0, 0.0);
        r.step(
            600.0,
            &StepLosses {
                met: 1.0,
                ..StepLosses::default()
            },
            1440.0,
            &p,
        );
        assert!(r.gut_kcal == 0.0);
        assert!(r.fat_kg > fat0 - 0.2);
    }
}
