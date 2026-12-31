//! Languages and literacy bridge (w1 3.26): place trail -> language skills; literacy by lessons. The full biography model lives in we-mind (`languages::langs_of`);
//! this bridge applies its level thresholds to the stored origin and trail.
use crate::oracles::WorldOracles;
use crate::state::{LangSkill, WorldState};
use std::collections::BTreeMap;
use we_contracts::keys::LangId;
use we_contracts::scales::LangLevel;
use we_core::id::{PersonId, SiteId};
use we_core::time::{Instant, MINUTES_PER_YEAR};

/// Years in a place to speak its language fluently / for daily use \[unverified\].
pub const FLUENT_YEARS: f64 = 10.0;
pub const DAILY_YEARS: f64 = 2.0;
/// Age below which nobody reads \[unverified\].
pub const READ_AGE_Y: f64 = 7.0;

/// Level reached after living `years` among speakers; children absorb a language as natives.
pub fn level_after(years: f64, from_age: f64) -> LangLevel {
    if from_age < 6.0 && years >= 3.0 {
        LangLevel::Native
    } else if years >= FLUENT_YEARS {
        LangLevel::Fluent
    } else if years >= DAILY_YEARS {
        LangLevel::Daily
    } else {
        LangLevel::Words
    }
}

/// Appends a trail row when the person's site differs from the last row (w1 3.26.1 `track`).
pub fn track(st: &mut WorldState, at: Instant) {
    for (_, p) in st.people.iter_mut() {
        if !p.core.alive {
            continue;
        }
        match p.ext.trail.last() {
            Some((s, _)) if *s == p.core.site => {}
            Some(_) => p.ext.trail.push((p.core.site, at)),
            None => p.ext.trail.push((p.core.site, p.core.born)),
        }
    }
}

/// Languages of a person (w1 3.26.2): natives first, then languages of the places lived in.
pub fn langs_of(st: &WorldState, pid: PersonId, at: Instant) -> Vec<LangSkill> {
    let Some(p) = st.people.get(pid) else {
        return Vec::new();
    };
    let mut best: BTreeMap<LangId, LangLevel> = BTreeMap::new();
    let mut order: Vec<LangId> = Vec::new();
    let mut put = |l: LangId, lv: LangLevel, order: &mut Vec<LangId>| {
        let e = best.entry(l).or_insert(lv);
        if lv < *e {
            *e = lv;
        }
        if !order.contains(&l) {
            order.push(l);
        }
    };
    if let Some(o) = &p.core.origin {
        for l in &o.native {
            put(*l, LangLevel::Native, &mut order);
        }
    }
    let lang_at = |s: SiteId| st.sites.get(s).and_then(|x| x.lang);
    for (i, (site, from)) in p.ext.trail.iter().enumerate() {
        let Some(l) = lang_at(*site) else { continue };
        let until = p.ext.trail.get(i + 1).map(|(_, t)| *t).unwrap_or(at);
        let years = until.since(*from).as_minutes_floor().max(0) as f64 / MINUTES_PER_YEAR as f64;
        let from_age =
            from.since(p.core.born).as_minutes_floor().max(0) as f64 / MINUTES_PER_YEAR as f64;
        let lv = if i == 0 && order.is_empty() {
            LangLevel::Native
        } else {
            level_after(years, from_age)
        };
        put(l, lv, &mut order);
    }
    order
        .into_iter()
        .map(|l| {
            let level = best.get(&l).copied().unwrap_or(LangLevel::Words);
            LangSkill {
                lang: l,
                level,
                accent: level != LangLevel::Native,
            }
        })
        .collect()
}

/// Languages a person can read in: native, fluent, daily (w1 3.26.2 `lang_keys`).
pub fn readable(langs: &[LangSkill]) -> Vec<LangId> {
    langs
        .iter()
        .filter(|l| l.level <= LangLevel::Daily)
        .map(|l| l.lang)
        .collect()
}

/// Literacy 0..=3 of a person (w1 3.26.3): what his lessons have left him (`MindState::literacy`); 0 cannot read,
/// 1 syllables, 2 reads, 3 writes. Where the tier has schools, whose teachers are not modelled, the share of the schools
/// stands for them. Class is Middle for who lives in the town part and Common in the country around \[NEW\]; the age is
/// that of a human as grown up as he is.
pub fn literacy_of(
    st: &WorldState,
    or: &WorldOracles,
    pid: PersonId,
    tech_k: Option<f64>,
    at: Instant,
) -> Option<u8> {
    use we_mind::person::literacy::{schooled, LitPerson, SocialClass, SCHOOL_TECH_K};
    let p = st.people.get(pid)?;
    let taught = p.mind.literacy(at.minute().0);
    if !tech_k.is_some_and(|k| k >= SCHOOL_TECH_K) {
        return Some(taught as u8);
    }
    let lp = LitPerson {
        id: pid,
        age: crate::life::human_age(or, &p.core, at),
        occupation: p.core.occupation.clone(),
        class: if p.core.in_town {
            SocialClass::Middle
        } else {
            SocialClass::Common
        },
    };
    let school = schooled(we_mind::OccupationTable::builtin(), &lp, st.seed);
    Some(taught.max(school) as u8)
}

/// Daily refresh (w1 3.26.3 `refresh`): track, then store languages and literacy on every person of a site.
pub fn refresh(st: &mut WorldState, or: &WorldOracles, site: SiteId, at: Instant) {
    track(st, at);
    let tech_k = st.sites.get(site).and_then(|s| s.tech_k);
    let ids = st.residents(site);
    for pid in ids {
        let langs = langs_of(st, pid, at);
        let lit = literacy_of(st, or, pid, tech_k, at);
        if let Some(p) = st.people.get_mut(pid) {
            if p.langs != langs {
                p.langs = langs;
            }
            p.literacy = lit;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_by_years() {
        assert_eq!(level_after(0.5, 30.0), LangLevel::Words);
        assert_eq!(level_after(3.0, 30.0), LangLevel::Daily);
        assert_eq!(level_after(12.0, 30.0), LangLevel::Fluent);
        assert_eq!(level_after(4.0, 2.0), LangLevel::Native);
    }

    /// Who had no lessons does not read, in whatever tier he lives below the schools; who had them does.
    #[test]
    fn lessons_give_the_letters() {
        use we_contracts::genesis::TechTier;
        let or = WorldOracles::bare();
        let (mut st, ids) = crate::tests::world(9, &or);
        let (me, now) = (ids[0], st.now);
        let lit =
            |st: &WorldState, t: TechTier| literacy_of(st, &or, me, Some(t.index() as f64), now);
        st.people.get_mut(me).expect("me").mind.letters = Default::default();
        assert_eq!(lit(&st, TechTier::Medieval), Some(0));
        assert!(
            lit(&st, TechTier::Industrial) >= Some(2),
            "there are schools"
        );
        let mind = &mut st.people.get_mut(me).expect("me").mind;
        mind.letters_lesson(1.0e4, now.minute().0);
        assert_eq!(lit(&st, TechTier::Medieval), Some(3));
        assert_eq!(literacy_of(&st, &or, me, None, now), Some(3));
    }
}
