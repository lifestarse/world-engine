//! Illness (s06 3.15, illness.py / health.py) with \[NEW\] 8.6 completeness: immunity after recovery,
//! a data table with world-defined slots, dirty-water dysentery, contagion from ill contacts.

use crate::types::{caps_one, IllnessId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_checks::actor::Capacities;
use we_core::time::STD_DAY_MINUTES;

/// Minutes of a day of the illness table. The course of an illness is the biology of the body and of the germ,
/// measured in days of 24 h; it does not follow the day of the planet.
pub const ILL_DAY_MIN: f64 = STD_DAY_MINUTES as f64;

/// \[NEW\] Season of the first cases of an illness.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IllnessSeason {
    #[default]
    Any,
    /// Of the cold months: people sit together in closed rooms.
    Cold,
    /// Of the warm months: foul water and flies.
    Warm,
}

impl IllnessSeason {
    /// Share of the peak rate at a mean outside air of `air_c` C: a fifth at the wrong end of 0..20 C. // [unverified]
    pub fn factor(self, air_c: f64) -> f64 {
        let w = (air_c / 20.0).clamp(0.0, 1.0);
        match self {
            IllnessSeason::Any => 1.0,
            IllnessSeason::Cold => 1.0 - 0.8 * w,
            IllnessSeason::Warm => 0.2 + 0.8 * w,
        }
    }
}

/// One illness of the table (s06 3.15 schema + \[NEW\] fields). All its days are standard days of 24 h.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IllnessSpec {
    pub name: String,
    pub incubation_days: u32,
    /// Course length range, days (lo, hi).
    pub days: (u32, u32),
    /// 0..1.
    pub virulence: f64,
    /// Lifetime death chance of a severe case, 0..1.
    #[serde(default)]
    pub death_severe: f64,
    /// \[NEW\] 8.6 immunity after recovery, days (None = lifelong).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub immunity_days: Option<u32>,
    /// \[NEW\] 8.6 caught by drinking dirty water (waterborne) instead of from contacts.
    #[serde(default)]
    pub waterborne: bool,
    /// \[NEW\] 8.6 diarrhoea episodes per sick day (enter the water ledger).
    #[serde(default)]
    pub diarrhea_per_day: u32,
    /// \[NEW\] First cases without a sick contact, per person and standard year at the peak of the season.
    #[serde(default)]
    pub cases_per_year: f64,
    /// \[NEW\] When those first cases come.
    #[serde(default)]
    pub season: IllnessSeason,
}

/// The common cold, the one Python entry: incubation 2 days, course 7-10 days, virulence 0.3; 1.2 first cases a year,
/// in the cold. // [unverified]
pub fn common_cold() -> IllnessSpec {
    IllnessSpec {
        name: "common_cold".into(),
        incubation_days: 2,
        days: (7, 10),
        virulence: 0.3,
        death_severe: 0.0,
        immunity_days: Some(365),
        waterborne: false,
        diarrhea_per_day: 0,
        cases_per_year: 1.2,
        season: IllnessSeason::Cold,
    }
}

/// \[NEW\] 8.6 waterborne dysentery: incubation 1 day, 5-7 days, virulence 0.4, severe deaths 5 %,
/// 4 diarrhoea episodes per day. Its source is foul water, so it has no first cases of its own. // [unverified]
pub fn dysentery() -> IllnessSpec {
    IllnessSpec {
        name: "dysentery".into(),
        incubation_days: 1,
        days: (5, 7),
        virulence: 0.4,
        death_severe: 0.05,
        immunity_days: Some(180),
        waterborne: true,
        diarrhea_per_day: 4,
        cases_per_year: 0.0,
        season: IllnessSeason::Warm,
    }
}

/// \[NEW\] The fever of a pandemic: incubation 3 days, 7-14 days, a severe case kills in 95 of 100. The virulence is 0 on
/// purpose: the cataclysm carries the spread, contacts must not spread it a second time. // [unverified]
pub fn pandemic_fever() -> IllnessSpec {
    IllnessSpec {
        name: "pandemic_fever".into(),
        incubation_days: 3,
        days: (7, 14),
        virulence: 0.0,
        death_severe: 0.95,
        immunity_days: None,
        waterborne: false,
        diarrhea_per_day: 0,
        cases_per_year: 0.0,
        season: IllnessSeason::Any,
    }
}

/// The default table.
pub fn default_illnesses() -> BTreeMap<IllnessId, IllnessSpec> {
    [common_cold(), dysentery(), pandemic_fever()]
        .into_iter()
        .map(|s| (IllnessId::named(&s.name), s))
        .collect()
}

/// \[NEW\] 8.6/8.11 the illness table as a data file: `[[illness]]` entries in TOML (or a JSON
/// `{"illness": [...]}`), keyed by IllnessId::named(name). Each entry is laid over the embedded table
/// (an entry with a built-in name replaces it). Duplicate names and bad values are refused.
pub fn illnesses_from_toml(src: &str) -> Result<BTreeMap<IllnessId, IllnessSpec>, String> {
    let v = crate::toml_lite::parse(src).map_err(|e| e.to_string())?;
    illnesses_from_value(v)
}

/// \[NEW\] RON form of illnesses_from_toml: `(illness: [(name: "...", ...), ...])`.
pub fn illnesses_from_ron(src: &str) -> Result<BTreeMap<IllnessId, IllnessSpec>, String> {
    let v = crate::ron_lite::parse(src).map_err(|e| e.to_string())?;
    illnesses_from_value(v)
}

/// JSON form of illnesses_from_toml.
pub fn illnesses_from_json(src: &str) -> Result<BTreeMap<IllnessId, IllnessSpec>, String> {
    let v: serde_json::Value = serde_json::from_str(src).map_err(|e| e.to_string())?;
    illnesses_from_value(v)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct IllnessFile {
    #[serde(default)]
    illness: Vec<IllnessSpec>,
}

fn illnesses_from_value(v: serde_json::Value) -> Result<BTreeMap<IllnessId, IllnessSpec>, String> {
    let f: IllnessFile = serde_json::from_value(v).map_err(|e| e.to_string())?;
    let mut table = default_illnesses();
    let mut seen = std::collections::BTreeSet::new();
    for s in f.illness {
        if !seen.insert(s.name.clone()) {
            return Err(format!("illness '{}' listed twice", s.name));
        }
        if s.name.is_empty()
            || s.days.0 > s.days.1
            || !(0.0..=1.0).contains(&s.virulence)
            || !(0.0..=1.0).contains(&s.death_severe)
            || !(s.cases_per_year.is_finite() && s.cases_per_year >= 0.0)
        {
            return Err(format!("illness '{}': empty name, days lo > hi, a share outside 0..1, or cases_per_year not a number from 0 up", s.name));
        }
        table.insert(IllnessId::named(&s.name), s);
    }
    Ok(table)
}

/// One illness of a body.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Illness {
    pub id: IllnessId,
    /// World minute caught.
    pub since: f64,
    pub days: u32,
    pub severe: bool,
}

/// Stage of an illness.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Incubation,
    Sick,
    Over,
}

/// illness_days(roll01) = lo + min(hi - lo, floor(roll01 (hi - lo + 1))).
pub fn illness_days(spec: &IllnessSpec, roll01: f64) -> u32 {
    let (lo, hi) = spec.days;
    let span = hi.saturating_sub(lo);
    lo + span.min((roll01.max(0.0) * f64::from(span + 1)).floor() as u32)
}

impl Illness {
    /// Whole standard days passed at t.
    pub fn days_passed(&self, t: f64) -> i64 {
        ((t - self.since) / ILL_DAY_MIN).floor() as i64
    }
    pub fn stage(&self, spec: &IllnessSpec, t: f64) -> Stage {
        let d = self.days_passed(t);
        let inc = i64::from(spec.incubation_days);
        if d < inc {
            Stage::Incubation
        } else if d < inc + i64::from(self.days) {
            Stage::Sick
        } else {
            Stage::Over
        }
    }
    /// World minute of recovery.
    pub fn over_at(&self, spec: &IllnessSpec) -> f64 {
        self.since + f64::from(spec.incubation_days + self.days) * ILL_DAY_MIN
    }
}

/// Name of the illness of a `FoodPoisoning` in the rows of a body (`IllnessId::named`); it is no row of the table.
pub const FOOD_POISONING: &str = "food_poisoning";

/// \[NEW\] The course of one bad meal: vomiting and diarrhoea that begin some hours after it and pass by themselves.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FoodPoisoning {
    /// Minute of the meal on the body's clock (`Body::now_min`).
    pub from_min: f64,
    /// Minutes from the meal to the first sign.
    pub onset_min: f64,
    /// Minutes from the first sign to the end (> 0).
    pub duration_min: f64,
    /// Water lost over the whole duration, vomit and stool together, ml.
    pub fluid_ml: f64,
    pub severe: bool,
    /// The food was spoiled (else badly cooked or dirty).
    pub spoiled: bool,
    /// The food it came from.
    pub food: String,
    /// The first sign is already told.
    pub told: bool,
}

impl FoodPoisoning {
    /// World minute of the first sign.
    pub fn starts_at(&self) -> f64 {
        self.from_min + self.onset_min
    }
    /// World minute of the end.
    pub fn ends_at(&self) -> f64 {
        self.starts_at() + self.duration_min
    }
    pub fn is_sick(&self, t: f64) -> bool {
        t >= self.starts_at() && t < self.ends_at()
    }
}

/// SICK / SEVERE multipliers (owner).
pub fn ill_mult(severe: bool) -> Capacities {
    let mut m = caps_one();
    if severe {
        m.endurance = 0.4;
        m.strength = 0.6;
        m.speed = 0.6;
        m.cognition = 0.75;
    } else {
        m.endurance = 0.7;
        m.strength = 0.85;
        m.speed = 0.85;
        m.cognition = 0.9;
    }
    m
}

/// Fever of an illness in the Sick stage, C above normal (owner).
pub fn ill_fever(severe: bool) -> f64 {
    if severe {
        2.0
    } else {
        1.0
    }
}

/// daily = 1 - (1 - death_severe)^(1/days).
pub fn daily_death_p(spec: &IllnessSpec, days: u32) -> f64 {
    if days == 0 || spec.death_severe <= 0.0 {
        return 0.0;
    }
    1.0 - we_core::math::powf(1.0 - spec.death_severe.min(1.0), 1.0 / f64::from(days))
}

/// v_eff = min(1, (1 - (1 - v)^n) * mult).
pub fn effective_virulence(v: f64, n: u32, mult: f64) -> f64 {
    ((1.0 - we_core::math::powi(1.0 - v, n as i32)) * mult).min(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn illness_table_from_data() {
        let src = "[[illness]]\nname = \"marsh_fever\"\nincubation_days = 7\ndays = [10, 21]\nvirulence = 0.2\ndeath_severe = 0.1\n\n[[illness]]\nname = \"common_cold\"\nincubation_days = 3\ndays = [5, 8]\nvirulence = 0.5\n";
        let t = illnesses_from_toml(src).unwrap();
        assert_eq!(t.len(), 4);
        assert_eq!(t[&IllnessId::named("marsh_fever")].days, (10, 21));
        assert_eq!(
            t[&IllnessId::named("common_cold")].incubation_days,
            3,
            "data replaces the built-in"
        );
        assert_eq!(t[&IllnessId::named("common_cold")].immunity_days, None);
        let j = illnesses_from_json(
            r#"{"illness":[{"name":"x","incubation_days":1,"days":[1,2],"virulence":0.1}]}"#,
        )
        .unwrap();
        assert!(j.contains_key(&IllnessId::named("x")));
        assert!(illnesses_from_toml(
            "[[illness]]\nname=\"a\"\nincubation_days=1\ndays=[3,2]\nvirulence=0.1\n"
        )
        .is_err());
        assert!(illnesses_from_toml("[[illness]]\nname=\"a\"\nincubation_days=1\ndays=[1,2]\nvirulence=0.1\n[[illness]]\nname=\"a\"\nincubation_days=1\ndays=[1,2]\nvirulence=0.1\n").is_err());
        assert!(illnesses_from_toml("[[illness]]\nname=\"a\"\nincubation_days=1\ndays=[1,2]\nvirulence=0.1\ncases_per_year=-1.0\n").is_err());
        let s = illnesses_from_json(r#"{"illness":[{"name":"x","incubation_days":1,"days":[1,2],"virulence":0.1,"cases_per_year":0.5,"season":"warm"}]}"#).unwrap();
        assert_eq!(
            (
                s[&IllnessId::named("x")].cases_per_year,
                s[&IllnessId::named("x")].season
            ),
            (0.5, IllnessSeason::Warm)
        );
        assert!(illnesses_from_toml("bogus = 1").is_err());
        assert!(illnesses_from_ron(
            "(illness: [(name: \"a\", incubation_days: 1, days: [3, 2], virulence: 0.1)])"
        )
        .is_err());
        assert!(illnesses_from_ron("(bogus: 1)").is_err());
        assert_eq!(
            illnesses_from_ron("(illness: [])").unwrap(),
            illnesses_from_toml("").unwrap()
        );
    }

    #[test]
    fn seasons_and_the_course_of_a_meal() {
        for (s, at_0, at_20) in [
            (IllnessSeason::Any, 1.0, 1.0),
            (IllnessSeason::Cold, 1.0, 0.2),
            (IllnessSeason::Warm, 0.2, 1.0),
        ] {
            assert!(
                (s.factor(0.0) - at_0).abs() < 1e-12 && (s.factor(20.0) - at_20).abs() < 1e-12,
                "{s:?}"
            );
            assert_eq!(
                (s.factor(-30.0), s.factor(45.0)),
                (s.factor(0.0), s.factor(20.0)),
                "{s:?}: no more beyond the ends"
            );
        }
        let c = FoodPoisoning {
            from_min: 100.0,
            onset_min: 360.0,
            duration_min: 1440.0,
            fluid_ml: 800.0,
            severe: false,
            spoiled: true,
            food: "bread".into(),
            told: false,
        };
        assert_eq!((c.starts_at(), c.ends_at()), (460.0, 1900.0));
        assert_eq!(
            [459.0, 460.0, 1899.0, 1900.0].map(|t| c.is_sick(t)),
            [false, true, true, false]
        );
    }

    #[test]
    fn stages_and_days() {
        let s = common_cold();
        let i = Illness {
            id: IllnessId::named("common_cold"),
            since: 0.0,
            days: 7,
            severe: false,
        };
        assert_eq!(i.stage(&s, 2.0 * ILL_DAY_MIN), Stage::Sick);
        assert_eq!(i.stage(&s, 1.0 * ILL_DAY_MIN), Stage::Incubation);
        assert_eq!(i.stage(&s, 9.0 * ILL_DAY_MIN), Stage::Over);
        assert_eq!(illness_days(&s, 0.0), 7);
        assert_eq!(illness_days(&s, 1.0), 10);
        assert_eq!(illness_days(&s, 0.999), 10);
        assert!(daily_death_p(&dysentery(), 5) > 0.0);
        assert!((effective_virulence(0.3, 2, 1.0) - 0.51).abs() < 1e-12);
    }
}
