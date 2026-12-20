//! BodyParams: the owner decisions of s06 (the contract 'BodyConfig' of we-contracts) plus the
//! \[NEW\] tunables this crate invents (8.4-8.10). Serde-loadable, with spec defaults.

use crate::illness::{default_illnesses, IllnessSpec};
use crate::types::IllnessId;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_contracts::config::{BodyConfig, CareLevel};

/// \[NEW\] Threat intensities (0..100, save_fear scale) of social threat kinds without fact-derived
/// lethality (s06 8.7). Tunables.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ThreatDefaults {
    pub attack_near: f64,
    pub ally_down: f64,
    pub allies_flee: f64,
    pub cornered: f64,
    pub shout_at: f64,
}

impl Default for ThreatDefaults {
    fn default() -> Self {
        ThreatDefaults { attack_near: 40.0, ally_down: 50.0, allies_flee: 45.0, cornered: 35.0, shout_at: 15.0 }
    }
}

/// All body parameters.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct BodyParams {
    /// The contract owner-decision table (s06 "owner decision" values).
    pub cfg: BodyConfig,
    /// \[NEW\] 8.5 daily chance that an infection clears, by care level.
    pub infection_clear_p: BTreeMap<CareLevel, f64>,
    /// \[NEW\] 8.5 multiplier of the clearing chance once the wound was cleaned after infection.
    pub infection_cleaned_mult: f64,
    /// \[NEW\] 8.6 illness table (data; immunity days per illness).
    pub illnesses: BTreeMap<IllnessId, IllnessSpec>,
    /// \[NEW\] 8.7 threat defaults.
    pub threats: ThreatDefaults,
    /// \[NEW\] 8.4 default clothing vapour permeability index i_m (typical ISO 9920 value). // [unverified]
    pub clothing_i_m: f64,
    /// \[NEW\] 8.4 heat-exhaustion stage threshold, C, and its multipliers (endurance, cognition).
    pub heat_exhaustion_c: f64,
    pub heat_exhaustion_mults: (f64, f64),
    /// \[NEW\] 8.4 vasodilated tissue resistance (cold value is TISSUE_R 0.09), m2K/W. // [unverified]
    pub tissue_r_hot: f64,
    /// \[NEW\] 7.18 floor of the short-term food store, hours of BMR.
    pub food_store_floor_h: f64,
    /// \[NEW\] 8.2 gut absorption rate, kcal/min. // [unverified]
    pub gut_absorb_kcal_min: f64,
    /// \[NEW\] 8.2 gut water absorption rate, ml/min. // [unverified]
    pub gut_absorb_ml_min: f64,
    /// \[NEW\] 7.6 hands go numb in air only at or below this air temperature unless wind chill applies, C.
    pub hand_air_max_c: f64,
    /// SHOCK_WAKE_S (s06 3.26) [unverified].
    pub shock_wake_s: f64,
    /// \[NEW\] 8.10 extra energy, kcal/day: pregnancy, lactation.
    pub pregnancy_kcal_day: f64,
    pub lactation_kcal_day: f64,
    /// \[NEW\] 8.4 heat flux above which radiant heat hurts, W/m2 (about 1.7 kW/m2 pain threshold). // [unverified]
    pub heat_pain_w_m2: f64,
    /// \[NEW\] 8.4 wind chill at or below which exposed skin starts freezing, C (ECCC).
    pub frost_wind_chill_c: f64,
}

impl Default for BodyParams {
    fn default() -> Self {
        BodyParams {
            cfg: BodyConfig::default(),
            infection_clear_p: [(CareLevel::None, 0.05), (CareLevel::Basic, 0.15), (CareLevel::Good, 0.30)].into_iter().collect(),
            infection_cleaned_mult: 2.0,
            illnesses: default_illnesses(),
            threats: ThreatDefaults::default(),
            clothing_i_m: 0.38,
            heat_exhaustion_c: 38.5,
            heat_exhaustion_mults: (0.8, 0.95),
            tissue_r_hot: 0.03,
            food_store_floor_h: 6.0,
            gut_absorb_kcal_min: 4.0,
            gut_absorb_ml_min: 20.0,
            hand_air_max_c: 5.0,
            shock_wake_s: 20.0,
            pregnancy_kcal_day: 300.0,
            lactation_kcal_day: 500.0,
            heat_pain_w_m2: 1700.0,
            frost_wind_chill_c: -28.0,
        }
    }
}

/// Deep merge of 'over' onto 'base': objects merge per key, any other value replaces.
fn merge(base: &mut serde_json::Value, over: serde_json::Value) {
    match (base, over) {
        (serde_json::Value::Object(b), serde_json::Value::Object(o)) => {
            for (k, v) in o {
                match b.get_mut(&k) {
                    Some(slot) => merge(slot, v),
                    None => {
                        b.insert(k, v);
                    }
                }
            }
        }
        (b, o) => *b = o,
    }
}

/// Error loading body parameters (s06 8.11).
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum ParamsError {
    #[error("body params do not parse: {0}")]
    Parse(String),
    #[error("body params invalid: {0:?}")]
    Invalid(Vec<String>),
}

impl BodyParams {
    /// \[NEW\] 8.11 load from JSON (the workspace's data format; RON/TOML would need a new workspace
    /// dependency, see requests). Missing fields take the spec defaults; unknown fields are refused; the
    /// result is validated.
    pub fn from_json(s: &str) -> Result<BodyParams, ParamsError> {
        let p: BodyParams = serde_json::from_str(s).map_err(|e| ParamsError::Parse(e.to_string()))?;
        let errs = p.validate();
        if errs.is_empty() {
            Ok(p)
        } else {
            Err(ParamsError::Invalid(errs))
        }
    }

    /// \[NEW\] 8.11 load from TOML (the hand-edited data format), read by the crate's own
    /// dependency-free subset reader (crate::toml_lite). The file is an override laid over the embedded
    /// defaults: missing fields and missing map entries keep the spec defaults; unknown struct fields are
    /// refused; the result is validated.
    pub fn from_toml(s: &str) -> Result<BodyParams, ParamsError> {
        let over = crate::toml_lite::parse(s).map_err(|e| ParamsError::Parse(e.to_string()))?;
        // TOML has no null, so a file cannot spell a map entry whose value is None: the file is laid
        // over the embedded defaults (tables merge key by key, everything else replaces).
        let mut v = serde_json::to_value(BodyParams::default()).map_err(|e| ParamsError::Parse(e.to_string()))?;
        merge(&mut v, over);
        let p: BodyParams = serde_json::from_value(v).map_err(|e| ParamsError::Parse(e.to_string()))?;
        let errs = p.validate();
        if errs.is_empty() {
            Ok(p)
        } else {
            Err(ParamsError::Invalid(errs))
        }
    }

    /// \[NEW\] 8.11 load from RON, read by the crate's own dependency-free subset reader
    /// (crate::ron_lite). Like from_toml the file is laid over the embedded defaults (RON can spell
    /// None, so a map entry can be set back to None); unknown struct fields are refused; the result is
    /// validated.
    pub fn from_ron(s: &str) -> Result<BodyParams, ParamsError> {
        let over = crate::ron_lite::parse(s).map_err(|e| ParamsError::Parse(e.to_string()))?;
        let mut v = serde_json::to_value(BodyParams::default()).map_err(|e| ParamsError::Parse(e.to_string()))?;
        merge(&mut v, over);
        let p: BodyParams = serde_json::from_value(v).map_err(|e| ParamsError::Parse(e.to_string()))?;
        let errs = p.validate();
        if errs.is_empty() {
            Ok(p)
        } else {
            Err(ParamsError::Invalid(errs))
        }
    }

    /// RON of the full parameter set (deterministic).
    pub fn to_ron(&self) -> String {
        serde_json::to_value(self).map(|v| crate::ron_lite::to_string(&v)).unwrap_or_default()
    }

    /// TOML of the full parameter set (deterministic; None fields are left out and read back as None
    /// because every optional field defaults to None).
    pub fn to_toml(&self) -> String {
        serde_json::to_value(self).ok().and_then(|v| crate::toml_lite::to_string(&v)).unwrap_or_default()
    }

    /// JSON of the full parameter set (stable: BTreeMap order).
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }

    /// Every problem of the parameter set: the contract BodyConfig checks plus ranges of the \[NEW\] tunables.
    pub fn validate(&self) -> Vec<String> {
        use we_core::config::Validate;
        let mut e: Vec<String> = self.cfg.validate().iter().map(|x| x.to_string()).collect();
        let share = |e: &mut Vec<String>, k: &str, v: f64| {
            if !(0.0..=1.0).contains(&v) {
                e.push(format!("{k}: {v} not in 0..1"));
            }
        };
        let pos = |e: &mut Vec<String>, k: &str, v: f64| {
            if !(v.is_finite() && v >= 0.0) {
                e.push(format!("{k}: {v} must be finite and >= 0"));
            }
        };
        for (c, v) in &self.infection_clear_p {
            share(&mut e, &format!("infection_clear_p.{c:?}"), *v);
        }
        share(&mut e, "clothing_i_m", self.clothing_i_m);
        share(&mut e, "heat_exhaustion_mults.0", self.heat_exhaustion_mults.0);
        share(&mut e, "heat_exhaustion_mults.1", self.heat_exhaustion_mults.1);
        for (k, v) in [
            ("infection_cleaned_mult", self.infection_cleaned_mult),
            ("tissue_r_hot", self.tissue_r_hot),
            ("food_store_floor_h", self.food_store_floor_h),
            ("gut_absorb_kcal_min", self.gut_absorb_kcal_min),
            ("gut_absorb_ml_min", self.gut_absorb_ml_min),
            ("shock_wake_s", self.shock_wake_s),
            ("pregnancy_kcal_day", self.pregnancy_kcal_day),
            ("lactation_kcal_day", self.lactation_kcal_day),
            ("heat_pain_w_m2", self.heat_pain_w_m2),
            ("threats.attack_near", self.threats.attack_near),
            ("threats.ally_down", self.threats.ally_down),
            ("threats.allies_flee", self.threats.allies_flee),
            ("threats.cornered", self.threats.cornered),
            ("threats.shout_at", self.threats.shout_at),
        ] {
            pos(&mut e, k, v);
        }
        if !(30.0..45.0).contains(&self.heat_exhaustion_c) {
            e.push(format!("heat_exhaustion_c: {} not in 30..45", self.heat_exhaustion_c));
        }
        if !self.hand_air_max_c.is_finite() || !self.frost_wind_chill_c.is_finite() {
            e.push("hand_air_max_c / frost_wind_chill_c must be finite".into());
        }
        e
    }

    /// Clearing chance for a care level.
    pub fn clear_p(&self, care: CareLevel) -> f64 {
        self.infection_clear_p.get(&care).copied().unwrap_or(0.05)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_roundtrip() {
        let p = BodyParams::default();
        let j = serde_json::to_string(&p).unwrap();
        let back: BodyParams = serde_json::from_str(&j).unwrap();
        assert_eq!(back, p);
        assert_eq!(p.clear_p(CareLevel::Good), 0.30);
        assert!(!p.illnesses.is_empty());
    }

    #[test]
    fn json_loading() {
        let p = BodyParams::default();
        assert!(p.validate().is_empty(), "{:?}", p.validate());
        assert_eq!(BodyParams::from_json(&p.to_json()).unwrap(), p);
        // partial file: defaults fill the rest
        let q = BodyParams::from_json(r#"{"shock_wake_s": 30.0}"#).unwrap();
        assert_eq!(q.shock_wake_s, 30.0);
        assert_eq!(q.lactation_kcal_day, p.lactation_kcal_day);
        assert!(matches!(BodyParams::from_json(r#"{"clothing_i_m": 2.0}"#), Err(ParamsError::Invalid(_))));
        assert!(matches!(BodyParams::from_json(r#"{"nope": 1}"#), Err(ParamsError::Parse(_))));
    }

    #[test]
    fn ron_loading() {
        let p = BodyParams::default();
        let t = p.to_ron();
        assert_eq!(BodyParams::from_ron(&t).unwrap(), p, "{t}");
        assert_eq!(BodyParams::default().to_ron(), t, "deterministic");
        let q = BodyParams::from_ron("// owner overrides\nBodyParams(shock_wake_s: 25, threats: (cornered: 60.0))").unwrap();
        assert_eq!(q.shock_wake_s, 25.0);
        assert_eq!(q.threats.cornered, 60.0);
        assert_eq!(q.threats.shout_at, p.threats.shout_at);
        assert!(matches!(BodyParams::from_ron("(clothing_i_m: 2.0)"), Err(ParamsError::Invalid(_))));
        assert!(matches!(BodyParams::from_ron("(nope: 1)"), Err(ParamsError::Parse(_))));
        assert!(matches!(BodyParams::from_ron("(shock_wake_s: )"), Err(ParamsError::Parse(_))));
    }

    #[test]
    fn toml_loading() {
        let p = BodyParams::default();
        let t = p.to_toml();
        assert!(!t.is_empty());
        assert_eq!(BodyParams::from_toml(&t).unwrap(), p, "{t}");
        assert_eq!(BodyParams::default().to_toml(), t, "deterministic");
        let q = BodyParams::from_toml("# owner overrides\nshock_wake_s = 25\n\n[threats]\ncornered = 60.0\n").unwrap();
        assert_eq!(q.shock_wake_s, 25.0);
        assert_eq!(q.threats.cornered, 60.0);
        assert_eq!(q.threats.shout_at, p.threats.shout_at);
        assert!(matches!(BodyParams::from_toml("clothing_i_m = 2.0"), Err(ParamsError::Invalid(_))));
        assert!(matches!(BodyParams::from_toml("nope = 1"), Err(ParamsError::Parse(_))));
        assert!(matches!(BodyParams::from_toml("shock_wake_s = "), Err(ParamsError::Parse(_))));
    }
}
