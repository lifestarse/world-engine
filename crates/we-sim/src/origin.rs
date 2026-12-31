//! Origin (w1 3.17, 8.5): parents, lineage, birthplace by a gravity model, native languages.
//! Derived once at person creation and stored on the person (fixes w1 7.18).
use crate::det::{person_id, stream, D_ORIGIN};
use crate::state::{Origin, Relation, WorldState};
use we_contracts::genesis::TechTier;
use we_contracts::keys::{LangId, ProvinceId};
use we_core::geo::GeoPoint;
use we_core::id::{PersonId, SiteId, WorldSeed};
use we_core::rng::dist::normal_from_unit;
use we_core::time::MINUTES_PER_YEAR;

/// Mean generation interval for mothers, years (Fenner 2005, Am. J. Phys. Anthropol. 128:415) \[unverified\].
pub const GEN_MOTHER_Y: f64 = 28.0;
/// Mean generation interval for fathers, years (same source) \[unverified\].
pub const GEN_FATHER_Y: f64 = 31.5;
/// Standard deviation of the generation interval, years \[unverified\].
pub const GEN_SD_Y: f64 = 6.0;
/// Fertile windows, years: mothers 15-45, fathers 16-60 (w1 3.17).
pub const FERTILE_MOTHER: (f64, f64) = (15.0, 45.0);
pub const FERTILE_FATHER: (f64, f64) = (16.0, 60.0);
/// Urban density used for the mean trip inside a settlement, people per km2 \[NEW\] \[unverified\].
pub const CITY_DENSITY_KM2: f64 = 5000.0;

/// One province as the gravity model sees it.
#[derive(Clone, Debug, PartialEq)]
pub struct ProvinceInfo {
    pub id: ProvinceId,
    pub pop: f64,
    pub lat: f64,
    pub lon: f64,
    /// Population-weighted mean distance between two residents, km (floor 1 km).
    pub self_km: f64,
    pub lang: Option<LangId>,
    pub sites: Vec<(SiteId, f64)>,
}

/// Mean trip between two random points of a disc city: 128 R / (45 pi) (w1 3.17).
pub fn mean_city_trip_km(pop: f64) -> f64 {
    let area = pop.max(0.0) / CITY_DENSITY_KM2;
    let r = (area / core::f64::consts::PI).sqrt();
    128.0 * r / (45.0 * core::f64::consts::PI)
}

fn km(a: (f64, f64), b: (f64, f64), radius_km: f64) -> f64 {
    match (GeoPoint::new(a.0, a.1), GeoPoint::new(b.0, b.1)) {
        (Ok(p), Ok(q)) => p.distance_m(q, radius_km * 1000.0) / 1000.0,
        _ => f64::INFINITY,
    }
}

/// Provinces of the world's sites (w1 3.17 `provinces`). Distances use the planet's own radius (fixes w1 7.23).
pub fn provinces(st: &WorldState, radius_km: f64) -> Vec<ProvinceInfo> {
    let mut ids: Vec<ProvinceId> = st.sites.values().filter_map(|s| s.province).collect();
    ids.sort();
    ids.dedup();
    let mut out = Vec::new();
    for id in ids {
        let sites: Vec<_> = st
            .sites
            .values()
            .filter(|s| s.province == Some(id))
            .collect();
        let pop: f64 = sites.iter().map(|s| s.population as f64).sum();
        if !(pop > 0.0) {
            continue;
        }
        let lat = sites
            .iter()
            .map(|s| s.lat * s.population as f64)
            .sum::<f64>()
            / pop;
        let lon = sites
            .iter()
            .map(|s| s.lon * s.population as f64)
            .sum::<f64>()
            / pop;
        let mut num = 0.0;
        let mut den = 0.0;
        for a in &sites {
            for b in &sites {
                let w = a.population as f64 * b.population as f64;
                let d = if a.id == b.id {
                    mean_city_trip_km(a.population as f64)
                } else {
                    km((a.lat, a.lon), (b.lat, b.lon), radius_km)
                };
                if d.is_finite() {
                    num += w * d;
                    den += w;
                }
            }
        }
        let self_km = if den > 0.0 { (num / den).max(1.0) } else { 1.0 };
        let lang = sites
            .iter()
            .max_by_key(|s| (s.population, core::cmp::Reverse(s.id)))
            .and_then(|s| s.lang);
        out.push(ProvinceInfo {
            id,
            pop,
            lat,
            lon,
            self_km,
            lang,
            sites: sites.iter().map(|s| (s.id, s.population as f64)).collect(),
        });
    }
    out
}

/// Gravity weights (Ravenstein 1885; Zipf 1946): a resident of province `i` was born in `j` with
/// weight pop_j / d(i,j)^2, d(i,i) = self_km_i, d(i,j) = max(self_km_i, km between centroids).
pub fn gravity_weights(provs: &[ProvinceInfo], i: usize, radius_km: f64) -> Vec<f64> {
    let Some(home) = provs.get(i) else {
        return Vec::new();
    };
    provs
        .iter()
        .enumerate()
        .map(|(j, p)| {
            let d = if i == j {
                home.self_km
            } else {
                home.self_km
                    .max(km((home.lat, home.lon), (p.lat, p.lon), radius_km))
            };
            if d.is_finite() && d > 0.0 {
                p.pop / (d * d)
            } else {
                0.0
            }
        })
        .collect()
}

/// Samples the birth province index with a unit draw over provinces in id order.
pub fn gravity(provs: &[ProvinceInfo], i: usize, u: f64, radius_km: f64) -> usize {
    let w = gravity_weights(provs, i, radius_km);
    let total: f64 = w.iter().sum();
    if !(total > 0.0) {
        return i;
    }
    let mut acc = 0.0;
    for (j, x) in w.iter().enumerate() {
        acc += x / total;
        if u < acc {
            return j;
        }
    }
    w.len().saturating_sub(1)
}

/// Natural keys of the parents (w1 3.17): every missing parent is a virtual ancestor
/// "anc:<key>:m" / ":f"; ancestors of ancestors append letters. Infinite deterministic genealogy.
pub fn parents_of(natural: &str) -> [String; 2] {
    match natural.strip_prefix("anc:") {
        Some(_) => [format!("{natural}m"), format!("{natural}f")],
        None => [format!("anc:{natural}:m"), format!("anc:{natural}:f")],
    }
}

/// The child of a virtual ancestor key; errors for non-ancestors.
pub fn child_of(natural: &str) -> Option<String> {
    let rest = natural.strip_prefix("anc:")?;
    let (base, path) = rest.rsplit_once(':')?;
    if path.is_empty() || !path.chars().all(|c| c == 'm' || c == 'f') {
        return None;
    }
    if path.len() == 1 {
        Some(base.to_string())
    } else {
        Some(format!("anc:{}:{}", base, &path[..path.len() - 1]))
    }
}

/// Generation interval of a parent in years: Normal(mean, 6) clamped to the fertile window.
pub fn generation_interval(seed: WorldSeed, parent_natural: &str, mother: bool) -> f64 {
    let u = stream(seed, D_ORIGIN).sub("gen").unit_open(parent_natural);
    let z = normal_from_unit(u);
    let (mean, (lo, hi)) = if mother {
        (GEN_MOTHER_Y, FERTILE_MOTHER)
    } else {
        (GEN_FATHER_Y, FERTILE_FATHER)
    };
    (mean + GEN_SD_Y * z).clamp(lo, hi)
}

/// One row of a lineage.
#[derive(Clone, Debug, PartialEq)]
pub struct Ancestor {
    pub natural: String,
    pub mother: bool,
    /// Birth time in world years, rounded to 2 decimals as reported (w1 3.17).
    pub born_y: f64,
}

/// Ancestors up to `depth` generations, breadth first, mothers before fathers.
pub fn lineage(seed: WorldSeed, natural: &str, born_y: f64, depth: u8) -> Vec<Ancestor> {
    let mut out = Vec::new();
    let mut layer = vec![(natural.to_string(), born_y)];
    for _ in 0..depth {
        let mut next = Vec::new();
        for (child, cb) in &layer {
            let [m, f] = parents_of(child);
            for (key, mother) in [(m, true), (f, false)] {
                let b = cb - generation_interval(seed, &key, mother);
                out.push(Ancestor {
                    natural: key.clone(),
                    mother,
                    born_y: (b * 100.0).round() / 100.0,
                });
                next.push((key, b));
            }
        }
        layer = next;
    }
    out
}

/// \[NEW\] The natural key of a recorded parent of `natural`: that of the person when he is in the world, else the key
/// of his household whose id it is, else the virtual ancestor whose id it is.
pub fn recorded_key(st: &WorldState, natural: &str, parent: PersonId) -> Option<String> {
    if let Some(p) = st.people.get(parent) {
        return Some(p.core.natural.clone());
    }
    let house = natural
        .split_once(".child.")
        .map(|(h, _)| h)
        .or_else(|| natural.rsplit_once('.').map(|(h, _)| h));
    let mut keys: Vec<String> = parents_of(natural).to_vec();
    if let Some(h) = house {
        keys.extend(["head", "partner", "elder"].map(|m| format!("{h}.{m}")));
    }
    // Of who is not in the world the brothers and sisters have the same key: it is made from the name of one of them.
    keys.extend(
        st.people
            .iter()
            .filter(|(_, o)| [o.core.mother, o.core.father].contains(&Some(parent)))
            .flat_map(|(_, o)| parents_of(&o.core.natural)),
    );
    // The parents a sibling of the genesis head shares with him.
    keys.extend(["anc:genesis.head:m", "anc:genesis.head:f"].map(str::to_string));
    keys.into_iter().find(|k| person_id(st.seed, k) == parent)
}

/// Derives and stores the origin of a person (w1 8.5). A recorded parent (`core.mother`, `core.father`) wins over the
/// household, which a succession changes. Without one real parents are used when the household has them (the head's
/// mother and father; a child's parents are the head and its partner).
pub fn assign(st: &mut WorldState, pid: PersonId, radius_km: f64) -> Option<Origin> {
    let p = st.people.get(pid)?;
    if p.core.origin.is_some() {
        return p.core.origin.clone();
    }
    let natural = p.core.natural.clone();
    let site = p.core.site;
    let rel = p.core.relation;
    let head = p.core.head;
    let recorded = [p.core.mother, p.core.father];
    // An orphan who became head of the household was born where he lives too, and before the machines everybody whose
    // parents the generations of the settlement know.
    let lived = st
        .sites
        .get(site)
        .is_some_and(|s| s.tech < TechTier::Industrial);
    let born_here = (lived && recorded.iter().any(Option::is_some))
        || matches!(
            rel,
            Some(Relation::Son | Relation::Daughter | Relation::Grandson | Relation::Granddaughter)
        )
        || natural.contains(".child.");
    let find = |r: &[Relation], of: Option<PersonId>| {
        st.people
            .iter()
            .find(|(_, x)| x.core.head == of && x.core.relation.is_some_and(|k| r.contains(&k)))
            .map(|(_, x)| x.core.natural.clone())
    };
    let mut parents = parents_of(&natural);
    match rel {
        Some(Relation::Head) => {
            if let Some(m) = find(&[Relation::Mother], Some(pid)) {
                parents[0] = m;
            }
            if let Some(f) = find(&[Relation::Father], Some(pid)) {
                parents[1] = f;
            }
        }
        Some(Relation::Son | Relation::Daughter) => {
            if let Some(h) = head.and_then(|h| st.people.get(h)) {
                let partner = find(
                    &[
                        Relation::Husband,
                        Relation::Wife,
                        Relation::Spouse,
                        Relation::Partner,
                    ],
                    head,
                );
                let head_is_mother = h.core.sex != Some(we_contracts::scales::Sex::Male);
                let (m, f) = if head_is_mother {
                    (Some(h.core.natural.clone()), partner)
                } else {
                    (partner, Some(h.core.natural.clone()))
                };
                if let Some(m) = m {
                    parents[0] = m;
                }
                if let Some(f) = f {
                    parents[1] = f;
                }
            }
        }
        _ => {}
    }
    for (slot, parent) in parents.iter_mut().zip(recorded) {
        if let Some(k) = parent.and_then(|id| recorded_key(st, &natural, id)) {
            *slot = k;
        }
    }
    let provs = provinces(st, radius_km);
    let here = st.sites.get(site).and_then(|s| s.province);
    let i = here.and_then(|h| provs.iter().position(|p| p.id == h));
    let s = stream(st.seed, D_ORIGIN).sub(pid);
    let (born_province, born_site) = match i {
        Some(i) if !born_here => {
            let j = gravity(&provs, i, s.unit("born"), radius_km);
            if j == i {
                (here, Some(site))
            } else {
                let w: Vec<f64> = provs[j].sites.iter().map(|(_, p)| *p).collect();
                let k = s.pick_weighted("born_s", &w).unwrap_or(0);
                (Some(provs[j].id), provs[j].sites.get(k).map(|(id, _)| *id))
            }
        }
        _ => (here, Some(site)),
    };
    let mut native: Vec<LangId> = Vec::new();
    let lang_of = |pr: Option<ProvinceId>| {
        pr.and_then(|id| provs.iter().find(|p| p.id == id))
            .and_then(|p| p.lang)
    };
    if let Some(l) = lang_of(born_province).or_else(|| st.sites.get(site).and_then(|s| s.lang)) {
        native.push(l);
    }
    // Parents' birth-province languages (kin languages, raised with them).
    if let Some(bi) = born_province.and_then(|b| provs.iter().position(|p| p.id == b)) {
        for (k, key) in parents.iter().enumerate() {
            let u = stream(st.seed, D_ORIGIN).sub("born").unit(key.as_str());
            let j = gravity(&provs, bi, u, radius_km);
            if let Some(l) = provs.get(j).and_then(|p| p.lang) {
                if !native.contains(&l) && k < 2 {
                    native.push(l);
                }
            }
        }
    }
    let origin = Origin {
        parents,
        born_province,
        born_site,
        native,
    };
    if let Some(p) = st.people.get_mut(pid) {
        p.core.origin = Some(origin.clone());
        if let (Some(bs), true) = (born_site, born_site != Some(site)) {
            let born = p.core.born;
            let now = st.now;
            p.ext.trail = vec![(bs, born), (site, now)];
        }
    }
    Some(origin)
}

/// Birth time in world years of a person.
pub fn born_years(st: &WorldState, pid: PersonId) -> Option<f64> {
    st.people
        .get(pid)
        .map(|p| p.core.born.minute().0 as f64 / MINUTES_PER_YEAR as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prov(id: u64, pop: f64, lat: f64, lon: f64) -> ProvinceInfo {
        ProvinceInfo {
            id: ProvinceId(id as u32),
            pop,
            lat,
            lon,
            self_km: 10.0,
            lang: None,
            sites: vec![],
        }
    }

    #[test]
    fn everyone_has_two_parents_forever() {
        let [m, f] = parents_of("res:1");
        assert_eq!((m.as_str(), f.as_str()), ("anc:res:1:m", "anc:res:1:f"));
        let [mm, mf] = parents_of(&m);
        assert_eq!((mm.as_str(), mf.as_str()), ("anc:res:1:mm", "anc:res:1:mf"));
        assert_eq!(child_of(&mf), Some(m.clone()));
        assert_eq!(child_of(&m), Some("res:1".to_string()));
        assert_eq!(child_of("x"), None);
    }

    #[test]
    fn ancestors_are_older_by_a_fertile_interval() {
        let l = lineage(WorldSeed(3), "p", 1000.0, 3);
        assert_eq!(l.len(), 2 + 4 + 8);
        for a in &l[..2] {
            let gap = 1000.0 - a.born_y;
            let (lo, hi) = if a.mother {
                FERTILE_MOTHER
            } else {
                FERTILE_FATHER
            };
            assert!(gap >= lo - 0.01 && gap <= hi + 0.01);
        }
        assert_eq!(l, lineage(WorldSeed(3), "p", 1000.0, 3));
    }

    #[test]
    fn gravity_prefers_big_and_near() {
        let provs = vec![
            prov(1, 1000.0, 0.0, 0.0),
            prov(2, 1000.0, 0.0, 1.0),
            prov(3, 1000.0, 0.0, 40.0),
            prov(4, 50_000.0, 0.0, 41.0),
        ];
        let w = gravity_weights(&provs, 0, 6371.0);
        assert!(w[0] > w[1] && w[1] > w[2]);
        assert!(w[3] > w[2]);
        assert_eq!(gravity(&provs, 0, 0.0, 6371.0), 0);
    }

    /// The recorded mother is the mother, also when she is dead and gone, and whoever is the head now.
    #[test]
    fn a_recorded_parent_wins_over_the_household() {
        let or = crate::oracles::WorldOracles::bare();
        let (mut st, ids) = crate::tests::world(9, &or);
        let child = ids[2];
        let key = "res:1.child.0";
        assert_eq!(
            recorded_key(&st, key, ids[1]).as_deref(),
            Some("a1"),
            "she is in the world"
        );
        assert_eq!(
            recorded_key(&st, key, person_id(st.seed, "res:1.partner")).as_deref(),
            Some("res:1.partner"),
            "she is not"
        );
        assert_eq!(
            recorded_key(&st, key, person_id(st.seed, "anc:res:1.child.0:f")).as_deref(),
            Some("anc:res:1.child.0:f")
        );
        assert_eq!(recorded_key(&st, key, PersonId(1)), None);
        {
            let core = &mut st.people.get_mut(child).expect("child").core;
            (core.relation, core.head, core.mother) =
                (Some(Relation::Daughter), Some(ids[0]), Some(ids[1]));
        }
        let o = assign(&mut st, child, 6371.0).expect("origin");
        assert_eq!(o.parents[0], "a1");
        assert_eq!(
            o.born_site,
            Some(crate::tests::site_a()),
            "a child is born where it lives"
        );
    }
}
