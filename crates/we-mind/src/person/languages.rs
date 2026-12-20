//! Languages from biography (s07 3.14; Py person/languages.py) and understanding of speech through the
//! perception crate's distance rule (s08 3.18).
//!
//! Native: the birth language. Places lived: moved before CRITICAL_AGE 12 (Johnson & Newport 1989,
//! Cognitive Psychology 21:60-99: native-like if arrived before about 7, declining to about 15) and stayed
//! at least a year -> Native; else by years: >= 5 Fluent, >= 1 Daily, > 0 Words [OWNER]. Job language:
//! at least 10 years Fluent, at least 2 Daily, any Words. Kin: raised by a speaker gives Fluent (heritage
//! speaker), other kin Daily. The best level per language is kept; an explicit override list wins.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_contracts::keys::LangId;
use we_contracts::scales::{LangLevel, Understand};
use we_core::id::ProvinceId;
use we_perception::senses::understand::{understood, LangDistance};

/// CRITICAL_AGE = 12 years.
pub const CRITICAL_AGE: f64 = 12.0;

/// One language a person commands.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LangSkill {
    pub lang: LangId,
    pub level: LangLevel,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accent: Option<LangId>,
}

/// A place lived.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlaceLived {
    pub lang: LangId,
    pub arrived_age: f64,
    pub years: f64,
}

/// A kin speaker.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KinLang {
    pub lang: LangId,
    /// Raised by this speaker.
    pub raised_by: bool,
}

/// The biography the rule reads.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LangBio {
    /// Explicit birth language.
    pub birth: Option<LangId>,
    /// Birth province (its language is used when `birth` is None).
    pub birth_province: Option<ProvinceId>,
    pub places: Vec<PlaceLived>,
    /// (language of work, years).
    pub jobs: Vec<(LangId, f64)>,
    pub kin: Vec<KinLang>,
    /// Explicit list (wins over everything).
    pub overrides: Vec<(LangId, LangLevel)>,
}

/// World lookups the rule needs (polity languages per province, from society).
pub trait LangCtx {
    fn province_lang(&self, p: ProvinceId) -> Option<LangId>;
}

impl LangCtx for BTreeMap<ProvinceId, LangId> {
    fn province_lang(&self, p: ProvinceId) -> Option<LangId> {
        self.get(&p).copied()
    }
}

fn by_years(y: f64, fluent: f64, daily: f64) -> Option<LangLevel> {
    if y >= fluent {
        Some(LangLevel::Fluent)
    } else if y >= daily {
        Some(LangLevel::Daily)
    } else if y > 0.0 {
        Some(LangLevel::Words)
    } else {
        None
    }
}

fn finish(best: BTreeMap<LangId, LangLevel>, native_hint: Option<LangId>) -> Vec<LangSkill> {
    let mut v: Vec<(LangId, LangLevel)> = best.into_iter().collect();
    let is_native = |l: &LangId| Some(*l) == native_hint;
    v.sort_by(|a, b| a.1.cmp(&b.1).then(is_native(&b.0).cmp(&is_native(&a.0))).then(a.0.cmp(&b.0)));
    let native = native_hint.or_else(|| v.iter().find(|(_, lv)| *lv == LangLevel::Native).map(|(l, _)| *l));
    v.into_iter().map(|(lang, level)| LangSkill { lang, level, accent: if level == LangLevel::Native { None } else { native.filter(|n| *n != lang) } }).collect()
}

/// langs_of(bio, ctx).
pub fn langs_of(bio: &LangBio, ctx: &dyn LangCtx) -> Vec<LangSkill> {
    if !bio.overrides.is_empty() {
        let mut best: BTreeMap<LangId, LangLevel> = BTreeMap::new();
        let mut first_native = None;
        for (l, lv) in &bio.overrides {
            if *lv == LangLevel::Native && first_native.is_none() {
                first_native = Some(*l);
            }
            let e = best.entry(*l).or_insert(*lv);
            *e = (*e).min(*lv);
        }
        return finish(best, first_native);
    }
    let birth = bio.birth.or_else(|| bio.birth_province.and_then(|p| ctx.province_lang(p)));
    let mut best: BTreeMap<LangId, LangLevel> = BTreeMap::new();
    let mut put = |l: LangId, lv: LangLevel| {
        let e = best.entry(l).or_insert(lv);
        *e = (*e).min(lv);
    };
    if let Some(b) = birth {
        put(b, LangLevel::Native);
    }
    for p in &bio.places {
        let lv = if p.arrived_age < CRITICAL_AGE && p.years >= 1.0 { Some(LangLevel::Native) } else { by_years(p.years, 5.0, 1.0) };
        if let Some(lv) = lv {
            put(p.lang, lv);
        }
    }
    for (l, y) in &bio.jobs {
        if let Some(lv) = by_years(*y, 10.0, 2.0) {
            put(*l, lv);
        }
    }
    for k in &bio.kin {
        put(k.lang, if k.raised_by { LangLevel::Fluent } else { LangLevel::Daily });
    }
    finish(best, birth)
}

/// Level a person commands in a language.
pub fn level_in(langs: &[LangSkill], lang: LangId) -> Option<LangLevel> {
    langs.iter().filter(|s| s.lang == lang).map(|s| s.level).min()
}

/// Best understanding of speech in `spoken` over every language the listener knows (s08 3.18 rule).
pub fn understanding(langs: &[LangSkill], spoken: LangId, dist: &dyn LangDistance) -> Understand {
    langs.iter().map(|s| understood(Some(s.level), dist.distance(s.lang, spoken))).min().unwrap_or(Understand::Foreign)
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_perception::senses::understand::FamilyDistance;

    const L1: LangId = LangId(1);
    const L2: LangId = LangId(2);
    const L3: LangId = LangId(3);

    fn ctx() -> BTreeMap<ProvinceId, LangId> {
        [(ProvinceId(1), L1)].into_iter().collect()
    }

    #[test]
    fn spec_cases() {
        let c = ctx();
        let born = LangBio { birth_province: Some(ProvinceId(1)), ..LangBio::default() };
        assert_eq!(langs_of(&born, &c), vec![LangSkill { lang: L1, level: LangLevel::Native, accent: None }]);
        let early = LangBio { places: vec![PlaceLived { lang: L2, arrived_age: 5.0, years: 3.0 }], ..born.clone() };
        assert!(langs_of(&early, &c).iter().any(|s| s.lang == L2 && s.level == LangLevel::Native));
        let late = LangBio { places: vec![PlaceLived { lang: L2, arrived_age: 30.0, years: 6.0 }], ..born.clone() };
        let r = langs_of(&late, &c);
        assert_eq!(r[0].lang, L1);
        assert_eq!(r[1], LangSkill { lang: L2, level: LangLevel::Fluent, accent: Some(L1) });
        let job = LangBio { jobs: vec![(L3, 3.0)], ..born.clone() };
        assert_eq!(level_in(&langs_of(&job, &c), L3), Some(LangLevel::Daily));
        let kin = LangBio { kin: vec![KinLang { lang: L2, raised_by: true }], ..born.clone() };
        assert_eq!(level_in(&langs_of(&kin, &c), L2), Some(LangLevel::Fluent));
        let ov = LangBio { overrides: vec![(L2, LangLevel::Words), (L1, LangLevel::Native)], ..born };
        let r = langs_of(&ov, &c);
        assert_eq!(r.iter().map(|s| s.lang).collect::<Vec<_>>(), vec![L1, L2]);
        assert_eq!(r[1].accent, Some(L1));
    }

    #[test]
    fn understanding_rule() {
        let langs = vec![LangSkill { lang: L1, level: LangLevel::Native, accent: None }];
        let d = FamilyDistance::default();
        assert_eq!(understanding(&langs, L1, &d), Understand::Full);
        assert_eq!(understanding(&langs, L2, &d), Understand::Gist);
        assert_eq!(understanding(&langs, LangId(40), &d), Understand::Foreign);
        assert_eq!(understanding(&[], L1, &d), Understand::Foreign);
    }
}
