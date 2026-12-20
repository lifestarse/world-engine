//! Substances (s06 3.20, pharma.py): one-compartment PK with first-order absorption (Bateman; Rowland &
//! Tozer), Emax effects (Holford & Sheiner 1981), antidotes, episodes and one lethal roll per episode.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_contracts::substances::{PharmaEffect, SubstanceSpec, SubstanceTable};
use we_core::math;

/// ka from tmax by bisection of tmax = ln(ka/ke)/(ka - ke) (needs tmax < 1/ke).
pub fn ka_of(spec: &SubstanceSpec) -> Option<f64> {
    let ke = spec.ke();
    let tmax = spec.tmax_min;
    if !(tmax > 0.0) || tmax >= 1.0 / ke {
        return None;
    }
    let t_of = |ka: f64| math::ln(ka / ke) / (ka - ke);
    // t_of decreases from 1/ke (ka -> ke) to 0 (ka -> inf)
    let (mut lo, mut hi) = (ke * (1.0 + 1e-9), ke * 1e6);
    for _ in 0..200 {
        let mid = (lo * hi).sqrt();
        if t_of(mid) > tmax {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    Some((lo * hi).sqrt())
}

/// One dose.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Dose {
    pub substance: String,
    pub mg: f64,
    /// Body-clock minute taken.
    pub t_min: f64,
}

/// Effects of all substances at a time.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PharmaEffects {
    pub analgesia: f64,
    pub drowsy: f64,
    pub vomit: f64,
    pub seizure: f64,
}

/// Substance state.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pharma {
    pub doses: Vec<Dose>,
    /// Antidote blocks by substance.
    pub antidotes: BTreeMap<String, f64>,
    pub effects: PharmaEffects,
    /// Episode start per substance (minute) and the highest active dose rolled.
    pub rolled: BTreeMap<String, (f64, f64)>,
    /// Event flags of the current episode per substance: (vomit, seizure).
    pub told: BTreeMap<String, (bool, bool)>,
}

/// C(t) of one dose, mg/L.
pub fn conc_of(spec: &SubstanceSpec, ka: f64, mg: f64, kg: f64, tau: f64) -> f64 {
    if tau <= 0.0 {
        return 0.0;
    }
    let ke = spec.ke();
    spec.f * mg / (spec.vd_l_kg * kg) * ka / (ka - ke) * (math::exp(-ke * tau) - math::exp(-ka * tau))
}

impl Pharma {
    /// Doses of a substance, in time order.
    fn of<'a>(&'a self, s: &'a str) -> impl Iterator<Item = &'a Dose> + 'a {
        self.doses.iter().filter(move |d| d.substance == s)
    }
    /// Substances present, sorted.
    pub fn substances(&self) -> Vec<String> {
        let mut v: Vec<String> = self.doses.iter().map(|d| d.substance.clone()).collect();
        v.sort();
        v.dedup();
        v
    }
    /// Plasma concentration of a substance at minute t.
    pub fn conc(&self, spec: &SubstanceSpec, s: &str, kg: f64, t: f64) -> f64 {
        let Some(ka) = ka_of(spec) else { return 0.0 };
        self.of(s).map(|d| conc_of(spec, ka, d.mg, kg, t - d.t_min)).sum()
    }
    /// Active dose mg: doses younger than 5 half-lives, mg exp(-ke max(0, tau - tmax)), times (1 - block).
    pub fn active_dose_mg(&self, spec: &SubstanceSpec, s: &str, t: f64) -> f64 {
        let ke = spec.ke();
        let block = self.antidotes.get(s).copied().unwrap_or(0.0);
        self.of(s)
            .filter(|d| t - d.t_min < spec.active_window_min() && t >= d.t_min)
            .map(|d| d.mg * math::exp(-ke * (t - d.t_min - spec.tmax_min).max(0.0)))
            .sum::<f64>()
            * (1.0 - block)
    }
    /// Episode start of a substance: chain of doses each within 5 half-lives of the previous.
    pub fn episode_start(&self, spec: &SubstanceSpec, s: &str) -> Option<f64> {
        let mut start = None;
        let mut prev: Option<f64> = None;
        for d in self.of(s) {
            if prev.is_none_or(|p| d.t_min - p >= spec.active_window_min()) {
                start = Some(d.t_min);
            }
            prev = Some(d.t_min);
        }
        start
    }
    /// Recompute effects at minute t: effect_e = 1 - prod(1 - Emax C/(EC50 + C) (1 - block)).
    pub fn update(&mut self, table: &SubstanceTable, kg: f64, t: f64) -> Vec<String> {
        let mut missing = Vec::new();
        let mut acc: BTreeMap<PharmaEffect, f64> = BTreeMap::new();
        for s in self.substances() {
            let Some(spec) = table.spec_of(&s) else {
                missing.push(s);
                continue;
            };
            let c = self.conc(spec, &s, kg, t);
            let block = self.antidotes.get(&s).copied().unwrap_or(0.0);
            for (e, curve) in &spec.effects {
                let v = curve.at(c) * (1.0 - block);
                let a = acc.entry(*e).or_insert(1.0);
                *a *= 1.0 - v;
            }
        }
        let g = |e: PharmaEffect| 1.0 - acc.get(&e).copied().unwrap_or(1.0);
        self.effects = PharmaEffects { analgesia: g(PharmaEffect::Analgesia), drowsy: g(PharmaEffect::Drowsy), vomit: g(PharmaEffect::Vomit), seizure: g(PharmaEffect::Seizure) };
        // forget doses older than the active window of their substance
        let keep: Vec<bool> = self.doses.iter().map(|d| table.spec_of(&d.substance).is_none_or(|sp| t - d.t_min < 2.0 * sp.active_window_min())).collect();
        let mut i = 0;
        self.doses.retain(|_| {
            let k = keep[i];
            i += 1;
            k
        });
        missing
    }
    /// Lethal rolls due: (substance, active dose, ld50, episode start, rolled peak) for each substance whose
    /// active dose rose above the last rolled value this episode.
    pub fn lethal_due(&mut self, table: &SubstanceTable, t: f64) -> Vec<(String, f64, f64, f64)> {
        let mut out = Vec::new();
        for s in self.substances() {
            let Some(spec) = table.spec_of(&s) else { continue };
            let Some(ld50) = spec.ld50_mg_kg else { continue };
            let Some(ep) = self.episode_start(spec, &s) else { continue };
            let dose = self.active_dose_mg(spec, &s, t);
            let entry = self.rolled.entry(s.clone()).or_insert((ep, 0.0));
            if entry.0 != ep {
                *entry = (ep, 0.0);
                self.told.remove(&s);
            }
            if dose > entry.1 + 1e-12 {
                entry.1 = dose;
                out.push((s.clone(), dose, ld50, ep));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_contracts::substances::{EmaxCurve, SubstanceUse};

    fn table() -> SubstanceTable {
        let spec = SubstanceSpec {
            tmax_min: 60.0,
            half_life_min: 180.0,
            f: 0.9,
            vd_l_kg: 1.0,
            effects: [(PharmaEffect::Analgesia, EmaxCurve { ec50_mg_l: 1.0, emax: 0.8 })].into_iter().collect(),
            ld50_mg_kg: Some(50.0),
            antidote: None,
        };
        SubstanceTable([("willow".to_string(), SubstanceUse::Drug { substance: "willow".into(), dose_mg: 500.0, spec: Some(spec) })].into_iter().collect())
    }

    #[test]
    fn ka_and_peak() {
        let t = table();
        let spec = t.spec_of("willow").unwrap();
        let ka = ka_of(spec).unwrap();
        let ke = spec.ke();
        assert!((math::ln(ka / ke) / (ka - ke) - 60.0).abs() < 1e-6);
        let c = |tt: f64| conc_of(spec, ka, 500.0, 70.0, tt);
        assert!(c(60.0) > c(30.0) && c(60.0) > c(90.0));
    }

    #[test]
    fn effects_and_antidote() {
        let t = table();
        let mut p = Pharma::default();
        p.doses.push(Dose { substance: "willow".into(), mg: 500.0, t_min: 0.0 });
        p.update(&t, 70.0, 60.0);
        assert!(p.effects.analgesia > 0.5);
        let a = p.effects.analgesia;
        p.antidotes.insert("willow".into(), 0.5);
        p.update(&t, 70.0, 60.0);
        assert!(p.effects.analgesia < a);
        assert_eq!(p.lethal_due(&t, 60.0).len(), 1);
        assert!(p.lethal_due(&t, 61.0).is_empty(), "one roll per episode unless the dose rises");
    }
}
