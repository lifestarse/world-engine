//! Substance data (s06 3.20 pharma schema; w2 3.10 drink/take table). Pure data plus its validity rules:
//! the PK/PD simulation itself lives in the body crate. The table is world data (config `body.substances`):
//! None = unset, and the drink/take verbs are not offered (a Gap, never a guessed drug).

use crate::error::ContractError;
use crate::validate::{Errs, Record};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::OnceLock;
use we_core::error::InvalidReason;

/// Ethanol density, g/ml (CRC Handbook, 20 °C).
pub const ETHANOL_G_PER_ML: f64 = 0.789;

/// Grams of ethanol in a drink: volume * ABV * 0.789 g/ml (w2 3.10, CRC).
pub fn ethanol_g(volume_ml: f64, abv: f64) -> f64 {
    volume_ml.max(0.0) * abv.clamp(0.0, 1.0) * ETHANOL_G_PER_ML
}

scale!(
    /// Pharmacodynamic effects a substance may have (s06 3.20: analgesia, drowsy, vomit, seizure).
    PharmaEffect { Analgesia => "analgesia", Drowsy => "drowsy", Vomit => "vomit", Seizure => "seizure" });

/// One Emax effect curve: effect = Emax * C / (EC50 + C) (Holford & Sheiner 1981).
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmaxCurve {
    /// Concentration giving half the maximal effect, mg/L, > 0.
    pub ec50_mg_l: f64,
    /// Maximal effect 0..1.
    pub emax: f64,
}

impl EmaxCurve {
    /// Effect share at plasma concentration c (mg/L); 0 for c <= 0.
    pub fn at(&self, c_mg_l: f64) -> f64 {
        if c_mg_l <= 0.0 || !c_mg_l.is_finite() {
            return 0.0;
        }
        (self.emax * c_mg_l / (self.ec50_mg_l + c_mg_l)).clamp(0.0, 1.0)
    }
}

/// An antidote that blocks a substance by a share.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AntidoteSpec {
    /// Name of the antidote (a key of the substance table).
    pub name: String,
    /// Share of the effect and of the active dose it blocks, 0..1.
    pub block: f64,
}

/// One-compartment PK schema of a substance (s06 3.20; Bateman, Rowland & Tozer).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubstanceSpec {
    /// Time to peak concentration, min; must be < 1/ke so that ka exists.
    pub tmax_min: f64,
    pub half_life_min: f64,
    /// Bioavailability (0, 1].
    pub f: f64,
    /// Volume of distribution, L/kg.
    pub vd_l_kg: f64,
    #[serde(default)]
    pub effects: BTreeMap<PharmaEffect, EmaxCurve>,
    /// Median lethal dose, mg/kg (save_poison); None = not lethal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ld50_mg_kg: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub antidote: Option<AntidoteSpec>,
}

impl SubstanceSpec {
    /// Elimination rate ke = ln 2 / half_life, 1/min.
    pub fn ke(&self) -> f64 {
        core::f64::consts::LN_2 / self.half_life_min
    }
    /// Doses older than this no longer count (s06 3.20: 5 half-lives).
    pub fn active_window_min(&self) -> f64 {
        5.0 * self.half_life_min
    }
}

impl Record for SubstanceSpec {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.positive("substance.tmax_min", self.tmax_min);
        e.positive("substance.half_life_min", self.half_life_min);
        if self.f.is_finite() && (self.f <= 0.0 || self.f > 1.0) {
            e.bad(
                "substance.f",
                InvalidReason::OutOfRange {
                    lo: 0.0,
                    hi: 1.0,
                    got: self.f,
                },
            );
        } else {
            e.finite("substance.f", self.f);
        }
        e.positive("substance.vd_l_kg", self.vd_l_kg);
        // s06 3.20: ka is found by bisection of tmax = ln(ka/ke)/(ka-ke), which needs tmax < 1/ke.
        if self.tmax_min.is_finite() && self.half_life_min > 0.0 {
            e.rule(
                self.tmax_min >= 1.0 / self.ke(),
                "substance.tmax_min",
                "tmax must be below 1/ke = half_life/ln2",
            );
        }
        for c in self.effects.values() {
            e.positive("substance.effects.ec50_mg_l", c.ec50_mg_l);
            e.share("substance.effects.emax", c.emax);
        }
        e.opt_positive("substance.ld50_mg_kg", self.ld50_mg_kg);
        if let Some(a) = &self.antidote {
            e.rule(a.name.trim().is_empty(), "substance.antidote.name", "empty");
            e.share("substance.antidote.block", a.block);
        }
        e.finish()
    }
}

/// One row of the drink/take table (w2 3.10): what consuming one unit of the named thing does.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum SubstanceUse {
    /// Alcohol: Widmark intake (body intox.drink).
    Drink {
        ethanol_g: f64,
        /// Taken with food (slower absorption, F 0.8).
        #[serde(default)]
        fed: bool,
    },
    /// A drug dose (body pharma.add_dose); `spec` may be given here or on another row of the same substance.
    Drug {
        substance: String,
        dose_mg: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        spec: Option<SubstanceSpec>,
    },
    /// An antidote for a substance (body give_antidote).
    Antidote { substance: String },
}

/// `body.substances`: thing name -> use. BTreeMap: stable order.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SubstanceTable(pub BTreeMap<String, SubstanceUse>);

impl SubstanceTable {
    pub fn get(&self, name: &str) -> Option<&SubstanceUse> {
        self.0.get(name)
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    /// [NEW] The PK schema of a substance: the first row (in name order) of that substance that carries one.
    pub fn spec_of(&self, substance: &str) -> Option<&SubstanceSpec> {
        self.0.values().find_map(|u| match u {
            SubstanceUse::Drug {
                substance: s,
                spec: Some(sp),
                ..
            } if s == substance => Some(sp),
            _ => None,
        })
    }
    /// Substances some row doses.
    pub fn substances(&self) -> std::collections::BTreeSet<&str> {
        self.0
            .values()
            .filter_map(|u| match u {
                SubstanceUse::Drug { substance, .. } => Some(substance.as_str()),
                _ => None,
            })
            .collect()
    }
}

pub const SUBSTANCES_JSON: &str = include_str!("../data/substances.json");

static DEFAULT_TABLE: OnceLock<Result<SubstanceTable, ContractError>> = OnceLock::new();

/// The one default substance table of a world (data/substances.json), shared by body `body.substances` and scene links
/// (`LinkConfig.substances`). Keys are item specs. Ethanol per item follows the make-up table for drinks
/// it knows (mead 70 g/kg, brew 40 g/kg); ale is 500 ml of 5 %, wine 500 ml of 11 %. Salicin from willow
/// bark with charcoal antidote (PK/PD numbers [unverified]).
#[allow(clippy::panic)]
pub fn default_substance_table() -> SubstanceTable {
    match DEFAULT_TABLE.get_or_init(|| crate::validate::parse(SUBSTANCES_JSON)) {
        Ok(t) => t.clone(),
        Err(e) => panic!("the embedded substance table is invalid: {e}"),
    }
}

impl Record for SubstanceTable {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        let known = self.substances();
        for (name, u) in &self.0 {
            e.rule(
                name.trim().is_empty(),
                "body.substances",
                "empty thing name",
            );
            match u {
                SubstanceUse::Drink { ethanol_g, .. } => {
                    e.nonneg("body.substances.ethanol_g", *ethanol_g)
                }
                SubstanceUse::Drug {
                    substance,
                    dose_mg,
                    spec,
                } => {
                    e.rule(
                        substance.trim().is_empty(),
                        "body.substances.substance",
                        "empty",
                    );
                    e.positive("body.substances.dose_mg", *dose_mg);
                    if let Some(s) = spec {
                        e.0.extend(s.errors());
                    }
                    e.rule(
                        self.spec_of(substance).is_none(),
                        "body.substances.spec",
                        "a dosed substance needs a PK spec on some row",
                    );
                }
                SubstanceUse::Antidote { substance } => {
                    e.rule(
                        !known.contains(substance.as_str()),
                        "body.substances.antidote",
                        "antidote for a substance no row doses",
                    );
                }
            }
        }
        // Two rows of one substance must not disagree on the PK schema.
        for s in &known {
            let specs: Vec<&SubstanceSpec> = self
                .0
                .values()
                .filter_map(|u| match u {
                    SubstanceUse::Drug {
                        substance,
                        spec: Some(sp),
                        ..
                    } if substance == s => Some(sp),
                    _ => None,
                })
                .collect();
            e.rule(
                specs.windows(2).any(|w| w[0] != w[1]),
                "body.substances.spec",
                "rows of one substance disagree on the PK spec",
            );
        }
        e.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::validate::{parse, to_json};

    fn spec() -> SubstanceSpec {
        SubstanceSpec {
            tmax_min: 60.0,
            half_life_min: 180.0,
            f: 0.9,
            vd_l_kg: 0.7,
            effects: [(
                PharmaEffect::Analgesia,
                EmaxCurve {
                    ec50_mg_l: 5.0,
                    emax: 0.8,
                },
            )]
            .into_iter()
            .collect(),
            ld50_mg_kg: Some(200.0),
            antidote: None,
        }
    }

    fn table() -> SubstanceTable {
        let mut t = BTreeMap::new();
        t.insert(
            "ale".to_string(),
            SubstanceUse::Drink {
                ethanol_g: ethanol_g(500.0, 0.05),
                fed: false,
            },
        );
        t.insert(
            "willow bark".to_string(),
            SubstanceUse::Drug {
                substance: "salicin".into(),
                dose_mg: 240.0,
                spec: Some(spec()),
            },
        );
        t.insert(
            "willow tea".to_string(),
            SubstanceUse::Drug {
                substance: "salicin".into(),
                dose_mg: 60.0,
                spec: None,
            },
        );
        t.insert(
            "charcoal".to_string(),
            SubstanceUse::Antidote {
                substance: "salicin".into(),
            },
        );
        SubstanceTable(t)
    }

    #[test]
    fn ethanol_grams() {
        // 500 ml of 5 % beer: 19.725 g.
        assert!((ethanol_g(500.0, 0.05) - 19.725).abs() < 1e-9);
        assert_eq!(ethanol_g(-1.0, 0.4), 0.0);
    }

    #[test]
    fn table_valid_round_trip_and_lookup() {
        let t = table();
        assert!(t.errors().is_empty(), "{:?}", t.errors());
        let back: SubstanceTable = parse(&to_json(&t).unwrap()).unwrap();
        assert_eq!(back, t);
        assert_eq!(t.spec_of("salicin"), Some(&spec()));
        assert!(t.spec_of("opium").is_none());
        let j = to_json(&t).unwrap();
        assert!(j.contains("\"drink\"") && j.contains("\"antidote\""));
    }

    #[test]
    fn table_rules() {
        let mut t = table();
        t.0.insert(
            "poppy".into(),
            SubstanceUse::Drug {
                substance: "opium".into(),
                dose_mg: 10.0,
                spec: None,
            },
        );
        t.0.insert(
            "salt".into(),
            SubstanceUse::Antidote {
                substance: "nothing".into(),
            },
        );
        let errs = t.errors();
        assert!(errs
            .iter()
            .any(|e| e.field() == Some("body.substances.spec")));
        assert!(errs
            .iter()
            .any(|e| e.field() == Some("body.substances.antidote")));
    }

    #[test]
    fn spec_rules() {
        let mut s = spec();
        assert!(s.errors().is_empty());
        // 1/ke = 180/ln2 = 259.7 min.
        s.tmax_min = 300.0;
        s.f = 0.0;
        let f: Vec<_> = s.errors().iter().filter_map(|e| e.field()).collect();
        assert!(
            f.contains(&"substance.tmax_min") && f.contains(&"substance.f"),
            "{f:?}"
        );
        let c = EmaxCurve {
            ec50_mg_l: 5.0,
            emax: 0.8,
        };
        assert_eq!(c.at(0.0), 0.0);
        assert!((c.at(5.0) - 0.4).abs() < 1e-12);
    }
}
