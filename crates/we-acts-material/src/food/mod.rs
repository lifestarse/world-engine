//! Family FOOD (s12 3.1): eating, drinking, cooking, preserving, milling, milking, churning, feeding
//! others, breastfeeding, spoilage (Q10) and food poisoning.

pub mod data;
pub mod engine;

pub use data::{data, FoodData, FoodDef, SpoilKind};
pub use engine::*;

use crate::common::{Dice, FoodPoison, PoisonAgent, PoisonSeverity};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Labels of a food state (closed set, s12 3.1.1 FoodLabel).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FoodLabel {
    Raw,
    Sliced,
    Peeled,
    Gutted,
    Plucked,
    Washed,
    Kneaded,
    Cooked,
    Under,
    Burnt,
    Boiled,
    Smoked,
    Salted,
    Dried,
    Fermenting,
    Fermented,
    Melted,
    Chilled,
    Frozen,
    Covered,
    Stored,
}

impl FoodLabel {
    pub fn key(self) -> &'static str {
        use FoodLabel::*;
        match self {
            Raw => "raw",
            Sliced => "sliced",
            Peeled => "peeled",
            Gutted => "gutted",
            Plucked => "plucked",
            Washed => "washed",
            Kneaded => "kneaded",
            Cooked => "cooked",
            Under => "under",
            Burnt => "burnt",
            Boiled => "boiled",
            Smoked => "smoked",
            Salted => "salted",
            Dried => "dried",
            Fermenting => "fermenting",
            Fermented => "fermented",
            Melted => "melted",
            Chilled => "chilled",
            Frozen => "frozen",
            Covered => "covered",
            Stored => "stored",
        }
    }
}

/// Cooking methods.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CookMethod {
    Boil,
    Fry,
    Roast,
    Bake,
    Smoke,
    Dry,
}

impl CookMethod {
    pub fn key(self) -> &'static str {
        match self {
            CookMethod::Boil => "boil",
            CookMethod::Fry => "fry",
            CookMethod::Roast => "roast",
            CookMethod::Bake => "bake",
            CookMethod::Smoke => "smoke",
            CookMethod::Dry => "dry",
        }
    }
    pub fn of(s: &str) -> Option<CookMethod> {
        Some(match s {
            "boil" => CookMethod::Boil,
            "fry" => CookMethod::Fry,
            "roast" => CookMethod::Roast,
            "bake" => CookMethod::Bake,
            "smoke" => CookMethod::Smoke,
            "dry" => CookMethod::Dry,
            _ => return None,
        })
    }
    fn dry_heat(self) -> bool {
        matches!(self, CookMethod::Fry | CookMethod::Roast | CookMethod::Bake)
    }
}

/// Spoil level.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpoilLevel {
    Fresh,
    Stale,
    Spoiled,
    Rotten,
}

impl SpoilLevel {
    pub fn key(self) -> &'static str {
        match self {
            SpoilLevel::Fresh => "fresh",
            SpoilLevel::Stale => "stale",
            SpoilLevel::Spoiled => "spoiled",
            SpoilLevel::Rotten => "rotten",
        }
    }
}

/// State attached to a food thing (s12 3.1.1 FoodState).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FoodState {
    pub food: String,
    pub labels: BTreeSet<FoodLabel>,
    /// Fraction of shelf life consumed (0..inf).
    pub spoil: f64,
    /// Cumulative doneness (1 done, >= 2 burnt on dry heat).
    pub cook: f64,
    /// Progress of drying (1 = dried).
    pub dry: f64,
    pub ferm: f64,
    /// \[NEW\] Energy of one kg of this very thing, kcal.
    pub kcal_kg: f64,
    /// \[NEW\] Dry matter of one kg, 0..=1; the rest is water.
    pub dry_share: f64,
    /// \[NEW\] The thing itself is toxic. No cooking removes it.
    pub poisonous: bool,
}

impl FoodState {
    pub fn has(&self, l: FoodLabel) -> bool {
        self.labels.contains(&l)
    }
    /// Props of the food plus its labels as keys.
    pub fn keys(&self) -> Vec<String> {
        let mut v: Vec<String> = data()
            .foods
            .get(&self.food)
            .map(|f| f.props.clone())
            .unwrap_or_default();
        v.extend(self.labels.iter().map(|l| l.key().to_string()));
        v
    }
    pub fn def(&self) -> Option<&'static FoodDef> {
        data().foods.get(&self.food)
    }
    /// \[NEW\] 'm0' kg became 'm1' kg and only water came or went: the matter is the same.
    #[must_use]
    pub fn at_mass(mut self, m0: f64, m1: f64) -> FoodState {
        if m0 > 0.0 && m1 > 0.0 {
            self.kcal_kg *= m0 / m1;
            self.dry_share = (self.dry_share * m0 / m1).min(1.0);
        }
        self
    }
    /// \[NEW\] The energy, the dry matter and the poison of 'from', per kg.
    #[must_use]
    pub fn with_matter(mut self, from: &FoodState) -> FoodState {
        self.kcal_kg = from.kcal_kg;
        self.dry_share = from.dry_share;
        self.poisonous = from.poisonous;
        self
    }
    /// \[NEW\] 'm0' kg of 'from' gave 'm1' kg of this: by its own table row, but never more than 'from' held.
    #[must_use]
    pub fn yielded(mut self, from: &FoodState, m0: f64, m1: f64) -> FoodState {
        if m0 > 0.0 && m1 > 0.0 {
            self.kcal_kg = self.kcal_kg.min(from.kcal_kg * m0 / m1);
            self.dry_share = self.dry_share.min(from.dry_share * m0 / m1);
        }
        self.poisonous = from.poisonous;
        self
    }
}

/// new_state(food, labels, spoil) (s12 3.1.2). Energy and dry matter are those of the table row; a food without a
/// row feeds nobody and holds no water.
pub fn new_state(food: &str, labels: &[FoodLabel], spoil: f64) -> FoodState {
    let mut l: BTreeSet<FoodLabel> = labels.iter().copied().collect();
    let (mut kcal_kg, mut dry_share) = (0.0, 1.0);
    if let Some(d) = data().foods.get(food) {
        kcal_kg = d.kcal_100g * 10.0;
        dry_share = 1.0 - d.water_pct / 100.0;
        if d.has("cooked") {
            l.insert(FoodLabel::Cooked);
        } else if d.has("cookable") || d.has("raw_meat") {
            l.insert(FoodLabel::Raw);
        }
        if d.has("fermented") {
            l.insert(FoodLabel::Fermented);
        }
    }
    FoodState {
        food: food.to_string(),
        labels: l,
        spoil,
        cook: 0.0,
        dry: 0.0,
        ferm: 0.0,
        kcal_kg,
        dry_share,
        poisonous: false,
    }
}

/// 20 C-hour equivalents per hour at T (Q10 law).
pub fn spoil_rate(t_c: f64) -> f64 {
    let s = &data().spoil;
    if t_c <= s.freeze_c {
        return s.frozen_rate;
    }
    we_core::math::powf(s.q10, (t_c.min(s.max_c) - s.ref_c) / 10.0)
}

/// Shelf life in hours of a state (0 = never spoils).
pub fn life_h(fs: &FoodState) -> f64 {
    let Some(d) = fs.def() else { return 0.0 };
    if d.shelf_h <= 0.0 || d.spoil_kind == SpoilKind::None {
        return 0.0;
    }
    let m = &data().spoil.life_mult;
    fs.labels.iter().fold(d.shelf_h, |acc, l| {
        acc * m.get(l.key()).copied().unwrap_or(1.0)
    })
}

/// \[NEW\] 20 C-hours per hour of this food in air of 'air_c'; a frozen thing keeps itself cold.
pub fn food_rate(fs: &FoodState, air_c: f64) -> f64 {
    let s = &data().spoil;
    spoil_rate(if fs.has(FoodLabel::Frozen) {
        air_c.min(s.freeze_c - 1.0)
    } else {
        air_c
    })
}

/// \[NEW\] Age a food state by 'eq20_h' hours at 20 C ('food_rate' times the hours). Many short steps give what one
/// long step gives, also over the moment it sours.
pub fn food_age_by(fs: &mut FoodState, eq20_h: f64) {
    let life = life_h(fs);
    if life <= 0.0 || !(eq20_h > 0.0) {
        return;
    }
    fs.spoil += eq20_h / life;
    let into = fs.def().and_then(|d| d.sours_into.as_ref());
    if let Some(into) = into.filter(|_| fs.spoil >= 1.0 && !fs.has(FoodLabel::Boiled)) {
        // The time after it soured belongs to the soured food.
        let over = (fs.spoil - 1.0) * life;
        let keep: Vec<FoodLabel> = fs
            .labels
            .iter()
            .copied()
            .filter(|l| {
                matches!(
                    l,
                    FoodLabel::Covered | FoodLabel::Stored | FoodLabel::Chilled
                )
            })
            .collect();
        let mut n = new_state(into, &keep, 0.0).yielded(fs, 1.0, 1.0);
        n.labels.insert(FoodLabel::Fermented);
        *fs = n;
        // Soured food sours into nothing more: one step deep.
        food_age_by(fs, over);
    }
}

/// Age a food state by 'hours' at 'air_c' (s12 3.1.2 age).
pub fn food_age(fs: &FoodState, hours: f64, air_c: f64) -> FoodState {
    let mut s = fs.clone();
    if hours > 0.0 {
        food_age_by(&mut s, hours * food_rate(fs, air_c));
    }
    s
}

/// Spoil level of a state.
pub fn food_level(fs: &FoodState) -> SpoilLevel {
    for (name, cut) in &data().spoil.levels {
        if fs.spoil < *cut {
            return match name.as_str() {
                "fresh" => SpoilLevel::Fresh,
                "stale" => SpoilLevel::Stale,
                "spoiled" => SpoilLevel::Spoiled,
                _ => SpoilLevel::Rotten,
            };
        }
    }
    SpoilLevel::Rotten
}

/// Heat pace of a heat-source kind (unknown = 1).
pub fn heat_pace(kind: Option<&str>) -> f64 {
    kind.and_then(|k| data().tools.heat_pace.get(k).copied())
        .unwrap_or(1.0)
}

/// cook_minutes(fs, method, m, heat_kind): conduction, t ~ thickness^2 ~ m^(2/3).
pub fn cook_minutes(
    fs: &FoodState,
    method: CookMethod,
    mass_kg: f64,
    heat: Option<&str>,
) -> Option<f64> {
    let base = *fs.def()?.cook.get(method.key())?;
    let mut k = we_core::math::powf(mass_kg.max(0.05), 2.0 / 3.0);
    if fs.has(FoodLabel::Sliced) {
        k *= 0.5;
    }
    Some((base * k / heat_pace(heat).max(0.01)).max(1.0))
}

/// Result of applying a share of cooking.
#[derive(Clone, Debug, PartialEq)]
pub struct Cooked {
    pub state: FoodState,
    pub transformed: bool,
}

/// cook_apply(fs, method, frac) (s12 3.1.2). It works per kg and conserves the matter; the water that comes or goes is
/// the caller's ('FoodState::at_mass').
pub fn cook_apply(fs: &FoodState, method: CookMethod, frac: f64) -> Cooked {
    let total = fs.cook + frac;
    if total < 1.0 {
        let mut s = fs.clone();
        s.labels.insert(FoodLabel::Under);
        s.cook = total;
        return Cooked {
            state: s,
            transformed: false,
        };
    }
    let def = fs.def();
    let target = def
        .and_then(|d| d.into.get(method.key()).or_else(|| d.into.get("cook")))
        .cloned();
    let transformed = target.as_ref().is_some_and(|t| *t != fs.food);
    let name = target.unwrap_or_else(|| fs.food.clone());
    let keep: Vec<FoodLabel> = fs
        .labels
        .iter()
        .copied()
        .filter(|l| {
            matches!(
                l,
                FoodLabel::Sliced
                    | FoodLabel::Salted
                    | FoodLabel::Covered
                    | FoodLabel::Washed
                    | FoodLabel::Peeled
                    | FoodLabel::Gutted
                    | FoodLabel::Plucked
            )
        })
        .collect();
    let mut s = if transformed {
        new_state(&name, &keep, fs.spoil * 0.5).with_matter(fs)
    } else {
        let mut s = fs.clone();
        s.labels = keep.iter().copied().collect();
        s
    };
    s.labels.insert(FoodLabel::Cooked);
    if method == CookMethod::Boil {
        s.labels.insert(FoodLabel::Boiled);
    }
    if method == CookMethod::Smoke {
        s.labels.insert(FoodLabel::Smoked);
    }
    if total >= data().spoil.burn_after && method.dry_heat() {
        s.labels.insert(FoodLabel::Burnt);
    }
    s.labels.remove(&FoodLabel::Raw);
    s.labels.remove(&FoodLabel::Under);
    s.cook = total;
    Cooked {
        state: s,
        transformed,
    }
}

/// Place drying conditions.
#[derive(Copy, Clone, Debug, PartialEq, Default)]
pub struct DryEnv {
    pub sun: bool,
    pub fire: bool,
    pub rh_pct: f64,
    pub air_c: f64,
}

/// Drying share per hour.
pub fn dry_per_h(env: DryEnv) -> f64 {
    let d = &data().spoil.dry_rate;
    let mut r = d.base_h;
    if env.sun {
        r *= d.sun;
    }
    if env.fire {
        r *= d.fire;
    }
    if env.rh_pct >= d.rh_slow_at {
        r *= d.rh_mult;
    }
    if env.air_c <= d.cold_c {
        r *= d.cold_mult;
    }
    r
}

/// Hours to ferment at T (None outside 10..35 C or for foods that do not ferment).
pub fn ferment_hours(fs: &FoodState, t_c: f64) -> Option<f64> {
    let h = fs.def()?.ferment_h?;
    let c = &data().spoil.ferment_c;
    if t_c < c.low || t_c > c.high {
        return None;
    }
    Some(h * (1.0 + (c.best - t_c).abs() / 10.0))
}

/// Litres of hand milking.
pub fn milk_yield_l(species: &str, minutes: f64, share: f64) -> f64 {
    data().tools.milk.get(species).map_or(0.0, |m| {
        (m.l_per_milking.min(m.l_per_min * minutes)) * share
    })
}

/// Salt needed to salt m kg.
pub fn salt_needed_kg(m: f64) -> f64 {
    data().spoil.salt_frac * m
}

/// Pieces after cutting (inventory split).
pub fn split_mass(m: f64, unit_kg: f64) -> u32 {
    (m / (unit_kg / 4.0).max(0.01)).round().max(1.0) as u32
}

/// Nutrition of m kg of this very thing: kcal and ml of water, the water of solid food counted too.
pub fn nutrition(fs: &FoodState, m: f64) -> (f64, f64) {
    (
        (fs.kcal_kg * m).round(),
        ((1.0 - fs.dry_share) * m * 1000.0).round(),
    )
}

/// Ethanol grams in m kg.
pub fn ethanol_g(fs: &FoodState, m: f64) -> f64 {
    fs.def().map_or(0.0, |d| d.ethanol_g_per_kg * m)
}

/// Illness risk per meal in per mille (s12 3.1.2 risk_permille).
pub fn food_risk_permille(fs: &FoodState, share: f64) -> u16 {
    let Some(d) = fs.def() else { return 0 };
    let s = &data().spoil;
    let mut raw = 0.0;
    if !fs.has(FoodLabel::Cooked) {
        raw = d.raw_risk;
        if fs.has(FoodLabel::Under) {
            raw *= s.under_cook_risk_share;
        }
        if fs.has(FoodLabel::Washed) {
            raw *= 0.5;
        }
        if [
            FoodLabel::Salted,
            FoodLabel::Smoked,
            FoodLabel::Dried,
            FoodLabel::Fermented,
        ]
        .iter()
        .any(|l| fs.has(*l))
        {
            raw *= 0.5;
        }
    }
    let kind = match d.spoil_kind {
        SpoilKind::Rot => "rot",
        SpoilKind::Mould => "mould",
        SpoilKind::Sour => "sour",
        SpoilKind::None => "none",
    };
    let sp = s
        .risk_permille
        .get(food_level(fs).key())
        .copied()
        .unwrap_or(0.0)
        * s.kind_risk.get(kind).copied().unwrap_or(0.0);
    let tox = if fs.poisonous {
        s.poisonous_permille / 1000.0
    } else {
        0.0
    };
    let mut p = 1.0 - (1.0 - raw / 1000.0) * (1.0 - sp / 1000.0) * (1.0 - tox);
    if share < 1.0 {
        p = 1.0 - we_core::math::powf(1.0 - p, share.max(0.0));
    }
    (p * 1000.0).round().clamp(0.0, 1000.0) as u16
}

/// poison(risk, rolls, fs) (s12 3.1.2): None when the d1000 roll exceeds the risk.
pub fn poison(
    risk: u16,
    r_ill: u32,
    r_sev: u32,
    r_onset: u32,
    fs: &FoodState,
    now_min: i64,
) -> Option<FoodPoison> {
    if r_ill > u32::from(risk) {
        return None;
    }
    let s = &data().spoil;
    let level = food_level(fs);
    let agent = if fs.poisonous {
        PoisonAgent::Toxic
    } else if matches!(level, SpoilLevel::Spoiled | SpoilLevel::Rotten) {
        PoisonAgent::Spoiled
    } else {
        PoisonAgent::Raw
    };
    let onset_key = match agent {
        PoisonAgent::Toxic => "toxic",
        PoisonAgent::Spoiled => "spoiled",
        PoisonAgent::Raw => "raw",
    };
    let cut = s.severity_cut.get("mild").copied().unwrap_or(70.0)
        - if level == SpoilLevel::Rotten {
            s.rotten_shift
        } else {
            0.0
        };
    let severity = if f64::from(r_sev) <= cut {
        PoisonSeverity::Mild
    } else {
        PoisonSeverity::Severe
    };
    let (lo, hi) = s.onset_min.get(onset_key).copied().unwrap_or((60.0, 360.0));
    let onset = (lo + (hi - lo) * f64::from(r_onset.max(1) - 1) / 99.0) as i64;
    let sev = if severity == PoisonSeverity::Mild {
        "mild"
    } else {
        "severe"
    };
    Some(FoodPoison {
        agent,
        severity,
        onset_min: onset,
        duration_min: s.duration_min.get(sev).copied().unwrap_or(1440.0) as i64,
        fluid_ml: s.fluid_loss_ml.get(sev).copied().unwrap_or(800.0),
        from_min: now_min,
        food: fs.food.clone(),
    })
}

/// Roll the poison of one meal with the keyed dice (tags ":ill", ":sev", ":onset"; 'suffix' is the
/// eater id when feeding someone). No dice: never poisons (s12 3.1.5).
pub fn roll_poison(
    dice: &dyn Dice,
    suffix: &str,
    fs: &FoodState,
    share: f64,
    now_min: i64,
) -> Option<FoodPoison> {
    let risk = food_risk_permille(fs, share);
    if risk == 0 {
        return None;
    }
    let ill = dice.die(&format!(":ill{suffix}"), 1000).unwrap_or(1000);
    let sev = dice.die(&format!(":sev{suffix}"), 100).unwrap_or(100);
    let onset = dice.die(&format!(":onset{suffix}"), 100).unwrap_or(100);
    poison(risk, ill, sev, onset, fs, now_min)
}

/// Whether a being of this diet eats the food (None = a human). A diet without a row eats nothing.
pub fn diet_ok(fs: &FoodState, diet: Option<&str>) -> bool {
    let keys = fs.keys();
    match diet {
        None => keys.iter().any(|k| k == "edible" || k == "drinkable"),
        // s12 3.1.1 beast-diet bridge: world species diets (graze, seeds, prey) map to the
        // diet classes (herbivore, carnivore) before the lookup.
        Some(d) => match data()
            .tools
            .diet
            .get(data().tools.beast_diet.get(d).map_or(d, String::as_str))
        {
            None => false,
            Some(set) => keys.iter().any(|k| set.contains(k)),
        },
    }
}

/// skill_pace(craft level 0..100).
pub fn skill_pace(level: f64) -> f64 {
    crate::common::piecewise(&data().tools.skill_pace.points, level)
}

#[cfg(test)]
mod tests;
