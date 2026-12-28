//! Family FOOD (s12 3.1): eating, drinking, cooking, preserving, milling, milking, churning, feeding
//! others, breastfeeding and food poisoning. What a food is made of and how it ages stands in its lump
//! ('we_contracts::lump'); here is only what people know of it and do with it.

pub mod data;
pub mod engine;

pub use data::{data, FoodData, FoodDef};
pub use engine::*;

use crate::common::{Dice, FoodPoison, PoisonAgent, PoisonSeverity};
use serde::{Deserialize, Serialize};
use we_contracts::lump::{Lump, Rot};
use we_contracts::makeup;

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
}

/// \[NEW\] A food as somebody deals with it: its key in the food table and its matter.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Foodstuff {
    pub food: String,
    pub lump: Lump,
}

impl Foodstuff {
    pub fn def(&self) -> Option<&'static FoodDef> {
        data().foods.get(&self.food)
    }
    /// Whether its matter carries this mark.
    pub fn has(&self, mark: &str) -> bool {
        self.lump.has(mark)
    }
    /// Props of the food, the marks of its matter, and what is read from it now: "frozen", "raw" (it could be cooked
    /// or is raw meat, and nobody cooked it) and how far the rot is.
    pub fn keys(&self) -> Vec<String> {
        let def = self.def();
        let mut v: Vec<String> = def.map(|d| d.props.clone()).unwrap_or_default();
        v.extend(self.lump.marks.iter().cloned());
        if self.lump.frozen() {
            v.push("frozen".into());
        }
        let cookable = def.is_some_and(|d| d.has("cookable") || d.has("raw_meat"));
        if cookable && !self.has("cooked") {
            v.push("raw".into());
        }
        v.push(self.lump.rot().key().into());
        v
    }
    /// Energy of one kg of this very thing, kcal.
    pub fn kcal_kg(&self) -> f64 {
        let kg = self.lump.kg();
        if kg > 0.0 {
            self.lump.kcal() / kg
        } else {
            0.0
        }
    }
}

/// Heat pace of a heat-source kind (unknown = 1).
pub fn heat_pace(kind: Option<&str>) -> f64 {
    kind.and_then(|k| data().tools.heat_pace.get(k).copied())
        .unwrap_or(1.0)
}

/// cook_minutes(fs, method, m, heat_kind): conduction, t ~ thickness^2 ~ m^(2/3).
pub fn cook_minutes(
    fs: &Foodstuff,
    method: CookMethod,
    mass_kg: f64,
    heat: Option<&str>,
) -> Option<f64> {
    let base = *fs.def()?.cook.get(method.key())?;
    let mut k = we_core::math::powf(mass_kg.max(0.05), 2.0 / 3.0);
    if fs.has("sliced") {
        k *= 0.5;
    }
    Some((base * k / heat_pace(heat).max(0.01)).max(1.0))
}

/// Place drying conditions.
#[derive(Copy, Clone, Debug, PartialEq, Default)]
pub struct DryEnv {
    pub sun: bool,
    pub fire: bool,
    pub rh_pct: f64,
    pub air_c: f64,
}

/// Share of the usual drying per hour: only how long people leave it there. The air dries it, not this.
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
pub fn ferment_hours(fs: &Foodstuff, t_c: f64) -> Option<f64> {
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

/// Nutrition of 'kg' of this very thing: kcal and ml of water, the water of solid food counted too.
pub fn nutrition(fs: &Foodstuff, kg: f64) -> (f64, f64) {
    let whole = fs.lump.kg();
    if !(whole > 0.0) {
        return (0.0, 0.0);
    }
    (
        (fs.kcal_kg() * kg).round(),
        (fs.lump.water_kg() / whole * kg * 1000.0).round(),
    )
}

/// Ethanol grams in 'kg' of it.
pub fn ethanol_g(fs: &Foodstuff, kg: f64) -> f64 {
    makeup::ethanol_g(&fs.food, kg)
}

/// Illness risk of a meal of 'kg' in per mille: 1 - exp(-germs swallowed / dose), and the poison of a poisonous thing.
pub fn food_risk_permille(fs: &Foodstuff, kg: f64) -> u16 {
    let germs = fs.lump.germs_per_kg() * kg.max(0.0);
    let well = we_core::math::exp(-germs / makeup::data().dose_kg);
    let tox = if fs.has("poisonous") && kg > 0.0 {
        data().spoil.poisonous_permille / 1000.0
    } else {
        0.0
    };
    ((1.0 - well * (1.0 - tox)) * 1000.0)
        .round()
        .clamp(0.0, 1000.0) as u16
}

/// poison(risk, rolls, fs) (s12 3.1.2): None when the d1000 roll exceeds the risk.
pub fn poison(
    risk: u16,
    r_ill: u32,
    r_sev: u32,
    r_onset: u32,
    fs: &Foodstuff,
    now_min: i64,
) -> Option<FoodPoison> {
    if r_ill > u32::from(risk) {
        return None;
    }
    let s = &data().spoil;
    let level = fs.lump.rot();
    let agent = if fs.has("poisonous") {
        PoisonAgent::Toxic
    } else if level >= Rot::Spoiled {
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
        - if level == Rot::Rotten {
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

/// Roll the poison of one meal of 'kg' with the keyed dice (tags ":ill", ":sev", ":onset"; 'suffix' is the
/// eater id when feeding someone). No dice: never poisons (s12 3.1.5).
pub fn roll_poison(
    dice: &dyn Dice,
    suffix: &str,
    fs: &Foodstuff,
    kg: f64,
    now_min: i64,
) -> Option<FoodPoison> {
    let risk = food_risk_permille(fs, kg);
    if risk == 0 {
        return None;
    }
    let ill = dice.die(&format!(":ill{suffix}"), 1000).unwrap_or(1000);
    let sev = dice.die(&format!(":sev{suffix}"), 100).unwrap_or(100);
    let onset = dice.die(&format!(":onset{suffix}"), 100).unwrap_or(100);
    poison(risk, ill, sev, onset, fs, now_min)
}

/// Whether a being of this diet eats the food (None = a human). A diet without a row eats nothing.
pub fn diet_ok(fs: &Foodstuff, diet: Option<&str>) -> bool {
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
